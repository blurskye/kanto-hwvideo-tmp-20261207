use super::*;
use std::{cell::RefCell, rc::Rc};

#[test]
fn access_labels_use_plain_names() {
    assert_eq!(label(AccessScope::ReadOnly), "Read only");
    assert_eq!(label(AccessScope::WorkspaceWrite), "Workspace write");
    assert_eq!(label(AccessScope::AutoReview), "Auto-review");
    assert_eq!(label(AccessScope::FullAccess), "Full access");
}

#[derive(Default)]
struct Probe {
    app: Option<Signal<AppState>>,
    store: Option<Store>,
}
impl PartialEq for Probe {
    fn eq(&self, other: &Self) -> bool {
        std::ptr::eq(self, other)
    }
}
fn root(probe: Rc<RefCell<Probe>>) -> Element {
    let relay = crate::features::authority_retirement::provide();
    crate::features::authority_retirement::provide_root_authority(&relay.capture());
    let app = use_signal(|| {
        let mut state = AppState::default();
        state.auth.binding = Some(SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "b".repeat(64),
        });
        state.chat.input = "retain this draft".into();
        crate::features::chat_sessions::state::synchronize(&mut state);
        state
    });
    let store = provide();
    use_hook(move || {
        *probe.borrow_mut() = Probe {
            app: Some(app),
            store: Some(store),
        }
    });
    rsx! {}
}

fn saved(chat_id: i64, scope: AccessScope) -> ChatRuntimeSelection {
    ChatRuntimeSelection {
        chat_id,
        model_selection: None,
        agent_id: "agent".into(),
        provider_id: "provider".into(),
        model_id: "model".into(),
        thinking_variant: kanto_contracts::providers::ThinkingVariant::Default,
        access_scope: Some(scope),
        worktree: None,
    }
}

#[test]
fn access_is_chat_local_captured_once_and_does_not_mutate_draft() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    dom.in_scope(ScopeId::APP, || {
        assert_eq!(capture(app).unwrap(), AccessScope::WorkspaceWrite);
        select(app, AccessScope::ReadOnly);
        let mut intent: AgentChatIntent =
            serde_json::from_str(r#"{"prompt":"inspect","access_scope":"workspace_write"}"#)
                .unwrap();
        bind_intent(app, &mut intent).unwrap();
        select(app, AccessScope::FullAccess);
        assert_eq!(
            intent.access_scope,
            AccessScope::ReadOnly,
            "already-captured intent is immutable"
        );
        assert_eq!(capture(app).unwrap(), AccessScope::FullAccess);
        app.write().chat.draft_activity.composition(true);
        select(app, AccessScope::ReadOnly);
        assert_eq!(
            capture(app).unwrap(),
            AccessScope::FullAccess,
            "IME still owns the draft"
        );
        app.write().chat.draft_activity.composition(false);
        app.with_mut(|state| {
            assert!(crate::features::chat_sessions::state::materialize(
                state, 0, 17, "Chat"
            ));
        });
        assert_eq!(capture(app).unwrap(), AccessScope::FullAccess);
        let mut store = probe.borrow().store.unwrap();
        store.0.write().clear();
        let source = run_view::capture(app);
        restore(&source, capture_restore(app), None);
        assert_eq!(
            capture(app).unwrap(),
            AccessScope::FullAccess,
            "restoring an absent preference keeps the same owner's explicit choice"
        );
        app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 18).unwrap());
        assert!(
            capture(app).is_err(),
            "an unread saved policy must not become a broader default"
        );
        let source = run_view::capture(app);
        restore(&source, capture_restore(app), None);
        assert_eq!(capture(app).unwrap(), AccessScope::WorkspaceWrite);
        app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 17).unwrap());
        assert_eq!(capture(app).unwrap(), AccessScope::FullAccess);
        assert_eq!(app.peek().chat.input, "retain this draft");
    });
}

