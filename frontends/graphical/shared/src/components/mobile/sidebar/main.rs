//! The phone's navigation drawer: the desktop sidebar sized for a thumb, after
//! the design mock's PhoneSidebar. Search on top; New chat and Scheduled; the
//! Bots | Projects | Chats switcher; one footer row with the machine, Dashboard
//! and Settings. Search and a project's page open over the
//! lists, which stay mounted underneath so they keep their pages and scroll.
use crate::components::desktop::sidebar::icons::Icon;
use crate::components::shared::sidebar::browse::{PageStatus, PagedChatList, RetainedList};
use crate::components::shared::sidebar::tabs::{
    panel_inert, SidebarTabs, SidebarTrack, PANEL_CLASS,
};
use crate::components::shared::sidebar::{DragScroll, OrganizationStatus, ReorderList};
use crate::features::projects::state::SidebarItem;
use crate::models::{AppState, ModalView, SidebarMode};
use crate::primitives::controls::{Aside, Button, Div, Input, Nav};
use dioxus::prelude::*;
use kanto_contracts::bots::Bot;
use kanto_contracts::conversations::browse::ChatGroup;

mod bots;
mod dashboard;
#[cfg(test)]
mod desktop_check;
mod footer;
mod projects;
mod sheet;

#[component]
pub(super) fn MobileNavigationDrawer(
    open: bool,
    projects: Vec<SidebarItem>,
    selected_chat: usize,
    on_new_chat: Callback<(), bool>,
    on_load_chat: Callback<usize, bool>,
    on_open_modal: EventHandler<ModalView>,
    on_close: EventHandler<()>,
    /// Shared logical width for the drawer and front-card travel.
    width: Signal<f64>,
    /// The shell's app state (kept for drawer-local reads).
    app: Signal<AppState>,
) -> Element {
    let organizer = crate::features::conversations::organize::provide();
    let click_gate = try_consume_context::<super::shell::ClickGate>();
    let mut app = app;
    let mode = app.read().ui.sidebar_mode;
    let bot_connection = try_consume_context::<crate::features::session::Connection>();
    let _ = crate::features::bots::use_bots(app, bot_connection.clone(), true);
    let attention = crate::features::attention::use_feed(app);
    let mut dashboard_open = use_signal(|| false);
    let mut scheduled_open = use_signal(|| false);
    let mut bot_sheet = use_signal(|| None::<sheet::BotSheet>);
    let mut removing = use_signal(|| None::<Bot>);
    // A closed drawer leaves no sheet behind for the next opening.
    use_effect(use_reactive!(|open| if !open {
        bot_sheet.set(None);
    }));
    let mut search_active = use_signal(|| false);
    let mut selected_project_list = use_signal(|| None::<SidebarItem>);
    // The Chats tab's Show all: every chat on its own page.
    let mut all_chats = use_signal(|| false);
    let mut search_parent = use_signal(|| None::<String>);
    let mut search_query = use_signal(String::new);
    let page_open = selected_project_list().is_some() || all_chats();
    let search_mode = search_active() || page_open;
    let viewport = try_consume_context::<crate::platform::viewport::Viewport>();
    let viewport_width = move || viewport.map(|viewport| (viewport.0)().0).unwrap_or(390.0);
    let drawer_width = move || mobile_drawer_width(viewport_width());
    // Search/list mode expands the drawer; gestures use the same live width.
    let mut pane_width = width;
    // One step up from a page: back to where it was opened from.
    let mut leave_list_mode = move || {
        if let Some(query) = search_parent.take() {
            selected_project_list.set(None);
            search_query.set(query);
            return;
        }
        selected_project_list.set(None);
        all_chats.set(false);
        search_query.set(String::new());
        search_active.set(false);
        pane_width.set(drawer_width());
    };
    let mut open_page = move |project: SidebarItem| {
        selected_project_list.set(Some(project));
        search_query.set(String::new());
        pane_width.set(viewport_width());
    };
    // A press inside the drawer steps out of search or a page first; only then
    // does the drawer itself close (the shell's handler).
    let mut back_leave = leave_list_mode;
    crate::features::back::use_back_handler(move || {
        if !open || (selected_project_list().is_none() && !all_chats() && !search_active()) {
            return false;
        }
        back_leave();
        true
    });
    // Keep gesture distance in sync with rotation and UI scale.
    use_effect(move || {
        let searching = search_active() || selected_project_list().is_some() || all_chats();
        pane_width.set(if searching {
            viewport_width()
        } else {
            drawer_width()
        });
    });
    let needle = search_query().trim().to_lowercase();
    let global_query = search_parent().unwrap_or_else(|| search_query());
    let global_needle = global_query.trim().to_lowercase();
    let query_ready = global_needle.chars().count() >= 2;
    let drawer_class = format!(
        "mobile-drawer fixed [inset:0_auto_0_0] [z-index:3010] flex h-full flex-col overflow-hidden shadow-none [padding-top:env(safe-area-inset-top,_0)] [padding-bottom:env(safe-area-inset-bottom,_0)]{}{}",
        if search_mode { " search-mode" } else { "" },
        if open { " open" } else { "" },
    );
    // As in the mock, search opens on your recent chats until the query has two
    // characters: the newest page of all chats, first eight.
    let pager_query = if query_ready {
        global_query.clone()
    } else {
        String::new()
    };
    let search_pages = crate::features::conversations::browse::use_pages(
        ChatGroup::All,
        pager_query.clone(),
        Some(10),
    );
    let search_page = search_pages.snapshot(&ChatGroup::All, &pager_query);
    let matching_chats = if query_ready {
        search_page.rows.clone()
    } else {
        search_page.rows.iter().take(8).cloned().collect()
    };
    let matching_projects = if query_ready {
        filtered_items(&projects, &global_needle)
    } else {
        Vec::new()
    };
    let has_search_results = !matching_chats.is_empty() || !matching_projects.is_empty();
    // "N matches": every chat the runtime finds for the search, not only the
    // loaded page, plus the projects whose names match.
    let chat_matches = use_resource(move || {
        let query = search_parent().unwrap_or_else(|| search_query());
        let source = crate::features::run_view::capture(app);
        async move {
            use kanto_client::conversations::ConversationConnection;
            if query.trim().chars().count() < 2 {
                return None;
            }
            futures_timer::Delay::new(std::time::Duration::from_millis(200)).await;
            source.revalidate_runtime().await.ok()?;
            let count = source
                .owner_endpoint()
                .ok()?
                .count_chat_matches(ChatGroup::All, query)
                .await
                .ok()?;
            source.runtime_current().then_some(count)
        }
    });
    let match_count = query_ready
        .then(|| (*chat_matches.read()).flatten())
        .flatten()
        .map(|count| count + matching_projects.len() as u64);
    let loading_projects = app.read().ui.bootstrap_loading;
    // Accepted route navigation owns closing the drawer.
    let load_chat = move |id| {
        on_load_chat.call(id);
    };
    let (search_label, placeholder) = if selected_project_list().is_some() {
        ("Search project chats", "Search project chats...")
    } else if all_chats() {
        ("Search chat", "Search chats...")
    } else {
        ("Search chat", "Search all chats...")
    };

    rsx! {
        style { dangerous_inner_html: include_str!("phone.css") }
        style { dangerous_inner_html: crate::components::shared::sidebar::MARKS_STYLE }
        style { dangerous_inner_html: crate::components::shared::avatar::STYLE }
        if dashboard_open() {
            dashboard::Dashboard { app, on_load_chat, dashboard_open, on_close: move |_| dashboard_open.set(false) }
        }
        if scheduled_open() { dashboard::Scheduled { app, on_close: move |_| scheduled_open.set(false) } }
        // Always mounted so the scrim fades with the drawer instead of popping.
        Button {
            class: "mobile-drawer-scrim fixed inset-0 z-[3000] border-0 bg-black/10",
            aria_label: "Close navigation", tabindex: "-1", aria_hidden: "true",
            onclick: move |_| {
                if click_gate.as_ref().is_some_and(|gate| !gate.allowed()) { return; }
                search_active.set(false);
                search_parent.set(None);
                selected_project_list.set(None);
                all_chats.set(false);
                search_query.set(String::new());
                on_close.call(());
                super::focus_mobile_surface("mobile-navigation-trigger");
            },
        }
        Aside {
            id: "mobile-navigation-drawer",
            "data-sidebar-dragging": organizer.dragging().to_string(),
            class: drawer_class,
            role: "dialog",
            aria_label: "Navigation",
            inert: if open { None } else { Some("") },
            aria_modal: if open { "true" } else { "false" },
            tabindex: "-1",
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape && !event.is_composing() && event.default_action_enabled() {
                event.prevent_default();
                event.stop_propagation();
                if search_mode {
                    leave_list_mode();
                } else {
                    on_close.call(());
                    super::focus_mobile_surface("mobile-navigation-trigger");
                }
            },
            if page_open {
                Div { class: "phone-browse-heading",
                    Button { class: "phone-icon-button", r#type: "button", aria_label: "Back to navigation", onclick: move |_| leave_list_mode(),
                        Icon { name: "back" }
                    }
                    h2 { if let Some(project) = selected_project_list() { "{project.title}" } else if all_chats() { "All chats" } else { "Projects" } }
                }
            }
            Div { class: "mobile-search-header", "data-list": page_open.to_string(),
                Div { class: "mobile-search-bar",
                    Button { class: "phone-icon-button mobile-search-icon-btn", r#type: "button",
                        aria_label: if search_mode { "Close search" } else { "Open search" },
                        onclick: move |_| {
                            if search_mode {
                                leave_list_mode();
                            } else {
                                search_active.set(true);
                                pane_width.set(viewport_width());
                            }
                        },
                        // The magnifier turns away while the back arrow turns in.
                        span { class: "phone-search-symbol", "data-symbol": "search", aria_hidden: "true", Icon { name: "search" } }
                        span { class: "phone-search-symbol", "data-symbol": "back", aria_hidden: "true", Icon { name: "back" } }
                    }
                    if search_mode {
                        Input {
                            id: "mobile-navigation-search",
                            class: "mobile-search-input",
                            r#type: "search", autocomplete: "off", spellcheck: "false",
                            // The existing focus owner waits for this exact
                            // mount and current active branch/generation.
                            // No delayed request may outlive Search/close.
                            autofocus: open && !page_open,
                            onpointerdown: move |event: PointerEvent| event.stop_propagation(),
                            aria_label: search_label,
                            placeholder,
                            value: "{search_query}",
                            oninput: move |event: FormEvent| search_query.set(event.value()),
                        }
                    } else {
                        Button { class: "mobile-search-text-btn", r#type: "button",
                            onclick: move |_| {
                                search_active.set(true);
                                pane_width.set(viewport_width());
                            },
                            "Search"
                        }
                    }
                    if search_mode && !search_query().is_empty() {
                        Button { class: "phone-icon-button", r#type: "button", aria_label: "Clear search",
                            onclick: move |_| { search_query.set(String::new()); super::focus_mobile_surface("mobile-navigation-search"); },
                            Icon { name: "x" }
                        }
                    }
                }
            }

            Nav { class: "mobile-sidebar-nav", aria_label: "Primary navigation", hidden: search_mode,
                Button { class: "nav-row new-chat", r#type: "button", onclick: move |_| { on_new_chat.call(()); },
                    Icon { name: "edit" } "New chat"
                }
                Button { class: "nav-row", r#type: "button", onclick: move |_| { scheduled_open.set(true); on_close.call(()); },
                    Icon { name: "calendar" } "Scheduled"
                }
            }

            Div { class: "mobile-drawer-body",
                OrganizationStatus {}
                if let Some(project) = selected_project_list() {
                    ProjectPage { needle: needle.clone(), project, selected_chat, on_load_chat, on_done: move |_| leave_list_mode() }
                } else if all_chats() {
                    Div { class: "phone-project-page",
                        PagedChatList { group: ChatGroup::All, label: "All chats", query: needle.clone(), selected_chat,
                            on_load_chat: move |id| if on_load_chat.call(id) { leave_list_mode(); },
                        }
                    }
                }
                if search_active() {
                    RetainedList { class: "mobile-sidebar-retained-track", hidden: page_open,
                        DragScroll { class: "sidebar-pane-scroll", role: "region", aria_label: "Search results",
                            onmounted: move |event| search_pages.mount(event),
                            Div { class: "phone-results",
                                if let Some(total) = match_count {
                                    p { class: "phone-section", role: "status",
                                        if total == 1 { "1 match" } else { "{total} matches" }
                                    }
                                }
                                if !has_search_results && search_page.started && !search_page.loading && search_page.error.is_none() {
                                    p { class: "phone-status", role: "status", "No results" }
                                } else {
                                    if !matching_chats.is_empty() {
                                        Div { class: "phone-section", if query_ready { "Chats" } else { "Recent chats" } }
                                        ReorderList { rows: matching_chats, selected_chat, on_load_chat: load_chat, revision: search_page.revision, refresh_failed: search_page.refresh_failed() }
                                    }
                                    if !matching_projects.is_empty() {
                                        Div { class: "phone-section", "Projects" }
                                        for project in matching_projects {
                                            ProjectResult {
                                                key: "{crate::features::projects::key(&project)}",
                                                on_open: {
                                                    let project = project.clone();
                                                    move |_| {
                                                        search_parent.set(Some(search_query()));
                                                        open_page(project.clone());
                                                    }
                                                },
                                                project,
                                            }
                                        }
                                    }
                                }
                                if query_ready { PageStatus { pager: search_pages } }
                            }
                        }
                    }
                }
                // Retain the underlying three-panel track through Search/Back.
                // Paging state and mounted scroll viewports never become a cold view.
                RetainedList { class: "mobile-sidebar-retained-track", hidden: search_mode,
                    SidebarTabs { mode, on_select: move |next: SidebarMode| app.write().ui.sidebar_mode = next }
                    SidebarTrack { mode,
                        Div { class: PANEL_CLASS, id: "sidebar-Bots", role: "tabpanel", aria_labelledby: "sidebar-tab-Bots", inert: panel_inert(mode, SidebarMode::Bots),
                            Div { class: "sidebar-pane-scroll bots",
                                bots::BotsPane { app, selected_chat, on_load_chat: load_chat,
                                    // A bot opens its newest chat, or a new one with it (mock openBot);
                                    // the chat's header opens the bot's page.
                                    on_open_bot: move |id| {
                                        crate::features::bots::open_thread(app, id);
                                        on_close.call(());
                                    },
                                    on_hold: move |(bot, point)| bot_sheet.set(Some(sheet::BotSheet::new(bot, point))),
                                    on_release: move |_| if let Some(sheet) = bot_sheet.write().as_mut() { sheet.held = false; },
                                }
                            }
                        }
                        Div { class: PANEL_CLASS, id: "sidebar-Projects", role: "tabpanel", aria_labelledby: "sidebar-tab-Projects", inert: panel_inert(mode, SidebarMode::Projects),
                            projects::ProjectsPane {
                                app, projects: projects.clone(), loading: loading_projects, selected_chat,
                                on_started: on_close,
                                on_load_chat: load_chat,
                                on_open: move |project| open_page(project),
                                on_create: move |_| on_open_modal.call(ModalView::CreateProject),
                            }
                        }
                        Div { class: PANEL_CLASS, id: "sidebar-Chats", role: "tabpanel", aria_labelledby: "sidebar-tab-Chats", inert: panel_inert(mode, SidebarMode::Chats),
                            // The chats outside any project (a project's chats live under it), then
                            // Show all for every chat on its own page.
                            PagedChatList { group: ChatGroup::Unassigned, label: "Chats", selected_chat, on_load_chat: load_chat,
                                Button { class: "drawer-end-row", r#type: "button",
                                    onclick: move |_| {
                                        all_chats.set(true);
                                        search_query.set(String::new());
                                        pane_width.set(viewport_width());
                                    },
                                    span { "Show all" }
                                    span { class: "end-chevron", aria_hidden: "true", Icon { name: "right" } }
                                }
                            }
                        }
                    }
                }
            }
            // The footer occupies the same space before, during and after a
            // drawer gesture. `open` changes only after the finger releases.
            if !search_mode {
                footer::Footer { attention,
                    on_dashboard: move |_| { dashboard_open.set(true); on_close.call(()); },
                    on_usage: move |_| {
                        dioxus::router::navigator().push(crate::routes::AppRoute::SettingsSection {
                            section: crate::features::settings::SettingsTab::QuotaUsage.slug().into(),
                        });
                        on_close.call(());
                    },
                    on_settings: move |_| { on_open_modal.call(ModalView::Settings); on_close.call(()); },
                }
            }
        }
        // Outside the drawer so its transform cannot hold the sheet inside it.
        if let Some(open_sheet) = bot_sheet() {
            sheet::BotOptions {
                key: "{open_sheet.bot.id}",
                sheet: open_sheet,
                on_close: move |_| bot_sheet.set(None),
                on_release: move |_| if let Some(sheet) = bot_sheet.write().as_mut() { sheet.held = false; },
                on_edit: move |bot: Bot| crate::features::bots::open_edit(app, &bot),
                on_remove: move |bot| removing.set(Some(bot)),
            }
        }
        if let Some(bot) = removing() {
            crate::features::dialogs::ConfirmSettingsActionDialog {
                title: format!("Remove {}?", bot.name),
                description: "Its chats stay. It stops answering.",
                action: "Remove",
                on_cancel: move |_| removing.set(None),
                on_confirm: move |_| {
                    let Some(bot) = removing.take() else { return };
                    crate::features::bots::remove(app, bot_connection.as_ref(), bot.id, Default::default());
                },
            }
        }
    }
}

