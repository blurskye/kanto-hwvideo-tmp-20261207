use super::*;
use crate::providers::accounts::observation::{quota_reporting_snapshot, Observation};
use crate::providers::usage_reporting::UsageReporting;
use kanto_contracts::providers::{payg, quota, usage::ProviderUsage};

async fn publish(
    db: &Database,
    provider: &str,
    account: &str,
    used: u32,
    reset: i64,
    seconds: u64,
    allowed: Option<bool>,
    now: i64,
) {
    let windows = if provider == "openai" {
        crate::providers::adapters::openai::codex_signin::quota::windows(&serde_json::json!({
            "rate_limit":{"allowed":allowed,"primary_window":{
                "used_percent":used,"limit_window_seconds":seconds,"reset_at":reset
            }}
        }))
    } else {
        crate::providers::adapters::claude::direct::quota::parse(&serde_json::json!({
            "five_hour":{"utilization":used,"resets_at":crate::providers::quota::reset_from_unix_seconds(reset)}
        })).unwrap().subscription.unwrap().windows
    };
    let (_, mut observation) = crate::providers::accounts::observation::account_observation(
        db, "owner", provider, account,
    )
    .await
    .unwrap();
    observation.cached_at = now;
    observation.usage = ProviderUsage {
        subscription_quota: quota::Status::Available(quota::Snapshot {
            plan: None,
            windows,
        }),
        payg: payg::Status::Unavailable,
    };
    crate::providers::accounts::scoped::publish_account_observation(
        db,
        "owner",
        provider,
        account,
        &observation,
    )
    .await
    .unwrap();
    let (revision, _) = crate::providers::accounts::observation::account_observation(
        db, "owner", provider, account,
    )
    .await
    .unwrap();
    let mut sample = quota_reporting_snapshot(provider, account, revision as u64, &observation);
    // The richer adapter reports permission explicitly; percentages alone never unblock.
    sample.ordinary_usage_allowed = allowed;
    UsageReporting::new(db.clone())
        .record_quota("owner", &sample)
        .await
        .unwrap();
    synchronize_usage_quota(db, "owner", provider, account, now)
        .await
        .unwrap();
}

