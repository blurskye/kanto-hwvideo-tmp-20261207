//! Disposable statements used by submission owner regressions. ALL SQL remains
//! in storage/db. These fixtures never access canonical data.
use super::*;
use crate::storage::db::Database;

/// Run the production migration against the disposable database.
pub(crate) async fn install(database: &Database) {
    try_install(database).await.unwrap();
}
use crate::storage::db::migrations::composer_drafts::migrate as try_install;

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Counts {
    pub chats: i64,
    pub users: i64,
    pub assistants: i64,
    pub selections: i64,
    pub runs: i64,
    pub events: i64,
    pub budgets: i64,
    pub receipts: i64,
}
pub(crate) async fn counts(database: &Database) -> Counts {
    let row: (i64,i64,i64,i64,i64,i64,i64,i64) = sqlx::query_as(
        "select (select count(*) from chats),(select count(*) from messages where role='user'),(select count(*) from messages where role='assistant'),(select count(*) from chat_runtime_selections),(select count(*) from agent_runs),(select count(*) from agent_run_events),(select count(*) from accepted_settings_chat_effect_budgets),(select count(*) from composer_submission_receipts)",
    ).fetch_one(database.pool()).await.unwrap();
    Counts {
        chats: row.0,
        users: row.1,
        assistants: row.2,
        selections: row.3,
        runs: row.4,
        events: row.5,
        budgets: row.6,
        receipts: row.7,
    }
}

pub(crate) async fn original_user_text(
    database: &Database,
    receipt: &ComposerSubmissionReceipt,
) -> String {
    sqlx::query_scalar("select content from messages where id=$1 and chat_id=$2 and role='user'")
        .bind(receipt.user_message_id)
        .bind(receipt.run.chat_id)
        .fetch_one(database.pool())
        .await
        .unwrap()
}

pub(crate) use super::fixture::{execution_facts, ExecutionFacts};

pub(crate) async fn reject_receipts(database: &Database) {
    sqlx::query("create trigger fixture_refuse_original_receipt before insert on composer_submission_receipts begin select raise(abort,'Private fixture failure: 雪'); end")
        .execute(database.pool()).await.unwrap();
}
pub(crate) async fn refuse_commit(database: &Database) {
    // Real SQLite deferred constraint: receipt/user/draft statements succeed,
    // but COMMIT fails. The caller must classify the acknowledgement as unknown.
    sqlx::query("create table fixture_deferred_acceptance_failure(chat_id integer references chats(id) deferrable initially deferred)")
        .execute(database.pool()).await.unwrap();
    sqlx::query("create trigger fixture_refuse_original_commit after insert on composer_submission_receipts begin insert into fixture_deferred_acceptance_failure values(9223372036854775807); end")
        .execute(database.pool()).await.unwrap();
}
pub(crate) async fn change_principal(database: &Database, user: &str, role: &str, enabled: bool) {
    sqlx::query("update users set role=$2,enabled=$3 where id=$1")
        .bind(user)
        .bind(role)
        .bind(enabled)
        .execute(database.pool())
        .await
        .unwrap();
}
pub(crate) async fn remove_original_turn(database: &Database, receipt: &ComposerSubmissionReceipt) {
    sqlx::query("delete from messages where id=$1")
        .bind(receipt.user_message_id)
        .execute(database.pool())
        .await
        .unwrap();
}
pub(crate) async fn try_rewrite_receipt(
    database: &Database,
    receipt: &ComposerSubmissionReceipt,
) -> anyhow::Result<()> {
    sqlx::query("update composer_submission_receipts set intent_fingerprint=$2 where run_id=$1")
        .bind(&receipt.run.run_id)
        .bind([0_u8; 32].as_slice())
        .execute(database.pool())
        .await?;
    Ok(())
}

pub(crate) async fn seed_project_and_bot(database: &Database) {
    for statement in [
        "insert into projects(id,title,location) values(106,'Original scope','/disposable-submission-fixture')",
        "insert into project_owners(project_id,principal_id) values(106,'owner')",
        "insert into workspaces(id,principal_id,label,path,device,inode) values('original-directory','owner','Original scope','/disposable-submission-fixture','0','0')",
        "insert into project_directories(principal_id,project_id,directory_id) values('owner',106,'original-directory')",
        "insert into bots(id,principal_id,name,icon,instructions,agent_id,created_at) values('original-bot','owner','Original Bot','bot','Original Bot rules','agent-profile-not-bot',1)",
    ] {
        sqlx::query(statement).execute(database.pool()).await.unwrap();
    }
}
pub(crate) async fn change_project_owner(database: &Database, owner: &str) {
    sqlx::query("update project_owners set principal_id=$1 where project_id=106")
        .bind(owner)
        .execute(database.pool())
        .await
        .unwrap();
}
pub(crate) async fn change_directory_owner(database: &Database, owner: &str) {
    sqlx::query("update workspaces set principal_id=$1 where id='original-directory'")
        .bind(owner)
        .execute(database.pool())
        .await
        .unwrap();
}
pub(crate) async fn change_bot_owner(database: &Database, owner: &str) {
    sqlx::query("update bots set principal_id=$1 where id='original-bot'")
        .bind(owner)
        .execute(database.pool())
        .await
        .unwrap();
}