/// One project in the main Search results.
#[component]
fn ProjectResult(project: SidebarItem, on_open: EventHandler<()>) -> Element {
    rsx! {
        Button { class: "phone-project", r#type: "button", title: "{project.title}", onclick: move |_| on_open.call(()),
            Icon { name: "folder" }
            span { class: "ellipsis", "{project.title}" }
        }
    }
}

fn filtered_items(items: &[SidebarItem], needle: &str) -> Vec<SidebarItem> {
    items
        .iter()
        .filter(|item| needle.is_empty() || item.title.to_lowercase().contains(needle))
        .cloned()
        .collect()
}

/// The opened project's chats, paged from the machine.
#[component]
fn ProjectPage(
    needle: String,
    project: SidebarItem,
    selected_chat: usize,
    on_load_chat: Callback<usize, bool>,
    on_done: EventHandler<()>,
) -> Element {
    // Registered directories without a project id have no chats to page.
    if project.id == 0 {
        return rsx! {};
    }
    // Edit project opens the project's settings page (mock `editProject`).
    let settings = project.directory_id.clone().or_else(|| {
        let app = try_consume_context::<Signal<AppState>>()?;
        let state = app.read();
        state
            .projects
            .registered
            .iter()
            .find(|registered| registered.record_id.map(|id| id as usize) == Some(project.id))
            .map(|registered| registered.id.clone())
    });
    rsx! {
        Div { class: "phone-project-page",
            if let Some(item) = settings {
                Div { class: "phone-project-edit",
                    Button { class: "phone-project-edit-button", r#type: "button", aria_label: "Edit {project.title}",
                        onclick: move |_| { dioxus::router::navigator().push(crate::routes::AppRoute::SettingsDetail { section: "projects".into(), item: item.clone() }); },
                        "Edit project"
                    }
                }
            }
            PagedChatList {
                group: ChatGroup::Project(project.id as i64), label: project.title, query: needle, selected_chat,
                on_load_chat: move |id| if on_load_chat.call(id) { on_done.call(()); },
            }
        }
    }
}

