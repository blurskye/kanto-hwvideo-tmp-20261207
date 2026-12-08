//! SQLite persistence/rollback/lineage checks follow real positive provider work.
//! Historical row injection is inspection only, never authority.
use super::*;
use crate::runs::admission::original_authority::tests::fixture;

#[tokio::test]
async fn capture_stores_only_non_replayable_origin_and_legacy_snapshot_never_backfills_authority() {
    let f = fixture().await;
    f.positive().await;
    let accepted = f.queue("original-query-capture").await;
    let database = &f.resources.store.database;
    let row: (String, String, Option<String>, Option<String>) = sqlx::query_as("select origin,principal_id,session_hash,device_hash from run_original_authority_roots where run_id=$1")
        .bind(&accepted.run_id).fetch_one(database.pool()).await.unwrap();
    assert_eq!((row.0.as_str(), row.1.as_str()), ("session", "owner"));
    assert_eq!(
        row.2.as_deref(),
        Some(crate::identity::token_hash(&f.token).as_str())
    );
    assert_ne!(row.2.as_deref(), Some(f.token.as_str()));
    assert!(row.3.is_none());
    let request = crate::runs::service::load_execution(database, &accepted.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    crate::runs::service::require_current_authority(database, &accepted.run_id)
        .await
        .unwrap();
    // Missing accepted binding is not repaired from a historical snapshot,
    // manually assigned root ID or current equal-principal session.
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
        database,
        "historical-unbound",
        accepted.chat_id,
        &request.encode_snapshot().unwrap(),
    )
    .await
    .unwrap();
    let historical = crate::runs::service::load_authorized_execution(
        database,
        f.caller.principal(),
        "historical-unbound",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(historical.1, request);
    assert!(!current(database, "historical-unbound", &request)
        .await
        .unwrap());
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run_with_parent(
        database,
        "historical-public-root-child",
        accepted.chat_id,
        &request.encode_snapshot().unwrap(),
        Some("historical-unbound"),
        &accepted.run_id,
        1,
    )
    .await
    .unwrap();
    assert!(!current(database, "historical-public-root-child", &request).await.unwrap(),
        "arbitrary root_run_id cannot inherit an accepted root's authority without original parent binding");
    crate::storage::db::migrations::runs::migrate_agent_runs(database)
        .await
        .unwrap();
    let captures: i64 = sqlx::query_scalar(
        "select count(*) from run_original_authority_bindings where run_id='historical-unbound'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(captures, 0);
    f.close().await;
}

#[tokio::test]
async fn same_writer_original_validation_and_duplicate_capture_failure_leave_no_regrant() {
    let f = fixture().await;
    f.positive().await;
    let accepted = f.queue("original-query-writer").await;
    let database = &f.resources.store.database;
    let request = crate::runs::service::load_execution(database, &accepted.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    let mut tx = database.write_transaction().await.unwrap();
    require_current_local_in(&mut tx, &accepted.run_id)
        .await
        .unwrap();
    let capture = f.caller.capture_original_in(&mut tx).await.unwrap();
    assert!(
        freeze_root_in(&mut tx, &accepted.run_id, &request, &capture)
            .await
            .is_err(),
        "unique original binding cannot be replaced"
    );
    fixture_revoke_session_in(&mut tx, &f.token).await;
    assert!(f.caller.capture_original_in(&mut tx).await.is_err());
    assert!(!current_in(&mut tx, &accepted.run_id, &request)
        .await
        .unwrap());
    tx.rollback().await.unwrap();
    assert!(
        current(database, &accepted.run_id, &request).await.unwrap(),
        "revocation fault rolled back atomically"
    );
    let count: i64 =
        sqlx::query_scalar("select count(*) from run_original_authority_roots where run_id=$1")
            .bind(&accepted.run_id)
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(count, 1);
    f.close().await;
}
