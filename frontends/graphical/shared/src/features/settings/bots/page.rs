//! One bot's page. Its face and name in the hero, its tag beside the name, then
//! three tabs on the wide layout: Overview (its prompt stack and what it runs
//! with), Access (projects, secrets, channels, its browser) and Runs (where it
//! runs and its schedules). The phone shows every section on one page. An
//! added bot saves as you go; a new one keeps Cancel / Add bot.
use super::grants::GrantRow;
use crate::components::shared::avatar::{BotAvatar, BotMark};
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::bots::{
    self,
    setup::{self, ModelStatus},
    state::BotDraft,
};
use crate::features::connectors::desktop::{BotConnections, Connections};
use crate::features::prompts::stack::{PromptPreview, PromptStackEditor};
use crate::features::run_view::{self, Source};
use crate::features::settings::autosave::{self, use_autosave, Autosave, FieldProblems};
use crate::features::settings::kit::{
    DesktopSettingsState, DetailAction, DetailPage, MenuButton, MenuItem, PhoneDetailPage, SkCard,
    SkField, SkRow, SkSection, SkSeg, SkSwitch,
};
use crate::features::settings_controls::{parse_model_picker_value, SettingsModal};
use crate::models::AppState;
use crate::primitives::controls::{Button, Input};
use dioxus::prelude::*;
use kanto_client::secrets::SecretsConnection;
use kanto_contracts::{
    bots::{
        BotBelongings, BotProjectDeletion, BotScope, BotStartedChat, EngineConfig, ProjectGrant,
        SecretGrant,
    },
    prompts::StackOwner,
    secrets::SecretState,
};
use kanto_frontend_shared::presentation::{relative_time::parse_timestamp, row_status::RowStatus};

/// Pages a bot's page links to.
#[derive(Clone, PartialEq, Debug)]
pub(crate) enum Link {
    Secrets,
    Hooks,
    /// A chat it started, by id.
    Chat(usize),
    /// A project's page, by its directory id.
    Project(String),
}

impl Link {
    pub(crate) fn open(self, app: Signal<AppState>, navigator: dioxus::router::Navigator) {
        use crate::routes::AppRoute;
        match self {
            Self::Secrets => {
                navigator.push(AppRoute::SettingsSection {
                    section: "secrets".into(),
                });
            }
            Self::Hooks => {
                navigator.push(AppRoute::SettingsSection {
                    section: "hooks".into(),
                });
            }
            Self::Chat(id) => {
                navigator.push(AppRoute::Chat {});
                crate::features::conversations::open_listed_chat(app, id);
            }
            Self::Project(id) => {
                navigator.push(AppRoute::SettingsDetail {
                    section: "projects".into(),
                    item: id,
                });
            }
        }
    }
}

/// What counts as a risky command.
pub(crate) const RISKY: &str =
    "Deleting outside its copy, pushing or publishing, spending money, sending messages as you";

/// The engine picker's words, by `EngineConfig::kind`.
pub(crate) fn engine_label(kind: &str) -> &'static str {
    match kind {
        "sandbox" => "Sandbox",
        "container" => "Podman",
        "virtual_machine" => "Virtual machine",
        _ => "This computer",
    }
}

const TABS: [&str; 3] = ["Overview", "Access", "Runs"];

/// Only what stops this bot from running; it can be saved first and connected later.
pub(crate) fn problem(state: &AppState, draft: &BotDraft) -> Option<&'static str> {
    let has_agents = state
        .configuration
        .as_ref()
        .is_some_and(|configuration| configuration.agents.iter().any(|agent| agent.is_main_agent));
    if !has_agents {
        return Some("Turn on a main agent under Agents first.");
    }
    Some(match setup::model_status(state, draft) {
        ModelStatus::MissingAgent => "This agent is off. Choose another.",
        ModelStatus::MissingModel => "Choose a model.",
        ModelStatus::MissingConnection | ModelStatus::AmbiguousAccount => {
            "Connect this model's provider under Providers."
        }
        ModelStatus::UnavailableModel => "This model is no longer available. Choose another.",
        // The page holds the effort to one the model offers.
        ModelStatus::UnavailableReasoning | ModelStatus::Configured => return None,
    })
}

/// The Add secret menu's "New secret…"; no saved secret name has a NUL.
const NEW_SECRET: &str = "\0new";

#[derive(Default)]
struct SecretNames {
    names: Vec<(String, String)>,
    after: Option<String>,
    done: bool,
    pending: bool,
    failed: bool,
}

/// Reads one batch of saved secret names; further batches need a click.
fn read_secret_names(source: Source, mut inventory: Signal<SecretNames>) {
    const MAX_PAGES: usize = 20;
    if !source.runtime_current() {
        return;
    }
    let mut after = {
        let mut list = inventory.write();
        if list.pending || list.done {
            return;
        }
        list.pending = true;
        list.after.clone()
    };
    spawn(async move {
        let mut found = Vec::new();
        let result = async {
            let endpoint = source.owner_endpoint().map_err(|_| ())?;
            for _ in 0..MAX_PAGES {
                if !source.runtime_current() {
                    return Err(());
                }
                // Keep the last successful cursor if the next request fails.
                let page = endpoint
                    .list_secrets(None, after.clone())
                    .await
                    .map_err(|_| ())?;
                found.extend(
                    page.items
                        .into_iter()
                        .filter(|secret| {
                            secret.state != SecretState::Revoked
                                && secret.definition.owner
                                    == kanto_contracts::secrets::SecretOwner::You
                        })
                        .map(|secret| (secret.reference.id, secret.definition.name)),
                );
                after = page.next_after;
                if after.is_none() {
                    break;
                }
            }
            Ok(())
        }
        .await;
        if source.runtime_current() && inventory.try_peek().is_ok() {
            let mut list = inventory.write();
            list.pending = false;
            list.failed = result.is_err();
            list.done = result.is_ok() && after.is_none();
            list.after = after;
            list.names.extend(found);
            list.names.sort();
            list.names.dedup_by(|a, b| a.0 == b.0);
        }
    });
}

