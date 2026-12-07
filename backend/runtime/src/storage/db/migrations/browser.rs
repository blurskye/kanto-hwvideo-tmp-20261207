//! Current browser schema and upgrades for existing databases.
use crate::storage::db::Database;

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)").execute(&mut **tx.transaction_mut()).await?;
    // Retain the existing version records, including partially upgraded databases.
    let versions = [
        (71015601_i64, "browser_profile_grants"),
        (71019201_i64, "browser_downloads"),
        (71020072_i64, "browser_profiles"),
        (71205001_i64, "browser_adblock"),
    ];
    for (version, expected) in versions {
        let old: Option<String> =
            sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
                .bind(version)
                .fetch_optional(&mut **tx.transaction_mut())
                .await?;
        anyhow::ensure!(
            old.as_deref().is_none_or(|name| name == expected),
            "Migration version belongs to another owner."
        );
    }
    for statement in [
        "create table if not exists browser_profile_grants(\n            owner_id text not null,\n            profile text not null,\n            grant_level text not null check(grant_level in ('none','read_only','full')),\n            updated_at integer not null,\n            primary key(owner_id,profile)\n        )",
        "create table if not exists browser_downloads(\n            id text primary key,\n            owner_id text not null,\n            profile text not null,\n            run_id text,\n            name text not null,\n            state text not null check(state in ('downloading','ready','failed','saved')),\n            size integer,\n            sha256 text,\n            detail text,\n            attachment_id text references attachments(id),\n            created_at integer not null,\n            updated_at integer not null,\n            discard_pending integer not null default 0,\n            check((state='saved')=(attachment_id is not null))\n        )",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    super::bookkeeping::add_column(
        &mut tx,
        "browser_downloads",
        "discard_pending",
        "alter table browser_downloads add column discard_pending integer not null default 0",
    )
    .await?;
    for statement in [
        "create table if not exists browser_profile_rosters(
            owner_id text primary key, revision integer not null, default_profile text not null, agent_profile text
        )",
        "create table if not exists browser_profiles(
            owner_id text not null, id text not null, name text not null,
            state text not null check(state in ('live','deleting','deleted')),
            primary key(owner_id,id)
        )",
        "create unique index if not exists browser_profile_name on browser_profiles(owner_id,lower(name)) where state='live'",
        "create index if not exists browser_downloads_owner on browser_downloads(owner_id,profile,state)",
        "create index if not exists browser_downloads_recent on browser_downloads(owner_id,profile,updated_at desc,id desc) where state in ('failed','saved')",
        "create index if not exists browser_downloads_ready on browser_downloads(owner_id,updated_at desc,id desc) where state='ready'",
        // Ad blocking settings per owner, as one JSON value the browser domain bounds.
        "create table if not exists browser_adblock(
            owner_id text primary key, revision integer not null, settings text not null
        )",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    for (version, name) in versions {
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3) on conflict(version) do nothing").bind(version).bind(name).bind(crate::storage::unix_timestamp()? as i64).execute(&mut **tx.transaction_mut()).await?;
    }
    tx.commit().await
}
