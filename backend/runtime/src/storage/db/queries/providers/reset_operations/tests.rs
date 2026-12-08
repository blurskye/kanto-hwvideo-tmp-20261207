use super::*;
use crate::storage::db::queries::providers::usage_reporting::tests::database;
use kanto_contracts::{
    events::{AppEvent, ChangeDomain},
    providers::quota::{ResetBenefit, SubjectSnapshot},
};
#[tokio::test]
async fn deleted_accounts_stop_imposing_subject_policies() {
    let db = database().await;
    let now = crate::providers::usage_reporting::now();
    for account in ["account-a", "account-b"] {
        let q = SubjectSnapshot {
            provider_id: "fixture".into(),
            account_id: account.into(),
            verified_subject: Some("shared".into()),
            revision: 1,
            observed_at: now,
            observed_at_millis: None,
            fresh_until: now + 60,
            source: "adapter".into(),
            ordinary_usage_allowed: Some(false),
            windows: vec![],
            benefits: None,
            available_reset_count: Some(1),
        };
        crate::storage::db::queries::providers::usage_reporting::publish_quota(
            &db,
            "owner",
            "subject:shared",
            &q,
        )
        .await
        .unwrap();
    }
    sqlx::query("insert into provider_reset_policies(account_id,principal_id,revision,policy,daily_limit) values('account-a','owner',1,'manual_only',0),('account-b','owner',1,'on_account_exhaustion',null)").execute(db.pool()).await.unwrap();
    let request = RedeemReset {
        provider_id: "fixture".into(),
        account_id: "account-b".into(),
        operation_id: "after-delete".into(),
        expected_quota_revision: 1,
    };
    assert!(!claim(
        &db,
        "owner",
        &request,
        "subject:shared",
        "benefit",
        None,
        1,
        now,
        true
    )
    .await
    .unwrap());
    assert!(
        crate::storage::db::queries::providers::delete_account(&db, "fixture", "account-a")
            .await
            .unwrap()
    );
    assert!(claim(
        &db,
        "owner",
        &request,
        "subject:shared",
        "benefit",
        None,
        1,
        now,
        true
    )
    .await
    .unwrap());
    let obsolete: i64 = sqlx::query_scalar("select (select count(*) from provider_quota_samples where account_id='account-a')+(select count(*) from provider_reset_policies where account_id='account-a')").fetch_one(db.pool()).await.unwrap();
    assert_eq!(obsolete, 0);
}

