//! A bot chat's list tabs, desktop and phone alike (mock workbench/bot/PlaceLists.svelte):
//! the chats the bot opened (Running, then Recent), its projects, and its
//! schedules. They are built from the Settings kit's rows, so they read like
//! every other list; a list with nothing in it says so on one muted line.
use super::{state, Scope, Tool};
use crate::components::shared::avatar::{BotAvatar, BotMark};
use crate::features::attention::Live;
use crate::features::settings::bots::grants::GrantRow;
use crate::features::settings::kit::{MenuButton, MenuItem, SkCard, SkRow, SkSection, SkSwitch};
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;
use kanto_contracts::attention::AttentionFeed;
use kanto_contracts::bots::{
    BotEvent, BotEventCursor, BotEventKind, BotProjects, BotStartedChat, ProjectGrant,
};
use kanto_frontend_shared::presentation::{relative_time::parse_timestamp, row_status::RowStatus};

const STYLE: &str = include_str!("place.css");

/// The bots whose place the selected chat's panel shows: a bot chat's members,
/// or the bot that started a chat in one of your projects. Empty for any other chat.
pub(crate) fn place_bots(state: &AppState) -> Vec<String> {
    if let Some(chat) = crate::features::conversations::botchat::of(state) {
        return chat.ids;
    }
    let history = &state.chat.history;
    (state.chat.selected_chat != 0 && history.chat == state.chat.selected_chat as i64)
        .then(|| history.started_by.clone())
        .flatten()
        .into_iter()
        .collect()
}

/// Whose place shows: the face you picked, else (in a group) a member that
/// needs you here, else the one that spoke last, else the first.
pub(crate) fn who(
    state: &AppState,
    bots: &[String],
    picked: Option<&str>,
    feed: Option<&AttentionFeed>,
) -> Option<String> {
    let member = |id: &str| bots.iter().any(|bot| bot == id);
    if let Some(picked) = picked.filter(|picked| member(picked)) {
        return Some(picked.to_owned());
    }
    if bots.len() < 2 {
        return bots.first().cloned();
    }
    let chat = state.chat.selected_chat as i64;
    feed.and_then(|feed| {
        feed.rows.iter().find_map(|row| {
            (!row.seen && row.chat_id == Some(chat))
                .then(|| row.bot_id.clone())
                .flatten()
                .filter(|bot| member(bot))
        })
    })
    .or_else(|| {
        let senders = &state.chat.history.senders;
        state
            .chat
            .messages
            .iter()
            .rev()
            .find_map(|message| senders.get(&message.id).filter(|bot| member(bot)).cloned())
    })
    .or_else(|| bots.first().cloned())
}

fn bot_name(state: &AppState, id: &str) -> String {
    state
        .bots
        .by_id(id)
        .map_or_else(|| id.to_owned(), |bot| bot.name.clone())
}

