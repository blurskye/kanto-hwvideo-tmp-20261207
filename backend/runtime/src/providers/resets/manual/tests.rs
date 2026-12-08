use super::*;
use crate::storage::db::queries::providers::pools::tests::{model, seed_account};
use crate::{credentials::service::WriteProof, resources::RuntimeResources};
use kanto_contracts::providers::{
    catalog::ModelProtocol,
    quota::{MeasuredWindow, ResetBenefit},
};

#[tokio::test]
async fn revoked_caller_is_refused_before_any_reset_is_claimed() {
    let root = std::env::temp_dir().join(format!("kanto-reset-caller-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", "fixture", 1)
        .await
        .unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
    let now = crate::providers::usage_reporting::now();
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
        .await
        .unwrap();
    seed_account(
        &store.database,
        "owner",
        "openai",
        "account-a",
        model("fixture-model", ModelProtocol::OpenAiResponses),
    )
    .await;
    let credential = serde_json::json!({
        "kind": "openai_codex_oauth",
        "account_id": "fixture",
        "access_token": "fixture-access",
        "refresh_token": "fixture-refresh",
        "expires_at": now + 3600,
    });
    let account =
        crate::storage::db::queries::providers::account_by_id(&store.database, "account-a")
            .await
            .unwrap()
            .unwrap();
    // The pool fixture inserts a placeholder, not a decryptable previous revision.
    crate::credentials::service::upsert_account(
        &store.database,
        &resources.credentials,
        &account,
        Some(&credential.to_string()),
        now,
    )
    .await
    .unwrap();
    let mut windows = crate::providers::adapters::openai::codex_signin::quota::windows(
        &serde_json::json!({"rate_limit":{"primary_window":{
            "used_percent":100,"limit_window_seconds":18000
        }}}),
    );
    let quota = SubjectSnapshot {
        provider_id: "openai".into(),
        account_id: "account-a".into(),
        verified_subject: Some("fixture".into()),
        revision: 1,
        observed_at: now,
        observed_at_millis: None,
        fresh_until: now + 60,
        source: "fixture".into(),
        ordinary_usage_allowed: Some(false),
        windows: vec![MeasuredWindow {
            window: windows.pop().unwrap(),
            unit: "provider_allowance_percent".into(),
            semantics: "openai:ordinary:primary".into(),
            model_ids: vec![],
            operation: Some("conversation".into()),
        }],
        benefits: Some(vec![ResetBenefit {
            id: "credit".into(),
            expires_at: None,
            affected_windows: vec!["primary".into()],
            available: true,
        }]),
        available_reset_count: Some(1),
    };
    crate::providers::usage_reporting::UsageReporting::new(store.database.clone())
        .record_quota("owner", &quota)
        .await
        .unwrap();
    let known = RedeemReset {
        provider_id: "openai".into(),
        account_id: "account-a".into(),
        operation_id: "known".into(),
        expected_quota_revision: quota.revision,
    };
    assert!(queries::claim(
        &store.database,
        "owner",
        &known,
        "subject:fixture",
        "credit",
        None,
        0,
        now,
        false,
    )
    .await
    .unwrap());
    assert!(queries::transition(
        &store.database,
        "owner",
        &known.operation_id,
        ResetState::Claimed,
        ResetState::NotConsumed,
        now,
    )
    .await
    .unwrap());
    assert_eq!(
        redeem(&caller, known.clone()).await.unwrap().state,
        ResetState::NotConsumed
    );
    store
        .identity()
        .revoke_session(&session.token)
        .await
        .unwrap();
    let request = RedeemReset {
        operation_id: "revoked".into(),
        provider_id: known.provider_id.clone(),
        account_id: known.account_id.clone(),
        expected_quota_revision: known.expected_quota_revision,
    };
    // Holding credential custody also prevents a bridge from dispatching, even
    // if a future regression bypasses the original-session admission guard.
    let operation = resources.handles.provider_operations.lock().await;
    for error in [
        redeem(&caller, known).await.unwrap_err(),
        redeem(&caller, request).await.unwrap_err(),
        refresh_quota(&caller, "openai", "account-a")
            .await
            .unwrap_err(),
    ] {
        assert!(
            error.is::<crate::identity::caller::CallerRevoked>(),
            "{error:#}"
        );
    }
    drop(operation);
    assert!(ResetOwner::new(store.database.clone())
        .inspect("owner", "revoked")
        .await
        .unwrap()
        .is_none());
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn revoked_session_is_refused_inside_the_writer() {
    let root = std::env::temp_dir().join(format!("kanto-reset-writer-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", "fixture", 1)
        .await
        .unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
    let now = crate::providers::usage_reporting::now();
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
        .await
        .unwrap();
    store
        .identity()
        .revoke_session(&session.token)
        .await
        .unwrap();
    let fresh_session = store.identity().issue_session("owner", now).await.unwrap();
    let fresh = AuthenticatedCaller::from_session(resources.clone(), fresh_session.token.clone())
        .await
        .unwrap();
    // The writer's own transaction refuses the revoked proof and accepts the live one.
    let mut tx = store.database.write_transaction().await.unwrap();
    assert!(ResetProof::Manual(caller)
        .verify_in_transaction(&mut tx)
        .await
        .is_err());
    tx.rollback().await.unwrap();
    let mut tx = store.database.write_transaction().await.unwrap();
    assert!(ResetProof::Manual(fresh)
        .verify_in_transaction(&mut tx)
        .await
        .is_ok());
    tx.rollback().await.unwrap();
    std::fs::remove_dir_all(root).unwrap();
}