#[tokio::test]
async fn receipt_schema_install_is_append_only_idempotent_and_does_not_backfill_legacy_runs() {
    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    sqlx::raw_sql(
        "drop table composer_submission_receipts;
        delete from canonical_schema_migrations where name='composer_submission_receipts';",
    )
    .execute(fixture.database.pool())
    .await
    .unwrap();
    sqlx::query("insert into messages(chat_id,role,content) values(1,'user',$1)")
        .bind("Legacy 雪\r\n")
        .execute(fixture.database.pool())
        .await
        .unwrap();
    let legacy = "{\"chat_id\":1,\"prompt\":\"Legacy 雪\\r\\n\",\"execution_principal\":\"owner\"}";
    crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
        &fixture.database,
        "historical-absent-original",
        1,
        legacy,
    )
    .await
    .unwrap();
    let before: i64 = sqlx::query_scalar("select count(*) from agent_runs")
        .fetch_one(fixture.database.pool())
        .await
        .unwrap();
    for _ in 0..2 {
        crate::storage::db::migrations::canonical::migrate(&fixture.database)
            .await
            .unwrap();
        let after: i64 = sqlx::query_scalar("select count(*) from agent_runs")
            .fetch_one(fixture.database.pool())
            .await
            .unwrap();
        assert_eq!(before, after);
        let retained: String = sqlx::query_scalar(
            "select request_json from agent_runs where id='historical-absent-original'",
        )
        .fetch_one(fixture.database.pool())
        .await
        .unwrap();
        assert_eq!(retained.as_bytes(), legacy.as_bytes());
        assert_eq!(counts(&fixture.database).await.receipts, 0);
    }
    let _ = std::fs::remove_dir_all(fixture.root);
}

#[tokio::test]
async fn receipt_migration_foreign_owner_and_failed_ledger_write_leave_no_partial_schema() {
    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    // Start from a ledger without the receipts migration so the ownership and failure paths run.
    let applied: bool = sqlx::query_scalar(
        "select exists(select 1 from canonical_schema_migrations where version=71010601)",
    )
    .fetch_one(fixture.database.pool())
    .await
    .unwrap();
    if applied {
        // Remove only the empty receipts schema in this owned disposable fixture, which the
        // canonical migrations have already installed.
        sqlx::query("drop trigger composer_submission_receipts_immutable")
            .execute(fixture.database.pool())
            .await
            .unwrap();
        sqlx::query("drop table composer_submission_receipts")
            .execute(fixture.database.pool())
            .await
            .unwrap();
        sqlx::query("delete from canonical_schema_migrations where version=71010601")
            .execute(fixture.database.pool())
            .await
            .unwrap();
    }
    sqlx::query("insert into canonical_schema_migrations values(71010601,'foreign_owner',1)")
        .execute(fixture.database.pool())
        .await
        .unwrap();
    assert!(try_install(&fixture.database).await.is_err());
    let schema_count: i64 = sqlx::query_scalar(
        "select count(*) from sqlite_schema where name like 'composer_submission_receipts%'",
    )
    .fetch_one(fixture.database.pool())
    .await
    .unwrap();
    assert_eq!(schema_count, 0);
    sqlx::query("delete from canonical_schema_migrations where version=71010601")
        .execute(fixture.database.pool())
        .await
        .unwrap();
    sqlx::query("create trigger fixture_refuse_submission_ledger before insert on canonical_schema_migrations when new.version=71010601 begin select raise(abort,'Fixture migration ledger unavailable'); end")
        .execute(fixture.database.pool()).await.unwrap();
    assert!(try_install(&fixture.database).await.is_err());
    let schema_count: i64 = sqlx::query_scalar(
        "select count(*) from sqlite_schema where name like 'composer_submission_receipts%'",
    )
    .fetch_one(fixture.database.pool())
    .await
    .unwrap();
    assert_eq!(schema_count, 0);
}

#[tokio::test]
async fn receipt_storage_rejects_unbound_acceptance_without_partial_identity() {
    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    install(&fixture.database).await;
    let receipt = ComposerSubmissionReceipt {
        reference: ComposerSubmissionReference {
            runtime_id: "a".repeat(32),
            nonce: "unbound-original-106".into(),
        },
        run: StartedAgentRun {
            run_id: "absent-run".into(),
            chat_id: 1,
            title: "Absent".into(),
        },
        user_message_id: 1,
        accepted_at: 1,
        draft: ComposerDraftDisposition::NotSubmitted,
    };
    let mut tx = fixture.database.write_transaction().await.unwrap();
    assert!(record_original(
        &mut tx,
        ReceiptCapture {
            principal: "owner",
            original_chat_id: 0,
            fingerprint: &[0; 32],
            project_directory_id: None,
            project_record: None,
            bot_id: None,
            receipt: &receipt
        }
    )
    .await
    .is_err());
    tx.rollback().await.unwrap();
    assert_eq!(counts(&fixture.database).await.receipts, 0);
}
