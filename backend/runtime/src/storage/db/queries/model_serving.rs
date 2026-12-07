//! Exact owner, settings revision and key checks for model-only routes.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::model_serving::{CreateServingKey, ModelServingSettings, ServingKeyView};

pub(crate) async fn settings(
    tx: &mut Transaction<'_>,
) -> anyhow::Result<Option<(String, ModelServingSettings)>> {
    let row: Option<(String, i64, String)> = sqlx::query_as(
        "select principal_id,revision,definition from model_serving_settings where id=1",
    )
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    row.map(|(owner, revision, raw)| {
        let mut settings: ModelServingSettings = serde_json::from_str(&raw)?;
        settings.revision = revision;
        Ok((owner, settings))
    })
    .transpose()
}

pub(crate) async fn save(
    tx: &mut Transaction<'_>,
    owner: &str,
    settings: &ModelServingSettings,
) -> anyhow::Result<()> {
    let previous = settings
        .revision
        .checked_sub(1)
        .ok_or_else(|| anyhow::anyhow!("Invalid serving revision."))?;
    let changed = sqlx::query(
        "insert into model_serving_settings(id,principal_id,revision,definition) values(1,$1,$2,$3)
         on conflict(id) do update set revision=$2,definition=$3
         where model_serving_settings.principal_id=$1 and model_serving_settings.revision=$4",
    )
    .bind(owner)
    .bind(settings.revision)
    .bind(serde_json::to_string(settings)?)
    .bind(previous)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    anyhow::ensure!(changed == 1, "Model serving settings changed.");
    Ok(())
}

pub(crate) async fn owner_enabled(tx: &mut Transaction<'_>, owner: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from users where id=$1 and enabled=true and role='admin')",
    )
    .bind(owner)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

pub(crate) async fn keys(
    tx: &mut Transaction<'_>,
    owner: &str,
) -> anyhow::Result<Vec<ServingKeyView>> {
    let rows: Vec<(String, String, i64, Option<i64>)> = sqlx::query_as(
        "select id,definition,created_at,last_used from model_serving_keys where principal_id=$1 order by created_at,id limit 64",
    ).bind(owner).fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter()
        .map(|(id, raw, created, last)| key_view(id, raw, created, last))
        .collect()
}

fn key_view(
    id: String,
    raw: String,
    created_at: i64,
    last_used: Option<i64>,
) -> anyhow::Result<ServingKeyView> {
    let request: CreateServingKey = serde_json::from_str(&raw)?;
    let preview = format!("kanto_{}…", id.get(..8).unwrap_or(""));
    Ok(ServingKeyView {
        id,
        preview,
        label: request.label,
        models: request.models,
        expires_at: request.expires_at,
        created_at,
        last_used,
    })
}

pub(crate) async fn create_key(
    tx: &mut Transaction<'_>,
    owner: &str,
    id: String,
    digest: &str,
    request: &CreateServingKey,
    now: i64,
) -> anyhow::Result<ServingKeyView> {
    anyhow::ensure!(
        keys(tx, owner).await?.len() < 64,
        "Revoke an old key before making another."
    );
    let raw = serde_json::to_string(request)?;
    sqlx::query("insert into model_serving_keys(id,principal_id,digest,definition,expires_at,created_at) values($1,$2,$3,$4,$5,$6)")
        .bind(&id).bind(owner).bind(digest).bind(&raw).bind(request.expires_at).bind(now)
        .execute(&mut **tx.transaction_mut()).await?;
    key_view(id, raw, now, None)
}

pub(crate) async fn revoke(tx: &mut Transaction<'_>, owner: &str, id: &str) -> anyhow::Result<()> {
    sqlx::query("delete from model_serving_keys where principal_id=$1 and id=$2")
        .bind(owner)
        .bind(id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub(crate) async fn key_for_digest(
    tx: &mut Transaction<'_>,
    owner: &str,
    digest: &str,
    now: i64,
) -> anyhow::Result<Option<ServingKeyView>> {
    let row: Option<(String, String, i64, Option<i64>)> = sqlx::query_as(
        "select id,definition,created_at,last_used from model_serving_keys
         where principal_id=$1 and digest=$2 and (expires_at is null or expires_at>$3)",
    )
    .bind(owner)
    .bind(digest)
    .bind(now)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    row.map(|(id, raw, created, last)| key_view(id, raw, created, last))
        .transpose()
}

pub(crate) async fn used(database: &Database, id: &str, now: i64) -> anyhow::Result<()> {
    sqlx::query("update model_serving_keys set last_used=$2 where id=$1")
        .bind(id)
        .bind(now)
        .execute(database.pool())
        .await?;
    Ok(())
}
