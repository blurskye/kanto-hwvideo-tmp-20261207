//! Test-only original acceptance and owned loopback protocol. No authority is
//! synthesized from a Principal, label, snapshot or observer's fresh login.
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    runs::{admission, coordinator, lifecycle, service},
    storage::{
        db::{queries, test_support},
        installed::DurableStore,
    },
};
use kanto_contracts::{
    configuration::OrdinaryChatBudget,
    runs::{access::AccessScope, AgentChatIntent, AgentRunMode, RunLifecycleState},
    tasks::{SubmitTask, TaskLimits},
};
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// This fixture is also loaded under #[path] aliases; resolve the SAME leaf
// relative to its physical source directory, not the importing module name.
#[path = "positive_fixture/capability_peer.rs"]
mod capability_peer;
pub(crate) use capability_peer::assert_catalog;
pub(super) use capability_peer::assert_decoded;

pub(crate) const CUSTOM: &str = "  common 雪 e\u{301}\r\nline\rfinal ▎\n\n";
pub(crate) const WORKER: &str = "  own worker ROLE 雪\r\nline\rfinal ▎\n\n";
pub(crate) const CHILD_ROLE: &str = "\n\nYou are a delegated worker. Complete only your assigned scope; the shared root goal is context, not permission to expand the assignment. Report observed evidence and blockers to the lead.";

/// Check the selected stack's exact bytes independently of the assembler.
pub(crate) fn root_instructions(blocks: &[&str]) -> String {
    const SAVED_SECRET_RULE: &str =
        "Saved secrets are used by name. Never print, write or send their values.";
    let mut body = blocks.join("\n\n");
    if !body.is_empty() {
        body.push_str("\n\n");
    }
    body.push_str(SAVED_SECRET_RULE);
    body
}

pub(crate) fn worker_instructions(blocks: &[&str]) -> String {
    format!("{}{CHILD_ROLE}", root_instructions(blocks))
}

