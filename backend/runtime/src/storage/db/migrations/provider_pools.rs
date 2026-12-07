//! Additive saved pools and shared routing custody. No old pins/config are changed.
use crate::storage::db::Database;

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    for sql in [
        "create table if not exists provider_pool_schema (name text primary key, version integer not null)",
        "create table if not exists provider_pools (id text primary key, principal_id text not null, slug text not null, default_provider text, revision integer not null check(revision>0), retired boolean not null default false, payload text not null, updated_at integer not null, unique(principal_id,slug))",
        "create unique index if not exists provider_pool_default on provider_pools(principal_id,default_provider) where default_provider is not null",
        "create table if not exists provider_pool_audit (sequence integer primary key autoincrement, pool_id text not null, principal_id text not null, revision integer not null, action text not null, at integer not null, unique(pool_id,revision))",
        "create table if not exists provider_route_capacity (capacity_key text primary key, revision integer not null check(revision>0), max_concurrent integer not null check(max_concurrent>0), quota_blocked boolean, quota_observed_at integer, comparison_group text, remaining_ppm integer check(remaining_ppm between 0 and 1000000), next_reset_at integer, cooldown_until integer, observed_at integer not null, valid_until integer not null, recovery_at integer, quota_account text, quota_revision integer)",
        "create table if not exists provider_route_subject_bindings (account_id text primary key, subject_key text not null, revision integer not null check(revision>0))",
        "create table if not exists provider_route_reservations (id text primary key, principal_id text not null, run_id text not null, logical_id text not null, ordinal integer not null check(ordinal between 0 and 2), pool_id text, alias_id text, pool_revision integer, account_id text not null, subject_key text, tokens integer not null check(tokens>=0), state text not null check(state in ('reserved','dispatching','unknown','completed','rejected','not_sent','partial')), route_json text not null, created_at integer not null, settled_at integer, safe_retry boolean not null default false, failure_scope_json text, unique(principal_id,logical_id,ordinal))",
        "create index if not exists provider_route_shared_account on provider_route_reservations(account_id,state)",
        "create index if not exists provider_route_shared_subject on provider_route_reservations(subject_key,state)",
        "create index if not exists provider_route_pool_pressure on provider_route_reservations(pool_id,state)",
    ] { sqlx::query(sql).execute(&mut **tx.transaction_mut()).await?; }
    super::bookkeeping::add_column(
        &mut tx,
        "provider_route_capacity",
        "quota_observed_at",
        "alter table provider_route_capacity add column quota_observed_at integer",
    )
    .await?;
    for (name, sql) in [
        (
            "recovery_at",
            "alter table provider_route_capacity add column recovery_at integer",
        ),
        (
            "quota_account",
            "alter table provider_route_capacity add column quota_account text",
        ),
        (
            "quota_revision",
            "alter table provider_route_capacity add column quota_revision integer",
        ),
    ] {
        super::bookkeeping::add_column(&mut tx, "provider_route_capacity", name, sql).await?;
    }
    let existing: Option<i64> = sqlx::query_scalar("select version from provider_pool_schema where name='saved_provider_pools_shared_reservations'")
        .fetch_optional(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(
        existing.is_none_or(|version| version == 1),
        "Provider pool schema requires an explicit upgrade."
    );
    sqlx::query("insert into provider_pool_schema(name,version) values('saved_provider_pools_shared_reservations',1) on conflict(name) do nothing")
        .execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn migration_is_additive_and_preserves_exact_seeded_bytes() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        sqlx::query("create table retained(id integer primary key, pin text, prompt blob, memory_enabled boolean, credential blob)").execute(db.pool()).await.unwrap();
        let bytes = "日本語\r\n🙂\n\n".as_bytes();
        sqlx::query("insert into retained values(1,'anthropic/gpt-6-256k',$1,false,$2)")
            .bind(bytes)
            .bind(b"opaque-credential-fixture".as_slice())
            .execute(db.pool())
            .await
            .unwrap();
        migrate(&db).await.unwrap();
        migrate(&db).await.unwrap();
        let row: (String, Vec<u8>, bool, Vec<u8>) =
            sqlx::query_as("select pin,prompt,memory_enabled,credential from retained")
                .fetch_one(db.pool())
                .await
                .unwrap();
        assert_eq!(
            row,
            (
                "anthropic/gpt-6-256k".into(),
                bytes.to_vec(),
                false,
                b"opaque-credential-fixture".to_vec()
            )
        );
        let pools: i64 = sqlx::query_scalar("select count(*) from provider_pools")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(
            pools, 0,
            "migration must not enable membership, resets or substitute pins"
        );
    }
}
