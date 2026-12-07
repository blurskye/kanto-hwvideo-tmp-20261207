//! Actual saved-policy regressions. All roots, credentials and providers are disposable.
//! No alternate policy callback, principal or execution owner.
mod accepted_children;
#[path = "../../runs/admission/delegated_connectors/tests/positive_fixture.rs"]
mod original_fixture;
use super::*;
use crate::{
    identity::caller::AuthenticatedCaller,
    identity::Principal,
    providers::accounts::service::connect_account,
    resources::RuntimeResources,
    runs::{admission, lifecycle},
    storage::{db::queries, installed::DurableStore},
};
use kanto_contracts::{
    configuration::OrdinaryChatBudget,
    runs::{access::AccessScope, AgentChatIntent},
};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Fixture {
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    owner: Principal,
    token: String,
    root: std::path::PathBuf,
    peer: tokio::task::JoinHandle<()>,
    calls: Arc<AtomicUsize>,
    eof: Arc<AtomicBool>,
    hold: Arc<AtomicBool>,
    arrived: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}
impl Fixture {
    fn context(&self) -> crate::runs::coordinator::RunContext<'_> {
        self.resources
            .run_context()
            .with_authenticated_admission(self.caller.clone())
    }
    async fn save(
        &self,
        limits: OrdinaryChatBudget,
    ) -> kanto_contracts::configuration::Configuration {
        self.caller.verify().await.unwrap();
        let mut value =
            crate::configuration::service::load(&self.resources.store.database, &self.owner)
                .await
                .unwrap();
        let before = value.clone();
        value.preferences.chat_budget = Some(limits);
        let saved =
            crate::configuration::service::save_verified(&self.resources, &self.caller, value)
                .await
                .unwrap();
        let mut retained = saved.clone();
        retained.revision = before.revision;
        retained.preferences.chat_budget = before.preferences.chat_budget;
        assert_eq!(
            retained, before,
            "every unrelated saved byte/disabled choice is retained"
        );
        saved
    }
    async fn close(self) {
        let report = self
            .resources
            .shutdown_owned_work(std::time::Duration::from_secs(3))
            .await;
        assert!(report.clean(), "original effects must join: {report:?}");
        self.peer.abort();
        let _ = self.peer.await;
        std::fs::remove_dir_all(self.root).unwrap();
    }
}
fn intent(chat: i64) -> AgentChatIntent {
    AgentChatIntent {
        codemode: None,
        chat_id: chat,
        prompt: "  saved bounded request 雪 e\u{301}\r\n\n".into(),
        mode: kanto_contracts::runs::AgentRunMode::Build,
        access_scope: AccessScope::WorkspaceWrite,
        preferred_provider_id: Some("custom".into()),
        preferred_account_id: Some("budget-account".into()),
        preferred_model_id: Some("budget-model".into()),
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
async fn fixture() -> Fixture {
    let root = std::env::temp_dir().join(format!("kanto-saved-policy-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    let store = DurableStore::connect_at(
        &format!("sqlite://{}", root.join("fixture.sqlite3").display()),
        &root,
    )
    .await
    .unwrap();
    let hash = store
        .identity()
        .hash_password("disposable policy fixture password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "Owner", &hash, 1)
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
    let owner = caller.principal().clone();
    let calls = Arc::new(AtomicUsize::new(0));
    let received = calls.clone();
    let eof = Arc::new(AtomicBool::new(true));
    let truncated = eof.clone();
    let hold = Arc::new(AtomicBool::new(false));
    let holding = hold.clone();
    let arrived = Arc::new(tokio::sync::Notify::new());
    let announced = arrived.clone();
    let release = Arc::new(tokio::sync::Notify::new());
    let released = release.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    // A real local HTTP peer, not an always-Ok HttpDispatchGuard. EOF inference
    // intentionally never establishes successful completion or paid replay.
    let peer = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0u8; 4096];
            let header_end = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                assert!(bytes.len() <= 1024 * 1024);
                if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = std::str::from_utf8(&bytes[..header_end])
                .unwrap()
                .to_owned();
            let infer = headers.starts_with("POST /chat/completions ");
            let length = headers
                .lines()
                .find_map(|line| {
                    line.split_once(':')
                        .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                        .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                })
                .unwrap_or(0);
            while bytes.len() < header_end + length {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
            }
            let (kind, body) = if infer {
                let input: serde_json::Value =
                    serde_json::from_slice(&bytes[header_end..header_end + length]).unwrap();
                if !crate::storage::db::test_support::is_title_request(&input) {
                    received.fetch_add(1, Ordering::SeqCst);
                    if holding.swap(false, Ordering::SeqCst) {
                        announced.notify_one();
                        released.notified().await;
                    }
                }
                assert_eq!(input["model"], "budget-model");
                // The same peer implements actual declared tool frames and
                // canonical tool-result follow-ups; ordinary responses stay exact.
                let body = if truncated.load(Ordering::SeqCst) {
                    String::new()
                } else {
                    original_fixture::tool_or_answer(&input)
                        .replace("original answer", "bounded answer")
                };
                ("text/event-stream", body)
            } else {
                assert!(headers.starts_with("GET /models "));
                (
                    "application/json",
                    serde_json::json!({"data":[original_fixture::descriptor("budget-model")]})
                        .to_string(),
                )
            };
            let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            socket.write_all(reply.as_bytes()).await.unwrap();
        }
    });
    connect_account(
        &store.database,
        &resources.credentials,
        "owner",
        &kanto_contracts::providers::accounts::ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "budget-connect".into(),
            expected_revision: None,
            id: "budget-account".into(),
            provider_id: "custom".into(),
            label: "Disposable budget account".into(),
            credential:
                serde_json::json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),
            "inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"})
                .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    original_fixture::assert_catalog(
        &resources
            .run_context()
            .with_authenticated_admission(caller.clone()),
        "budget-model",
        "budget-account",
    )
    .await;
    Fixture {
        resources,
        caller,
        owner,
        token: session.token,
        root,
        peer,
        calls,
        eof,
        hold,
        arrived,
        release,
    }
}

