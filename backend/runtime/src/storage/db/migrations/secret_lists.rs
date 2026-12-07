//! Saved secret name list on projects. Installed rows gain an empty list; bots gain
//! theirs in the bots migration, which owns that table.
use super::bookkeeping::{add_column, applied_in, record_in};
use crate::storage::db::Database;

const VERSION: i64 = 71114101;
const NAME: &str = "secret_name_lists";

/// Stores each list as a JSON array of names. Values never enter these columns.
pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let applied = applied_in(&mut tx, VERSION, NAME).await?;
    add_column(
        &mut tx,
        "projects",
        "secrets",
        "alter table projects add column secrets text not null default '[]'",
    )
    .await?;
    if !applied {
        record_in(&mut tx, VERSION, NAME).await?;
    }
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn project_migration_adds_an_empty_default_and_keeps_saved_names() {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        sqlx::raw_sql(
            "create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null);
             create table projects(id integer primary key);
             insert into projects values(1);",
        )
        .execute(database.pool())
        .await
        .unwrap();

        migrate(&database).await.unwrap();
        let read = || async {
            sqlx::query_scalar::<_, String>("select secrets from projects where id=1")
                .fetch_one(database.pool())
                .await
                .unwrap()
        };
        assert_eq!(read().await, "[]");
        sqlx::query(r#"update projects set secrets='["KEPT"]' where id=1"#)
            .execute(database.pool())
            .await
            .unwrap();
        migrate(&database).await.unwrap();
        assert_eq!(read().await, r#"["KEPT"]"#);
    }
}
