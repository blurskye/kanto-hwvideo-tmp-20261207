//! One agent's page on both layouts, after the mock's AgentDetail: what it is
//! used for, when other agents hand it work, its model and effort, its prompt
//! stack with a file to re-read, and its tools. An added agent saves as you
//! go; a new one keeps Cancel / Add agent. Duplicate and Delete sit in the ⋯
//! menu. Agents have no face: the hero is the name only.
use super::{saving, state::is_last_subagent, *};
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::agent_context::{set_reminder, set_reminder_path};
use crate::features::prompts::stack::{PromptPreview, PromptStackEditor};
use crate::features::provider_catalog::state::thinking_options_for_model;
use crate::features::settings::autosave::{self, use_autosave, BadFields, FieldProblems};
use crate::features::settings::kit::{
    DesktopSettingsState, DetailAction, DetailPage, PhoneDetailPage, SkCard, SkField, SkRow,
    SkSection, SkSeg, SkSwitch,
};
use crate::features::settings_controls::{
    catalog_model_options, model_picker_value, parse_model_picker_value,
};
use crate::primitives::controls::Button;
use crate::primitives::controls::{Input, Textarea};
use kanto_client::{
    configuration::ConfigurationConnection, connection::ClientError, prompts::PromptConnection,
};
use kanto_contracts::configuration::{
    AgentDeletion, DeleteAgent, DeletedAgent, TailFile, AGENT_TOOL_GROUPS, MAX_AGENT_NAME_BYTES,
    READ_ONLY_AGENT_TOOL_GROUPS,
};
use kanto_contracts::prompts::StackOwner;

const TOOL_MODES: [&str; 3] = ["All tools", "Read only", "Custom"];
const SAVE_FAILURE: &str = "Couldn't save this agent.";

fn tool_icon(group: &str) -> &'static str {
    match group {
        "read" => "file",
        "edit" => "edit",
        "shell" => "terminal",
        "web" => "search",
        "browser" => "globe",
        "subagents" => "users",
        _ => "plug",
    }
}

fn all_groups() -> Vec<String> {
    AGENT_TOOL_GROUPS
        .iter()
        .map(|(id, _)| (*id).to_owned())
        .collect()
}

fn read_only_groups() -> Vec<String> {
    READ_ONLY_AGENT_TOOL_GROUPS
        .iter()
        .map(|id| (*id).to_owned())
        .collect()
}

/// All tools (no list), Read only (exactly the read-only groups), else Custom.
pub(super) fn tool_mode(tools: Option<&[String]>) -> usize {
    match tools {
        None => 0,
        Some(list)
            if list.len() == READ_ONLY_AGENT_TOOL_GROUPS.len()
                && READ_ONLY_AGENT_TOOL_GROUPS
                    .iter()
                    .all(|id| list.iter().any(|tool| tool == id)) =>
        {
            1
        }
        Some(_) => 2,
    }
}

/// Turns one group on or off; a profile with every tool starts from all groups.
pub(super) fn set_group(tools: &mut Option<Vec<String>>, group: &str, on: bool) {
    let list = tools.get_or_insert_with(all_groups);
    list.retain(|tool| tool != group);
    if on {
        list.push(group.to_owned());
    }
}

/// What deleting moves, as the confirm says it.
pub(super) fn deletion_text(deletion: Option<&AgentDeletion>) -> String {
    let Some(deletion) = deletion else {
        return String::new();
    };
    let heir = deletion.successor.as_ref().map(|s| s.name.as_str());
    match (heir, deletion.bot_count) {
        (Some(heir), 1) => format!("Its bot moves to {heir}."),
        (Some(heir), n) if n > 1 => format!("Its {n} bots move to {heir}."),
        (None, 1) => "Its bot has no agent to move to.".into(),
        (None, n) if n > 1 => format!("Its {n} bots have no agent to move to."),
        (Some(heir), _) => format!("Chats using it move to {heir}."),
        (None, _) => String::new(),
    }
}

/// "Chats · Subagent", or "Not in use" (the mock's AgentDetail).
pub(super) fn roles(agent: &AgentConfig) -> String {
    let mut parts = Vec::new();
    if agent.is_main_agent {
        parts.push("Chats");
    }
    if agent.is_subagent {
        parts.push("Subagent");
    }
    if parts.is_empty() {
        "Not in use".into()
    } else {
        parts.join(" · ")
    }
}

