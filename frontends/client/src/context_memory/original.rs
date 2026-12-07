//! Original submit/status on the existing authenticated connection. No retry.
use crate::connection::ClientError;
use kanto_contracts::memory::operations::*;
use sha2::{Digest, Sha256};
use std::future::Future;

pub fn reference(
    runtime_id: String,
    intent: &MemoryOperationIntent,
) -> Result<MemoryOperationReference, ClientError> {
    let bytes = serde_json::to_vec(intent).map_err(|_| ClientError::InvalidRequest)?;
    if bytes.len() > 65536 {
        return Err(ClientError::InvalidRequest);
    }
    let reference = MemoryOperationReference {
        runtime_id,
        operation_id: intent.operation_id().into(),
        fingerprint: Sha256::digest(bytes)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    };
    if !reference.valid() {
        return Err(ClientError::InvalidRequest);
    }
    Ok(reference)
}
pub trait MemoryOperationsConnection {
    fn submit_memory_operation(
        &self,
        submitted: SubmitMemoryOperation,
    ) -> impl Future<Output = Result<MemoryOperationStatus, ClientError>>;
    fn memory_operation_status(
        &self,
        reference: MemoryOperationReference,
    ) -> impl Future<Output = Result<MemoryOperationStatus, ClientError>>;
}
impl<T: crate::service::Transport> MemoryOperationsConnection
    for crate::service::ServiceConnection<T>
{
    async fn submit_memory_operation(
        &self,
        submitted: SubmitMemoryOperation,
    ) -> Result<MemoryOperationStatus, ClientError> {
        if reference(submitted.reference.runtime_id.clone(), &submitted.intent)?
            != submitted.reference
        {
            return Err(ClientError::InvalidRequest);
        }
        let status: MemoryOperationStatus = self
            .json(SUBMIT, serde_json::json!({"submitted":submitted}))
            .await?;
        if !status.matches(&submitted)
            || matches!(status.outcome, MemoryOperationOutcome::NotObserved)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(status)
    }
    async fn memory_operation_status(
        &self,
        reference: MemoryOperationReference,
    ) -> Result<MemoryOperationStatus, ClientError> {
        if !reference.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let status: MemoryOperationStatus = self
            .json(STATUS, serde_json::json!({"reference":reference}))
            .await?;
        if !status.valid_for(&reference) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(status)
    }
}

#[cfg(all(test, feature = "in-process-client"))]
mod tests;
