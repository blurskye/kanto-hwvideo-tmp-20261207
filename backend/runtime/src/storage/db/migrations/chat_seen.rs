//! Per-owner chat watermarks. Existing chats start with no mark.
use crate::storage::db::Database;

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    sqlx::query(
        "create table if not exists chat_seen (
            owner_id text not null references users(id) on delete cascade,
            chat_id integer not null references chats(id) on delete cascade,
            seen_through integer not null check(seen_through > 0),
            primary key(owner_id,chat_id)
        )",
    )
    .execute(database.pool())
    .await?;
    Ok(())
}
