use super::*;
use crate::features::conversations::state::{ChatMessage, MessageRole};
fn app(principal: &str) -> AppState {
    let mut state = AppState::default();
    state.auth.binding = Some(SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: principal.into(),
        session_id: "b".repeat(64),
    });
    synchronize(&mut state);
    state
}
fn received(state: &mut AppState, text: &str) {
    state.chat.messages.push(ChatMessage {
        plan_request: false,
        attachments: Vec::new(),
        id: 1,
        role: MessageRole::Assistant,
        content: text.into(),
        tool: None,
        persisted: true,
        reminder_names: Vec::new(),
    });
}
#[test]
fn repeated_new_reuses_text_attachments_context_and_stable_editor() {
    let mut state = app("alice");
    let owner = state.chat_sessions.active;
    let epoch = state.chat.attachment_epoch;
    state.chat.input = "private unsent text".into();
    state
        .chat
        .attachments
        .push(kanto_contracts::attachments::StoredAttachment {
            id: "upload".into(),
            name: "notes.txt".into(),
            content_type: "text/plain".into(),
            size: 4,
        });
    state.projects.selected_id = Some("manual-project".into());
    state.runtime.model_override = Some("exact-model".into());
    for _ in 0..8 {
        assert!(!activate(&mut state, 0).unwrap());
    }
    assert_eq!(state.chat_sessions.entries.len(), 1);
    assert_eq!(state.chat_sessions.active, owner);
    assert_eq!(state.chat.attachment_epoch, epoch);
    assert_eq!(state.chat.input, "private unsent text");
    assert_eq!(state.chat.attachments.len(), 1);
    assert_eq!(
        state.projects.selected_id.as_deref(),
        Some("manual-project")
    );
    assert!(
        state.projects.chats.is_empty(),
        "New did not create canonical/sidebar records"
    );
}
#[test]
fn text_only_a_b_a_restores_chat_local_choices_without_reusing_request_epoch() {
    let mut state = app("alice");
    state.chat.input = "unsent".into();
    let edit = state.chat.draft_activity.edit.clone();
    let owner = state.chat_sessions.active;
    state.projects.selected_id = Some("project-a".into());
    state.runtime.model_override = Some("pin-a".into());
    state.auth.active_account_id = Some("account-a".into());
    let epoch_a = state.chat.attachment_epoch;
    activate(&mut state, 7).unwrap();
    state.chat.input = "B text".into();
    received(&mut state, "B authorized history");
    let epoch_b = state.chat.attachment_epoch;
    activate(&mut state, 0).unwrap();
    assert_eq!(state.chat.input, "unsent");
    assert!(state.chat.draft_activity.accepts(&edit));
    assert_eq!(state.chat_sessions.active, owner);
    assert_eq!(state.projects.selected_id.as_deref(), Some("project-a"));
    assert_eq!(state.runtime.model_override.as_deref(), Some("pin-a"));
    assert_eq!(state.auth.active_account_id.as_deref(), Some("account-a"));
    assert!(epoch_a < epoch_b && epoch_b < state.chat.attachment_epoch);
    activate(&mut state, 7).unwrap();
    assert_eq!(state.chat.input, "B text");
    assert_eq!(state.chat.messages[0].content, "B authorized history");
}
#[test]
fn close_and_reopen_hides_only_the_tab_not_its_dirty_buffer() {
    let mut state = app("alice");
    let draft = state.chat_sessions.active.unwrap();
    state.chat.input = "keep when closed".into();
    activate(&mut state, 7).unwrap();
    assert_eq!(close(&mut state, draft).unwrap(), Close::Closed);
    assert!(
        !state
            .chat_sessions
            .entries
            .iter()
            .find(|e| e.owner == draft)
            .unwrap()
            .open
    );
    activate(&mut state, 0).unwrap();
    assert_eq!(state.chat_sessions.active, Some(draft));
    assert_eq!(state.chat.input, "keep when closed");
    assert!(
        state
            .chat_sessions
            .entries
            .iter()
            .find(|e| e.owner == draft)
            .unwrap()
            .open
    );
}
#[test]
fn materialization_transfers_exactly_once_without_changing_editor_or_draft_edit() {
    let mut state = app("alice");
    let owner = state.chat_sessions.active;
    state.chat.input = "newer follow-up".into();
    let edit = state.chat.draft_activity.edit.clone();
    assert!(!materialize(&mut state, 0, 0, "invalid"));
    assert!(materialize(&mut state, 0, 7, "Durable title"));
    assert!(!materialize(&mut state, 0, 7, "duplicate"));
    assert_eq!(state.chat_sessions.active, owner);
    assert_eq!(state.chat.input, "newer follow-up");
    assert!(state.chat.draft_activity.accepts(&edit));
    activate(&mut state, 0).unwrap();
    assert_ne!(
        state.chat_sessions.active, owner,
        "Next New owns a distinct unsent editor only after acceptance"
    );
}
#[test]
fn different_principal_and_reconnect_keep_original_buffers_not_read_authority() {
    let mut state = app("alice");
    state.chat.input = "Alice private draft".into();
    received(&mut state, "Alice transcript");
    let alice = state.chat_sessions.active;
    state.auth.binding.as_mut().unwrap().principal_id = "bob".into();
    synchronize(&mut state);
    assert!(state.chat.messages.is_empty());
    assert!(state.chat.input.is_empty());
    assert_ne!(state.chat_sessions.active, alice);
    state.chat.input = "Bob draft".into();
    state.auth.binding.as_mut().unwrap().principal_id = "alice".into();
    state.auth.binding.as_mut().unwrap().session_id = "c".repeat(64);
    synchronize(&mut state);
    assert_eq!(state.chat_sessions.active, alice);
    assert_eq!(state.chat.input, "Alice private draft");
    assert!(
        state.chat.messages.is_empty(),
        "Old session transcript is not an authorization grant"
    );
}
#[test]
fn rejection_clears_only_affected_private_received_data_preserving_unsent_buffers() {
    let mut state = app("alice");
    activate(&mut state, 7).unwrap();
    received(&mut state, "A private history");
    state.chat.input = "A private unsent".into();
    let a = Key::capture(&state, 7).unwrap();
    activate(&mut state, 8).unwrap();
    received(&mut state, "B private history");
    state.chat.input = "B draft".into();
    revoke(&mut state, &a); // Late A denial while B is selected.
    assert_eq!(state.chat.messages[0].content, "B private history");
    assert_eq!(state.chat.input, "B draft");
    activate(&mut state, 7).unwrap();
    assert!(state.chat.messages.is_empty());
    assert_eq!(state.chat.input, "A private unsent");
}
#[test]
fn pending_ime_upload_or_admission_refuses_navigation_without_discard() {
    let mut state = app("alice");
    state.chat.input = "not disposable".into();
    state.chat.draft_activity.composition(true);
    assert!(blocker(&state).is_some());
    let before = state.clone();
    assert!(activate(&mut state, 7).is_err());
    assert!(state == before);
    state.chat.draft_activity.composition(false);
    state.chat.pending_submission = Some(Edit::default());
    assert!(blocker(&state).is_some());
    let before = state.clone();
    let owner = state.chat_sessions.active.unwrap();
    assert!(activate(&mut state, 7).is_err());
    assert!(close(&mut state, owner).is_err());
    assert!(state == before);
    state.chat.pending_submission = None;
    state.chat.attachment_uploads = 1;
    assert!(blocker(&state).is_some());
    let before = state.clone();
    assert!(activate(&mut state, 7).is_err());
    assert!(state == before);
    assert_eq!(state.chat.input, "not disposable");
    state.chat.attachment_uploads = 0;
    assert!(activate(&mut state, 7).unwrap());
    assert!(activate(&mut state, 0).unwrap());
    assert_eq!(state.chat.input, "not disposable");
}
#[test]
fn late_native_event_modifies_only_its_original_buffer() {
    let mut state = app("alice");
    let original = state.chat_sessions.active.unwrap();
    activate(&mut state, 7).unwrap();
    state.chat.input = "B current".into();
    edit(&mut state, original, "A last queued native input".into());
    assert_eq!(state.chat.input, "B current");
    activate(&mut state, 0).unwrap();
    assert_eq!(state.chat.input, "A last queued native input");
}
#[test]
fn native_owner_retirement_guard_includes_closed_inactive_dirty_tabs() {
    let mut state = app("alice");
    let original = state.chat_sessions.active.unwrap();
    state.chat.input = "inactive private buffer".into();
    activate(&mut state, 7).unwrap();
    close(&mut state, original).unwrap();
    assert!(state.chat.input.is_empty());
    assert!(blocks_owner_retirement(&state), "Machine/logout cannot discard hidden dirty sessions just because the current composer is empty");
}
#[test]
fn repeated_clean_open_close_reclaims_capacity_without_reusing_owners() {
    let mut state = app("alice");
    let home = state.chat_sessions.active.unwrap();
    let mut previous = home;
    for chat in 1..MAX_SESSIONS * 3 {
        activate(&mut state, chat).unwrap();
        let owner = state.chat_sessions.active.unwrap();
        assert!(
            owner > previous,
            "a retired native owner must not be reused"
        );
        previous = owner;
        received(&mut state, "Saved history may be loaded again");
        assert_eq!(close(&mut state, owner).unwrap(), Close::Switched(0));
        assert_eq!(state.chat_sessions.active, Some(home));
        assert_eq!(state.chat_sessions.entries.len(), 1);
        // A queued native event from the retired editor cannot edit home.
        edit(&mut state, owner, "late input".into());
        assert!(state.chat.input.is_empty());
    }
}

