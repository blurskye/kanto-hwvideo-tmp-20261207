//! One project catalog and selection across composer, sidebar and compact views.
mod add;
mod controller;
pub(crate) mod editor;
pub(crate) mod state;
pub(crate) mod worktrees;
use super::draft::Edit;
use crate::features::conversations::composer::{RuntimePicker, RuntimePickerOption};
use crate::features::provider_catalog::state::RuntimePickerView;
use crate::models::AppState;
use crate::models::ModalView;
use crate::primitives::controls::{Button, Div};
pub(crate) use add::{AddProjectDialog, Page as AddPage};
pub(crate) use controller::{
    apply_chat_snapshot, blocker, catalog, directory_locked, key, refresh_chat_project,
    restore_chat_directory, select_value, selected_label, selected_record, selected_title,
    selected_value, selection_ready,
};
use controller::{submit, Intent};
use dioxus::prelude::*;

const NO_PROJECT: &str = "No project";

pub(crate) fn options(state: &AppState) -> Vec<RuntimePickerOption> {
    let mut rows = vec![RuntimePickerOption {
        group: None,
        provider_id: None,
        value: String::new(),
        label: "Auto".into(),
        detail: "A private working folder for this chat".into(),
        notice: None,
    }];
    rows.extend(catalog(state).iter().map(|row| {
        RuntimePickerOption {
            group: None,
            provider_id: None,
            value: key(row),
            label: row.title.clone(),
            detail: row
                .location
                .clone()
                .unwrap_or_else(|| "Directory required".into()),
            notice: None,
        }
    }));
    rows
}

#[component]
pub(crate) fn ProjectPicker(
    mut app: Signal<AppState>,
    #[props(default = true)] trigger: bool,
) -> Element {
    let mut open = use_signal(|| false);
    let mut view = use_signal(Edit::default);
    use_effect(move || {
        if app.read().chat.loading_chat {
            if *open.peek() {
                open.set(false);
                view.set(Edit::default());
            }
            return;
        }
        if app.read().runtime.picker == Some(RuntimePickerView::Project) {
            view.set(Edit::default());
            open.set(true);
            app.write().runtime.picker = None;
        }
    });
    let wide = crate::routes::use_wide_layout();
    let snapshot = app.read();
    // The wide strip never says Auto: a chat without a project shows "No project".
    let label = if wide && selected_value(&snapshot).is_empty() {
        NO_PROJECT.to_owned()
    } else {
        selected_label(&snapshot)
    };
    let mut choices = options(&snapshot);
    if wide {
        for row in &mut choices {
            if row.value.is_empty() {
                // The mock's first row: no hint, just who decides.
                row.label = "Let the agent pick".into();
                row.detail.clear();
            }
        }
    }
    let busy = snapshot.projects.pending.is_some();
    let attached = !snapshot.chat.attachments.is_empty() || snapshot.chat.attachment_uploads > 0;
    let locked = directory_locked(&snapshot);
    let request = move |intent| {
        let expected = view.peek().clone();
        select_value(app, intent, move || {
            // A dismissed/reopened menu or newer/equal/composing path edit is
            // not the form that issued this request. Never close that new view.
            if view.try_peek().is_ok_and(|current| *current == expected) {
                if let Ok(mut value) = open.try_write() {
                    *value = false;
                }
            }
        });
    };
    rsx! {
        RuntimePicker {
            kind: RuntimePickerView::Project, label, aria_label: "Choose project",
            open: open(), disabled: snapshot.chat.loading_chat, selection_disabled: locked,
            options: choices, selected_value: selected_value(&snapshot),
            trigger,
            on_toggle: move |_| { view.set(Edit::default()); open.toggle(); },
            on_close: move |_| { view.set(Edit::default()); open.set(false); },
            on_select: move |id: String| {
                if directory_locked(&app.peek()) { return; }
                request(id);
            },
            footer: rsx! {
                Div { class: "composer-project-actions border-t border-kanto-border pt-1",
                    // The wide popup has no explanation footers; its rows say enough.
                    if !wide && snapshot.chat.selected_chat>0 { p {class:"px-2 py-1 text-xs text-kanto-muted","Choosing a project moves this chat."} }
                    if !wide && attached { p { class: "px-2 py-1 text-xs text-kanto-muted", "Remove attachments before switching directories." } }
                    if !wide && catalog(&snapshot).is_empty() { NoProjects { on_create: move |_| open_create(app) } }
                    Button { r#type: "button", class: "composer-project-action", onclick: move |_| {
                        view.set(Edit::default());
                        open.set(false);
                        app.write().ui.active_modal = Some(ModalView::OpenDirectory);
                    },
                        if wide { crate::components::shared::icons::IconPlus {} }
                        if wide { "Open folder…" } else { "Open directory…" }
                    }
                }
            },
        }
    }
}

/// Reads the access each project last used, once per signed-in owner. New
/// chats not picked by hand wait for it and follow it; a failed read stays
/// quiet and lets them use the default.
pub(crate) fn use_remembered_access(app: Signal<AppState>) {
    let owner = use_memo(move || state::access_owner(&app.read()));
    use_effect(move || {
        if let Some(owner) = owner() {
            load_remembered(app, owner);
        }
    });
}

