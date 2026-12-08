//! The SAME memory journal, canonical writer and scoped read snapshot.
use super::super::settings_context_memory as settings;
use crate::{
    identity::caller::{OriginalAuthorityCapture, OriginalAuthorityOrigin},
    storage::db::Transaction,
};
use kanto_contracts::memory::{operations::*, MemoryScope, StoredMemory};

pub(crate) struct Original {
    pub intent: String,
    pub status: MemoryOperationStatus,
}

pub(crate) async fn scope_epoch(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: Option<i64>,
) -> anyhow::Result<Option<i64>> {
    settings::authorize(tx, principal, chat).await?;
    match chat {
        None => Ok(None),
        // User-only Forget has no chat binding that can change.
        Some(0) => Ok(Some(0)),
        Some(chat) => Ok(Some(
            sqlx::query_scalar("select epoch from memory_original_scope_epochs where chat_id=$1")
                .bind(chat)
                .fetch_optional(&mut **tx.transaction_mut())
                .await?
                .ok_or_else(|| anyhow::anyhow!("Original memory scope epoch is unavailable."))?,
        )),
    }
}
pub(crate) async fn project(tx: &mut Transaction<'_>, chat: i64) -> anyhow::Result<Option<i64>> {
    Ok(
        sqlx::query_scalar("select project_id from chats where id=$1")
            .bind(chat)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?
            .ok_or_else(|| anyhow::anyhow!("Original chat is unavailable."))?,
    )
}
pub(crate) async fn require_memory_scope(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
    memory: &StoredMemory,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        if chat == 0 {
            memory.scope == MemoryScope::User && memory.owner_id == principal
        } else {
            match memory.scope {
                MemoryScope::Session => memory.scope_id == chat,
                MemoryScope::Project => project(tx, chat).await? == Some(memory.scope_id),
                MemoryScope::User => memory.owner_id == principal,
                MemoryScope::Bot => {
                    super::super::settings_context_memory::owns_chat_bot_in(
                        tx,
                        principal,
                        chat,
                        &memory.owner_id,
                    )
                    .await?
                }
            }
        },
        "Original memory scope changed."
    );
    Ok(())
}
pub(crate) async fn mutation_exists_in(
    tx: &mut Transaction<'_>,
    operation: &str,
) -> anyhow::Result<bool> {
    Ok(
        sqlx::query_scalar("select exists(select 1 from memory_mutations where mutation_id=$1)")
            .bind(operation)
            .fetch_one(&mut **tx.transaction_mut())
            .await?,
    )
}

pub(crate) async fn operation_exists_in(
    tx: &mut Transaction<'_>,
    operation: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from memory_original_operations where operation_id=$1)",
    )
    .bind(operation)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}