/// What stops this agent being saved, one message per field.
pub(super) fn problems(state: &AppState, id: &str) -> FieldProblems {
    let Some(agent) = state.agents.items.iter().find(|a| a.id == id) else {
        return FieldProblems::default();
    };
    let name = agent.name.trim();
    let taken =
        !name.is_empty()
            && state.agents.items.iter().any(|other| {
                other.id != id && other.name.trim().to_lowercase() == name.to_lowercase()
            });
    FieldProblems::default()
        .check("name", name.is_empty(), "Give it a name.")
        .check("name", taken, "That name is taken.")
        .check(
            "name",
            agent.name.len() > MAX_AGENT_NAME_BYTES,
            "Use a shorter name.",
        )
        .check(
            "model",
            agent.is_subagent && agent.model_selection.is_none() && agent.model.trim().is_empty(),
            "Subagents need a model or a pool.",
        )
        .check(
            "tail",
            agent
                .tail
                .as_ref()
                .is_some_and(|tail| !TailFile::valid_path(&tail.path)),
            "Use a file inside the project.",
        )
        .check(
            "description",
            agent.description.len() > 8192,
            "Use a shorter description.",
        )
        .check(
            "prompt",
            agent.prompt.len() > 256 * 1024,
            "Shorten its own words.",
        )
}

fn is_added(state: &AppState, id: &str) -> bool {
    state
        .configuration
        .as_ref()
        .is_some_and(|saved| saved.agents.iter().any(|agent| agent.id == id))
}

