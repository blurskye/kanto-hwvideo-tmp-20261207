//! Device-local startup and new-chat choices. Existing chats keep their own access.
use crate::features::appearance::SAVE_ERROR;
use crate::platform::preferences::{self, Preference};
use dioxus::{
    core::{current_scope_id, Runtime},
    prelude::*,
};
use kanto_contracts::runs::access::AccessScope;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum OpenWith {
    #[default]
    LastChat,
    NewChat,
    Dashboard,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Choices {
    pub open_with: OpenWith,
    pub access: AccessScope,
    pub confirm_delete: bool,
    /// Sidebar bots keep their order instead of the last one to move rising to the top.
    pub bots_in_place: bool,
}
impl Default for Choices {
    fn default() -> Self {
        Self {
            open_with: OpenWith::LastChat,
            access: AccessScope::WorkspaceWrite,
            confirm_delete: true,
            bots_in_place: false,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) struct GeneralPreferences {
    pub value: Signal<Choices>,
    pub ready: Signal<bool>,
    pub saving: Signal<bool>,
    notices: crate::features::notice::Notices,
    pub(super) load_failed: Signal<bool>,
    pub(super) retry: Signal<crate::features::draft::Edit>,
    owner: ScopeId,
}
pub(crate) fn provide() {
    let mut owner = GeneralPreferences {
        value: use_signal(Choices::default),
        ready: use_signal(|| false),
        saving: use_signal(|| false),
        notices: crate::features::notice::use_notices(),
        load_failed: use_signal(|| false),
        retry: use_signal(crate::features::draft::Edit::default),
        owner: current_scope_id(),
    };
    use_context_provider(|| owner);
    let app = try_consume_context::<Signal<crate::models::AppState>>();
    let selection = crate::features::device_preferences::use_read_selection(app);
    let authority = try_consume_context::<crate::features::authority_retirement::RootAuthority>();
    use_effect(move || {
        let _ = selection();
        let _ = authority.map(|root| root.epoch());
        let retry = owner.retry.read().clone();
        if *owner.ready.peek() {
            return;
        }
        owner.load_failed.set(false);
        let selection_current = crate::features::device_preferences::read_is_current(app);
        spawn(async move {
            let current = || selection_current() && *owner.retry.peek() == retry;
            let result = crate::features::appearance::retry_device_read(|| async {
                if !current() {
                    return Err(());
                }
                preferences::load(Preference::General)
                    .await
                    .map_err(|_| ())?
                    .as_deref()
                    .map(serde_json::from_str)
                    .transpose()
                    .map_err(|_| ())
            })
            .await;
            if current() {
                owner.accept_read(result);
            }
        });
    });
}
impl GeneralPreferences {
    fn accept_read(&mut self, result: Result<Option<Choices>, ()>) {
        if let Ok(value) = result {
            if let Some(value) = value {
                self.value.set(value);
            }
            self.ready.set(true);
            self.load_failed.set(false);
        } else {
            self.load_failed.set(true);
        }
    }

    pub(super) fn change(mut self, value: Choices) {
        if !*self.ready.peek() || *self.saving.peek() {
            return;
        }
        self.saving.set(true);
        self.notices.withdraw(SAVE_ERROR);
        Runtime::current().spawn(self.owner, async move {
            let saved = match serde_json::to_string(&value) {
                Ok(raw) => preferences::save(Preference::General, raw).await.is_ok(),
                Err(_) => false,
            };
            self.finish_save(value, saved);
        });
    }

    fn finish_save(&mut self, value: Choices, saved: bool) {
        if saved {
            self.value.set(value);
        } else {
            self.notices.show(SAVE_ERROR);
        }
        self.saving.set(false);
    }
}
pub(crate) fn confirm_delete() -> bool {
    try_consume_context::<GeneralPreferences>()
        .is_none_or(|p| !*p.ready.peek() || p.value.peek().confirm_delete)
}

/// Whether the sidebar keeps bots in their own order (Settings › Bots).
pub(crate) fn bots_in_place() -> bool {
    try_consume_context::<GeneralPreferences>()
        .is_some_and(|p| *p.ready.read() && p.value.read().bots_in_place)
}

/// Saves "Keep bots in place".
pub(super) fn set_bots_in_place(on: bool) {
    if let Some(owner) = try_consume_context::<GeneralPreferences>() {
        let mut next = *owner.value.peek();
        next.bots_in_place = on;
        owner.change(next);
    }
}

/// Saves the access new chats start with on this device (Setup's Access step).
pub(crate) fn set_default_access(scope: AccessScope) {
    if let Some(owner) = try_consume_context::<GeneralPreferences>() {
        let mut next = *owner.value.peek();
        if next.access != scope {
            next.access = scope;
            owner.change(next);
        }
    }
}

pub(crate) fn default_access() -> Option<AccessScope> {
    match try_consume_context::<GeneralPreferences>() {
        Some(p) => (*p.ready.read()).then(|| p.value.read().access),
        None => Some(Choices::default().access),
    }
}

/// A loaded owner holding `value`, for component tests.
#[cfg(test)]
pub(crate) fn provide_for_test(value: Choices) -> GeneralPreferences {
    let owner = GeneralPreferences {
        value: use_signal(|| value),
        ready: use_signal(|| true),
        saving: use_signal(|| false),
        notices: crate::features::notice::use_notices(),
        load_failed: use_signal(|| false),
        retry: use_signal(crate::features::draft::Edit::default),
        owner: current_scope_id(),
    };
    use_context_provider(|| owner)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_chat_without_saved_access_uses_the_loaded_device_default() {
        use crate::features::{authority_retirement, conversations::composer::access, run_view};
        use crate::models::AppState;

        fn scene() -> Element {
            let relay = authority_retirement::provide();
            authority_retirement::provide_root_authority(&relay.capture());
            let mut preferences = GeneralPreferences {
                value: use_signal(Choices::default),
                ready: use_signal(|| false),
                saving: use_signal(|| false),
                notices: crate::features::notice::use_notices(),
                load_failed: use_signal(|| false),
                retry: use_signal(crate::features::draft::Edit::default),
                owner: current_scope_id(),
            };
            use_context_provider(|| preferences);
            let app = use_signal(|| {
                let mut state = AppState::default();
                state.auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "owner".into(),
                    session_id: "b".repeat(64),
                });
                state.chat.selected_chat = 17;
                crate::features::chat_sessions::state::synchronize(&mut state);
                state
            });
            let store = access::provide();
            let source = run_view::capture(app);
            access::restore(&source, access::capture_restore(app), None);
            assert_eq!(store.trigger_label(&app.peek()), Some("Access"));
            assert!(
                access::capture(app).is_err(),
                "the seed is not a saved preference"
            );
            preferences.accept_read(Ok(Some(Choices {
                access: AccessScope::ReadOnly,
                ..Choices::default()
            })));
            assert_eq!(store.trigger_label(&app.peek()), Some("Read only"));
            assert_eq!(access::capture(app).unwrap(), AccessScope::ReadOnly);
            rsx! {}
        }
        VirtualDom::new(scene).rebuild_in_place();
    }

    #[test]
    fn failed_startup_read_is_quiet_and_not_ready() {
        fn scene() -> Element {
            provide();
            let mut owner = use_context::<GeneralPreferences>();
            let saved = Choices {
                open_with: OpenWith::Dashboard,
                ..Choices::default()
            };
            owner.value.set(saved);
            owner.accept_read(Err(()));
            assert_eq!(*owner.value.peek(), saved);
            assert!(!*owner.ready.peek());
            assert!(*owner.load_failed.peek());
            rsx! {}
        }
        VirtualDom::new(scene).rebuild_in_place();
    }

    #[test]
    fn failed_startup_save_shows_the_notice_and_keeps_the_old_choice() {
        fn scene() -> Element {
            let app = use_context_provider(|| Signal::new(crate::models::AppState::default()));
            provide();
            let mut owner = use_context::<GeneralPreferences>();
            let old = *owner.value.peek();
            owner.finish_save(
                Choices {
                    open_with: OpenWith::Dashboard,
                    ..old
                },
                false,
            );
            assert_eq!(*owner.value.peek(), old);
            assert_eq!(app.peek().ui.notice.text(), Some(SAVE_ERROR));
            rsx! {}
        }
        VirtualDom::new(scene).rebuild_in_place();
    }

    #[test]
    fn startup_choices_round_trip_without_changing_access_implicitly() {
        for open_with in [OpenWith::LastChat, OpenWith::NewChat, OpenWith::Dashboard] {
            let chosen = Choices {
                open_with,
                access: AccessScope::FullAccess,
                confirm_delete: false,
                bots_in_place: true,
            };
            assert_eq!(
                serde_json::from_str::<Choices>(&serde_json::to_string(&chosen).unwrap()).unwrap(),
                chosen
            );
        }
        assert_eq!(
            serde_json::from_str::<Choices>("{}").unwrap(),
            Choices::default()
        );
        assert!(serde_json::from_str::<Choices>(r#"{"access":"invalid"}"#).is_err());
    }

    #[test]
    fn unresolved_default_cannot_grant_write_access() {
        fn scene() -> Element {
            provide();
            let mut owner = use_context::<GeneralPreferences>();
            use_hook(move || {
                assert_eq!(default_access(), None);
                owner.ready.set(true);
                assert_eq!(default_access(), Some(AccessScope::WorkspaceWrite));
            });
            rsx! {}
        }
        VirtualDom::new(scene).rebuild_in_place();
    }

    #[test]
    fn deletion_confirmation_is_safe_until_preferences_load() {
        fn scene() -> Element {
            provide();
            let mut owner = use_context::<GeneralPreferences>();
            use_hook(move || {
                assert!(confirm_delete());
                owner.value.write().confirm_delete = false;
                assert!(confirm_delete(), "unloaded preferences must still ask");
                owner.ready.set(true);
                assert!(!confirm_delete());
                owner.value.write().confirm_delete = true;
                assert!(confirm_delete());
            });
            rsx! {}
        }
        let mut dom = VirtualDom::new(scene);
        dom.rebuild_in_place();
    }
}
