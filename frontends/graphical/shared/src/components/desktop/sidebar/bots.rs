//! The wide sidebar's Bots view, like a chat app's list (the mock's Bots pane):
//! bots and group chats in one list, each a 64px row with the face, the name
//! and when its chat last moved, then the last words and the unread count. A
//! glowing dot after the name means it needs you. The ⋯ button (or a right
//! click) opens Edit and Delete for a bot, the chat menu for a group.
use super::icons::Icon;
use crate::components::shared::avatar::{AvatarHost, BotAvatar, BotCluster};
use crate::components::shared::sidebar::organize::Mark;
use crate::components::shared::sidebar::rise::Move;
use crate::components::shared::sidebar::row_time;
use crate::components::shared::sidebar::unread::UnreadPill;
use crate::features::attention::{sidebar_status, Live};
use crate::features::bots::latest::{row_detail, Latest, Thread};
use crate::features::conversations::menu::{Anchor, Menu};
use crate::models::AppState;
use crate::primitives::controls::Button;
use dioxus::prelude::*;
use kanto_contracts::attention::AttentionFeed;
use kanto_contracts::bots::Bot;
use kanto_frontend_shared::presentation::row_status::RowStatus;

/// What a Bots row is: one bot (with its own newest chat) or a group chat.
#[derive(Clone, PartialEq)]
pub(crate) enum Subject {
    Bot { id: String },
    Group { ids: Vec<String> },
}

#[derive(Clone, PartialEq)]
pub(crate) struct Row {
    pub subject: Subject,
    pub name: String,
    pub thread: Option<Thread>,
    pub status: RowStatus,
    pub selected: bool,
}

impl Row {
    pub(crate) fn key(&self) -> String {
        match &self.subject {
            Subject::Bot { id } => format!("bot:{id}"),
            Subject::Group { .. } => {
                format!("group:{}", self.thread.as_ref().map_or(0, |t| t.chat.id))
            }
        }
    }
}

/// The list's order: rows with a chat first, the one you last wrote to first;
/// ties keep the bots' own order, groups after them.
pub(crate) fn bot_rows(
    state: &AppState,
    latest: &Latest,
    live: Option<Live>,
    feed: Option<&AttentionFeed>,
    selected_chat: usize,
) -> Vec<Row> {
    let pending = state.bots.pending_chat_bot.as_deref();
    let bots = state.bots.items.iter().map(|bot: &Bot| {
        let thread = latest.threads.get(&bot.id).cloned();
        let chat = thread.as_ref().map_or(0, |thread| thread.chat.id);
        Row {
            subject: Subject::Bot { id: bot.id.clone() },
            name: bot.name.clone(),
            status: sidebar_status(state, live, feed, chat, Some(&bot.id)),
            selected: pending == Some(bot.id.as_str()) || (chat > 0 && chat == selected_chat),
            thread,
        }
    });
    let groups = latest.groups.iter().map(|group| Row {
        subject: Subject::Group {
            ids: group.bot_ids.clone(),
        },
        name: group.chat.title.clone(),
        status: sidebar_status(state, live, feed, group.chat.id, None),
        selected: group.chat.id == selected_chat,
        thread: Some(group.clone()),
    });
    let mut rows: Vec<Row> = bots.chain(groups).collect();
    if !crate::features::settings::general_preferences::bots_in_place() {
        sort_rows(&mut rows, &latest.asked);
    } else {
        rows.sort_by_key(|row| row.thread.is_none());
    }
    rows
}

/// Rows with a chat first, the one you last wrote to first (what a bot does on
/// its own never moves it). The sort is stable, so ties keep the bots' own
/// order with the groups after them. "Keep bots in place" skips the second
/// key: bots stay in their own order, groups after them.
fn sort_rows(rows: &mut [Row], asked: &std::collections::BTreeMap<String, i64>) {
    rows.sort_by_key(|row| {
        let at = asked.get(&row.key()).copied().unwrap_or(0);
        (row.thread.is_none(), std::cmp::Reverse(at))
    });
}