/// The faces at the start of the panel's tab row. A group: a radio group that
/// picks whose place shows. A chat a bot started in your project: its one face,
/// which opens its page. A one-bot chat shows none; the chat is already its.
#[component]
pub(super) fn Faces(
    app: Signal<AppState>,
    scope: Scope,
    pane: u64,
    bots: Vec<String>,
    who: String,
    /// Its own chat or group: the face only picks; else it opens the bot's page.
    own: bool,
    disabled: bool,
    phone: bool,
) -> Element {
    let names: Vec<String> = {
        let state = app.read();
        bots.iter().map(|id| bot_name(&state, id)).collect()
    };
    if bots.len() < 2 {
        let (Some(id), Some(name)) = (bots.first().cloned(), names.first().cloned()) else {
            return rsx! {};
        };
        if own {
            return rsx! {};
        }
        let size = if phone { 20 } else { 22 };
        let open_id = id.clone();
        return rsx! {
            Div { class: if phone { "workbench-who-phone" } else { "workbench-who" },
                Button { class: "workbench-who-face", r#type: "button", disabled,
                    aria_label: "Open {name}\u{2019}s page", title: "Open {name}\u{2019}s page",
                    onclick: move |_| crate::features::conversations::botchat::open_bot(app, &open_id, phone),
                    BotAvatar { id: id, size, badge: false }
                }
            }
        };
    }
    let face_id = move |index: usize| format!("workspace-{pane}-who-{index}");
    let pick = move |scope: &Scope, id: &str| {
        let mut app = app;
        let mut state = app.write();
        if let Some(entry) = state.workspace.get_mut(scope) {
            entry.who = Some(id.to_owned());
        }
    };
    let count = bots.len();
    rsx! {
        Div { class: if phone { "phone-tool-who" } else { "workbench-who" }, role: "radiogroup", aria_label: "Whose place",
            for (index, (id, name)) in bots.iter().cloned().zip(names).enumerate() {
                {
                    let checked = id == who;
                    let (click_scope, key_scope) = (scope.clone(), scope.clone());
                    let click_id = id.clone();
                    let keys = bots.clone();
                    rsx! {
                        Button { key: "{id}", id: face_id(index), class: "workbench-who-face", r#type: "button", role: "radio",
                            aria_checked: checked.to_string(), aria_label: "{name}", title: "{name}", disabled,
                            tabindex: if checked { "0" } else { "-1" },
                            onclick: move |_| pick(&click_scope, &click_id),
                            onkeydown: move |event: KeyboardEvent| {
                                let step = match event.key() {
                                    Key::ArrowRight | Key::ArrowDown => 1,
                                    Key::ArrowLeft | Key::ArrowUp => count - 1,
                                    _ => return,
                                };
                                event.prevent_default();
                                let next = (index + step) % count;
                                pick(&key_scope, &keys[next]);
                                crate::primitives::focus::current().request(&face_id(next));
                            },
                            BotAvatar { id: id.clone(), size: 22, badge: false }
                            if phone { span { "{name}" } }
                        }
                    }
                }
            }
        }
    }
}

/// One list tab of the bot whose place shows.
#[component]
pub(super) fn PlaceList(
    app: Signal<AppState>,
    tool: Tool,
    who: String,
    disabled: bool,
    phone: bool,
    on_load_chat: EventHandler<usize>,
) -> Element {
    rsx! {
        style { dangerous_inner_html: include_str!("../../../assets/settings-kit.css") }
        style { dangerous_inner_html: include_str!("../../../assets/settings-bots.css") }
        style { dangerous_inner_html: STYLE }
        Div { class: "settings-release bot-place-list", "data-compact": phone.to_string(),
            div { class: "sk-page",
                match tool {
                    Tool::Chats => rsx! { Chats { app, who, disabled, on_load_chat } },
                    Tool::Projects => rsx! { Projects { app, who, disabled, phone, on_load_chat } },
                    _ => rsx! { Activity { app, who, disabled, phone, on_load_chat } },
                }
            }
        }
    }
}

/// A started chat's state: working, needing you (it carries on meanwhile),
/// stopped on a failure or a limit, or done.
fn chat_state(
    state: &AppState,
    live: Option<Live>,
    feed: Option<&AttentionFeed>,
    chat: i64,
) -> RowStatus {
    usize::try_from(chat).map_or(RowStatus::Idle, |id| {
        crate::features::attention::sidebar_status(state, live, feed, id, None)
    })
}

fn running(status: RowStatus) -> bool {
    matches!(
        status,
        RowStatus::Working | RowStatus::Ask | RowStatus::Question
    )
}

#[derive(Default)]
struct Started {
    rows: Vec<BotStartedChat>,
    next: Option<i64>,
    read: bool,
    pending: bool,
}

