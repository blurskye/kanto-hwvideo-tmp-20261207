//! Remote video jobs and the original proof each media operation was accepted with.
//! Production SQL stays here. The media owner decides when a send, poll, or import may
//! happen, and every check below runs in the same transaction as the write it guards.
use crate::{
    identity::caller::{OriginalAuthorityCapture, OriginalAuthorityOrigin},
    storage::db::Transaction,
};

#[derive(sqlx::FromRow)]
pub(crate) struct RemoteJob {
    pub remote: String,
    pub cancel_requested: bool,
    pub project: String,
    pub chat: Option<i64>,
    pub source_run: Option<String>,
    pub source_run_open: Option<bool>,
}

#[derive(sqlx::FromRow)]
struct ProofRow {
    origin: String,
    owner_epoch: Option<i64>,
    session_hash: Option<String>,
    device_id: Option<String>,
    endpoint_id: Option<String>,
    device_hash: Option<String>,
    origin_epoch: Option<i64>,
    run_id: Option<String>,
}

/// Records the captured proof of a foreground operation. It is written in the
/// acceptance writer, after the operation row it belongs to.
pub(crate) async fn insert_foreground_proof(
    tx: &mut Transaction<'_>,
    operation: &str,
    chat: Option<i64>,
    capture: &OriginalAuthorityCapture,
) -> anyhow::Result<()> {
    match capture.origin() {
        OriginalAuthorityOrigin::Session { hash, epoch } => {
            sqlx::query("insert into media_operation_authority(operation_id,principal_id,origin,owner_epoch,session_hash,origin_epoch,chat_id) values($1,$2,'session',$3,$4,$5,$6)")
                .bind(operation)
                .bind(capture.principal())
                .bind(capture.owner_epoch())
                .bind(hash)
                .bind(*epoch)
                .bind(chat)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
        OriginalAuthorityOrigin::Device {
            id,
            endpoint,
            hash,
            epoch,
        } => {
            sqlx::query("insert into media_operation_authority(operation_id,principal_id,origin,owner_epoch,device_id,endpoint_id,device_hash,origin_epoch,chat_id) values($1,$2,'device',$3,$4,$5,$6,$7,$8)")
                .bind(operation)
                .bind(capture.principal())
                .bind(capture.owner_epoch())
                .bind(id)
                .bind(endpoint)
                .bind(hash)
                .bind(*epoch)
                .bind(chat)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }
    Ok(())
}

/// Records that a run's tool call asked for this operation. The run's own accepted
/// authority is checked by `proof_current` every time it is used.
pub(crate) async fn insert_run_proof(
    tx: &mut Transaction<'_>,
    operation: &str,
    principal: &str,
    run: &str,
    chat: Option<i64>,
) -> anyhow::Result<()> {
    sqlx::query("insert into media_operation_authority(operation_id,principal_id,origin,run_id,chat_id) values($1,$2,'run',$3,$4)")
        .bind(operation)
        .bind(principal)
        .bind(run)
        .bind(chat)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// Whether the proof an operation was accepted with still holds. A foreground proof
/// needs the same admin owner epoch and the exact session or device epoch it captured.
/// A run proof needs the source run's canonical accepted authority.
pub(crate) async fn proof_current(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
) -> anyhow::Result<bool> {
    check_proof(tx, principal, operation, true).await
}

/// Saving an already-received response does not start another provider request.
/// Ordinary Stop is allowed; revocation of the original identity is not.
pub(crate) async fn proof_for_result(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
) -> anyhow::Result<bool> {
    check_proof(tx, principal, operation, false).await
}

async fn check_proof(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    require_open_run: bool,
) -> anyhow::Result<bool> {
    let row: Option<ProofRow> = sqlx::query_as("select origin,owner_epoch,session_hash,device_id,endpoint_id,device_hash,origin_epoch,run_id from media_operation_authority where operation_id=$1 and principal_id=$2")
        .bind(operation)
        .bind(principal)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    let Some(row) = row else {
        return Ok(false);
    };
    if row.origin == "run" {
        let Some(run) = row.run_id.as_deref() else {
            return Ok(false);
        };
        // The run's own authority must still hold, and the run must still be asking for
        // this operation: a cancelled or finished run no longer owns it.
        if require_open_run && !run_open_in(tx, run).await? {
            return Ok(false);
        }
        return Ok(
            crate::storage::db::queries::runs::original_authority::require_current_run_in(tx, run)
                .await
                .is_ok(),
        );
    }
    let owner =
        crate::storage::db::queries::runs::original_authority::owner_epoch_in(tx, principal)
            .await?;
    if owner.is_none() || owner != row.owner_epoch {
        return Ok(false);
    }
    let epoch = if row.origin == "session" {
        let Some(hash) = row.session_hash.as_deref() else {
            return Ok(false);
        };
        let now = i64::try_from(crate::storage::unix_timestamp()?)?;
        crate::storage::db::queries::credentials::named::http_identity::session_epoch(
            tx, principal, hash, now,
        )
        .await
        .ok()
    } else {
        let (Some(device), Some(endpoint), Some(hash)) = (
            row.device_id.as_deref(),
            row.endpoint_id.as_deref(),
            row.device_hash.as_deref(),
        ) else {
            return Ok(false);
        };
        crate::storage::db::queries::machines::device_epoch(tx, principal, device, endpoint, hash)
            .await
            .ok()
    };
    Ok(epoch.is_some() && epoch == row.origin_epoch)
}

/// Saves the provider job name once, in the operation's transaction.
pub(crate) async fn bind_remote_operation(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
    remote: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query("update media_operations set remote_operation=$1 where principal_id=$2 and operation_id=$3 and remote_operation is null")
        .bind(remote)
        .bind(principal)
        .bind(operation)
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected()
        == 1)
}

/// The job of a dispatched operation that is still open, read in the caller's transaction.
pub(crate) async fn remote_job(
    tx: &mut Transaction<'_>,
    principal: &str,
    operation: &str,
) -> anyhow::Result<Option<RemoteJob>> {
    Ok(sqlx::query_as("select m.remote_operation as remote,m.cancel_requested_at is not null as cancel_requested,m.project_id as project,a.chat_id as chat,a.run_id as source_run,(r.lifecycle_status in ('queued','running') and r.cancel_requested_at is null) as source_run_open from media_operations m left join media_operation_authority a on a.operation_id=m.operation_id left join agent_runs r on r.id=a.run_id where m.principal_id=$1 and m.operation_id=$2 and m.state='dispatching' and m.remote_operation is not null")
        .bind(principal)
        .bind(operation)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?)
}

/// Whether a run is still queued or running and has not been asked to cancel.
async fn run_open_in(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<bool> {
    let row: Option<(String, bool)> = sqlx::query_as(
        "select lifecycle_status,cancel_requested_at is not null from agent_runs where id=$1",
    )
    .bind(run)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    Ok(row.is_some_and(|(status, cancelled)| {
        !cancelled && matches!(status.as_str(), "queued" | "running")
    }))
}
