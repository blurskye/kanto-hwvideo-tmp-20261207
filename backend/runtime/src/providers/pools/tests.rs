use super::*;
mod quota;
use crate::storage::db::queries::providers::pools::tests::{
    cancel, fixture, lose_account, model, replace_model, seed_account, Fixture,
};
use kanto_contracts::providers::{catalog::CapabilityStatus, ThinkingVariant};

fn draft(slug: &str) -> PoolDraft {
    PoolDraft {
        slug: slug.into(),
        label: "Cross-provider pool".into(),
        strategy: RoutingStrategy::Ordered,
        members: vec![
            PoolMember {
                provider_id: "openai".into(),
                account_id: "a".into(),
                enabled: true,
                priority: 0,
                weight: 1,
            },
            PoolMember {
                provider_id: "claude".into(),
                account_id: "b".into(),
                enabled: true,
                priority: 1,
                weight: 1,
            },
        ],
        aliases: vec![AliasDraft {
            id: None,
            slug: "gpt-6".into(),
            label: "Explicit alias".into(),
            declared_identity: "gpt-6 revision-1 (user-declared)".into(),
            requirements: CapabilityRequirements::default(),
            targets: vec![
                TargetDraft {
                    id: None,
                    provider_id: "openai".into(),
                    account_id: "a".into(),
                    model_id: "gpt-6".into(),
                    protocol: ModelProtocol::OpenAiResponses,
                    enabled: true,
                    priority: None,
                    weight: None,
                },
                TargetDraft {
                    id: None,
                    provider_id: "claude".into(),
                    account_id: "b".into(),
                    model_id: "anthropic/gpt-6-256k".into(),
                    protocol: ModelProtocol::AnthropicMessages,
                    enabled: true,
                    priority: None,
                    weight: None,
                },
            ],
        }],
        ..Default::default()
    }
}
fn selection(pool: &PoolView) -> ModelSelection {
    ModelSelection::PoolAlias {
        pool_id: pool.id.clone(),
        alias_id: pool.configuration.aliases[0].id.clone().unwrap(),
        revision: pool.revision,
    }
}
fn portable() -> Continuity {
    Continuity::Portable { preferred: None }
}
fn required() -> CapabilityRequirements {
    CapabilityRequirements {
        input_tokens: 100,
        output_tokens: 100,
        ..Default::default()
    }
}
async fn create(db: &Fixture, slug: &str) -> PoolView {
    save(
        &db.owner,
        SavePool {
            pool_id: None,
            expected_revision: 0,
            draft: draft(slug),
        },
    )
    .await
    .unwrap()
}

#[tokio::test]
async fn direct_conversation_allows_unknown_tools_but_not_explicit_denial() {
    let db = fixture().await;
    for metadata in [
        serde_json::json!({}),
        serde_json::json!({"tool_call":false}),
        serde_json::json!({"models_dev":{"tool_call":false}}),
    ] {
        let mut unknown = model("gpt-6", ModelProtocol::OpenAiResponses);
        // A separate forced-choice claim must not override an explicit denial.
        unknown.supports_forced_tool_choice = metadata != serde_json::json!({});
        unknown.metadata = metadata.clone();
        replace_model(&db, "a", unknown).await;
        let view = preflight(
            &db,
            "owner",
            PreflightPool {
                selection: ModelSelection::Direct {
                    provider_id: "openai".into(),
                    account_id: "a".into(),
                    model_id: "gpt-6".into(),
                    protocol: ModelProtocol::OpenAiResponses,
                },
                requirements: CapabilityRequirements {
                    tools: true,
                    ..Default::default()
                },
            },
        )
        .await
        .unwrap();
        if metadata == serde_json::json!({}) {
            assert!(view.routes[0].reasons.is_empty());
        } else {
            assert!(view.routes[0]
                .reasons
                .contains(&RouteUnavailable::ToolsUnsupported));
        }
    }
}

#[tokio::test]
async fn pool_concurrency_is_transient_but_lifetime_limits_take_precedence() {
    for limit in [0, 1, 2] {
        let db = fixture().await;
        let mut configuration = draft("single-slot");
        configuration.limits.physical_attempts = (limit == 1).then_some(1);
        configuration.limits.reserved_tokens = (limit == 2).then_some(200);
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
        let selected = admit_selection(
            &db,
            "owner",
            selection(&pool),
            EngineRouting::NativePerOperation,
        )
        .await
        .unwrap();
        let first = reserve_operation(
            &db,
            &selected,
            "run",
            "first",
            &required(),
            &portable(),
            100,
        )
        .await
        .unwrap();
        begin_dispatch(&db, &selected, &first, "run").await.unwrap();
        let error = reserve_operation(
            &db,
            &selected,
            "run",
            "second",
            &required(),
            &portable(),
            100,
        )
        .await
        .err()
        .expect("the occupied pool refuses another reservation");
        assert!(
            match error.downcast_ref::<Failure>() {
                Some(Failure::PoolBusy) => limit == 0,
                Some(Failure::Unavailable(RouteUnavailable::PoolLimit)) => limit != 0,
                _ => false,
            },
            "{error}"
        );
        settle_operation(
            &db,
            &selected,
            &first,
            AttemptOutcome::Completed {
                reported_tokens: Some(200),
            },
            101,
        )
        .await
        .unwrap();
        let second = reserve_operation(
            &db,
            &selected,
            "run",
            "second",
            &required(),
            &portable(),
            102,
        )
        .await;
        if limit == 0 {
            let second = second.unwrap();
            settle_operation(&db, &selected, &second, AttemptOutcome::NotSent, 103)
                .await
                .unwrap();
        } else {
            assert!(matches!(
                second
                    .err()
                    .expect("the lifetime limit remains exhausted")
                    .downcast_ref::<Failure>(),
                Some(Failure::Unavailable(RouteUnavailable::PoolLimit))
            ));
        }
    }
}