/// Exact ID lookup; neither latest record nor row absence adjudicates intent.
pub(crate) async fn find(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &MemoryOperationReference,
) -> anyhow::Result<Option<Original>> {
    type Row = (
        String,
        String,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<i64>,
        String,
        Option<String>,
        Option<String>,
        Option<String>,
        Option<i64>,
    );
    let row: Option<Row> = sqlx::query_as("select principal_id,fingerprint,chat_id,runtime_id,original_intent,expected_revision,state,refusal,settings_result,memory_id,memory_version from memory_original_operations where operation_id=$1")
        .bind(&reference.operation_id).fetch_optional(&mut **tx.transaction_mut()).await
        .map_err(|_| anyhow::anyhow!("Original memory journal could not be read."))?;
    let Some((
        owner,
        fingerprint,
        chat,
        runtime,
        intent,
        revision,
        state,
        refusal,
        saved_settings,
        id,
        version,
    )) = row
    else {
        return Ok(None);
    };
    anyhow::ensure!(
        owner == principal && fingerprint == reference.fingerprint,
        crate::memory::service::original::ReferenceConflict
    );
    settings::authorize(tx, principal, chat).await?;
    let (Some(runtime), Some(intent), Some(revision)) = (runtime, intent, revision) else {
        anyhow::bail!("Original memory journal could not be read.");
    };
    anyhow::ensure!(
        runtime == reference.runtime_id,
        "Original memory runtime differs."
    );
    anyhow::ensure!(
        intent.len() <= 65536,
        "Original memory journal exceeds bounds."
    );
    let decoded: MemoryOperationIntent = serde_json::from_str(&intent)
        .map_err(|_| anyhow::anyhow!("Original memory intent is unavailable."))?;
    anyhow::ensure!(
        decoded.operation_id() == reference.operation_id
            && decoded.chat_id() == chat
            && decoded.expected_revision() == revision
            && crate::memory::service::original::fingerprint(&decoded)? == fingerprint,
        "Original memory intent does not match its receipt."
    );
    let outcome = match state.as_str() {
        "unknown" => MemoryOperationOutcome::Unknown,
        "refused" => MemoryOperationOutcome::Refused(match refusal.as_deref() {
            Some("version_conflict") => MemoryOperationRefusal::VersionConflict,
            Some("disabled") => MemoryOperationRefusal::Disabled,
            Some("invalid_intent") => MemoryOperationRefusal::InvalidIntent,
            Some("scope_changed") => MemoryOperationRefusal::ScopeChanged,
            _ => anyhow::bail!("Original memory refusal is unavailable."),
        }),
        "confirmed_settings" => MemoryOperationOutcome::ConfirmedSettings(serde_json::from_str(
            saved_settings
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Original settings receipt is unavailable."))?,
        )?),
        "confirmed_memory" => {
            let memory = super::load_memory_in(
                tx,
                id.as_deref()
                    .ok_or_else(|| anyhow::anyhow!("Original memory result is unavailable."))?,
                Some(u64::try_from(version.ok_or_else(|| {
                    anyhow::anyhow!("Original version is unavailable.")
                })?)?),
            )
            .await?
            .ok_or_else(|| anyhow::anyhow!("Original memory version is unavailable."))?;
            require_memory_scope(
                tx,
                principal,
                chat.ok_or_else(|| anyhow::anyhow!("Original scope is unavailable."))?,
                &memory,
            )
            .await?;
            MemoryOperationOutcome::ConfirmedMemory(memory)
        }
        _ => anyhow::bail!("Original memory outcome is unavailable."),
    };
    let status = MemoryOperationStatus {
        reference: reference.clone(),
        expected_revision: Some(revision),
        outcome,
    };
    anyhow::ensure!(
        status.matches(&SubmitMemoryOperation {
            reference: reference.clone(),
            intent: decoded
        }),
        "Original receipt does not match intent."
    );
    Ok(Some(Original { intent, status }))
}

