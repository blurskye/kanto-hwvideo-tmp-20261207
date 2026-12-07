//! Disposable SQLite fixtures only.
use super::*;
use crate::providers::accounts::observation::Observation;
use kanto_contracts::providers::{catalog::*, metadata::Model, payg, quota, usage::ProviderUsage};

pub(crate) struct Fixture {
    pub(crate) owner: crate::identity::caller::AuthenticatedCaller,
    storage: crate::storage::db::test_support::Fixture,
}

impl std::ops::Deref for Fixture {
    type Target = Database;

    fn deref(&self) -> &Database {
        &self.storage.database
    }
}

pub(crate) async fn fixture() -> Fixture {
    let storage = crate::storage::db::test_support::Fixture::sqlite().await;
    let db = &storage.database;
    for id in ["owner", "other", "disabled"] {
        crate::storage::db::test_support::seed_user(db, id).await;
    }
    sqlx::query("update users set enabled=0 where id='disabled'")
        .execute(db.pool())
        .await
        .unwrap();
    for (run, owner) in [("run", "owner"), ("other-run", "other")] {
        crate::storage::db::queries::runs::fixture::insert_agent_run(
            db,
            run,
            1,
            &serde_json::json!({"execution_principal":owner}).to_string(),
        )
        .await
        .unwrap();
        crate::runs::lifecycle::mark_running(db, run).await.unwrap();
    }
    seed_account(
        db,
        "owner",
        "openai",
        "a",
        model("gpt-6", ModelProtocol::OpenAiResponses),
    )
    .await;
    seed_account(
        db,
        "owner",
        "claude",
        "b",
        model("anthropic/gpt-6-256k", ModelProtocol::AnthropicMessages),
    )
    .await;
    seed_account(
        db,
        "other",
        "openai",
        "foreign",
        model("gpt-6", ModelProtocol::OpenAiResponses),
    )
    .await;
    let store = crate::storage::installed::DurableStore::from_test_database(
        db.clone(),
        storage.root.clone(),
    );
    let resources = crate::resources::RuntimeResources::from_store(store, &storage.root).unwrap();
    let owner = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    Fixture { owner, storage }
}
/// Extra tables/grant used by foreground-media reservation fixtures.
pub(crate) async fn media_project(database: &Database) {
    sqlx::query("create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)")
        .execute(database.pool()).await.unwrap();
    crate::storage::db::migrations::media::migrate(database)
        .await
        .unwrap();
    crate::storage::db::queries::projects::migrate_workspaces(database)
        .await
        .unwrap();
    sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('project','owner','Project','/disposable/project','dev','1')")
        .execute(database.pool()).await.unwrap();
}
pub(crate) fn model(id: &str, protocol: ModelProtocol) -> Model {
    Model {
        id: id.into(),
        name: id.into(),
        endpoint: "https://provider.invalid".into(),
        protocol,
        thinking_variants: vec![],
        supports_forced_tool_choice: true,
        operations: vec![kanto_contracts::providers::operations::ProviderOperation::Conversation],
        capabilities: ModelCapabilities {
            context_window: CapabilityStatus::available(8192),
            max_input_tokens: CapabilityStatus::available(4096),
            max_output_tokens: CapabilityStatus::available(2048),
            input_modalities: CapabilityStatus::available(vec!["text".into(), "image".into()]),
            output_modalities: CapabilityStatus::available(vec!["text".into()]),
            ..Default::default()
        },
        metadata: serde_json::json!({"tool_call":true}),
    }
}
pub(crate) async fn seed_account(
    db: &Database,
    owner: &str,
    provider: &str,
    account: &str,
    model: Model,
) {
    let observation = Observation {
        model_revision: 1,
        models: vec![model],
        usage: ProviderUsage {
            subscription_quota: quota::Status::Unavailable,
            payg: payg::Status::Unavailable,
        },
        cached_at: 100,
        account_label: None,
    };
    sqlx::query("insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at,method) values($1,$2,$1,true,0,0,$3)")
        .bind(account)
        .bind(provider)
        .bind(if provider == "claude" { "direct" } else { "" })
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into provider_credentials values($1,'protected-fixture',0)")
        .bind(account)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into provider_account_scopes(account_id,principal_id,revision,model_revision,observation,valid) values($1,$2,1,1,$3,true)")
        .bind(account).bind(owner).bind(serde_json::to_string(&observation).unwrap()).execute(db.pool()).await.unwrap();
}
pub(crate) async fn replace_model(db: &Database, account: &str, model: Model) {
    let observation = Observation {
        model_revision: 0,
        models: vec![model],
        usage: ProviderUsage {
            subscription_quota: quota::Status::Unavailable,
            payg: payg::Status::Unavailable,
        },
        cached_at: 200,
        account_label: None,
    };
    sqlx::query("update provider_account_scopes set revision=revision+1,model_revision=model_revision+1,observation=$2 where account_id=$1")
        .bind(account).bind(serde_json::to_string(&observation).unwrap()).execute(db.pool()).await.unwrap();
}
pub(crate) async fn lose_account(db: &Database, account: &str) {
    sqlx::query("update provider_account_scopes set principal_id='other',revision=revision+1,model_revision=model_revision+1 where account_id=$1").bind(account).execute(db.pool()).await.unwrap();
}
pub(crate) async fn cancel(db: &Database) {
    sqlx::query(
        "update agent_runs set cancel_requested_at=1,lifecycle_status='cancelling' where id='run'",
    )
    .execute(db.pool())
    .await
    .unwrap();
}

