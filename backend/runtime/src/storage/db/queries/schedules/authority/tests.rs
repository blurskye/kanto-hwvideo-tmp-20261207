use super::*;
use crate::storage::db::queries::schedules::{self as q, tests as fixture};
async fn accepted(database: &Database, with_capture: bool, destructive: bool) -> Epochs {
    let mut row = fixture::inserted(database).await;
    if destructive {
        row.definition.bot_id = Some("bot".into());
        row.definition.access_scope = kanto_contracts::runs::access::AccessScope::WorkspaceWrite;
        sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,ask_first,created_at) values('bot','owner','Fixture bot','bot','fixture-agent','[]',0)").execute(database.pool()).await.unwrap();
        let mut tx = database.write_transaction().await.unwrap();
        let input = kanto_contracts::schedules::SaveSchedule {
            id: row.id.clone(),
            expected_revision: row.revision,
            definition: row.definition.clone(),
        };
        assert!(q::save(&mut tx, "owner", &input, row.next_at, 0)
            .await
            .unwrap());
        row = q::load(&mut tx, "owner", &row.id).await.unwrap().unwrap();
        tx.commit().await.unwrap();
    }
    let mut tx = database.write_transaction().await.unwrap();
    let hash = crate::schedules::request_hash(&row.definition).unwrap();
    q::insert_occurrence(
        &mut tx,
        &row,
        &q::NewOccurrence {
            id: "occ",
            operation: "operation",
            intent_hash: &hash,
            due: 1,
            now: 1,
            omitted: 0,
            state: kanto_contracts::schedules::OccurrenceState::Admitting,
            reason: None,
            manual_key: None,
        },
    )
    .await
    .unwrap();
    let occurrence = q::find_occurrence(&mut tx, "owner", "occ")
        .await
        .unwrap()
        .unwrap();
    // SAME writer accepts the exact owner/occurrence/run/intent and epoch capture.
    fixture::accepted_task_in(&mut tx, &occurrence, "run", 7, 9, false).await;
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,root_run_id) values('child',1,'{\"execution_principal\":\"owner\"}','running','running','run')").execute(&mut **tx.transaction_mut()).await.unwrap();
    let capture = epochs(&mut tx, "owner", row.definition.bot_id.as_deref())
        .await
        .unwrap()
        .unwrap();
    if with_capture {
        freeze(
            &mut tx,
            "occ",
            "run",
            "owner",
            row.definition.bot_id.as_deref(),
            &capture,
        )
        .await
        .unwrap();
        assert!(matches_capture_in(&mut tx, "occ", "run", "owner")
            .await
            .unwrap());
    }
    sqlx::query("update prompt_schedule_occurrences set run_id='run',task_id=7,chat_id=9,state='submitted' where id='occ'").execute(&mut **tx.transaction_mut()).await.unwrap();
    tx.commit().await.unwrap();
    capture
}
#[tokio::test]
async fn root_and_descendant_require_same_atomic_authority_capture() {
    for captured in [false, true] {
        let db = fixture::fixture().await;
        accepted(&db, captured, false).await;
        for run in ["run", "child"] {
            assert_eq!(current(&db, run).await.unwrap(), Some(captured));
        }
        fixture::seed_run(&db, "ordinary", None, "running").await;
        assert_eq!(current(&db, "ordinary").await.unwrap(), None);
    }
}
#[tokio::test]
async fn owner_demotion_restore_and_bot_scope_aba_never_restore_effect_authority() {
    for (invalidate, restore) in [
        ("update users set role='user' where id='owner'", "update users set role='admin' where id='owner'"),
        ("update users set enabled=0 where id='owner'", "update users set enabled=1 where id='owner'"),
        ("update bots set ask_first='[\"commands\"]' where id='bot'", "update bots set ask_first='[]' where id='bot'"),
        ("delete from bots where id='bot'", "insert into bots(id,principal_id,name,icon,agent_id,ask_first,created_at) values('bot','owner','Fixture bot','bot','fixture-agent','[]',0)"),
    ] {
        let db = fixture::fixture().await;
        accepted(&db, true, true).await;
        for run in ["run", "child"] {
            assert_eq!(current(&db, run).await.unwrap(), Some(true));
        }
        sqlx::query(invalidate).execute(db.pool()).await.unwrap();
        sqlx::query(restore).execute(db.pool()).await.unwrap();
        for run in ["run", "child"] {
            assert_eq!(current(&db, run).await.unwrap(), Some(false), "{invalidate}");
        }
        assert!(!q::report_no_change(&db, "run").await.unwrap(), "{invalidate}");
    }
}
#[tokio::test]
async fn linked_continuations_keep_the_original_schedule_capture_and_revocation() {
    use crate::runs::context::AdmittedRunRequest;
    use crate::storage::db::queries::runs::{original_authority as original, root_reports};
    let db = fixture::fixture().await;
    accepted(&db, true, true).await;
    let mut request = AdmittedRunRequest::decode_stored_snapshot(r#"{"chat_id":9,"prompt":"schedule fixture","execution_principal":"owner","bot_id":"bot","access_scope":"workspace_write"}"#).unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    sqlx::query("update agent_runs set status='queued',lifecycle_status='queued',request_json=$1 where id='run'")
        .bind(request.encode_snapshot().unwrap()).execute(&mut **tx.transaction_mut()).await.unwrap();
    original::freeze_scheduled_in(&mut tx, "run", &request)
        .await
        .unwrap();
    assert!(original::current_in(&mut tx, "run", &request)
        .await
        .unwrap());
    for (previous, next) in [("run", "next"), ("next", "last")] {
        sqlx::query(
            "update agent_runs set status='completed',lifecycle_status='completed' where id=$1",
        )
        .bind(previous)
        .execute(&mut **tx.transaction_mut())
        .await
        .unwrap();
        root_reports::insert_continuation_in(
            &mut tx,
            next,
            9,
            &request.encode_snapshot().unwrap(),
            previous,
        )
        .await
        .unwrap();
        original::continue_root_in(&mut tx, previous, next, &request)
            .await
            .unwrap();
        assert!(
            original::current_in(&mut tx, next, &request).await.unwrap(),
            "{next} inherits the original capture"
        );
    }
    request.bot_id = None;
    request.chat_id = 1;
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,parent_run_id,root_run_id,depth) values('last-child',1,$1,'queued','queued','last','last',1)")
        .bind(request.encode_snapshot().unwrap()).execute(&mut **tx.transaction_mut()).await.unwrap();
    tx.commit().await.unwrap();
    for run in ["run", "child", "next", "last", "last-child"] {
        assert_eq!(current(&db, run).await.unwrap(), Some(true), "{run}");
    }
    let captures: i64 =
        sqlx::query_scalar("select count(*) from schedule_effect_authority_captures")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(captures, 1, "never recapture today's permission");
    sqlx::query("update bots set ask_first='[\"commands\"]' where id='bot'")
        .execute(db.pool())
        .await
        .unwrap();
    sqlx::query("update bots set ask_first='[]' where id='bot'")
        .execute(db.pool())
        .await
        .unwrap();
    let original_request = crate::runs::service::load_execution(&db, "last")
        .await
        .unwrap()
        .unwrap()
        .1;
    assert!(!original::current(&db, "last", &original_request)
        .await
        .unwrap());
    for run in ["next", "last", "last-child"] {
        assert_eq!(
            current(&db, run).await.unwrap(),
            Some(false),
            "revoked original approval for {run}"
        );
    }
}