/// Changes the draft. An added bot saves it: at once, or after a pause for typing.
fn apply(
    mut app: Signal<AppState>,
    auto: Option<Autosave>,
    typed: bool,
    change: impl FnOnce(&mut BotDraft),
) {
    if app.peek().bots.saving || app.peek().bots.reloading {
        return;
    }
    app.with_mut(|state| change(&mut state.bots.draft));
    if let Some(auto) = auto {
        if typed {
            auto.typed();
        } else {
            auto.change();
        }
    }
}

fn set_scope(draft: &mut BotDraft, scope: BotScope, on: bool) {
    if on {
        if !draft.ask_first.contains(&scope) {
            draft.ask_first.push(scope);
        }
    } else {
        draft.ask_first.retain(|entry| *entry != scope);
    }
}

/// The chats a bot started, newest first, read a page at a time.
#[derive(Default)]
struct StartedChats {
    rows: Vec<BotStartedChat>,
    next: Option<i64>,
    pending: bool,
}

/// Reads the next page; a failed read shows nothing new.
fn read_started_chats(
    connection: Option<crate::features::session::Connection>,
    id: String,
    mut started: Signal<StartedChats>,
) {
    let before = {
        let mut list = started.write();
        if list.pending {
            return;
        }
        list.pending = true;
        list.next
    };
    spawn(async move {
        let result = bots::started_chats(connection, id, before).await;
        let Ok(mut list) = started.try_write() else {
            return;
        };
        list.pending = false;
        if let Ok(page) = result {
            list.rows.extend(page.chats);
            list.next = page.next_before;
        }
    });
}

/// A started chat's line (the mock's place row): its project, then how long
/// its run has gone ("Running · 2m"), "Queued" while its run waits to start,
/// or when it last moved ("10m ago").
pub(crate) fn started_chat_meta(
    project: Option<String>,
    running: bool,
    queued: bool,
    since: Option<i64>,
    updated: Option<i64>,
    now: i64,
) -> String {
    use crate::features::attention::needs::{ago, running_for};
    let when = if running && since.is_none() && queued {
        Some("Queued".to_owned())
    } else if running {
        Some(running_for(since, now))
    } else {
        updated.map(|at| ago(at, now))
    };
    project
        .into_iter()
        .chain(when)
        .collect::<Vec<_>>()
        .join(" · ")
}

/// The hero's line under its name (mock botStatus): the chat it is running now,
/// else when its soonest schedule that is on runs next, else Idle.
pub(crate) fn bot_status(
    running: Option<&str>,
    next: Option<i64>,
    now: i64,
    offset_minutes: i32,
) -> String {
    if let Some(title) = running {
        return format!("Running, {title}");
    }
    let Some(at) = next else {
        return "Idle".to_owned();
    };
    let when = crate::features::workspace::dashboard::today::day_and_time(at, now, offset_minutes);
    let when = ["Today", "Tomorrow"]
        .iter()
        .find_map(|word| {
            when.strip_prefix(word)
                .map(|rest| format!("{}{rest}", word.to_lowercase()))
        })
        .unwrap_or(when);
    format!("Idle, next run {when}")
}

/// The title of a chat the bot is working in now: one it started, else one it is in.
fn running_title(
    state: &AppState,
    live: Option<crate::features::attention::Live>,
    feed: Option<&kanto_contracts::attention::AttentionFeed>,
    bot: &str,
    started: &[(BotStartedChat, Option<String>, bool)],
) -> Option<String> {
    let title = |title: &str| {
        if title.is_empty() {
            "Untitled".to_owned()
        } else {
            title.to_owned()
        }
    };
    started
        .iter()
        .find(|(_, _, running)| *running)
        .map(|(chat, ..)| title(&chat.title))
        .or_else(|| {
            state
                .projects
                .chat_activity
                .iter()
                .find_map(|(id, activity)| {
                    let summary = activity.summary.as_ref()?;
                    (summary.bot_ids.iter().any(|entry| entry == bot)
                        && crate::features::attention::sidebar_status(state, live, feed, *id, None)
                            == RowStatus::Working)
                        .then(|| title(&summary.title))
                })
        })
}

