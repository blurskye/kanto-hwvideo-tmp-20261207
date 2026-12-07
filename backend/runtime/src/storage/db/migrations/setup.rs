//! Add a principal-scoped outcome without changing chats, projects, or configuration.
use crate::storage::db::Database;

pub(super) const VERSION: i64 = 71115104;
const NAME: &str = "setup";

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let recorded: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(VERSION)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    anyhow::ensure!(
        recorded.as_deref().is_none_or(|name| name == NAME),
        "Setup migration version belongs to another owner."
    );
    sqlx::query(
        "create table if not exists setup (
            principal_id text primary key not null references users(id) on delete cascade,
            outcome text check(outcome in ('finished','skipped')),
            default_access text check(default_access in ('read_only','workspace_write','auto_review','full_access'))
        )",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    if recorded.is_none() {
        super::bookkeeping::record_in(&mut tx, VERSION, NAME).await?;
    }
    tx.commit().await
}