#[test]
fn closed_launchers_do_not_keep_chat_slots_or_panes() {
    let mut state = app("alice");
    for chat in 1..MAX_SESSIONS * 2 {
        activate(&mut state, chat).unwrap();
        let owner = state.chat_sessions.active.unwrap();
        let scope = crate::features::workspace::Scope::capture(&state).unwrap();
        state.workspace.toggle(scope.clone());
        state.workspace.close(&scope);
        close(&mut state, owner).unwrap();
        assert!(state.workspace.get(&scope).is_none());
        assert!(!state
            .chat_sessions
            .entries
            .iter()
            .any(|entry| entry.owner == owner));
    }

    activate(&mut state, 7).unwrap();
    let owner = state.chat_sessions.active.unwrap();
    let scope = crate::features::workspace::Scope::capture(&state).unwrap();
    state.workspace.toggle(scope.clone());
    state.workspace.get_mut(&scope).unwrap().committed_width = Some(712.0);
    state.workspace.close(&scope);
    close(&mut state, owner).unwrap();
    assert!(!state
        .workspace
        .entries
        .iter()
        .any(|entry| entry.scope.owner == Some(owner)));

    activate(&mut state, 7).unwrap();
    let scope = crate::features::workspace::Scope::capture(&state).unwrap();
    assert_ne!(scope.owner, Some(owner));
    state.workspace.toggle(scope.clone());
    assert_eq!(state.workspace.get(&scope).unwrap().width, Some(712.0));
}