/// Sets a page flag unless the page is already gone.
fn put(mut flag: Signal<bool>, value: bool) {
    if flag.try_peek().is_ok() {
        flag.set(value);
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Discard,
    LastChat,
    LastSubagent,
}

#[component]
pub(super) fn AgentPage(
    mut app: Signal<AppState>,
    id: String,
    compact: bool,
    on_close: EventHandler<()>,
    on_duplicate: EventHandler<AgentConfig>,
    /// A duplicate not added yet: the agent whose prompt stack it copies.
    #[props(default)]
    stack_from: Option<String>,
) -> Element {
    let baseline = use_hook({
        let id = id.clone();
        move || app.peek().agents.items.iter().find(|a| a.id == id).cloned()
    });
    let mut ask = use_signal(|| None::<Ask>);
    let mut leave = use_signal(|| None::<EventHandler<()>>);
    let mut waiting = use_signal(|| false);
    // A prompt stack save moved the machine's revision: read it before saving.
    let mut stale = use_signal(|| false);
    let mut adding = use_signal(|| false);
    let mut previewing = use_signal(|| false);
    let mut stack_saved = use_signal(|| false);
    let mut custom_tools = use_signal(|| false);
    let mut deletion = use_signal(|| None::<AgentDeletion>);
    // "File not found": the file it re-reads is in none of the projects.
    let tail_id = id.clone();
    let tail_key = use_memo(move || {
        let state = app.read();
        let path = state
            .agents
            .items
            .iter()
            .find(|agent| agent.id == tail_id)
            .and_then(|agent| agent.tail.as_ref())
            .map(|tail| tail.path.trim().to_owned())
            .filter(|path| TailFile::valid_path(path))?;
        let projects: Vec<String> = state
            .projects
            .registered
            .iter()
            .map(|project| project.id.clone())
            .collect();
        Some((path, projects))
    });
    let tail_source = use_hook(|| crate::features::run_view::capture(app));
    let tail_missing = use_resource(move || {
        let source = tail_source.clone();
        async move {
            let Some((path, projects)) = tail_key() else {
                return false;
            };
            // Typing settles before the machine is asked.
            futures_timer::Delay::new(std::time::Duration::from_millis(300)).await;
            let Ok(endpoint) = source.owner_endpoint() else {
                return false;
            };
            let mut answers = Vec::with_capacity(projects.len());
            for project in &projects {
                let answer = endpoint.prompt_file_exists(project, &path).await;
                let found = matches!(answer, Ok(true));
                answers.push(answer.ok());
                if found {
                    break;
                }
            }
            not_found(&answers)
        }
    });

    let problems_id = id.clone();
    let commit_id = id.clone();
    let auto = use_autosave(
        move |_| problems(&app.peek(), &problems_id),
        move |bad: BadFields| {
            let state = app.peek();
            if !is_added(&state, &commit_id)
                || !bad.is_empty()
                || !saving::dirty(&state)
                || state.agents.save_conflict.is_some()
            {
                return autosave::done(false);
            }
            if state.configuration_pending
                || state.configuration_edit.composing
                || state.settings.original.blocked()
                || stale.try_peek().is_ok_and(|stale| *stale)
            {
                drop(state);
                put(waiting, true);
                return autosave::done(false);
            }
            drop(state);
            let save = crate::features::configuration::save_agents(app);
            autosave::later(async move {
                let saved = save.await.is_ok();
                if saved {
                    // A later save that lands takes the earlier failure down.
                    crate::features::notice::withdraw(app, SAVE_FAILURE);
                } else {
                    crate::features::notice::show(app, SAVE_FAILURE);
                }
                saved
            })
        },
    );
    // A save that had to wait goes once the machine is free again.
    use_effect(move || {
        let busy = {
            let state = app.read();
            state.configuration_pending
                || state.configuration_edit.composing
                || state.settings.original.blocked()
        };
        if busy {
            return;
        }
        if stale() {
            stale.set(false);
            refresh(app);
        } else if waiting() {
            waiting.set(false);
            auto.change();
        }
    });
    // What deleting would move, read again whenever the machine's revision moves.
    let revision = use_memo(move || app.read().configuration.as_ref().map(|c| c.revision));
    let preview_id = id.clone();
    use_effect(move || {
        if revision().is_none() || !is_added(&app.peek(), &preview_id) {
            return;
        }
        let source = crate::features::run_view::capture(app);
        let id = preview_id.clone();
        spawn(async move {
            let result = match source.owner_endpoint() {
                Ok(endpoint) => endpoint.preview_agent_deletion(id).await,
                Err(error) => Err(error),
            };
            if let Ok(preview) = result {
                if deletion.try_peek().is_ok() {
                    deletion.set(Some(preview));
                }
            }
        });
    });
    // Leaving saves an added agent now; a new one with changes asks first.
    let back_id = id.clone();
    let back = use_callback(move |destination: EventHandler<()>| {
        if *adding.peek() {
            return;
        }
        let (added, changed) = {
            let state = app.peek();
            let now = state.agents.items.iter().find(|a| a.id == back_id).cloned();
            (is_added(&state, &back_id), now != baseline)
        };
        if added {
            auto.flush();
            destination.call(());
        } else if changed {
            leave.set(Some(destination));
            ask.set(Some(Ask::Discard));
        } else {
            destination.call(());
        }
    });
    let close = move |_: ()| back.call(on_close);
    let settings = try_consume_context::<DesktopSettingsState>();
    let scope = dioxus::core::current_scope_id();
    use_effect(use_reactive!(|compact| {
        if let Some(settings) = settings {
            let mut slot = settings.detail_back;
            if !compact {
                slot.set(Some((scope, back)));
            } else if slot.peek().is_some_and(|(owner, _)| owner == scope) {
                slot.set(None);
            }
        }
    }));
    // A new agent left without Add is dropped from the roster draft.
    let drop_id = id.clone();
    use_drop(move || {
        if let Some(settings) = settings {
            let mut slot = settings.detail_back;
            if slot
                .try_peek()
                .is_ok_and(|entry| entry.is_some_and(|(owner, _)| owner == scope))
            {
                slot.set(None);
            }
        }
        let unadded = app.try_peek().is_ok_and(|state| {
            !state.configuration_pending
                && !is_added(&state, &drop_id)
                && state.agents.items.iter().any(|a| a.id == drop_id)
        });
        if unadded {
            app.with_mut(|state| state.agents.items.retain(|a| a.id != drop_id));
        }
    });
    crate::features::back::use_back_handler(move || {
        if !compact {
            return false;
        }
        if *previewing.peek() {
            previewing.set(false);
        } else if ask.peek().is_some() {
            ask.set(None);
            leave.set(None);
        } else {
            back.call(on_close);
        }
        true
    });

    let s = app.read();
    let Some(agent) = s.agents.items.iter().find(|a| a.id == id).cloned() else {
        return rsx! {};
    };
    let added = is_added(&s, &id);
    let saved_name = s
        .configuration
        .as_ref()
        .and_then(|saved| saved.agents.iter().find(|a| a.id == id))
        .map(|a| a.name.clone());
    let pending = s.configuration_pending;
    let conflict = s.agents.save_conflict.is_some();
    let locked = s.configuration.is_none();
    let found = problems(&s, &id);
    let last_chat = added
        && agent.is_main_agent
        && !s
            .agents
            .items
            .iter()
            .any(|other| other.id != id && other.is_main_agent);
    let last_subagent = added && is_last_subagent(&s.agents.items, &id);
    // Model and effort.
    let selected_model = if agent.model.is_empty() {
        String::new()
    } else {
        model_picker_value(&agent.provider, &agent.model)
    };
    let mut models = catalog_model_options(&s);
    let available = models.iter().any(|m| m.value == selected_model);
    if !available && !agent.model.is_empty() {
        models.push(DropdownOption {
            value: selected_model.clone(),
            label: format!("{}, Unavailable", agent.model),
        });
    }
    let (effort_provider, effort_model) = if agent.is_subagent {
        (agent.provider.clone(), agent.model.clone())
    } else {
        (s.effective_provider(), s.effective_model())
    };
    let efforts = thinking_options_for_model(&s, &effort_provider, &effort_model);
    let effort_known = efforts
        .iter()
        .any(|effort| effort.variant.label() == agent.default_thinking_variant);
    let (effort_value, effort_options) =
        state::effort_choices(&agent.default_thinking_variant, &efforts);
    let subagents_off = !s.preferences.subagents_enabled;
    drop(s);

    let display = if agent.name.trim().is_empty() {
        "This agent".to_owned()
    } else {
        agent.name.trim().to_owned()
    };
    let title = saved_name
        .clone()
        .filter(|_| added)
        .unwrap_or_else(|| "New agent".into());
    let owner = added.then(|| StackOwner::Agent(id.clone()));

    if previewing() {
        if let Some(owner) = owner.clone() {
            let preview = rsx! { PromptPreview { app, owner, name: display.clone(), compact, on_close: move |_| previewing.set(false) } };
            if compact {
                return preview;
            }
            return rsx! {
                DetailPage { title: title.clone(), hero: false, div {} }
                {preview}
            };
        }
    }

    // Edits: change the draft, then save (now, or after a typing pause).
    let edit = {
        let id = id.clone();
        move |typed: bool, change: Box<dyn FnOnce(&mut AgentConfig)>| {
            let mut app = app;
            edit_agent(&mut app, &id, change);
            if typed {
                auto.typed();
            } else {
                auto.change();
            }
        }
    };
    let on_name = EventHandler::new({
        let edit = edit.clone();
        move |value: String| edit(true, Box::new(move |a: &mut AgentConfig| a.name = value))
    });
    let set_main = {
        let id = id.clone();
        move |on: bool| {
            if !on && last_chat {
                ask.set(Some(Ask::LastChat));
            } else {
                update_agent_main_role(&mut app, &id, on);
                auto.change();
            }
        }
    };
    let set_subagent = {
        let id = id.clone();
        move |on: bool| {
            if !on && last_subagent {
                ask.set(Some(Ask::LastSubagent));
            } else {
                update_agent_subagent_role(&mut app, &id, on);
                auto.change();
            }
        }
    };
    let pick_model = {
        let edit = edit.clone();
        move |value: String| {
            if let Some((provider, model)) = parse_model_picker_value(&value) {
                edit(
                    false,
                    Box::new(move |a: &mut AgentConfig| {
                        a.provider = provider;
                        a.model = model;
                        a.model_selection = None;
                    }),
                );
            }
        }
    };
    let pick_effort = {
        let edit = edit.clone();
        move |value: String| {
            if let Some(effort) = state::thinking_variant_from_store(&value) {
                edit(
                    false,
                    Box::new(move |a: &mut AgentConfig| {
                        a.default_thinking_variant = effort.label().into()
                    }),
                );
            }
        }
    };
    let pick_pool = {
        let edit = edit.clone();
        move |(selection, _label): (kanto_contracts::providers::pools::ModelSelection, String)| {
            edit(
                false,
                Box::new(move |a: &mut AgentConfig| a.model_selection = Some(selection)),
            );
        }
    };

    // Use.
    let use_section = rsx! {
        SkSection { title: "Use",
            SkCard {
                SkRow { title: "Use in chats", meta: "Pick it in the composer", icon: "chat",
                    end: rsx! { SkSwitch { label: "Use in chats", value: agent.is_main_agent, disabled: locked, on_change: set_main } } }
                SkRow { title: "Use as a subagent", meta: "Other agents can hand it work", icon: "users",
                    end: rsx! { SkSwitch { label: "Use as a subagent", value: agent.is_subagent, disabled: locked, on_change: set_subagent } } }
            }
        }
    };
    let when_section = agent.is_subagent.then(|| {
        let edit = edit.clone();
        rsx! {
            SkSection { title: "When to use it",
                div { class: "sk-card agent-when",
                    Textarea { class: "sk-input", aria_label: "When to use it", rows: "3", disabled: locked,
                        placeholder: "When other agents should hand it work, like “Reviews code after a change”",
                        aria_invalid: auto.problem("description").is_some(), value: agent.description.clone(),
                        oninput: move |e: FormEvent| { let value = e.value(); edit(true, Box::new(move |a: &mut AgentConfig| a.description = value)) },
                        onblur: move |_| auto.flush() }
                }
            }
        }
    });

    // Model. Chats run on the composer's model, so only a subagent picks one.
    let model_label = format!("{display} model");
    let model_meta = if agent.model_selection.is_some() {
        "Uses a pool"
    } else {
        "What it runs on when it is handed work"
    };
    let model_section = rsx! {
        SkSection { title: "Model",
            if compact {
                div { class: "sk-card",
                    if agent.is_subagent {
                        Dropdown { aria_label: model_label.clone(), row: Some("Model".to_owned()), row_icon: Some("brain".to_owned()),
                            searchable: true, value: selected_model.clone(), options: models.clone(),
                            placeholder: Some("Choose a model".to_owned()), disabled: locked, on_change: pick_model.clone() }
                    }
                    if !effort_options.is_empty() {
                        Dropdown { aria_label: "Effort", row: Some("Effort".to_owned()), row_icon: Some("gauge".to_owned()),
                            value: effort_value.clone(), options: effort_options.clone(), disabled: locked, on_change: pick_effort.clone() }
                    }
                }
            } else {
                SkCard {
                    if agent.is_subagent {
                        SkRow { title: "Model", icon: "brain", meta: model_meta,
                            end: rsx! { div { class: "sk-control",
                                Dropdown { aria_label: model_label.clone(), searchable: true, value: selected_model.clone(), options: models.clone(),
                                    placeholder: Some("Choose a model".to_owned()), disabled: locked, on_change: pick_model.clone() }
                            } } }
                    }
                    if !effort_options.is_empty() {
                        SkRow { title: "Effort", icon: "gauge",
                            end: rsx! { div { class: "sk-control",
                                Dropdown { aria_label: "Effort", value: effort_value.clone(), options: effort_options.clone(),
                                    disabled: locked, on_change: pick_effort.clone() }
                            } } }
                    }
                }
            }
            if agent.is_subagent {
                details { class: "sk-agent-pool",
                    summary { if agent.model_selection.is_some() { "Uses a pool" } else { "Use a pool" } }
                    crate::features::provider_catalog::pool_picker::PoolAliasPicker { app, active: !locked,
                        selected: agent.model_selection.clone(),
                        requirements: kanto_contracts::providers::pools::CapabilityRequirements { reasoning: Some(agent.thinking_variant()), ..Default::default() },
                        on_select: pick_pool }
                }
            }
            if agent.is_subagent && !available && !agent.model.is_empty() && agent.model_selection.is_none() {
                p { class: "sk-note", "This model isn't available. Choose another." }
            }
            if !effort_known && !efforts.is_empty() {
                p { class: "sk-note", "This model doesn't list {agent.default_thinking_variant}." }
            }
            if agent.is_subagent && subagents_off {
                p { class: "sk-note", "Subagents are turned off on this machine." }
            }
        }
    };

    // Instructions, with the file it re-reads under the reminder prompt.
    let tail = agent.tail.clone();
    let missing = tail.is_some() && tail_missing().unwrap_or(false);
    let reread_meta = if missing {
        "File not found"
    } else {
        "A project file, sent with the reminder prompt"
    };
    let reread = {
        let switch_id = id.clone();
        let path_id = id.clone();
        rsx! {
            div { class: "sk-card pst-reread",
                SkRow { title: "Re-read a file", meta: reread_meta, icon: "file",
                    end: rsx! { SkSwitch { label: "Re-read a file", value: tail.is_some(), disabled: locked,
                        on_change: move |on: bool| { set_reminder(app, &switch_id, on); auto.change(); } } } }
            }
            if let Some(tail) = tail.clone() {
                div { class: "sk-form",
                    SkField { label: "File", hint: "A path in the project", error: auto.problem("tail"),
                        Input { class: "sk-input mono", aria_label: "File", placeholder: "tail.md", value: tail.path, disabled: locked,
                            oninput: move |e: FormEvent| { set_reminder_path(app, &path_id, e.value()); auto.typed(); },
                            onblur: move |_| auto.flush() }
                    }
                }
            }
        }
    };
    let open_prompt = (!compact).then(|| {
        EventHandler::new(move |prompt: String| {
            auto.flush();
            dioxus::router::navigator().push(crate::routes::AppRoute::SettingsDetail {
                section: "prompts".into(),
                item: prompt,
            });
        })
    });
    let ping = EventHandler::new(move |_| {
        stale.set(true);
        stack_saved.set(true);
        spawn(async move {
            futures_timer::Delay::new(std::time::Duration::from_millis(autosave::SAVED_MS)).await;
            if stack_saved.try_peek().is_ok() {
                stack_saved.set(false);
            }
        });
    });
    let stack = {
        let edit = edit.clone();
        rsx! {
            PromptStackEditor { app, owner, name: display.clone(), own: agent.prompt.clone(), disabled: locked,
                on_own: move |value: String| edit(true, Box::new(move |a: &mut AgentConfig| a.prompt = value)),
                on_own_done: move |_| auto.flush(),
                on_saved: ping, on_preview: move |_| previewing.set(true), on_library: open_prompt,
                after: reread, seed: stack_from.clone().filter(|_| !added).map(StackOwner::Agent) }
        }
    };

    // Tools.
    let mode = if custom_tools() {
        2
    } else {
        tool_mode(agent.tools.as_deref())
    };
    let allowed = agent.tools.clone().unwrap_or_else(all_groups);
    let set_mode = {
        let edit = edit.clone();
        move |index: usize| {
            custom_tools.set(index == 2);
            match index {
                0 => edit(false, Box::new(|a: &mut AgentConfig| a.tools = None)),
                1 => edit(
                    false,
                    Box::new(|a: &mut AgentConfig| a.tools = Some(read_only_groups())),
                ),
                _ => edit(
                    false,
                    Box::new(|a: &mut AgentConfig| {
                        a.tools.get_or_insert_with(all_groups);
                    }),
                ),
            }
        }
    };
    let tools_section = rsx! {
        SkSection { title: "Tools",
            SkCard {
                SkRow { title: "Can use", icon: "wrench",
                    end: rsx! { SkSeg { label: "Tools", labels: TOOL_MODES.to_vec(), selected: Some(mode), disabled: locked, on_change: set_mode } } }
                if mode == 2 {
                    for (group, label) in AGENT_TOOL_GROUPS {
                        SkRow { key: "{group}", title: label, icon: tool_icon(group).to_owned(),
                            end: rsx! { SkSwitch { label, value: allowed.iter().any(|tool| tool == group), disabled: locked,
                                on_change: { let edit = edit.clone(); move |on: bool| edit(false, Box::new(move |a: &mut AgentConfig| set_group(&mut a.tools, group, on))) } } } }
                    }
                }
            }
        }
    };

    // Status: one quiet line.
    let problem = found
        .first()
        .map(str::to_owned)
        .filter(|_| added || !agent.name.trim().is_empty());
    let status = rsx! {
        if let Some(problem) = problem {
            p { class: "sk-alert", role: "status", "{problem}" }
        }
        if conflict {
            ConflictLine { app }
        }
    };

    // Menu.
    let mut menu = Vec::new();
    if let (true, Some(name)) = (added, saved_name.clone()) {
        let copy = agent.clone();
        menu.push(
            DetailAction::new(
                "Duplicate",
                EventHandler::new(move |_| {
                    auto.flush();
                    on_duplicate.call(copy.clone());
                }),
            )
            .icon("copy"),
        );
        let delete_id = id.clone();
        menu.push(
            DetailAction::new(
                format!("Delete {name}"),
                EventHandler::new(move |_| remove(app, delete_id.clone(), on_close)),
            )
            .icon("trash")
            .danger(
                format!("Delete {name}?"),
                deletion_text(deletion().as_ref()),
                "Delete",
            ),
        );
    }

    // A new agent: Cancel / Add agent.
    let add_id = id.clone();
    let add = move |_| {
        if *adding.peek()
            || app.peek().configuration_pending
            || !problems(&app.peek(), &add_id).is_empty()
        {
            return;
        }
        adding.set(true);
        let save = crate::features::configuration::save_agents(app);
        let copy = stack_from
            .clone()
            .map(|from| (StackOwner::Agent(from), StackOwner::Agent(add_id.clone())));
        let source = crate::features::run_view::capture(app);
        spawn(async move {
            let saved = save.await.is_ok();
            // A duplicate takes the prompt stack it copies once it is added.
            if let (true, Some((from, to))) = (saved, copy) {
                let copied = crate::features::prompts::stack::copy_stack(&source, from, to).await;
                if source.authority_current() {
                    match copied {
                        Ok(_) => refresh(app),
                        Err(_) => crate::features::notice::show(app, "Couldn't copy the prompts."),
                    }
                }
            }
            if adding.try_peek().is_ok() {
                adding.set(false);
                if !saved {
                    crate::features::notice::show(app, SAVE_FAILURE);
                }
                if saved {
                    on_close.call(());
                }
            }
        });
    };
    let footer = (!added).then(|| rsx! {
        if !compact {
            span { class: "grow" }
            Button { r#type: "button", class: "sk-btn sk-cancel", disabled: adding(), onclick: move |_| close(()), "Cancel" }
        }
        Button { r#type: "button", class: "sk-btn sk-form-action primary",
            disabled: adding() || pending || conflict || locked || !found.is_empty(), onclick: add,
            if adding() { "Adding…" } else { "Add agent" } }
    });

    let flush = EventHandler::new(move |_| auto.flush());
    let name_placeholder = if added { "Name" } else { "Name your agent" }.to_owned();
    let page_saved = auto.saved() || stack_saved();
    let subtitle = roles(&agent);
    let page = if compact {
        rsx! {
            PhoneDetailPage { title, on_back: close, name: Some(agent.name.clone()), name_placeholder, on_name,
                subtitle, menu, saved: page_saved, on_flush: flush, footer,
                {use_section} {when_section} {model_section} {stack} {tools_section} {status}
            }
        }
    } else {
        rsx! {
            DetailPage { title, name: Some(agent.name.clone()), name_placeholder, on_name,
                subtitle, menu, saved: page_saved, on_flush: flush, footer,
                {use_section} {when_section} {model_section} {stack} {tools_section} {status}
            }
        }
    };
    let confirm_id = id.clone();
    rsx! {
        div { class: "agent-page-keys",
            onkeydown: move |event: KeyboardEvent| {
                if !added && event.key() == Key::Escape && !event.is_composing() && event.default_action_enabled() {
                    event.prevent_default();
                    event.stop_propagation();
                    back.call(on_close);
                }
            },
            style { dangerous_inner_html: crate::features::prompts::STYLE }
            {page}
        }
        match ask() {
            Some(Ask::Discard) => rsx! {
                crate::features::dialogs::ConfirmSettingsActionDialog {
                    title: "Discard this agent?".to_owned(),
                    description: "It hasn't been added yet.".to_owned(),
                    action: "Discard".to_owned(),
                    on_cancel: move |_| { ask.set(None); leave.set(None); },
                    on_confirm: move |_| {
                        let destination = *leave.peek();
                        ask.set(None);
                        leave.set(None);
                        if let Some(destination) = destination { destination.call(()); }
                    },
                }
            },
            Some(Ask::LastChat) => rsx! {
                crate::features::dialogs::ConfirmSettingsActionDialog {
                    title: "Turn off the last chat agent?".to_owned(),
                    description: "New chats won't have an agent to run.".to_owned(),
                    action: "Turn off".to_owned(),
                    on_cancel: move |_| ask.set(None),
                    on_confirm: { let id = confirm_id.clone(); move |_| { ask.set(None); update_agent_main_role(&mut app, &id, false); auto.change(); } },
                }
            },
            Some(Ask::LastSubagent) => rsx! {
                crate::features::dialogs::ConfirmSettingsActionDialog {
                    title: "Turn off the last subagent?".to_owned(),
                    description: "Agents won't be able to delegate work.".to_owned(),
                    action: "Turn off".to_owned(),
                    on_cancel: move |_| ask.set(None),
                    on_confirm: { let id = confirm_id.clone(); move |_| { ask.set(None); update_agent_subagent_role(&mut app, &id, false); auto.change(); } },
                }
            },
            None => rsx! {},
        }
    }
}

/// The file is missing only when every project answered and none has it;
/// a project that couldn't be asked leaves it unknown.
fn not_found(answers: &[Option<bool>]) -> bool {
    !answers.is_empty() && answers.iter().all(|answer| *answer == Some(false))
}

/// Reads the saved configuration after a prompt stack save moved its
/// revision, so the next agent save is made against it.
fn refresh(mut app: Signal<AppState>) {
    if app.peek().configuration_pending {
        return;
    }
    let source = crate::features::run_view::capture(app);
    app.write().configuration_pending = true;
    source.clone().spawn(async move {
        let result = match source.owner_endpoint() {
            Ok(endpoint) => endpoint.load_configuration().await,
            Err(error) => Err(error),
        };
        if !source.authority_current() {
            return;
        }
        let root = source.root_current();
        app.with_mut(|state| {
            state.configuration_pending = false;
            if let (Ok(latest), true) = (result, root) {
                crate::features::configuration::adopt_newer(state, latest);
            }
        });
    });
}

/// Deletes the agent at the machine's current revision; its bots and chats
/// move to the agent the machine picks.
fn remove(mut app: Signal<AppState>, id: String, on_close: EventHandler<()>) {
    if app.peek().configuration_pending {
        return;
    }
    let source = crate::features::run_view::capture(app);
    app.write().configuration_pending = true;
    source.clone().spawn(async move {
        let result: Result<DeletedAgent, ClientError> = async {
            let endpoint = source.owner_endpoint()?;
            let preview = endpoint.preview_agent_deletion(id.clone()).await?;
            endpoint
                .delete_agent(DeleteAgent {
                    id: id.clone(),
                    expected_revision: preview.revision,
                })
                .await
        }
        .await;
        if !source.authority_current() {
            return;
        }
        let root = source.root_current();
        match result {
            Ok(deleted) if root => {
                app.with_mut(|state| {
                    state.configuration_pending = false;
                    crate::features::configuration::adopt_deleted(state, &id, deleted);
                });
                on_close.call(());
            }
            _ => {
                app.write().configuration_pending = false;
                crate::features::notice::show(app, "Couldn't delete this agent.");
            }
        }
    });
}

/// Saved agents changed elsewhere: compare them, or read them first.
#[component]
pub(super) fn ConflictLine(app: Signal<AppState>) -> Element {
    let mut comparing = use_signal(|| false);
    let comparison = saving::comparison(&app.read());
    let pending = app.read().configuration_pending;
    rsx! {
        div { class: "sk-context-alert",
            p { class: "sk-alert", role: "status", "Agents changed elsewhere." }
            if comparison.is_some() {
                Button { r#type: "button", class: "sk-btn", onclick: move |_| comparing.set(true), "Compare" }
            } else {
                Button { r#type: "button", class: "sk-btn", disabled: pending, onclick: move |_| saving::read_saved(app), "Reload" }
            }
        }
        if comparing() {
            if let Some(value) = comparison {
                settings::AgentConflictDialog { app, value, on_close: move |_| comparing.set(false), on_merged: move |_| comparing.set(false) }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::not_found;

    #[test]
    fn a_file_is_not_found_only_when_every_project_says_so() {
        assert!(not_found(&[Some(false), Some(false)]));
        assert!(!not_found(&[Some(false), Some(true)]));
        // A project that couldn't be asked leaves it unknown.
        assert!(!not_found(&[Some(false), None]));
        // No projects: nothing to look in.
        assert!(!not_found(&[]));
    }
}
