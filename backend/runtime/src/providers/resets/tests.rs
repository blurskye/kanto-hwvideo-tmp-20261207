use super::*;

struct UnsupportedResetBridge;
impl ResetBridge for UnsupportedResetBridge {
    fn supports(&self, _: &str, _: &str) -> bool {
        false
    }
    async fn consume<'effect>(
        &'effect self,
        _: &'effect str,
        _: &'effect str,
        _: &'effect str,
        _: &'effect str,
        _: ResetDispatchGuard<'effect>,
    ) -> anyhow::Result<ResetResult> {
        anyhow::bail!("No verified reset account bridge")
    }
    async fn reconcile(&self, _: &str, _: &str, _: &str) -> anyhow::Result<ResetResult> {
        anyhow::bail!("No verified reset account bridge")
    }
}

use crate::storage::db::queries::providers::usage_reporting::tests::database;
use kanto_contracts::providers::quota::{ResetBenefit, SubjectSnapshot};
use std::sync::atomic::{AtomicUsize, Ordering};
/// Database-backed authority for owner tests. Production callers use `manual`'s caller-bound authority.
#[tokio::test]
async fn automatic_proof_requires_current_origin_and_positive_work_budget_in_writer() {
    let f = crate::runs::admission::original_authority::tests::fixture().await;
    let accepted = f.queue("reset-original-proof").await;
    let database = &f.resources.store.database;
    let proof = ResetProof::Automatic {
        database: database.clone(),
        run: accepted.run_id.clone(),
        principal: "owner".into(),
    };
    // An ordinary run without an accepted task budget cannot spend a reset.
    assert!(proof
        .verify()
        .await
        .unwrap_err()
        .to_string()
        .contains("budget"));
    let mut writer = database.write_transaction().await.unwrap();
    crate::storage::db::queries::runs::original_authority::fixture_revoke_session_in(
        &mut writer,
        &f.token,
    )
    .await;
    writer.commit().await.unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    assert!(proof
        .verify_in_transaction(&mut tx)
        .await
        .unwrap_err()
        .to_string()
        .contains("revoked"));
    tx.rollback().await.unwrap();
    f.close().await;
}

