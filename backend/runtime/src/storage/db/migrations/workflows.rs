//! Saved orchestration scripts; legacy sidebar notes stay intact.
use crate::storage::db::Database;
pub(crate) async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let version = 71016901_i64;
    let name = "workflow_definition_versions";
    let applied: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(version)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if let Some(applied) = applied {
        anyhow::ensure!(applied == name, "Workflow migration identity conflict.");
        return Ok(());
    }
    for sql in [
        "create table workflow_definitions(id text not null,principal_id text not null references users(id),revision integer not null check(revision>0),definition_json text not null,retired integer not null default 0 check(retired in (0,1)),updated_at integer not null,primary key(principal_id,id))",
        "create index workflow_definitions_owner on workflow_definitions(principal_id,id)",
        "create table workflow_definition_versions(principal_id text not null,workflow_id text not null,revision integer not null check(revision>0),definition_json text not null,created_at integer not null,primary key(principal_id,workflow_id,revision),foreign key(principal_id,workflow_id) references workflow_definitions(principal_id,id))",
    ] { sqlx::query(sql).execute(&mut **tx.transaction_mut()).await?; }
    super::record_in(&mut tx, version, name).await?;
    tx.commit().await?;
    Ok(())
}
