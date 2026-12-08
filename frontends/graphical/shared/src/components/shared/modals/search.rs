use crate::{
    components::shared::icons::MatchIcon,
    features::projects::state::SidebarItem,
    models::{AppState, ModalView},
    primitives::controls::{Button, Div, Input},
};
use dioxus::prelude::*;
use std::{collections::BTreeMap, rc::Rc};

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum SearchTarget {
    Chat(usize),
    Project(String),
}

struct SearchRow {
    target: SearchTarget,
    title: String,
    detail: Option<String>,
    group: &'static str,
}

// Keep server-side content matches even when the title doesn't contain the query.
fn results(
    chats: &[crate::features::conversations::state::SidebarChat],
    projects: &[SidebarItem],
    query: &str,
) -> Vec<SearchRow> {
    let needle = query.trim().to_lowercase();
    let mut rows = Vec::new();
    rows.extend(chats.iter().map(|chat| {
        SearchRow {
            target: SearchTarget::Chat(chat.id),
            title: chat.title.clone(),
            detail: chat
                .project_id
                .and_then(|id| projects.iter().find(|p| p.id == id))
                .map(|p| p.title.clone()),
            group: if needle.is_empty() {
                "Recent chats"
            } else {
                "Chats"
            },
        }
    }));
    if !needle.is_empty() {
        rows.extend(
            projects
                .iter()
                .filter(|p| p.title.to_lowercase().contains(&needle))
                .map(|p| SearchRow {
                    target: SearchTarget::Project(crate::features::projects::key(p)),
                    title: p.title.clone(),
                    detail: p.location.clone(),
                    group: "Projects",
                }),
        );
    }
    rows
}

#[derive(Debug, PartialEq)]
enum SearchKey {
    Highlight(usize),
    Open(usize),
    Close,
}

fn search_key(key: &Key, composing: bool, selected: usize, len: usize) -> Option<SearchKey> {
    if composing {
        return None;
    }
    match key {
        Key::Escape => Some(SearchKey::Close),
        Key::Enter if selected < len => Some(SearchKey::Open(selected)),
        Key::ArrowDown if len > 0 => Some(SearchKey::Highlight((selected + 1).min(len - 1))),
        Key::ArrowUp if len > 0 => Some(SearchKey::Highlight(selected.saturating_sub(1))),
        _ => None,
    }
}

