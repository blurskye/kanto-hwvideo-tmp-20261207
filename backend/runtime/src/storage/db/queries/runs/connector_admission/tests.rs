//! Disposable acceptance/counter/stop/race fixtures.
use super::*;
use crate::storage::db::{
    queries::{connectors::delegation::tests as fixture, runs::chat_admission as chats},
    Database,
};

pub(crate) async fn canonical_counts(db: &Database) -> (i64, i64, i64, i64) {
    sqlx::query_as("select (select count(*) from chats),(select count(*) from messages),(select count(*) from agent_runs),(select count(*) from connector_work_admissions)")
        .fetch_one(db.pool()).await.unwrap()
}
pub(crate) async fn complete(db: &Database, run: &str) {
    sqlx::query(
        "update agent_runs set lifecycle_status='completed',status='completed' where id=$1",
    )
    .bind(run)
    .execute(db.pool())
    .await
    .unwrap();
}
pub(crate) async fn cancel(db: &Database, run: &str) {
    sqlx::query(
        "update agent_runs set lifecycle_status='cancelling',cancel_requested_at=1 where id=$1",
    )
    .bind(run)
    .execute(db.pool())
    .await
    .unwrap();
}
async fn queued(db: &Database, event: &str, run: &str) -> i64 {
    let mut tx = db.write_transaction().await.unwrap();
    let (authority, _, _) = crate::policy::connector_delegation::capture(&mut tx, event)
        .await
        .unwrap();
    let chat = chats::insert_chat(&mut tx, "external-thread", Some(1))
        .await
        .unwrap();
    assert!(chats::bind_chat_bot(&mut tx, chat, "bot", "owner")
        .await
        .unwrap());
    chats::insert_run(&mut tx, run, chat, "query-only-protected-fixture")
        .await
        .unwrap();
    record_acceptance(
        &mut tx,
        &authority,
        "fixture-intent",
        run,
        chat,
        crate::integrations::communication::now().unwrap() + 60,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    chat
}
#[tokio::test]
async fn terminal_reply_uses_exact_original_turn_not_later_chat_output_and_never_partial() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "reply").await;
    let chat = queued(&db, &event, "run").await;
    let original = "保持\r\n👩‍💻\n";
    sqlx::query("insert into messages(chat_id,role,content,steered) values($1,'assistant','intermediate',0),($1,'user','steering',1)")
        .bind(chat)
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("insert into messages(chat_id,role,content) values($1,'assistant',$2)")
        .bind(chat)
        .bind(original)
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(capture_reply(&mut tx, "run").await.unwrap().is_none());
    tx.commit().await.unwrap();
    complete(&db, "run").await;
    for (role, text) in [
        ("user", "later human turn"),
        ("assistant", "later private unrelated output"),
    ] {
        sqlx::query("insert into messages(chat_id,role,content) values($1,$2,$3)")
            .bind(chat)
            .bind(role)
            .bind(text)
            .execute(db.pool())
            .await
            .unwrap();
    }
    let mut tx = db.write_transaction().await.unwrap();
    assert_eq!(
        capture_reply(&mut tx, "run")
            .await
            .unwrap()
            .unwrap()
            .as_bytes(),
        original.as_bytes()
    );
    tx.commit().await.unwrap();
    // A retained snapshot is unchanged by late transcript edits.
    sqlx::query("update messages set content='later edit' where role='assistant'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert_eq!(
        capture_reply(&mut tx, "run")
            .await
            .unwrap()
            .unwrap()
            .as_bytes(),
        original.as_bytes()
    );
    record_reply_delivery(&mut tx, "run", "delivery")
        .await
        .unwrap();
    assert!(capture_reply(&mut tx, "run").await.unwrap().is_none());
    let stored: Option<String> =
        sqlx::query_scalar("select text from connector_reply_captures where run_id='run'")
            .fetch_one(&mut **tx.transaction_mut())
            .await
            .unwrap();
    assert!(stored.is_none());
    tx.commit().await.unwrap();
}
#[tokio::test]
async fn cancelled_reply_is_withheld_and_failed_reply_is_a_redacted_notice() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "reply").await;
    let chat = queued(&db, &event, "run").await;
    sqlx::query(
        "insert into messages(chat_id,role,content) values($1,'assistant','partial output')",
    )
    .bind(chat)
    .execute(db.pool())
    .await
    .unwrap();
    for status in ["running", "cancelled", "interrupted"] {
        sqlx::query("update agent_runs set lifecycle_status=$1 where id='run'")
            .bind(status)
            .execute(db.pool())
            .await
            .unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(capture_reply(&mut tx, "run").await.unwrap().is_none());
        tx.commit().await.unwrap();
        assert!(completed_replies(&db).await.unwrap().is_empty());
    }
    sqlx::query("update agent_runs set lifecycle_status='failed',error='provider-private-token' where id='run'")
        .execute(db.pool()).await.unwrap();
    assert_eq!(completed_replies(&db).await.unwrap(), vec!["run"]);
    let mut tx = db.write_transaction().await.unwrap();
    let notice = capture_reply(&mut tx, "run").await.unwrap().unwrap();
    assert_eq!(
        notice,
        "The Bot couldn't finish this request. Open its chat in Kanto for details."
    );
    assert_eq!(
        capture_reply(&mut tx, "run").await.unwrap().unwrap(),
        notice
    );
    tx.commit().await.unwrap();
}
#[tokio::test]
async fn counters_share_one_accepted_run_and_cancel_deadline_never_replenish() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    queued(&db, &event, "run").await;
    sqlx::query("update agent_runs set lifecycle_status='running' where id='run'")
        .execute(db.pool())
        .await
        .unwrap();
    for effect in [BudgetEffect::Model, BudgetEffect::Tool] {
        let now = crate::integrations::communication::now().unwrap();
        let mut tx = db.write_transaction().await.unwrap();
        assert!(reserve(&mut tx, "run", effect, now).await.unwrap());
        assert!(reserve(&mut tx, "run", effect, now).await.unwrap());
        assert!(!reserve(&mut tx, "run", effect, now).await.unwrap());
        tx.commit().await.unwrap();
    }
    cancel(&db, "run").await;
    let mut tx = db.transaction().await.unwrap();
    assert!(bound(&mut tx, "run").await.unwrap().unwrap().stopped);
    tx.commit().await.unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert!(!reserve(&mut tx, "run", BudgetEffect::Model, 0)
        .await
        .unwrap());
    tx.commit().await.unwrap();
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_last_budget_reservation_has_one_winner_and_no_extra_effect() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    queued(&db, &event, "run").await;
    sqlx::query("update agent_runs set lifecycle_status='running' where id='run'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("update connector_work_admissions set model_used=model_limit-1 where run_id='run'")
        .execute(db.pool())
        .await
        .unwrap();
    async fn claim(db: &Database) -> bool {
        let mut tx = db.write_transaction().await.unwrap();
        let outcome = reserve(
            &mut tx,
            "run",
            BudgetEffect::Model,
            crate::integrations::communication::now().unwrap(),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        outcome
    }
    let (a, b) = tokio::join!(claim(&db), claim(&db));
    assert_ne!(a, b);
    let used: i64 =
        sqlx::query_scalar("select model_used from connector_work_admissions where run_id='run'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(used, 2);
}
#[tokio::test]
async fn admission_rollback_leaves_no_handle_thread_or_extra_turn() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    let mut tx = db.write_transaction().await.unwrap();
    let (authority, text, _) = crate::policy::connector_delegation::capture(&mut tx, &event)
        .await
        .unwrap();
    let chat = chats::insert_chat(&mut tx, "rolled back", Some(1))
        .await
        .unwrap();
    chats::insert_user_message(&mut tx, chat, &text, None, &[])
        .await
        .unwrap();
    chats::insert_run(&mut tx, "run", chat, "fixture")
        .await
        .unwrap();
    record_acceptance(&mut tx, &authority, "intent", "run", chat, 999)
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(accepted(&mut tx, &event).await.unwrap().is_none());
    assert!(isolated_chat(&mut tx, &authority).await.unwrap().is_none());
    tx.commit().await.unwrap();
    for (table, sql) in [
        ("chats", "select count(*) from chats"),
        ("messages", "select count(*) from messages"),
        ("agent_runs", "select count(*) from agent_runs"),
        (
            "connector_work_admissions",
            "select count(*) from connector_work_admissions",
        ),
        (
            "connector_conversations",
            "select count(*) from connector_conversations",
        ),
    ] {
        let count: i64 = sqlx::query_scalar(sql).fetch_one(db.pool()).await.unwrap();
        assert_eq!(count, 0, "{table}");
    }
}
#[tokio::test]
async fn lost_ack_recovery_retains_same_identity_no_new_claim_or_replay() {
    let db = fixture::fixture().await;
    fixture::grant(&db).await;
    let event = fixture::event(&db, "e1").await;
    let chat = queued(&db, &event, "run").await;
    // Atomic production admission settles event in SAME writer; fixture models
    // a legacy listener claim which lost ACK, to exercise existing reconciliation.
    let mut tx = db.write_transaction().await.unwrap();
    assert!(
        crate::storage::db::queries::connectors::claim_inbound(&mut tx, &event)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
    crate::storage::db::queries::connectors::recover(&db)
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    let accepted = accepted(&mut tx, &event).await.unwrap().unwrap();
    assert_eq!(accepted.run_id, "run");
    assert_eq!(accepted.chat_id, chat);
    assert!(
        !crate::storage::db::queries::connectors::claim_inbound(&mut tx, &event)
            .await
            .unwrap()
    );
    tx.commit().await.unwrap();
}