#[tokio::test]
async fn saved_budget_is_validated_applied_and_checked_against_the_current_revision() {
    let f = fixture().await;
    let db = &f.resources.store.database;
    let context = f.context();
    let initial = crate::configuration::service::load(db, &f.owner)
        .await
        .unwrap();
    assert!(initial.preferences.chat_budget.is_none());
    let text = intent(0).prompt;
    for limits in [
        OrdinaryChatBudget {
            model_attempts: 0,
            tool_calls: 99,
            elapsed_seconds: 60,
        },
        OrdinaryChatBudget {
            model_attempts: 1,
            tool_calls: 0,
            elapsed_seconds: 0,
        },
    ] {
        let mut invalid = initial.clone();
        invalid.preferences.chat_budget = Some(limits);
        let error = crate::configuration::service::save_verified(&f.resources, &f.caller, invalid)
            .await
            .unwrap_err();
        assert!(matches!(
            error.downcast_ref::<crate::configuration::service::Failure>(),
            Some(crate::configuration::service::Failure::Invalid)
        ));
        assert_eq!(
            crate::configuration::service::load(db, &f.owner)
                .await
                .unwrap(),
            initial
        );
    }
    let saved = f
        .save(OrdinaryChatBudget {
            model_attempts: 2,
            tool_calls: 1,
            elapsed_seconds: 60,
        })
        .await;
    let mut stale = initial;
    stale.preferences.chat_budget = Some(OrdinaryChatBudget {
        model_attempts: 99,
        tool_calls: 99,
        elapsed_seconds: 60,
    });
    assert!(
        crate::configuration::service::save_verified(&f.resources, &f.caller, stale)
            .await
            .unwrap_err()
            .is::<crate::configuration::service::Failure>()
    );
    assert_eq!(
        crate::configuration::service::load(db, &f.owner)
            .await
            .unwrap(),
        saved
    );
    let chat = f.resources.store.create_chat("bounded").await.unwrap();
    let accepted = queue_saved_chat_fixture(&context, intent(chat), "bounded-root")
        .await
        .unwrap();
    let (_, captured, _, _, _) = crate::runs::service::load_execution(db, &accepted.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(captured.prompt.as_bytes(), text.as_bytes());
    assert_eq!(
        captured.configuration.as_ref().unwrap().revision,
        saved.revision
    );
    assert!(captured
        .memory_settings
        .as_ref()
        .is_none_or(|v| !v.settings.layers.agent));
    assert!(lifecycle::mark_running(db, &accepted.run_id).await.unwrap());
    for _ in 0..2 {
        crate::tasks::limits::reserve_model(db, &accepted.run_id)
            .await
            .unwrap();
    }
    assert!(crate::tasks::limits::reserve_model(db, &accepted.run_id)
        .await
        .is_err());
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        0,
        "counter checks cannot infer"
    );
    f.close().await;
}

