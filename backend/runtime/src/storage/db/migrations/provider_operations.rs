//! Append-only standalone provider intent/received evidence. No run, grants,
//! limits, credentials or historical rows are fabricated by this migration.
use crate::storage::db::{Database, Transaction};
const VERSION: i64 = 71010111;
const NAME: &str = "accepted_single_provider_operations";

pub(super) async fn install_intent_trigger(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    sqlx::query(include_str!("single_provider_intent_immutable.sql"))
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(crate) async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)")
        .execute(&mut **tx.transaction_mut()).await?;
    let owner: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if let Some(owner) = owner.as_deref() {
        anyhow::ensure!(
            owner == NAME,
            "Single-provider migration belongs to another owner."
        );
    } else {
        sqlx::raw_sql(include_str!("provider_operations.sql"))
            .execute(&mut **tx.transaction_mut())
            .await?;
        install_intent_trigger(&mut tx).await?;
        sqlx::query(
            "insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3)",
        )
        .bind(VERSION)
        .bind(NAME)
        .bind(i64::try_from(crate::storage::unix_timestamp()?)?)
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    // The table may predate this index even when its migration is recorded.
    sqlx::query(
        "create index if not exists single_provider_received_operation
         on single_provider_received_events(principal_id,operation_id,sequence)",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn foreign_owner_refuses_and_rerun_does_not_seed_operations() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        sqlx::query("create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)").execute(db.pool()).await.unwrap();
        sqlx::query("insert into canonical_schema_migrations values($1,'foreign-owner',1)")
            .bind(VERSION)
            .execute(db.pool())
            .await
            .unwrap();
        assert!(migrate(&db).await.is_err());
        let count: i64 = sqlx::query_scalar(
            "select count(*) from sqlite_schema where name='accepted_single_provider_operations'",
        )
        .fetch_one(db.pool())
        .await
        .unwrap();
        assert_eq!(count, 0);
        let clean = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&clean)
            .await
            .unwrap();
        sqlx::query("drop index single_provider_received_operation")
            .execute(clean.pool())
            .await
            .unwrap();
        migrate(&clean).await.unwrap();
        migrate(&clean).await.unwrap();
        let columns: Vec<String> = sqlx::query_scalar(
            "select name from pragma_index_info('single_provider_received_operation') order by seqno",
        )
        .fetch_all(clean.pool())
        .await
        .unwrap();
        assert_eq!(columns, ["principal_id", "operation_id", "sequence"]);
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "select count(*) from accepted_single_provider_operations"
            )
            .fetch_one(clean.pool())
            .await
            .unwrap(),
            0
        );
    }
}
