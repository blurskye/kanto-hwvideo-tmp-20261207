//! Disposable canonical-schema query probes.
use super::*;

async fn database() -> Database {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    crate::storage::db::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::migrations::provider_operations::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::queries::identity::create_initial_admin(
        &db, "owner", "owner", "fixture", 1,
    )
    .await
    .unwrap();
    db
}
const FIXTURE_HASH: &str = "bounded-fixture-hash";

fn intent<'a>(id: &'a str, hash: &'a str) -> AcceptedIntent<'a> {
    AcceptedIntent {
        principal: "owner",
        operation: id,
        hash,
        provider: "custom",
        account: "account",
        model: "fixture",
        model_revision: 1,
        account_revision: 1,
        subject: Some("subject"),
        subject_revision: Some(1),
        input_ceiling: 1000,
        output_ceiling: 100,
        deadline: i64::MAX,
        now: 1,
    }
}
#[tokio::test]
async fn acceptance_rollback_unique_identity_and_exact_received_bytes() {
    let db = database().await;
    let exact = "Ω\r\n你好🙂\n\n";
    let mut tx = db.write_transaction().await.unwrap();
    accept(&mut tx, &intent("rolled-back", FIXTURE_HASH))
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(existing(&mut tx, "owner", "rolled-back")
        .await
        .unwrap()
        .is_none());
    accept(&mut tx, &intent("accepted", FIXTURE_HASH))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(
        accept(&mut tx, &intent("accepted", "different-fixture-hash"))
            .await
            .is_err()
    );
    tx.rollback().await.unwrap();
    sqlx::query("insert into single_provider_received_events(principal_id,operation_id,event_json) values('owner','accepted',$1)")
        .bind(exact).execute(db.pool()).await.unwrap();
    let row: (String, String) = sqlx::query_as("select o.request_json,e.event_json from accepted_single_provider_operations o join single_provider_received_events e on e.principal_id=o.principal_id and e.operation_id=o.operation_id where o.operation_id='accepted'")
        .fetch_one(db.pool()).await.unwrap();
    assert_eq!(row, ("{}".into(), exact.into()));
    settle(&db, "owner", "accepted", true, 3).await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    let candidates =
        crate::storage::db::queries::data_maintenance::response_candidates(&mut tx, "owner", 4, 10)
            .await
            .unwrap();
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].bytes, exact.len() as u64);
    crate::storage::db::queries::data_maintenance::delete_response_candidate(
        &mut tx,
        "owner",
        &candidates[0],
    )
    .await
    .unwrap();
    assert!(accept(&mut tx, &intent("accepted", FIXTURE_HASH))
        .await
        .is_err());
    tx.rollback().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    crate::storage::db::queries::data_maintenance::delete_response_candidate(
        &mut tx,
        "owner",
        &candidates[0],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let remaining: i64 = sqlx::query_scalar("select count(*) from single_provider_received_events")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(remaining, 0);
    let mut tx = db.transaction().await.unwrap();
    assert!(existing(&mut tx, "owner", "accepted")
        .await
        .unwrap()
        .is_some());
}
#[tokio::test]
async fn ambiguous_dispatch_keeps_usage_and_never_becomes_not_sent() {
    let db = database().await;
    let mut tx = db.write_transaction().await.unwrap();
    accept(&mut tx, &intent("unknown", FIXTURE_HASH))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    begin_generation(&db, "owner", "unknown", FIXTURE_HASH, 2)
        .await
        .unwrap();
    settle(&db, "owner", "unknown", false, 3).await.unwrap();
    assert!(begin_generation(&db, "owner", "unknown", FIXTURE_HASH, 4)
        .await
        .is_err());
    settle(&db, "owner", "unknown", true, 5).await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        existing(&mut tx, "owner", "unknown")
            .await
            .unwrap()
            .unwrap()
            .1,
        "unknown"
    );
    let pressure = additional_pressure(&mut tx, Some("account"), Some("subject"))
        .await
        .unwrap();
    assert_eq!(
        (pressure.active, pressure.attempts, pressure.tokens),
        (0, 1, 1100)
    );
}
pub(crate) async fn direct_operation_ids(db: &Database, account: &str) -> Vec<String> {
    sqlx::query_scalar("select operation_id from accepted_single_provider_operations where account_id=$1 order by rowid")
        .bind(account).fetch_all(db.pool()).await.unwrap()
}