#[tokio::test]
async fn stale_prepared_capture_fails_but_fresh_schedules_can_ask() {
    let db = fixture::fixture().await;
    let old = accepted(&db, false, true).await;
    sqlx::query("update bots set ask_first='[\"commands\"]' where id='bot'")
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.write_transaction().await.unwrap();
    assert_ne!(
        epochs(&mut tx, "owner", Some("bot"))
            .await
            .unwrap()
            .unwrap()
            .bot,
        old.bot
    );
    assert!(freeze(&mut tx, "occ", "run", "owner", Some("bot"), &old)
        .await
        .is_err());
    tx.rollback().await.unwrap();
    sqlx::query(r#"update bots set ask_first='["messages"]' where id='bot'"#)
        .execute(db.pool())
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(epochs(&mut tx, "owner", Some("bot"))
        .await
        .unwrap()
        .is_some());
    tx.commit().await.unwrap();
    let count: i64 = sqlx::query_scalar("select count(*) from schedule_effect_authority_captures")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(count, 0);
}
#[tokio::test]
async fn authority_migration_is_additive_and_preserves_disabled_and_exact_seeded_bytes() {
    let db = fixture::fixture().await;
    let before: Vec<u8> = sqlx::query_scalar("select payload from preservation")
        .fetch_one(db.pool())
        .await
        .unwrap();
    crate::storage::db::migrations::schedules::migrate(&db)
        .await
        .unwrap();
    let after: Vec<u8> = sqlx::query_scalar("select payload from preservation")
        .fetch_one(db.pool())
        .await
        .unwrap();
    assert_eq!(before, after);
}