#[component]
fn Chats(
    app: Signal<AppState>,
    who: String,
    disabled: bool,
    on_load_chat: EventHandler<usize>,
) -> Element {
    let connection = try_consume_context::<crate::features::session::Connection>();
    let live = use_hook(try_consume_context::<Live>);
    let mut started = use_signal(Started::default);
    let read_who = who.clone();
    let now = crate::features::attention::needs::use_run_clock(move || {
        started
            .peek()
            .rows
            .iter()
            .filter_map(|chat| chat.running_since)
            .max()
    });
    // A failed read shows nothing new; the next run event reads again.
    let read = use_callback(move |before: Option<i64>| {
        if started.peek().pending {
            return;
        }
        started.write().pending = true;
        let (connection, who) = (connection.clone(), read_who.clone());
        spawn(async move {
            let result = crate::features::bots::started_chats(connection, who, before).await;
            let Ok(mut list) = started.try_write() else {
                return;
            };
            list.pending = false;
            if let Ok(page) = result {
                if before.is_none() {
                    list.rows.clear();
                }
                list.rows.extend(page.chats);
                list.next = page.next_before;
                list.read = true;
            }
        });
    });
    // Read again when its runs move, so Running and Recent stay true.
    let runs = live.map(|live| live.runs);
    use_effect(move || {
        if let Some(runs) = runs {
            let _ = runs();
        }
        read.call(None);
    });
    let list = started.read();
    if !list.read {
        return rsx! {};
    }
    let state = app.read();
    let feed = live.and_then(|live| live.feed.read().clone());
    let rows: Vec<(BotStartedChat, RowStatus, String)> = list
        .rows
        .iter()
        .map(|chat| {
            let status = chat_state(&state, live, feed.as_ref(), chat.chat_id);
            let project = chat.project_id.and_then(|id| {
                state
                    .projects
                    .items
                    .iter()
                    .find(|item| item.id as i64 == id)
                    .map(|item| item.title.clone())
            });
            // The open chat's own page knows its start too.
            let since = chat.running_since.or_else(|| {
                let history = &state.chat.history;
                (history.chat == chat.chat_id)
                    .then_some(history.running_since)
                    .flatten()
            });
            let meta = crate::features::settings::bots::started_chat_meta(
                project,
                status == RowStatus::Working,
                chat.queued,
                since,
                parse_timestamp(&chat.updated_at),
                now,
            );
            (chat.clone(), status, meta)
        })
        .collect();
    let more = list.next;
    drop(state);
    drop(list);
    let row = move |(chat, status, meta): (BotStartedChat, RowStatus, String), who: String| {
        let id = chat.chat_id;
        let title = if chat.title.trim().is_empty() {
            "Untitled".to_owned()
        } else {
            chat.title.clone()
        };
        rsx! {
            SkRow { key: "{id}", title, meta, disabled,
                leading: rsx! { span { class: "sk-row-icon", BotMark { bots: vec![who], size: 20, working: status == RowStatus::Working } } },
                end: match status {
                    RowStatus::Working => rsx! { crate::components::shared::loading::LoadingMark { label: "Working" } },
                    RowStatus::Ask | RowStatus::Question => rsx! { span { class: "bot-place-needs", role: "img", aria_label: "Needs you" } },
                    RowStatus::Failed | RowStatus::Limited => rsx! { span { class: "sk-chip", "{status.label()}" } },
                    _ => rsx! {},
                },
                onclick: move |_| if let Ok(id) = usize::try_from(id) { on_load_chat.call(id) },
            }
        }
    };
    let (live_rows, recent): (Vec<_>, Vec<_>) = rows
        .into_iter()
        .partition(|(_, status, _)| running(*status));
    let empty = live_rows.is_empty() && recent.is_empty();
    rsx! {
        if !live_rows.is_empty() {
            SkSection { title: "Running",
                SkCard { for entry in live_rows { {row(entry, who.clone())} } }
            }
        }
        if !recent.is_empty() {
            SkSection { title: "Recent",
                SkCard { for entry in recent { {row(entry, who.clone())} } }
            }
        }
        if empty {
            SkCard { p { class: "sk-empty-line", "No chats yet" } }
        }
        if let Some(before) = more {
            div { class: "sk-toolbar",
                Button { r#type: "button", class: "sk-btn", disabled: started.read().pending,
                    onclick: move |_| read.call(Some(before)), "Load more" }
            }
        }
    }
}

/// Opens a project's own settings page.
fn open_project(id: String) {
    dioxus::router::navigator().push(crate::routes::AppRoute::SettingsDetail {
        section: "projects".into(),
        item: id,
    });
}