#[tokio::test]
async fn explicit_aliases_cross_providers_but_exact_direct_pins_never_substitute() {
    let db = fixture().await;
    let pool = create(&db, "cross").await;
    let preflight = preflight(
        &db,
        "owner",
        PreflightPool {
            selection: selection(&pool),
            requirements: required(),
        },
    )
    .await
    .unwrap();
    assert_eq!(preflight.routes.len(), 2);
    assert!(preflight.routes.iter().all(|r| r.reasons.is_empty()));
    assert_eq!(preflight.routes[1].model_id, "anthropic/gpt-6-256k");
    let direct = ModelSelection::Direct {
        provider_id: "openai".into(),
        account_id: "a".into(),
        model_id: "gpt-6-256k".into(),
        protocol: ModelProtocol::OpenAiResponses,
    };
    assert!(
        admit_selection(&db, "owner", direct, EngineRouting::NativePerOperation)
            .await
            .is_err(),
        "similar names do not establish exact access"
    );
    let selected = admit_selection(
        &db,
        "owner",
        selection(&pool),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let first = reserve_operation(
        &db,
        &selected,
        "run",
        "logical",
        &required(),
        &portable(),
        100,
    )
    .await
    .unwrap();
    assert_eq!(first.route.provider_id, "openai");
    begin_dispatch(&db, &selected, &first, "run").await.unwrap();
    assert!(settle_operation(
        &db,
        &selected,
        &first,
        AttemptOutcome::ConfirmedRejected {
            safe_to_retry: true,
            failure_domain: FailureDomain::Account(first.route.account_id.clone())
        },
        101
    )
    .await
    .unwrap());
    let alternate = reserve_operation(
        &db,
        &selected,
        "run",
        "logical",
        &required(),
        &portable(),
        102,
    )
    .await
    .unwrap();
    assert_eq!(alternate.route.provider_id, "claude");
    assert_eq!(alternate.ordinal, 1);
    assert_eq!(alternate.route.pool_revision, Some(pool.revision));
    let direct = admit_selection(
        &db,
        "owner",
        ModelSelection::Direct {
            provider_id: "openai".into(),
            account_id: "a".into(),
            model_id: "gpt-6".into(),
            protocol: ModelProtocol::OpenAiResponses,
        },
        EngineRouting::ExactOnly,
    )
    .await
    .unwrap();
    let pinned = reserve_operation(&db, &direct, "run", "direct", &required(), &portable(), 103)
        .await
        .unwrap();
    settle_operation(&db, &direct, &pinned, AttemptOutcome::NotSent, 104)
        .await
        .unwrap();
    assert!(
        reserve_operation(&db, &direct, "run", "direct", &required(), &portable(), 105)
            .await
            .is_err(),
        "direct pin cannot authorize a pool alternate"
    );
}
#[tokio::test]
async fn ownership_cas_retirement_and_stable_alias_ids() {
    let db = fixture().await;
    let mut foreign = draft("foreign");
    foreign.members[0].account_id = "foreign".into();
    foreign.aliases[0].targets[0].account_id = "foreign".into();
    assert!(save(
        &db.owner,
        SavePool {
            pool_id: None,
            expected_revision: 0,
            draft: foreign
        }
    )
    .await
    .is_err());
    let p = create(&db, "cross").await;
    assert!(load(&db, "other", &p.id).await.is_err());
    assert!(list(&db, "disabled", ListPools::default()).await.is_err());
    let mut renamed = p.configuration.clone();
    renamed.slug = "renamed".into();
    renamed.aliases[0].slug = "renamed-alias".into();
    let update = SavePool {
        pool_id: Some(p.id.clone()),
        expected_revision: p.revision,
        draft: renamed,
    };
    let new = save(&db.owner, update.clone()).await.unwrap();
    assert_eq!(
        new.configuration.aliases[0].id,
        p.configuration.aliases[0].id
    );
    assert!(save(&db.owner, update).await.is_err());
    let copy = duplicate(
        &db.owner,
        DuplicatePool {
            source: PoolRevision {
                pool_id: new.id.clone(),
                expected_revision: new.revision,
            },
            slug: "copy".into(),
            label: "Copy".into(),
        },
    )
    .await
    .unwrap();
    assert!(copy.configuration.paused);
    assert_ne!(
        copy.configuration.aliases[0].id,
        new.configuration.aliases[0].id
    );
    let retired = retire(
        &db.owner,
        PoolRevision {
            pool_id: new.id.clone(),
            expected_revision: new.revision,
        },
    )
    .await
    .unwrap();
    assert!(retired.retired);
    assert!(admit_selection(
        &db,
        "owner",
        selection(&retired),
        EngineRouting::NativePerOperation
    )
    .await
    .is_err());
}
#[tokio::test]
async fn context_tools_and_reasoning_are_not_dropped_to_make_a_route_eligible() {
    let db = fixture().await;
    let p = create(&db, "cross").await;
    let excessive = CapabilityRequirements {
        input_tokens: 4097,
        tools: true,
        reasoning: Some(ThinkingVariant::High),
        ..required()
    };
    let view = preflight(
        &db,
        "owner",
        PreflightPool {
            selection: selection(&p),
            requirements: excessive,
        },
    )
    .await
    .unwrap();
    assert!(view
        .routes
        .iter()
        .all(|r| r.reasons.contains(&RouteUnavailable::ContextTooSmall)
            && r.reasons.contains(&RouteUnavailable::ReasoningUnsupported)));
    let mut unknown = model("gpt-6", ModelProtocol::OpenAiResponses);
    unknown.supports_forced_tool_choice = false;
    unknown.metadata = serde_json::json!({});
    unknown.capabilities.context_window = CapabilityStatus::Unavailable;
    replace_model(&db, "a", unknown).await;
    let view = preflight(
        &db,
        "owner",
        PreflightPool {
            selection: selection(&p),
            requirements: CapabilityRequirements {
                tools: true,
                ..required()
            },
        },
    )
    .await
    .unwrap();
    assert!(!view.routes[0]
        .reasons
        .contains(&RouteUnavailable::ContextUnknown));
    assert!(view.routes[0]
        .reasons
        .contains(&RouteUnavailable::ToolsUnknown));
    assert_eq!(
        view.capabilities.context_window,
        CapabilityStatus::Unavailable,
        "intersection is not the largest target ceiling"
    );
}
#[tokio::test]
async fn concurrent_memberships_share_capacity_not_per_pool_counters() {
    let db = fixture().await;
    let p1 = create(&db, "one").await;
    let p2 = create(&db, "two").await;
    let a1 = admit_selection(
        &db,
        "owner",
        selection(&p1),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let a2 = admit_selection(
        &db,
        "owner",
        selection(&p2),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let requirements = required();
    let continuity = portable();
    let (r1, r2) = tokio::join!(
        reserve_operation(&db, &a1, "run", "one", &requirements, &continuity, 100),
        reserve_operation(&db, &a2, "run", "two", &requirements, &continuity, 100)
    );
    let r1 = r1.unwrap();
    let r2 = r2.unwrap();
    assert_ne!(r1.route.account_id, r2.route.account_id);
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        queries::pressure(&mut tx, Some("a"), None, None)
            .await
            .unwrap()
            .active,
        1
    );
    assert_eq!(
        queries::pressure(&mut tx, Some("b"), None, None)
            .await
            .unwrap()
            .active,
        1
    );
}
pub(crate) async fn seed_capacity(
    database: &Database,
    account: &str,
    mut facts: CapacityFacts,
    subject: Option<&VerifiedQuotaSubject>,
    expected_revision: i64,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    facts.key = if let Some(subject) = subject {
        let key = subject.key()?;
        assert!(queries::bind_subject(&mut tx, account, &key).await?);
        key
    } else {
        format!("account:{account}")
    };
    facts.revision = expected_revision + 1;
    assert!(queries::publish_capacity(&mut tx, &facts, expected_revision).await?);
    tx.commit().await
}

fn facts() -> CapacityFacts {
    CapacityFacts {
        key: String::new(),
        revision: 0,
        max_concurrent: 1,
        quota_blocked: Some(false),
        quota_observed_at: None,
        comparison_group: Some("verified-native-window".into()),
        remaining_ppm: Some(500_000),
        next_reset_at: Some(120),
        recovery_at: None,
        quota_account: None,
        quota_revision: None,
        cooldown_until: None,
        observed_at: 100.0,
        valid_until: 110,
    }
}
#[tokio::test]
async fn verified_subject_capacity_is_shared_across_distinct_imported_accounts() {
    let db = fixture().await;
    seed_account(
        &db,
        "owner",
        "openai",
        "a2",
        model("gpt-6", ModelProtocol::OpenAiResponses),
    )
    .await;
    let subject = VerifiedQuotaSubject {
        issuer: "verified-upstream".into(),
        identity: "verified-allowance".into(),
    };
    seed_capacity(&db, "a", facts(), Some(&subject), 0)
        .await
        .unwrap();
    seed_capacity(&db, "a2", facts(), Some(&subject), 1)
        .await
        .unwrap();
    seed_capacity(&db, "b", facts(), Some(&subject), 2)
        .await
        .unwrap();
    let a = admit_selection(
        &db,
        "owner",
        ModelSelection::Direct {
            provider_id: "openai".into(),
            account_id: "a".into(),
            model_id: "gpt-6".into(),
            protocol: ModelProtocol::OpenAiResponses,
        },
        EngineRouting::ExactOnly,
    )
    .await
    .unwrap();
    let a2 = admit_selection(
        &db,
        "owner",
        ModelSelection::Direct {
            provider_id: "openai".into(),
            account_id: "a2".into(),
            model_id: "gpt-6".into(),
            protocol: ModelProtocol::OpenAiResponses,
        },
        EngineRouting::ExactOnly,
    )
    .await
    .unwrap();
    reserve_operation(&db, &a, "run", "one", &required(), &portable(), 100)
        .await
        .unwrap();
    assert!(
        reserve_operation(&db, &a2, "run", "two", &required(), &portable(), 100)
            .await
            .is_err()
    );
    let b = admit_selection(
        &db,
        "owner",
        ModelSelection::Direct {
            provider_id: "claude".into(),
            account_id: "b".into(),
            model_id: "anthropic/gpt-6-256k".into(),
            protocol: ModelProtocol::AnthropicMessages,
        },
        EngineRouting::ExactOnly,
    )
    .await
    .unwrap();
    assert!(
        reserve_operation(&db, &b, "run", "three", &required(), &portable(), 100)
            .await
            .is_err(),
        "shared verified subject pressure blocks dispatch across provider labels too"
    );
}
#[tokio::test]
async fn partial_and_ambiguous_outcomes_release_capacity_and_forbid_retry() {
    for partial in [false, true] {
        let db = fixture().await;
        let p = create(&db, "cross").await;
        let a = admit_selection(
            &db,
            "owner",
            selection(&p),
            EngineRouting::NativePerOperation,
        )
        .await
        .unwrap();
        let r = reserve_operation(&db, &a, "run", "logical", &required(), &portable(), 100)
            .await
            .unwrap();
        begin_dispatch(&db, &a, &r, "run").await.unwrap();
        settle_operation(
            &db,
            &a,
            &r,
            if partial {
                AttemptOutcome::PartialResponse
            } else {
                AttemptOutcome::Unknown
            },
            101,
        )
        .await
        .unwrap();
        assert!(
            reserve_operation(&db, &a, "run", "logical", &required(), &portable(), 102)
                .await
                .is_err()
        );
        let mut tx = db.transaction().await.unwrap();
        assert_eq!(
            queries::pressure(&mut tx, Some("a"), None, None)
                .await
                .unwrap()
                .active,
            0
        );
    }
}
#[tokio::test]
async fn unchanged_observation_keeps_binding_but_identity_change_revokes_it() {
    let db = fixture().await;
    let p = create(&db, "refresh").await;
    let accepted = admit_selection(
        &db,
        "owner",
        selection(&p),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let reservation = reserve_operation(
        &db,
        &accepted,
        "run",
        "refresh-logical",
        &required(),
        &portable(),
        100,
    )
    .await
    .unwrap();
    let account = &reservation.route.account_id;
    let (revision, _, payload) =
        crate::storage::db::queries::providers::publication_payload(&db, "owner", account)
            .await
            .unwrap()
            .unwrap();
    crate::storage::db::queries::providers::publish_account_observation(
        &db,
        "owner",
        account,
        &payload.unwrap(),
        revision,
        false,
    )
    .await
    .unwrap();
    let mut tx = db.transaction().await.unwrap();
    routing::validate_binding(&mut tx, "owner", &reservation.route)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    crate::storage::db::queries::providers::advance_account_epoch(&db, "owner", account)
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(
        routing::validate_binding(&mut tx, "owner", &reservation.route)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn refreshed_model_keeps_its_route_but_lost_account_cannot_retarget() {
    let db = fixture().await;
    let p = create(&db, "cross").await;
    let a = admit_selection(
        &db,
        "owner",
        selection(&p),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let continuity = Continuity::Opaque(ExactRoute {
        provider_id: "openai".into(),
        account_id: "a".into(),
        model_id: "gpt-6".into(),
        protocol: ModelProtocol::OpenAiResponses,
    });
    replace_model(&db, "a", model("different", ModelProtocol::OpenAiResponses)).await;
    replace_model(&db, "a", model("gpt-6", ModelProtocol::OpenAiResponses)).await;
    // A catalog refresh that still lists the model keeps the run on its route.
    reserve_operation(&db, &a, "run", "logical", &required(), &continuity, 100)
        .await
        .unwrap();
    lose_account(&db, "a").await;
    assert!(
        reserve_operation(&db, &a, "run", "logical2", &required(), &continuity, 101)
            .await
            .is_err()
    );
    assert!(
        admit_selection(&db, "owner", selection(&p), EngineRouting::ExactOnly)
            .await
            .is_err()
    );
}
#[tokio::test]
async fn cancellation_before_dispatch_and_stale_exhaustion_fail_closed() {
    let db = fixture().await;
    let p = create(&db, "cross").await;
    let a = admit_selection(
        &db,
        "owner",
        selection(&p),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let r = reserve_operation(&db, &a, "run", "logical", &required(), &portable(), 100)
        .await
        .unwrap();
    cancel(&db).await;
    assert!(begin_dispatch(&db, &a, &r, "run").await.is_err());
    let db = fixture().await;
    let p = create(&db, "cross").await;
    let mut exhausted = facts();
    exhausted.quota_blocked = Some(true);
    exhausted.remaining_ppm = Some(0);
    seed_capacity(&db, "a", exhausted, None, 0).await.unwrap();
    let view = preflight(
        &db,
        "owner",
        PreflightPool {
            selection: selection(&p),
            requirements: required(),
        },
    )
    .await
    .unwrap();
    assert!(
        view.routes[0]
            .reasons
            .contains(&RouteUnavailable::QuotaExhausted),
        "elapsed reset does not prove recovery"
    );
}
#[tokio::test]
async fn all_routes_exhausted_returns_the_soonest_known_reset() {
    use kanto_contracts::runs::RunStop;
    let db = fixture().await;
    let pool = create(&db, "exhausted").await;
    let selected = admit_selection(
        &db,
        "owner",
        selection(&pool),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    for (account, reset) in [("a", 130), ("b", 120)] {
        let mut exhausted = facts();
        exhausted.quota_blocked = Some(true);
        exhausted.next_reset_at = Some(reset);
        exhausted.recovery_at = Some(reset);
        seed_capacity(&db, account, exhausted, None, 0)
            .await
            .unwrap();
    }
    let error = reserve_operation(
        &db,
        &selected,
        "run",
        "logical",
        &required(),
        &portable(),
        100,
    )
    .await
    .err()
    .unwrap();
    assert_eq!(
        error.downcast_ref::<RunStop>(),
        Some(&RunStop::UsageLimit {
            provider: "claude".into(),
            account_id: "b".into(),
            account_label: "b".into(),
            model: "anthropic/gpt-6-256k".into(),
            resets_at: Some(120),
        })
    );
}

#[tokio::test]
async fn missing_quota_ranking_preserves_normal_pool_order() {
    let db = fixture().await;
    let mut draft = draft("rank");
    draft.members[1].priority = 0;
    let p = save(
        &db.owner,
        SavePool {
            pool_id: None,
            expected_revision: 0,
            draft,
        },
    )
    .await
    .unwrap();
    let a = admit_selection(
        &db,
        "owner",
        selection(&p),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let mut tx = db.transaction().await.unwrap();
    let routes = routing::candidates(&mut tx, &a, &required(), &portable(), 100)
        .await
        .unwrap();
    let normal = routing::choose(routes.clone(), &a, &portable(), "logical", 0, 0).unwrap();
    for strategy in [RoutingStrategy::QuotaAware, RoutingStrategy::SoonestReset] {
        let mut a = a.clone();
        a.pool.as_mut().unwrap().configuration.strategy = strategy;
        let selected = routing::choose(routes.clone(), &a, &portable(), "logical", 0, 0).unwrap();
        assert_eq!(
            selected.exact(),
            normal.exact(),
            "missing facts preserve normal order"
        );
        assert!(routes.iter().all(|r| r.view.reasons.is_empty()));
    }
}
#[tokio::test]
async fn weighted_and_round_robin_use_one_deterministic_decision() {
    let db = fixture().await;
    let mut draft = draft("strategies");
    draft.members[1].priority = 0;
    let p = save(
        &db.owner,
        SavePool {
            pool_id: None,
            expected_revision: 0,
            draft,
        },
    )
    .await
    .unwrap();
    let mut a = admit_selection(
        &db,
        "owner",
        selection(&p),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let mut tx = db.transaction().await.unwrap();
    let mut routes = routing::candidates(&mut tx, &a, &required(), &portable(), 100)
        .await
        .unwrap();
    a.pool.as_mut().unwrap().configuration.strategy = RoutingStrategy::Weighted;
    routes[0].weight = 1;
    routes[1].weight = 10;
    let first = routing::choose(routes.clone(), &a, &portable(), "logical", 0, 0).unwrap();
    assert!(
        first.exact()
            == routing::choose(routes.clone(), &a, &portable(), "logical", 0, 0)
                .unwrap()
                .exact()
    );
    a.pool.as_mut().unwrap().configuration.strategy = RoutingStrategy::RoundRobin;
    let first = routing::choose(routes.clone(), &a, &portable(), "logical", 0, 0).unwrap();
    let next = routing::choose(routes.clone(), &a, &portable(), "logical", 0, 1).unwrap();
    assert_ne!(first.account_id, next.account_id);
}
#[tokio::test]
async fn gateway_failure_scope_does_not_drain_its_other_credentials() {
    let db = fixture().await;
    seed_account(
        &db,
        "owner",
        "openai",
        "a2",
        model("gpt-6", ModelProtocol::OpenAiResponses),
    )
    .await;
    let mut draft = draft("gateway");
    draft.members.push(PoolMember {
        provider_id: "openai".into(),
        account_id: "a2".into(),
        enabled: true,
        priority: 0,
        weight: 1,
    });
    draft.aliases[0].targets.push(TargetDraft {
        id: None,
        provider_id: "openai".into(),
        account_id: "a2".into(),
        model_id: "gpt-6".into(),
        protocol: ModelProtocol::OpenAiResponses,
        enabled: true,
        priority: None,
        weight: None,
    });
    let p = save(
        &db.owner,
        SavePool {
            pool_id: None,
            expected_revision: 0,
            draft,
        },
    )
    .await
    .unwrap();
    let a = admit_selection(
        &db,
        "owner",
        selection(&p),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let r = reserve_operation(&db, &a, "run", "logical", &required(), &portable(), 100)
        .await
        .unwrap();
    begin_dispatch(&db, &a, &r, "run").await.unwrap();
    settle_operation(
        &db,
        &a,
        &r,
        AttemptOutcome::ConfirmedRejected {
            safe_to_retry: true,
            failure_domain: FailureDomain::Provider("openai".into()),
        },
        101,
    )
    .await
    .unwrap();
    let next = reserve_operation(&db, &a, "run", "logical", &required(), &portable(), 102)
        .await
        .unwrap();
    assert_eq!(next.route.provider_id, "claude");
}
#[tokio::test]
async fn quota_revision_aba_rejects_dispatch_and_admitted_snapshot_is_backend_only() {
    let db = fixture().await;
    let p = create(&db, "cross").await;
    seed_capacity(&db, "a", facts(), None, 0).await.unwrap();
    let a = admit_selection(
        &db,
        "owner",
        selection(&p),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let restored: AcceptedSelection =
        serde_json::from_slice(&serde_json::to_vec(&a).unwrap()).unwrap();
    let r = reserve_operation(
        &db,
        &restored,
        "run",
        "logical",
        &required(),
        &portable(),
        100,
    )
    .await
    .unwrap();
    seed_capacity(&db, "a", facts(), None, 1).await.unwrap();
    assert!(begin_dispatch(&db, &restored, &r, "run").await.is_err());
}
#[tokio::test]
async fn media_owner_sends_only_while_its_operation_is_open() {
    use crate::storage::db::queries::media_settings;
    use kanto_contracts::media_settings::{MediaKind, MediaOperationView, MediaState};
    let media_owner = |id: &str| {
        Owner::Media(MediaOwner {
            operation_id: id.into(),
            project_id: "project".into(),
            chat_id: None,
        })
    };
    // Exercise the current canonical schema and an actually issued sign-in;
    // a user id alone cannot stand in for foreground effect authority.
    let root = std::env::temp_dir().join(format!("kanto-media-pool-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = crate::storage::installed::DurableStore::connect("sqlite::memory:")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", "fixture-password-hash", 1)
        .await
        .unwrap();
    let db = store.database.clone();
    crate::storage::db::queries::identity::fixture_tool_visibility_subjects(&db)
        .await
        .unwrap();
    let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
    let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
    let session = resources
        .store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap();
    let caller = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    let mut image_model = model("gpt-6", ModelProtocol::OpenAiResponses);
    image_model.operations =
        vec![kanto_contracts::providers::operations::ProviderOperation::ImageGeneration];
    seed_account(&db, "owner", "openai", "a", image_model).await;
    let media_required = CapabilityRequirements {
        operation: kanto_contracts::providers::operations::ProviderOperation::ImageGeneration,
        ..required()
    };
    crate::storage::db::queries::providers::pools::tests::media_project(&db).await;
    let selection = ModelSelection::Direct {
        provider_id: "openai".into(),
        account_id: "a".into(),
        model_id: "gpt-6".into(),
        protocol: ModelProtocol::OpenAiResponses,
    };
    let accepted = accept_selection(&db, "owner", selection.clone(), EngineRouting::ExactOnly)
        .await
        .unwrap();
    for id in [
        "media-cancelled",
        "media-open",
        "media-sent",
        "media-revoked",
    ] {
        let view = MediaOperationView {
            operation_id: id.into(),
            revision: 1,
            kind: MediaKind::Image,
            state: MediaState::Accepted,
            attachments: vec![],
            explanation: None,
            usage: Default::default(),
            selection: selection.clone(),
            provider_id: "openai".into(),
            account_id: "a".into(),
            model_id: "gpt-6".into(),
            project_id: "project".into(),
            chat_id: None,
        };
        let mut tx = db.write_transaction().await.unwrap();
        assert!(
            media_settings::accept(&mut tx, "owner", "project", &view, 1)
                .await
                .unwrap()
        );
        let capture = caller.capture_original_in(&mut tx).await.unwrap();
        crate::storage::db::queries::media_remote_jobs::insert_foreground_proof(
            &mut tx, id, None, &capture,
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    // Cancelled after its route was reserved: the first send is refused, unsent.
    let cancelled = media_owner("media-cancelled");
    let reserved = reserve_owned(
        &db,
        &accepted,
        &cancelled,
        "media-cancelled",
        &media_required,
        &portable(),
        100,
    )
    .await
    .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    media_settings::request_cancel(&mut tx, "owner", "media-cancelled", 101)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(begin_owned_dispatch(&db, &accepted, &reserved, &cancelled)
        .await
        .is_err());
    assert!(
        settle_operation(&db, &accepted, &reserved, AttemptOutcome::NotSent, 102)
            .await
            .unwrap()
    );
    // An open operation reserves, begins its one dispatch and settles from its outcome.
    let open = media_owner("media-open");
    let reserved = reserve_owned(
        &db,
        &accepted,
        &open,
        "media-open",
        &media_required,
        &portable(),
        103,
    )
    .await
    .unwrap();
    begin_owned_dispatch(&db, &accepted, &reserved, &open)
        .await
        .unwrap();
    assert!(settle_operation(
        &db,
        &accepted,
        &reserved,
        AttemptOutcome::Completed {
            reported_tokens: None
        },
        104
    )
    .await
    .unwrap());
    // The first send marks the reservation once. Each later send still runs the live
    // checks, so a cancel recorded after the first send stops the next one.
    let sent = media_owner("media-sent");
    let reserved = reserve_owned(
        &db,
        &accepted,
        &sent,
        "media-sent",
        &media_required,
        &portable(),
        106,
    )
    .await
    .unwrap();
    begin_owned_dispatch(&db, &accepted, &reserved, &sent)
        .await
        .unwrap();
    assert!(begin_owned_dispatch(&db, &accepted, &reserved, &sent)
        .await
        .is_err());
    check_owned_dispatch(&db, &accepted, &reserved, &sent)
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    media_settings::request_cancel(&mut tx, "owner", "media-sent", 107)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert!(check_owned_dispatch(&db, &accepted, &reserved, &sent)
        .await
        .is_err());
    assert!(settle_operation(
        &db,
        &accepted,
        &reserved,
        AttemptOutcome::Completed {
            reported_tokens: None
        },
        108
    )
    .await
    .unwrap());
    // A revoked project directory stops the next send of an operation that is still open.
    let revoked = media_owner("media-revoked");
    let reserved = reserve_owned(
        &db,
        &accepted,
        &revoked,
        "media-revoked",
        &media_required,
        &portable(),
        109,
    )
    .await
    .unwrap();
    begin_owned_dispatch(&db, &accepted, &reserved, &revoked)
        .await
        .unwrap();
    crate::storage::db::queries::settings_fixtures::transfer_project(&db, "project", "owner-b")
        .await;
    assert!(check_owned_dispatch(&db, &accepted, &reserved, &revoked)
        .await
        .is_err());
    assert!(settle_operation(
        &db,
        &accepted,
        &reserved,
        AttemptOutcome::Completed {
            reported_tokens: None
        },
        110
    )
    .await
    .unwrap());
    // A media operation never authorizes a run, and a run never authorizes media.
    assert!(reserve_owned(
        &db,
        &accepted,
        &Owner::Run("media-open".into()),
        "run-logical",
        &media_required,
        &portable(),
        105,
    )
    .await
    .is_err());
    assert!(resources
        .shutdown_owned_work(std::time::Duration::from_secs(5))
        .await
        .clean());
    drop(caller);
    drop(resources);
    drop(db);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn reset_candidates_skip_a_disabled_first_target() {
    let db = fixture().await;
    let mut configuration = draft("reset-candidates");
    configuration.members[0].enabled = false;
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
    let selected = admit_selection(
        &db,
        "owner",
        selection(&pool),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let now = crate::providers::usage_reporting::now();
    for account in ["a", "b"] {
        let mut exhausted = facts();
        exhausted.quota_blocked = Some(true);
        exhausted.observed_at = now as f64;
        exhausted.valid_until = now + 60;
        seed_capacity(&db, account, exhausted, None, 0)
            .await
            .unwrap();
    }
    let authority = reset_demand::PoolResetAuthority {
        database: (*db).clone(),
        selected,
        run_id: "run".into(),
        work_id: "work".into(),
        required: required(),
        continuity: portable(),
        lifecycle: crate::resources::RuntimeLifecycle::new_shared(),
    };
    let routes = authority.exhausted_routes().await.unwrap();
    assert_eq!(routes.len(), 1);
    assert_eq!(routes[0].account_id, "b");
}

#[tokio::test]
async fn published_codex_quota_ranks_routes_without_injected_candidate_facts() {
    use kanto_contracts::providers::quota::{MeasuredWindow, SubjectSnapshot};
    for strategy in [RoutingStrategy::QuotaAware, RoutingStrategy::SoonestReset] {
        for preferred in ["codex-a", "codex-b"] {
            let db = fixture().await;
            let now = crate::providers::usage_reporting::now();
            let mut configuration = draft("production-ranking");
            configuration.strategy = strategy;
            for (index, account) in ["codex-a", "codex-b"].into_iter().enumerate() {
                seed_account(
                    &db,
                    "owner",
                    "openai",
                    account,
                    model("gpt-6", ModelProtocol::OpenAiResponses),
                )
                .await;
                // The quota windows below are the Codex sign-in's, not the API key's.
                sqlx::query("update provider_accounts set method='codex_signin' where id=$1")
                    .bind(account)
                    .execute(db.sqlite_pool().unwrap())
                    .await
                    .unwrap();
                configuration.members[index].provider_id = "openai".into();
                configuration.members[index].account_id = account.into();
                configuration.members[index].priority = 0;
                let target = &mut configuration.aliases[0].targets[index];
                target.provider_id = "openai".into();
                target.account_id = account.into();
                target.model_id = "gpt-6".into();
                target.protocol = ModelProtocol::OpenAiResponses;
                let raw = serde_json::json!({"rate_limit":{"primary_window":{
                    "used_percent": if account == preferred {10} else {90},
                    "limit_window_seconds":18000,
                    "reset_at": if account == preferred {1800000100} else {1800000200}
                }}});
                let windows =
                    crate::providers::adapters::openai::codex_signin::quota::windows(&raw)
                        .into_iter()
                        .map(|window| MeasuredWindow {
                            semantics: format!("openai:ordinary:{}", window.id),
                            window,
                            unit: "provider_allowance_percent".into(),
                            model_ids: vec![],
                            operation: Some("conversation".into()),
                        })
                        .collect();
                let sample = SubjectSnapshot {
                    provider_id: "openai".into(),
                    account_id: account.into(),
                    verified_subject: Some(format!("subject-{account}")),
                    revision: 1,
                    observed_at: now,
                    observed_at_millis: None,
                    fresh_until: now + 60,
                    source: "Codex WHAM".into(),
                    ordinary_usage_allowed: Some(true),
                    windows,
                    benefits: None,
                    available_reset_count: None,
                };
                crate::providers::usage_reporting::UsageReporting::new(db.clone())
                    .record_quota("owner", &sample)
                    .await
                    .unwrap();
                synchronize_usage_quota(&db, "owner", "openai", account, now + 10)
                    .await
                    .unwrap();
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
            let accepted = admit_selection(
                &db,
                "owner",
                selection(&pool),
                EngineRouting::NativePerOperation,
            )
            .await
            .unwrap();
            // Codex does not enforce a per-request output ceiling. This test
            // exercises quota ranking, not an unsupported output constraint.
            let demand = CapabilityRequirements {
                input_tokens: 100,
                ..Default::default()
            };
            let reserved = reserve_operation(
                &db,
                &accepted,
                "run",
                "ranked",
                &demand,
                &portable(),
                now + 10,
            )
            .await
            .unwrap();
            assert_eq!(reserved.route.account_id, preferred, "{strategy:?}");
        }
    }
}

#[tokio::test]
async fn selected_route_checks_ignore_unrelated_large_catalogs() {
    let db = fixture().await;
    // This account is not referenced by the selection. Its invalid catalog
    // must never be fetched or decoded during exact-route checks.
    seed_account(
        &db,
        "owner",
        "openai",
        "unused",
        model("unused", ModelProtocol::OpenAiResponses),
    )
    .await;
    sqlx::query("update provider_account_scopes set observation=$1 where account_id='unused'")
        .bind("x".repeat(4 * 1024 * 1024))
        .execute(db.sqlite_pool().unwrap())
        .await
        .unwrap();
    let accepted = admit_selection(
        &db,
        "owner",
        ModelSelection::Direct {
            provider_id: "openai".into(),
            account_id: "a".into(),
            model_id: "gpt-6".into(),
            protocol: ModelProtocol::OpenAiResponses,
        },
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let reserved = reserve_operation(
        &db,
        &accepted,
        "run",
        "scoped",
        &required(),
        &portable(),
        100,
    )
    .await
    .unwrap();
    let mut tx = db.transaction().await.unwrap();
    let metadata = queries::account_snapshot(&mut tx, "owner", "a", false)
        .await
        .unwrap()
        .unwrap();
    assert!(metadata.observation.is_none());
    routing::validate_binding(&mut tx, "owner", &reserved.route)
        .await
        .unwrap();
}

#[tokio::test]
async fn shared_quota_uses_source_time_in_either_account_order() {
    use crate::storage::db::queries::providers::usage_reporting as usage_queries;
    for order in [[0, 1, 2], [1, 0, 2]] {
        let db = fixture().await;
        for account in ["a2", "a3"] {
            seed_account(
                &db,
                "owner",
                "openai",
                account,
                model("gpt-6", ModelProtocol::OpenAiResponses),
            )
            .await;
        }
        let samples = [
            ("a", 20, 750, false),
            ("a2", 20, 250, true),
            ("a3", 30, 0, false),
        ];
        for (account, observed_at, offset, exhausted) in samples {
            let snapshot = kanto_contracts::providers::quota::SubjectSnapshot {
                provider_id: "openai".into(),
                account_id: account.into(),
                verified_subject: Some("shared-subject".into()),
                revision: 1,
                observed_at,
                observed_at_millis: Some(observed_at * 1000 + offset),
                fresh_until: 100,
                source: "fixture".into(),
                ordinary_usage_allowed: Some(!exhausted),
                windows: vec![],
                benefits: None,
                available_reset_count: None,
            };
            assert!(usage_queries::publish_quota(
                &db,
                "owner",
                "subject:shared-subject",
                &snapshot
            )
            .await
            .unwrap());
        }
        for index in order {
            synchronize_usage_quota(&db, "owner", "openai", samples[index].0, 40)
                .await
                .unwrap();
        }
        // A later passive reading from a2 must not republish its older exhaustion.
        let (older, _) = usage_queries::quota_for_routing(&db, "owner", "a2")
            .await
            .unwrap();
        let passive = kanto_contracts::providers::quota::SubjectSnapshot {
            verified_subject: None,
            ordinary_usage_allowed: None,
            observed_at: 40,
            observed_at_millis: None,
            ..older.unwrap()
        };
        assert!(usage_queries::publish_passive_quota(&db, "owner", &passive)
            .await
            .unwrap());
        synchronize_usage_quota(&db, "owner", "openai", "a2", 41)
            .await
            .unwrap();
        let mut tx = db.transaction().await.unwrap();
        let (key, _) = queries::subject_binding(&mut tx, "a")
            .await
            .unwrap()
            .unwrap();
        let facts = queries::capacity_facts(&mut tx, &key)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(facts.quota_blocked, Some(false));
        assert_eq!(facts.quota_observed_at, Some(30.0));
        assert_eq!(facts.observed_at, 40.0);
        assert_eq!(facts.valid_until, 100);
        tx.rollback().await.unwrap();

        // The next confirmed change is newer than permission, but older than windows.
        let (older, _) = usage_queries::quota_for_routing(&db, "owner", "a2")
            .await
            .unwrap();
        let confirmed = kanto_contracts::providers::quota::SubjectSnapshot {
            observed_at: 35,
            observed_at_millis: None,
            ..older.unwrap()
        };
        assert!(
            usage_queries::publish_quota(&db, "owner", "subject:shared-subject", &confirmed)
                .await
                .unwrap()
        );
        synchronize_usage_quota(&db, "owner", "openai", "a2", 42)
            .await
            .unwrap();
        let mut tx = db.transaction().await.unwrap();
        let facts = queries::capacity_facts(&mut tx, &key)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(facts.quota_blocked, Some(true));
        assert_eq!(facts.quota_observed_at, Some(35.0));
        assert_eq!(facts.observed_at, 40.0);
    }
}

#[tokio::test]
async fn first_quota_subject_during_live_work_does_not_block_an_idle_pool_member() {
    let db = fixture().await;
    let mut configuration = draft("subject-discovery");
    configuration.limits.concurrent_operations = 2;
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
    let selected = admit_selection(
        &db,
        "owner",
        selection(&pool),
        EngineRouting::NativePerOperation,
    )
    .await
    .unwrap();
    let first = reserve_operation(&db, &selected, "run", "first", &required(), &portable(), 10)
        .await
        .unwrap();
    assert_eq!(first.route.account_id, "a");
    let snapshot = kanto_contracts::providers::quota::SubjectSnapshot {
        provider_id: "openai".into(),
        account_id: "a".into(),
        verified_subject: Some("new-subject".into()),
        revision: 1,
        observed_at: 10,
        observed_at_millis: None,
        fresh_until: 1000,
        source: "fixture".into(),
        ordinary_usage_allowed: Some(true),
        windows: vec![],
        benefits: None,
        available_reset_count: None,
    };
    assert!(
        crate::storage::db::queries::providers::usage_reporting::publish_quota(
            &db,
            "owner",
            "subject:new-subject",
            &snapshot
        )
        .await
        .unwrap()
    );
    synchronize_usage_quota(&db, "owner", "openai", "a", 11)
        .await
        .unwrap();
    let second = reserve_operation(
        &db,
        &selected,
        "run",
        "second",
        &required(),
        &portable(),
        11,
    )
    .await
    .unwrap();
    assert_eq!(second.route.account_id, "b");
    begin_dispatch(&db, &selected, &first, "run").await.unwrap();
    settle_operation(&db, &selected, &first, AttemptOutcome::Unknown, 12)
        .await
        .unwrap();
    synchronize_usage_quota(&db, "owner", "openai", "a", 13)
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(queries::subject_binding(&mut tx, "a")
        .await
        .unwrap()
        .is_some());
    tx.commit().await.unwrap();
    let third = reserve_operation(&db, &selected, "run", "third", &required(), &portable(), 14)
        .await
        .unwrap();
    assert_eq!(third.route.account_id, "a");
    assert!(
        begin_dispatch(&db, &selected, &first, "run").await.is_err(),
        "uncertain requests never replay"
    );
}

#[tokio::test]
async fn direct_pick_error_names_model_and_reason_without_pool_wording() {
    let db = fixture().await;
    let mut text_only = model("deepseek-v4.1-flash", ModelProtocol::OpenAiResponses);
    text_only.capabilities.input_modalities = CapabilityStatus::Unavailable;
    replace_model(&db, "a", text_only).await;
    let direct = ModelSelection::Direct {
        provider_id: "openai".into(),
        account_id: "a".into(),
        model_id: "deepseek-v4.1-flash".into(),
        protocol: ModelProtocol::OpenAiResponses,
    };
    let accepted = admit_selection(&db, "owner", direct, EngineRouting::NativePerOperation)
        .await
        .unwrap();
    let demand = CapabilityRequirements {
        input_modalities: vec!["image".into()],
        ..Default::default()
    };
    let error = reserve_operation(&db, &accepted, "run", "image", &demand, &portable(), 100)
        .await
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "deepseek-v4.1-flash: Can't read this input."
    );
    assert!(matches!(
        error.downcast_ref::<Failure>(),
        Some(Failure::NoRoutes(_))
    ));
}
