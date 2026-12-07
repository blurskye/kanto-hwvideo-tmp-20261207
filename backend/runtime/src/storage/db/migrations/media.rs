//! Current media schema and upgrades for existing databases.
use super::bookkeeping::{applied_in, record_in};
use crate::storage::db::{
    queries::media_settings::{decode_view, MAX_VIEW_BYTES, STARTUP_BATCH_SIZE},
    Database, Transaction,
};
use sqlx::{sqlite::SqliteRow, Row};

pub(crate) const VIEW_VERSION: i64 = 71019401;

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)").execute(&mut **tx.transaction_mut()).await?;
    // Retain the existing version records, including partially upgraded databases.
    let versions = [
        (710043_i64, "settings_media_operation_custody"),
        (71015421_i64, "media_operation_cancellation"),
        (71019101_i64, "media_pending_cancellations"),
        (71019301_i64, "media_remote_jobs_and_original_proof_v1"),
    ];
    let mut applied = [false; 4];
    for ((version, name), applied) in versions.into_iter().zip(&mut applied) {
        *applied = applied_in(&mut tx, version, name).await?;
    }
    let projected = applied_in(&mut tx, VIEW_VERSION, "media_operation_view_projection").await?;
    for statement in [
        "create table if not exists media_settings (principal_id text primary key references users(id), revision integer not null check(revision>0), payload text not null)",
        "create table if not exists media_operations (operation_id text primary key, principal_id text not null references users(id), project_id text not null, revision integer not null check(revision>0), view_json text not null, state text not null, transcript text, updated_at integer not null,cancel_requested_at integer,remote_operation text)",
        "create table if not exists dictation_folders(principal_id text primary key references users(id) on delete cascade,workspace_id text not null unique references workspaces(id) on delete cascade)",
        "create table if not exists media_cancellations(principal_id text not null references users(id) on delete cascade,operation_id text not null,requested_at integer not null,primary key(principal_id,operation_id))",
        "create table if not exists media_operation_authority(operation_id text primary key references media_operations(operation_id) on delete cascade,principal_id text not null,origin text not null check(origin in ('session','device','run')),owner_epoch integer,session_hash text,device_id text,endpoint_id text,device_hash text,origin_epoch integer,run_id text,chat_id integer,check((origin='session' and owner_epoch is not null and session_hash is not null and origin_epoch is not null and device_id is null and endpoint_id is null and device_hash is null and run_id is null) or (origin='device' and owner_epoch is not null and session_hash is null and origin_epoch is not null and device_id is not null and endpoint_id is not null and device_hash is not null and run_id is null) or (origin='run' and owner_epoch is null and session_hash is null and origin_epoch is null and device_id is null and endpoint_id is null and device_hash is null and run_id is not null)))",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    super::bookkeeping::drop_column(
        &mut tx,
        "media_operations",
        "fingerprint",
        "alter table media_operations drop column fingerprint",
    )
    .await?;
    super::bookkeeping::add_column(
        &mut tx,
        "media_operations",
        "cancel_requested_at",
        "alter table media_operations add column cancel_requested_at integer",
    )
    .await?;
    super::bookkeeping::add_column(
        &mut tx,
        "media_operations",
        "remote_operation",
        "alter table media_operations add column remote_operation text",
    )
    .await?;
    for statement in [
        "create index if not exists media_operations_owner on media_operations(principal_id,project_id,updated_at)",
        "create trigger if not exists media_operation_authority_immutable before update on media_operation_authority begin select raise(abort,'Media original proof is immutable'); end",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    if !projected {
        project_views(&mut tx).await?;
        record_in(&mut tx, VIEW_VERSION, "media_operation_view_projection").await?;
    }
    for ((version, name), applied) in versions.into_iter().zip(applied) {
        if !applied {
            record_in(&mut tx, version, name).await?;
        }
    }
    tx.commit().await
}

async fn project_views(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    let mut after = None::<String>;
    loop {
        // Bound view bytes; decode each auxiliary column only if its field is missing.
        let rows = sqlx::query(
            "select m.operation_id,case when typeof(m.view_json)='text'
                       and length(cast(m.view_json as blob)) <= $2
                   then cast(m.view_json as blob) end,m.project_id,a.chat_id
             from media_operations m left join media_operation_authority a using(operation_id)
             where m.operation_id >= coalesce($1,'') and ($1 is null or m.operation_id <> $1)
             order by m.operation_id limit $3",
        )
        .bind(after.as_deref())
        .bind(MAX_VIEW_BYTES as i64)
        .bind(STARTUP_BATCH_SIZE)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
        let Some(last) = rows.last() else {
            return Ok(());
        };
        after = Some(last.try_get(0)?);
        for row in rows {
            let id: String = row.try_get(0)?;
            match project_view(&id, &row) {
                Ok(Some(projected)) => {
                    sqlx::query("update media_operations set view_json=$1 where operation_id=$2")
                        .bind(projected)
                        .bind(id)
                        .execute(&mut **tx.transaction_mut())
                        .await?;
                }
                Ok(None) => {}
                Err(_) => {
                    tracing::warn!(operation_id = %id, "Skipped unreadable media view during upgrade");
                }
            }
        }
    }
}

fn project_view(id: &str, row: &SqliteRow) -> anyhow::Result<Option<String>> {
    use serde_json::{map::Entry, Value};

    let bytes = row
        .try_get::<Option<&[u8]>, _>(1)?
        .ok_or_else(|| anyhow::anyhow!("Unreadable media projection."))?;
    let mut json: Value = serde_json::from_slice(bytes)?;
    let fields = json
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("Media projection is not an object."))?;
    if fields.contains_key("project_id") && fields.contains_key("chat_id") {
        return Ok(None);
    }
    if let Entry::Vacant(project) = fields.entry("project_id") {
        project.insert(row.try_get::<String, _>(2)?.into());
    }
    if let Entry::Vacant(chat) = fields.entry("chat_id") {
        let value: Option<i64> = row.try_get(3)?;
        chat.insert(value.map_or(Value::Null, Value::from));
    }
    let json = serde_json::to_string(&json)?;
    decode_view(&json, id)?;
    Ok(Some(json))
}
