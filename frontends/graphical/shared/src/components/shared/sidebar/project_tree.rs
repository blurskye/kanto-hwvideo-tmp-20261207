//! A project in the sidebar's Projects list, as the mock draws it: a folder
//! heading that folds its chats away, its count while folded, one + on hover,
//! right-click to edit the project, and its first chats hanging off a rail.
//! The wide sidebar's Show all grows the rest of the list in place; the phone
//! opens the full list on its own page.
use crate::{
    components::desktop::sidebar::icons::Icon,
    components::shared::sidebar::organize::Mark,
    features::attention::{sidebar_status, Live},
    features::{
        conversations::{
            browse::use_pages,
            organize::Target,
            state::{sidebar_chat_from_store, SidebarChat},
            try_start_new_chat,
        },
        projects::{key, select_value, state::SidebarItem},
    },
    models::AppState,
    primitives::{
        controls::{Button, Div},
        motion::Collapse,
    },
};
use dioxus::prelude::*;
use kanto_contracts::conversations::browse::ChatGroup;

/// How many chats a project shows before Show all.
const PREVIEW: usize = 3;
/// Show less: how long the extra rows take to fold away.
const FOLD_MS: u64 = 200;

/// Projects with a chat that needs you lead; the rest keep their order. Read
/// while rendering, so the list follows the attention feed.
pub(crate) fn needs_first(app: Signal<AppState>, projects: Vec<SidebarItem>) -> Vec<SidebarItem> {
    let Some(live) = try_consume_context::<Live>() else {
        return projects;
    };
    let feed = live.feed.read();
    let Some(feed) = feed.as_ref() else {
        return projects;
    };
    let state = app.read();
    let waiting: std::collections::BTreeSet<usize> = feed
        .rows
        .iter()
        .filter_map(|row| {
            let chat = usize::try_from(row.chat_id?).ok()?;
            let project = state
                .projects
                .chat_activity
                .get(&chat)
                .and_then(|activity| activity.summary.as_ref()?.project_id)
                .and_then(|id| usize::try_from(id).ok())
                .or_else(|| row.project_id.as_deref()?.parse().ok())?;
            let status =
                sidebar_status(&state, Some(live), Some(feed), chat, row.bot_id.as_deref());
            (Mark::of(status) == Mark::Needs).then_some(project)
        })
        .collect();
    waiting_first(projects, |project| waiting.contains(&project.id))
}

/// A stable split: the rows `waiting` picks first, the others after, each in
/// their own order.
fn waiting_first<T>(rows: Vec<T>, waiting: impl Fn(&T) -> bool) -> Vec<T> {
    let (first, rest): (Vec<T>, Vec<T>) = rows.into_iter().partition(|row| waiting(row));
    first.into_iter().chain(rest).collect()
}

/// A project's preview: its first chats, plus the open one when it sits
/// further down, so the chat you are in always shows under its project.
fn preview_rows(mut rows: Vec<SidebarChat>, open: Option<SidebarChat>) -> Vec<SidebarChat> {
    rows.truncate(PREVIEW);
    if let Some(open) = open.filter(|open| rows.iter().all(|row| row.id != open.id)) {
        rows.push(open);
    }
    rows
}

#[component]
pub(crate) fn ProjectBranch(
    app: Signal<AppState>,
    project: SidebarItem,
    initially_open: bool,
    selected_chat: usize,
    on_load_chat: EventHandler<usize>,
    /// The phone opens a project's full list on its own page; without it the
    /// list grows in place.
    #[props(default)]
    on_show_all: Option<EventHandler<SidebarItem>>,
    #[props(default)] on_started: Option<EventHandler<()>>,
) -> Element {
    if project.id == 0 {
        // A registered folder with no chats yet: nothing to fold.
        return rsx! {
            Div { class: "project-branch", role: "group", aria_label: "Project {project.title}",
                Heading { app, project, open: false, count: None, on_toggle: move |_| {}, on_started }
            }
        };
    }
    rsx! { StoredBranch { app, project, initially_open, selected_chat, on_show_all, on_load_chat, on_started } }
}

