//! Appended semantic migration, run as part of the canonical migration sequence.
use crate::storage::db::Database;

pub const VERSION: i64 = 710041;
pub const NAME: &str = "settings_data_maintenance_scoped_previews";

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.pool().begin_with("BEGIN IMMEDIATE").await?;
    // Installed previews recheck the Bot's own revision; obsolete previews fail
    // their binding comparison and can be created again without touching data.
    for statement in [
        "drop trigger if exists maintenance_bot_insert_revision",
        "drop trigger if exists maintenance_bot_update_revision",
        "drop trigger if exists maintenance_bot_delete_revision",
        "drop table if exists maintenance_bot_revisions",
        "create index if not exists chats_normalized_title on chats(lower(trim(title)))",
    ] {
        sqlx::query(statement).execute(&mut *tx).await?;
    }
    let applied: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(name) = applied {
        anyhow::ensure!(
            name == NAME,
            "Maintenance migration version belongs to another owner."
        );
        tx.commit().await?;
        return Ok(());
    }
    for statement in [
        "create table maintenance_retention(id integer primary key check(id=1),revision integer not null check(revision>0),usage_cache_days integer not null check(usage_cache_days between 1 and 3650))",
        "insert into maintenance_retention values(1,1,90)",
        "create table maintenance_previews(id text primary key,principal_id text not null references users(id),kind text not null check(kind in('cleanup','import')),revision integer not null,expires_at integer not null,payload text not null,state text not null check(state in('preview','applied','cancelled')),result text)",
        "create index maintenance_previews_owner on maintenance_previews(principal_id,expires_at)",
        "create table maintenance_audit(sequence integer primary key autoincrement,principal_id text not null references users(id),at integer not null,operation text not null,outcome text not null)",
        "create table maintenance_usage_cache_revisions(provider_id text not null,account_id text not null,revision integer not null check(revision>0),primary key(provider_id,account_id))",
        "insert into maintenance_usage_cache_revisions select provider_id,account_id,1 from provider_remote_usage",
        "create trigger maintenance_usage_insert_revision after insert on provider_remote_usage begin insert into maintenance_usage_cache_revisions(provider_id,account_id,revision) values(new.provider_id,new.account_id,1) on conflict(provider_id,account_id) do update set revision=revision+1; end",
        "create trigger maintenance_usage_update_revision after update on provider_remote_usage begin update maintenance_usage_cache_revisions set revision=revision+1 where provider_id=old.provider_id and account_id=old.account_id; end",
        "create trigger maintenance_usage_delete_revision after delete on provider_remote_usage begin update maintenance_usage_cache_revisions set revision=revision+1 where provider_id=old.provider_id and account_id=old.account_id; end",
        "create table infrastructure_write_gate(id integer primary key check(id=1),revision integer not null,operation_id text,principal_id text,state text not null check(state in('idle','pending','unknown')))",
        "insert into infrastructure_write_gate values(1,1,null,null,'idle')",
    ] { sqlx::query(statement).execute(&mut *tx).await?; }
    sqlx::query(
        "insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3)",
    )
    .bind(VERSION)
    .bind(NAME)
    .bind(crate::storage::unix_timestamp()? as i64)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

pub(crate) async fn migrate_import_plan(database: &Database) -> anyhow::Result<()> {
    const VERSION: i64 = 71020079;
    const NAME: &str = "bound_import_plan";
    let mut tx = database.pool().begin_with("BEGIN IMMEDIATE").await?;
    let applied: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(name) = applied {
        anyhow::ensure!(
            name == NAME,
            "Import plan migration version belongs to another owner."
        );
        tx.commit().await?;
        return Ok(());
    }
    // The legacy payload never held a bound plan. Make it ineligible before the
    // decoder can see it. Existing settled results came from the no-choice API.
    sqlx::query("update maintenance_previews set expires_at=0,payload='' where kind='import' and state='preview'")
        .execute(&mut *tx).await?;
    sqlx::query("update maintenance_previews set result=json_insert(result,'$.expected_revision',revision-1,'$.decisions',json('[]')) where kind='import' and state='applied' and result is not null")
        .execute(&mut *tx).await?;
    sqlx::query(
        "insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3)",
    )
    .bind(VERSION)
    .bind(NAME)
    .bind(i64::try_from(crate::storage::unix_timestamp()?)?)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn append_is_idempotent_and_keeps_existing_drafts_and_disabled_memory() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        super::super::canonical::migrate(&db).await.unwrap();
        sqlx::query("insert into memory_settings(id,file_enabled,agent_enabled) values(1,0,0) on conflict(id) do update set file_enabled=0,agent_enabled=0").execute(db.pool()).await.unwrap();
        let before: String =
            sqlx::query_scalar("select payload from machine_configuration where id=1")
                .fetch_one(db.pool())
                .await
                .unwrap();
        migrate(&db).await.unwrap();
        migrate(&db).await.unwrap();
        let after: String =
            sqlx::query_scalar("select payload from machine_configuration where id=1")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(before.as_bytes(), after.as_bytes());
        assert_eq!(
            sqlx::query_as::<_, (bool, bool)>(
                "select file_enabled,agent_enabled from memory_settings where id=1"
            )
            .fetch_one(db.pool())
            .await
            .unwrap(),
            (false, false)
        );
    }
}