#[test]
fn inactive_receipt_reconciles_only_captured_access_owner_and_preserves_newer_manual_edit() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let store = probe.borrow().store.unwrap();
    dom.in_scope(ScopeId::APP, || {
        select(app, AccessScope::ReadOnly);
        let sent_scope = capture(app).unwrap();
        let sent_key = key(&app.peek()).unwrap();
        let owner = crate::features::chat_sessions::active_owner(&app.peek()).unwrap();
        let ticket = Edit::default();
        app.write().chat.pending_submission = Some(ticket.clone());
        let (send, reference) =
            crate::features::chat_sessions::pending_send::retain_pending_for_test(app);
        assert_eq!(send.owner, owner);
        assert!(send.ticket == ticket);
        // Simulate an actual later preference revision at the same retained owner.
        store.update(sent_key, Some(AccessScope::FullAccess), None, None);
        app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 9).unwrap());
        let current_key = key(&app.peek()).unwrap();
        store.update(current_key, Some(AccessScope::WorkspaceWrite), None, None);
        let started = kanto_contracts::runs::StartedAgentRun {
            run_id: "origin-run".into(),
            chat_id: 17,
            title: "Origin".into(),
        };
        use kanto_contracts::runs::submissions::{
            ComposerAdmission, ComposerDraftDisposition, ComposerStartup, ComposerSubmissionReceipt,
        };
        let admission = ComposerAdmission {
            receipt: ComposerSubmissionReceipt {
                reference: reference.clone(),
                run: started.clone(),
                user_message_id: 1,
                accepted_at: 1,
                draft: ComposerDraftDisposition::NotSubmitted,
            },
            startup: ComposerStartup::NotAttemptedForObservedAcceptance,
        };
        assert!(
            crate::features::chat_sessions::pending_send::settle_pending_for_test(
                app, &send, &reference, &admission
            )
        );
        assert!(
            !crate::features::chat_sessions::pending_send::settle_pending_for_test(
                app, &send, &reference, &admission
            )
        );
        assert_eq!(capture(app).unwrap(), AccessScope::WorkspaceWrite);
        assert_eq!(app.peek().chat.selected_chat, 9);
        app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 17).unwrap());
        assert_eq!(capture(app).unwrap(), AccessScope::FullAccess);
        assert_eq!(
            sent_scope,
            AccessScope::ReadOnly,
            "frozen intent is not today's edited preference"
        );
        app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 0).unwrap());
        assert_eq!(
            capture(app).unwrap(),
            AccessScope::ReadOnly,
            "fresh chat zero starts with the access last picked in Chat, not the retired \
             owner's later preference"
        );
    });
}

#[test]
fn deliberate_intent_survives_reauth_and_empty_store_only_for_its_private_owner() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let mut store = probe.borrow().store.unwrap();
    dom.in_scope(ScopeId::APP, || {
        for scope in [AccessScope::ReadOnly, AccessScope::FullAccess] {
            select(app, scope);
            assert_eq!(
                crate::features::chat_sessions::retained_access_intent(&app.peek()),
                Some(scope)
            );
            let owner = crate::features::chat_sessions::active_owner(&app.peek()).unwrap();
            app.with_mut(|state| {
                state.auth.binding.as_mut().unwrap().session_id = "c".repeat(64);
                crate::features::chat_sessions::state::synchronize(state);
            });
            store.0.write().clear();
            assert_eq!(
                crate::features::chat_sessions::active_owner(&app.peek()),
                Some(owner)
            );
            assert_eq!(
                capture(app).unwrap(),
                scope,
                "reconnect must not invent a broader/narrower default"
            );
            let source = run_view::capture(app);
            restore(&source, capture_restore(app), None);
            assert_eq!(capture(app).unwrap(), scope);
            assert_eq!(
                crate::features::chat_sessions::retained_access_intent(&app.peek()),
                Some(scope)
            );
        }
        app.with_mut(|state| {
            state.auth.binding.as_mut().unwrap().principal_id = "different-owner".into();
            crate::features::chat_sessions::state::synchronize(state);
        });
        assert_eq!(capture(app).unwrap(), AccessScope::WorkspaceWrite);
        assert_eq!(
            crate::features::chat_sessions::retained_access_intent(&app.peek()),
            None
        );
        assert_eq!(
            store.0.peek().len(),
            1,
            "no account/device-wide default write"
        );
    });
}