pub(crate) async fn received_events(db: &Database, operation: &str) -> Vec<String> {
    sqlx::query_scalar("select event_json from single_provider_received_events where operation_id=$1 order by sequence")
        .bind(operation).fetch_all(db.pool()).await.unwrap()
}

#[tokio::test]
async fn startup_closes_abandoned_direct_operations_by_dispatch_state() {
    let db = database().await;
    sqlx::query("insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at) values('account','custom','Account',1,0,0)").execute(db.pool()).await.unwrap();
    sqlx::query("insert into provider_account_scopes(account_id,principal_id,revision,valid) values('account','owner',1,1)").execute(db.pool()).await.unwrap();
    for operation in ["never-sent", "maybe-sent"] {
        let id = usage_attempt_id("owner", operation).unwrap();
        let mut attempt = super::super::usage_reporting::tests::attempt(&id, &id, "account");
        attempt.route.provider_id = "custom".into();
        attempt.run_id = None;
        assert!(
            super::super::usage_reporting::tests::insert_attempt(&db, "owner", &attempt)
                .await
                .unwrap()
        );
    }
    let mut tx = db.write_transaction().await.unwrap();
    accept(&mut tx, &intent("never-sent", FIXTURE_HASH))
        .await
        .unwrap();
    accept(&mut tx, &intent("maybe-sent", FIXTURE_HASH))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    begin_generation(&db, "owner", "maybe-sent", FIXTURE_HASH, 2)
        .await
        .unwrap();
    let received = kanto_contracts::providers::wire::ChatStreamEvent::Usage {
        input_tokens: Some(100),
        output_tokens: Some(20),
        cache_read_tokens: Some(0),
        cache_write_tokens: Some(u64::MAX),
    };
    receive_usage(
        &db,
        "owner",
        "maybe-sent",
        &serde_json::to_string(&received).unwrap(),
    )
    .await
    .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert_eq!(
        additional_pressure(&mut tx, Some("account"), Some("subject"))
            .await
            .unwrap()
            .active,
        2
    );
    end_abandoned_in(&mut tx, 3).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    end_abandoned_in(&mut tx, 4).await.unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        existing(&mut tx, "owner", "never-sent")
            .await
            .unwrap()
            .unwrap()
            .1,
        "not_sent"
    );
    assert_eq!(
        existing(&mut tx, "owner", "maybe-sent")
            .await
            .unwrap()
            .unwrap()
            .1,
        "unknown"
    );
    let p = additional_pressure(&mut tx, Some("account"), Some("subject"))
        .await
        .unwrap();
    assert_eq!((p.active, p.attempts), (0, 2));
    tx.commit().await.unwrap();
    use kanto_contracts::providers::usage::reporting::Outcome;
    for (operation, outcome) in [
        ("never-sent", Outcome::Rejected),
        ("maybe-sent", Outcome::Unknown),
    ] {
        let usage = super::super::usage_reporting::tests::attempt_stored(
            &db,
            "owner",
            &usage_attempt_id("owner", operation).unwrap(),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(usage.outcome, outcome);
        assert_eq!(
            usage.revision, 1,
            "repeated recovery must not revise settled usage"
        );
        if operation == "maybe-sent" {
            assert_eq!(usage.tokens.input, Some(100));
            assert_eq!(usage.tokens.output, Some(20));
            assert_eq!(usage.tokens.cached_input, Some(0));
            assert_eq!(usage.tokens.cache_write, None);
            assert_eq!(usage.tokens.total, None);
        } else {
            assert_eq!(
                usage.tokens,
                Default::default(),
                "recovery must not invent measurements"
            );
        }
    }
    let mut query = super::super::usage_reporting::tests::query();
    query.outcome = Some(Outcome::Pending);
    assert!(
        super::super::usage_reporting::requests(&db, "owner", &query)
            .await
            .unwrap()
            .requests
            .is_empty()
    );
}
#[tokio::test]
async fn cancellation_and_missing_historical_budget_refuse_new_effects() {
    let db = database().await;
    assert!(!model_budget_current(&db, "no-accepted-run", 2)
        .await
        .unwrap());
    let mut tx = db.write_transaction().await.unwrap();
    accept(&mut tx, &intent("cancelled", FIXTURE_HASH))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    cancel(&db, "owner", "cancelled", 2).await.unwrap();
    assert!(begin_generation(&db, "owner", "cancelled", FIXTURE_HASH, 3)
        .await
        .is_err());
    settle(&db, "owner", "cancelled", false, 4).await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        existing(&mut tx, "owner", "cancelled")
            .await
            .unwrap()
            .unwrap()
            .1,
        "not_sent"
    );
    assert_eq!(
        additional_pressure(&mut tx, Some("account"), None)
            .await
            .unwrap()
            .active,
        0
    );
}

