//! Additive scoped HTTP identity; no account, credential or default rewriting.
use crate::storage::db::Database;
const VERSION: i64 = 710049;
const NAME: &str = "settings_provider_http_identity";
pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.pool().begin_with("BEGIN IMMEDIATE").await?;
    let applied: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .fetch_optional(&mut *tx)
            .await?;
    if let Some(name) = applied {
        anyhow::ensure!(
            name == NAME,
            "HTTP identity migration version belongs to another owner."
        );
        tx.rollback().await?;
        return Ok(());
    }
    sqlx::query("create table if not exists provider_http_identity (principal_id text primary key references users(id), revision bigint not null check(revision>0), document text not null, updated_at bigint not null)")
        .execute(&mut *tx).await?;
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
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn foreign_owner_refuses_before_effects_and_rerun_preserves_identity_bytes() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        sqlx::query("create table canonical_schema_migrations(version integer primary key,name text not null,applied_at bigint not null)").execute(database.pool()).await.unwrap();
        sqlx::query("create table users(id text primary key)")
            .execute(database.pool())
            .await
            .unwrap();
        sqlx::query("insert into canonical_schema_migrations values($1,'foreign',0)")
            .bind(VERSION)
            .execute(database.pool())
            .await
            .unwrap();
        assert!(migrate(&database).await.is_err());
        let exists: bool = sqlx::query_scalar("select exists(select 1 from sqlite_master where type='table' and name='provider_http_identity')").fetch_one(database.pool()).await.unwrap();
        assert!(!exists);
        sqlx::query("delete from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .execute(database.pool())
            .await
            .unwrap();
        migrate(&database).await.unwrap();
        sqlx::query("insert into users values('owner')")
            .execute(database.pool())
            .await
            .unwrap();
        let document = "disabled Ω\r\n👩‍💻\n\n";
        sqlx::query("insert into provider_http_identity values('owner',1,$1,0)")
            .bind(document)
            .execute(database.pool())
            .await
            .unwrap();
        migrate(&database).await.unwrap();
        let saved: String = sqlx::query_scalar(
            "select document from provider_http_identity where principal_id='owner'",
        )
        .fetch_one(database.pool())
        .await
        .unwrap();
        assert_eq!(saved.as_bytes(), document.as_bytes());
    }
}
