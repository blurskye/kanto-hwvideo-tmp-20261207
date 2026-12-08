//! Page custody is distinct from selection. A new scope cannot adopt old drafts.
use super::catalog::SettingsScope;
use crate::{
    features::{
        draft::Edit,
        run_view::{self, Source},
        session::OwnerIdentity,
    },
    models::AppState,
};
use dioxus::prelude::*;

#[derive(Clone)]
pub(crate) struct PanelOwner {
    binding: Option<OwnerIdentity>,
    source: Option<Source>,
    project: Option<String>,
    project_epoch: Option<Edit>,
}
impl PanelOwner {
    pub(crate) fn capture(app: Signal<AppState>, scope: SettingsScope) -> Self {
        let state = app.peek();
        Self {
            binding: if scope == SettingsScope::Device {
                None
            } else {
                state.auth.owner_identity()
            },
            // Retain the ORIGINAL root/session/auth/runtime generations. Equal
            // labels after A-B-A or an unrelated reply cannot capture a new one.
            source: (scope != SettingsScope::Device).then(|| run_view::capture(app)),
            project: if scope == SettingsScope::Project {
                state.projects.selected_id.clone()
            } else {
                None
            },
            project_epoch: (scope == SettingsScope::Project)
                .then(|| state.ui.project_selection_view.clone()),
        }
    }
    pub(crate) fn current(&self, state: &AppState, scope: SettingsScope) -> bool {
        match scope {
            // Device preference custody is not the selected runtime's custody.
            SettingsScope::Device => self.source.is_none(),
            SettingsScope::Machine | SettingsScope::Project | SettingsScope::DeviceAndMachine => {
                // Same connection and sign-in only. Saving a provider or picking
                // a model or chat changes selection epochs, not the page owner.
                self.binding.is_some()
                    && self.binding == state.auth.owner_identity()
                    && self
                        .source
                        .as_ref()
                        .is_some_and(|source| source.root_current() && source.authority_current())
                    && (scope != SettingsScope::Project
                        || (self.project == state.projects.selected_id
                            && self.project_epoch.as_ref()
                                == Some(&state.ui.project_selection_view)))
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn root() -> Element {
        let relay = crate::features::authority_retirement::provide();
        crate::features::authority_retirement::provide_root_authority(&relay.capture());
        let mut app = use_signal(|| {
            let mut state = AppState::default();
            state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                runtime_id: "a".repeat(32),
                principal_id: "owner".into(),
                session_id: "1".repeat(64),
            });
            state.projects.selected_id = Some("A".into());
            state
        });
        use_hook(move || {
            let device = PanelOwner::capture(app, SettingsScope::Device);
            let project = PanelOwner::capture(app, SettingsScope::Project);
            let machine = PanelOwner::capture(app, SettingsScope::Machine);
            assert!(project.current(&app.peek(), SettingsScope::Project));
            assert!(
                machine.current(&app.peek(), SettingsScope::Machine),
                "positive original root before stale assertions"
            );
            app.with_mut(|state| {
                state.chat.selected_chat = 9;
                state.chat.attachment_epoch += 1;
                state.auth.selection_epoch = Edit::default();
                state.runtime.selection_epoch = Edit::default();
            });
            assert!(project.current(&app.peek(), SettingsScope::Project));
            assert!(machine.current(&app.peek(), SettingsScope::Machine));
            app.with_mut(|state| {
                state.projects.selected_id = Some("B".into());
                state.ui.project_selection_view = Edit::default();
            });
            app.with_mut(|state| {
                state.projects.selected_id = Some("A".into());
                state.ui.project_selection_view = Edit::default();
            });
            assert!(device.current(&app.peek(), SettingsScope::Device));
            assert!(!project.current(&app.peek(), SettingsScope::Project));
            assert!(machine.current(&app.peek(), SettingsScope::Machine));
            // Saving a provider account or choosing a model keeps the page.
            app.with_mut(|state| {
                state.auth.selection_epoch = Edit::default();
                state.runtime.selection_epoch = Edit::default();
            });
            assert!(machine.current(&app.peek(), SettingsScope::Machine));
            app.write().auth.binding.as_mut().unwrap().session_id = "2".repeat(64);
            assert!(!machine.current(&app.peek(), SettingsScope::Machine));
            assert!(device.current(&app.peek(), SettingsScope::Device));
        });
        rsx! {}
    }
    #[test]
    fn device_preferences_ignore_machine_switch_but_original_project_and_session_fences_remain() {
        VirtualDom::new(root).rebuild_in_place();
    }
}
