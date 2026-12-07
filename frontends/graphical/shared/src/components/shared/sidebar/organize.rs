use super::*;
use kanto_frontend_shared::presentation::row_status::RowStatus;

/// What a row shows at its end: one mark for an exception (needs you, usage
/// limit, working, failed) and otherwise its quiet time, as the mock's
/// `sidebar/RowMark.svelte` does. Done and unread have no mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mark {
    Needs,
    Limit,
    Working,
    Failed,
    Time,
}

impl Mark {
    pub(crate) fn of(status: RowStatus) -> Self {
        match status {
            RowStatus::Ask | RowStatus::Question => Self::Needs,
            RowStatus::Limited => Self::Limit,
            RowStatus::Working => Self::Working,
            RowStatus::Failed => Self::Failed,
            RowStatus::Done | RowStatus::Idle => Self::Time,
        }
    }

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Needs => "Needs you",
            Self::Limit => "Usage limit",
            Self::Working => "Working",
            Self::Failed => "Failed",
            Self::Time => "",
        }
    }
}

/// A row's time, as the app says it everywhere: "now", "4m", "2h", "3d", then "Nov 21".
pub(crate) fn row_time(at: Option<i64>, now: i64) -> String {
    match at.filter(|at| *at > 0) {
        Some(at) if now.saturating_sub(at) < 60 => "now".to_owned(),
        at => kanto_frontend_shared::presentation::relative_time::relative_time(at, now),
    }
}

/// A chat row's one mark, desktop and phone alike.
#[component]
pub(crate) fn RowMark(status: RowStatus, #[props(default)] time: String) -> Element {
    let mark = Mark::of(status);
    let label = mark.label();
    match mark {
        Mark::Working => {
            let still = crate::features::appearance::motion_reduced().then_some("");
            rsx! { i { class: "k-spinner", "data-still": still, role: "img", aria_label: label, title: label } }
        }
        // A failure is the Dashboard's failed icon beside the time, never a second dot colour.
        Mark::Failed => {
            let spoken = if time.is_empty() {
                label.to_owned()
            } else {
                format!("{label}, {time}")
            };
            rsx! {
                span { class: "row-failed", role: "img", aria_label: spoken, title: label,
                    crate::components::desktop::sidebar::icons::Icon { name: "error" }
                    if !time.is_empty() { span { class: "chat-time", "{time}" } }
                }
            }
        }
        Mark::Needs => {
            rsx! { span { class: "row-mark", "data-mark": "needs", role: "img", aria_label: label, title: label } }
        }
        Mark::Limit => rsx! {
            span { class: "row-mark", "data-mark": "limit", role: "img", aria_label: label, title: label,
                svg { view_box: "0 0 14 14", "aria-hidden": "true",
                    circle { cx: "7", cy: "7", r: "5.5" }
                    path { d: "M7 4v3.2l2 1.2" }
                }
            }
        },
        Mark::Time if time.is_empty() => VNode::empty(),
        Mark::Time => rsx! { span { class: "chat-time", "{time}" } },
    }
}

use crate::{
    features::conversations::organize::{Organizer, Target},
    models::AppState,
};

#[component]
pub(crate) fn DropArea(
    target: Target,
    children: Element,
    #[props(default)] class: String,
) -> Element {
    let organizer = try_consume_context::<Organizer>();
    let surface = dioxus::core::current_scope_id();
    let over = organizer.is_some_and(|o| o.hovering(target, surface));
    use_drop(move || {
        if let Some(mut o) = organizer {
            o.targets.write().remove(&surface);
        }
    });
    rsx! { Div { class:"sidebar-folder-drop {class}", "data-drop-active":over.to_string(),
        onmounted:move |e: MountedEvent| if let Some(mut o)=organizer { o.targets.write().insert(surface, (target, e.data())); },
        {children}
    } }
}

/// Provided by the wide sidebar: its chat rows carry an options button that
/// shows on hover. Phone rows have none; they are held for options.
#[derive(Clone, Copy)]
pub(crate) struct WideRows {
    /// Unix seconds, ticking so relative times stay current.
    pub now: Signal<i64>,
    pub attention: Memo<Option<kanto_contracts::attention::AttentionFeed>>,
}

