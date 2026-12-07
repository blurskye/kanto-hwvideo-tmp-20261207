use super::*;
use crate::{
    runs::{events, lifecycle},
    storage::{db::queries, installed::DurableStore},
};
use kanto_contracts::runs::AgentEvent;
use std::path::PathBuf;

struct Fixture {
    root: PathBuf,
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    token: String,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl Fixture {
    async fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("kanto-run-observation-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store, &root).unwrap();
        let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        let session = resources
            .store
            .identity()
            .issue_session("owner", now)
            .await
            .unwrap();
        let token = session.token;
        let caller = AuthenticatedCaller::from_session(resources.clone(), token.clone())
            .await
            .unwrap();
        Self {
            root,
            resources,
            caller,
            token,
        }
    }
    async fn record(&self, run: &str, owner: &str) {
        let db = &self.resources.store.database;
        let chat = queries::conversations::create_chat(db, "Observation fixture")
            .await
            .unwrap();
        // Read-side rows only; never a fake admitted execution or effect guard.
        let snapshot =
            serde_json::json!({"execution_principal": owner, "chat_id": chat}).to_string();
        queries::runs::submissions::fixture::insert_agent_run(db, run, chat, &snapshot)
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn snapshots_restore_the_saved_plan_mode() {
    let fixture = Fixture::new().await;
    let db = &fixture.resources.store.database;
    let chat = queries::conversations::create_chat(db, "Planning")
        .await
        .unwrap();
    let request = serde_json::json!({"execution_principal":"owner", "chat_id":chat, "mode":"plan"});
    queries::runs::submissions::fixture::insert_agent_run(
        db,
        "planning",
        chat,
        &request.to_string(),
    )
    .await
    .unwrap();
    let exact = snapshot(&fixture.resources, &fixture.caller, "planning")
        .await
        .unwrap();
    let latest = crate::runs::service::latest_active(db, chat)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(exact.mode, kanto_contracts::runs::AgentRunMode::Plan);
    assert_eq!(latest.mode, exact.mode);
}

#[tokio::test]
async fn one_fact_per_pull_preserves_exact_text_and_drains_atomic_terminal_without_starting() {
    let fixture = Fixture::new().await;
    fixture.record("observed", "owner").await;
    let db = &fixture.resources.store.database;
    let text = "原文 e\u{301} 👩‍💻\r\n\r▎末尾\n".repeat(1000);
    events::append_event(
        db,
        "observed",
        &AgentEvent::ThinkingDelta { text: text.clone() },
    )
    .await
    .unwrap();
    events::append_event(
        db,
        "observed",
        &AgentEvent::AssistantDelta {
            text: "answer\r\n".into(),
        },
    )
    .await
    .unwrap();
    let reader = retain(&fixture.resources, &fixture.caller, "observed")
        .await
        .unwrap();
    let first = reader.next(0).await.unwrap();
    assert_eq!(
        first.status,
        RunLifecycleState::Queued,
        "observation did not start queued effects"
    );
    assert!(
        matches!(first.event, Some(SequencedAgentEvent { sequence: 1, event: AgentEvent::ThinkingDelta { text: received } }) if received.as_bytes() == text.as_bytes())
    );
    lifecycle::settle(db, "observed", lifecycle::TerminalStatus::Completed, None)
        .await
        .unwrap();
    let mut cursor = 1;
    let mut observed = Vec::new();
    loop {
        let fact = reader.next(cursor).await.unwrap();
        assert_eq!(fact.status, RunLifecycleState::Completed);
        let Some(event) = fact.event else {
            break;
        };
        assert_eq!(event.sequence, cursor + 1);
        cursor = event.sequence;
        observed.push(event.event);
    }
    assert_eq!(
        observed,
        vec![
            AgentEvent::AssistantDelta {
                text: "answer\r\n".into()
            },
            AgentEvent::RunCompleted,
            AgentEvent::Done
        ]
    );
}

#[tokio::test]
async fn revoked_original_session_cannot_resume_a_slow_reader_through_an_equal_principal_login() {
    let fixture = Fixture::new().await;
    fixture.record("observed", "owner").await;
    events::append_event(
        &fixture.resources.store.database,
        "observed",
        &AgentEvent::AssistantDelta {
            text: "original".into(),
        },
    )
    .await
    .unwrap();
    let reader = retain(&fixture.resources, &fixture.caller, "observed")
        .await
        .unwrap();
    fixture
        .resources
        .store
        .identity()
        .revoke_session(&fixture.token)
        .await
        .unwrap();
    let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
    let fresh = fixture
        .resources
        .store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap();
    let fresh = AuthenticatedCaller::from_session(fixture.resources.clone(), fresh.token)
        .await
        .unwrap();
    assert!(retain(&fixture.resources, &fixture.caller, "observed")
        .await
        .is_err());
    assert!(
        reader.next(1).await.is_err(),
        "retained custody never upgrades to a fresh equal login"
    );
    let fresh_reader = retain(&fixture.resources, &fresh, "observed")
        .await
        .unwrap();
    assert!(fresh_reader.next(1).await.unwrap().event.is_none());
    assert!(
        crate::runs::cancellation::request_cancellation_by(&fixture.caller, "observed")
            .await
            .is_err(),
        "a revoked caller cannot stop the run under the writer"
    );
    assert!(fresh_reader.next(1).await.unwrap().event.is_none());
    assert!(
        crate::runs::cancellation::request_cancellation_by(&fresh, "observed")
            .await
            .unwrap()
    );
    assert!(matches!(
        fresh_reader.next(1).await.unwrap().event.unwrap().event,
        AgentEvent::CancellationRequested
    ));
    fixture.resources.handles.lifecycle.request_stop();
    assert!(retain(&fixture.resources, &fresh, "observed")
        .await
        .is_err());
}

#[tokio::test]
async fn another_physical_runtime_or_stored_execution_owner_cannot_observe_the_run() {
    let fixture = Fixture::new().await;
    fixture.record("foreign", "not-this-owner").await;
    assert!(retain(&fixture.resources, &fixture.caller, "foreign")
        .await
        .is_err());
    fixture.record("owned", "owner").await;
    // Share the database and credentials but compose a separate run lifecycle.
    let other = RuntimeResources::from_store_and_credential_store(
        fixture.resources.store.clone(),
        fixture.resources.credential_store.clone(),
        &fixture.root,
    )
    .unwrap();
    let other_caller = AuthenticatedCaller::from_session(other.clone(), fixture.token.clone())
        .await
        .unwrap();
    let reader = retain(&fixture.resources, &fixture.caller, "owned")
        .await
        .unwrap();
    assert!(reader.next(-1).await.is_err());
    assert!(retain(&other, &other_caller, "owned").await.is_ok());
    assert!(retain(&fixture.resources, &other_caller, "owned")
        .await
        .is_err());
}

#[tokio::test]
async fn original_retained_reader_drains_owned_shutdown_but_cannot_admit_new_reads_or_effects() {
    let fixture = Fixture::new().await;
    fixture.record("observed", "owner").await;
    let reader = retain(&fixture.resources, &fixture.caller, "observed")
        .await
        .unwrap();
    assert!(reader.next(0).await.unwrap().event.is_none());
    fixture.resources.handles.lifecycle.request_stop();
    assert!(retain(&fixture.resources, &fixture.caller, "observed")
        .await
        .is_err());
    assert!(fixture.caller.verify().await.is_err());
    lifecycle::settle(
        &fixture.resources.store.database,
        "observed",
        lifecycle::TerminalStatus::Interrupted,
        Some("Owned runtime stopped"),
    )
    .await
    .unwrap();
    let mut cursor = 0;
    let mut facts = Vec::new();
    loop {
        let observed = reader.next(cursor).await.unwrap();
        assert_eq!(observed.status, RunLifecycleState::Interrupted);
        let Some(fact) = observed.event else {
            break;
        };
        assert_eq!(fact.sequence, cursor + 1);
        cursor = fact.sequence;
        facts.push(fact.event);
    }
    assert_eq!(
        facts,
        vec![
            AgentEvent::Error {
                message: "Owned runtime stopped".into()
            },
            AgentEvent::RunInterrupted {
                message: "Owned runtime stopped".into()
            },
            AgentEvent::Done,
        ],
        "drain the complete canonical interrupted terminal, without inventing completion"
    );
    assert_eq!(
        fixture.resources.handles.lifecycle.outstanding(),
        0,
        "read never admits execution/effect work"
    );
}

#[tokio::test]
async fn retained_shutdown_reader_still_rejects_original_owner_enable_aba() {
    let fixture = Fixture::new().await;
    fixture.record("observed", "owner").await;
    let reader = retain(&fixture.resources, &fixture.caller, "observed")
        .await
        .unwrap();
    fixture.resources.handles.lifecycle.request_stop();
    queries::credentials::named::http_identity::fixture_admin_enabled(
        &fixture.resources.store.database,
        "owner",
        false,
    )
    .await;
    queries::credentials::named::http_identity::fixture_admin_enabled(
        &fixture.resources.store.database,
        "owner",
        true,
    )
    .await;
    assert!(
        reader.next(0).await.is_err(),
        "shutdown does not revive revoked original authority"
    );
}

/// An admitted snapshot stores its workspace under `workspace_id`. The owner check
/// must read that key: a run whose workspace the owner does not hold is not observable.
#[tokio::test]
async fn a_run_is_observable_only_while_its_admitted_workspace_is_held() {
    let fixture = Fixture::new().await;
    let database = &fixture.resources.store.database;
    let project = fixture.root.join("observed-project");
    std::fs::create_dir(&project).unwrap();
    let workspace = crate::projects::selection::select(
        database,
        fixture.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(project.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap()
    .directory
    .unwrap()
    .id;
    let chat = queries::conversations::create_chat(database, "Workspace fixture")
        .await
        .unwrap();
    let mut intent = crate::runs::admission::original_authority::tests::intent();
    intent.project_directory_id = Some(workspace.clone());
    let mut request = crate::runs::context::AdmittedRunRequest::from_intent(intent);
    request.execution_principal = Some("owner".into());
    queries::runs::submissions::fixture::insert_agent_run(
        database,
        "held",
        chat,
        &request.encode_snapshot().unwrap(),
    )
    .await
    .unwrap();
    request.project_directory_id = Some("workspace-not-held".into());
    queries::runs::submissions::fixture::insert_agent_run(
        database,
        "not-held",
        chat,
        &request.encode_snapshot().unwrap(),
    )
    .await
    .unwrap();
    let reader = retain(&fixture.resources, &fixture.caller, "held")
        .await
        .unwrap();
    assert!(reader.next(0).await.is_ok());
    assert!(snapshot(&fixture.resources, &fixture.caller, "held")
        .await
        .is_ok());
    assert!(retain(&fixture.resources, &fixture.caller, "not-held")
        .await
        .is_err());
    assert!(snapshot(&fixture.resources, &fixture.caller, "not-held")
        .await
        .is_err());

    queries::projects::fixture_set_workspace_owner(database, &workspace, "another-owner")
        .await
        .unwrap();
    assert!(reader.next(0).await.is_err());
    assert!(snapshot(&fixture.resources, &fixture.caller, "held")
        .await
        .is_err());
}
