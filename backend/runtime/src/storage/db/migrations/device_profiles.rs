use crate::storage::db::Database;

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    sqlx::query(
        "create table if not exists browser_device_profiles (
            principal_id text not null references users(id) on delete cascade,
            device_key text not null,
            revision integer not null check(revision > 0),
            name text not null,
            picture text,
            primary key(principal_id,device_key)
        )",
    )
    .execute(database.pool())
    .await?;
    Ok(())
}
