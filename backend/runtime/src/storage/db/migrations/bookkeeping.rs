//! Versioned schema-migration bookkeeping. Each domain query module owns its
//! own schema statements; this module owns the shared record of what ran.

use super::super::{connection::Database, Transaction};

/// Whether a versioned migration has already been recorded as applied.
pub async fn applied(database: &Database, version: i64) -> anyhow::Result<bool> {
    let query = "select exists(select 1 from canonical_schema_migrations where version=$1)";
    Ok({
        let pool = database.pool();
        sqlx::query_scalar::<_, bool>(query)
            .bind(version)
            .fetch_one(pool)
            .await?
    })
}

/// Checks a version and its owner in the same transaction as the schema change.
pub(crate) async fn applied_in(
    tx: &mut Transaction<'_>,
    version: i64,
    name: &str,
) -> anyhow::Result<bool> {
    let recorded: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(version)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if let Some(owner) = recorded {
        anyhow::ensure!(
            owner == name,
            "Schema version {version} belongs to {owner}, not {name}."
        );
        return Ok(true);
    }
    Ok(false)
}

/// Record a versioned migration inside the caller's transaction, so the schema change
/// and its record commit together.
pub async fn record_in(tx: &mut Transaction<'_>, version: i64, name: &str) -> anyhow::Result<()> {
    let query = "insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3)";
    let applied_at = crate::storage::unix_timestamp()? as i64;
    sqlx::query(query)
        .bind(version)
        .bind(name)
        .bind(applied_at)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// Record a versioned migration once its schema statements have committed.
pub async fn record(database: &Database, version: i64, name: &str) -> anyhow::Result<()> {
    let query = "insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3)";
    let applied_at = crate::storage::unix_timestamp()? as i64;
    {
        let pool = database.pool();
        sqlx::query(query)
            .bind(version)
            .bind(name)
            .bind(applied_at)
            .execute(pool)
            .await?;
    }
    Ok(())
}

/// Check whether a dependent schema has been installed yet.
pub(super) async fn has_table(tx: &mut Transaction<'_>, table: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from sqlite_schema where type='table' and name=$1)",
    )
    .bind(table)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

/// Inspect a column when its presence selects a migration branch.
pub(crate) async fn has_column(
    tx: &mut Transaction<'_>,
    table: &str,
    column: &str,
) -> anyhow::Result<bool> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from pragma_table_info($1) where name=$2)")
            .bind(table)
            .bind(column)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

/// Add a statically declared column when upgrading an older table.
pub(crate) async fn add_column(
    tx: &mut Transaction<'_>,
    table: &str,
    column: &str,
    statement: &'static str,
) -> anyhow::Result<()> {
    if !has_column(tx, table, column).await? {
        sqlx::query(statement)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

/// Drop a column the code no longer writes when an older table still has it.
pub(crate) async fn drop_column(
    tx: &mut Transaction<'_>,
    table: &str,
    column: &str,
    statement: &'static str,
) -> anyhow::Result<()> {
    if has_column(tx, table, column).await? {
        sqlx::query(statement)
            .execute(&mut **tx.transaction_mut())
            .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn database() -> Database {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        let pool = database.sqlite_pool().expect("sqlite fixture");
        sqlx::query(
            "create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)",
        )
        .execute(pool)
        .await
        .unwrap();
        database
    }

    #[tokio::test]
    async fn records_and_detects_an_applied_version() {
        let database = database().await;
        assert!(!applied(&database, 7).await.unwrap());
        record(&database, 7, "example").await.unwrap();
        assert!(applied(&database, 7).await.unwrap());
        assert!(!applied(&database, 8).await.unwrap());
    }
}