#[component]
pub(super) fn SearchModal(
    app: Signal<AppState>,
    projects: Vec<SidebarItem>,
    on_close: EventHandler<()>,
    on_load_chat: Callback<usize, Result<(), &'static str>>,
) -> Element {
    let mut query = use_signal(String::new);
    let mut highlighted = use_signal(|| 0_usize);
    let mut activity = use_signal(crate::features::draft::Activity::default);
    let mut mounted = use_signal(BTreeMap::<SearchTarget, Rc<MountedData>>::new);
    let group = kanto_contracts::conversations::browse::ChatGroup::All;
    let pager = crate::features::conversations::browse::use_pages(group.clone(), query(), Some(10));
    let page = pager.snapshot(&group, &query());
    let rows = results(&page.rows, &projects, &query());
    let targets = rows
        .iter()
        .map(|row| row.target.clone())
        .collect::<Vec<_>>();
    let selected = highlighted().min(rows.len().saturating_sub(1));
    let source = crate::features::run_view::capture(app);
    let highlight_source = source.clone();
    let modal = ModalView::Search;
    let label = "Search chat";
    let project_blocker = crate::features::projects::blocker(&app.read());
    let current_project = crate::features::projects::selected_value(&app.read());
    let activate = use_callback(move |target: SearchTarget| {
        if activity.peek().composing
            || !source.current()
            || app.peek().ui.active_modal != Some(modal)
        {
            return;
        }
        match target {
            SearchTarget::Chat(id) => {
                if let Err(message) = on_load_chat.call(id) {
                    crate::features::notice::show(app, message);
                }
            }
            SearchTarget::Project(key) => {
                if crate::features::projects::blocker(&app.peek()).is_some() {
                    return;
                }
                let edit = activity.peek().edit.clone();
                let view = app.peek().ui.project_selection_view.clone();
                crate::features::projects::select_value(app, key, move || {
                    if activity.try_peek().is_ok_and(|value| value.accepts(&edit))
                        && app.peek().ui.active_modal == Some(modal)
                        && app.peek().ui.project_selection_view == view
                    {
                        on_close.call(());
                    }
                });
            }
        }
    });
    let show_project_status = rows.iter().any(|row| row.group == "Projects");
    let mut previous_group = None;

    rsx! {
        Div { class: "kanto-search", role: "dialog", aria_modal: "true", aria_label: label,
            onclick: move |event: MouseEvent| event.stop_propagation(),
            Div { class: "kanto-search-input-row",
                Input { class: "kanto-search-input", r#type: "text", role: "combobox",
                    aria_label: label, aria_autocomplete: "list", aria_expanded: "true",
                    aria_controls: "kanto-search-results",
                    aria_activedescendant: (!rows.is_empty()).then(|| format!("kanto-search-row-{selected}")),
                    placeholder: label, autofocus: true, value: "{query}",
                    oninput: move |event: FormEvent| { query.set(event.value()); highlighted.set(0); activity.write().edited(); },
                    oncompositionstart: move |_| activity.write().composition(true),
                    oncompositionend: move |_| activity.write().composition(false),
                    onkeydown: move |event: KeyboardEvent| {
                        if activity.peek().composing || event.is_composing() {
                            // Candidate-window Escape/Enter must not dismiss or select.
                            event.stop_propagation();
                            return;
                        }
                        let Some(action) = search_key(&event.key(), false, selected, targets.len()) else { return; };
                        event.prevent_default();
                        event.stop_propagation();
                        match action {
                            SearchKey::Highlight(index) => {
                                highlighted.set(index);
                                if let Some(node) = mounted.peek().get(&targets[index]).cloned() {
                                    let source = highlight_source.clone();
                                    spawn(async move {
                                        if !source.current() { return; }
                                        let _ = node.scroll_to_with_options(ScrollToOptions {
                                            behavior: ScrollBehavior::Instant, vertical: ScrollLogicalPosition::Nearest, horizontal: ScrollLogicalPosition::Nearest,
                                        }).await;
                                    });
                                }
                            }
                            SearchKey::Open(index) => activate.call(targets[index].clone()),
                            SearchKey::Close => on_close.call(()),
                        }
                    },
                }
            }
            if show_project_status {
                if let Some(message) = project_blocker {
                    p { class: "kanto-search-empty", role: "status", "{message}" }
                }
            }
            Div { class: "kanto-search-results", id: "kanto-search-results", role: "listbox",
                aria_label: "Search results",
                onmounted: move |event| pager.mount(event),
                if rows.is_empty() && page.started && !page.loading && page.error.is_none() {
                    p { class: "kanto-search-empty", role: "status",
                        if query().trim().is_empty() { "No recent chats." }
                        else { "No results for “{query}”." }
                    }
                }
                for (index, row) in rows.into_iter().enumerate() {
                    {
                        let project_key = match &row.target {
                            SearchTarget::Project(key) => Some(key),
                            SearchTarget::Chat(_) => None,
                        };
                        let project = project_key.is_some();
                        let current = project_key == Some(&current_project);
                        let label = project.then(|| format!("Select project {}", row.title));
                        let heading = previous_group.replace(row.group) != Some(row.group);
                        let key = format!("{:?}", row.target);
                        let mounted_target = row.target.clone();
                        let target = row.target;
                        rsx! {
                            Div { key: "{key}", role: "presentation",
                                if heading { h2 { class: "kanto-search-heading", role: "presentation", "{row.group}" } }
                                Button { class: "kanto-search-row", id: "kanto-search-row-{index}", r#type: "button", role: "option",
                                    aria_selected: index == selected, tabindex: "-1", title: "{row.title}",
                                    aria_label: label, aria_current: current.then_some("true"),
                                    disabled: project && project_blocker.is_some(),
                                    onmounted: move |event: MountedEvent| { mounted.write().insert(mounted_target.clone(), event.data()); },
                                    onmouseenter: move |_| highlighted.set(index), onclick: move |_| activate.call(target.clone()),
                                    span { class: "kanto-search-icon", aria_hidden: "true", if project { MatchIcon { name: "folder" } } }
                                    span { class: "kanto-search-title", "{row.title}" }
                                    if let Some(detail) = row.detail { span { class: "kanto-search-project", title: "{detail}", "{detail}" } }
                                }
                            }
                        }
                    }
                }
                crate::components::shared::sidebar::browse::PageStatus {pager}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::conversations::state::SidebarChat;

    #[test]
    fn search_navigation_does_not_select_or_dismiss_during_ime() {
        for key in [Key::Enter, Key::Escape, Key::ArrowDown, Key::ArrowUp] {
            assert_eq!(search_key(&key, true, 0, 2), None);
        }
        assert_eq!(
            search_key(&Key::Enter, false, 1, 2),
            Some(SearchKey::Open(1))
        );
        assert_eq!(search_key(&Key::Enter, false, 0, 0), None);
        assert_eq!(
            search_key(&Key::ArrowDown, false, 1, 2),
            Some(SearchKey::Highlight(1))
        );
        assert_eq!(
            search_key(&Key::ArrowUp, false, 0, 2),
            Some(SearchKey::Highlight(0))
        );
        assert_eq!(
            search_key(&Key::Escape, false, 0, 0),
            Some(SearchKey::Close)
        );
    }

    fn project(id: usize) -> SidebarItem {
        SidebarItem {
            id,
            directory_id: None,
            title: format!("Example {id}"),
            location: None,
            made_by: None,
        }
    }

    #[test]
    fn main_search_keeps_server_content_matches_and_finds_projects_by_name() {
        let chats = [SidebarChat {
            id: 101,
            title: "Different title".into(),
            project_id: Some(2),
        }];
        let projects = [project(2)];
        let rows = results(&chats, &projects, "body match");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].target, SearchTarget::Chat(101));
        assert_eq!(rows[0].detail.as_deref(), Some("Example 2"));
        assert!(results(&[], &projects, "").is_empty());

        let rows = results(&chats, &projects, "EXAM");
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].target, SearchTarget::Project("p:2".into()));
    }
}
