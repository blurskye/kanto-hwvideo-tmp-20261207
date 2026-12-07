use super::*;

/// Insert admission metadata only for an owned enabled account and current enabled admin.
/// Operation identity collisions are reconciled, never repurposed.
pub(crate) async fn insert_attempt(
    database: &Database,
    principal: &str,
    row: &AttemptView,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let inserted = insert_attempt_in(&mut tx, principal, row).await?;
    tx.commit().await?;
    Ok(inserted)
}
pub(crate) async fn attempt_stored(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<AttemptView>> {
    let mut tx = database.transaction().await?;
    let row = attempt_in(&mut tx, principal, id).await?;
    tx.rollback().await?;
    Ok(row)
}

async fn revise_attempt(
    database: &Database,
    principal: &str,
    row: &AttemptView,
    expected: u64,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let changed = revise_attempt_in(&mut tx, principal, row, expected).await?;
    tx.commit().await?;
    Ok(changed)
}

pub(crate) async fn database() -> Database {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    crate::storage::db::queries::identity::migrate(&db)
        .await
        .unwrap();
    crate::storage::db::queries::providers::create_provider_tables(&db)
        .await
        .unwrap();
    crate::storage::db::migrations::provider_usage::migrate(&db)
        .await
        .unwrap();
    for principal in ["owner", "other"] {
        sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values($1,$1,'admin',true,0,0)").bind(principal).execute(db.pool()).await.unwrap();
    }
    for (id, owner) in [
        ("account-a", "owner"),
        ("account-b", "owner"),
        ("account-c", "other"),
    ] {
        sqlx::query("insert into provider_accounts(id,provider_id,label,enabled,created_at,updated_at) values($1,'fixture',$1,true,0,0)").bind(id).execute(db.pool()).await.unwrap();
        sqlx::query("insert into provider_account_scopes(account_id,principal_id,revision,valid) values($1,$2,1,true)").bind(id).bind(owner).execute(db.pool()).await.unwrap();
    }
    db
}
pub(crate) fn attempt(id: &str, logical: &str, account: &str) -> AttemptView {
    AttemptView {
        attempt_id: id.into(),
        logical_id: logical.into(),
        revision: 0,
        logical_started_at: 100,
        started_at: 100,
        observed_at: 100,
        run_id: Some("run-one".into()),
        project_id: None,
        agent_id: None,
        operation: "conversation".into(),
        origin: Origin::Chat,
        route: Route {
            provider_id: "fixture".into(),
            account_id: account.into(),
            account_label: account.into(),
            model_id: "model".into(),
            protocol: "fixture-v1".into(),
            pool_id: Some("pool-one".into()),
            alias_id: Some("alias".into()),
            pool_revision: Some(1),
            requested_tier: None,
            observed_tier: None,
        },
        outcome: Outcome::Pending,
        duration_ms: None,
        first_token_ms: None,
        generation_ms: None,
        tokens: Tokens::default(),
        costs: vec![],
        cost_parts: None,
        failover_reason: None,
    }
}
pub(crate) fn query() -> UsageQuery {
    UsageQuery {
        from: 1,
        until: 1000,
        granularity: Granularity::Hour,
        utc_offset_minutes: 0,
        provider_id: None,
        account_id: None,
        pool_id: None,
        alias_id: None,
        model_id: None,
        project_id: None,
        agent_id: None,
        operation: None,
        origin: None,
        outcome: None,
        search: String::new(),
        cursor: None,
        page_size: 1,
    }
}

#[tokio::test]
async fn principal_history_is_scoped_and_survives_account_removal() {
    let db = database().await;
    assert!(
        insert_attempt(&db, "owner", &attempt("a", "logical-a", "account-a"))
            .await
            .unwrap()
    );
    assert!(
        insert_attempt(&db, "other", &attempt("c", "logical-c", "account-c"))
            .await
            .unwrap()
    );
    assert!(
        !insert_attempt(&db, "owner", &attempt("stolen", "stolen", "account-c"))
            .await
            .unwrap()
    );
    let (rows, truncated) = report_rows(&db, "owner", &query()).await.unwrap();
    assert!(!truncated);
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].attempt_id, "a");
    sqlx::query("delete from provider_accounts where id='account-a'")
        .execute(db.pool())
        .await
        .unwrap();
    assert_eq!(
        report_rows(&db, "owner", &query()).await.unwrap().0.len(),
        1
    );
}
#[tokio::test]
async fn stable_logical_paging_expands_attempts_once() {
    let db = database().await;
    for row in [
        attempt("a1", "a", "account-a"),
        attempt("a2", "a", "account-b"),
        attempt("b1", "b", "account-a"),
    ] {
        assert!(insert_attempt(&db, "owner", &row).await.unwrap());
    }
    let mut q = query();
    let first = requests(&db, "owner", &q).await.unwrap();
    assert_eq!(first.requests.len(), 1);
    assert_eq!(first.requests[0].id, "b");
    assert_eq!(first.requests[0].attempts.len(), 1);
    assert!(!first.partial);
    q.cursor = first.next;
    let second = requests(&db, "owner", &q).await.unwrap();
    assert_eq!(second.requests.len(), 1);
    let attempts = &second.requests[0].attempts;
    assert_eq!(attempts.len(), 2);
    assert!(attempts.iter().all(|a| a.logical_id == "a"));
    assert!(second.next.is_none());
    assert!(!second.partial);
}
#[tokio::test]
async fn correction_has_one_revision_winner_and_no_duplicate_charge() {
    let db = database().await;
    let row = attempt("a", "a", "account-a");
    insert_attempt(&db, "owner", &row).await.unwrap();
    let mut one = row.clone();
    one.revision = 1;
    one.outcome = Outcome::Succeeded;
    one.tokens.input = Some(9);
    one.tokens.source = "fixture".into();
    let mut two = one.clone();
    two.tokens.input = Some(10);
    two.tokens.source = "fixture".into();
    let (a, b) = tokio::join!(
        revise_attempt(&db, "owner", &one, 0),
        revise_attempt(&db, "owner", &two, 0)
    );
    assert_ne!(a.unwrap(), b.unwrap());
    assert_eq!(
        report_rows(&db, "owner", &query()).await.unwrap().0.len(),
        1
    );
}
#[tokio::test]
async fn migration_is_additive_and_exact_unrelated_bytes_survive() {
    let db = database().await;
    let bytes = "disabled memory\r\nλ漢字e\u{301}\n\n";
    sqlx::query("create table preservation_fixture(id text primary key,payload blob)")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into preservation_fixture values('unrelated',$1)")
        .bind(bytes.as_bytes())
        .execute(db.pool())
        .await
        .unwrap();
    let mut observation = serde_json::json!({
        "models": [], "cached_at": 100,
        "usage": {"subscription_quota": {"status": "unavailable"},
            "payg": {"status": "available", "data": {"balances": [
                {"id":"codex-credits","label":"Credits","currency":"USD","available":2.0},
                {"id":"codex-usd-credits","label":"USD","currency":"USD","available":3.0}
            ]}}}
    });
    sqlx::query("update provider_accounts set provider_id='openai' where id='account-a'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("update provider_account_scopes set observation=$1 where account_id='account-a'")
        .bind(observation.to_string())
        .execute(db.pool())
        .await
        .unwrap();
    observation["usage"]["payg"]["data"]["balances"]
        .as_array_mut()
        .unwrap()
        .remove(0);
    observation["usage"]["payg"]["data"]["unpriced_credit_quantity"] = serde_json::json!(2.0);

    for _ in 0..2 {
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        let stored: String = sqlx::query_scalar(
            "select observation from provider_account_scopes where account_id='account-a'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&stored).unwrap(),
            observation
        );
    }
    let preserved: Vec<u8> =
        sqlx::query_scalar("select payload from preservation_fixture where id='unrelated'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(preserved, bytes.as_bytes());
}
#[tokio::test]
async fn schedule_origin_uses_exact_accepted_lineage_before_handle_follow_up() {
    let db = database().await;
    sqlx::query("create table task_executions(run_id text,principal_id text,operation_id text,intent_hash text)").execute(db.pool()).await.unwrap();
    sqlx::query("create table prompt_schedule_occurrences(run_id text,principal_id text,operation_id text,intent_hash text)").execute(db.pool()).await.unwrap();
    sqlx::query("insert into task_executions values('task','owner','op','digest'),('manual','owner','manual-op','manual-digest')").execute(db.pool()).await.unwrap();
    sqlx::query("insert into prompt_schedule_occurrences values(null,'owner','op','digest'),(null,'other','manual-op','manual-digest')").execute(db.pool()).await.unwrap();
    assert_eq!(
        run_origin(&db, "owner", "task", false).await.unwrap(),
        Origin::Schedule
    );
    assert_eq!(
        run_origin(&db, "owner", "manual", false).await.unwrap(),
        Origin::Other
    );
    assert_eq!(
        run_origin(&db, "owner", "chat", false).await.unwrap(),
        Origin::Chat
    );
    assert_eq!(
        run_origin(&db, "owner", "task", true).await.unwrap(),
        Origin::Worker
    );
    sqlx::query(
        "update prompt_schedule_occurrences set intent_hash='different' where principal_id='owner'",
    )
    .execute(db.pool())
    .await
    .unwrap();
    assert_eq!(
        run_origin(&db, "owner", "task", false).await.unwrap(),
        Origin::Other
    );
}
#[tokio::test]
async fn reset_quota_cas_preserves_cached_models_credential_bytes_and_every_other_account() {
    use kanto_contracts::events::{AppEvent, ChangeDomain};
    let db = database().await;
    sqlx::query("update provider_accounts set provider_id='openai' where id='account-a'")
        .execute(db.pool())
        .await
        .unwrap();
    let observation="{\"models\":[],\"model_revision\":9,\"usage\":{},\"cached_at\":1,\"retained\":\"日本\\r\\né\\n\\n\"}";
    sqlx::query("update provider_account_scopes set observation=$1,model_revision=9 where account_id='account-a'").bind(observation).execute(db.pool()).await.unwrap();
    sqlx::query("insert into provider_credentials(account_id,protected_blob,updated_at) values('account-a','opaque-disposable-custody',0)").execute(db.pool()).await.unwrap();
    let before:(String,String,i64)=sqlx::query_as("select s.observation,c.protected_blob,s.model_revision from provider_account_scopes s join provider_credentials c on c.account_id=s.account_id where s.account_id='account-a'").fetch_one(db.pool()).await.unwrap();
    let other_before: (i64, bool) = sqlx::query_as(
        "select revision,valid from provider_account_scopes where account_id='account-b'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    let row = SubjectSnapshot {
        provider_id: "openai".into(),
        account_id: "account-a".into(),
        revision: 2,
        observed_at: 100,
        observed_at_millis: None,
        fresh_until: 110,
        verified_subject: None,
        ordinary_usage_allowed: Some(false),
        windows: vec![],
        benefits: None,
        available_reset_count: None,
        source: "authenticated native metadata".into(),
    };
    let mut events = db.signals().subscribe();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(publish_reset_quota(&mut tx, "owner", "account-a", 1, &row)
        .await
        .unwrap());
    assert!(events.try_recv().is_err());
    tx.rollback().await.unwrap();
    assert!(events.try_recv().is_err());
    let mut tx = db.write_transaction().await.unwrap();
    assert!(publish_reset_quota(&mut tx, "owner", "account-a", 1, &row)
        .await
        .unwrap());
    tx.commit().await.unwrap();
    for domain in [ChangeDomain::Usage, ChangeDomain::Accounts] {
        let got = events.try_recv().unwrap();
        assert_eq!(got.principal, "owner");
        assert_eq!(got.event, AppEvent::DataChanged { domain });
    }
    let mut tx = db.write_transaction().await.unwrap();
    assert!(!publish_reset_quota(&mut tx, "owner", "account-a", 1, &row)
        .await
        .unwrap());
    tx.rollback().await.unwrap();
    assert!(events.try_recv().is_err());
    let after:(String,String,i64)=sqlx::query_as("select s.observation,c.protected_blob,s.model_revision from provider_account_scopes s join provider_credentials c on c.account_id=s.account_id where s.account_id='account-a'").fetch_one(db.pool()).await.unwrap();
    assert!(before == after);
    assert_eq!(quota(&db, "owner", "account-a").await.unwrap(), Some(row));
    let other_after: (i64, bool) = sqlx::query_as(
        "select revision,valid from provider_account_scopes where account_id='account-b'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(other_before, other_after);
}

#[tokio::test]
async fn committed_attempt_changes_coalesce_until_commit() {
    let db = database().await;
    let mut events = db.signals().subscribe();
    let mut tx = db.write_transaction().await.unwrap();
    let mut row = attempt("a", "a", "account-a");
    assert!(insert_attempt_in(&mut tx, "owner", &row).await.unwrap());
    row.revision = 1;
    row.tokens.input = Some(9);
    assert!(revise_attempt_in(&mut tx, "owner", &row, 0).await.unwrap());
    row.revision = 2;
    row.outcome = Outcome::Succeeded;
    assert!(revise_attempt_in(&mut tx, "owner", &row, 1).await.unwrap());
    assert!(events.try_recv().is_err());
    tx.commit().await.unwrap();
    let got = events.try_recv().unwrap();
    assert_eq!(got.principal, "owner");
    assert_eq!(
        got.event,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Usage,
        }
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn refused_and_rolled_back_attempts_publish_nothing() {
    let db = database().await;
    let mut events = db.signals().subscribe();
    let row = attempt("a", "a", "account-a");
    assert!(!insert_attempt(&db, "other", &row).await.unwrap());
    let mut tx = db.write_transaction().await.unwrap();
    assert!(insert_attempt_in(&mut tx, "owner", &row).await.unwrap());
    tx.rollback().await.unwrap();
    assert!(events.try_recv().is_err());
    assert!(attempt_stored(&db, "owner", "a").await.unwrap().is_none());
}
