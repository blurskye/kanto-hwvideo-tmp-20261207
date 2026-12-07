//! The wide sidebar: New chat, Search chats and Scheduled; a Bots | Projects |
//! Chats switcher over three sliding views; and a footer with the machine row,
//! Dashboard, Usage, and Settings. Projects fold their chats in place; Chats
//! lists the chats outside any project. Sizes and colours follow the design
//! mock in `sidebar.css`. Lists load on open and at the existing refresh points.
use crate::components::shared::sidebar::browse::PagedChatList;
use crate::components::shared::sidebar::project_tree::{needs_first, ProjectBranch};
use crate::components::shared::sidebar::tabs::{
    panel_inert, SidebarTabs, SidebarTrack, PANEL_CLASS,
};
use crate::components::shared::sidebar::{OrganizationStatus, WideRows, MARKS_STYLE};
use crate::features::projects::state::SidebarItem;
use crate::models::AppState;
use crate::models::ModalView;
use crate::models::SidebarMode;
use crate::primitives::controls::{Aside, Button, Div, Nav};
use dioxus::prelude::*;
use icons::Icon;
use kanto_contracts::conversations::browse::ChatGroup;
use kanto_frontend_shared::commands::shortcuts::ShortcutAction;

pub(crate) mod bots;
mod footer;
pub(crate) mod icons;
#[cfg(test)]
mod tests;

/// The key a shortcut is bound to, as the sidebar shows it.
fn shortcut(action: ShortcutAction) -> Option<String> {
    crate::features::shortcuts::effective()
        .label(action, crate::platform::input::shortcut_platform())
}

/// Unix seconds, ticking every 30 s so relative times stay current.
pub(crate) fn use_clock() -> Signal<i64> {
    let mut now = use_signal(crate::platform::clock::now_seconds);
    use_future(move || async move {
        loop {
            futures_timer::Delay::new(std::time::Duration::from_secs(30)).await;
            now.set(crate::platform::clock::now_seconds());
        }
    });
    now
}

#[component]
pub(crate) fn Sidebar(
    app: Signal<AppState>,
    active_modal: Option<ModalView>,
    projects: Vec<SidebarItem>,
    selected_chat: usize,
    selected_project: String,
    on_new_chat: EventHandler<()>,
    on_load_chat: EventHandler<usize>,
    on_open_modal: EventHandler<ModalView>,
    /// The Dashboard tab launcher; the narrow window has none.
    #[props(default)]
    dashboard: bool,
) -> Element {
    let organizer = crate::features::conversations::organize::provide();
    let mut app = app;
    let connection = try_consume_context::<crate::features::session::Connection>();
    let _ = crate::features::bots::use_bots(app, connection.clone(), true);
    let now = use_clock();
    let attention = crate::features::attention::use_feed(app);
    use_context_provider(|| WideRows { now, attention });
    let mode = app.read().ui.sidebar_mode;
    let scheduled = app.read().ui.desktop_scheduled;
    rsx! {
        style { dangerous_inner_html: include_str!("../shell.css") }
        style { dangerous_inner_html: include_str!("sidebar.css") }
        style { dangerous_inner_html: MARKS_STYLE }
        style { dangerous_inner_html: crate::components::shared::avatar::STYLE }
        Aside { id: "desktop-sidebar", tabindex: "0", aria_label: "Workspace navigation", class: "desktop-navigation", "data-focus-region": "true",
            style: format!("width:{}px", crate::components::desktop::SIDEBAR_WIDTH),
            "data-sidebar-dragging": organizer.dragging().to_string(),
            Div { class: "sidebar-body",
                Nav { class: "sidebar-nav", aria_label: "Primary navigation",
                    Button { class: "nav-row new-chat", r#type: "button",
                        onclick: move |_| on_new_chat.call(()),
                        Icon { name: "edit" } span { class: "nav-label", "New chat" }
                    }
                    Button { class: "nav-row", r#type: "button", onclick: move |_| on_open_modal.call(ModalView::Search),
                        Icon { name: "search" } span { class: "nav-label", "Search chats" }
                        if let Some(keys) = shortcut(ShortcutAction::SearchChats) { kbd { "{keys}" } }
                    }
                    Button { class: if scheduled { "nav-row active" } else { "nav-row" }, r#type: "button", aria_pressed: scheduled.to_string(),
                        onclick: move |_| app.with_mut(crate::features::workspace::tabs::show_scheduled),
                        Icon { name: "calendar" } span { class: "nav-label", "Scheduled" }
                    }
                }
                SidebarTabs { mode, desktop: true, on_select: move |next: SidebarMode| app.write().ui.sidebar_mode = next }
                OrganizationStatus {}
                SidebarTrack { mode,
                    Div { class: PANEL_CLASS, id: "sidebar-Bots", role: "tabpanel", aria_labelledby: "sidebar-tab-Bots", inert: panel_inert(mode, SidebarMode::Bots),
                        Div { class: "sidebar-pane-scroll bots",
                            bots::BotsPane { app, now, selected_chat, on_load_chat }
                        }
                    }
                    Div { class: PANEL_CLASS, id: "sidebar-Projects", role: "tabpanel", aria_labelledby: "sidebar-tab-Projects", inert: panel_inert(mode, SidebarMode::Projects),
                        Div { class: "sidebar-pane-scroll", role: "region", aria_label: "Projects", tabindex: "0",
                            // The first two projects start open, and so does the one you are in.
                            for (index, project) in needs_first(app, projects.clone()).into_iter().enumerate() {
                                ProjectBranch {
                                    key: "{crate::features::projects::key(&project)}",
                                    app, initially_open: index < 2 || selected_project == crate::features::projects::key(&project),
                                    project, selected_chat, on_load_chat,
                                }
                            }
                            Button { class: "new-project-row", r#type: "button",
                                onclick: move |_| on_open_modal.call(ModalView::CreateProject),
                                Icon { name: "plus" } span { class: "nav-label", "New project" }
                            }
                        }
                    }
                    Div { class: PANEL_CLASS, id: "sidebar-Chats", role: "tabpanel", aria_labelledby: "sidebar-tab-Chats", inert: panel_inert(mode, SidebarMode::Chats),
                        PagedChatList { group: ChatGroup::Unassigned, label: "Chats", selected_chat, on_load_chat }
                    }
                }
                footer::Footer { app, attention, dashboard, on_open_modal }
            }
        }
    }
}
