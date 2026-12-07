//! Append-only settings_device_committed_notifications schema; no historical effects or grants.
use crate::storage::db::Database;
const VERSION: i64 = 710050;
const NAME: &str = "settings_device_committed_notifications";
pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.pool().begin_with("BEGIN IMMEDIATE").await?;
    let applied: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(name) = applied {
        anyhow::ensure!(name == NAME, "Migration version belongs to another owner.");
        tx.rollback().await?;
        return Ok(());
    }
    sqlx::raw_sql(include_str!("device_notifications.sql"))
        .execute(&mut *tx)
        .await?;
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
pub(super) async fn upgrade_bot_ask_kind(database: &Database) -> anyhow::Result<()> {
    const VERSION: i64 = 710054;
    const NAME: &str = "bot_ask_notification_kind";
    let mut tx = database.write_transaction().await?;
    let applied: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if let Some(name) = applied {
        anyhow::ensure!(name == NAME, "Migration version belongs to another owner.");
        return Ok(());
    }
    sqlx::query("update device_committed_notifications set kind_json=$1 where kind_json=$2")
        .bind(serde_json::to_string(
            &kanto_contracts::device_preferences::NotificationKind::BotAsk,
        )?)
        .bind(r#""approval""#)
        .execute(&mut **tx.transaction_mut())
        .await?;
    super::record_in(&mut tx, VERSION, NAME).await?;
    tx.commit().await
}

pub(super) async fn upgrade_run_link(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    super::bookkeeping::add_column(
        &mut tx,
        "device_committed_notifications",
        "run_id",
        "alter table device_committed_notifications add column run_id text",
    )
    .await?;
    for (column, statement) in [
        (
            "captured_bot_mode",
            "alter table device_committed_notifications drop column captured_bot_mode",
        ),
        (
            "bot_id",
            "alter table device_committed_notifications drop column bot_id",
        ),
    ] {
        super::bookkeeping::drop_column(
            &mut tx,
            "device_committed_notifications",
            column,
            statement,
        )
        .await?;
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn foreign_owner_refuses_before_effects_and_rerun_preserves_unrelated_bytes() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        sqlx::query("create table canonical_schema_migrations(version integer primary key,name text not null,applied_at bigint not null)").execute(database.pool()).await.unwrap();
        sqlx::query("create table users(id text primary key)")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("create table preservation(id integer primary key,body blob)")
            .execute(database.pool())
            .await
            .unwrap();
        let bytes = "disabled Ω\r\n👩‍💻\n\n".as_bytes();
        sqlx::query("insert into preservation values(1,$1)")
            .bind(bytes)
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("insert into canonical_schema_migrations values($1,'foreign',0)")
            .bind(VERSION)
            .execute(database.pool())
            .await
            .unwrap();
        assert!(migrate(&database).await.is_err());
        let exists: bool = sqlx::query_scalar("select exists(select 1 from sqlite_master where type='table' and name='device_committed_notifications')").fetch_one(database.pool()).await.unwrap();
        assert!(!exists);
        sqlx::query("delete from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .execute(database.pool())
            .await
            .unwrap();
        migrate(&database).await.unwrap();
        migrate(&database).await.unwrap();
        let saved: Vec<u8> = sqlx::query_scalar("select body from preservation where id=1")
            .fetch_one(database.pool())
            .await
            .unwrap();
        assert_eq!(saved, bytes);
    }
}
