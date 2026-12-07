//! The drawer's Bots list, like a messenger's and sized for a thumb: the
//! desktop's rows (bots and group chats in one list, the one that moved last
//! first) with a bigger face, the name and time, then the last words and the
//! unread count. Tapping a row opens it and the face reacts; holding it, or a
//! right click, opens its sheet. New bot ends the list.
use crate::components::desktop::sidebar::bots::{bot_rows, Row, Subject};
use crate::components::desktop::sidebar::icons::Icon;
use crate::components::shared::avatar::{AvatarHost, BotAvatar, BotCluster};
use crate::components::shared::sidebar::organize::Mark;
use crate::components::shared::sidebar::rise::Move;
use crate::components::shared::sidebar::row_time;
use crate::components::shared::sidebar::unread::UnreadPill;
use crate::features::attention::Live;
use crate::features::bots::latest::row_detail;
use crate::features::conversations::menu::{Anchor, Menu};
use crate::models::AppState;
use crate::primitives::controls::Button;
use crate::primitives::hold::{use_hold, HoldPoint};
use dioxus::prelude::*;
use kanto_contracts::bots::Bot;
use kanto_frontend_shared::presentation::row_status::RowStatus;

/// The mock's 52px face at the phone's 90 % draw.
const FACE: u32 = 47;

#[component]
pub(super) fn BotsPane(
    app: Signal<AppState>,
    selected_chat: usize,
    on_load_chat: EventHandler<usize>,
    on_open_bot: EventHandler<String>,
    /// Hold (or right click) on a bot: its sheet.
    on_hold: EventHandler<(Bot, HoldPoint)>,
    /// The finger that opened a bot's sheet lifted.
    on_release: EventHandler<()>,
) -> Element {
    let latest = crate::features::bots::latest::use_latest(app);
    let now = crate::components::desktop::sidebar::use_clock();
    let latest = latest();
    let live = try_consume_context::<Live>();
    let feed = live.as_ref().and_then(|live| live.feed.read().clone());
    let state = app.read();
    let failed = state.bots.items.is_empty() && state.bots.read_failed;
    let loading = state.bots.items.is_empty() && state.bots.loading && !failed;
    let rows = bot_rows(&state, &latest, live, feed.as_ref(), selected_chat);
    let bots = state.bots.items.clone();
    drop(state);
    let empty = rows.is_empty() && !loading && !failed;
    let moving =
        crate::components::shared::sidebar::rise::use_rise(rows.iter().map(Row::key).collect());
    let now = now();
    rsx! {
        if loading { crate::components::shared::sidebar::browse::LoadingRows {} }
        for row in rows {
            BotItem {
                key: "{row.key()}",
                step: moving.get(&row.key()).copied(),
                bot: match &row.subject { Subject::Bot { id } => bots.iter().find(|bot| &bot.id == id).cloned(), Subject::Group { .. } => None },
                row, now, on_load_chat, on_open_bot, on_hold, on_release,
            }
        }
        if empty { p { class: "sidebar-empty", "No bots yet." } }
        Button { class: "drawer-end-row", r#type: "button",
            onclick: move |_| crate::features::bots::open_create(app, None),
            Icon { name: "plus" }
            "New bot"
        }
    }
}