#[component]
pub(super) fn BotsPane(
    app: Signal<AppState>,
    now: Signal<i64>,
    selected_chat: usize,
    on_load_chat: EventHandler<usize>,
) -> Element {
    let latest = crate::features::bots::latest::use_latest(app);
    let latest = latest();
    let live = try_consume_context::<Live>();
    let feed = live.as_ref().and_then(|live| live.feed.read().clone());
    let state = app.read();
    let failed = state.bots.items.is_empty() && state.bots.read_failed;
    let loading = state.bots.items.is_empty() && state.bots.loading && !failed;
    let rows = bot_rows(&state, &latest, live, feed.as_ref(), selected_chat);
    drop(state);
    let empty = rows.is_empty() && !loading && !failed;
    let moving =
        crate::components::shared::sidebar::rise::use_rise(rows.iter().map(Row::key).collect());
    let now = now();
    rsx! {
        if loading { crate::components::shared::sidebar::browse::LoadingRows {} }
        for row in rows {
            BotRow { key: "{row.key()}", step: moving.get(&row.key()).copied(), row, now, on_load_chat }
        }
        if empty { div { class: "sidebar-empty", "No bots yet" } }
        Button { class: "new-bot-row", r#type: "button",
            onclick: move |_| crate::features::bots::open_settings(dioxus::router::navigator(), None),
            Icon { name: "plus" }
            span { class: "nav-label", "New bot" }
        }
    }
}