fn files_line(files: u32, added: u32, removed: u32) -> String {
    let word = if files == 1 { "file" } else { "files" };
    format!("{files} {word} in its copy, +{added} \u{2212}{removed}")
}

#[component]
fn Projects(
    app: Signal<AppState>,
    who: String,
    disabled: bool,
    phone: bool,
    on_load_chat: EventHandler<usize>,
) -> Element {
    let connection = try_consume_context::<crate::features::session::Connection>();
    let live = use_hook(try_consume_context::<Live>);
    let mut saving = use_signal(|| false);
    // This bot's copies, read again whenever any copy moves.
    let copies = {
        let (connection, who) = (connection.clone(), who.clone());
        use_resource(move || {
            if let Some(live) = live {
                let _ = live.changes.read();
            }
            crate::features::bots::copy_changes(connection.clone(), who.clone())
        })
    };
    let state = app.read();
    let Some(bot) = state.bots.by_id(&who).cloned() else {
        return rsx! { SkSection { title: "Has a copy of", SkCard { p { class: "sk-empty-line", "No projects yet" } } } };
    };
    let made = crate::features::settings::bots::made_projects(&state, &who);
    let registered = state.projects.registered.clone();
    drop(state);
    let name = bot.name.clone();
    let made_ids: Vec<String> = made
        .iter()
        .filter_map(|(directory, _)| directory.clone())
        .collect();
    let project_name = |id: &str| {
        registered
            .iter()
            .find(|project| project.id == id)
            .map_or_else(|| id.to_owned(), |project| project.label.clone())
    };
    let grants: Vec<(String, String)> = bot
        .projects
        .rows
        .iter()
        .filter(|grant| !made_ids.contains(&grant.project_id))
        .map(|grant| (grant.project_id.clone(), project_name(&grant.project_id)))
        .collect();
    let addable: Vec<MenuItem> = registered
        .iter()
        .filter(|project| {
            !made_ids.contains(&project.id)
                && !bot
                    .projects
                    .rows
                    .iter()
                    .any(|grant| grant.project_id == project.id)
        })
        .map(|project| MenuItem::new(project.id.clone(), project.label.clone()).icon("folder"))
        .collect();
    let copied = copies.read().clone().and_then(Result::ok);
    let changed: Vec<(String, String, Option<i64>)> = copied
        .unwrap_or_default()
        .into_iter()
        .filter(|change| change.bot_id == who && change.files > 0)
        .map(|change| {
            (
                project_name(&change.project_id),
                files_line(change.files, change.added, change.removed),
                change.chat_id,
            )
        })
        .collect();
    let busy = disabled || saving();
    let change = {
        let who = who.clone();
        move |edit: Box<dyn FnOnce(&mut BotProjects)>| {
            if *saving.peek() {
                return;
            }
            crate::features::bots::change_projects(app, connection.as_ref(), &who, saving, edit);
        }
    };
    let (on_any, on_add) = (change.clone(), change.clone());
    let remove_label = format!("Remove from {name}");
    rsx! {
        if !made.is_empty() {
            SkSection { title: "Made by {name}",
                SkCard {
                    for (directory, title) in made.clone() {
                        GrantRow { key: "made-{title}-{directory:?}", title: title.clone(), made_by: Some(who.clone()), compact: phone, disabled: busy,
                            open_label: "Open project",
                            on_open: directory.clone().map(|id| EventHandler::new(move |_| open_project(id.clone()))) }
                    }
                }
            }
        }
        SkSection { title: "Has a copy of",
            SkCard {
                for (id, title) in grants {
                    {
                        let remove = change.clone();
                        let (open_id, remove_id) = (id.clone(), id.clone());
                        rsx! {
                            GrantRow { key: "{id}", title, icon: "folder", compact: phone, disabled: busy,
                                open_label: "Open project", on_open: move |_| open_project(open_id.clone()),
                                remove_label: remove_label.clone(),
                                on_remove: move |_| {
                                    let id = remove_id.clone();
                                    remove(Box::new(move |projects: &mut BotProjects| projects.rows.retain(|row| row.project_id != id)));
                                } }
                        }
                    }
                }
                if bot.projects.rows.iter().all(|grant| made_ids.contains(&grant.project_id)) {
                    p { class: "sk-empty-line", "No projects yet" }
                }
                MenuButton { label: "Add project", row: true, items: addable.clone(), disabled: busy || addable.is_empty(),
                    on_pick: move |id: String| on_add(Box::new(move |projects: &mut BotProjects| {
                        if !projects.rows.iter().any(|row| row.project_id == id) {
                            projects.rows.push(ProjectGrant::new(id));
                        }
                    })) }
                SkRow { title: "Any project", meta: "Copies any project it needs", icon: "layers",
                    end: rsx! { SkSwitch { label: "Any project", value: bot.projects.any_project, disabled: busy,
                        on_change: move |on: bool| on_any(Box::new(move |projects: &mut BotProjects| projects.any_project = on)) } } }
            }
        }
        if !changed.is_empty() {
            SkSection { title: "In its copy",
                SkCard {
                    for (project, line, chat) in changed {
                        SkRow { key: "{project}", title: project.clone(), meta: line, icon: "file", disabled: disabled || chat.is_none(),
                            onclick: move |_| {
                                if let Some(id) = chat.and_then(|id| usize::try_from(id).ok()) {
                                    on_load_chat.call(id);
                                }
                            } }
                    }
                }
            }
        }
    }
}

