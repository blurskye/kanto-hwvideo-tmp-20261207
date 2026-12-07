//! Run schema migration behaviour.
use crate::storage::db::Database;

#[tokio::test]
async fn agent_lifecycle_migration_preserves_legacy_terminal_runs() {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::query("create table canonical_schema_migrations (version bigint primary key, name text not null, applied_at bigint not null)")
        .execute(&pool).await.unwrap();
    sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values (4,'agent_runs',0)")
        .execute(&pool).await.unwrap();
    sqlx::query("create table chats(id integer primary key, title text not null)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("insert into chats values(1,'legacy')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("create table agent_runs(id text primary key,chat_id integer not null references chats(id),request_json text not null,status text not null check(status in ('queued','running','completed','failed')),error text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp)")
        .execute(&pool).await.unwrap();
    sqlx::query("create table agent_run_events(run_id text not null references agent_runs(id),sequence integer not null,event_json text not null,created_at text not null default current_timestamp,primary key(run_id,sequence))")
        .execute(&pool).await.unwrap();
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status) values('legacy',1,'{}','completed')")
        .execute(&pool).await.unwrap();
    let database = Database::from_sqlite_pool(pool);

    super::migrate_agent_runs(&database).await.unwrap();
    super::migrate_agent_runs(&database).await.unwrap();

    let run = crate::storage::db::queries::runs::agent_run_execution(&database, "legacy")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(run.0, "completed");
    assert_eq!(run.3, "legacy");
    assert_eq!(run.4, 0);
}

/// A pre-migration database holding exactly the schema migrations 4 and 14
/// left behind, foreign keys enforced, and one real installed run whose chat
/// row exists. The run references `chats(1)`, so a fixture that forgot to seed
/// the chat would fail the run insert before the migration ever ran.
///
/// The in-memory database is owned by exactly one pooled connection: SQLite's
/// shared cache locks its schema while another connection reads
/// `canonical_schema_migrations`, so a second pooled connection would make the
/// rollback fixture's DDL nondeterministically fail with `SQLITE_LOCKED`.
async fn legacy_run_database() -> Database {
    let pool = sqlx::sqlite::SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    let foreign_keys: i64 = sqlx::query_scalar("pragma foreign_keys")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
        foreign_keys, 1,
        "the fixture must keep foreign keys enforced"
    );
    sqlx::query("create table canonical_schema_migrations (version bigint primary key, name text not null, applied_at bigint not null)")
        .execute(&pool).await.unwrap();
    sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values (4,'agent_runs',0),(14,'agent_run_lifecycle',0)")
        .execute(&pool).await.unwrap();
    sqlx::query("create table chats(id integer primary key, title text not null)")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("insert into chats values(1,'legacy')")
        .execute(&pool)
        .await
        .unwrap();
    sqlx::query("create table agent_runs(id text primary key,chat_id integer not null references chats(id),request_json text not null,status text not null,error text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp,attempt bigint not null default 0)")
        .execute(&pool).await.unwrap();
    sqlx::query(
        "insert into agent_runs(id,chat_id,request_json,status) values('legacy',1,'{}','running')",
    )
    .execute(&pool)
    .await
    .unwrap();
    Database::from_sqlite_pool(pool)
}

#[tokio::test]
async fn reasoning_protocol_migration_defaults_legacy_runs_and_is_idempotent() {
    let database = legacy_run_database().await;

    super::migrate_agent_runs(&database).await.unwrap();
    super::migrate_agent_runs(&database).await.unwrap();

    let protocol: i64 =
        sqlx::query_scalar("select reasoning_protocol from agent_runs where id='legacy'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(
        protocol, 0,
        "installed runs keep the honestly ambiguous legacy protocol"
    );
    let recorded: i64 =
        sqlx::query_scalar("select count(*) from canonical_schema_migrations where version=19")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(recorded, 1, "the migration records exactly once");
}

/// The column ALTER and its bookkeeping record share one SQLite transaction: a
/// refused record insert must not leave the column behind, and the retry must
/// apply both exactly once. The fault is a test-only trigger, not a production
/// switch.
#[tokio::test]
async fn reasoning_protocol_migration_rolls_back_alter_and_record_together() {
    let database = legacy_run_database().await;
    crate::storage::db::test_support::execute(
        &database,
        "create trigger fixture_refuse_reasoning_record before insert on canonical_schema_migrations when new.version=19 begin select raise(abort,'fixture record fault'); end",
    )
    .await
    .unwrap();

    let error = super::migrate_agent_runs(&database)
        .await
        .expect_err("the refused bookkeeping record must fail the migration");
    assert!(
        format!("{error:#}").contains("fixture record fault"),
        "unexpected failure: {error:#}"
    );
    let columns: i64 = sqlx::query_scalar(
        "select count(*) from pragma_table_info('agent_runs') where name='reasoning_protocol'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(
        columns, 0,
        "the ALTER must roll back together with the refused record"
    );
    let recorded: i64 =
        sqlx::query_scalar("select count(*) from canonical_schema_migrations where version=19")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(recorded, 0, "no partial migration record may survive");

    crate::storage::db::test_support::execute(
        &database,
        "drop trigger fixture_refuse_reasoning_record",
    )
    .await
    .unwrap();
    super::migrate_agent_runs(&database).await.unwrap();
    let protocol: i64 =
        sqlx::query_scalar("select reasoning_protocol from agent_runs where id='legacy'")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(
        protocol, 0,
        "the retry keeps installed runs honestly ambiguous"
    );
    let columns: i64 = sqlx::query_scalar(
        "select count(*) from pragma_table_info('agent_runs') where name='reasoning_protocol'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(columns, 1, "the retry applies the ALTER once");
    let recorded: i64 =
        sqlx::query_scalar("select count(*) from canonical_schema_migrations where version=19")
            .fetch_one(database.pool())
            .await
            .unwrap();
    assert_eq!(recorded, 1, "the retry records the migration once");
}