pub(crate) struct Fixture {
    pub(crate) resources: RuntimeResources,
    pub(crate) caller: AuthenticatedCaller,
    pub(crate) token: String,
    pub(crate) calls: Arc<AtomicUsize>,
    pub(super) root: std::path::PathBuf,
    peer: tokio::task::JoinHandle<()>,
    _directory: Arc<test_support::TestDirectory>,
}
impl Fixture {
    pub(crate) fn context(&self) -> coordinator::RunContext<'_> {
        self.resources
            .run_context()
            .with_authenticated_admission(self.caller.clone())
    }
    pub(crate) async fn fresh(&self) -> AuthenticatedCaller {
        let session = self
            .resources
            .store
            .identity()
            .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
            .await
            .unwrap();
        AuthenticatedCaller::from_session(self.resources.clone(), session.token)
            .await
            .unwrap()
    }
    pub(crate) async fn queue(&self, label: &str) -> admission::AdmittedChatRun {
        self.queue_intent(intent(), label).await
    }
    pub(crate) async fn queue_intent(
        &self,
        intent: AgentChatIntent,
        label: &str,
    ) -> admission::AdmittedChatRun {
        crate::configuration::queue_saved_chat_fixture(&self.context(), intent, label)
            .await
            .unwrap()
    }
    pub(crate) async fn positive(&self) {
        let accepted = admission::admit_agent_chat(
            &self.context(),
            self.caller.principal(),
            intent(),
            admission::AdmissionScope::Conversation,
        )
        .await
        .unwrap();
        terminal(&self.resources.store.database, &accepted.run_id).await;
        assert_eq!(
            lifecycle::status(&self.resources.store.database, &accepted.run_id)
                .await
                .unwrap(),
            Some(RunLifecycleState::Completed)
        );
        assert_eq!(
            self.calls.load(Ordering::SeqCst),
            1,
            "original inference precedes fault probes"
        );
    }
    pub(crate) async fn close(self) {
        assert!(self
            .resources
            .shutdown_owned_work(Duration::from_secs(3))
            .await
            .clean());
        self.peer.abort();
        let _ = self.peer.await;
        self.resources
            .store
            .database
            .sqlite_pool()
            .unwrap()
            .close()
            .await;
        std::fs::remove_dir_all(self.root).unwrap();
    }
}
pub(crate) fn intent() -> AgentChatIntent {
    AgentChatIntent {
        codemode: None,
        chat_id: 0,
        prompt: "  original 雪 e\u{301}\r\nline\rfinal ▎\n\n".into(),
        mode: AgentRunMode::Build,
        access_scope: AccessScope::WorkspaceWrite,
        preferred_provider_id: Some("custom".into()),
        preferred_account_id: Some("original-account".into()),
        preferred_model_id: Some("original-model".into()),
        project_directory_id: None,
        agent_id: None,
        bot_id: None,
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: vec![],
        model_selection: None,
        worktree: None,
    }
}
pub(crate) fn task(operation: &str) -> SubmitTask {
    SubmitTask {
        operation_id: operation.into(),
        request: intent(),
        acceptance_criteria: vec!["Retain exact evidence 雪\r\n".into()],
        limits: TaskLimits {
            model_attempts: 2,
            tool_calls: 1,
            parallel_workers: 1,
            elapsed_seconds: 60,
        },
    }
}
pub(crate) async fn terminal(database: &crate::storage::db::Database, run: &str) {
    use kanto_contracts::events::AppEvent;
    use tokio::sync::broadcast::error::RecvError;

    // Subscribe before checking durable state so settlement between the read
    // and the wait cannot be missed. The bound is a hang guard, not a runtime
    // target; these fixtures can give the run itself up to 120 seconds.
    let mut changes = database.signals().subscribe();
    tokio::time::timeout(Duration::from_secs(150), async {
        loop {
            if lifecycle::status(database, run)
                .await
                .unwrap()
                .is_some_and(lifecycle::is_terminal)
            {
                return;
            }
            loop {
                match changes.recv().await {
                    Ok(change) => {
                        if matches!(change.event, AppEvent::RunSettled { run_id, .. } if run_id == run)
                        {
                            break;
                        }
                    }
                    Err(RecvError::Lagged(_)) => break,
                    Err(RecvError::Closed) => panic!("Run settlement signals closed for {run}"),
                }
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("Timed out waiting for run {run} to settle"));
}

pub(crate) async fn fixture() -> Fixture {
    at(&test_support::Fixture::sqlite().await).await
}
pub(crate) async fn at(fixture: &test_support::Fixture) -> Fixture {
    let f = at_with_descriptor(fixture, descriptor("original-model")).await;
    assert_catalog(&f.context(), "original-model", "original-account").await;
    f
}
pub(super) async fn at_with_descriptor(
    fixture: &test_support::Fixture,
    model_descriptor: serde_json::Value,
) -> Fixture {
    let store = DurableStore::from_test_database(fixture.database.clone(), fixture.root.clone());
    let identity = store.identity();
    let password = identity
        .hash_password("disposable original authority password")
        .await
        .unwrap();
    identity
        .create_initial_admin("owner", "Owner", &password, 1)
        .await
        .unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &fixture.root).unwrap();
    let session = identity
        .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
        .await
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0_u8; 4096];
            let end = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                assert!(bytes.len() <= 1024 * 1024);
                if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = std::str::from_utf8(&bytes[..end]).unwrap().to_owned();
            let length = headers
                .lines()
                .find_map(|line| {
                    line.split_once(':')
                        .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                        .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while bytes.len() < end + length {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                assert!(bytes.len() <= 1024 * 1024);
            }
            // Test credential is verified by the peer, never logged or echoed.
            assert!(headers
                .lines()
                .any(|line| line.eq_ignore_ascii_case("authorization: Bearer fixture-only")));
            let (kind, body) = if headers.starts_with("POST /chat/completions ") {
                let input: serde_json::Value =
                    serde_json::from_slice(&bytes[end..end + length]).unwrap();
                if !crate::storage::db::test_support::is_title_request(&input) {
                    counted.fetch_add(1, Ordering::SeqCst);
                }
                assert_eq!(input["model"], "original-model");
                ("text/event-stream", tool_or_answer(&input))
            } else {
                assert!(headers.starts_with("GET /models "));
                (
                    "application/json",
                    serde_json::json!({"data":[model_descriptor.clone()]}).to_string(),
                )
            };
            let response = format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    crate::providers::accounts::service::connect_account(
        &store.database,
        &resources.credentials,
        "owner",
        &kanto_contracts::providers::accounts::ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "original-connect".into(),
            expected_revision: None,
            id: "original-account".into(),
            provider_id: "custom".into(),
            label: "Disposable original authority".into(),
            credential:
                serde_json::json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),
            "inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"})
                .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    let mut value = crate::configuration::service::load(&store.database, caller.principal())
        .await
        .unwrap();
    // These fixtures drive direct tool calls; the default codemode is Only. Pin Off in
    // its own save, so the budget change below is the only one this test compares.
    value.preferences.model_rules.all.codemode =
        Some(kanto_contracts::configuration::Codemode::Off);
    let value = crate::configuration::service::save_verified(&resources, &caller, value)
        .await
        .unwrap();
    let before = value.clone();
    let mut value = value;
    value.preferences.chat_budget = Some(OrdinaryChatBudget {
        model_attempts: 2,
        tool_calls: 1,
        elapsed_seconds: 60,
    });
    let saved = crate::configuration::service::save_verified(&resources, &caller, value)
        .await
        .unwrap();
    let mut retained = saved;
    retained.revision = before.revision;
    retained.preferences.chat_budget = before.preferences.chat_budget;
    assert_eq!(
        retained, before,
        "no unrelated configuration/disabled memory/default byte changed"
    );
    Fixture {
        resources,
        caller,
        token: session.token,
        calls,
        root: fixture.root.clone(),
        peer,
        _directory: fixture.directory(),
    }
}

/// Same original100000/1000 ceilings; only the pinned configured decoder's
/// actual field advertises the named/required frames implemented by this peer.
pub(crate) fn descriptor(model: &str) -> serde_json::Value {
    capability_peer::descriptor(model)
}
pub(crate) fn tool_or_answer(input: &serde_json::Value) -> String {
    capability_peer::tool_or_answer(input)
}

pub(crate) async fn real_original_native_tool_frames_and_followup_preserve_file_and_debit_once() {
    let f = fixture().await;
    let directory =
        std::env::temp_dir().join(format!("kanto-original-tool-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(directory.join("allowed.txt"), CUSTOM).unwrap();
    let selected = crate::projects::selection::select(
        &f.resources.store.database,
        f.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(directory.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let mut request = intent();
    request.project_directory_id = Some(selected.directory.unwrap().id);
    request.prompt = "Read the original fixture allowed.txt through a tool.".into();
    request.access_scope = AccessScope::ReadOnly;
    let accepted = admission::admit_agent_chat(
        &f.context(),
        f.caller.principal(),
        request,
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    terminal(&f.resources.store.database, &accepted.run_id).await;
    assert_eq!(
        lifecycle::status(&f.resources.store.database, &accepted.run_id)
            .await
            .unwrap(),
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    let events =
        crate::runs::events::events_after(&f.resources.store.database, &accepted.run_id, 0)
            .await
            .unwrap();
    let results: Vec<_> = events
        .iter()
        .filter_map(|(_, e)| match e {
            kanto_contracts::runs::AgentEvent::ToolResult {
                name, output, ok, ..
            } => Some((name.as_str(), output.as_str(), *ok)),
            _ => None,
        })
        .collect();
    assert_eq!(results.len(), 1);
    assert_eq!((results[0].0, results[0].2), ("file_read", true));
    let rows = queries::conversations::load_chat(&f.resources.store.database, accepted.chat_id)
        .await
        .unwrap();
    assert_eq!(rows.iter().filter(|m| m.role == "tool").count(), 1);
    assert_eq!(
        std::fs::read(directory.join("allowed.txt")).unwrap(),
        CUSTOM.as_bytes()
    );
    let snapshot = service::load_execution(&f.resources.store.database, &accepted.run_id)
        .await
        .unwrap()
        .unwrap()
        .1
        .encode_snapshot()
        .unwrap();
    coordinator::ensure_run_started(&f.context(), &accepted.run_id)
        .await
        .unwrap();
    assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    assert_eq!(
        service::load_execution(&f.resources.store.database, &accepted.run_id)
            .await
            .unwrap()
            .unwrap()
            .1
            .encode_snapshot()
            .unwrap(),
        snapshot
    );
    f.close().await;
    std::fs::remove_dir_all(directory).unwrap();
}