#[component]
fn Activity(
    app: Signal<AppState>,
    who: String,
    disabled: bool,
    phone: bool,
    on_load_chat: EventHandler<usize>,
) -> Element {
    let schedules = crate::features::schedules::use_bot_schedules(app, Some(who.clone()));
    let bot = app.read().bots.by_id(&who).cloned();
    rsx! {
        if let Some(bot) = bot {
            crate::features::schedules::BotScheduleList { app, schedules, bot: who.clone(),
                seed: crate::features::schedules::bot_seed(&bot), desktop: !phone }
        } else {
            SkSection { title: "Schedules", SkCard { p { class: "sk-empty-line", "No schedules yet" } } }
        }
        Recent { who, disabled, on_load_chat }
    }
}

#[derive(Default)]
struct Events {
    rows: Vec<BotEvent>,
    next: Option<BotEventCursor>,
    pending: bool,
}

/// What an event says, in a few words.
fn event_title(event: &BotEvent) -> String {
    match event.kind {
        BotEventKind::RunStarted => "Started a run".to_owned(),
        BotEventKind::RunFinished => "Finished a run".to_owned(),
        BotEventKind::RunFailed => event.reason.as_ref().map_or_else(
            || "Run failed".to_owned(),
            |reason| format!("Failed: {reason}"),
        ),
        BotEventKind::ScheduleFired => event
            .schedule
            .as_ref()
            .map_or_else(|| "A schedule ran".to_owned(), |name| format!("{name} ran")),
        BotEventKind::Wrote => "Wrote a message".to_owned(),
    }
}

fn event_icon(kind: &BotEventKind) -> &'static str {
    match kind {
        BotEventKind::RunStarted => "bolt",
        BotEventKind::RunFinished => "check",
        BotEventKind::RunFailed => "x",
        BotEventKind::ScheduleFired => "calendar",
        BotEventKind::Wrote => "chat",
    }
}