#[tokio::test]
async fn original_generation_claim_is_once_only_but_current_checks_and_settlement_remain() {
    let db = database().await;
    let mut tx = db.write_transaction().await.unwrap();
    accept(&mut tx, &intent("one-generation", FIXTURE_HASH))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let (first, second) = tokio::join!(
        begin_generation(&db, "owner", "one-generation", FIXTURE_HASH, 2),
        begin_generation(&db, "owner", "one-generation", FIXTURE_HASH, 2),
    );
    assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
    check_current(&db, "owner", "one-generation", FIXTURE_HASH, 3)
        .await
        .unwrap();
    assert!(
        begin_generation(&db, "owner", "one-generation", FIXTURE_HASH, 3)
            .await
            .is_err()
    );
    settle(&db, "owner", "one-generation", false, 4)
        .await
        .unwrap();
    assert!(
        check_current(&db, "owner", "one-generation", FIXTURE_HASH, 5)
            .await
            .is_err()
    );
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        existing(&mut tx, "owner", "one-generation")
            .await
            .unwrap()
            .unwrap()
            .1,
        "unknown"
    );
    let pressure = additional_pressure(&mut tx, Some("account"), Some("subject"))
        .await
        .unwrap();
    assert_eq!(
        (pressure.active, pressure.attempts, pressure.tokens),
        (0, 1, 1100)
    );
}

#[tokio::test]
async fn rolled_back_generation_claim_does_not_publish_dispatch_custody() {
    let db = database().await;
    let mut tx = db.write_transaction().await.unwrap();
    accept(&mut tx, &intent("writer-rollback", FIXTURE_HASH))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    begin_generation_in(&mut tx, "owner", "writer-rollback", FIXTURE_HASH, 2)
        .await
        .unwrap();
    tx.rollback().await.unwrap(); // No physical effect was authorized/published.
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        existing(&mut tx, "owner", "writer-rollback")
            .await
            .unwrap()
            .unwrap()
            .1,
        "accepted"
    );
    tx.rollback().await.unwrap();
    begin_generation(&db, "owner", "writer-rollback", FIXTURE_HASH, 3)
        .await
        .unwrap();
    assert!(
        begin_generation(&db, "owner", "writer-rollback", FIXTURE_HASH, 3)
            .await
            .is_err()
    );
}

pub(crate) struct Evidence {
    pub operations: i64,
    pub attempts: i64,
    pub active: u64,
    pub tokens: u64,
    pub state: String,
    pub events: i64,
}
pub(crate) async fn evidence(db: &Database, operation: &str) -> Evidence {
    let (state, account): (String, String) = sqlx::query_as("select state,account_id from accepted_single_provider_operations where principal_id='owner' and operation_id=$1")
        .bind(operation).fetch_one(db.pool()).await.unwrap();
    let (operations, attempts, events): (i64, i64, i64) = sqlx::query_as("select (select count(*) from accepted_single_provider_operations),(select count(*) from provider_usage_attempts),(select count(*) from single_provider_received_events where operation_id=$1)")
        .bind(operation).fetch_one(db.pool()).await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    let pressure = additional_pressure(&mut tx, Some(&account), None)
        .await
        .unwrap();
    Evidence {
        operations,
        attempts,
        events,
        active: pressure.active,
        tokens: pressure.tokens,
        state,
    }
}

