//! Named SQLite reads/writes for scoped previews, retention and safe transfer.
//! No arbitrary SQL or raw rows escape this owner.
use crate::storage::db::{Database, Transaction};
use crate::storage::maintenance::Failure;
use kanto_contracts::data_maintenance::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

#[cfg(test)]
mod tests;
pub(crate) mod transfer;

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct UsageCandidate {
    pub provider_id: String,
    pub account_id: String,
    pub cached_at: i64,
    pub owner_revision: i64,
    pub cache_revision: i64,
    pub payload_hash: String,
    pub bytes: u64,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct CleanupSnapshot {
    pub retention_revision: i64,
    pub cutoff: i64,
    pub candidates: Vec<UsageCandidate>,
    pub responses: Vec<ResponseCandidate>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct ResponseCandidate {
    pub id: i64,
    pub bytes: u64,
}
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct ImportSnapshot {
    pub request: ImportPreviewRequest,
    pub plan: crate::storage::maintenance::import_plan::Plan,
    /// Exact destination Bot configuration, backend-only; never exported.
    pub destination_binding: Option<String>,
}
pub(crate) struct PreviewRecord {
    pub revision: i64,
    pub expires_at: i64,
    pub payload: String,
    pub state: String,
    pub result: Option<String>,
}

/// Check the current role in the same transaction as the read or effect.
/// The user ID here came from runtime Principal, not public request data.
pub(crate) async fn authorize(
    tx: &mut Transaction<'_>,
    principal: &str,
    admin: bool,
) -> anyhow::Result<()> {
    let role: Option<String> =
        sqlx::query_scalar("select role from users where id=$1 and enabled=1")
            .bind(principal)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    anyhow::ensure!(
        role.is_some() && (!admin || role.as_deref() == Some("admin")),
        Failure::Forbidden
    );
    Ok(())
}
pub(crate) async fn retention(tx: &mut Transaction<'_>) -> anyhow::Result<RetentionPolicy> {
    let (revision, days): (i64, i64) =
        sqlx::query_as("select revision,usage_cache_days from maintenance_retention where id=1")
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
    Ok(RetentionPolicy {
        revision,
        usage_cache_days: u16::try_from(days)?,
    })
}
pub(crate) async fn save_retention(
    tx: &mut Transaction<'_>,
    request: &SaveRetentionRequest,
) -> anyhow::Result<()> {
    let changed = sqlx::query("update maintenance_retention set revision=revision+1,usage_cache_days=$1 where id=1 and revision=$2")
        .bind(i64::from(request.usage_cache_days)).bind(request.expected_revision)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, Failure::Conflict);
    Ok(())
}
pub(crate) async fn active_work(tx: &mut Transaction<'_>) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from agent_runs where lifecycle_status not in('completed','failed','cancelled','interrupted') or phase not in('terminal','completed','failed','cancelled','interrupted'))")
        .fetch_one(&mut **tx.transaction_mut()).await?)
}
macro_rules! attachment_body_groups {
    () => {
        "group by a.storage_backend, a.object_key,
                  case when nullif(a.object_key,'') is null then a.id end"
    };
}

