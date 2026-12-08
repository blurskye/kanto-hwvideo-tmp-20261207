//! Display metadata for a transport-authenticated device; never changes its proof.
use super::MachineService;
use crate::identity::Principal;

/// The expected display name no longer matches a live device owned by the caller.
#[derive(Debug)]
pub struct DeviceNameConflict;

impl std::fmt::Display for DeviceNameConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Device changed or is no longer authorized. Reload before saving.")
    }
}

impl std::error::Error for DeviceNameConflict {}

impl MachineService {
    pub async fn device_name(
        &self,
        principal: &Principal,
        device_id: &str,
    ) -> anyhow::Result<String> {
        self.require_admin(principal).await?;
        let device = self
            .iroh_device(device_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Device is unavailable."))?;
        anyhow::ensure!(
            device.enabled && device.revoked_at.is_none() && device.user_id == principal.user_id(),
            "Device is unavailable."
        );
        Ok(device.device_name)
    }

    /// The ingress supplies the device ID from verified transport proof, not JSON.
    pub async fn rename_device(
        &self,
        principal: &Principal,
        device_id: &str,
        expected: &str,
        name: &str,
    ) -> anyhow::Result<String> {
        self.require_admin(principal).await?;
        let name = kanto_contracts::machines::parse_device_name(name)
            .ok_or_else(|| anyhow::anyhow!("Use 1–64 characters without control characters."))?;
        anyhow::ensure!(
            self.rename_device_record(principal.user_id(), device_id, expected, name)
                .await?,
            DeviceNameConflict
        );
        Ok(name.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn rename_preserves_pairing_and_rejects_stale_foreign_and_revoked_writes() {
        let (_fixture, service, caller) = super::super::tests::fixture().await;
        let owner = caller.principal();
        let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        let id = "dev_AAAAAAAAAAAAAAAAAAAAAA";
        let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        service
            .create_pairing_invitation(
                &caller,
                "invite_AAAAAAAAAAAAAAAAAAAAAA",
                &super::super::secret_hash(&[1; 32]),
                now + 900,
                now,
            )
            .await
            .unwrap();
        service
            .pair_device(
                "invite_AAAAAAAAAAAAAAAAAAAAAA",
                &[1; 32],
                &"a".repeat(64),
                id,
                "Phone",
                &[3; 32],
                now,
            )
            .await
            .unwrap();
        let before = service.iroh_device(id).await.unwrap().unwrap();
        assert_eq!(
            service
                .rename_device(owner, id, "Phone", "\nMy phone ")
                .await
                .unwrap(),
            "My phone"
        );
        assert_eq!(service.device_name(owner, id).await.unwrap(), "My phone");
        let after = service.iroh_device(id).await.unwrap().unwrap();
        assert_eq!(after.auth_secret_hash, before.auth_secret_hash);
        assert_eq!(after.endpoint_id, before.endpoint_id);
        assert_eq!(after.user_id, before.user_id);
        assert!(service
            .rename_device(owner, id, "Phone", "Stale")
            .await
            .unwrap_err()
            .is::<DeviceNameConflict>());
        assert!(service
            .rename_device(owner, id, "My phone", "invalid\nname")
            .await
            .is_err());
        assert!(service
            .rename_device(owner, "another-device", "My phone", "Other")
            .await
            .is_err());
        service.revoke_device(&caller, id).await.unwrap();
        assert!(service
            .rename_device(owner, id, "My phone", "Revoked")
            .await
            .is_err());
        assert!(service.device_name(owner, id).await.is_err());
    }
}
