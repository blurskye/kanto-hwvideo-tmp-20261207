//! Settings › Agents on both layouts: the roster as rows, after the mock's
//! AgentsPanel, and one agent's page. The wide layout opens the page from the
//! route in the list's place; the phone's covers the list.
use super::{
    page::{AgentPage, ConflictLine},
    state::AgentsPage,
    *,
};
use crate::features::settings::kit::{use_detail, DetailPage, SkAddRow, SkCard, SkRow, SkSection};

#[component]
pub(crate) fn AgentsSettings(
    app: Signal<AppState>,
    mut page: Signal<AgentsPage>,
    compact: bool,
    #[props(default = true)] active: bool,
) -> Element {
    let detail = use_detail();
    // Add and Duplicate allocate an id first, then open the new agent.
    use_effect(use_reactive!(|compact| {
        if compact {
            return;
        }
        let opened = {
            let p = page.read();
            p.detail_open.then(|| p.selected_id.clone()).flatten()
        };
        if let Some(id) = opened {
            page.write().detail_open = false;
            detail.open(id);
        }
    }));
    let item = if compact {
        let p = page.read();
        p.detail_open.then(|| p.selected_id.clone()).flatten()
    } else {
        detail.item()
    };
    rsx! {
        style { dangerous_inner_html: include_str!("../../../assets/settings-ai-agents.css") }
        AgentsView { app, page, active, compact, item,
            on_open: move |id: String| if compact {
                page.with_mut(|p| { p.selected_id = Some(id); p.detail_open = true; });
            } else {
                detail.open(id);
            },
            on_close: move |_| if compact { page.write().back(); } else { detail.close(); },
        }
    }
}

/// The list, and one agent's page when `item` names it.
#[component]
pub(super) fn AgentsView(
    app: Signal<AppState>,
    page: Signal<AgentsPage>,
    active: bool,
    compact: bool,
    item: Option<String>,
    on_open: EventHandler<String>,
    on_close: EventHandler<()>,
) -> Element {
    let loaded = app.read().configuration.is_some();
    let ready = active && loaded;
    let open = item.clone().map(|id| {
        let exists = app.read().agents.items.iter().any(|a| a.id == id);
        if exists {
            let stack_from = page.read().stack_from.as_ref().filter(|(copy, _)| *copy == id).map(|(_, from)| from.clone());
            rsx! {
                AgentPage { key: "{id}", app, id: id.clone(), compact, on_close, stack_from,
                    on_duplicate: move |copy: AgentConfig| settings::add(app, page, Some(copy)) }
            }
        } else {
            rsx! {
                DetailPage { title: id,
                    if loaded { p { class: "sk-note", role: "status", "This agent no longer exists." } }
                }
            }
        }
    });
    let covered = open.is_some();
    if !compact && covered {
        return rsx! { {open} };
    }
    rsx! {
        div { class: "sk-agents",
            oncompositionstart: move |_| crate::features::configuration::composition(app, true),
            oncompositionend: move |_| crate::features::configuration::composition(app, false),
            div { inert: covered.then_some("true"),
                AgentList { app, ready, loaded, compact, on_open, on_add: move |_| settings::add(app, page, None) }
            }
            {open}
        }
    }
}

/// What the row says: default, what it is for, what it runs on, its effort.
pub(super) fn row_meta(state: &AppState, agent: &AgentConfig, default_id: &str) -> String {
    let mut parts = Vec::new();
    if agent.id == default_id {
        parts.push("Default".to_owned());
    }
    if agent.is_subagent {
        if let Some(line) = agent
            .description
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
        {
            parts.push(line.to_owned());
        }
    }
    let model = if agent.model_selection.is_some() {
        "Pool".to_owned()
    } else {
        state
            .model_catalogs()
            .get(&agent.provider)
            .and_then(|models| models.iter().find(|m| m.id == agent.model))
            .map_or_else(|| agent.model.clone(), |m| m.label.clone())
    };
    if !model.is_empty() {
        parts.push(model);
    }
    if !agent.default_thinking_variant.is_empty() {
        parts.push(agent.default_thinking_variant.clone());
    }
    if !parts.is_empty() {
        // Joined as the mock's AgentsPanel joins them.
        parts.join(" · ")
    } else if agent.is_main_agent {
        "Chats".into()
    } else if agent.is_subagent {
        "Subagent".into()
    } else {
        "Not in use".into()
    }
}

/// "Off" for an agent in no role; a subagent without a usable model says so.
pub(super) fn row_problem(
    state: &AppState,
    agent: &AgentConfig,
) -> Option<(&'static str, &'static str)> {
    if !agent.is_main_agent && !agent.is_subagent {
        return Some(("sk-chip", "Off"));
    }
    if !agent.is_subagent || agent.model_selection.is_some() {
        return None;
    }
    if agent.model.is_empty() {
        return Some(("sk-chip warn", "Needs a model"));
    }
    let known = state
        .model_catalogs()
        .get(&agent.provider)
        .is_some_and(|models| models.iter().any(|m| m.id == agent.model));
    (!known).then_some(("sk-chip warn", "Model unavailable"))
}

#[component]
fn AgentList(
    app: Signal<AppState>,
    ready: bool,
    loaded: bool,
    compact: bool,
    on_open: EventHandler<String>,
    on_add: EventHandler<()>,
) -> Element {
    let state = app.read();
    let saved = state.published_agents().to_vec();
    let default_id = kanto_contracts::configuration::default_main_agent_id(
        saved
            .iter()
            .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
    )
    .unwrap_or_default()
    .to_owned();
    // A new agent shows once it is added.
    let rows = state
        .agents
        .items
        .iter()
        .filter(|agent| saved.iter().any(|s| s.id == agent.id))
        .map(|agent| {
            (
                agent.clone(),
                row_meta(&state, agent, &default_id),
                row_problem(&state, agent),
            )
        })
        .collect::<Vec<_>>();
    let project = state.projects.selected_id.is_some();
    let conflict = state.agents.save_conflict.is_some();
    drop(state);
    rsx! {
        section { class: "sk-page", aria_label: "Agents",
            if !loaded { crate::components::shared::loading::Loading { label: "Loading" } }
            if conflict { ConflictLine { app } }
            section { aria_label: "Agents",
                div { class: "sk-section-head", h2 { class: if compact { "sk-title-repeat" } else { "" }, "Agents" } }
                SkCard {
                    for (agent, meta, problem) in rows.clone() {
                        SkRow { key: "{agent.id}", title: agent.name.clone(), meta, disabled: !ready,
                            onclick: { let id = agent.id.clone(); move |_| on_open.call(id.clone()) },
                            end: problem.map(|(class, label)| rsx! { span { class, "{label}" } }),
                        }
                    }
                    if loaded && rows.is_empty() { p { class: "sk-empty-line", "No agents yet" } }
                    SkAddRow { label: "Add agent", disabled: !ready, on_click: move |_| on_add.call(()) }
                }
            }
            if project {
                crate::features::skills::FileAgentsSection { app, active: ready }
            }
        }
    }
}