#[test]
fn clean_reclamation_preserves_closed_dirty_and_empty_undo_owners() {
    for text in ["private draft", ""] {
        let mut state = app("alice");
        let owner = state.chat_sessions.active.unwrap();
        edit(
            &mut state,
            owner,
            "text still reachable through native Undo".into(),
        );
        edit(&mut state, owner, text.into());
        let original_edit = state.chat.draft_activity.edit.clone();
        activate(&mut state, 7).unwrap();
        close(&mut state, owner).unwrap();
        for chat in 8..MAX_SESSIONS * 3 {
            activate(&mut state, chat).unwrap();
            let clean = state.chat_sessions.active.unwrap();
            close(&mut state, clean).unwrap();
        }
        assert!(state
            .chat_sessions
            .entries
            .iter()
            .any(|entry| entry.owner == owner));
        activate(&mut state, 0).unwrap();
        assert_eq!(state.chat_sessions.active, Some(owner));
        assert_eq!(state.chat.input, text);
        assert!(state.chat.draft_activity.accepts(&original_edit));
    }
}

#[test]
fn reclamation_preserves_closed_uploads_runs_and_visited_workspaces() {
    for kind in 0..4 {
        let mut state = app("alice");
        activate(&mut state, 1).unwrap();
        let owner = state.chat_sessions.active.unwrap();
        if kind == 0 {
            state.chat.pending_run_chat_id = Some(1);
        }
        if kind == 3 {
            let scope = crate::features::workspace::Scope::capture(&state).unwrap();
            state.workspace.toggle(scope.clone());
            state
                .workspace
                .add(&scope, crate::features::workspace::Tool::Subagents);
        }
        activate(&mut state, 7).unwrap();
        if kind == 1 || kind == 2 {
            let chat = &mut state
                .chat_sessions
                .entries
                .iter_mut()
                .find(|entry| entry.owner == owner)
                .unwrap()
                .snapshot
                .as_mut()
                .unwrap()
                .chat;
            if kind == 1 {
                chat.attachment_uploads = 1;
            } else {
                chat.pending_submission = Some(Edit::default());
            }
        }
        close(&mut state, owner).unwrap();
        assert!(state
            .chat_sessions
            .entries
            .iter()
            .any(|entry| entry.owner == owner));
        assert!(activate(&mut state, 8).unwrap());
        assert!(state
            .chat_sessions
            .entries
            .iter()
            .any(|entry| entry.owner == owner));
    }
}