/// The folder row: the heading, and the + that shows on hover.
#[component]
fn Heading(
    app: Signal<AppState>,
    project: SidebarItem,
    open: bool,
    count: Option<u64>,
    on_toggle: EventHandler<()>,
    on_started: Option<EventHandler<()>>,
) -> Element {
    let phone = on_started.is_some();
    let name = project.title.clone();
    let choice = key(&project);
    let directory = project.directory_id.clone();
    let chevron = if open { "chevron" } else { "right" };
    let heading = rsx! {
        Button { class: "project-branch-heading", r#type: "button", aria_expanded: open,
            title: project.location.clone().unwrap_or_default(),
            onclick: move |_| on_toggle.call(()),
            oncontextmenu: move |event: MouseEvent| {
                let Some(item) = directory.clone() else { return };
                event.prevent_default();
                dioxus::router::navigator().push(crate::routes::AppRoute::SettingsDetail { section: "projects".into(), item });
            },
            Icon { name: "folder" }
            span { class: "ellipsis nav-label", "{name}" }
            if !open {
                if let Some(count) = count.filter(|count| *count > 0) { span { class: "project-count", "{count}" } }
            }
            span { class: "project-chevron", aria_hidden: "true", Icon { name: chevron } }
        }
    };
    let start = move |_| {
        if try_start_new_chat(app) {
            select_value(app, choice.clone(), move || {
                if let Some(on_started) = on_started {
                    on_started.call(());
                }
            });
        }
    };
    rsx! {
        Div { class: "project-row",
            if project.id > 0 {
                super::DropArea { target: Target::Project(Some(project.id)), class: "project-drop", {heading} }
            } else {
                {heading}
            }
            if phone {
                Button { class: "icon-button project-add", r#type: "button", aria_label: "New chat in {name}", onclick: start,
                    Icon { name: "plus" }
                }
            } else {
                span { class: "project-actions",
                    Button { class: "icon-button", r#type: "button", aria_label: "New chat in {name}", title: "New chat", onclick: start,
                        Icon { name: "plus" }
                    }
                }
            }
        }
    }
}

