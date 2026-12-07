//! Durable listener settings and bearer digests.
use crate::storage::db::Database;

pub(super) const VERSION: i64 = 71126101;
const NAME: &str = "model_serving";

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    if super::bookkeeping::applied_in(&mut tx, VERSION, NAME).await? {
        return Ok(());
    }
    for sql in [
        "create table if not exists model_serving_settings(id integer primary key check(id=1),principal_id text not null references users(id),revision integer not null check(revision>0),definition text not null)",
        "create table if not exists model_serving_keys(id text primary key,principal_id text not null references users(id),digest text not null unique,definition text not null,expires_at integer,created_at integer not null,last_used integer)",
        "create index if not exists model_serving_keys_owner on model_serving_keys(principal_id,created_at,id)",
    ] {
        sqlx::query(sql).execute(&mut **tx.transaction_mut()).await?;
    }
    super::record_in(&mut tx, VERSION, NAME).await?;
    tx.commit().await
}