#[test]
fn reclamation_requires_the_original_verified_binding() {
    let mut state = app("alice");
    let owner = state.chat_sessions.active.unwrap();
    activate(&mut state, 7).unwrap();
    state
        .chat_sessions
        .entries
        .iter_mut()
        .find(|entry| entry.owner == owner)
        .unwrap()
        .open = false;
    // Matching runtime/principal labels after login are not the same session.
    state.auth.binding.as_mut().unwrap().session_id = "c".repeat(64);
    reclaim_closed(&mut state);
    assert!(state
        .chat_sessions
        .entries
        .iter()
        .any(|entry| entry.owner == owner));
    state.auth.binding.as_mut().unwrap().principal_id = "bob".into();
    reclaim_closed(&mut state);
    assert!(state
        .chat_sessions
        .entries
        .iter()
        .any(|entry| entry.owner == owner));
}

#[test]
fn bounded_retention_refuses_new_owner_without_evicting_closed_dirty_entries() {
    let mut state = app("alice");
    state.chat.input = "first private draft".into();
    for id in 1..MAX_SESSIONS {
        activate(&mut state, id).unwrap();
    }
    let owner = state.chat_sessions.active;
    state.chat.input = "last active draft".into();
    assert!(activate(&mut state, MAX_SESSIONS).is_err());
    assert_eq!(state.chat_sessions.active, owner);
    assert_eq!(state.chat.input, "last active draft");
    activate(&mut state, 0).unwrap();
    assert_eq!(state.chat.input, "first private draft");
}
#[test]
fn a_listed_chat_takes_the_place_of_an_untouched_new_chat_tab() {
    let open = |state: &AppState| {
        state
            .chat_sessions
            .entries
            .iter()
            .filter(|entry| entry.open)
            .map(|entry| entry.key.chat)
            .collect::<Vec<_>>()
    };
    let mut state = app("alice");
    assert_eq!(open(&state), [0]);
    assert!(open_in_place(&mut state, 7).unwrap());
    assert_eq!(open(&state), [7], "the empty New chat tab is reused");
    assert_eq!(state.chat.selected_chat, 7);
    // New chat again, then another listed chat: still one tab per chat.
    assert!(activate(&mut state, 0).unwrap());
    assert!(open_in_place(&mut state, 8).unwrap());
    assert_eq!(open(&state), [7, 8]);
    // A New chat with text in it keeps its tab.
    activate(&mut state, 0).unwrap();
    state.chat.input = "keep me".into();
    assert!(open_in_place(&mut state, 9).unwrap());
    assert_eq!(open(&state), [0, 7, 8, 9]);
    // Switching tabs directly never closes the one you leave.
    let mut state = app("alice");
    activate(&mut state, 7).unwrap();
    activate(&mut state, 0).unwrap();
    activate(&mut state, 7).unwrap();
    assert_eq!(open(&state), [0, 7]);
}