#[test]
fn only_matched_saved_access_success_or_restore_updates_durable_intent() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let store = probe.borrow().store.unwrap();
    dom.in_scope(ScopeId::APP, || {
        app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 7).unwrap());
        let source = run_view::capture(app);
        restore(
            &source,
            capture_restore(app),
            Some(&saved(7, AccessScope::ReadOnly)),
        );
        assert_eq!(
            crate::features::chat_sessions::retained_access_intent(&app.peek()),
            Some(AccessScope::ReadOnly)
        );
        let key = key(&app.peek()).unwrap();
        for outcome in [
            Err(kanto_client::connection::ClientError::Forbidden),
            Ok(()),
        ] {
            let ticket = Edit::default();
            store.update(
                key.clone(),
                Some(AccessScope::FullAccess),
                Some(ticket.clone()),
                None,
            );
            finish_selection(
                &source,
                store,
                key.clone(),
                &Edit::default(),
                AccessScope::FullAccess,
                Ok(()),
            );
            assert_eq!(
                crate::features::chat_sessions::retained_access_intent(&app.peek()),
                Some(AccessScope::ReadOnly)
            );
            let success = outcome.is_ok();
            finish_selection(
                &source,
                store,
                key.clone(),
                &ticket,
                AccessScope::FullAccess,
                outcome,
            );
            assert_eq!(
                crate::features::chat_sessions::retained_access_intent(&app.peek()),
                Some(if success {
                    AccessScope::FullAccess
                } else {
                    AccessScope::ReadOnly
                })
            );
        }
        let ticket = Edit::default();
        store.update(
            key.clone(),
            Some(AccessScope::ReadOnly),
            Some(ticket.clone()),
            None,
        );
        app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 8).unwrap());
        finish_selection(&source, store, key, &ticket, AccessScope::ReadOnly, Ok(()));
        assert_eq!(
            crate::features::chat_sessions::retained_access_intent(&app.peek()),
            None
        );
        assert_eq!(app.peek().chat.input, "");
        app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 7).unwrap());
        assert_eq!(
            crate::features::chat_sessions::retained_access_intent(&app.peek()),
            Some(AccessScope::FullAccess)
        );
        assert!(
            capture(app).is_err(),
            "an unconfirmed old-source save cannot authorize sending"
        );
    });
}

