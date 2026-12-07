use super::*;
use kanto_client::connection::ClientError;
use kanto_contracts::runs::StartedAgentRun;
fn fixture() -> AppState {
    let mut state = AppState::default();
    state.auth.binding = Some(SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "alice".into(),
        session_id: "b".repeat(64),
    });
    synchronize(&mut state);
    state
}
#[test]
fn admission_handles_must_match_requested_existing_chat() {
    let started = StartedAgentRun {
        run_id: "durable-run".into(),
        chat_id: 7,
        title: "seven".into(),
    };
    assert!(matching_start(0, &started));
    assert!(matching_start(7, &started));
    assert!(!matching_start(8, &started));
    assert!(!matching_start(
        0,
        &StartedAgentRun {
            chat_id: 0,
            ..started
        }
    ));
}
#[test]
fn logout_reconnect_restores_same_owner_without_allocating_duplicate_draft() {
    let mut state = fixture();
    let owner = state.chat_sessions.active;
    state.chat.input = "not a transcript read grant".into();
    let binding = state.auth.binding.take();
    synchronize(&mut state);
    assert!(state.chat.input.is_empty());
    state.auth.binding = binding;
    synchronize(&mut state);
    assert_eq!(state.chat_sessions.entries.len(), 1);
    assert_eq!(state.chat_sessions.active, owner);
    assert_eq!(state.chat.input, "not a transcript read grant");
}