pub(crate) async fn attachment_usage(tx: &mut Transaction<'_>) -> anyhow::Result<(u64, u64, u64)> {
    // Saved is an independent, non-retired scoped attachment, not a cache.
    let (count, bytes, saved): (i64, i64, i64) = sqlx::query_as(concat!(
        "with bodies as (
            select max(coalesce(a.compressed_size,length(a.compressed_data))) as bytes
            from attachments a ",
        attachment_body_groups!(),
        ")
        select count(*),(select coalesce(sum(bytes),0) from bodies),
               count(case when s.retired=0 then 1 end)
        from attachments a left join attachment_scopes s on s.id=a.id"
    ))
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    Ok((
        u64::try_from(count)?,
        u64::try_from(bytes)?,
        u64::try_from(saved)?,
    ))
}
/// Read logical sizes from retained references, without opening attachment
/// bodies. Copies sharing a stored object count once; inline bodies have no
/// shared object key. Conflicting sizes for the same object are not a measurement.
pub(crate) async fn saved_content_bytes(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<Option<u64>> {
    let bytes: Option<i64> = sqlx::query_scalar(concat!(
        "with bodies as (
             select min(a.original_size) as smallest, max(a.original_size) as largest
             from attachments a join attachment_scopes s on s.id=a.id
             where s.principal_id=$1 and s.retired=0 ",
        attachment_body_groups!(),
        ")
         select case when count(*)=count(case when smallest=largest and smallest>=0 then 1 end)
                     then coalesce(sum(smallest),0) end
         from bodies"
    ))
    .bind(principal)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    Ok(bytes.map(u64::try_from).transpose()?)
}
pub(crate) async fn usage_candidates(
    tx: &mut Transaction<'_>,
    principal: &str,
    cutoff: i64,
    limit: u16,
) -> anyhow::Result<Vec<UsageCandidate>> {
    let rows: Vec<(String,String,i64,i64,i64,String)> = sqlx::query_as("select u.provider_id,u.account_id,u.cached_at,s.revision,r.revision,u.usage_json from provider_remote_usage u join provider_account_scopes s on s.account_id=u.account_id join maintenance_usage_cache_revisions r on r.provider_id=u.provider_id and r.account_id=u.account_id where s.principal_id=$1 and u.cached_at<$2 order by u.cached_at,u.provider_id,u.account_id limit $3")
        .bind(principal).bind(cutoff).bind(i64::from(limit)).fetch_all(&mut **tx.transaction_mut()).await?;
    Ok(rows
        .into_iter()
        .map(
            |(provider_id, account_id, cached_at, owner_revision, cache_revision, payload)| {
                UsageCandidate {
                    provider_id,
                    account_id,
                    cached_at,
                    owner_revision,
                    cache_revision,
                    bytes: payload.len() as u64,
                    payload_hash: data_encoding::HEXLOWER
                        .encode(&Sha256::digest(payload.as_bytes())),
                }
            },
        )
        .collect())
}
pub(crate) async fn response_candidates(
    tx: &mut Transaction<'_>,
    principal: &str,
    cutoff: i64,
    limit: u16,
) -> anyhow::Result<Vec<ResponseCandidate>> {
    let rows: Vec<(i64, i64)> = sqlx::query_as("select e.sequence,length(cast(e.event_json as blob)) from single_provider_received_events e join accepted_single_provider_operations o on o.principal_id=e.principal_id and o.operation_id=e.operation_id where e.principal_id=$1 and o.settled_at<$2 and o.state in ('completed','unknown','not_sent') order by e.sequence limit $3")
        .bind(principal).bind(cutoff).bind(i64::from(limit)).fetch_all(&mut **tx.transaction_mut()).await?;
    rows.into_iter()
        .map(|(id, bytes)| {
            Ok(ResponseCandidate {
                id,
                bytes: u64::try_from(bytes)?,
            })
        })
        .collect()
}

pub(crate) async fn delete_response_candidate(
    tx: &mut Transaction<'_>,
    principal: &str,
    candidate: &ResponseCandidate,
) -> anyhow::Result<()> {
    let changed = sqlx::query(
        "delete from single_provider_received_events where sequence=$1 and principal_id=$2",
    )
    .bind(candidate.id)
    .bind(principal)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    anyhow::ensure!(changed == 1, Failure::Conflict);
    Ok(())
}

pub(crate) async fn delete_usage_candidate(
    tx: &mut Transaction<'_>,
    principal: &str,
    candidate: &UsageCandidate,
) -> anyhow::Result<()> {
    // Caller re-read and compared the payload under BEGIN IMMEDIATE. This
    // predicate independently preserves a changed owner/revision/refresh.
    let n = sqlx::query("delete from provider_remote_usage where provider_id=$1 and account_id=$2 and cached_at=$3 and exists(select 1 from provider_account_scopes s where s.account_id=$2 and s.principal_id=$4 and s.revision=$5)")
        .bind(&candidate.provider_id).bind(&candidate.account_id).bind(candidate.cached_at)
        .bind(principal).bind(candidate.owner_revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(n == 1, Failure::Conflict);
    Ok(())
}
#[cfg(test)]
mod preview_tests {
    use super::*;
    #[tokio::test]
    async fn only_live_unused_previews_count_toward_limit() {
        let store = crate::storage::installed::DurableStore::connect("sqlite::memory:")
            .await
            .unwrap();
        let db = &store.database;
        crate::storage::db::test_support::seed_user(db, "owner").await;
        for state in ["cancelled", "applied", "preview"] {
            let mut tx = db.write_transaction().await.unwrap();
            sqlx::query("delete from maintenance_previews")
                .execute(&mut **tx.transaction_mut())
                .await
                .unwrap();
            for n in 0..32 {
                put_preview(&mut tx, &format!("{n}"), "owner", "cleanup", 200, "{}", 100)
                    .await
                    .unwrap();
                if state != "preview" {
                    sqlx::query("update maintenance_previews set state=$1 where id=$2")
                        .bind(state)
                        .bind(format!("{n}"))
                        .execute(&mut **tx.transaction_mut())
                        .await
                        .unwrap();
                }
            }
            if state == "preview" {
                assert!(
                    put_preview(&mut tx, "blocked", "owner", "cleanup", 300, "{}", 100)
                        .await
                        .is_err()
                );
                put_preview(&mut tx, "after-expiry", "owner", "cleanup", 300, "{}", 200)
                    .await
                    .unwrap();
            } else {
                put_preview(&mut tx, "next", "owner", "cleanup", 300, "{}", 100)
                    .await
                    .unwrap();
            }
            tx.commit().await.unwrap();
        }
    }
}

pub(crate) async fn discard_expired_import_payloads(database: &Database) -> anyhow::Result<()> {
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    let mut tx = database.write_transaction().await?;
    sqlx::query(
        "update maintenance_previews set payload=''
         where kind='import' and state='preview' and expires_at<=$1 and payload<>''",
    )
    .bind(now)
    .execute(&mut **tx.transaction_mut())
    .await?;
    tx.commit().await
}

pub(crate) async fn put_preview(
    tx: &mut Transaction<'_>,
    id: &str,
    principal: &str,
    kind: &str,
    expires_at: i64,
    payload: &str,
    now: i64,
) -> anyhow::Result<()> {
    // Expired, unapplied intent has never performed an effect. Settled records
    // remain bounded; retries after expiry are unavailable, never new effects.
    sqlx::query("delete from maintenance_previews where principal_id=$1 and ((state='preview' and expires_at<=$3) or expires_at<$2)")
        .bind(principal)
        .bind(now.saturating_sub(7 * 86400))
        .bind(now)
        .execute(&mut **tx.transaction_mut())
        .await?;
    let count: i64 =
        sqlx::query_scalar("select count(*) from maintenance_previews where principal_id=$1 and state='preview' and expires_at>$2")
            .bind(principal)
            .bind(now)
            .fetch_one(&mut **tx.transaction_mut())
            .await?;
    anyhow::ensure!(count < 32, Failure::Busy);
    sqlx::query("insert into maintenance_previews(id,principal_id,kind,revision,expires_at,payload,state) values($1,$2,$3,1,$4,$5,'preview')")
        .bind(id).bind(principal).bind(kind).bind(expires_at).bind(payload).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub(crate) async fn preview(
    tx: &mut Transaction<'_>,
    id: &str,
    principal: &str,
    kind: &str,
) -> anyhow::Result<PreviewRecord> {
    let row: Option<(i64,i64,String,String,Option<String>)> = sqlx::query_as("select revision,expires_at,payload,state,result from maintenance_previews where id=$1 and principal_id=$2 and kind=$3")
        .bind(id).bind(principal).bind(kind).fetch_optional(&mut **tx.transaction_mut()).await?;
    let (revision, expires_at, payload, state, result) = row.ok_or(Failure::Forbidden)?;
    Ok(PreviewRecord {
        revision,
        expires_at,
        payload,
        state,
        result,
    })
}
pub(crate) async fn settle_preview(
    tx: &mut Transaction<'_>,
    id: &str,
    principal: &str,
    expected: i64,
    state: &str,
    result: &str,
) -> anyhow::Result<()> {
    let n = sqlx::query("update maintenance_previews set state=$1,revision=revision+1,result=$2,payload='' where id=$3 and principal_id=$4 and revision=$5 and state='preview'")
        .bind(state).bind(result).bind(id).bind(principal).bind(expected).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(n == 1, Failure::Conflict);
    Ok(())
}
pub(crate) async fn audit(
    tx: &mut Transaction<'_>,
    principal: &str,
    now: i64,
    operation: &str,
    outcome: &str,
) -> anyhow::Result<()> {
    // Callers supply static operation/outcome vocabulary, never raw errors.
    sqlx::query(
        "insert into maintenance_audit(principal_id,at,operation,outcome) values($1,$2,$3,$4)",
    )
    .bind(principal)
    .bind(now)
    .bind(operation)
    .bind(outcome)
    .execute(&mut **tx.transaction_mut())
    .await?;
    sqlx::query("delete from maintenance_audit where sequence not in(select sequence from maintenance_audit order by sequence desc limit 1024)")
        .execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub(crate) async fn events(
    tx: &mut Transaction<'_>,
    principal: &str,
) -> anyhow::Result<Vec<DiagnosticEvent>> {
    let rows: Vec<(i64,String,String)> = sqlx::query_as("select at,operation,outcome from maintenance_audit where principal_id=$1 order by sequence desc limit 100")
        .bind(principal).fetch_all(&mut **tx.transaction_mut()).await?;
    Ok(rows
        .into_iter()
        .filter(|(_, operation, outcome)| {
            ["retention", "cleanup", "export", "import", "infrastructure"]
                .contains(&operation.as_str())
                && [
                    "accepted",
                    "saved",
                    "previewed",
                    "applied",
                    "cancelled",
                    "verified",
                    "unknown",
                ]
                .contains(&outcome.as_str())
        })
        .map(|(at, operation, outcome)| DiagnosticEvent {
            at,
            operation,
            outcome,
        })
        .collect())
}
/// The existing row retains the settings revision; old interrupted gate states
/// do not block an idempotent local setting save.
pub(crate) async fn gate(database: &Database) -> anyhow::Result<(i64, String)> {
    let revision = sqlx::query_scalar("select revision from infrastructure_write_gate where id=1")
        .fetch_one(database.pool())
        .await?;
    Ok((revision, "idle".into()))
}
pub(crate) async fn advance_infrastructure_revision(
    tx: &mut Transaction<'_>,
    expected: i64,
) -> anyhow::Result<()> {
    let changed = sqlx::query("update infrastructure_write_gate set revision=revision+1,state='idle',operation_id=null,principal_id=null where id=1 and revision=$1")
        .bind(expected).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(changed == 1, Failure::Conflict);
    Ok(())
}