/// "Pricing page · 5m ago", the mock's where and when.
fn event_meta(event: &BotEvent, now: i64) -> String {
    let when = crate::features::attention::needs::ago(event.at, now);
    [event.chat_title.trim(), when.as_str()]
        .into_iter()
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Activity's "Recent": what the bot did lately, each opening the chat it
/// happened in, 30 at a time. Nothing yet shows no section, as in the mock.
#[component]
fn Recent(who: String, disabled: bool, on_load_chat: EventHandler<usize>) -> Element {
    let connection = try_consume_context::<crate::features::session::Connection>();
    let live = use_hook(try_consume_context::<Live>);
    let mut events = use_signal(Events::default);
    // A failed read shows nothing new; the next run event reads again.
    let read = use_callback(move |before: Option<BotEventCursor>| {
        if events.peek().pending {
            return;
        }
        events.write().pending = true;
        let (connection, who) = (connection.clone(), who.clone());
        spawn(async move {
            let result = crate::features::bots::events(connection, who, before.clone()).await;
            let Ok(mut list) = events.try_write() else {
                return;
            };
            list.pending = false;
            if let Ok(page) = result {
                if before.is_none() {
                    list.rows.clear();
                }
                list.rows.extend(page.events);
                list.next = page.next;
            }
        });
    });
    let runs = live.map(|live| live.runs);
    use_effect(move || {
        if let Some(runs) = runs {
            let _ = runs();
        }
        read.call(None);
    });
    let list = events.read();
    if list.rows.is_empty() {
        return rsx! {};
    }
    let now = crate::platform::clock::now_seconds();
    let rows: Vec<(String, String, String, &'static str, i64)> = list
        .rows
        .iter()
        .map(|event| {
            (
                event.id.clone(),
                event_title(event),
                event_meta(event, now),
                event_icon(&event.kind),
                event.chat_id,
            )
        })
        .collect();
    let more = list.next.clone();
    let pending = list.pending;
    drop(list);
    rsx! {
        SkSection { title: "Recent",
            SkCard {
                for (id, title, meta, icon, chat) in rows {
                    SkRow { key: "{id}", title, meta, icon: icon.to_owned(), disabled,
                        onclick: move |_| if let Ok(id) = usize::try_from(chat) { on_load_chat.call(id) } }
                }
            }
        }
        if let Some(before) = more {
            div { class: "sk-toolbar",
                Button { r#type: "button", class: "sk-btn", disabled: pending,
                    onclick: move |_| read.call(Some(before.clone())), "Load more" }
            }
        }
    }
}

/// A list tab restored for a chat whose bot place is gone has nothing to show.
/// Only once the chat has loaded: a chat a bot started says so in its history.
pub(super) fn stale(state: &AppState, entry: &state::Entry, bots: &[String]) -> bool {
    bots.is_empty()
        && !state.chat.loading_chat
        && state.chat.selected_chat != 0
        && state.chat.history.chat == state.chat.selected_chat as i64
        && entry.tabs.iter().any(|tab| tab.tool.place())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::conversations::state::{ChatMessage, MessageRole};

    fn said(id: usize) -> ChatMessage {
        ChatMessage {
            attachments: Vec::new(),
            id,
            role: MessageRole::Assistant,
            content: "Hi".into(),
            plan_request: false,
            tool: None,
            persisted: true,
            reminder_names: Vec::new(),
        }
    }

    #[test]
    fn whose_place_is_the_pick_else_who_spoke_last_else_the_first() {
        let mut state = AppState::default();
        state.chat.selected_chat = 7;
        let bots = vec!["a".to_owned(), "b".to_owned()];
        assert_eq!(who(&state, &bots, None, None).as_deref(), Some("a"));
        state.chat.messages = vec![said(1), said(2)];
        state.chat.history.senders.insert(1, "a".into());
        state.chat.history.senders.insert(2, "b".into());
        assert_eq!(who(&state, &bots, None, None).as_deref(), Some("b"));
        assert_eq!(who(&state, &bots, Some("a"), None).as_deref(), Some("a"));
        // A pick that is no longer a member falls back.
        assert_eq!(who(&state, &bots, Some("gone"), None).as_deref(), Some("b"));
        assert_eq!(who(&state, &[], None, None), None);
    }

    #[test]
    fn the_lists_are_their_own_tools_and_a_files_line_has_no_dot_chain() {
        assert!(Tool::PLACES
            .iter()
            .all(|tool| tool.place() && !tool.repeats()));
        assert!(Tool::ALL.iter().all(|tool| !tool.place()));
        assert_eq!(files_line(1, 3, 2), "1 file in its copy, +3 −2");
    }
}