/// Accepted exact local intent precedes canonical writes, all in ONE transaction.
pub(crate) async fn record_intent(
    tx: &mut Transaction<'_>,
    capture: &OriginalAuthorityCapture,
    submitted: &SubmitMemoryOperation,
    scope: Option<i64>,
    intent: &str,
) -> anyhow::Result<()> {
    let (origin, hash, epoch, device, endpoint) = match capture.origin() {
        OriginalAuthorityOrigin::Session { hash, epoch } => {
            ("session", hash.as_str(), *epoch, None, None)
        }
        OriginalAuthorityOrigin::Device {
            id,
            endpoint,
            hash,
            epoch,
        } => (
            "device",
            hash.as_str(),
            *epoch,
            Some(id.as_str()),
            Some(endpoint.as_str()),
        ),
    };
    let r = &submitted.reference;
    sqlx::query("insert into memory_original_operations(operation_id,principal_id,fingerprint,kind,chat_id,scope_epoch,intent_key,owner_epoch,origin,origin_hash,origin_epoch,device_id,endpoint_id,accepted_at,state,runtime_id,original_intent,expected_revision) values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,'unknown',$15,$16,$17)")
        .bind(&r.operation_id).bind(capture.principal()).bind(&r.fingerprint).bind(submitted.intent.kind()).bind(submitted.intent.chat_id()).bind(scope)
        .bind(format!("memory.local.{}", uuid::Uuid::new_v4().simple())).bind(capture.owner_epoch()).bind(origin).bind(hash).bind(epoch).bind(device).bind(endpoint)
        .bind(i64::try_from(crate::storage::unix_timestamp()?)?).bind(&r.runtime_id).bind(intent).bind(submitted.intent.expected_revision())
        .execute(&mut **tx.transaction_mut()).await.map_err(|_| anyhow::anyhow!("Original memory intent was not recorded."))?;
    Ok(())
}
pub(crate) async fn settle(
    tx: &mut Transaction<'_>,
    principal: &str,
    status: &MemoryOperationStatus,
) -> anyhow::Result<()> {
    let (state, refusal, settings_result, id, version) = match &status.outcome {
        MemoryOperationOutcome::ConfirmedSettings(v) => (
            "confirmed_settings",
            None,
            Some(serde_json::to_string(v)?),
            None,
            None,
        ),
        MemoryOperationOutcome::ConfirmedMemory(v) => (
            "confirmed_memory",
            None,
            None,
            Some(v.id.as_str()),
            Some(i64::try_from(v.version)?),
        ),
        MemoryOperationOutcome::Refused(v) => (
            "refused",
            Some(match v {
                MemoryOperationRefusal::VersionConflict => "version_conflict",
                MemoryOperationRefusal::Disabled => "disabled",
                MemoryOperationRefusal::InvalidIntent => "invalid_intent",
                MemoryOperationRefusal::ScopeChanged => "scope_changed",
            }),
            None,
            None,
            None,
        ),
        _ => anyhow::bail!("Unknown memory is not a definitive settlement."),
    };
    let n = sqlx::query("update memory_original_operations set state=$3,refusal=$4,settings_result=$5,memory_id=$6,memory_version=$7 where operation_id=$1 and principal_id=$2 and state='unknown' and runtime_id=$8 and fingerprint=$9 and expected_revision=$10")
        .bind(&status.reference.operation_id).bind(principal).bind(state).bind(refusal).bind(settings_result).bind(id).bind(version)
        .bind(&status.reference.runtime_id).bind(&status.reference.fingerprint).bind(status.expected_revision)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(n == 1, "Original memory settlement lost its identity.");
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;

#[derive(Debug)]
pub(crate) struct OriginalConsentUnavailable;

impl std::fmt::Display for OriginalConsentUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Original provider embedding consent grant was revoked or expired.")
    }
}

impl std::error::Error for OriginalConsentUnavailable {}

/// Rechecks the ORIGINAL Settings session/device and its monotonic epochs. A new
/// login for the same owner cannot revive a revoked consent grant.
pub(crate) async fn require_original_authority_in(
    tx: &mut Transaction<'_>,
    operation: &str,
    principal: &str,
) -> anyhow::Result<()> {
    settings::authorize(tx, principal, None).await?;
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    let valid: bool = sqlx::query_scalar("select exists(select 1 from memory_original_operations o join connector_authority_epochs owner on owner.kind='owner' and owner.id=o.principal_id and owner.epoch=o.owner_epoch where o.operation_id=$1 and o.principal_id=$2 and o.kind='settings' and o.state='confirmed_settings' and ((o.origin='session' and exists(select 1 from auth_sessions s join connector_authority_epochs e on e.kind='session' and e.id=s.token_hash where s.token_hash=o.origin_hash and s.user_id=o.principal_id and s.expires_at>$3 and e.epoch=o.origin_epoch)) or (o.origin='device' and exists(select 1 from iroh_devices d join connector_authority_epochs e on e.kind='device' and e.id=d.id where d.id=o.device_id and d.user_id=o.principal_id and d.endpoint_id=o.endpoint_id and d.auth_secret_hash=o.origin_hash and d.enabled=1 and d.revoked_at is null and e.epoch=o.origin_epoch))))")
        .bind(operation).bind(principal).bind(now).fetch_one(&mut **tx.transaction_mut()).await?;
    if !valid {
        return Err(OriginalConsentUnavailable.into());
    }
    Ok(())
}
