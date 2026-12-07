//! Owner regressions with disposable real issued authority, actual loopback provider effects,
//! and the existing preparer/writer/executor.
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    runs::{admission, coordinator, lifecycle, service},
    storage::{
        db::{queries, test_support::TestDirectory},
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

pub(crate) struct Fixture {
    pub(crate) resources: RuntimeResources,
    pub(crate) caller: AuthenticatedCaller,
    pub(crate) token: String,
    pub(crate) origin: String,
    pub(crate) calls: Arc<AtomicUsize>,
    /// Each inference request body the provider received, in order, titles excluded.
    pub(crate) bodies: Arc<std::sync::Mutex<Vec<serde_json::Value>>>,
    peer: Peer,
    root: TestDirectory,
}

struct Peer(tokio::task::JoinHandle<()>);

impl Peer {
    async fn close(mut self) {
        self.0.abort();
        let _ = (&mut self.0).await;
    }
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.0.abort();
    }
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
        crate::configuration::chat_budget::queue_saved_chat_fixture(
            &self.context(),
            intent(),
            label,
        )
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
        // The intent names no agent, so the chat records the default main agent.
        let recorded = queries::conversations::load_chat_runtime(
            &self.resources.store.database,
            accepted.chat_id,
        )
        .await
        .unwrap()
        .expect("admitted chat has a runtime selection");
        assert_eq!(recorded.agent_id, "coding");
        assert_eq!(
            self.calls.load(Ordering::SeqCst),
            1,
            "negative assertions follow actual original inference"
        );
    }
    pub(crate) async fn close(self) {
        assert!(self
            .resources
            .shutdown_owned_work(Duration::from_secs(3))
            .await
            .clean());
        self.peer.close().await;
    }
}
pub(crate) fn intent() -> AgentChatIntent {
    AgentChatIntent {
        codemode: None,
        chat_id: 0,
        prompt: "  original 雪 e\u{301}\r\n\n".into(),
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
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if lifecycle::status(database, run)
                .await
                .unwrap()
                .is_some_and(lifecycle::is_terminal)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
}
pub(crate) async fn fixture() -> Fixture {
    let root = TestDirectory::new();
    let store = DurableStore::connect_at(
        &format!("sqlite://{}", root.join("fixture.sqlite3").display()),
        &root,
    )
    .await
    .unwrap();
    crate::storage::db::migrations::runs::migrate_agent_runs(&store.database)
        .await
        .unwrap();
    let password = store
        .identity()
        .hash_password("disposable original authority password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "Owner", &password, 1)
        .await
        .unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
    let session = store
        .identity()
        .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
        .await
        .unwrap();
    // Fixtures test direct tool calls; the default codemode is Only, so pin Off here.
    let mut configuration =
        crate::configuration::service::load(&resources.store.database, caller.principal())
            .await
            .unwrap();
    configuration.preferences.model_rules.all.codemode =
        Some(kanto_contracts::configuration::Codemode::Off);
    crate::configuration::service::save_verified(&resources, &caller, configuration)
        .await
        .unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let bodies = Arc::new(std::sync::Mutex::new(Vec::new()));
    let recorded = bodies.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let peer = Peer(tokio::spawn(async move {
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
            }
            let (kind, body) = if headers.starts_with("POST /chat/completions ") {
                let input: serde_json::Value =
                    serde_json::from_slice(&bytes[end..end + length]).unwrap();
                if !crate::storage::db::test_support::is_title_request(&input) {
                    counted.fetch_add(1, Ordering::SeqCst);
                    recorded.lock().unwrap().push(input.clone());
                }
                ("text/event-stream", "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"original answer 雪\\r\\n\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_owned())
            } else {
                assert!(headers.starts_with("GET /models "));
                ("application/json", serde_json::json!({"data":[{"id":"original-model","limit":{"context":100000,"output":1000},
                    "modalities":{"input":["text"],"output":["text"]},"tool_call":true,"reasoning":false}]}).to_string())
            };
            let response = format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    }));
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
    let before = value.clone();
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
        "no unrelated configuration or disabled memory/defaults changed"
    );
    Fixture {
        resources,
        caller,
        token: session.token,
        origin,
        calls,
        bodies,
        root,
        peer,
    }
}