async fn pool(db: &Fixture, provider: &str, strategy: RoutingStrategy) -> AcceptedSelection {
    let mut configuration = draft("observed-ranking");
    configuration.strategy = strategy;
    for (i, account) in ["rank-a", "rank-b"].into_iter().enumerate() {
        seed_account(
            db,
            "owner",
            provider,
            account,
            model("gpt-6", ModelProtocol::OpenAiResponses),
        )
        .await;
        configuration.members[i].provider_id = provider.into();
        configuration.members[i].account_id = account.into();
        configuration.members[i].priority = 0;
        let target = &mut configuration.aliases[0].targets[i];
        target.provider_id = provider.into();
        target.account_id = account.into();
        target.model_id = "gpt-6".into();
        target.protocol = ModelProtocol::OpenAiResponses;
    }
    let pool = save(
        &db.owner,
        SavePool {
            pool_id: None,
            expected_revision: 0,
            draft: configuration,
        },
    )
    .await
    .unwrap();
    admit_selection(
        db,
        "owner",
        selection(&pool),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn a_post_reset_attempt_preserves_the_last_reading_until_success() {
    use crate::storage::db::queries::providers::usage_reporting as usage_queries;
    let db = fixture().await;
    let _accepted = pool(&db, "openai", RoutingStrategy::QuotaAware).await;
    let now = crate::providers::usage_reporting::now();
    let (revision, mut observation) = crate::providers::accounts::observation::account_observation(
        &db, "owner", "openai", "rank-a",
    )
    .await
    .unwrap();
    observation.cached_at = now - 1;
    observation.usage.subscription_quota = quota::Status::Available(quota::Snapshot {
        plan: None,
        windows: crate::providers::adapters::openai::codex_signin::quota::windows(
            &serde_json::json!({"rate_limit":{"primary_window":{"used_percent":90,"limit_window_seconds":18000,"reset_at":now}}}),
        ),
    });
    let previous = quota_reporting_snapshot("openai", "rank-a", revision as u64, &observation);
    let reporting = UsageReporting::new(db.clone());
    reporting
        .record_passive_quota("owner", &previous)
        .await
        .unwrap();

    assert!(usage_queries::record_refresh_attempt(
        &db, "owner", "openai", "rank-a", revision, now, now,
    )
    .await
    .unwrap());
    assert!(!usage_queries::record_refresh_attempt(
        &db,
        "owner",
        "openai",
        "rank-a",
        revision,
        now + 1,
        now,
    )
    .await
    .unwrap());
    assert_eq!(
        usage_queries::quota_for_routing(&db, "owner", "rank-a")
            .await
            .unwrap()
            .1,
        Some(previous.clone())
    );

    let fresh = quota::SubjectSnapshot {
        observed_at: now,
        fresh_until: now + 60,
        ..previous
    };
    reporting
        .record_passive_quota("owner", &fresh)
        .await
        .unwrap();
    assert_eq!(
        usage_queries::quota_for_routing(&db, "owner", "rank-a")
            .await
            .unwrap()
            .1,
        Some(fresh)
    );
}

fn demand() -> CapabilityRequirements {
    CapabilityRequirements {
        input_tokens: 100,
        ..Default::default()
    }
}

async fn complete(
    db: &Database,
    accepted: &AcceptedSelection,
    reserved: &ReservedOperation,
    now: i64,
) {
    begin_dispatch(db, accepted, reserved, "run").await.unwrap();
    settle_operation(
        db,
        accepted,
        reserved,
        AttemptOutcome::Completed {
            reported_tokens: Some(100),
        },
        now,
    )
    .await
    .unwrap();
}

#[tokio::test]
async fn observed_quota_and_reset_rank_new_chats_but_existing_chats_keep_credentials() {
    for provider in ["openai", "claude"] {
        for strategy in [
            RoutingStrategy::QuotaAware,
            RoutingStrategy::SoonestReset,
            RoutingStrategy::RoundRobin,
            RoutingStrategy::Weighted,
        ] {
            let db = fixture().await;
            let accepted = pool(&db, provider, strategy).await;
            let now = crate::providers::usage_reporting::now();
            publish(
                &db,
                provider,
                "rank-a",
                90,
                now + 200,
                18_000,
                Some(true),
                now,
            )
            .await;
            publish(
                &db,
                provider,
                "rank-b",
                10,
                now + 100,
                18_000,
                Some(true),
                now,
            )
            .await;
            let first = reserve_operation(
                &db,
                &accepted,
                "run",
                "turn-one",
                &demand(),
                &portable(),
                now,
            )
            .await
            .unwrap();
            if matches!(
                strategy,
                RoutingStrategy::QuotaAware | RoutingStrategy::SoonestReset
            ) {
                assert_eq!(first.route.account_id, "rank-b", "{provider} {strategy:?}");
            }
            complete(&db, &accepted, &first, now + 1).await;
            let other = if first.route.account_id == "rank-a" {
                "rank-b"
            } else {
                "rank-a"
            };
            publish(
                &db,
                provider,
                other,
                0,
                now + 20,
                18_000,
                Some(true),
                now + 2,
            )
            .await;
            let preferred = queries::chat_route(&db, "owner", 1).await.unwrap();
            assert_eq!(preferred, Some(first.route.exact()));
            assert!(queries::chat_route(&db, "other", 1)
                .await
                .unwrap()
                .is_none());
            assert!(queries::chat_route(&db, "owner", 2)
                .await
                .unwrap()
                .is_none());
            let continuity = Continuity::Portable { preferred };
            let second = reserve_operation(
                &db,
                &accepted,
                "run",
                "turn-two",
                &demand(),
                &continuity,
                now + 3,
            )
            .await
            .unwrap();
            assert_eq!(second.route.exact(), first.route.exact());
            assert!(second.route.continuity_preserved);
            complete(&db, &accepted, &second, now + 4).await;
            publish(
                &db,
                provider,
                &first.route.account_id,
                100,
                now + 200,
                18_000,
                Some(false),
                now + 5,
            )
            .await;
            let third = reserve_operation(
                &db,
                &accepted,
                "run",
                "turn-three",
                &demand(),
                &continuity,
                now + 6,
            )
            .await
            .unwrap();
            assert_eq!(third.route.account_id, other);
            assert!(!third.route.continuity_preserved);
            complete(&db, &accepted, &third, now + 7).await;
            assert_eq!(
                queries::chat_route(&db, "owner", 1).await.unwrap(),
                Some(third.route.exact())
            );
        }
    }
}

#[tokio::test]
async fn missing_stale_and_incomparable_observations_never_refuse_work() {
    for strategy in [RoutingStrategy::QuotaAware, RoutingStrategy::SoonestReset] {
        let db = fixture().await;
        let accepted = pool(&db, "openai", strategy).await;
        let now = crate::providers::usage_reporting::now();
        publish(&db, "openai", "rank-b", 80, now + 100, 18_000, None, now).await;
        let ranked = reserve_operation(&db, &accepted, "run", "known", &demand(), &portable(), now)
            .await
            .unwrap();
        assert_eq!(
            ranked.route.account_id, "rank-b",
            "reported facts precede missing facts"
        );
        complete(&db, &accepted, &ranked, now + 1).await;
        publish(&db, "openai", "rank-a", 0, now + 20, 604_800, None, now + 2).await;
        let mut ordered = accepted.clone();
        ordered.pool.as_mut().unwrap().configuration.strategy = RoutingStrategy::Ordered;
        let mut tx = db.transaction().await.unwrap();
        let routes = routing::candidates(&mut tx, &accepted, &demand(), &portable(), now + 3)
            .await
            .unwrap();
        assert!(routes.iter().all(|c| c.view.reasons.is_empty()));
        let normal =
            routing::choose(routes.clone(), &ordered, &portable(), "normal", 0, 0).unwrap();
        let mixed = routing::choose(routes, &accepted, &portable(), "mixed", 0, 0).unwrap();
        assert_eq!(
            mixed.exact(),
            normal.exact(),
            "different windows keep normal order"
        );
        let stale = routing::candidates(&mut tx, &accepted, &demand(), &portable(), now + 70)
            .await
            .unwrap();
        assert!(stale.iter().all(|c| c.view.reasons.is_empty()));
        assert_eq!(
            routing::choose(stale, &accepted, &portable(), "stale", 0, 0)
                .unwrap()
                .exact(),
            normal.exact()
        );
    }
}

#[tokio::test]
async fn ordinary_account_discovery_publishes_ranks_without_a_reset_snapshot() {
    let db = fixture().await;
    let accepted = pool(&db, "openai", RoutingStrategy::QuotaAware).await;
    let now = crate::providers::usage_reporting::now();
    let (_, mut observation): (_, Observation) =
        crate::providers::accounts::observation::account_observation(
            &db, "owner", "openai", "rank-b",
        )
        .await
        .unwrap();
    observation.cached_at = now;
    observation.usage.subscription_quota = quota::Status::Available(quota::Snapshot {
        plan: None,
        windows: crate::providers::adapters::openai::codex_signin::quota::windows(
            &serde_json::json!({"rate_limit":{"primary_window":{"used_percent":25,"limit_window_seconds":18000,"reset_at":now+100}}}),
        ),
    });
    crate::providers::accounts::scoped::publish_account_observation(
        &db,
        "owner",
        "openai",
        "rank-b",
        &observation,
    )
    .await
    .unwrap();
    synchronize_usage_quota(&db, "owner", "openai", "rank-b", now)
        .await
        .unwrap();
    let reserved = reserve_operation(
        &db,
        &accepted,
        "run",
        "ordinary",
        &demand(),
        &portable(),
        now,
    )
    .await
    .unwrap();
    assert_eq!(reserved.route.account_id, "rank-b");
}
