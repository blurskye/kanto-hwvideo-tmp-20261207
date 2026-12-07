//! SQL/driver faults stay in the database corner. Disposable genuine domain
//! fixtures issue callers separately; these functions do not mint authority.
use super::*;
use crate::storage::db::Database;

pub(crate) async fn prepare(database: &Database) -> (i64, i64, i64) {
    crate::storage::db::migrations::memory::migrate(database)
        .await
        .unwrap();
    let a = super::super::super::projects::create_project(database, "A", None)
        .await
        .unwrap();
    let b = super::super::super::projects::create_project(database, "B", None)
        .await
        .unwrap();
    let chat = super::super::super::conversations::create_chat_in_project(
        database,
        "Original memory",
        Some(a),
    )
    .await
    .unwrap();
    sqlx::query("create table memory_original_commit_fault(id integer primary key,parent text references users(id) deferrable initially deferred)").execute(database.pool()).await.unwrap();
    (chat, a, b)
}
pub(crate) async fn counts(database: &Database) -> (i64, i64, i64) {
    let journal = sqlx::query_scalar("select count(*) from memory_original_operations")
        .fetch_one(database.pool())
        .await
        .unwrap();
    let mutations = sqlx::query_scalar("select count(*) from memory_mutations")
        .fetch_one(database.pool())
        .await
        .unwrap();
    let versions = sqlx::query_scalar("select count(*) from memory_versions")
        .fetch_one(database.pool())
        .await
        .unwrap();
    (journal, mutations, versions)
}
pub(crate) async fn exact_intent(database: &Database, operation: &str) -> String {
    sqlx::query_scalar(
        "select original_intent from memory_original_operations where operation_id=$1",
    )
    .bind(operation)
    .fetch_one(database.pool())
    .await
    .unwrap()
}
pub(crate) async fn project_aba_in(tx: &mut Transaction<'_>, chat: i64, a: i64, b: i64) {
    for project in [b, a] {
        sqlx::query("update chats set project_id=$1 where id=$2")
            .bind(project)
            .bind(chat)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap();
    }
}
pub(crate) async fn install_commit_fault(database: &Database) {
    // A fixture trigger creates a deferred FK violation inside the ordinary
    // mutation transaction; the real SQLite COMMIT, not an injected callback, fails.
    sqlx::query("create trigger memory_original_fail_commit after insert on memory_original_operations begin insert into memory_original_commit_fault values(1,'missing-original-parent'); end")
        .execute(database.pool()).await.unwrap();
}
#[tokio::test]
async fn append_migrations_preserve_disabled_settings_bytes() {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    // These are the prerequisites of the historical receipts schema, not a
    // DurableStore that has already installed today's memory schema.
    for sql in [
        "create table canonical_schema_migrations(version integer primary key,name text,applied_at integer)",
        "create table users(id text primary key,enabled integer,role text)",
        "insert into users values('owner',1,'admin')",
        "create table chats(id integer primary key,project_id integer,bot_id text)",
        "create table chat_bots(chat_id integer,bot_id text,position integer)",
        "create table projects(id integer primary key)",
        "create table project_owners(project_id integer,principal_id text)",
        "create table bots(id text primary key,principal_id text)",
        "create table agent_runs(id text primary key,chat_id integer,root_run_id text,request_json text)",
        "create table task_executions(task_id integer primary key,run_id text,principal_id text)",
        "create table memory_versions(id text,version integer,scope_kind text,scope_id integer,owner_id text,primary key(id,version))",
        "create table memory_settings(id integer primary key,revision integer,mode text,agent_model text,context_budget_tokens integer,embedding_descriptor text,updated_at text)",
        r#"insert into agent_runs(id,request_json) values('old','{"memory_settings":{"revision":7,"settings":{"mode":"direct","context_budget_tokens":1777}},"execution_principal":"owner"}')"#,
        "insert into memory_settings values(1,7,'direct',null,1777,'retained%20descriptor','old timestamp')",
    ] {
        sqlx::query(sql).execute(db.pool()).await.unwrap();
    }
    let mut tx = db.write_transaction().await.unwrap();
    for (version, name, sql) in [
        (
            71012201_i64,
            "memory_original_intent_receipts_v1",
            include_str!("fixtures/receipts.sql"),
        ),
        (
            71012202,
            "memory_original_scope_epochs_v1",
            include_str!("fixtures/scope_epochs.sql"),
        ),
    ] {
        sqlx::raw_sql(sql)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap();
        sqlx::query("insert into canonical_schema_migrations values($1,$2,1)")
            .bind(version)
            .bind(name)
            .execute(&mut **tx.transaction_mut())
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    crate::storage::db::migrations::memory::migrate(&db)
        .await
        .unwrap();
    let retained: (i64, bool, bool, String, String) = sqlx::query_as("select revision,file_enabled,agent_enabled,embedding_descriptor,updated_at from memory_settings where id=1")
        .fetch_one(db.pool()).await.unwrap();
    assert_eq!(
        retained,
        (
            7,
            false,
            true,
            "retained%20descriptor".into(),
            "old timestamp".into()
        )
    );
    assert_eq!(
        settings::settings(&db, "owner")
            .await
            .unwrap()
            .settings
            .layers,
        kanto_contracts::memory::MemoryLayers::LEARNER
    );
    let retained_run: String =
        sqlx::query_scalar("select request_json from agent_runs where id='old'")
            .fetch_one(db.pool())
            .await
            .unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&retained_run).unwrap(),
        serde_json::json!({"execution_principal":"owner"})
    );
    let removed: i64 = sqlx::query_scalar("select count(*) from pragma_table_info('memory_settings') where name in ('mode','context_budget_tokens')")
        .fetch_one(db.pool()).await.unwrap();
    assert_eq!(removed, 0);
    let bot_scope: i64 = sqlx::query_scalar(
        "select count(*) from pragma_table_info('memory_versions') where name='bot_scope'",
    )
    .fetch_one(db.pool())
    .await
    .unwrap();
    assert_eq!(bot_scope, 1);
    crate::storage::db::migrations::memory::migrate(&db)
        .await
        .unwrap();
}