#[component]
fn StoredBranch(
    app: Signal<AppState>,
    project: SidebarItem,
    initially_open: bool,
    selected_chat: usize,
    on_show_all: Option<EventHandler<SidebarItem>>,
    on_load_chat: EventHandler<usize>,
    on_started: Option<EventHandler<()>>,
) -> Element {
    let mut toggled = use_signal(|| None::<bool>);
    let mut all = use_signal(|| false);
    let mut fold = use_signal(|| None::<(usize, &'static str)>);
    let open = toggled().unwrap_or(initially_open);
    let group = ChatGroup::Project(project.id as i64);
    let pager = use_pages(group.clone(), String::new(), Some(PREVIEW as u16));
    let page = pager.snapshot(&group, "");
    let count = page
        .project_count
        .or_else(|| (page.has_loaded && page.next.is_none()).then_some(page.rows.len() as u64));
    let more = page.next.is_some();
    let refresh_failed = page.refresh_failed();
    // The open chat stays under its project even when it is further down the list.
    let open_chat = app
        .read()
        .projects
        .chat_activity
        .get(&selected_chat)
        .and_then(|activity| activity.summary.clone())
        .map(sidebar_chat_from_store)
        .filter(|chat| chat.project_id == Some(project.id));
    let preview = preview_rows(page.rows.clone(), open_chat);
    let name = project.title.clone();
    let detail = project.clone();
    let phone = on_started.is_some();
    let show_all = move |_| {
        if let Some(on_show_all) = on_show_all {
            on_show_all.call(detail.clone());
            return;
        }
        if matches!(*fold.peek(), Some((_, "shrink"))) {
            return;
        }
        if !all() {
            fold.set(Some((PREVIEW, "grow")));
            all.set(true);
            return;
        }
        // Show less: the extra rows fold away first, then the list shortens.
        fold.set(Some((PREVIEW, "shrink")));
        spawn(async move {
            if !crate::features::appearance::motion_reduced() {
                futures_timer::Delay::new(std::time::Duration::from_millis(FOLD_MS)).await;
            }
            all.set(false);
            fold.set(None);
        });
    };
    let more_label = if all() {
        "Show less".to_owned()
    } else {
        count.map_or_else(
            || "Show all chats".to_owned(),
            |count| format!("Show all {count}"),
        )
    };
    let tree = rsx! {
        Div { class: "project-tree",
            if all() {
                AllRows { project: project.id, name: name.clone(), preview: preview.clone(), selected_chat, on_load_chat, fold: fold() }
            } else {
                Div { class: "sidebar-chat-list", role: "group", aria_label: "Chats in {name}",
                    super::ReorderList {
                        rows: preview, selected_chat, on_load_chat, group: Some(project.id),
                        revision: page.revision, refresh_failed, project_tree: true,
                    }
                }
            }
            if more || all() {
                Button { class: "chat-row nested more-row", r#type: "button", onclick: show_all,
                    span { "{more_label}" }
                    if phone { span { class: "end-chevron", aria_hidden: "true", Icon { name: "right" } } }
                }
            }
            super::browse::PageStatus { pager }
        }
    };
    rsx! {
        Div { class: "project-branch", role: "group", aria_label: "Project {name}",
            "data-project-id": "{project.id}", onmounted: move |event| pager.mount(event),
            Heading { app, project: project.clone(), open, count, on_toggle: move |_| toggled.set(Some(!open)), on_started }
            if phone {
                if open && !page.rows.is_empty() { {tree} }
            } else {
                Collapse { open, class: "project-fold", {tree} }
            }
        }
    }
}

/// Every chat in a project, for the wide sidebar's Show all. It keeps paging
/// until the list is whole, and shows the preview rows until the first page
/// is in, so nothing jumps.
#[component]
fn AllRows(
    project: usize,
    name: String,
    preview: Vec<SidebarChat>,
    selected_chat: usize,
    on_load_chat: EventHandler<usize>,
    fold: Option<(usize, &'static str)>,
) -> Element {
    let group = ChatGroup::Project(project as i64);
    let mut pager = use_pages(group.clone(), String::new(), None);
    let page = pager.snapshot(&group, "");
    let refresh_failed = page.refresh_failed();
    let rows = if page.has_loaded { page.rows } else { preview };
    rsx! {
        Div { class: "sidebar-chat-list", role: "group", aria_label: "Chats in {name}",
            onmounted: move |event| pager.mount(event),
            super::ReorderList {
                rows, selected_chat, on_load_chat, group: Some(project),
                revision: page.revision, refresh_failed, project_tree: true, fold,
            }
            span { class: "block h-px shrink-0", aria_hidden: "true",
                onmounted: move |event: MountedEvent| { pager.end.set(Some(event.data())); pager.check(); } }
            super::browse::PageStatus { pager }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chat(id: usize) -> SidebarChat {
        SidebarChat {
            id,
            title: format!("Chat {id}"),
            project_id: Some(1),
        }
    }

    #[test]
    fn projects_that_need_you_lead_in_their_own_order() {
        assert_eq!(
            waiting_first(vec![1, 2, 3, 4, 5], |id| id % 2 == 0),
            [2, 4, 1, 3, 5]
        );
        assert_eq!(waiting_first(vec![1, 2, 3], |_| false), [1, 2, 3]);
    }

    #[test]
    fn the_preview_keeps_the_open_chat_under_its_project() {
        let rows: Vec<_> = (1..=6).map(chat).collect();
        let ids = |rows: Vec<SidebarChat>| rows.into_iter().map(|row| row.id).collect::<Vec<_>>();
        assert_eq!(ids(preview_rows(rows.clone(), None)), [1, 2, 3]);
        assert_eq!(ids(preview_rows(rows.clone(), Some(chat(5)))), [1, 2, 3, 5]);
        assert_eq!(ids(preview_rows(rows, Some(chat(2)))), [1, 2, 3]);
    }
}