/// Deliberate fixture mutation stays in the DB corner. No live provider support
/// or connection claim is established by this canonical catalog fixture.
pub(crate) async fn account_enabled(db: &Database, account: &str, enabled: bool) {
    sqlx::query("update provider_accounts set enabled=$2 where id=$1")
        .bind(account)
        .bind(enabled)
        .execute(db.pool())
        .await
        .unwrap();
    super::super::advance_account_epoch(db, "owner", account)
        .await
        .unwrap();
}
pub(crate) async fn capacity_revision(db: &Database, account: &str, blocked: bool) {
    sqlx::query("insert into provider_route_capacity(capacity_key,revision,max_concurrent,quota_blocked,observed_at,valid_until) values($1,1,1,$2,1,1) on conflict(capacity_key) do update set revision=revision+1,quota_blocked=excluded.quota_blocked")
        .bind(format!("account:{account}")).bind(blocked).execute(db.pool()).await.unwrap();
}
pub(crate) async fn child_of(db: &Database, parent: &str) -> Option<String> {
    sqlx::query_scalar("select id from agent_runs where parent_run_id=$1 order by rowid limit 1")
        .bind(parent)
        .fetch_optional(db.pool())
        .await
        .unwrap()
}
pub(crate) async fn native_evidence(
    db: &Database,
    root: &str,
    run: &str,
) -> (i64, i64, i64, i64, String) {
    let (models, tools): (i64, i64) = sqlx::query_as(
        "select model_used,tool_used from accepted_settings_chat_effect_budgets where run_id=$1",
    )
    .bind(root)
    .fetch_one(db.pool())
    .await
    .unwrap();
    let (attempts, tokens, state): (i64, i64, String) = sqlx::query_as("select count(*),coalesce(sum(tokens),0),coalesce(max(state),'missing') from provider_route_reservations where run_id=$1")
        .bind(run).fetch_one(db.pool()).await.unwrap();
    (models, tools, attempts, tokens, state)
}

#[tokio::test]
async fn no_generation_probe_retains_one_identity_one_commitment_until_post_or_not_sent() {
    let db = database().await;
    let mut tx = db.write_transaction().await.unwrap();
    accept(&mut tx, &intent("fallback", FIXTURE_HASH))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    for now in [2, 3] {
        check_current(&db, "owner", "fallback", FIXTURE_HASH, now)
            .await
            .unwrap();
    }
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        existing(&mut tx, "owner", "fallback")
            .await
            .unwrap()
            .unwrap()
            .1,
        "accepted"
    );
    let pressure = additional_pressure(&mut tx, Some("account"), None)
        .await
        .unwrap();
    assert_eq!(
        (pressure.active, pressure.attempts, pressure.tokens),
        (1, 1, 1100)
    );
    drop(tx);
    begin_generation(&db, "owner", "fallback", FIXTURE_HASH, 4)
        .await
        .unwrap();
    settle(&db, "owner", "fallback", false, 5).await.unwrap();
    assert!(check_current(&db, "owner", "fallback", FIXTURE_HASH, 6)
        .await
        .is_err());
    let mut tx = db.transaction().await.unwrap();
    assert_eq!(
        additional_pressure(&mut tx, Some("account"), None)
            .await
            .unwrap()
            .active,
        0
    );
}
#[tokio::test]
async fn probes_check_exact_identity_deadline_cancel_and_positive_storage_bounds() {
    let db = database().await;
    for (input, output) in [(0, 100), (100, 0), (u64::MAX, 1), (i64::MAX as u64, 1)] {
        let mut tx = db.write_transaction().await.unwrap();
        let mut invalid = intent("invalid", FIXTURE_HASH);
        invalid.input_ceiling = input;
        invalid.output_ceiling = output;
        assert!(accept(&mut tx, &invalid).await.is_err());
        tx.rollback().await.unwrap();
    }
    let mut tx = db.write_transaction().await.unwrap();
    let mut accepted = intent("probe", FIXTURE_HASH);
    accepted.deadline = 10;
    accept(&mut tx, &accepted).await.unwrap();
    tx.commit().await.unwrap();
    assert!(check_current(&db, "owner", "probe", "wrong-hash", 2)
        .await
        .is_err());
    assert!(check_current(&db, "owner", "probe", FIXTURE_HASH, 10)
        .await
        .is_err());
    check_current(&db, "owner", "probe", FIXTURE_HASH, 2)
        .await
        .unwrap();
    cancel(&db, "owner", "probe", 3).await.unwrap();
    assert!(check_current(&db, "owner", "probe", FIXTURE_HASH, 4)
        .await
        .is_err());
    settle(&db, "owner", "probe", false, 5).await.unwrap();
}