struct DatabaseAuthority {
    database: Database,
}
impl ResetEffectAuthority for DatabaseAuthority {
    async fn recheck(
        &self,
        principal: &str,
        provider: &str,
        account: &str,
        demand: Option<&AuthorizedDemand>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            demand.is_none(),
            "Automatic reset needs the existing authorized work owner"
        );
        let account = crate::providers::accounts::observation::owned_account(
            &self.database,
            principal,
            provider,
            account,
        )
        .await?;
        anyhow::ensure!(account.enabled, "Account is disabled");
        Ok(())
    }
}
impl WriteProof for DatabaseAuthority {
    fn verify_in_transaction<'a, 'd: 'a>(
        &'a self,
        _tx: &'a mut Transaction<'d>,
    ) -> futures_util::future::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async { Ok::<(), anyhow::Error>(()) })
    }
}
/// The caller loses authority after the claim is written and before any dispatch.
struct RevokedAuthority;
impl ResetEffectAuthority for RevokedAuthority {
    async fn recheck(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&AuthorizedDemand>,
    ) -> anyhow::Result<()> {
        anyhow::bail!("Provider settings session was revoked or expired.")
    }
}
impl WriteProof for RevokedAuthority {
    fn verify_in_transaction<'a, 'd: 'a>(
        &'a self,
        _tx: &'a mut Transaction<'d>,
    ) -> futures_util::future::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async {
            Err::<(), anyhow::Error>(anyhow::anyhow!(
                "Provider settings session was revoked or expired."
            ))
        })
    }
}
/// The caller passes the early recheck, then loses authority before the effect's writer commits.
struct LostAtWriterAuthority;
impl ResetEffectAuthority for LostAtWriterAuthority {
    async fn recheck(
        &self,
        _: &str,
        _: &str,
        _: &str,
        _: Option<&AuthorizedDemand>,
    ) -> anyhow::Result<()> {
        Ok(())
    }
}
impl WriteProof for LostAtWriterAuthority {
    fn verify_in_transaction<'a, 'd: 'a>(
        &'a self,
        _tx: &'a mut Transaction<'d>,
    ) -> futures_util::future::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async {
            Err::<(), anyhow::Error>(anyhow::anyhow!(
                "Provider settings session was revoked or expired."
            ))
        })
    }
}
struct Bridge {
    calls: AtomicUsize,
    result: ResetResult,
}
impl ResetBridge for Bridge {
    fn supports(&self, p: &str, _: &str) -> bool {
        p == "fixture"
    }
    async fn consume<'effect>(
        &'effect self,
        _: &'effect str,
        _: &'effect str,
        _: &'effect str,
        _: &'effect str,
        before_effect: ResetDispatchGuard<'effect>,
    ) -> anyhow::Result<ResetResult> {
        // Like the real bridge, a refused effect guard means no request was sent.
        if before_effect().await.is_err() {
            return Ok(ResetResult::NotConsumed);
        }
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.result)
    }
    async fn reconcile(&self, _: &str, _: &str, _: &str) -> anyhow::Result<ResetResult> {
        Ok(ResetResult::Consumed)
    }
}
fn request(account: &str, id: &str) -> RedeemReset {
    RedeemReset {
        provider_id: "fixture".into(),
        account_id: account.into(),
        operation_id: id.into(),
        expected_quota_revision: 1,
    }
}
async fn setup(db: &Database, allowed: Option<bool>) {
    let time = now();
    for account in ["account-a", "account-b"] {
        let q = SubjectSnapshot {
            provider_id: "fixture".into(),
            account_id: account.into(),
            verified_subject: Some("shared".into()),
            revision: 1,
            observed_at: time,
            observed_at_millis: None,
            fresh_until: time + 60,
            source: "adapter".into(),
            ordinary_usage_allowed: allowed,
            windows: vec![kanto_contracts::providers::quota::MeasuredWindow {
                window: kanto_contracts::providers::quota::Window {
                    id: "ordinary".into(),
                    label: "Fixture allowance".into(),
                    kind: kanto_contracts::providers::quota::WindowKind::Requests,
                    period: kanto_contracts::providers::quota::Period::Rolling { seconds: 60 },
                    used: Some(10.0),
                    limit: Some(10.0),
                    remaining: Some(0.0),
                    used_percent: Some(100.0),
                    reset_at: None,
                    breakdown: vec![],
                },
                unit: "requests".into(),
                semantics: "fixture ordinary".into(),
                model_ids: vec![],
                operation: Some("conversation".into()),
            }],
            benefits: Some(vec![ResetBenefit {
                id: "credit-one".into(),
                expires_at: Some(time + 100),
                affected_windows: vec!["ordinary".into()],
                available: true,
            }]),
            available_reset_count: Some(1),
        };
        crate::providers::usage_reporting::UsageReporting::new(db.clone())
            .record_quota("owner", &q)
            .await
            .unwrap();
    }
}
#[tokio::test]
async fn contention_shared_subject_consumes_once_and_lost_ack_is_not_replayed() {
    let db = database().await;
    setup(&db, Some(false)).await;
    let owner = ResetOwner::new(db.clone());
    let authority = DatabaseAuthority {
        database: db.clone(),
    };
    let bridge = Bridge {
        calls: AtomicUsize::new(0),
        result: ResetResult::Unknown,
    };
    let (a, b) = tokio::join!(
        owner.redeem(
            &bridge,
            &authority,
            "owner",
            request("account-a", "one"),
            None
        ),
        owner.redeem(
            &bridge,
            &authority,
            "owner",
            request("account-b", "two"),
            None
        )
    );
    assert_ne!(a.is_ok(), b.is_ok());
    assert_eq!(bridge.calls.load(Ordering::SeqCst), 1);
    let winning = if a.is_ok() {
        request("account-a", "one")
    } else {
        request("account-b", "two")
    };
    assert_eq!(
        owner
            .inspect("owner", &winning.operation_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        ResetState::CheckingOutcome
    );
    // Simulated owner restart/retry returns the persisted operation, never another consume.
    let restart = ResetOwner::new(db);
    restart
        .redeem(&bridge, &authority, "owner", winning.clone(), None)
        .await
        .unwrap();
    assert_eq!(bridge.calls.load(Ordering::SeqCst), 1);
    assert_eq!(
        restart
            .reconcile(&bridge, "owner", &winning)
            .await
            .unwrap()
            .state,
        ResetState::Confirmed
    );
    assert!(!restart.verify_recovery("owner", &winning).await.unwrap());
    assert_eq!(bridge.calls.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn recovery_requires_the_original_provider_subject() {
    let db = database().await;
    setup(&db, Some(false)).await;
    let owner = ResetOwner::new(db.clone());
    let request = request("account-a", "subject-reset");
    let bridge = Bridge {
        calls: AtomicUsize::new(0),
        result: ResetResult::Consumed,
    };
    let authority = DatabaseAuthority {
        database: db.clone(),
    };
    let confirmed = owner
        .redeem(&bridge, &authority, "owner", request.clone(), None)
        .await
        .unwrap();
    assert_eq!(confirmed.state, ResetState::Confirmed);
    let mut sample = usage_queries::quota(&db, "owner", "account-a")
        .await
        .unwrap()
        .unwrap();
    sample.revision = 2;
    sample.ordinary_usage_allowed = Some(true);
    sample.verified_subject = Some("different-identity".into());
    sqlx::query("update provider_account_scopes set revision=2 where account_id='account-a'")
        .execute(db.sqlite_pool().unwrap())
        .await
        .unwrap();
    crate::providers::usage_reporting::UsageReporting::new(db.clone())
        .record_quota("owner", &sample)
        .await
        .unwrap();
    assert!(!owner.verify_recovery("owner", &request).await.unwrap());
    assert_eq!(
        owner
            .inspect("owner", &request.operation_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        ResetState::Confirmed
    );
    assert!(
        crate::storage::db::queries::providers::delete_account(&db, "fixture", "account-a")
            .await
            .unwrap()
    );
    assert!(!owner.verify_recovery("owner", &request).await.unwrap());
    // The fixture's new observation follows the effect without waiting for a clock tick.
    sqlx::query(
        "update provider_reset_operations set effect_at=$1 where operation_id='subject-reset'",
    )
    .bind(sample.observed_at - 1)
    .execute(db.sqlite_pool().unwrap())
    .await
    .unwrap();
    sample.account_id = "account-b".into();
    sample.revision = 2;
    sample.verified_subject = Some("shared".into());
    sqlx::query("update provider_account_scopes set revision=2 where account_id='account-b'")
        .execute(db.sqlite_pool().unwrap())
        .await
        .unwrap();
    crate::providers::usage_reporting::UsageReporting::new(db)
        .record_quota("owner", &sample)
        .await
        .unwrap();
    assert_eq!(
        owner
            .inspect("owner", &request.operation_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        ResetState::RecoveryVerified
    );
    assert!(owner.verify_recovery("owner", &request).await.unwrap());
}

#[tokio::test]
async fn unknown_exhaustion_ordinary_capacity_and_manual_default_do_not_spend() {
    let db = database().await;
    setup(&db, None).await;
    let owner = ResetOwner::new(db.clone());
    let authority = DatabaseAuthority { database: db };
    let bridge = Bridge {
        calls: AtomicUsize::new(0),
        result: ResetResult::Consumed,
    };
    assert!(owner
        .redeem(
            &bridge,
            &authority,
            "owner",
            request("account-a", "unknown"),
            None
        )
        .await
        .is_err());
    let demand = AuthorizedDemand {
        work_id: "work".into(),
        policy: ResetPolicy::OnPoolExhaustion,
        ordinary_pool_capacity: OrdinaryCapacity::Available,
        pool_reset_authorized: true,
        cancelled: false,
    };
    assert!(owner
        .redeem(
            &bridge,
            &authority,
            "owner",
            request("account-a", "auto"),
            Some(&demand)
        )
        .await
        .is_err());
    assert_eq!(bridge.calls.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn unsupported_provider_is_denied_before_claim() {
    let db = database().await;
    setup(&db, Some(false)).await;
    let owner = ResetOwner::new(db.clone());
    let authority = DatabaseAuthority { database: db };
    assert!(owner
        .redeem(
            &UnsupportedResetBridge,
            &authority,
            "owner",
            request("account-a", "unsupported"),
            None
        )
        .await
        .is_err());
    assert!(owner
        .inspect("owner", "unsupported")
        .await
        .unwrap()
        .is_none());
}
#[tokio::test]
async fn revoked_caller_before_dispatch_is_not_consumed_and_never_posts() {
    let db = database().await;
    setup(&db, Some(false)).await;
    let owner = ResetOwner::new(db.clone());
    let bridge = Bridge {
        calls: AtomicUsize::new(0),
        result: ResetResult::Consumed,
    };
    assert!(owner
        .redeem(
            &bridge,
            &RevokedAuthority,
            "owner",
            request("account-a", "revoked"),
            None
        )
        .await
        .is_err());
    assert_eq!(
        owner
            .inspect("owner", "revoked")
            .await
            .unwrap()
            .unwrap()
            .state,
        ResetState::NotConsumed
    );
    assert_eq!(bridge.calls.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn unknown_outcome_keeps_its_identity_and_the_account_locked() {
    let db = database().await;
    setup(&db, Some(false)).await;
    let owner = ResetOwner::new(db.clone());
    let authority = DatabaseAuthority {
        database: db.clone(),
    };
    let bridge = Bridge {
        calls: AtomicUsize::new(0),
        result: ResetResult::Unknown,
    };
    let unknown = owner
        .redeem(
            &bridge,
            &authority,
            "owner",
            request("account-a", "unknown"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(unknown.state, ResetState::CheckingOutcome);
    // The same operation ID returns the stored record; another ID cannot start a second consume.
    assert_eq!(
        owner
            .redeem(
                &bridge,
                &authority,
                "owner",
                request("account-a", "unknown"),
                None
            )
            .await
            .unwrap()
            .state,
        ResetState::CheckingOutcome
    );
    assert!(owner
        .redeem(
            &bridge,
            &authority,
            "owner",
            request("account-b", "other"),
            None
        )
        .await
        .is_err());
    assert_eq!(bridge.calls.load(Ordering::SeqCst), 1);
}
#[tokio::test]
async fn authority_lost_at_the_writer_records_no_effect_and_sends_nothing() {
    let db = database().await;
    setup(&db, Some(false)).await;
    let owner = ResetOwner::new(db.clone());
    let bridge = Bridge {
        calls: AtomicUsize::new(0),
        result: ResetResult::Consumed,
    };
    let operation = owner
        .redeem(
            &bridge,
            &LostAtWriterAuthority,
            "owner",
            request("account-a", "lost"),
            None,
        )
        .await
        .unwrap();
    assert_eq!(operation.state, ResetState::NotConsumed);
    assert_eq!(bridge.calls.load(Ordering::SeqCst), 0);
    let effect_at: Option<i64> =
        sqlx::query_scalar("select effect_at from provider_reset_operations where operation_id=$1")
            .bind("lost")
            .fetch_one(db.sqlite_pool().expect("SQLite reset fixture"))
            .await
            .unwrap();
    assert_eq!(effect_at, None);
}
#[test]
fn support_names_only_the_installed_codex_bridge() {
    assert!(matches!(
        support("openai", "codex_signin"),
        ResetSupport::Supported { .. }
    ));
    assert!(matches!(
        support("other", ""),
        ResetSupport::Unavailable { evidence: None, .. }
    ));
}
/// A restart settles interrupted claims from local state: an unsent claim is marked "no reset
/// used", and a reset that may have reached the provider waits for Check outcome. Nothing is sent.
#[tokio::test]
async fn startup_settles_interrupted_resets_without_sending_anything() {
    let db = database().await;
    setup(&db, Some(false)).await;
    let owner = ResetOwner::new(db.clone());
    let authority = DatabaseAuthority {
        database: db.clone(),
    };
    let bridge = Bridge {
        calls: AtomicUsize::new(0),
        result: ResetResult::Unknown,
    };
    owner
        .redeem(
            &bridge,
            &authority,
            "owner",
            request("account-a", "sent"),
            None,
        )
        .await
        .unwrap();
    let pool = db.sqlite_pool().expect("SQLite reset fixture");
    // The daemon stopped while the provider request was in flight.
    sqlx::query(
        "update provider_reset_operations set state='dispatching' where operation_id='sent'",
    )
    .execute(pool)
    .await
    .unwrap();
    manual::recover(&db).await.unwrap();
    let state = |id: &'static str| {
        let owner = owner.clone();
        async move { owner.inspect("owner", id).await.unwrap().unwrap().state }
    };
    assert_eq!(state("sent").await, ResetState::CheckingOutcome);
    // The daemon stopped after claiming, before any request was sent.
    sqlx::query("update provider_reset_operations set state='claimed',effect_at=null where operation_id='sent'")
        .execute(pool)
        .await
        .unwrap();
    manual::recover(&db).await.unwrap();
    assert_eq!(state("sent").await, ResetState::NotConsumed);
    assert_eq!(bridge.calls.load(Ordering::SeqCst), 1);
}
