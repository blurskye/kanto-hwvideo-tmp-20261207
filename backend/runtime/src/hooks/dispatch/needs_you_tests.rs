//! Needs you hooks run a user's command once for each new thing that needs them.
use super::tests::{adapter, Fixture};
use super::*;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Mutex,
};

fn installation(command: CommandAdapter) -> HookInstallation {
    HookInstallation {
        events: crate::hooks::installed_events(),
        command: Some(command),
        ..Default::default()
    }
}

/// Something in the fixture's project needs the person; its hooks are for that project.
fn payload(fixture: &Fixture, event_id: &str) -> NeedsYouPayload {
    NeedsYouPayload {
        kind: "question".into(),
        title: "Asks for your answer".into(),
        bot: None,
        project: Some(fixture.directory.clone()),
        machine: "fixture-machine".into(),
        chat_id: Some(7),
        event_id: event_id.into(),
    }
}

async fn ready(command: CommandAdapter) -> Fixture {
    let mut fixture = Fixture::new().await;
    let installation = installation(command);
    fixture
        .save("push", HookEventKind::NeedsYou, 0, &installation)
        .await;
    fixture.resources.hook_installation = Some(installation);
    fixture
}

#[tokio::test]
async fn a_new_thing_runs_the_hook_once_even_when_announced_again() {
    let calls = Arc::new(AtomicUsize::new(0));
    let fixture = ready(adapter(HookEffectResult::Passed, calls.clone())).await;
    let first = needs_you(
        &fixture.resources,
        &fixture.principal,
        payload(&fixture, "question:a"),
    )
    .await
    .unwrap();
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].hook_id, "push");
    let again = needs_you(
        &fixture.resources,
        &fixture.principal,
        payload(&fixture, "question:a"),
    )
    .await
    .unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(first[0].id, again[0].id);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    needs_you(
        &fixture.resources,
        &fixture.principal,
        payload(&fixture, "question:b"),
    )
    .await
    .unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn the_command_is_told_what_needs_the_person_and_nothing_else() {
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = seen.clone();
    let command: CommandAdapter = Arc::new(move |request| {
        let sink = sink.clone();
        Box::pin(async move {
            sink.lock()
                .unwrap()
                .push(String::from_utf8(request.stdin_metadata).unwrap());
            Ok(HookEffectResult::Passed)
        })
    });
    let fixture = ready(command).await;
    let mut event = payload(&fixture, "question:a");
    event.bot = Some("fixture-bot".into());
    let ran = needs_you(&fixture.resources, &fixture.principal, event)
        .await
        .unwrap();
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    let metadata: serde_json::Value = serde_json::from_str(&seen[0]).unwrap();
    assert_eq!(
        metadata,
        serde_json::json!({
            "schema_version": HOOK_SCHEMA_VERSION,
            "event_id": ran[0].event_id,
            "event": "needs_you",
            "run_id": null,
            "tool_kind": null,
            "file": null,
            "file_target": null,
            "intent_fingerprint": null,
            "original_outcome": null,
            "file_targets_observable": false,
            "needs_you": {
                "kind": "question",
                "title": "Asks for your answer",
                "machine": "fixture-machine",
                "chat_id": 7,
                "event_id": "question:a",
                "bot": "fixture-bot",
                "project": fixture.directory
            }
        })
    );
}

#[tokio::test]
async fn nothing_runs_without_an_enabled_hook_and_nothing_is_kept() {
    let calls = Arc::new(AtomicUsize::new(0));
    let mut fixture = Fixture::new().await;
    fixture.resources.hook_installation = Some(installation(adapter(
        HookEffectResult::Passed,
        calls.clone(),
    )));
    let ran = needs_you(
        &fixture.resources,
        &fixture.principal,
        payload(&fixture, "question:a"),
    )
    .await
    .unwrap();
    assert!(ran.is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    // A thing announced while no hook existed leaves nothing behind that later hooks inherit.
    let installed = fixture.resources.hook_installation.clone().unwrap();
    fixture
        .save("late", HookEventKind::NeedsYou, 0, &installed)
        .await;
    let ran = needs_you(
        &fixture.resources,
        &fixture.principal,
        payload(&fixture, "question:a"),
    )
    .await
    .unwrap();
    assert_eq!(ran.len(), 1);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn a_failing_hook_never_blocks_and_is_not_run_again() {
    let calls = Arc::new(AtomicUsize::new(0));
    let fixture = ready(adapter(HookEffectResult::Denied, calls.clone())).await;
    let mut invocation_id = None;
    for _ in 0..2 {
        let ran = needs_you(
            &fixture.resources,
            &fixture.principal,
            payload(&fixture, "question:a"),
        )
        .await
        .unwrap();
        assert_eq!(ran.len(), 1);
        assert_eq!(ran[0].state, HookInvocationState::Warned);
        if let Some(first) = &invocation_id {
            assert_eq!(&ran[0].id, first);
        } else {
            invocation_id = Some(ran[0].id.clone());
        }
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_needs_you_hook_is_a_command_that_never_blocks() {
    let mut draft = crate::hooks::tests::draft(HookEventKind::NeedsYou);
    draft.failure_policy = HookFailurePolicy::Warn;
    assert!(crate::hooks::validation::validate(&draft).is_err());
    draft.action = HookAction::Command {
        command: HookCommand {
            executable: "/bin/true".into(),
            arguments: vec![],
            cwd: ".".into(),
            secrets: vec![],
        },
    };
    // No run is going when something needs you, so the hook names its project.
    assert!(crate::hooks::validation::validate(&draft).is_err());
    draft.scope = HookScope::Project {
        directory_id: "directory".into(),
    };
    assert!(crate::hooks::validation::validate(&draft).is_ok());
    draft.failure_policy = HookFailurePolicy::Required;
    assert!(crate::hooks::validation::validate(&draft).is_err());
    draft.failure_policy = HookFailurePolicy::Warn;
    draft.filter.tool_kinds = vec!["file_read".into()];
    assert!(crate::hooks::validation::validate(&draft).is_err());
}