/// The projects a bot made: (directory id, title), in the project list's order.
pub(crate) fn made_projects(state: &AppState, bot: &str) -> Vec<(Option<String>, String)> {
    state
        .projects
        .items
        .iter()
        .filter(|item| item.made_by.as_deref() == Some(bot))
        .map(|item| {
            let directory = state
                .projects
                .registered
                .iter()
                .find(|directory| directory.record_id == Some(item.id as i64))
                .map(|directory| directory.id.clone());
            (directory, item.title.clone())
        })
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
enum Ask {
    Discard,
    /// Deleting a bot that made projects: keep them or delete them too.
    Delete,
}

/// The bot page. The caller has handed it the draft (`bots::open_page`, or the
/// phone's `open_create` / `open_edit`) and remounts it when the draft is
/// replaced, so its baseline is the draft it opened with.
#[component]
pub(crate) fn BotPage(
    app: Signal<AppState>,
    connections: Connections,
    compact: bool,
    on_close: EventHandler<()>,
    on_link: EventHandler<Link>,
) -> Element {
    let connection = try_consume_context::<crate::features::session::Connection>();
    let baseline = use_hook(|| app.peek().bots.draft.clone());
    let editing_id = use_hook(|| app.peek().bots.editing.clone());
    let editing = editing_id.is_some();
    let mut avatar_busy = use_signal(|| false);
    let mut ask = use_signal(|| None::<Ask>);
    let mut tab = use_signal(|| 0usize);
    let mut tagging = use_signal(|| false);
    let mut previewing = use_signal(|| false);
    let mut stack_saved = use_signal(|| false);
    let mut leave = use_signal(|| None::<EventHandler<()>>);
    let secret_source = use_hook(move || run_view::capture(app));
    let secret_names = use_signal(SecretNames::default);
    // Bumped by "New secret…": the bot's own secrets open a new one.
    let mut new_secret = use_signal(|| 0u32);
    use_effect({
        let source = secret_source.clone();
        move || read_secret_names(source.clone(), secret_names)
    });
    // What deleting takes with it, for the confirm.
    let mut belongings = use_signal(|| None::<Result<BotBelongings, ()>>);
    use_hook({
        let connection = connection.clone();
        let id = editing_id.clone();
        move || {
            if let Some(id) = id {
                spawn(async move {
                    let result = bots::belongings(connection, id).await.map_err(|_| ());
                    if belongings.try_peek().is_ok() {
                        belongings.set(Some(result));
                    }
                });
            }
        }
    });
    // Hooks scoped to it; the row shows only when there are some.
    let mut hooks = use_signal(|| 0u64);
    use_hook({
        let connection = connection.clone();
        let id = editing_id.clone();
        move || {
            if let Some(id) = id {
                spawn(async move {
                    if let Ok(count) = bots::hook_count(connection, id).await {
                        if hooks.try_peek().is_ok() {
                            hooks.set(count);
                        }
                    }
                });
            }
        }
    });
    // The chats it started.
    let started = use_signal(StartedChats::default);
    let now = crate::features::attention::needs::use_run_clock(move || {
        started
            .peek()
            .rows
            .iter()
            .filter_map(|chat| chat.running_since)
            .max()
    });
    use_hook({
        let connection = connection.clone();
        let id = editing_id.clone();
        move || {
            if let Some(id) = id {
                read_started_chats(connection, id, started);
            }
        }
    });
    // Its schedules: the Runs list and the hero's next run.
    let bot_schedules = crate::features::schedules::use_bot_schedules(app, editing_id.clone());
    let live = try_consume_context::<crate::features::attention::Live>();
    let commit_connection = connection.clone();
    let auto = use_autosave(
        move |_| {
            let state = app.peek();
            let name = state.bots.draft.name.trim();
            FieldProblems::default()
                .check("name", name.is_empty(), "Give this bot a name.")
                .check(
                    "name",
                    name.chars().count() > 64,
                    "Use a name of 64 characters or fewer.",
                )
        },
        move |_| bots::autosave(app, commit_connection.as_ref()),
    );
    let saving_auto = editing.then_some(auto);
    // Leaving saves an added bot now; a new one with changes asks first.
    let back = use_callback(move |destination: EventHandler<()>| {
        if app.peek().bots.saving {
            return;
        }
        if editing {
            auto.flush();
            destination.call(());
        } else if app.peek().bots.draft != baseline {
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
    use_drop(move || {
        if let Some(settings) = settings {
            let mut slot = settings.detail_back;
            let owns_back = slot
                .try_peek()
                .is_ok_and(|entry| entry.is_some_and(|(owner, _)| owner == scope));
            if owns_back {
                slot.set(None);
            }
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

    let state = app.read();
    let draft = state.bots.draft.clone();
    let saved = editing_id
        .as_deref()
        .and_then(|id| state.bots.by_id(id))
        .cloned();
    let saving = state.bots.saving;
    let busy = saving || state.bots.reloading;
    let reloading = state.bots.reloading;
    let conflict = state.bots.save_conflict;
    let validation = setup::validate(&state, &draft);
    let problem = problem(&state, &draft);
    let epoch = state.bots.draft_epoch;
    let agents: Vec<DropdownOption> = state
        .configuration
        .as_ref()
        .map(|configuration| {
            configuration
                .agents
                .iter()
                .filter(|agent| agent.is_main_agent)
                .map(|agent| DropdownOption {
                    value: agent.id.clone(),
                    label: agent.name.clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    let (model, models) = setup::model_choices(&state, &draft);
    let effort = setup::effort(&state, &draft);
    let mut efforts: Vec<DropdownOption> = setup::efforts(&state, &draft)
        .iter()
        .map(|level| DropdownOption {
            value: level.label().to_owned(),
            label: level.label().to_owned(),
        })
        .collect();
    if efforts.is_empty() && !effort.is_empty() {
        efforts.push(DropdownOption {
            value: effort.clone(),
            label: effort.clone(),
        });
    }
    let projects = state.projects.registered.clone();
    let made = editing_id
        .as_deref()
        .map(|id| made_projects(&state, id))
        .unwrap_or_default();
    let feed = live.and_then(|live| live.feed.read().clone());
    let chat_rows: Vec<(BotStartedChat, Option<String>, bool)> = started
        .read()
        .rows
        .iter()
        .map(|chat| {
            let project = chat.project_id.and_then(|id| {
                state
                    .projects
                    .items
                    .iter()
                    .find(|item| item.id as i64 == id)
                    .map(|item| item.title.clone())
            });
            let running = usize::try_from(chat.chat_id).is_ok_and(|id| {
                crate::features::attention::sidebar_status(&state, live, feed.as_ref(), id, None)
                    == RowStatus::Working
            });
            (chat.clone(), project, running)
        })
        .collect();
    let running = editing_id
        .as_deref()
        .and_then(|bot| running_title(&state, live, feed.as_ref(), bot, &chat_rows));
    drop(state);

    let name = if draft.name.trim().is_empty() {
        saved
            .as_ref()
            .map_or_else(|| "This bot".to_owned(), |bot| bot.name.clone())
    } else {
        draft.name.trim().to_owned()
    };
    let title = saved
        .as_ref()
        .map_or_else(|| "New bot".to_owned(), |bot| bot.name.clone());
    let owner = editing_id.clone().map(StackOwner::Bot);
    let clock_now = crate::platform::clock::now_seconds();
    let status_line = editing_id
        .as_deref()
        .map(|bot| {
            bot_status(
                running.as_deref(),
                bot_schedules.next_run(bot),
                clock_now,
                crate::platform::clock::utc_offset_minutes(clock_now),
            )
        })
        .unwrap_or_default();

    if previewing() {
        if let Some(owner) = owner.clone() {
            let preview = rsx! { PromptPreview { app, owner, name: name.clone(), compact, on_close: move |_| previewing.set(false) } };
            if compact {
                return preview;
            }
            // Wide: it draws over the page, whose crumb closes it.
            return rsx! {
                DetailPage { title: title.clone(), hero: false, div {} }
                {preview}
            };
        }
    }

    // Projects.
    let project_name = |id: &str| {
        projects
            .iter()
            .find(|project| project.id == id)
            .map_or_else(|| id.to_owned(), |project| project.label.clone())
    };
    let made_ids: Vec<String> = made
        .iter()
        .filter_map(|(directory, _)| directory.clone())
        .collect();
    let addable_projects: Vec<MenuItem> = projects
        .iter()
        .filter(|project| {
            !made_ids.contains(&project.id)
                && !draft
                    .projects
                    .rows
                    .iter()
                    .any(|grant| grant.project_id == project.id)
        })
        .map(|project| MenuItem::new(project.id.clone(), project.label.clone()).icon("folder"))
        .collect();
    let made_sub = format!("Made by {name}");
    let remove_label = format!("Remove from {name}");

    // Secrets.
    let secrets_current = secret_source.runtime_current();
    let (saved_secrets, secrets_failed, secrets_pending, can_load_secrets) = {
        let list = secret_names.read();
        (
            if secrets_current {
                list.names.clone()
            } else {
                Vec::new()
            },
            secrets_current && list.failed,
            list.pending,
            secrets_current && (list.failed || list.after.is_some()),
        )
    };
    let addable_secrets: Vec<MenuItem> = saved_secrets
        .iter()
        .filter(|(id, _)| !draft.secrets.iter().any(|grant| &grant.id == id))
        .map(|(id, name)| MenuItem::new(id.clone(), name.clone()).icon("key"))
        // A saved bot can also have secrets of its own.
        .chain(editing.then(|| MenuItem::new(NEW_SECRET, "New secret…").icon("key")))
        .collect();

    // Hero.
    let on_name = EventHandler::new(move |value: String| {
        apply(app, saving_auto, true, |draft| draft.name = value)
    });
    let lead = rsx! {
        crate::features::avatars::AvatarEditor { key: "{epoch}", app, value: draft.icon.clone(), disabled: busy, square: true,
            placeholder: rsx! { BotAvatar { seed: draft.avatar_seed.clone(), id: editing_id.clone().unwrap_or_default(), size: 40 } },
            on_busy: move |value: bool| avatar_busy.set(value),
            on_change: move |value: String| apply(app, saving_auto, false, |draft| {
                draft.icon = if value == "agent" { String::new() } else { value };
            }) }
    };
    let tag = draft.tag.clone().filter(|tag| !tag.trim().is_empty());
    let chips = tag.clone().map(|tag| rsx! {
        Button { r#type: "button", class: "sk-chip bd-tag", title: "Edit tag", onclick: move |_| tagging.set(true), "{tag}" }
    });
    let mut menu = vec![DetailAction::new(
        if tag.is_some() { "Edit tag" } else { "Add tag" },
        EventHandler::new(move |_| tagging.set(true)),
    )
    .icon("tag")];
    let description = match belongings() {
        Some(Ok(goes)) => bots::removal_text(&goes),
        _ => "Its chats stay. It stops answering.".to_owned(),
    };
    let mut delete = {
        let connection = connection.clone();
        let id = editing_id.clone();
        move |projects: BotProjectDeletion| {
            ask.set(None);
            if let Some(id) = id.clone() {
                bots::remove(app, connection.as_ref(), id, projects);
                on_close.call(());
            }
        }
    };
    if let Some(bot) = saved.clone() {
        let mut delete = delete.clone();
        let asks = !made.is_empty();
        let action = DetailAction::new(
            format!("Delete {}", bot.name),
            EventHandler::new(move |_| {
                if asks {
                    ask.set(Some(Ask::Delete));
                } else {
                    delete(BotProjectDeletion::KeepProjects);
                }
            }),
        )
        .icon("trash");
        // A bot that made projects asks what happens to them instead.
        menu.push(if asks {
            action.red()
        } else {
            action.danger(
                format!("Delete {}?", bot.name),
                description.clone(),
                "Delete",
            )
        });
    }

    // Overview.
    let open_prompt = (!compact).then(|| {
        EventHandler::new(move |id: String| {
            auto.flush();
            dioxus::router::navigator().push(crate::routes::AppRoute::SettingsDetail {
                section: "prompts".into(),
                item: id,
            });
        })
    });
    let ping = EventHandler::new(move |_| {
        stack_saved.set(true);
        spawn(async move {
            futures_timer::Delay::new(std::time::Duration::from_millis(autosave::SAVED_MS)).await;
            if stack_saved.try_peek().is_ok() {
                stack_saved.set(false);
            }
        });
    });
    let stack = rsx! {
        PromptStackEditor { app, owner: owner.clone(), name: name.clone(), own: draft.instructions.clone(), disabled: busy,
            on_own: move |value: String| apply(app, saving_auto, true, |draft| draft.instructions = value),
            on_own_done: move |_| auto.flush(),
            on_saved: ping, on_preview: move |_| previewing.set(true), on_library: open_prompt }
    };
    let chats_section = (!chat_rows.is_empty()).then(|| {
        let count = chat_rows.len();
        let (more, pending) = {
            let list = started.read();
            (list.next.is_some(), list.pending)
        };
        let bot_id = editing_id.clone().unwrap_or_default();
        let more_connection = connection.clone();
        let more_id = bot_id.clone();
        rsx! {
            section { aria_label: "Chats",
                div { class: "sk-section-head", h2 { "Chats" span { class: "sk-count", "{count}" } } }
                div { class: "sk-card",
                    for (chat, project, running) in chat_rows.clone() {
                        SkRow { key: "{chat.chat_id}", title: chat.title.clone(),
                            meta: started_chat_meta(project, running, chat.queued, chat.running_since, parse_timestamp(&chat.updated_at), now),
                            leading: rsx! { span { class: "sk-row-icon", BotMark { bots: vec![bot_id.clone()], size: 20, working: running } } },
                            end: running.then(|| rsx! { i { class: "k-spinner", role: "img", aria_label: "Running" } }),
                            onclick: { let chat_id = chat.chat_id; move |_| if let Ok(id) = usize::try_from(chat_id) {
                                auto.flush();
                                on_link.call(Link::Chat(id));
                            } } }
                    }
                }
                if more {
                    div { class: "sk-toolbar bot-add",
                        Button { r#type: "button", class: "sk-btn", disabled: pending,
                            onclick: move |_| read_started_chats(more_connection.clone(), more_id.clone(), started),
                            "Show more" }
                    }
                }
            }
        }
    });
    let pick_agent = move |id: String| {
        if !app.peek().bots.saving && !app.peek().bots.reloading {
            app.with_mut(|state| setup::select_agent(state, &id));
            if let Some(auto) = saving_auto {
                auto.change();
            }
        }
    };
    let pick_model = move |value: String| {
        if let Some((provider, model)) = parse_model_picker_value(&value) {
            if !app.peek().bots.saving && !app.peek().bots.reloading {
                app.with_mut(|state| setup::select_model(state, &provider, &model));
                if let Some(auto) = saving_auto {
                    auto.change();
                }
            }
        }
    };
    let pick_effort = move |value: String| {
        if !app.peek().bots.saving && !app.peek().bots.reloading {
            app.with_mut(|state| setup::select_effort(state, value));
            if let Some(auto) = saving_auto {
                auto.change();
            }
        }
    };
    let model_section = rsx! {
        SkSection { title: "Model",
            if compact {
                div { class: "sk-card",
                    Dropdown { aria_label: "Bot agent", row: Some("Agent".to_owned()), row_icon: Some("agent".to_owned()), value: draft.agent_id.clone(),
                        options: agents.clone(), placeholder: Some("Choose an agent".to_owned()), disabled: busy, on_change: pick_agent }
                    Dropdown { aria_label: "Bot model", row: Some("Model".to_owned()), row_icon: Some("brain".to_owned()), searchable: true, value: model.clone(),
                        options: models.clone(), placeholder: Some("Choose a model".to_owned()), disabled: busy, on_change: pick_model }
                    if !efforts.is_empty() {
                        Dropdown { aria_label: "Bot effort", row: Some("Effort".to_owned()), row_icon: Some("gauge".to_owned()), value: effort.clone(),
                            options: efforts.clone(), disabled: busy, on_change: pick_effort }
                    }
                }
            } else {
                SkCard {
                    SkRow { title: "Runs with", meta: "Agent, model and effort", icon: "brain",
                        end: rsx! { div { class: "bot-runs-with",
                            Dropdown { aria_label: "Bot agent", value: draft.agent_id.clone(), options: agents.clone(),
                                placeholder: Some("Agent".to_owned()), disabled: busy, on_change: pick_agent }
                            Dropdown { aria_label: "Bot model", searchable: true, value: model.clone(), options: models.clone(),
                                placeholder: Some("Model".to_owned()), disabled: busy, on_change: pick_model }
                            if !efforts.is_empty() {
                                Dropdown { aria_label: "Bot effort", value: effort.clone(), options: efforts.clone(), disabled: busy, on_change: pick_effort }
                            }
                        } }
                    }
                }
            }
            if let Some(problem) = problem { p { class: "sk-note bot-problem", role: "status", "{problem}" } }
        }
    };

    // Access.
    let projects_section = rsx! {
        SkSection { title: "Projects",
            div { class: "sk-card",
                // The projects it made lead; one it has no row for only opens its page.
                for (directory, title) in made.clone() {
                    GrantRow { key: "made-{title}-{directory:?}", title: title.clone(), made_by: editing_id.clone(), sub: made_sub.clone(), compact, disabled: busy,
                        open_label: "Open project",
                        on_open: directory.clone().map(|id| EventHandler::new(move |_| { auto.flush(); on_link.call(Link::Project(id.clone())); })) }
                }
                for grant in draft.projects.rows.iter().filter(|grant| !made_ids.contains(&grant.project_id)).cloned() {
                    GrantRow { key: "{grant.project_id}", title: project_name(&grant.project_id), compact, disabled: busy,
                        icon: "folder",
                        sub: "Works in its own copy",
                        open_label: "Open project",
                        on_open: { let id = grant.project_id.clone(); move |_| { auto.flush(); on_link.call(Link::Project(id.clone())); } },
                        remove_label: remove_label.clone(),
                        on_remove: { let id = grant.project_id.clone(); move |_| { let id = id.clone(); apply(app, saving_auto, false, move |draft| {
                            draft.projects.rows.retain(|row| row.project_id != id);
                        }) } } }
                }
                SkRow { title: "Any project", meta: "Copies any project it needs", icon: "layers",
                    end: rsx! { SkSwitch { label: "Any project", value: draft.projects.any_project,
                        disabled: busy, on_change: move |on: bool| apply(app, saving_auto, false, move |draft| draft.projects.any_project = on) } }
                }
                MenuButton { label: "Add project", row: true, items: addable_projects.clone(), disabled: busy || addable_projects.is_empty(),
                    on_pick: move |id: String| apply(app, saving_auto, false, move |draft| {
                        if !draft.projects.rows.iter().any(|row| row.project_id == id) {
                            draft.projects.rows.push(ProjectGrant::new(id));
                        }
                    }) }
            }
        }
    };
    let secrets_section = rsx! {
        SkSection { title: "Secrets",
            div { class: "sk-card",
                if let Some(id) = editing_id.clone() {
                    crate::features::secrets::SecretsSettingsPanel { key: "{id}", app, compact, bot: id, create: new_secret, show_empty: draft.secrets.is_empty() }
                }
                for secret in draft.secrets.clone() {
                    GrantRow { key: "{secret.id}", title: saved_secrets.iter().find(|(id, _)| id == &secret.id).map_or_else(|| secret.id.clone(), |(_, name)| name.clone()),
                        icon: "key", mono: true, sub: "Yours", compact, disabled: busy,
                        remove_label: remove_label.clone(),
                        on_remove: { let id = secret.id.clone(); move |_| { let id = id.clone(); apply(app, saving_auto, false, move |draft| {
                            draft.secrets.retain(|entry| entry.id != id);
                        }) } } }
                }
                if draft.secrets.is_empty() && !editing { p { class: "sk-empty-line", "No secrets yet" } }
                if secrets_failed { p { role: "alert", class: "sk-alert", "Couldn't load the full list of saved secrets." } }
                if !editing && saved_secrets.is_empty() && !secrets_pending && !can_load_secrets {
                    SkRow { title: "Add a secret under Secrets", icon: "plus", onclick: move |_| on_link.call(Link::Secrets) }
                } else {
                    MenuButton { label: "Add secret", row: true, items: addable_secrets.clone(), disabled: busy || addable_secrets.is_empty(),
                        on_pick: move |secret: String| if secret == NEW_SECRET { new_secret += 1 } else {
                            apply(app, saving_auto, false, move |draft| if !draft.secrets.iter().any(|grant| grant.id == secret) { draft.secrets.push(SecretGrant { id: secret }); })
                        } }
                }
            }
            if can_load_secrets {
                div { class: "sk-toolbar bot-add",
                    Button { r#type: "button", class: "sk-btn", disabled: secrets_pending,
                        onclick: move |_| read_secret_names(secret_source.clone(), secret_names),
                        if secrets_failed { "Retry" } else { "Load more" } }
                }
            }
        }
    };
    let channels_section = saved.clone().map(|bot| {
        rsx! {
            BotConnections { app, connections, bot_id: bot.id.clone(), bot_name: bot.name.clone() }
        }
    });
    let browser_section = rsx! {
        SkSection { title: "Browser",
            SkCard {
                SkRow { title: "Uses its browser", meta: "Opens sites, signs in and fills forms", icon: "window",
                    end: rsx! { SkSwitch { label: "Uses its browser", value: draft.browser, disabled: busy,
                        on_change: move |on: bool| apply(app, saving_auto, false, move |draft| draft.browser = on) } } }
            }
        }
    };

    // Runs.
    let runs_section = rsx! { WhereItRuns { app, engine: draft.engine.clone(), risky: draft.ask_first.contains(&BotScope::Commands),
    compact, disabled: busy, auto: saving_auto, hooks: hooks(), on_link } };
    let schedules_section = saved.as_ref().map(|bot| rsx! {
        crate::features::schedules::BotScheduleList { app, schedules: bot_schedules, bot: bot.id.clone(),
            seed: crate::features::schedules::bot_seed(bot), desktop: !compact }
    });

    let status = rsx! {
        if conflict {
            p { class: "sk-alert", role: "status", "This bot changed elsewhere. Reload to see the latest version (this discards your edits)." }
            div { class: "sk-toolbar",
                Button { r#type: "button", class: "sk-btn", disabled: busy,
                    onclick: { let connection = connection.clone(); move |_| bots::reload(app, connection.as_ref()) },
                    if reloading { "Reloading…" } else { "Reload saved bot" } }
            }
        } else if let Some(message) = validation.filter(|_| editing || !draft.name.trim().is_empty()) {
            p { class: "sk-alert", role: "status", "{message}" }
        }
    };

    let save_connection = connection.clone();
    let footer = (!editing).then(|| rsx! {
        if !compact {
            span { class: "grow" }
            Button { r#type: "button", class: "sk-btn sk-cancel", disabled: saving, onclick: move |_| close(()), "Cancel" }
        }
        Button { r#type: "button", class: "sk-btn sk-form-action primary",
            disabled: busy || validation.is_some() || avatar_busy() || conflict,
            onclick: move |_| bots::save(app, save_connection.as_ref()),
            if saving { "Adding…" } else { "Add bot" } }
    });
    let flush = EventHandler::new(move |_| auto.flush());
    let name_placeholder = if editing { "Name" } else { "Name your bot" }.to_owned();
    let page_saved = auto.saved() || stack_saved();
    let page = if compact {
        rsx! {
            PhoneDetailPage { title, on_back: close, focus_back: true, lead, name: Some(draft.name.clone()), name_placeholder, on_name, subtitle: status_line.clone(), chips,
                menu, saved: page_saved, on_flush: flush, footer,
                {stack} {chats_section} {model_section} {projects_section} {secrets_section} {channels_section} {browser_section}
                {runs_section} {schedules_section} {status}
            }
        }
    } else {
        let tab_now = tab();
        rsx! {
            DetailPage { title, lead, name: Some(draft.name.clone()), name_placeholder, on_name, subtitle: status_line.clone(), chips,
                menu, saved: page_saved, on_flush: flush, footer,
                tabs: TABS.to_vec(), tab: tab_now, on_tab: move |index: usize| { auto.flush(); tab.set(index) },
                match tab_now {
                    0 => rsx! { {stack} {chats_section} {model_section} },
                    1 => rsx! { {projects_section} {secrets_section} {channels_section} {browser_section} },
                    _ => rsx! { {runs_section} {schedules_section} },
                }
                {status}
            }
        }
    };
    rsx! {
        div { class: "bot-page-keys",
            onkeydown: move |event: KeyboardEvent| {
                // Wide Settings closes a saved bot through its own Back; the phone page here.
                if (compact || !editing) && event.key() == Key::Escape && !event.is_composing() && event.default_action_enabled() {
                    event.prevent_default();
                    event.stop_propagation();
                    back.call(on_close);
                }
            },
            style { dangerous_inner_html: crate::components::shared::avatar::STYLE }
            style { dangerous_inner_html: crate::features::prompts::STYLE }
            {page}
        }
        if tagging() {
            TagModal { compact, value: draft.tag.clone().unwrap_or_default(),
                on_done: move |value: String| {
                    tagging.set(false);
                    let value = value.trim().to_owned();
                    apply(app, saving_auto, false, move |draft| draft.tag = (!value.is_empty()).then_some(value));
                } }
        }
        if ask() == Some(Ask::Delete) {
            DeleteMadeModal { compact, bot: saved.as_ref().map_or_else(String::new, |bot| bot.name.clone()),
                description: description.clone(), made: made.iter().map(|(_, title)| title.clone()).collect::<Vec<_>>(),
                on_pick: move |projects: BotProjectDeletion| delete(projects),
                on_cancel: move |_| ask.set(None) }
        }
        if ask() == Some(Ask::Discard) {
            crate::features::dialogs::ConfirmSettingsActionDialog {
                title: "Discard this bot?".to_owned(),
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
        }
    }
}

/// Deleting a bot that made projects: keep them as yours, or take them off
/// your project list with it. Their folders stay on disk either way.
#[component]
fn DeleteMadeModal(
    compact: bool,
    bot: String,
    description: String,
    made: Vec<String>,
    on_pick: EventHandler<BotProjectDeletion>,
    on_cancel: EventHandler<()>,
) -> Element {
    let words = delete_made_words(&made);
    rsx! {
        SettingsModal { title: "Delete {bot}?", subtitle: "{description} It made {words.made}.", open: true, compact,
            on_close: move |_| on_cancel.call(()),
            footer: rsx! {
                span { class: "grow" }
                Button { r#type: "button", class: "sk-btn sk-cancel", onclick: move |_| on_cancel.call(()), "Cancel" }
            },
            div { class: "sk-card",
                SkRow { title: words.keep.clone(), meta: words.keep_meta.clone(), icon: "folder", onclick: move |_| on_pick.call(BotProjectDeletion::KeepProjects) }
                SkRow { title: words.delete.clone(), meta: words.delete_meta.clone(), icon: "trash", onclick: move |_| on_pick.call(BotProjectDeletion::DeleteProjects) }
            }
        }
    }
}

/// The words of the choice when a bot that made projects is deleted.
#[derive(Debug, PartialEq)]
pub(crate) struct DeleteMadeWords {
    pub(crate) keep: String,
    pub(crate) keep_meta: String,
    pub(crate) delete: String,
    pub(crate) delete_meta: String,
    /// What it made: the project's name, or "2 projects".
    pub(crate) made: String,
}

pub(crate) fn delete_made_words(made: &[String]) -> DeleteMadeWords {
    if let [one] = made {
        DeleteMadeWords {
            keep: format!("Keep {one}"),
            keep_meta: "It becomes yours".to_owned(),
            delete: format!("Delete {one} too"),
            delete_meta: "Its folder stays on disk".to_owned(),
            made: one.clone(),
        }
    } else {
        DeleteMadeWords {
            keep: "Keep its projects".to_owned(),
            keep_meta: "They become yours".to_owned(),
            delete: "Delete its projects too".to_owned(),
            delete_meta: "Their folders stay on disk".to_owned(),
            made: format!("{} projects", made.len()),
        }
    }
}

/// "A word or two beside its name here."
#[component]
fn TagModal(compact: bool, value: String, on_done: EventHandler<String>) -> Element {
    let mut text = use_signal(|| value.clone());
    rsx! {
        SettingsModal { title: "Tag", subtitle: "A word or two beside its name here", open: true, compact,
            on_close: move |_| on_done.call(text.peek().clone()),
            footer: rsx! {
                span { class: "grow" }
                Button { r#type: "button", class: "sk-btn sk-form-action primary", onclick: move |_| on_done.call(text.peek().clone()), "Done" }
            },
            SkField { label: "Tag",
                Input { class: "sk-input", placeholder: "Support, Research…", maxlength: "24", value: text(),
                    oninput: move |event: FormEvent| text.set(event.value()),
                    onkeydown: move |event: KeyboardEvent| if event.key() == Key::Enter && !event.is_composing() {
                        event.prevent_default();
                        on_done.call(text.peek().clone());
                    } }
            }
        }
    }
}

fn edit_engine(
    app: Signal<AppState>,
    auto: Option<Autosave>,
    typed: bool,
    change: impl FnOnce(&mut EngineConfig),
) {
    apply(app, auto, typed, |draft| change(&mut draft.engine));
}

/// Where it runs: the engine, only its own switches and numbers, asking before
/// risky commands, then the engine's typed fields under the card.
#[component]
fn WhereItRuns(
    app: Signal<AppState>,
    engine: EngineConfig,
    risky: bool,
    compact: bool,
    disabled: bool,
    auto: Option<Autosave>,
    /// Hooks scoped to this bot.
    #[props(default)]
    hooks: u64,
    on_link: EventHandler<Link>,
) -> Element {
    let kinds: Vec<DropdownOption> = setup::ENGINE_KINDS
        .iter()
        .map(|kind| DropdownOption {
            value: (*kind).to_owned(),
            label: engine_label(kind).to_owned(),
        })
        .collect();
    let pick = move |kind: String| {
        edit_engine(app, auto, false, |engine| {
            if engine.kind() != kind {
                *engine = setup::new_engine(&kind);
            }
        })
    };
    let runs_on = if compact {
        rsx! { Dropdown { aria_label: "Where it runs", row: Some("Runs on".to_owned()), row_icon: Some("laptop".to_owned()),
        value: engine.kind().to_owned(), options: kinds, disabled, on_change: pick } }
    } else {
        rsx! { SkRow { title: "Runs on", icon: "laptop",
        end: rsx! { div { class: "sk-control", Dropdown { aria_label: "Where it runs", value: engine.kind().to_owned(), options: kinds, disabled, on_change: pick } } } } }
    };
    let network = |network: bool| {
        rsx! {
            SkRow { title: "Network", icon: "network",
                end: rsx! { SkSwitch { label: "Network", value: network, disabled,
                    on_change: move |on: bool| edit_engine(app, auto, false, move |engine| match engine {
                        EngineConfig::Sandbox { network } | EngineConfig::Container { network, .. } => *network = on,
                        _ => {}
                    }) } } }
        }
    };
    let rows = match engine.clone() {
        EngineConfig::Host => rsx! {},
        EngineConfig::Sandbox { network: on } => network(on),
        EngineConfig::Container {
            network: on,
            desktop,
            ..
        } => rsx! {
            {network(on)}
            SkRow { title: "Desktop", meta: "Desktop starts when needed, stops when idle", icon: "monitor",
                end: rsx! { SkSwitch { label: "Desktop", value: desktop, disabled,
                    on_change: move |on: bool| edit_engine(app, auto, false, move |engine| if let EngineConfig::Container { desktop, .. } = engine { *desktop = on; }) } } }
        },
        EngineConfig::VirtualMachine {} => rsx! {},
    };
    rsx! {
        SkSection { title: "Where it runs",
            div { class: "sk-card",
                {runs_on}
                {rows}
                SkRow { title: "Ask before risky commands", meta: RISKY, icon: "shield",
                    end: rsx! { SkSwitch { label: "Ask before risky commands", value: risky, disabled,
                        on_change: move |on: bool| apply(app, auto, false, move |draft| draft.set_command_ask(on)) } } }
                if hooks > 0 {
                    SkRow { title: "Hooks", meta: hooks_meta(hooks), icon: "bolt",
                        onclick: move |_| { if let Some(auto) = auto { auto.flush() } on_link.call(Link::Hooks) } }
                }
            }
        }
    }
}

/// "2 for this bot" under the Hooks row.
pub(crate) fn hooks_meta(count: u64) -> String {
    format!("{count} for this bot")
}

/// The list's line under a bot: what it last said, or where it runs.
pub(crate) fn engine_summary(engine: &EngineConfig) -> &'static str {
    engine_label(engine.kind())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_a_bot_that_made_projects_names_them() {
        let one = delete_made_words(&["Garden log".to_owned()]);
        assert_eq!(one.keep, "Keep Garden log");
        assert_eq!(one.delete, "Delete Garden log too");
        assert_eq!(one.delete_meta, "Its folder stays on disk");
        assert_eq!(one.made, "Garden log");
        let two = delete_made_words(&["a".to_owned(), "b".to_owned()]);
        assert_eq!(two.keep, "Keep its projects");
        assert_eq!(two.keep_meta, "They become yours");
        assert_eq!(two.made, "2 projects");
    }

    #[test]
    fn the_hooks_row_counts_this_bots_hooks() {
        assert_eq!(hooks_meta(2), "2 for this bot");
    }

    #[test]
    fn the_hero_says_what_it_runs_now_else_when_it_runs_next() {
        let now = 1_800_000_000 - 1_800_000_000 % 86_400 + 8 * 3_600;
        assert_eq!(
            bot_status(Some("Morning price check"), Some(now + 60), now, 0),
            "Running, Morning price check"
        );
        assert_eq!(
            bot_status(None, Some(now + 3_600), now, 0),
            "Idle, next run today 9:00"
        );
        assert_eq!(
            bot_status(None, Some(now + 86_400 - 3_600), now, 0),
            "Idle, next run tomorrow 7:00"
        );
        assert_eq!(bot_status(None, None, now, 0), "Idle");
    }

    #[test]
    fn a_started_chat_reads_its_project_then_running_or_when() {
        let now = 1_800_000_000;
        assert_eq!(
            started_chat_meta(
                Some("Garden".into()),
                true,
                false,
                Some(now - 120),
                Some(now - 600),
                now
            ),
            "Garden · Running · 2m"
        );
        assert_eq!(
            started_chat_meta(
                Some("Garden".into()),
                true,
                false,
                None,
                Some(now - 600),
                now
            ),
            "Garden · Running"
        );
        assert_eq!(
            started_chat_meta(
                Some("Garden".into()),
                true,
                true,
                None,
                Some(now - 600),
                now
            ),
            "Garden · Queued"
        );
        // A queue read before the run started never outlives it.
        assert_eq!(
            started_chat_meta(
                Some("Garden".into()),
                true,
                true,
                Some(now - 120),
                None,
                now
            ),
            "Garden · Running · 2m"
        );
        assert_eq!(
            started_chat_meta(
                Some("Garden".into()),
                false,
                true,
                None,
                Some(now - 600),
                now
            ),
            "Garden · 10m ago"
        );
        assert_eq!(
            started_chat_meta(
                Some("Garden".into()),
                false,
                false,
                None,
                Some(now - 600),
                now
            ),
            "Garden · 10m ago"
        );
        assert_eq!(
            started_chat_meta(None, false, false, None, Some(now - 7_200), now),
            "2h ago"
        );
        assert_eq!(started_chat_meta(None, false, false, None, None, now), "");
    }
}
