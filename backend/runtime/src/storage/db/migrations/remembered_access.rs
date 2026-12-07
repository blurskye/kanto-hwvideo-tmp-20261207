//! The access level each person last picked per project. The key '' stands for
//! chats with no project; other keys are project ids (workspace ids).
use crate::storage::db::Database;

pub(super) const VERSION: i64 = 71203101;
const NAME: &str = "remembered_access";

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let applied = super::bookkeeping::applied_in(&mut tx, VERSION, NAME).await?;
    sqlx::query(
        "create table if not exists remembered_access (
            principal_id text not null references users(id) on delete cascade,
            project_key text not null,
            access_scope text not null check(access_scope in ('read_only','workspace_write','auto_review','full_access')),
            updated_at integer not null,
            primary key(principal_id,project_key)
        )",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;
    if !applied {
        super::bookkeeping::record_in(&mut tx, VERSION, NAME).await?;
    }
    tx.commit().await
}