#[component]
fn BotRow(row: Row, step: Option<Move>, now: i64, on_load_chat: EventHandler<usize>) -> Element {
    let app = use_context::<Signal<AppState>>();
    let menu = try_consume_context::<Menu>();
    let working = row.status == RowStatus::Working;
    let attention = Mark::of(row.status) == Mark::Needs;
    let unread = if row.selected {
        0
    } else {
        row.thread.as_ref().map_or(0, |thread| thread.unread)
    };
    let when = row_time(
        row.thread.as_ref().and_then(|thread| thread.updated_at),
        now,
    );
    let bot = matches!(row.subject, Subject::Bot { .. });
    let detail = row_detail(row.thread.as_ref(), bot && working);
    let name = row.name.clone();
    let class = match (row.selected, unread > 0) {
        (true, _) => "sidebar-bot-row selected",
        (false, true) => "sidebar-bot-row unread",
        (false, false) => "sidebar-bot-row",
    };
    let class = format!("{class}{}", step.map_or("", |step| step.class()));
    let mut open_label = format!("Open {name}");
    if attention {
        open_label.push_str(", needs you");
    }
    if unread > 0 {
        open_label.push_str(&format!(", {unread} unread"));
    }
    let options = {
        let row = row.clone();
        move |anchor: Anchor| {
            let Some(menu) = menu else { return };
            match (&row.subject, &row.thread) {
                (Subject::Bot { id }, _) => {
                    menu.open_bot(id.clone(), row.name.clone(), false, anchor)
                }
                (Subject::Group { .. }, Some(thread)) => {
                    menu.open(thread.chat.clone(), false, anchor)
                }
                (Subject::Group { .. }, None) => {}
            }
        }
    };
    let on_menu = options.clone();
    let open = row.clone();
    rsx! {
        AvatarHost { class, role: "group", label: name.clone(), style: step.map(|step| step.style()),
            oncontextmenu: move |event: MouseEvent| {
                event.prevent_default();
                let point = event.client_coordinates();
                options(Anchor::Point(point.x, point.y));
            },
            Button { class: "sidebar-bot-open", r#type: "button", aria_current: row.selected.then_some("page"), aria_label: open_label,
                onclick: move |_| match (&open.subject, &open.thread) {
                    (Subject::Bot { id }, _) => crate::features::bots::open_thread(app, id.clone()),
                    (Subject::Group { .. }, Some(thread)) => crate::features::conversations::navigation::select(app, thread.chat.clone(), on_load_chat),
                    (Subject::Group { .. }, None) => {}
                },
                match &row.subject {
                    Subject::Bot { id } => rsx! { BotAvatar { id: id.clone(), size: 44, row: true, working, attention, badge: false } },
                    Subject::Group { ids } => rsx! { BotCluster { ids: ids.clone(), size: 44, working, badge: false } },
                }
                span { class: "sidebar-bot-text",
                    span { class: "sidebar-bot-line",
                        span { class: "sidebar-bot-title",
                            span { class: "sidebar-bot-who",
                                span { class: "sidebar-bot-name ellipsis", "{name}" }
                                if attention { i { class: "sidebar-bot-needs", aria_hidden: "true" } }
                            }
                        }
                        if !when.is_empty() { span { class: "sidebar-bot-time", "{when}" } }
                    }
                    span { class: "sidebar-bot-line",
                        span { class: "sidebar-bot-detail ellipsis", "{detail}" }
                        UnreadPill { count: unread }
                    }
                }
            }
            if menu.is_some() {
                Button { class: "icon-button row-options", r#type: "button", aria_label: "Options for {name}", title: "Options", aria_haspopup: "dialog",
                    onclick: move |event: MouseEvent| {
                        event.stop_propagation();
                        let point = event.client_coordinates();
                        on_menu(Anchor::Point(point.x, point.y));
                    },
                    Icon { name: "more" }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: usize, at: i64) -> Thread {
        Thread {
            chat: crate::features::conversations::state::SidebarChat {
                id,
                title: format!("Chat {id}"),
                project_id: None,
            },
            bot_ids: vec!["a".into(), "b".into()],
            updated_at: Some(at),
            preview: String::new(),
            unread: 0,
        }
    }

    #[test]
    fn bots_and_groups_share_one_list_the_last_asked_first() {
        let bot = |id: &str, thread: Option<Thread>| Row {
            subject: Subject::Bot { id: id.into() },
            name: id.into(),
            thread,
            status: RowStatus::Idle,
            selected: false,
        };
        let mut rows = vec![
            bot("ada", Some(thread(1, 10))),
            bot("bo", Some(thread(2, 30))),
            bot("cy", None),
            Row {
                subject: Subject::Group {
                    ids: vec!["ada".into(), "bo".into()],
                },
                name: "Chat 3".into(),
                thread: Some(thread(3, 20)),
                status: RowStatus::Idle,
                selected: false,
            },
        ];
        let asked = [("bot:ada", 10), ("bot:bo", 30), ("group:3", 20)]
            .into_iter()
            .map(|(key, at)| (key.to_owned(), at))
            .collect();
        sort_rows(&mut rows, &asked);
        let names: Vec<_> = rows.iter().map(|row| row.name.as_str()).collect();
        assert_eq!(names, ["bo", "Chat 3", "ada", "cy"]);
        assert_eq!(rows[1].key(), "group:3");
    }

    #[test]
    fn keep_bots_in_place_skips_the_last_moved_first_order() {
        use crate::features::settings::general_preferences::{provide_for_test, Choices};
        fn names(in_place: bool) -> Vec<String> {
            thread_local! { static NAMES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) }; }
            fn scene(in_place: bool) -> Element {
                provide_for_test(Choices {
                    bots_in_place: in_place,
                    ..Choices::default()
                });
                let mut state = AppState::default();
                state.bots.items = ["ada", "bo"]
                    .into_iter()
                    .map(|id| {
                        serde_json::from_value(serde_json::json!({
                            "id": id, "name": id, "icon": "", "instructions": "", "agent_id": "main",
                            "provider": "p", "model": "m", "thinking_variant": "High", "created_at": 1,
                        }))
                        .unwrap()
                    })
                    .collect();
                let mut latest = Latest::default();
                for (id, chat) in [("ada", 1), ("bo", 2)] {
                    let mut own = thread(chat, 30);
                    own.bot_ids = vec![id.into()];
                    latest.threads.insert(id.into(), own);
                }
                latest.asked.insert("bot:bo".into(), 30);
                let rows = bot_rows(&state, &latest, None, None, 0);
                NAMES.with(|names| {
                    *names.borrow_mut() = rows.into_iter().map(|row| row.name).collect()
                });
                rsx! {}
            }
            VirtualDom::new_with_props(scene, in_place).rebuild_in_place();
            NAMES.with(|names| names.borrow().clone())
        }
        assert_eq!(names(false), ["bo", "ada"]);
        assert_eq!(names(true), ["ada", "bo"]);
    }

    #[test]
    fn a_bot_row_says_failed_when_its_chat_needs_you_but_not_while_running() {
        use kanto_contracts::attention::{AttentionKind, AttentionRow};
        let row = |chat_id: i64, kind: AttentionKind| AttentionRow {
            event_id: format!("e:{chat_id}"),
            kind,
            bot_id: None,
            project_id: None,
            chat_id: Some(chat_id),
            since: 0,
            seen: false,
        };
        let failed = AttentionKind::FailedRun {
            run_id: "r".into(),
            title: "t".into(),
            message: "m".into(),
            settled_at: 0,
        };
        let feed = AttentionFeed {
            rows: vec![row(4, failed)],
            count: 1,
        };
        let mut app = AppState::default();
        assert_eq!(
            sidebar_status(&app, None, Some(&feed), 4, Some("a")),
            RowStatus::Failed
        );
        app.chat.pending_run_chat_id = Some(4);
        assert_eq!(
            sidebar_status(&app, None, Some(&feed), 4, Some("a")),
            RowStatus::Working
        );
        assert_eq!(
            sidebar_status(&app, None, Some(&feed), 5, Some("a")),
            RowStatus::Idle
        );
    }
}