#[tokio::test]
async fn explicit_account_is_saved_as_an_exact_selection_for_later_turns() {
    use kanto_contracts::providers::pools::ModelSelection;
    let f = fixture().await;
    let context = f.context();
    let first = admission::admit_agent_chat(
        &context,
        f.caller.principal(),
        intent(),
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    terminal(&f.resources.store.database, &first.run_id).await;
    let saved =
        queries::conversations::load_chat_runtime(&f.resources.store.database, first.chat_id)
            .await
            .unwrap()
            .unwrap();
    assert!(
        matches!(&saved.model_selection, Some(ModelSelection::Direct { account_id, provider_id, model_id, .. })
        if account_id == "original-account" && provider_id == "custom" && model_id == "original-model")
    );
    let mut next = intent();
    next.chat_id = first.chat_id;
    next.preferred_provider_id = None;
    next.preferred_model_id = None;
    next.preferred_account_id = None;
    next.model_selection = saved.model_selection;
    let second = admission::admit_agent_chat(
        &context,
        f.caller.principal(),
        next,
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    terminal(&f.resources.store.database, &second.run_id).await;
    let (_, frozen, _, _, _) = service::load_execution(&f.resources.store.database, &second.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(frozen.preferred_account_id(), Some("original-account"));
    drop(context);
    f.close().await;
}

#[tokio::test]
async fn genuine_fresh_login_observes_receipt_but_cannot_restart_original_revoked_work() {
    use kanto_contracts::runs::submissions::{
        ComposerSubmissionReference, ComposerSubmissionStatus, SubmitComposerRun,
    };
    let f = fixture().await;
    f.positive().await;
    let database = &f.resources.store.database;
    let runtime = "a".repeat(32);
    let reference = ComposerSubmissionReference {
        runtime_id: runtime.clone(),
        nonce: "original_authority_receipt".into(),
    };
    let submitted = SubmitComposerRun {
        reference: reference.clone(),
        intent: intent(),
        composer_draft: None,
    };
    let capture = admission::submissions::SubmissionCapture::capture(&runtime, &submitted).unwrap();
    let context = f.context();
    let prepared = admission::prepare_agent_chat(
        database,
        &context.data_dir,
        &context.credential_store,
        &context.credentials,
        &context.handles,
        f.caller.principal(),
        submitted.intent,
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    let accepted = admission::submissions::persist_original(
        &context,
        f.caller.principal(),
        prepared,
        None,
        &capture,
    )
    .await
    .unwrap();
    let receipt = accepted.receipt.unwrap();
    let frozen = service::load_execution(database, &receipt.run.run_id)
        .await
        .unwrap()
        .unwrap()
        .1
        .encode_snapshot()
        .unwrap();
    f.resources
        .store
        .identity()
        .revoke_session(&f.token)
        .await
        .unwrap();
    let fresh = f.fresh().await;
    let observation = f
        .resources
        .run_context()
        .with_authenticated_admission(fresh.clone());
    assert_eq!(
        admission::submissions::original_composer_submission_status(
            &observation,
            fresh.principal(),
            &runtime,
            &reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::Accepted(receipt.clone())
    );
    assert_eq!(
        lifecycle::status(database, &receipt.run.run_id)
            .await
            .unwrap(),
        Some(RunLifecycleState::Queued)
    );
    coordinator::ensure_run_started(&observation, &receipt.run.run_id)
        .await
        .unwrap();
    assert!(lifecycle::status(database, &receipt.run.run_id)
        .await
        .unwrap()
        .is_some_and(lifecycle::is_terminal));
    assert_eq!(
        service::load_execution(database, &receipt.run.run_id)
            .await
            .unwrap()
            .unwrap()
            .1
            .encode_snapshot()
            .unwrap(),
        frozen
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    assert!(
        service::require_current_authority(database, &receipt.run.run_id)
            .await
            .is_err()
    );
    f.close().await;
}

#[tokio::test]
async fn dropping_caller_view_does_not_cancel_independently_accepted_original_work() {
    let f = fixture().await;
    let queued = f.queue("original-disposed-view").await;
    // Dispose the actual submitting caller object, not just a view label. The
    // SAME original installed owner starts independently accepted work using
    // durable current provenance, never a new session/context authority.
    let Fixture {
        resources,
        caller,
        token: _,
        origin: _,
        calls,
        bodies: _,
        root,
        peer,
    } = f;
    drop(caller);
    coordinator::ensure_run_started(&resources.run_context(), &queued.run_id)
        .await
        .unwrap();
    terminal(&resources.store.database, &queued.run_id).await;
    assert_eq!(
        lifecycle::status(&resources.store.database, &queued.run_id)
            .await
            .unwrap(),
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(resources
        .shutdown_owned_work(Duration::from_secs(3))
        .await
        .clean());
    peer.close().await;
    drop(root);
}

#[tokio::test]
async fn ordinary_acceptance_rechecks_original_caller_after_writer_wait_before_any_chat_budget_receipt_write(
) {
    let f = fixture().await;
    f.positive().await;
    let context = f.context();
    let prepared = admission::prepare_agent_chat(
        context.database,
        &context.data_dir,
        &context.credential_store,
        &context.credentials,
        &context.handles,
        f.caller.principal(),
        intent(),
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    let before = f.resources.store.list_chats().await.unwrap();
    let url = format!("sqlite://{}", f.root.join("fixture.sqlite3").display());
    let (database, waiting) = crate::storage::db::test_support::writer_waiter(
        &url,
        sqlx::sqlite::SqliteJournalMode::Wal,
        Duration::from_secs(10),
    )
    .await;
    let mut resources = f.resources.clone();
    resources.store.database = database;
    // Rebind the same issued session to the observed connection before the
    // contention begins; neither a new login nor a production hook is needed.
    let original = AuthenticatedCaller::from_session(resources.clone(), f.token.clone())
        .await
        .unwrap();
    let mut writer = context.database.write_transaction().await.unwrap();
    let blocked = tokio::spawn(async move {
        let context = resources
            .run_context()
            .with_authenticated_admission(original.clone());
        admission::persist_queued_chat_fixture(
            &context,
            original.principal(),
            prepared,
            "ordinary-writer-revoked",
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), waiting)
        .await
        .expect("Admission never reached SQLite's writer wait")
        .unwrap();
    queries::runs::original_authority::fixture_revoke_session_in(&mut writer, &f.token).await;
    writer.commit().await.unwrap();
    f.fresh().await.verify().await.unwrap();
    assert!(tokio::time::timeout(Duration::from_secs(10), blocked)
        .await
        .unwrap()
        .unwrap()
        .is_err());
    assert_eq!(f.resources.store.list_chats().await.unwrap(), before);
    assert!(
        service::load_execution(&f.resources.store.database, "ordinary-writer-revoked")
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}