/// A chat row, as the mock's sidebar draws it: a bot's small face when a bot
/// is in the chat, the title, then its mark or quiet time. Rows under a
/// project hang off its rail (`nested`).
#[component]
pub(crate) fn ChatRow(
    chat: SidebarChat,
    selected_chat: usize,
    on_load_chat: EventHandler<usize>,
    #[props(default)] group: Option<usize>,
    #[props(default)] project_tree: bool,
) -> Element {
    let clicks = try_consume_context::<super::reorder::RowClicks>();
    let menu = try_consume_context::<crate::features::conversations::menu::Menu>();
    let app = try_consume_context::<Signal<AppState>>();
    let wide = try_consume_context::<WideRows>();
    let id = chat.id;
    let selected = selected_chat == id;
    let live = try_consume_context::<crate::features::attention::Live>();
    let feed = match (wide, live.as_ref()) {
        (Some(wide), _) => wide.attention.read().clone(),
        (None, Some(live)) => live.feed.read().clone(),
        (None, None) => None,
    };
    let (updated_at, bots, status) = app.map_or((None, Vec::new(), RowStatus::Idle), |app| {
        let state = app.read();
        let activity = state.projects.chat_activity.get(&id);
        (
            activity.and_then(|activity| activity.updated_at),
            activity
                .map(|activity| activity.bot_ids.clone())
                .unwrap_or_default(),
            crate::features::attention::sidebar_status(&state, live, feed.as_ref(), id, None),
        )
    });
    let now = wide.map_or_else(crate::platform::clock::now_seconds, |rows| (rows.now)());
    let time = row_time(updated_at, now);
    let working = status == RowStatus::Working;
    let title = chat.title.clone();
    let selected_row = chat.clone();
    let class = match (project_tree, selected) {
        (true, true) => "chat-row nested selected",
        (true, false) => "chat-row nested",
        (false, true) => "chat-row selected",
        (false, false) => "chat-row",
    };
    let mark_size = if wide.is_some() { 16 } else { 18 };
    rsx! {
        Div { class, role: "group", aria_label: "{title}",
            "data-sidebar-chat": "{id}", "data-project-group": group.map(|id| id.to_string()),
            Button { class: "chat-link", r#type: "button", title: "{title}", "data-chat-id": "{id}",
                aria_current: selected.then_some("page"), aria_haspopup: "dialog", draggable: "false",
                "aria-description": if wide.is_some() { "Drag to reorder. Hold or right-click for options." } else { "Drag to reorder. Hold for options." },
                onclick: move |event: MouseEvent| {
                    if clicks.is_some_and(|gate| *gate.0.peek()) { event.prevent_default(); event.stop_propagation(); return; }
                    if let Some(app) = app {
                        crate::features::conversations::navigation::select(app, selected_row.clone(), on_load_chat);
                    } else { on_load_chat.call(id) }
                },
                ondragstart: move |event: DragEvent| event.prevent_default(),
                crate::components::shared::avatar::BotMark { bots, size: mark_size, working }
                span { class: "ellipsis", "{title}" }
                span { class: "chat-state", RowMark { status, time } }
            }
            if let (Some(menu), true) = (menu, wide.is_some()) {
                Button { class: "icon-button row-options", r#type: "button", aria_label: "Options for {title}", aria_haspopup: "dialog",
                    // The row below starts a drag on press; this button only opens options.
                    onpointerdown: move |event: PointerEvent| event.stop_propagation(),
                    onclick: move |event: MouseEvent| {
                        event.stop_propagation();
                        let point = event.client_coordinates();
                        menu.open(chat.clone(), false, crate::features::conversations::menu::Anchor::Point(point.x, point.y));
                    },
                    crate::components::desktop::sidebar::icons::Icon { name: "more" }
                }
            }
        }
    }
}

#[component]
pub(crate) fn OrganizationStatus() -> Element {
    let app = try_consume_context::<Signal<AppState>>();
    let message = app.and_then(|app| app.read().ui.project_load_error.clone());
    rsx! { if let Some(message)=message { p {class:"px-2 text-xs text-kanto-danger",role:"alert","{message}"} } }
}
