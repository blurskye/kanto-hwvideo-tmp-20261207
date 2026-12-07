//! Ordinary atomic delegated chat acceptance and reconcile.
//! Legacy delegated cases below are query-boundary fixtures, NOT authenticated
//! external ingress acceptance: there is no VerifiedConnectorIngress, and the
//! private concrete adapters have no owned loopback endpoint seam. The local
//! native tool-peer test exercises only real original local admission; it cannot
//! substitute for connector provenance or establish connector support.
use super::*;
#[path = "tests/positive_fixture/capability_tests.rs"]
mod capability_tests;
mod positive_fixture;
#[tokio::test]
async fn original_native_tool_peer_really_supports_advertised_tool_frames() {
    positive_fixture::real_original_native_tool_frames_and_followup_preserve_file_and_debit_once()
        .await;
}
#[cfg(unix)]
mod installation;
use crate::storage::db::queries::connectors::delegation::tests as fixture;
use kanto_contracts::providers::wire::ToolCall;

async fn captured(db: &Database, event: &str) -> (DelegatedAuthority, AdmittedRunRequest) {
    let mut tx = db.transaction().await.unwrap();
    let (authority, text, _) = crate::policy::connector_delegation::capture(&mut tx, event)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    // Protected prepared fixture: tests the acceptance/effect boundary, not a
    // claim that these fake provider IDs establish inference adapter support.
    let mut request = AdmittedRunRequest::from_intent(serde_json::from_value(serde_json::json!({
        "prompt":text,"chat_id":0,"bot_id":"bot","agent_id":"agent","mode":"build","access_scope":"read_only","workspace_id":"project",
        "preferred_provider_id":"fixture","preferred_model_id":"model","preferred_account_id":"account"
    })).unwrap());
    request.connector_delegation = Some(authority.clone());
    request.execution_principal = Some("owner".into());
    request.configuration = Some(Box::new(Default::default()));
    request.instructions = Some("captured bounded ordinary rules".into());
    request.catalog_revision = Some(1);
    (authority, request)
}
#[tokio::test]
async fn legitimate_delegated_chat_accepts_exact_bytes_and_reconciles_same_work_without_replay() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    let (authority, request) = captured(&db, &event).await;
    let first = persist(&db, authority.clone(), request.clone())
        .await
        .unwrap();
    let same = persist(&db, authority, request).await.unwrap();
    assert_eq!(first.work_id, same.work_id);
    assert_eq!(first.chat_id, same.chat_id);
    assert_eq!(
        fixture::inbound_state_and_payload(&db, &event).await,
        ("admitted".into(), "{}".into())
    );
    // Reconciliation still identifies the accepted run after payload retirement.
    let reconciled = reconcile(&db, &event).await.unwrap().unwrap();
    assert_eq!(reconciled.work_id, first.work_id);
    let loaded = crate::runs::service::load_execution(&db, &first.work_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(loaded.1.prompt.as_bytes(), "保持\r\n👩‍💻\n".as_bytes());
    assert!(loaded.1.connector_delegation.is_some());
    assert_eq!(loaded.1.bot_id.as_deref(), Some("bot"));
    assert!(loaded.1.tool_accounts.is_empty() && loaded.1.attachments.is_empty());
    let mut tx = db.transaction().await.unwrap();
    assert!(ledger::chat_is_connector(&mut tx, first.chat_id)
        .await
        .unwrap());
    assert!(ledger::conversation_busy(
        &mut tx,
        &loaded
            .1
            .connector_delegation
            .as_ref()
            .unwrap()
            .conversation_key
    )
    .await
    .unwrap());
    tx.commit().await.unwrap();
    let rows = connectors::pending_inbound(&db, "").await.unwrap();
    assert!(rows.is_empty());
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn competing_same_verified_event_commits_one_turn_chat_run_and_acceptance() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    let (a, r) = captured(&db, &event).await;
    let (first, second) = tokio::join!(persist(&db, a.clone(), r.clone()), persist(&db, a, r));
    let first = first.unwrap();
    let second = second.unwrap();
    assert_eq!(first.work_id, second.work_id);
    assert_eq!(first.chat_id, second.chat_id);
    assert_eq!(
        crate::storage::db::queries::runs::connector_admission::tests::canonical_counts(&db).await,
        (1, 1, 1, 1)
    );
}
#[tokio::test]
async fn grant_changed_while_preparing_rolls_back_all_chat_turn_run_and_work_writes() {
    let db = fixture::fixture().await;
    let (id, rev) = fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    let (authority, request) = captured(&db, &event).await;
    let mut tx = db.write_transaction().await.unwrap();
    connectors::delegation::revoke(&mut tx, "owner", &id, rev)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(persist(&db, authority, request).await.is_err());
    assert!(reconcile(&db, &event).await.unwrap().is_none());
    assert_eq!(
        crate::storage::db::queries::runs::connector_admission::tests::canonical_counts(&db).await,
        (0, 0, 0, 0)
    );
}
#[tokio::test]
async fn active_thread_never_admits_second_run_and_later_turn_reuses_only_isolated_chat() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let first_event = fixture::event(&db, "e1").await;
    let (a, r) = captured(&db, &first_event).await;
    let first = persist(&db, a, r).await.unwrap();
    let second_event = fixture::event(&db, "e2").await;
    let (a, r) = captured(&db, &second_event).await;
    assert!(persist(&db, a.clone(), r.clone()).await.is_err());
    assert!(reconcile(&db, &second_event).await.unwrap().is_none());
    // This is a fixture-only canonical lifecycle observation, not a fabricated
    // live provider completion. Subsequent event acceptance is normal chat.
    crate::storage::db::queries::runs::connector_admission::tests::complete(&db, &first.work_id)
        .await;
    let second = persist(&db, a, r).await.unwrap();
    assert_eq!(second.chat_id, first.chat_id);
    assert_ne!(second.work_id, first.work_id);
}
#[tokio::test]
async fn admin_tool_secret_file_project_and_route_expansion_fail_against_durable_capture() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    let (authority, request) = captured(&db, &event).await;
    let admitted = persist(&db, authority, request).await.unwrap();
    let loaded = crate::runs::service::load_execution(&db, &admitted.work_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    for name in [
        "command_run",
        "create_task",
        "secret",
        "read_attachment",
        "list_projects",
        "set_chat_project",
        "extension_read",
        "subagent_start",
        "file_patch",
    ] {
        assert!(
            crate::policy::access::require_tool(
                &loaded,
                &ToolCall {
                    id: "fixture".into(),
                    name: name.into(),
                    arguments: serde_json::json!({})
                }
            )
            .is_err(),
            "{name}"
        );
    }
    assert!(crate::policy::access::require_tool(
        &loaded,
        &ToolCall {
            id: "fixture".into(),
            name: "file_read".into(),
            arguments: serde_json::json!({"path":"../escape"})
        }
    )
    .is_ok());
    // Path traversal is enforced by the existing descriptor executor, never
    // by this name grant or by cwd. It has no delegated arbitrary host path API.
    let mut expanded = loaded.clone();
    expanded.project_directory_id = Some("foreign-project".into());
    assert!(
        crate::policy::connector_delegation::require_bound(&db, &expanded, &admitted.work_id)
            .await
            .is_err()
    );
    assert!(crate::policy::connector_delegation::require_inference(
        &db,
        &loaded,
        &admitted.work_id,
        "fixture",
        "other_account",
        "model"
    )
    .await
    .is_err());
    expanded = loaded.clone();
    expanded.access_scope = Some(kanto_contracts::runs::access::AccessScope::FullAccess);
    assert!(
        crate::policy::connector_delegation::require_bound(&db, &expanded, &admitted.work_id)
            .await
            .is_err()
    );
    expanded = loaded.clone();
    expanded
        .connector_delegation
        .as_mut()
        .unwrap()
        .restrictions
        .tools
        .insert(crate::identity::connector_delegation::ConnectorTool::FilePatch);
    assert!(
        crate::policy::connector_delegation::require_bound(&db, &expanded, &admitted.work_id)
            .await
            .is_err()
    );
    assert!(crate::policy::access::require_child(&loaded, &loaded).is_err());
}
#[tokio::test]
async fn genuine_delegated_budget_reservations_are_bounded_and_unknown_attempts_do_not_refund() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "budget-event").await;
    let (a, r) = captured(&db, &event).await;
    let accepted = persist(&db, a, r).await.unwrap();
    crate::runs::lifecycle::mark_running(&db, &accepted.work_id)
        .await
        .unwrap();
    // Reservations persist intent before effects. No effect actually runs in
    // this fixture; unknown outcomes cannot refund/reset accepted counters.
    assert_eq!(
        reserve(&db, &accepted.work_id, true).await.unwrap(),
        Some(true)
    );
    assert_eq!(
        reserve(&db, &accepted.work_id, true).await.unwrap(),
        Some(true)
    );
    assert_eq!(
        reserve(&db, &accepted.work_id, true).await.unwrap(),
        Some(false)
    );
    assert_eq!(
        reserve(&db, &accepted.work_id, false).await.unwrap(),
        Some(true)
    );
    crate::storage::db::queries::runs::connector_admission::tests::cancel(&db, &accepted.work_id)
        .await;
    assert_eq!(
        reserve(&db, &accepted.work_id, false).await.unwrap(),
        Some(false)
    );
    assert_eq!(
        reconcile(&db, &event).await.unwrap().unwrap().work_id,
        accepted.work_id
    );
}
#[tokio::test]
async fn ordinary_delegated_output_enters_existing_captured_outbox_once_and_stop_blocks_before_network(
) {
    use crate::{
        credentials::CredentialCustody,
        integrations::communication::{
            CapturedConnectorHttp, ConnectorRuntime, UnavailableAdmission,
        },
    };
    use kanto_contracts::connectors::DeliveryState;
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    let (a, r) = captured(&db, &event).await;
    let accepted = persist(&db, a, r).await.unwrap();
    let binding = reply_binding(&db, &accepted.work_id).await.unwrap();
    let root = std::env::temp_dir().join(format!(
        "kanto-delegated-output-{}",
        uuid::Uuid::new_v4().simple()
    ));
    struct Owned(std::path::PathBuf);
    impl Drop for Owned {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    std::fs::create_dir(&root).unwrap();
    let _owned = Owned(root.clone());
    let credentials =
        CredentialCustody::open(&root, Arc::new(tokio::sync::Mutex::new(()))).unwrap();
    let runtime = ConnectorRuntime::new(
        db.clone(),
        credentials,
        crate::resources::RuntimeLifecycle::new_shared(),
        Arc::new(CapturedConnectorHttp(
            reqwest::Client::builder().no_proxy().build().unwrap(),
            None,
        )),
        Arc::new(UnavailableAdmission),
    );
    let output = "Ordinary delegated reply\r\n保持 👩‍💻\n";
    let first = runtime
        .enqueue_reply("canonical_final", &binding, output)
        .await
        .unwrap();
    let same = runtime
        .enqueue_reply("canonical_final", &binding, output)
        .await
        .unwrap();
    assert_eq!(first, same);
    assert_eq!(first.state, DeliveryState::Pending);
    let queued = connectors::next_pending_delivery(&db, &[])
        .await
        .unwrap()
        .unwrap();
    assert_eq!(queued.id, first.id);
    let pending_count: i64 =
        sqlx::query_scalar("select count(*) from connector_deliveries where state='pending'")
            .fetch_one(db.sqlite_pool().unwrap())
            .await
            .unwrap();
    assert_eq!(pending_count, 1);
    let saved = queued.payload.as_deref().unwrap();
    let payload: serde_json::Value = serde_json::from_str(saved).unwrap();
    assert_eq!(
        payload["text"].as_str().unwrap().as_bytes(),
        output.as_bytes()
    );
    assert!(!saved.contains("session_hash"));
    assert!(runtime
        .enqueue_reply("canonical_final", &binding, "different output")
        .await
        .is_err());
    assert!(runtime
        .enqueue_notification("hook_without_gate", &binding, "not permitted")
        .await
        .is_err());
    crate::storage::db::queries::runs::connector_admission::tests::cancel(&db, &accepted.work_id)
        .await;
    assert!(runtime
        .enqueue_reply("late_reply", &binding, "no effect")
        .await
        .is_err());
    // No credentials/daemon/socket are installed; stop is checked BEFORE any
    // credential resolution or platform metadata/send network operation.
    runtime.deliver_pending().await.unwrap();
    let blocked = connectors::delivery(&db, "owner", &first.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(blocked.state, DeliveryState::Blocked);
}
#[tokio::test]
async fn captured_output_binding_retains_original_thread_and_cancelled_work_cannot_dispatch() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    let (a, r) = captured(&db, &event).await;
    let accepted = persist(&db, a, r).await.unwrap();
    let binding = reply_binding(&db, &accepted.work_id).await.unwrap();
    assert_eq!(binding.destination(), &fixture::destination());
    assert_eq!(
        binding.work_run_id.as_deref(),
        Some(accepted.work_id.as_str())
    );
    crate::storage::db::queries::runs::connector_admission::tests::cancel(&db, &accepted.work_id)
        .await;
    let loaded = crate::runs::service::load_execution(&db, &accepted.work_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    assert!(
        crate::policy::connector_delegation::current_authority_denial(
            &db,
            &accepted.work_id,
            &loaded
        )
        .await
        .unwrap()
        .is_some()
    );
    assert!(crate::policy::connector_delegation::require_inference(
        &db,
        &loaded,
        &accepted.work_id,
        "fixture",
        "account",
        "model"
    )
    .await
    .is_err());
    // Accepted ACK is still reconciled to the same stopped work, not replayed.
    assert_eq!(
        reconcile(&db, &event).await.unwrap().unwrap().work_id,
        accepted.work_id
    );
}