fn load_remembered(mut app: Signal<AppState>, owner: state::AccessOwner) {
    use kanto_client::projects::ProjectConnection as _;
    app.with_mut(|state| state.projects.remembered.track());
    let source = crate::features::run_view::capture(app);
    // On the app root, not the connection: a reconnect must not cancel the
    // read and leave new chats waiting. The owner check keeps it private.
    spawn(async move {
        let result = async { source.owner_endpoint()?.remembered_access().await }.await;
        app.with_mut(|state| state::settle_remembered(state, owner, result.ok()));
    });
}

/// Reads the project folders and records again (after Setup added some).
pub(crate) fn refresh(app: Signal<AppState>) {
    submit(app, Intent::Refresh, || {});
}

/// Opens Add project for callers without a sidebar handler.
pub(crate) fn open_create(mut app: Signal<AppState>) {
    app.write().ui.active_modal = Some(ModalView::CreateProject);
}

/// The empty project list: one plain sentence and the action that fills it.
#[component]
pub(crate) fn NoProjects(on_create: EventHandler<()>) -> Element {
    rsx! {
        Div { class: "flex flex-col items-start gap-2 px-2 py-3 text-xs text-kanto-muted",
            p { class: "m-0", "No projects yet. Create one to group chats that share a folder." }
            Button { r#type: "button", class: "kanto-button", onclick: move |_| on_create.call(()), "Create project" }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::session::Connection;
    use kanto_client::connection::ClientError;

    #[test]
    fn empty_wide_picker_keeps_choices_and_folder_action_without_creation_help() {
        fn fixture() -> Element {
            let app = use_signal(|| {
                let mut state = AppState::default();
                state.runtime.picker = Some(RuntimePickerView::Project);
                state
            });
            rsx! { ProjectPicker { app } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        for _ in 0..3 {
            dom.render_immediate_to_vec();
        }
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Let the agent pick"));
        assert!(html.contains("Open folder…"));
        assert_eq!(html.matches("composer-project-actions").count(), 1);
        assert!(!html.contains("<p ") && !html.contains("<p>"));
        assert!(!html.contains("Create project"));
        assert!(!html.contains("kanto-button"));
    }

    #[test]
    fn directory_selection_is_locked_for_uploads_and_composition() {
        let mut state = AppState::default();
        assert!(!directory_locked(&state));
        state.chat.attachment_uploads = 1;
        assert!(directory_locked(&state));
        state.chat.attachment_uploads = 0;
        state.chat.draft_activity.composition(true);
        assert!(directory_locked(&state));
        state.chat.draft_activity.composition(false);
        state.projects.pending = Some(Edit::default());
        assert!(directory_locked(&state));
        state.projects.pending = None;
        state.chat.loading_chat = true;
        assert!(directory_locked(&state));
    }

    #[test]
    fn composer_and_sidebar_share_saved_projects_and_directory_identity() {
        let mut state = AppState::default();
        state
            .projects
            .items
            .push(crate::features::projects::state::SidebarItem {
                id: 7,
                title: "d".into(),
                location: Some("~/dev".into()),
                directory_id: None,
                made_by: None,
            });
        assert_eq!(catalog(&state)[0].title, "d");
        assert_eq!(options(&state)[1].label, "d");
        assert_eq!(options(&state)[1].value, key(&catalog(&state)[0]));
        state.chat.pinned_project_id = Some(7);
        assert_eq!(selected_label(&state), "d");
        assert!(
            !selection_ready(&state),
            "A label must not silently use another directory"
        );
        state
            .projects
            .registered
            .push(kanto_contracts::projects::ProjectDirectory {
                id: "directory-id".into(),
                label: "dev".into(),
                path: "/projects/dev".into(),
                record_id: Some(7),
            });
        restore_chat_directory(&mut state);
        assert_eq!(state.projects.selected_id.as_deref(), Some("directory-id"));
        assert_eq!(selected_label(&state), "d");
        assert!(selection_ready(&state));
        assert_eq!(
            catalog(&state).len(),
            1,
            "Linked directory is not a second project"
        );
        state.projects.items.clear();
        assert_eq!(selected_label(&state), "Unavailable project");
        assert_eq!(state.chat.pinned_project_id, Some(7));
    }

    #[test]
    fn backend_auto_choice_updates_the_label_without_overriding_a_pending_user_choice() {
        let mut state = AppState::default();
        state.chat.selected_chat = 7;
        let selection = kanto_contracts::projects::ProjectSelection {
            record: Some(kanto_contracts::conversations::sessions::StoredProject {
                made_by: None,
                id: 9,
                title: "Chosen".into(),
                location: Some("/chosen".into()),
            }),
            directory: Some(kanto_contracts::projects::ProjectDirectory {
                id: "grant".into(),
                label: "chosen".into(),
                path: "/chosen".into(),
                record_id: Some(9),
            }),
        };
        apply_chat_snapshot(&mut state, selection.clone());
        assert_eq!(selected_label(&state), "Chosen");
        assert!(selection_ready(&state));
        assert_eq!(state.chat.pinned_project_id, Some(9));
        state.projects.pending = Some(Edit::default());
        apply_chat_snapshot(
            &mut state,
            kanto_contracts::projects::ProjectSelection {
                record: None,
                directory: None,
            },
        );
        assert_eq!(selected_label(&state), "Chosen");
    }

    #[test]
    fn default_directory_does_not_double_as_a_project_pin() {
        let state = AppState::default();
        let choices = options(&state);
        assert_eq!(choices.len(), 1);
        assert!(choices[0].value.is_empty());
        assert_eq!(choices[0].label, "Auto");
        assert!(choices[0].detail.contains("private working folder"));
    }
}