/// Leave the raised chat card visible beside the phone sidebar.
pub(crate) const DRAWER_MAX_WIDTH: f64 = 400.0;
pub(crate) fn mobile_drawer_width(viewport: f64) -> f64 {
    (viewport - 24.0).max(0.0).min(DRAWER_MAX_WIDTH)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phone_navigation_leaves_the_chat_card_visible() {
        for width in [320.0, 393.0, 436.6666667, 768.0] {
            assert_eq!(mobile_drawer_width(width), (width - 24.0).min(400.0));
            assert!(mobile_drawer_width(width) < width);
        }
    }

    fn drawer(open: bool) -> String {
        fn fixture(open: bool) -> Element {
            let app = use_signal(crate::models::AppState::default);
            use_context_provider(|| app);
            let width = Signal::new(320.0);
            let app = Signal::new(AppState::default());
            rsx! { MobileNavigationDrawer {
                open, projects: vec![], selected_chat: 0, on_new_chat: |_| false,
                on_load_chat: |_| false, on_open_modal: |_| {}, on_close: |_| {},
                width, app,
            } }
        }
        let mut dom = VirtualDom::new_with_props(fixture, open);
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn navigation_omits_removed_and_placeholder_sections() {
        for open in [false, true] {
            let html = drawer(open);
            for absent in ["Agents", "Skills", "Tasks", "Workflows", "Log out"] {
                assert!(!html.contains(absent), "Unexpected sidebar piece: {absent}");
            }
            for expected in [
                "phone-drawer-actions",
                "aria-label=\"Machine: This machine\"",
                "aria-label=\"Dashboard\"",
                "aria-label=\"Usage\"",
                "aria-label=\"Settings\"",
                "id=\"account-settings\"",
                "Scheduled",
                "Show all",
            ] {
                assert!(html.contains(expected), "{expected}: {html}");
            }
        }
    }

    #[test]
    fn the_drawer_reads_like_the_desktop_sidebar() {
        let html = drawer(true);
        let order = [
            "aria-label=\"Open search\"",
            ">Search<",
            "class=\"nav-row new-chat\"",
            ">Scheduled<",
            "id=\"sidebar-tab-Bots\"",
            "id=\"sidebar-tab-Projects\"",
            "id=\"sidebar-tab-Chats\"",
            "id=\"sidebar-Bots\"",
            "New bot",
            "id=\"sidebar-Projects\"",
            "New project",
            "id=\"sidebar-Chats\"",
            "phone-drawer-actions",
        ];
        let mut at = 0;
        for piece in order {
            let found = html[at..]
                .find(piece)
                .unwrap_or_else(|| panic!("{piece} after {at}: {html}"));
            at += found + piece.len();
        }
        // Options live in hold sheets; the rows carry none.
        for absent in ["Options for", "class=\"sheet-grabber\""] {
            assert!(!html.contains(absent), "{absent}");
        }
    }

    #[test]
    fn main_search_filters_projects_without_the_extra_page() {
        let projects = (1..=12)
            .map(|id| SidebarItem {
                directory_id: None,
                id,
                title: format!("Site {id}"),
                location: None,
                made_by: None,
            })
            .collect::<Vec<_>>();
        assert_eq!(filtered_items(&projects, "site 1").len(), 4);
        assert!(!drawer(true).contains("Find a project"));
    }

    #[test]
    fn a_project_page_pages_its_chats_from_the_machine() {
        fn fixture() -> Element {
            let app = use_signal(crate::models::AppState::default);
            use_context_provider(|| app);
            rsx! { ProjectPage {
                needle: String::new(), selected_chat: 1,
                project: SidebarItem { directory_id: None, id: 1, title: "d".into(), location: None, made_by: None },
                on_load_chat: |_| false, on_done: |_| {},
            } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("phone-project-page"));
        assert!(html.contains("aria-label=\"d\""));
        assert!(!html.contains("New project"));
    }
}