#[tokio::test]
async fn a_fresh_install_with_no_saved_limits_chats_without_limits() {
    let f = fixture().await;
    let db = &f.resources.store.database;
    let initial = crate::configuration::service::load(db, &f.owner)
        .await
        .unwrap();
    assert!(initial.preferences.chat_budget.is_none());
    f.eof.store(false, Ordering::SeqCst);
    let admitted = admission::admit_agent_chat(
        &f.context(),
        &f.owner,
        intent(0),
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if lifecycle::status(db, &admitted.run_id)
            .await
            .unwrap()
            .is_some_and(lifecycle::is_terminal)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the chat without saved limits did not settle"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        lifecycle::status(db, &admitted.run_id).await.unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed)
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    let limits: (i64, i64) = sqlx::query_as(
        "select model_limit,tool_limit from accepted_settings_chat_effect_budgets where run_id=$1",
    )
    .bind(&admitted.run_id)
    .fetch_one(db.sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(limits, (i64::from(u32::MAX), i64::from(u32::MAX)));
    assert_eq!(
        crate::configuration::service::load(db, &f.owner)
            .await
            .unwrap(),
        initial,
        "using the defaults saves nothing"
    );
    f.close().await;
}

#[tokio::test]
async fn explicitly_saved_bounded_normal_chat_reaches_same_provider_and_completes_exactly_once() {
    let f = fixture().await;
    let db = &f.resources.store.database;
    let saved = f
        .save(OrdinaryChatBudget {
            model_attempts: 1,
            tool_calls: 0,
            elapsed_seconds: 60,
        })
        .await;
    f.eof.store(false, Ordering::SeqCst);
    let admitted = admission::admit_agent_chat(
        &f.context(),
        &f.owner,
        intent(0),
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if lifecycle::status(db, &admitted.run_id)
            .await
            .unwrap()
            .is_some_and(lifecycle::is_terminal)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the saved bounded normal chat did not settle"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        lifecycle::status(db, &admitted.run_id).await.unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed)
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    let (_, captured, _, _, _) = crate::runs::service::load_execution(db, &admitted.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        captured.configuration.as_ref().unwrap().revision,
        saved.revision
    );
    assert_eq!(captured.prompt.as_bytes(), intent(0).prompt.as_bytes());
    let history = queries::conversations::load_chat(db, admitted.chat_id)
        .await
        .unwrap();
    let answers: Vec<_> = history
        .iter()
        .filter(|m| m.role == "assistant")
        .map(|m| m.content.as_str())
        .collect();
    assert_eq!(answers, ["bounded answer 雪\r\n"]);
    // Terminal/recovery observes the original attempt without another budget
    // resolution or paid request, even after today's saved limits are raised.
    f.save(OrdinaryChatBudget {
        model_attempts: 99,
        tool_calls: 99,
        elapsed_seconds: 60,
    })
    .await;
    crate::runs::coordinator::ensure_run_started(&f.context(), &admitted.run_id)
        .await
        .unwrap();
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}

#[tokio::test]
async fn original_unobserved_ack_reconciles_saved_bounded_acceptance_after_eof_without_replay() {
    use kanto_contracts::runs::submissions::{
        ComposerStartup, ComposerSubmissionReference, ComposerSubmissionStatus, SubmitComposerRun,
    };
    let f = fixture().await;
    let db = &f.resources.store.database;
    f.save(OrdinaryChatBudget {
        model_attempts: 1,
        tool_calls: 0,
        elapsed_seconds: 60,
    })
    .await;
    let runtime = "a".repeat(32);
    let submitted = SubmitComposerRun {
        reference: ComposerSubmissionReference {
            runtime_id: runtime.clone(),
            nonce: "original_saved_budget_nonce".into(),
        },
        intent: intent(0),
        composer_draft: None,
    };
    let accepted = admission::submissions::admit_original_composer_submission(
        &f.context(),
        &f.owner,
        &runtime,
        submitted.clone(),
    )
    .await
    .unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if lifecycle::status(db, &accepted.receipt.run.run_id)
            .await
            .unwrap()
            .is_some_and(lifecycle::is_terminal)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the real EOF attempt did not settle"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        lifecycle::status(db, &accepted.receipt.run.run_id)
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Failed)
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    // Model a caller that did not observe the first ACK: status only, never a
    // fresh submit, preparation or effect. Current settings cannot regrant it.
    f.save(OrdinaryChatBudget {
        model_attempts: 99,
        tool_calls: 99,
        elapsed_seconds: 60,
    })
    .await;
    let observed = admission::submissions::original_composer_submission_status(
        &f.context(),
        &f.owner,
        &runtime,
        &submitted.reference,
    )
    .await
    .unwrap();
    assert_eq!(
        observed,
        ComposerSubmissionStatus::Accepted(accepted.receipt.clone())
    );
    let repeated = admission::submissions::admit_original_composer_submission(
        &f.context(),
        &f.owner,
        &runtime,
        submitted,
    )
    .await
    .unwrap();
    assert_eq!(repeated.receipt, accepted.receipt);
    assert_eq!(
        repeated.startup,
        ComposerStartup::NotAttemptedForObservedAcceptance
    );
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        1,
        "EOF/unknown external acceptance never replays inference"
    );
    f.close().await;
}

#[tokio::test]
async fn new_same_principal_login_cannot_start_original_queued_work_after_session_revocation() {
    let f = fixture().await;
    let db = &f.resources.store.database;
    f.save(OrdinaryChatBudget {
        model_attempts: 1,
        tool_calls: 0,
        elapsed_seconds: 60,
    })
    .await;
    f.eof.store(false, Ordering::SeqCst);
    let positive = admission::admit_agent_chat(
        &f.context(),
        &f.owner,
        intent(0),
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    let wait = |run: String| async move {
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let status = lifecycle::status(db, &run).await.unwrap().unwrap();
            if lifecycle::is_terminal(status) {
                break status;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "original accepted work did not settle"
            );
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
    };
    assert_eq!(
        wait(positive.run_id).await,
        kanto_contracts::runs::RunLifecycleState::Completed
    );
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        1,
        "original bounded provider work precedes revocation assertions"
    );
    let chat = f
        .resources
        .store
        .create_chat("original queued session")
        .await
        .unwrap();
    let queued = queue_saved_chat_fixture(&f.context(), intent(chat), "original-session-queued")
        .await
        .unwrap();
    let snapshot = crate::runs::service::load_execution(db, &queued.run_id)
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
    let saved = crate::configuration::service::load(db, &f.owner)
        .await
        .unwrap();
    assert!(
        crate::configuration::service::save_verified(&f.resources, &f.caller, saved)
            .await
            .is_err()
    );
    let session = f
        .resources
        .store
        .identity()
        .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let current = AuthenticatedCaller::from_session(f.resources.clone(), session.token)
        .await
        .unwrap();
    assert_eq!(current.principal(), f.caller.principal());
    current.verify().await.unwrap();
    assert!(f.caller.verify().await.is_err());
    let context = f
        .resources
        .run_context()
        .with_authenticated_admission(current.clone());
    // This is an enforcement regression, not a passing-source claim: the
    // accepted writer/effect owner must retain the original session provenance.
    // A fresh caller is authority for NEW work, never this older queued root.
    assert!(
        crate::runs::service::require_current_authority(db, &queued.run_id)
            .await
            .is_err()
    );
    let recovered = crate::runs::service::load_recovered_execution(db, &queued.run_id)
        .await
        .unwrap()
        .unwrap();
    let denial = recovered
        .denial
        .expect("original revoked session stays denied despite a fresh equal login");
    crate::runs::coordinator::ensure_run_started(&context, &queued.run_id)
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(db, &queued.run_id).await.unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Failed)
    );
    let events = crate::runs::events::events_after(db, &queued.run_id, 0)
        .await
        .unwrap();
    assert_eq!(events.iter().filter(|(_, event)| matches!(event, kanto_contracts::runs::AgentEvent::RunFailed { message, .. } if message == denial)).count(), 1);
    assert!(!events.iter().any(|(_, event)| matches!(
        event,
        kanto_contracts::runs::AgentEvent::RunStarted { .. }
            | kanto_contracts::runs::AgentEvent::ToolStarted { .. }
    )));
    let settled = events.clone();
    crate::runs::coordinator::ensure_run_started(&context, &queued.run_id)
        .await
        .unwrap();
    assert_eq!(
        crate::runs::events::events_after(db, &queued.run_id, 0)
            .await
            .unwrap(),
        settled
    );
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        1,
        "new login may not revive the original admitted effect"
    );
    assert_eq!(
        crate::runs::service::load_execution(db, &queued.run_id)
            .await
            .unwrap()
            .unwrap()
            .1
            .encode_snapshot()
            .unwrap(),
        snapshot
    );
    let independent = admission::admit_agent_chat(
        &context,
        current.principal(),
        intent(0),
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    assert_eq!(
        wait(independent.run_id).await,
        kanto_contracts::runs::RunLifecycleState::Completed
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    assert!(f.caller.verify().await.is_err());
    f.close().await;
}

#[tokio::test]
async fn saved_policy_rechecks_scope_revision_and_original_session_after_writer_acquisition() {
    let f = fixture().await;
    let db = &f.resources.store.database;
    let saved = f
        .save(OrdinaryChatBudget {
            model_attempts: 1,
            tool_calls: 0,
            elapsed_seconds: 60,
        })
        .await;
    let chat = f.resources.store.create_chat("revision").await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    let scope = admission::ChatBudgetScope {
        principal_id: "owner".into(),
        chat_id: chat,
        configuration_revision: Some(saved.revision),
        agent_id: None,
        bot_id: None,
        project_directory_id: None,
    };
    assert_eq!((policy())(&mut tx, &scope).await.unwrap().model_attempts, 1);
    let stale = admission::ChatBudgetScope {
        configuration_revision: Some(saved.revision - 1),
        ..scope
    };
    assert!((policy())(&mut tx, &stale).await.is_err());
    tx.rollback().await.unwrap();
    crate::storage::db::test_support::execute(
        db,
        "update users set enabled=false where id='owner'",
    )
    .await
    .unwrap();
    crate::storage::db::test_support::execute(db, "update users set enabled=true where id='owner'")
        .await
        .unwrap();
    assert!(
        f.caller.verify().await.is_err(),
        "equal current bytes never revive the original epoch"
    );
    assert!(
        queue_saved_chat_fixture(&f.context(), intent(chat), "stale-caller")
            .await
            .is_err()
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}

mod saved_policy {
    use super::super::*;
    use crate::storage::db::{
        queries::configuration as config,
        test_support::{self, Fixture},
    };
    use kanto_contracts::configuration::OrdinaryChatBudget;

    #[tokio::test]
    async fn absent_limits_are_unlimited_and_saved_limits_need_actual_revision_and_owner() {
        let fixture = Fixture::sqlite().await;
        test_support::seed_user(&fixture.database, "owner").await;
        let before = config::load(&fixture.database).await.unwrap();
        let initial = config::load_configuration(&fixture.database).await.unwrap();
        let mut tx = fixture.database.write_transaction().await.unwrap();
        let unsaved = resolve_saved_chat_budget_in(
            &mut tx,
            "owner",
            1,
            Some(initial.revision),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(unsaved.limits, OrdinaryChatBudget::UNLIMITED);
        tx.rollback().await.unwrap();
        assert_eq!(
            config::load(&fixture.database).await.unwrap(),
            before,
            "reading absence must not rewrite old bytes"
        );
        let limits = OrdinaryChatBudget {
            model_attempts: 3,
            tool_calls: 0,
            elapsed_seconds: 60,
        };
        let mut value = initial.clone();
        value.preferences.chat_budget = Some(limits);
        let saved = crate::configuration::service::save_unchecked(&fixture.database, value)
            .await
            .unwrap();
        let mut tx = fixture.database.write_transaction().await.unwrap();
        let policy = resolve_saved_chat_budget_in(
            &mut tx,
            "owner",
            1,
            Some(saved.revision),
            None,
            None,
            None,
        )
        .await
        .unwrap();
        assert_eq!(policy.limits, limits);
        assert_eq!(policy.revision, saved.revision);
        assert!(resolve_saved_chat_budget_in(
            &mut tx,
            "owner",
            1,
            Some(initial.revision),
            None,
            None,
            None
        )
        .await
        .is_err());
        for (owner, chat, agent, bot, project) in [
            ("absent", 1, None, None, None),
            ("owner", i64::MAX, None, None, None),
            ("owner", 1, Some("absent"), None, None),
            ("owner", 1, None, Some("foreign"), None),
            ("owner", 1, None, None, Some("foreign")),
        ] {
            assert!(resolve_saved_chat_budget_in(
                &mut tx,
                owner,
                chat,
                Some(saved.revision),
                agent,
                bot,
                project
            )
            .await
            .is_err());
        }
        tx.rollback().await.unwrap();
        sqlx::query("update users set enabled=false where id='owner'")
            .execute(fixture.database.sqlite_pool().unwrap())
            .await
            .unwrap();
        let mut tx = fixture.database.write_transaction().await.unwrap();
        assert!(resolve_saved_chat_budget_in(
            &mut tx,
            "owner",
            1,
            Some(saved.revision),
            None,
            None,
            None
        )
        .await
        .is_err());
        tx.rollback().await.unwrap();
        std::fs::remove_dir_all(fixture.root).unwrap();
    }
}