/// Disposable routing/usage assertions stay with the SQL owner, not a public driver.
pub(crate) async fn consumer_reservation_counts(db: &Database) -> (i64, i64) {
    sqlx::query_as("select (select count(*) from provider_route_reservations),(select count(*) from provider_usage_attempts)")
        .fetch_one(db.pool()).await.unwrap()
}

pub(crate) async fn consumer_reservation_settlement(db: &Database, id: &str) -> (i64, String) {
    sqlx::query_as("select tokens,state from provider_route_reservations where id=$1")
        .bind(id)
        .fetch_one(db.pool())
        .await
        .unwrap()
}

fn pool(id: &str) -> PoolView {
    PoolView {
        id: id.into(),
        revision: 1,
        retired: false,
        default_provider: None,
        configuration: PoolDraft {
            slug: id.into(),
            label: id.into(),
            ..Default::default()
        },
    }
}
fn route() -> ConcreteRoute {
    ConcreteRoute {
        provider_id: "openai".into(),
        account_id: "a".into(),
        model_id: "gpt-6".into(),
        protocol: ModelProtocol::OpenAiResponses,
        target_id: "t".into(),
        pool_id: Some("pool".into()),
        alias_id: Some("alias".into()),
        pool_revision: Some(1),
        pool_slug_at_selection: Some("pool".into()),
        alias_slug_at_selection: Some("alias".into()),
        routing_strategy: Some(RoutingStrategy::Ordered),
        continuity_preserved: false,
        account_capacity_revision: None,
        subject_capacity_revision: None,
        account_revision: 1,
        model_revision: 1,
        subject_key: None,
        subject_revision: None,
    }
}
#[tokio::test]
async fn pool_cas_slug_collision_retirement_and_principal_scope() {
    let db = fixture().await;
    let mut tx = db.write_transaction().await.unwrap();
    let p = pool("pool");
    assert!(save(&mut tx, "owner", &p, 0, 1, "save").await.unwrap());
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(load(&mut tx, "other", "pool").await.unwrap().is_none());
    let mut updated = p.clone();
    updated.revision = 2;
    assert!(!save(&mut tx, "owner", &updated, 0, 2, "save")
        .await
        .unwrap());
    let mut collision = pool("collision");
    collision.configuration.slug = "pool".into();
    assert!(!save(&mut tx, "owner", &collision, 0, 2, "save")
        .await
        .unwrap());
    assert!(save(&mut tx, "owner", &updated, 1, 2, "save")
        .await
        .unwrap());
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    updated.revision = 3;
    updated.retired = true;
    assert!(save(&mut tx, "owner", &updated, 2, 3, "retire")
        .await
        .unwrap());
    tx.commit().await.unwrap();
    assert_eq!(
        list(&db, "owner", None, 10).await.unwrap().pools[0].revision,
        3
    );
    assert!(list(&db, "disabled", None, 10)
        .await
        .unwrap()
        .pools
        .is_empty());
}
#[tokio::test]
async fn pressure_and_uncertainty_survive_transactions_without_double_settlement() {
    let db = fixture().await;
    let mut tx = db.write_transaction().await.unwrap();
    let record = ReservationRecord {
        id: "r".into(),
        ordinal: 0,
        state: "reserved".into(),
        route: route(),
        safe_retry: false,
        failure_domain: None,
    };
    reserve(&mut tx, "owner", "run", "operation", &record, 20, 1)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert_eq!(
        pressure(&mut tx, Some("a"), None, None)
            .await
            .unwrap()
            .active,
        1
    );
    assert!(
        !bind_subject(&mut tx, "a", "subject:verified")
            .await
            .unwrap(),
        "live unbound work still prevents rebinding"
    );
    assert!(begin_dispatch(&mut tx, "owner", "r", "run").await.unwrap());
    assert!(!begin_dispatch(&mut tx, "owner", "r", "run").await.unwrap());
    assert!(
        settle(&mut tx, "owner", "r", "unknown", false, false, None, None, 2)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert_eq!(
        pressure(&mut tx, Some("a"), None, None)
            .await
            .unwrap()
            .active,
        0
    );
    assert!(
        bind_subject(&mut tx, "a", "subject:verified")
            .await
            .unwrap(),
        "retained uncertainty holds no live slot"
    );
    assert!(settle(
        &mut tx,
        "owner",
        "r",
        "completed",
        false,
        false,
        None,
        Some(13),
        3
    )
    .await
    .unwrap());
    assert!(!settle(
        &mut tx,
        "owner",
        "r",
        "completed",
        false,
        false,
        None,
        Some(13),
        4
    )
    .await
    .unwrap());
    assert_eq!(
        pressure(&mut tx, Some("a"), None, None)
            .await
            .unwrap()
            .tokens,
        13
    );
    assert!(bind_subject(&mut tx, "a", "subject:verified")
        .await
        .unwrap());
    tx.commit().await.unwrap();
}
#[tokio::test]
async fn startup_closes_abandoned_slots_by_dispatch_state() {
    let db = fixture().await;
    let mut tx = db.write_transaction().await.unwrap();
    for (id, logical) in [("never-sent", "logical-a"), ("maybe-sent", "logical-b")] {
        let record = ReservationRecord {
            id: id.into(),
            ordinal: 0,
            state: "reserved".into(),
            route: route(),
            safe_retry: false,
            failure_domain: None,
        };
        reserve(&mut tx, "owner", "run", logical, &record, 20, 1)
            .await
            .unwrap();
        let mut usage = super::super::usage_reporting::tests::attempt(id, logical, "a");
        usage.route.provider_id = "openai".into();
        assert!(
            super::super::usage_reporting::insert_attempt_in(&mut tx, "owner", &usage)
                .await
                .unwrap()
        );
    }
    assert!(begin_dispatch(&mut tx, "owner", "maybe-sent", "run")
        .await
        .unwrap());
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert_eq!(
        pressure(&mut tx, Some("a"), None, None)
            .await
            .unwrap()
            .active,
        2
    );
    end_abandoned_in(&mut tx, 101).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    let never = attempts(&mut tx, "owner", "logical-a").await.unwrap();
    assert_eq!(
        (never[0].state.as_str(), never[0].safe_retry),
        ("not_sent", true)
    );
    let maybe = attempts(&mut tx, "owner", "logical-b").await.unwrap();
    assert_eq!(
        (maybe[0].state.as_str(), maybe[0].safe_retry),
        ("unknown", false)
    );
    let p = pressure(&mut tx, Some("a"), None, None).await.unwrap();
    assert_eq!((p.active, p.tokens), (0, 20));
    tx.commit().await.unwrap();
    let query = super::super::usage_reporting::tests::query();
    let (first, truncated) = super::super::usage_reporting::report_rows(&db, "owner", &query)
        .await
        .unwrap();
    assert!(!truncated);
    for row in &first {
        assert_eq!(
            row.outcome,
            if row.attempt_id == "never-sent" {
                kanto_contracts::providers::usage::reporting::Outcome::Failed
            } else {
                kanto_contracts::providers::usage::reporting::Outcome::Unknown
            }
        );
        assert_eq!(row.revision, 1);
        assert_eq!(row.tokens.total, None);
    }
    assert_eq!(first.len(), 2);
    let mut tx = db.write_transaction().await.unwrap();
    end_abandoned_in(&mut tx, 102).await.unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        super::super::usage_reporting::report_rows(&db, "owner", &query)
            .await
            .unwrap(),
        (first, false)
    );
}
#[tokio::test]
async fn an_original_durable_dispatch_marker_cannot_be_refunded_as_volatile_unsent() {
    let db = fixture().await;
    let mut tx = db.write_transaction().await.unwrap();
    for id in ["original-unsent", "original-dispatched"] {
        let record = ReservationRecord {
            id: id.into(),
            ordinal: 0,
            state: "reserved".into(),
            route: route(),
            safe_retry: false,
            failure_domain: None,
        };
        reserve(&mut tx, "owner", "run", id, &record, 20, 1)
            .await
            .unwrap();
    }
    assert!(settle(
        &mut tx,
        "owner",
        "original-unsent",
        "not_sent",
        true,
        false,
        None,
        Some(0),
        2
    )
    .await
    .unwrap());
    assert!(
        begin_dispatch(&mut tx, "owner", "original-dispatched", "run")
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(
        !begin_dispatch(&mut tx, "owner", "original-dispatched", "run")
            .await
            .unwrap()
    );
    assert!(!settle(
        &mut tx,
        "owner",
        "original-dispatched",
        "not_sent",
        true,
        false,
        None,
        Some(0),
        3
    )
    .await
    .unwrap());
    let rows = attempts(&mut tx, "owner", "original-dispatched")
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].state, "dispatching");
    assert!(!rows[0].safe_retry);
    assert!(settle(
        &mut tx,
        "owner",
        "original-dispatched",
        "unknown",
        false,
        false,
        None,
        None,
        3
    )
    .await
    .unwrap());
    assert!(!settle(
        &mut tx,
        "owner",
        "original-dispatched",
        "not_sent",
        true,
        false,
        None,
        Some(0),
        4
    )
    .await
    .unwrap());
    assert_eq!(
        pressure(&mut tx, Some("a"), None, None)
            .await
            .unwrap()
            .active,
        0
    );
    assert_eq!(
        pressure(&mut tx, Some("a"), None, None)
            .await
            .unwrap()
            .tokens,
        20
    );
    tx.commit().await.unwrap();
}
#[tokio::test]
async fn pool_changes_coalesce_until_commit() {
    let db = fixture().await;
    let mut events = db.signals().subscribe();
    let mut tx = db.write_transaction().await.unwrap();
    let mut view = pool("pool");
    assert!(save(&mut tx, "owner", &view, 0, 1, "save").await.unwrap());
    view.revision += 1;
    assert!(save(&mut tx, "owner", &view, 1, 2, "save").await.unwrap());
    assert!(events.try_recv().is_err());
    tx.commit().await.unwrap();
    let event = events.try_recv().unwrap();
    assert_eq!(event.principal, "owner");
    assert_eq!(
        event.event,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Pools,
        }
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn reservation_and_pool_writes_roll_back_together() {
    let db = fixture().await;
    let mut events = db.signals().subscribe();
    {
        let mut tx = db.write_transaction().await.unwrap();
        assert!(save(&mut tx, "owner", &pool("pool"), 0, 1, "save")
            .await
            .unwrap());
        reserve(
            &mut tx,
            "owner",
            "run",
            "operation",
            &ReservationRecord {
                id: "r".into(),
                ordinal: 0,
                state: "reserved".into(),
                route: route(),
                safe_retry: false,
                failure_domain: None,
            },
            20,
            1,
        )
        .await
        .unwrap();
        assert!(events.try_recv().is_err());
        tx.rollback().await.unwrap();
    }
    assert!(events.try_recv().is_err());
    let mut tx = db.transaction().await.unwrap();
    assert!(load(&mut tx, "owner", "pool").await.unwrap().is_none());
    assert!(attempts(&mut tx, "owner", "operation")
        .await
        .unwrap()
        .is_empty());
}

#[tokio::test]
async fn account_removal_drops_only_its_targets_and_revises_affected_pools() {
    let db = fixture().await;
    let mut view = pool("impacted");
    view.configuration.members = ["a", "b"]
        .map(|account| PoolMember {
            provider_id: "openai".into(),
            account_id: account.into(),
            enabled: true,
            priority: 1,
            weight: 1,
        })
        .to_vec();
    view.configuration.aliases = ["one", "two"]
        .map(|slug| AliasDraft {
            id: Some(slug.into()),
            slug: slug.into(),
            label: slug.into(),
            declared_identity: "same".into(),
            requirements: Default::default(),
            targets: ["a", "b"]
                .map(|account| TargetDraft {
                    id: Some(format!("{slug}-{account}")),
                    provider_id: "openai".into(),
                    account_id: account.into(),
                    model_id: "model".into(),
                    protocol: ModelProtocol::OpenAiResponses,
                    enabled: true,
                    priority: None,
                    weight: None,
                })
                .to_vec(),
        })
        .to_vec();

    let mut tx = db.write_transaction().await.unwrap();
    assert!(save(&mut tx, "owner", &view, 0, 1, "save").await.unwrap());
    assert!(save(&mut tx, "other", &pool("unrelated"), 0, 1, "save")
        .await
        .unwrap());
    assert_eq!(
        account_route_count_in(&mut tx, "other", "openai", "a")
            .await
            .unwrap(),
        0
    );
    assert_eq!(
        account_route_count_in(&mut tx, "owner", "openai", "a")
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        remove_account_in(&mut tx, "owner", "openai", "a", 2)
            .await
            .unwrap(),
        2
    );
    assert_eq!(
        account_route_count_in(&mut tx, "owner", "openai", "a")
            .await
            .unwrap(),
        0
    );
    let updated = load(&mut tx, "owner", &view.id).await.unwrap().unwrap();
    assert_eq!(updated.revision, 2);
    assert_eq!(updated.configuration.members[0].account_id, "b");
    for alias in updated.configuration.aliases {
        assert_eq!(alias.targets.len(), 1);
        assert_eq!(alias.targets[0].account_id, "b");
    }
    assert_eq!(
        load(&mut tx, "other", "unrelated")
            .await
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    tx.commit().await.unwrap();
}
