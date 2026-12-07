//! Opaque continuation proof minted only by actual device authentication.
//! Rechecks use the same machine service, not caller labels or a different store.
use super::{secret_hash, MachineAccessError, MachineService};
use crate::identity::{secrets_match, Principal};

#[derive(Clone)]
pub struct DeviceAuthority {
    service: MachineService,
    principal: Principal,
    endpoint_id: String,
    device_id: String,
    secret_hash: String,
}

impl DeviceAuthority {
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// The paired device this proof names, as a stable label. Every request from one
    /// device gets the same label and no two devices share one, so each device owns its
    /// own browser input lease. The label is internal and never shown to clients.
    pub fn device_binding(&self) -> String {
        format!("device:{}", self.device_id)
    }

    /// Backend-only origin custody for the connector grant owner. Never expose
    /// this tuple on contracts, Debug, logs or public transport. The consumer
    /// must first revalidate this already-authenticated proof and current role.
    pub(crate) fn connector_grant_origin(&self) -> (String, String, String) {
        (
            self.device_id.clone(),
            self.endpoint_id.clone(),
            self.secret_hash.clone(),
        )
    }

    /// Backend-only exact installed database identity; equal URLs or owner IDs
    /// cannot transplant an authenticated device proof into another runtime.
    pub(crate) fn connector_grant_runtime_matches(
        &self,
        database: &crate::storage::db::Database,
    ) -> bool {
        self.service.database.same_instance(database)
    }

    /// No secret-bearing Debug/serialization and no public unchecked constructor.
    /// This is a live check on every continuation, not permanent admitted authority.
    pub async fn revalidate(&self) -> anyhow::Result<()> {
        let device = self.service.iroh_device(&self.device_id).await?.ok_or(
            MachineAccessError::DeviceProofRefused("Device authority is unavailable."),
        )?;
        anyhow::ensure!(
            device.enabled
                && device.revoked_at.is_none()
                && device.endpoint_id == self.endpoint_id
                && device.user_id == self.principal.user_id()
                && secrets_match(
                    device.auth_secret_hash.as_bytes(),
                    self.secret_hash.as_bytes()
                ),
            MachineAccessError::DeviceProofRefused("Device authority was revoked or changed.")
        );
        let role = self
            .service
            .identity
            .user_role(self.principal.user_id())
            .await?
            .ok_or(MachineAccessError::DeviceProofRefused(
                "Device principal is unavailable.",
            ))?;
        anyhow::ensure!(
            Principal::verified(self.principal.user_id().into(), role) == self.principal,
            MachineAccessError::DeviceProofRefused("Device principal authority changed.")
        );
        Ok(())
    }
}

impl MachineService {
    pub async fn authenticate_device_authority(
        &self,
        endpoint_id: &str,
        device_id: &str,
        secret: &[u8; 32],
        now: i64,
    ) -> anyhow::Result<DeviceAuthority> {
        let principal = self
            .authenticate_device(endpoint_id, device_id, secret, now)
            .await?;
        let proof = DeviceAuthority {
            service: self.clone(),
            principal,
            endpoint_id: endpoint_id.into(),
            device_id: device_id.into(),
            secret_hash: secret_hash(secret),
        };
        proof.revalidate().await?;
        Ok(proof)
    }
}