#[tokio::test]
async fn subject_flight_is_account_wide_and_uncertainty_does_not_expire() {
    let db = database().await;
    let now = crate::providers::usage_reporting::now();
    for account in ["account-a", "account-b"] {
        let q = SubjectSnapshot {
            provider_id: "fixture".into(),
            account_id: account.into(),
            verified_subject: Some("shared".into()),
            revision: 1,
            observed_at: now,
            observed_at_millis: None,
            fresh_until: now + 60,
            source: "adapter".into(),
            ordinary_usage_allowed: Some(false),
            windows: vec![],
            benefits: None,
            available_reset_count: Some(1),
        };
        crate::storage::db::queries::providers::usage_reporting::publish_quota(
            &db,
            "owner",
            "subject:shared",
            &q,
        )
        .await
        .unwrap();
    }
    let a = RedeemReset {
        provider_id: "fixture".into(),
        account_id: "account-a".into(),
        operation_id: "one".into(),
        expected_quota_revision: 1,
    };
    let b = RedeemReset {
        account_id: "account-b".into(),
        operation_id: "two".into(),
        ..a.clone()
    };
    let (a, b) = tokio::join!(
        claim(
            &db,
            "owner",
            &a,
            "subject:shared",
            "benefit",
            None,
            0,
            now,
            false
        ),
        claim(
            &db,
            "owner",
            &b,
            "subject:shared",
            "benefit",
            None,
            0,
            now,
            false
        )
    );
    assert_ne!(a.unwrap(), b.unwrap());
    let count: i64 = sqlx::query_scalar("select count(*) from provider_reset_operations")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 1);
}
fn reset_request(operation: &str) -> RedeemReset {
    RedeemReset {
        provider_id: "fixture".into(),
        account_id: "account-a".into(),
        operation_id: operation.into(),
        expected_quota_revision: 1,
    }
}
async fn state_of(db: &Database, operation_id: &str) -> ResetState {
    operation(db, "owner", operation_id)
        .await
        .unwrap()
        .unwrap()
        .state
}
#[tokio::test]
async fn startup_settles_interrupted_claims_by_whether_the_guard_passed() {
    let db = database().await;
    let now = crate::providers::usage_reporting::now();
    let quota = SubjectSnapshot {
        provider_id: "fixture".into(),
        account_id: "account-a".into(),
        verified_subject: Some("shared".into()),
        revision: 1,
        observed_at: now,
        observed_at_millis: None,
        fresh_until: now + 60,
        source: "adapter".into(),
        ordinary_usage_allowed: Some(false),
        windows: vec![],
        benefits: Some(vec![ResetBenefit {
            id: "benefit".into(),
            expires_at: None,
            affected_windows: vec![],
            available: true,
        }]),
        available_reset_count: Some(1),
    };
    crate::storage::db::queries::providers::usage_reporting::publish_quota(
        &db,
        "owner",
        "subject:shared",
        &quota,
    )
    .await
    .unwrap();
    let mut events = db.signals().subscribe();
    // Each interrupted claim is settled before the next one, because an unsettled claim locks the subject.
    assert!(claim(
        &db,
        "owner",
        &reset_request("claimed"),
        "subject:shared",
        "benefit",
        None,
        0,
        now,
        false
    )
    .await
    .unwrap());
    assert_eq!(recover_interrupted(&db, now).await.unwrap(), 1);
    assert_eq!(state_of(&db, "claimed").await, ResetState::NotConsumed);

    assert!(claim(
        &db,
        "owner",
        &reset_request("dispatching"),
        "subject:shared",
        "benefit",
        None,
        0,
        now,
        false
    )
    .await
    .unwrap());
    assert!(dispatch(&db, "owner", "dispatching", 0, now).await.unwrap());
    assert_eq!(recover_interrupted(&db, now).await.unwrap(), 1);
    assert_eq!(state_of(&db, "dispatching").await, ResetState::NotConsumed);

    assert!(claim(
        &db,
        "owner",
        &reset_request("guarded"),
        "subject:shared",
        "benefit",
        None,
        0,
        now,
        false
    )
    .await
    .unwrap());
    assert!(dispatch(&db, "owner", "guarded", 0, now).await.unwrap());
    let mut tx = db.write_transaction().await.unwrap();
    assert!(effect_current(&mut tx, "owner", "guarded", 0, now)
        .await
        .unwrap());
    tx.commit().await.unwrap();
    assert_eq!(recover_interrupted(&db, now).await.unwrap(), 1);
    assert_eq!(state_of(&db, "guarded").await, ResetState::CheckingOutcome);
    // Three claims, two dispatches and three recoveries; internal guard custody is not a view change.
    for _ in 0..8 {
        for domain in [ChangeDomain::Usage, ChangeDomain::Accounts] {
            let got = events.try_recv().unwrap();
            assert_eq!(got.principal, "owner");
            assert_eq!(got.event, AppEvent::DataChanged { domain });
        }
    }
    assert_eq!(recover_interrupted(&db, now).await.unwrap(), 0);
    assert!(events.try_recv().is_err());
    // The unresolved outcome keeps the subject locked, so no second reset can be claimed.
    assert!(!claim(
        &db,
        "owner",
        &reset_request("after"),
        "subject:shared",
        "benefit",
        None,
        0,
        now,
        false
    )
    .await
    .unwrap());
}
#[tokio::test]
async fn policy_compare_exchange_and_manual_default_are_real() {
    let db = database().await;
    let mut events = db.signals().subscribe();
    assert_eq!(
        policy(&db, "owner", "account-a").await.unwrap().mode,
        ResetPolicy::ManualOnly
    );
    assert!(save_policy(
        &db,
        "owner",
        "account-a",
        0,
        ResetPolicy::OnPoolExhaustion,
        1,
        Some(2),
        Some(1)
    )
    .await
    .unwrap());
    assert!(!save_policy(
        &db,
        "owner",
        "account-a",
        0,
        ResetPolicy::ManualOnly,
        0,
        None,
        None
    )
    .await
    .unwrap());
    assert!(save_policy(
        &db,
        "owner",
        "account-a",
        1,
        ResetPolicy::ManualOnly,
        0,
        None,
        None
    )
    .await
    .unwrap());
    assert_eq!(policy(&db, "owner", "account-a").await.unwrap().revision, 2);
    for _ in 0..2 {
        for domain in [ChangeDomain::Usage, ChangeDomain::Accounts] {
            let got = events.try_recv().unwrap();
            assert_eq!(got.principal, "owner");
            assert_eq!(got.event, AppEvent::DataChanged { domain });
        }
    }
    assert!(events.try_recv().is_err());
    assert!(!save_policy(
        &db,
        "other",
        "account-a",
        2,
        ResetPolicy::OnAccountExhaustion,
        0,
        None,
        None
    )
    .await
    .unwrap());
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn history_keeps_only_confirmed_spends_in_uses_order() {
    let db = database().await;
    for (id, owner, account, state, windows, effect, updated) in [
        (
            "full",
            "owner",
            "account-a",
            "confirmed",
            Some(r#"["primary","secondary"]"#),
            Some(20),
            22,
        ),
        (
            "session",
            "owner",
            "account-a",
            "recovery_verified",
            Some(r#"["primary"]"#),
            Some(18),
            30,
        ),
        (
            "older",
            "owner",
            "account-a",
            "recovery_verified",
            None,
            None,
            10,
        ),
        (
            "not-spent",
            "owner",
            "account-a",
            "not_consumed",
            None,
            Some(40),
            40,
        ),
        (
            "foreign",
            "other",
            "account-b",
            "recovery_verified",
            None,
            Some(30),
            30,
        ),
    ] {
        sqlx::query(
            "insert into provider_reset_operations(operation_id,principal_id,provider_id,account_id,subject_key,quota_revision,benefit_id,state,updated_at,effect_at,affected_windows)
             values($1,$2,'fixture',$3,$1,1,$1,$4,$5,$6,$7)",
        ).bind(id).bind(owner).bind(account).bind(state).bind(updated).bind(effect).bind(windows)
            .execute(db.pool()).await.unwrap();
    }
    let mut tx = db.write_transaction().await.unwrap();
    let mut request = ResetHistoryRequest {
        provider_id: "fixture".into(),
        account_id: "account-a".into(),
        before: None,
    };
    let history = history_in(&mut tx, "owner", &request).await.unwrap();
    assert_eq!(
        history
            .resets
            .iter()
            .map(|row| (row.operation_id.as_str(), row.kind, row.used_at))
            .collect::<Vec<_>>(),
        [
            ("full", Some(SavedResetKind::Full), 20),
            ("session", Some(SavedResetKind::Session), 18),
            ("older", None, 10),
        ]
    );
    request.before = Some(ResetHistoryCursor {
        used_at: 18,
        operation_id: "session".into(),
    });
    let history = history_in(&mut tx, "owner", &request).await.unwrap();
    assert_eq!(history.resets.len(), 1);
    assert_eq!(history.resets[0].operation_id, "older");
    assert!(history_in(&mut tx, "other", &request)
        .await
        .unwrap()
        .resets
        .is_empty());
}

#[tokio::test]
async fn history_uses_original_dispatch_time_and_excludes_unconfirmed_or_other_accounts() {
    let db = database().await;
    sqlx::query(
        "insert into provider_reset_operations
          (operation_id,principal_id,provider_id,account_id,subject_key,quota_revision,benefit_id,state,updated_at,effect_at)
         values ('first','owner','fixture','account-a','subject',1,'older','recovery_verified',900,100),
                ('second','owner','fixture','account-a','subject',1,'newer','confirmed',700,300),
                ('pending','owner','fixture','account-b','other',1,'unknown','checking_outcome',800,400),
                ('foreign','other','fixture','account-a','other',1,'foreign','recovery_verified',900,500)",
    ).execute(db.pool()).await.unwrap();
    let usage = crate::providers::usage_reporting::UsageReporting::new(db.clone());
    let accounts = usage.accounts("owner").await.unwrap();
    let find = |id| {
        accounts
            .iter()
            .find(|account| account.account_id == id)
            .unwrap()
    };
    assert_eq!(
        find("account-a").reset_history,
        [
            UsedReset {
                operation_id: "second".into(),
                kind: None,
                used_at: 300
            },
            UsedReset {
                operation_id: "first".into(),
                kind: None,
                used_at: 100
            },
        ]
    );
    assert!(find("account-b").reset_history.is_empty());
}
