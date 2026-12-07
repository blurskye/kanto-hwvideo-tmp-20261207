//! Strict original submit/status over the existing authenticated transport.
use crate::connection::ClientError;
use kanto_contracts::configuration::{operations::*, Configuration};
use sha2::{Digest, Sha256};
use std::future::Future;

pub fn reference(
    runtime_id: String,
    nonce: String,
    configuration: &Configuration,
) -> Result<ConfigurationOperationReference, ClientError> {
    let bytes = serde_json::to_vec(configuration).map_err(|_| ClientError::InvalidRequest)?;
    if bytes.len() > kanto_contracts::configuration::MAX_CONFIGURATION_BYTES {
        return Err(ClientError::InvalidRequest);
    }
    let digest = Sha256::digest(bytes);
    let reference = ConfigurationOperationReference {
        runtime_id,
        nonce,
        fingerprint: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
    };
    if !reference.valid() {
        return Err(ClientError::InvalidRequest);
    }
    Ok(reference)
}
pub trait ConfigurationOperationsConnection {
    fn submit_configuration_operation(
        &self,
        submitted: SubmitConfigurationOperation,
    ) -> impl Future<Output = Result<ConfigurationOperationStatus, ClientError>>;
    fn configuration_operation_status(
        &self,
        reference: ConfigurationOperationReference,
    ) -> impl Future<Output = Result<ConfigurationOperationStatus, ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> ConfigurationOperationsConnection
    for crate::service::ServiceConnection<T>
{
    async fn submit_configuration_operation(
        &self,
        submitted: SubmitConfigurationOperation,
    ) -> Result<ConfigurationOperationStatus, ClientError> {
        let expected = reference(
            submitted.reference.runtime_id.clone(),
            submitted.reference.nonce.clone(),
            &submitted.configuration,
        )?;
        if expected != submitted.reference {
            return Err(ClientError::InvalidRequest);
        }
        let status: ConfigurationOperationStatus = self
            .json(SUBMIT, serde_json::json!({"submitted": submitted}))
            .await
            .map_err(route_error)?;
        if !status.matches(&submitted)
            || matches!(&status, ConfigurationOperationStatus::NotObserved { .. })
            || !valid_pictures(&status)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(status)
    }
    async fn configuration_operation_status(
        &self,
        reference: ConfigurationOperationReference,
    ) -> Result<ConfigurationOperationStatus, ClientError> {
        if !reference.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let status: ConfigurationOperationStatus = self
            .json(STATUS, serde_json::json!({"reference":reference}))
            .await
            .map_err(route_error)?;
        if !status.valid_for(&reference) || !valid_pictures(&status) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(status)
    }
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn valid_pictures(status: &ConfigurationOperationStatus) -> bool {
    match status {
        ConfigurationOperationStatus::Accepted(receipt) => {
            receipt.configuration.agents.iter().all(|agent| {
                !agent.icon.starts_with("data:")
                    || kanto_platform::avatar::validate_saved(&agent.icon).is_ok()
            })
        }
        _ => true,
    }
}

fn route_error(error: ClientError) -> ClientError {
    match error {
        ClientError::Rejected(404) => ClientError::Incompatible,
        other => other,
    }
}

#[cfg(all(test, feature = "in-process-client"))]
mod tests;
