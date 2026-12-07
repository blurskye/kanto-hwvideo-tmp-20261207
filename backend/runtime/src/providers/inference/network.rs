//! Capture the exact account/provider egress before entering provider credential
//! rotation custody. This never selects another account or retries an effect.
use crate::{
    configuration::network::{CapturedHttpClient, NetworkSettings, NetworkTarget},
    credentials::CredentialCustody,
    storage::db::Database,
};

pub(crate) async fn capture(
    database: &Database,
    custody: &CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    principal: &str,
    provider: &str,
    account: Option<&str>,
) -> anyhow::Result<CapturedHttpClient> {
    anyhow::ensure!(
        std::ptr::eq(custody.operations().as_ref(), operation),
        "Provider credential and network custody owners do not match."
    );
    let settings = NetworkSettings::new(database.clone(), custody.clone());
    settings
        .http_client(
            principal,
            None,
            &NetworkTarget {
                provider_id: Some(provider.to_owned()),
                account_id: account.map(str::to_owned),
                consumer: None,
            },
            now()?,
        )
        .await
        .map(|client| client.require_ready_account())
        .map_err(|_| {
            anyhow::anyhow!("Provider egress could not be captured; no provider request was sent.")
        })
}

/// Bound finite provider bodies before waiting for bytes, and again while reading.
pub(in crate::providers) async fn read_bounded_bytes(
    mut response: reqwest::Response,
    limit: usize,
    idle_timeout: Option<std::time::Duration>,
) -> anyhow::Result<Vec<u8>> {
    anyhow::ensure!(
        response
            .content_length()
            .is_none_or(|length| length <= limit as u64),
        "Provider response exceeds {limit} bytes"
    );
    let mut bytes = Vec::new();
    loop {
        let chunk = match idle_timeout {
            Some(idle) => tokio::time::timeout(idle, response.chunk())
                .await
                .map_err(|_| super::ProviderTimeout::TransportIdle)?,
            None => response.chunk().await,
        }?;
        let Some(chunk) = chunk else {
            return Ok(bytes);
        };
        anyhow::ensure!(
            chunk.len() <= limit - bytes.len(),
            "Provider response exceeds {limit} bytes"
        );
        bytes.extend_from_slice(&chunk);
    }
}

pub(super) fn now() -> anyhow::Result<i64> {
    i64::try_from(crate::storage::unix_timestamp()?)
        .map_err(|_| anyhow::anyhow!("Provider egress clock is unavailable."))
}

pub(in crate::providers) async fn dispatch(
    client: &CapturedHttpClient,
) -> anyhow::Result<&reqwest::Client> {
    client.for_dispatch(now()?).await.map_err(|_| {
        anyhow::anyhow!(
            "Captured provider egress is no longer authorized; no new request was sent."
        )
    })
}

/// Same authoritative attempt control at every auxiliary auth/refresh dispatch.
/// A started request remains unknown after cancellation; never replay it.
pub(crate) struct AttemptDispatch {
    pub control: std::sync::Arc<super::attempt::AttemptControl>,
    pub effect: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
}
impl crate::configuration::network::HttpDispatchGuard for AttemptDispatch {
    fn authorize(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            if self.control.is_cancelled() {
                return Err(super::attempt::AttemptCancelled.into());
            }
            self.effect.authorize().await?;
            if self.control.begin_send() {
                Ok(())
            } else {
                Err(super::attempt::AttemptCancelled.into())
            }
        })
    }
    fn authorize_effect(
        &self,
        effect: crate::configuration::network::HttpDispatchEffect,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            if self.control.is_cancelled() {
                return Err(super::attempt::AttemptCancelled.into());
            }
            self.effect.authorize_effect(effect).await?;
            if self.control.is_cancelled() {
                return Err(super::attempt::AttemptCancelled.into());
            }
            if effect == crate::configuration::network::HttpDispatchEffect::Current
                || self.control.begin_send()
            {
                Ok(())
            } else {
                Err(super::attempt::AttemptCancelled.into())
            }
        })
    }
    /// Read-only, after the final transport wait. The inner owner's check runs first, and
    /// the attempt is checked only after its last await. So a cancel that landed while that
    /// check was parked still refuses the send. Nothing here calls `begin_send` or reserves.
    fn authorize_after_transport(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.effect.authorize_after_transport().await?;
            self.control.ensure_active()
        })
    }
}

#[cfg(test)]
mod tests;
