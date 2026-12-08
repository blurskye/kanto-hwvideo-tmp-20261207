//! Journal statements share the existing configuration writer. No live grants.
use crate::storage::db::Transaction;
use kanto_contracts::configuration::operations::*;

pub(crate) struct Original {
    pub fingerprint: String,
    pub status: ConfigurationOperationStatus,
}

pub(crate) async fn find(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &ConfigurationOperationReference,
) -> anyhow::Result<Option<Original>> {
    let row: Option<(String, String)> = sqlx::query_as(
        "select fingerprint,outcome from configuration_original_operations where runtime_id=$1 and principal_id=$2 and nonce=$3",
    ).bind(&reference.runtime_id).bind(principal).bind(&reference.nonce)
        .fetch_optional(&mut **tx.transaction_mut()).await
        .map_err(|_| anyhow::anyhow!("Original configuration outcome could not be read; no replay is permitted."))?;
    row.map(|(fingerprint, outcome)| {
        anyhow::ensure!(
            outcome.len() <= 2 * 1024 * 1024,
            "Original configuration record exceeds bounds; no replay is permitted."
        );
        let status: ConfigurationOperationStatus =
            serde_json::from_str(&outcome).map_err(|_| {
                anyhow::anyhow!(
                    "Original configuration outcome is unavailable; no replay is permitted."
                )
            })?;
        anyhow::ensure!(
            status.reference().runtime_id == reference.runtime_id
                && status.reference().nonce == reference.nonce,
            "Original configuration identity is inconsistent; no replay is permitted."
        );
        anyhow::ensure!(
            status.valid_for(status.reference())
                && status.reference().fingerprint == fingerprint
                && !matches!(&status, ConfigurationOperationStatus::NotObserved { .. }),
            "Original configuration outcome is inconsistent; no replay is permitted."
        );
        Ok(Original {
            fingerprint,
            status,
        })
    })
    .transpose()
}

/// Settled save outcomes are kept for 30 days. A retry after that is judged by the
/// saved configuration's revision check instead of a stored copy of the document.
const RETENTION_SECONDS: i64 = 30 * 24 * 60 * 60;

pub(crate) async fn record(
    tx: &mut Transaction<'_>,
    principal: &str,
    submitted: &SubmitConfigurationOperation,
    status: &ConfigurationOperationStatus,
) -> anyhow::Result<()> {
    let outcome = serde_json::to_string(status)?;
    anyhow::ensure!(
        outcome.len() <= 2 * 1024 * 1024
            && status.valid_for(&submitted.reference)
            && !matches!(status, ConfigurationOperationStatus::NotObserved { .. }),
        "Original configuration journal exceeds bounds or lacks a definitive outcome."
    );
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    sqlx::query("delete from configuration_original_operations where recorded_at<$1")
        .bind(now - RETENTION_SECONDS)
        .execute(&mut **tx.transaction_mut())
        .await?;
    let changed = sqlx::query(
        "insert into configuration_original_operations(runtime_id,principal_id,nonce,fingerprint,expected_revision,outcome,recorded_at) select $1,$2,$3,$4,$5,$6,$7 where exists(select 1 from users where id=$2 and enabled=true and role='admin')",
    ).bind(&submitted.reference.runtime_id).bind(principal).bind(&submitted.reference.nonce)
        .bind(&submitted.reference.fingerprint).bind(submitted.configuration.revision).bind(outcome)
        .bind(now)
        .execute(&mut **tx.transaction_mut()).await
        .map_err(|_| anyhow::anyhow!("Original configuration outcome could not be recorded; commit was not confirmed."))?
        .rows_affected();
    anyhow::ensure!(
        changed == 1,
        "Original configuration journal lost current ownership; commit was not confirmed."
    );
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests;
