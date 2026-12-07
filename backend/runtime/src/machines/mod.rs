//! Owns runtime pairing invitations, registered devices and checks for revoked device access.
//! `MachineService::create_pairing_invitation`, `pair_device`, `devices` and
//! `revoke_device` manage pairing; `DeviceAuthority::revalidate` checks current access.
//! It does not open network listeners or select a frontend's runtime; the API
//! handles connections and frontend clients handle selection.

mod authority;
pub mod browser_profile;
mod pairing;
mod profile;
mod setup_code;
pub use authority::DeviceAuthority;
pub use pairing::{secret_hash, MachineAccessError};
pub use profile::DeviceNameConflict;
#[cfg(test)]
mod tests;

use crate::{
    identity::IdentityService,
    resources::RuntimeLifecycle,
    storage::db::{queries::machines as machine_queries, Database},
};
use std::sync::{Arc, Weak};

#[derive(Clone)]
pub struct MachineService {
    database: Database,
    identity: IdentityService,
    lifecycle: Weak<RuntimeLifecycle>,
    last_seen_write: Arc<tokio::sync::Mutex<()>>,
    setup_codes: Arc<tokio::sync::Mutex<setup_code::Codes>>,
}

impl MachineService {
    pub fn new(database: Database, identity: IdentityService) -> Self {
        Self {
            database,
            identity,
            lifecycle: Weak::new(),
            last_seen_write: Default::default(),
            setup_codes: Default::default(),
        }
    }

    pub(crate) fn bind_lifecycle(&mut self, lifecycle: &Arc<RuntimeLifecycle>) {
        self.lifecycle = Arc::downgrade(lifecycle);
    }

    /// Create the machine schema. Safe to run repeatedly against real records.
    pub async fn migrate(&self) -> anyhow::Result<()> {
        machine_queries::migrate(&self.database).await
    }

    pub(crate) async fn create_iroh_invitation(
        &self,
        invitation: &IrohInvitation,
    ) -> anyhow::Result<()> {
        let mut tx = self.database.write_transaction().await?;
        machine_queries::create_invitation(&mut tx, invitation).await?;
        tx.commit().await
    }

    pub async fn iroh_invitation(&self, id: &str) -> anyhow::Result<Option<IrohInvitation>> {
        machine_queries::invitation(&self.database, id).await
    }

    pub async fn claim_initial_admin_via_iroh(
        &self,
        invitation_id: &str,
        invitation_secret: &[u8; 32],
        endpoint_id: &str,
        device_id: &str,
        device_name: &str,
        device_secret: &[u8; 32],
        username: &str,
        password: &str,
        now: i64,
    ) -> anyhow::Result<String> {
        let username = crate::identity::setup_username(username)?;
        pairing::validate_new_device_id(device_id)?;
        let device_name =
            kanto_contracts::machines::parse_device_name(device_name).ok_or_else(|| {
                anyhow::anyhow!("Device name must contain 1–64 printable characters.")
            })?;
        anyhow::ensure!(*device_secret != [0; 32], "Device proof is invalid.");
        self.valid_invitation(invitation_id, invitation_secret, now)
            .await?;
        let password_hash = self.identity.hash_password(password).await?;
        let user_id = format!("usr_{}", uuid::Uuid::new_v4().simple());
        let device = IrohDevice {
            id: device_id.into(),
            endpoint_id: endpoint_id.into(),
            user_id: user_id.clone(),
            device_name: device_name.into(),
            auth_secret_hash: secret_hash(device_secret),
            enabled: true,
            created_at: now,
            last_seen_at: now,
            revoked_at: None,
        };
        machine_queries::claim_initial_admin_via_iroh(
            &self.database,
            invitation_id,
            &secret_hash(invitation_secret),
            endpoint_id,
            &device,
            username,
            &password_hash,
        )
        .await?;
        Ok(user_id)
    }

    pub async fn valid_invitation(
        &self,
        id: &str,
        secret: &[u8; 32],
        now: i64,
    ) -> anyhow::Result<IrohInvitation> {
        let invitation = self.iroh_invitation(id).await?.ok_or_else(|| {
            anyhow::anyhow!("The invitation is invalid, expired, or already used.")
        })?;
        anyhow::ensure!(
            invitation.consumed_at.is_none()
                && invitation.expires_at > now
                && crate::identity::secrets_match(
                    invitation.secret_hash.as_bytes(),
                    secret_hash(secret).as_bytes()
                ),
            "The invitation is invalid, expired, or already used."
        );
        Ok(invitation)
    }

    pub async fn list_iroh_devices(&self) -> anyhow::Result<Vec<IrohDevice>> {
        machine_queries::list_devices(&self.database).await
    }

    pub async fn iroh_device(&self, id: &str) -> anyhow::Result<Option<IrohDevice>> {
        machine_queries::device(&self.database, id).await
    }

    pub async fn has_active_iroh_endpoint(&self, endpoint_id: &str) -> anyhow::Result<bool> {
        machine_queries::has_active_endpoint(&self.database, endpoint_id).await
    }

    pub(super) async fn rename_device_record(
        &self,
        user_id: &str,
        device_id: &str,
        expected: &str,
        name: &str,
    ) -> anyhow::Result<bool> {
        machine_queries::rename_device(&self.database, user_id, device_id, expected, name).await
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrohInvitation {
    pub id: String,
    pub secret_hash: String,
    pub purpose: String,
    pub target_user_id: Option<String>,
    pub expires_at: i64,
    pub consumed_at: Option<i64>,
    pub consumed_by_endpoint_id: Option<String>,
    pub created_by_user_id: Option<String>,
    pub created_at: i64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IrohDevice {
    pub id: String,
    pub endpoint_id: String,
    pub user_id: String,
    pub device_name: String,
    pub auth_secret_hash: String,
    pub enabled: bool,
    pub created_at: i64,
    pub last_seen_at: i64,
    pub revoked_at: Option<i64>,
}
