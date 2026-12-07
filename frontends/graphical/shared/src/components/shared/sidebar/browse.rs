use super::*;
use crate::features::conversations::browse::{use_pages, Pager};
use kanto_contracts::conversations::browse::ChatGroup;

/// A temporary browse/search layer must not own the lifetime of its underlying
/// lists. Keep view-local pages/scroll handles mounted but inactive while hidden.
#[component]
pub(crate) fn RetainedList(hidden: bool, class: String, children: Element) -> Element {
    rsx! { Div { class, hidden, inert: if hidden { Some("") } else { None }, aria_hidden: hidden, {children} } }
}

#[component]
pub(crate) fn PagedChatList(
    group: ChatGroup,
    label: String,
    selected_chat: usize,
    on_load_chat: EventHandler<usize>,
    #[props(default)] query: String,
    /// What an empty list says instead of "No chats yet.".
    #[props(default)]
    empty_note: Option<String>,
    /// What follows the rows inside the list's scroll, like the phone's Show all.
    #[props(default)]
    children: Element,
) -> Element {
    let pager = use_pages(group.clone(), query.clone(), None);
    rsx! { ChatList { pager, group, label, selected_chat, on_load_chat, query, empty_note, {children} } }
}

#[component]
pub(super) fn ChatList(
    mut pager: Pager,
    group: ChatGroup,
    label: String,
    selected_chat: usize,
    on_load_chat: EventHandler<usize>,
    query: String,
    #[props(default)] empty_note: Option<String>,
    #[props(default)] children: Element,
) -> Element {
    let state = pager.snapshot(&group, &query);
    let refresh_failed = state.refresh_failed();
    let project = match group {
        ChatGroup::Project(id) => Some(id as usize),
        _ => None,
    };
    let empty = state.rows.is_empty() && state.has_loaded;
    rsx! {
        DragScroll { class:"sidebar-pane-scroll sidebar-chat-list", role:"region", aria_label:label, tabindex:"0",
            onmounted: move |event| pager.mount(event), onscroll: move |_| pager.scrolled(), onresize: move |_| pager.check(),
            if empty {
                p { class:"sidebar-empty-note", role:"status", if !query.trim().is_empty() { "No matching chats." } else if let Some(note) = &empty_note { "{note}" } else { "No chats yet." } }
            }
            super::reorder::ReorderList { rows:state.rows, selected_chat, on_load_chat, group:project, revision:state.revision, refresh_failed }
            span { class:"block h-px shrink-0", aria_hidden:"true", onmounted:move |event:MountedEvent| {pager.end.set(Some(event.data()));pager.check();} }
            PageStatus {pager}
            {children}
        }
    }
}

#[component]
pub(crate) fn LoadingRows() -> Element {
    rsx! {
        Div { class: "sidebar-loading", role: "status", aria_label: "Loading navigation",
            for index in 0..3 {
                div { key: "{index}", class: "sidebar-loading-row", aria_hidden: "true",
                    span { class: "sidebar-loading-icon" }
                    span { class: "sidebar-loading-line", style: format!("width:{}%", [68, 47, 58][index]) }
                }
            }
        }
    }
}

#[component]
pub(crate) fn PageStatus(pager: Pager) -> Element {
    let state = pager.state.read();
    rsx! {
        if !state.has_loaded && cold_loading(state.loading, state.rows.is_empty()) {
            LoadingRows {}
        } else if state.error.is_some() {
            Button { class: "kanto-button", onclick: move |_| pager.retry(), "Retry loading chats" }
        }
    }
}

// A refresh or appended page must never masquerade as a cold list. Keep the
// existing keyed rows and their measured drag/scroll viewport authoritative.
fn cold_loading(loading: bool, empty: bool) -> bool {
    loading && empty
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_back_keeps_the_same_list_state_mounted() {
        type Output =
            std::rc::Rc<std::cell::RefCell<(Option<Signal<bool>>, Option<Signal<usize>>, usize)>>;
        #[component]
        fn ListProbe(output: Output) -> Element {
            let value = use_signal(|| 1usize);
            use_hook(move || {
                let mut probe = output.borrow_mut();
                probe.1 = Some(value);
                probe.2 += 1;
            });
            rsx! { span { "List value: {value}" } }
        }
        fn fixture(output: Output) -> Element {
            let hidden = use_signal(|| false);
            use_hook({
                let output = output.clone();
                move || output.borrow_mut().0 = Some(hidden)
            });
            rsx! { RetainedList { hidden: hidden(), class: "test-retained", ListProbe { output } } }
        }
        let output = Output::default();
        let mut dom = VirtualDom::new_with_props(fixture, output.clone());
        dom.rebuild_in_place();
        let mut hidden = output.borrow().0.unwrap();
        let mut value = output.borrow().1.unwrap();
        value.set(9);
        hidden.set(true);
        dom.render_immediate_to_vec();
        assert!(dioxus::ssr::render(&dom).contains("inert"));
        hidden.set(false);
        dom.render_immediate_to_vec();
        assert!(dioxus::ssr::render(&dom).contains("List value: 9"));
        assert_eq!(
            output.borrow().2,
            1,
            "Search/Back must not remount list owners"
        );
    }

    #[test]
    fn failed_reads_keep_rows_and_offer_retry_without_a_skeleton() {
        assert!(cold_loading(true, true));
        assert!(!cold_loading(true, false));
        assert!(!cold_loading(false, true));
        assert!(!cold_loading(false, false));
        fn fixture() -> Element {
            let app = use_signal(crate::models::AppState::default);
            use_context_provider(|| app);
            let mut pager = use_pages(ChatGroup::All, String::new(), Some(10));
            use_hook(move || {
                pager.state.with_mut(|state| {
                    state.rows.push(SidebarChat {
                        id: 7,
                        title: "Retained".into(),
                        project_id: None,
                    });
                    state.has_loaded = true;
                    state.error = Some(());
                });
            });
            rsx! {
                super::super::reorder::ReorderList { rows: pager.state.read().rows.clone(), selected_chat: 0, on_load_chat: |_| {}, group: None, revision: 0 }
                PageStatus { pager }
            }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Retained"));
        assert!(!html.contains("Offline"));
        assert!(html.contains("Retry loading chats"));
        assert!(!html.contains("sidebar-loading-row"));
    }
}