#[component]
fn BotItem(
    row: Row,
    step: Option<Move>,
    bot: Option<Bot>,
    now: i64,
    on_load_chat: EventHandler<usize>,
    on_open_bot: EventHandler<String>,
    on_hold: EventHandler<(Bot, HoldPoint)>,
    on_release: EventHandler<()>,
) -> Element {
    let app = use_context::<Signal<AppState>>();
    let menu = try_consume_context::<Menu>();
    // A bot's hold opens its sheet; a group's opens the chat's own (Rename, Delete).
    let group_chat = row.thread.as_ref().map(|thread| thread.chat.clone());
    let held = use_callback(move |point: HoldPoint| match (&bot, &group_chat, menu) {
        (Some(bot), _, _) => on_hold.call((bot.clone(), point)),
        (None, Some(chat), Some(menu)) => {
            menu.open(chat.clone(), point.held, Anchor::Point(point.x, point.y))
        }
        _ => {}
    });
    let released = use_callback(move |()| {
        on_release.call(());
        if let Some(menu) = menu {
            menu.released();
        }
    });
    let hold = use_hold(held, released);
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
    let is_bot = matches!(row.subject, Subject::Bot { .. });
    let detail = row_detail(row.thread.as_ref(), is_bot && working);
    let name = row.name.clone();
    let class = match (row.selected, unread > 0) {
        (true, _) => "sidebar-bot-row phone-bot-row selected",
        (false, true) => "sidebar-bot-row phone-bot-row unread",
        (false, false) => "sidebar-bot-row phone-bot-row",
    };
    let class = format!("{class}{}", step.map_or("", |step| step.class()));
    let mut open_label = format!("Open {name}");
    if attention {
        open_label.push_str(", needs you");
    }
    if unread > 0 {
        open_label.push_str(&format!(", {unread} unread"));
    }
    let open = row.clone();
    rsx! {
        AvatarHost { class, role: "group", label: name.clone(), style: step.map(|step| step.style()),
            Button { class: "sidebar-bot-open", r#type: "button", aria_label: open_label, aria_haspopup: "dialog",
                onpointerdown: move |event| hold.down(event),
                onpointermove: move |event| hold.moved(event),
                onpointerup: move |event| hold.up(event),
                onpointercancel: move |event| hold.up(event),
                onpointerleave: move |event| hold.up(event),
                oncontextmenu: move |event| hold.menu(event),
                onclick: move |event: MouseEvent| {
                    if hold.swallowed(&event) { return; }
                    match (&open.subject, &open.thread) {
                        (Subject::Bot { id }, _) => on_open_bot.call(id.clone()),
                        (Subject::Group { .. }, Some(thread)) => crate::features::conversations::navigation::select(app, thread.chat.clone(), on_load_chat),
                        (Subject::Group { .. }, None) => {}
                    }
                },
                match &row.subject {
                    Subject::Bot { id } => rsx! { BotAvatar { id: id.clone(), size: FACE, row: true, working, attention, badge: false } },
                    Subject::Group { ids } => rsx! { BotCluster { ids: ids.clone(), size: FACE, working, badge: false } },
                }
                span { class: "phone-bot-text",
                    span { class: "phone-bot-line",
                        span { class: "phone-bot-title",
                            span { class: "phone-bot-who",
                                span { class: "phone-bot-name ellipsis", "{name}" }
                                if attention { i { class: "phone-bot-needs", aria_hidden: "true" } }
                            }
                        }
                        if !when.is_empty() { span { class: "phone-bot-time", "{when}" } }
                    }
                    span { class: "phone-bot-line",
                        span { class: "phone-bot-detail ellipsis", "{detail}" }
                        UnreadPill { count: unread }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::bots::latest::Thread;

    #[test]
    fn a_row_says_working_then_its_last_words_then_no_chats() {
        let thread = Thread {
            chat: crate::features::conversations::state::SidebarChat {
                id: 4,
                title: "T".into(),
                project_id: None,
            },
            bot_ids: vec!["a".into()],
            updated_at: Some(10),
            preview: "Done".into(),
            unread: 0,
        };
        assert_eq!(row_detail(Some(&thread), true), "Running · T");
        assert_eq!(row_detail(Some(&thread), false), "Done");
        let silent = Thread {
            preview: String::new(),
            ..thread
        };
        assert_eq!(row_detail(Some(&silent), false), "No chats yet");
        assert_eq!(row_detail(None, false), "No chats yet");
    }

    #[test]
    fn bots_pane_lists_faces_and_names_and_ends_with_new_bot() {
        fn fixture() -> Element {
            let mut app = use_signal(AppState::default);
            use_context_provider(|| app);
            use_hook(move || {
                let bot: Bot = serde_json::from_value(serde_json::json!({
                    "id": "b1", "name": "Researcher", "icon": "", "instructions": "",
                    "agent_id": "a", "provider": "p", "model": "m",
                    "thinking_variant": "Default", "created_at": 1,
                }))
                .unwrap();
                app.write().bots.items = vec![bot];
            });
            rsx! { BotsPane { app, selected_chat: 0, on_load_chat: |_| {}, on_open_bot: |_| {}, on_hold: |_| {}, on_release: |_| {} } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        for expected in [
            "phone-bot-row",
            "aria-label=\"Open Researcher\"",
            "No chats yet",
            "class=\"drawer-end-row\"",
            "New bot",
            "bot-avatar",
        ] {
            assert!(html.contains(expected), "{expected}: {html}");
        }
        // Options live in the hold sheet, not on the row.
        for absent in [
            "Edit Researcher",
            "Remove Researcher",
            "No bots yet.",
            "row-options",
        ] {
            assert!(!html.contains(absent), "{absent}");
        }
        assert!(html.find("Researcher").unwrap() < html.find("New bot").unwrap());
    }
}