#[test]
fn pending_or_unconfirmed_save_blocks_binding_and_stale_restore_does_not_win() {
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let store = probe.borrow().store.unwrap();
    dom.in_scope(ScopeId::APP, || {
        app.with_mut(|state| crate::features::chat_sessions::state::activate(state, 7).unwrap());
        let source = run_view::capture(app);
        let restore_token = capture_restore(app);
        let key = key(&app.peek()).unwrap();
        store.update(
            key.clone(),
            Some(AccessScope::ReadOnly),
            Some(Edit::default()),
            None,
        );
        assert!(store.blocks_retirement());
        assert!(capture(app).is_err());
        restore(
            &source,
            restore_token.clone(),
            Some(&saved(7, AccessScope::FullAccess)),
        );
        assert_eq!(store.view(&app.peek()).0, Some(AccessScope::ReadOnly));
        store.update(
            key.clone(),
            Some(AccessScope::ReadOnly),
            None,
            Some("Save unconfirmed".into()),
        );
        assert!(store.blocks_retirement());
        let mut intent: AgentChatIntent =
            serde_json::from_str(r#"{"prompt":"inspect","access_scope":"workspace_write"}"#)
                .unwrap();
        assert!(bind_intent(app, &mut intent).is_err());
        // The old reply still cannot overwrite the newer choice after its save
        // has settled; pending=false is not proof that the load was current.
        restore(
            &source,
            restore_token.clone(),
            Some(&saved(7, AccessScope::FullAccess)),
        );
        assert_eq!(store.view(&app.peek()).0, Some(AccessScope::ReadOnly));
        app.write().chat.attachment_epoch += 1;
        restore(
            &source,
            restore_token,
            Some(&saved(7, AccessScope::FullAccess)),
        );
        assert_eq!(store.view(&app.peek()).0, Some(AccessScope::ReadOnly));
        let current = run_view::capture(app);
        restore(
            &current,
            capture_restore(app),
            Some(&saved(8, AccessScope::FullAccess)),
        );
        assert!(
            capture(app).is_err(),
            "another chat's projection must not clear the local error"
        );
        restore(
            &current,
            capture_restore(app),
            Some(&saved(7, AccessScope::ReadOnly)),
        );
        assert_eq!(capture(app).unwrap(), AccessScope::ReadOnly);
        assert!(!store.blocks_retirement());
    });
}

#[test]
fn new_chats_follow_remembered_access_that_arrives_late_unless_picked_by_hand() {
    use crate::features::projects::state::{access_owner, RememberedAccess};
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    let store = probe.borrow().store.unwrap();
    dom.in_scope(ScopeId::APP, || {
        let owner = access_owner(&app.peek()).unwrap();
        let mut arrive = move |chat: AccessScope, lab: AccessScope| {
            let saved = kanto_contracts::projects::RememberedAccess {
                chat: Some(chat),
                projects: [("d:lab".to_owned(), lab)].into(),
            };
            let remembered = RememberedAccess::loaded(owner.clone(), saved);
            app.with_mut(|state| state.projects.remembered = remembered);
        };
        // Opened before the list: the default, until the list says otherwise.
        assert_eq!(capture(app).unwrap(), AccessScope::WorkspaceWrite);
        arrive(AccessScope::ReadOnly, AccessScope::AutoReview);
        assert_eq!(capture(app).unwrap(), AccessScope::ReadOnly);
        // Restoring an empty draft settles no level of its own.
        let source = run_view::capture(app);
        restore(&source, capture_restore(app), None);
        arrive(AccessScope::AutoReview, AccessScope::AutoReview);
        assert_eq!(capture(app).unwrap(), AccessScope::AutoReview);
        // A pick by hand in this chat wins over a list that arrives later.
        select(app, AccessScope::FullAccess);
        arrive(AccessScope::ReadOnly, AccessScope::AutoReview);
        assert_eq!(capture(app).unwrap(), AccessScope::FullAccess);
        // Moved into a project while empty, it follows that project's level.
        app.with_mut(|state| state.projects.selected_id = Some("d:lab".into()));
        follow_project(app, Some(store));
        assert_eq!(capture(app).unwrap(), AccessScope::AutoReview);
        arrive(AccessScope::ReadOnly, AccessScope::ReadOnly);
        assert_eq!(capture(app).unwrap(), AccessScope::ReadOnly);
        // Another person on this machine never sees this list. (Saved chats
        // ignore it: see access_is_chat_local_captured_once_and_does_not_mutate_draft.)
        app.with_mut(|state| {
            state.auth.binding.as_mut().unwrap().principal_id = "different-owner".into();
            crate::features::chat_sessions::state::synchronize(state);
        });
        assert_eq!(capture(app).unwrap(), AccessScope::WorkspaceWrite);
    });
}

#[test]
fn a_new_chats_first_send_waits_for_remembered_access_and_a_failure_uses_the_default() {
    use crate::features::projects::state::{access_owner, settle_remembered};
    let probe = Rc::new(RefCell::new(Probe::default()));
    let mut dom = VirtualDom::new_with_props(root, probe.clone());
    dom.rebuild_in_place();
    let mut app = probe.borrow().app.unwrap();
    dom.in_scope(ScopeId::APP, || {
        let wait = Err::<AccessScope, String>("Wait for your default access setting.".into());
        let sign_in = |app: &mut Signal<AppState>, principal: &str| {
            app.with_mut(|state| {
                state.auth.binding.as_mut().unwrap().principal_id = principal.into();
                crate::features::chat_sessions::state::synchronize(state);
            });
        };
        let saved = kanto_contracts::projects::RememberedAccess {
            chat: Some(AccessScope::ReadOnly),
            projects: Default::default(),
        };
        // The read started: the default may be wider, so the send waits.
        let first = access_owner(&app.peek()).unwrap();
        app.with_mut(|state| state.projects.remembered.track());
        assert_eq!(capture(app), wait);
        assert!(blocked(app));
        // Someone else's read settles nothing here.
        let other = ("a".repeat(32), "someone-else".to_owned());
        app.with_mut(|state| settle_remembered(state, other, Some(saved.clone())));
        assert_eq!(capture(app), wait);
        app.with_mut(|state| settle_remembered(state, first, Some(saved)));
        assert_eq!(capture(app).unwrap(), AccessScope::ReadOnly);
        assert!(!blocked(app));
        // A new person waits for their own read; a failed one uses the default.
        sign_in(&mut app, "second-owner");
        assert_eq!(capture(app), wait);
        let second = access_owner(&app.peek()).unwrap();
        app.with_mut(|state| settle_remembered(state, second, None));
        assert_eq!(capture(app).unwrap(), AccessScope::WorkspaceWrite);
        // A pick by hand sends at once, read or not.
        sign_in(&mut app, "third-owner");
        assert_eq!(capture(app), wait);
        select(app, AccessScope::FullAccess);
        assert_eq!(capture(app).unwrap(), AccessScope::FullAccess);
    });
}
