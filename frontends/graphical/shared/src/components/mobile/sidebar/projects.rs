//! The drawer's Projects tab: each project folds its first chats; Show all opens the full list on its own page.
use crate::{
    components::{
        desktop::sidebar::icons::Icon,
        shared::sidebar::{
            browse::LoadingRows,
            project_tree::{needs_first, ProjectBranch},
            DragScroll,
        },
    },
    features::projects::{key, selected_value, state::SidebarItem},
    models::AppState,
    primitives::controls::Button,
};
use dioxus::prelude::*;

#[component]
pub(super) fn ProjectsPane(
    app: Signal<AppState>,
    projects: Vec<SidebarItem>,
    loading: bool,
    selected_chat: usize,
    on_load_chat: EventHandler<usize>,
    on_open: EventHandler<SidebarItem>,
    on_create: EventHandler<()>,
    on_started: EventHandler<()>,
) -> Element {
    let selected = selected_value(&app.read());
    rsx! {
        DragScroll { class: "sidebar-pane-scroll", role: "region", aria_label: "Projects",
            if loading && projects.is_empty() { LoadingRows {} }
            for (index, project) in needs_first(app, projects).into_iter().enumerate() {
                ProjectBranch {
                    key: "{key(&project)}",
                    initially_open: index < 2 || selected == key(&project),
                    app, project, selected_chat, on_load_chat, on_show_all: on_open, on_started,
                }
            }
            Button { class: "new-project-row", r#type: "button", onclick: move |_| on_create.call(()),
                Icon { name: "plus" } "New project"
            }
        }
    }
}
