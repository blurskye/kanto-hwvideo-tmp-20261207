//! Existing-owner pairing. A public endpoint address alone grants no access.

use super::{IrohDevice, IrohInvitation, MachineService};
use crate::{
    identity::{caller::AuthenticatedCaller, secrets_match, Principal},
    storage::db::queries::machines,
};
use base64::Engine;
use sha2::{Digest, Sha256};

pub fn secret_hash(secret: &[u8; 32]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(Sha256::digest(secret))
}

/// Definitive access refusals, distinct from failures reading or updating device state.
#[derive(Debug)]
pub enum MachineAccessError {
    DeviceProofRefused(&'static str),
    AdminRequired,
}

impl std::fmt::Display for MachineAccessError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DeviceProofRefused(message) => f.write_str(message),
            Self::AdminRequired => f.write_str("Administrator access is required."),
        }
    }
}

impl std::error::Error for MachineAccessError {}

pub(super) fn validate_new_device_id(device_id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        device_id.strip_prefix("dev_").is_some_and(|suffix| {
            (20..=32).contains(&suffix.len())
                && suffix
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        }),
        "Invalid device identity."
    );
    Ok(())
}

impl MachineService {
    pub async fn require_admin(&self, principal: &Principal) -> anyhow::Result<()> {
        anyhow::ensure!(
            principal.is_admin()
                && self
                    .identity
                    .user_role(principal.user_id())
                    .await?
                    .as_deref()
                    == Some("admin"),
            MachineAccessError::AdminRequired
        );
        Ok(())
    }

    pub async fn create_bootstrap_invitation(
        &self,
        id: &str,
        hash: &str,
        expires_at: i64,
        now: i64,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.identity.owner_configured().await?,
            "The runtime is already initialized."
        );
        anyhow::ensure!(
            now >= 0 && expires_at > now && expires_at.saturating_sub(now) <= 900,
            "Pairing invitations expire within 15 minutes."
        );
        self.create_iroh_invitation(&IrohInvitation {
            id: id.into(),
            secret_hash: hash.into(),
            purpose: "bootstrap_owner".into(),
            target_user_id: None,
            expires_at,
            consumed_at: None,
            consumed_by_endpoint_id: None,
            created_by_user_id: None,
            created_at: now,
        })
        .await
    }

    pub async fn create_pairing_invitation(
        &self,
        caller: &AuthenticatedCaller,
        id: &str,
        hash: &str,
        expires_at: i64,
        now: i64,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            now >= 0 && expires_at > now && expires_at.saturating_sub(now) <= 900,
            "Pairing invitations expire within 15 minutes."
        );
        anyhow::ensure!(
            (20..=64).contains(&id.len()) && hash.len() == 43,
            "Invalid invitation identity."
        );
        let principal = caller.principal();
        caller.require_resources(&self.database, principal.user_id(), &caller.custody())?;
        let mut tx = self.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let created_at = i64::try_from(crate::storage::unix_timestamp()?)?;
        anyhow::ensure!(expires_at > created_at, "Pairing invitation expired.");
        machines::create_invitation(
            &mut tx,
            &IrohInvitation {
                id: id.into(),
                secret_hash: hash.into(),
                purpose: "pair_device".into(),
                target_user_id: Some(principal.user_id().into()),
                expires_at,
                consumed_at: None,
                consumed_by_endpoint_id: None,
                created_by_user_id: Some(principal.user_id().into()),
                created_at,
            },
        )
        .await?;
        tx.commit().await
    }

    /// Checks the transport-authenticated peer, device proof and current user state on EVERY call.
    pub async fn authenticate_device(
        &self,
        endpoint_id: &str,
        device_id: &str,
        secret: &[u8; 32],
        now: i64,
    ) -> anyhow::Result<Principal> {
        anyhow::ensure!(
            device_id.len() <= 80 && endpoint_id.len() <= 128 && now >= 0,
            MachineAccessError::DeviceProofRefused("Invalid device proof.")
        );
        let (user, role, hash, last_seen) =
            machines::active_device(&self.database, device_id, endpoint_id)
                .await?
                .ok_or(MachineAccessError::DeviceProofRefused(
                    "Device is not authorized.",
                ))?;
        anyhow::ensure!(
            secrets_match(hash.as_bytes(), secret_hash(secret).as_bytes()),
            MachineAccessError::DeviceProofRefused("Device is not authorized.")
        );
        self.record_last_seen(device_id, last_seen, now);
        Ok(Principal::verified(user, role))
    }

    fn record_last_seen(&self, device_id: &str, last_seen: i64, now: i64) {
        const UPDATE_INTERVAL_SECONDS: i64 = 60;
        let cutoff = now - UPDATE_INTERVAL_SECONDS;
        if last_seen > cutoff {
            return;
        }
        let Some(lifecycle) = self.lifecycle.upgrade() else {
            return;
        };
        // Keep at most one advisory write pending without reserving the
        // database writer while waiting for a blocking worker.
        let Ok(pending) = self.last_seen_write.clone().try_lock_owned() else {
            return;
        };
        let database = self.database.clone();
        let device_id = device_id.to_owned();
        let runtime = tokio::runtime::Handle::current();
        let _ = lifecycle.spawn_blocking_effect(None, move || {
            let _pending = pending;
            runtime.block_on(machines::record_last_seen(
                &database, &device_id, now, cutoff,
            ));
        });
    }

    pub async fn revoke_device(
        &self,
        caller: &AuthenticatedCaller,
        device_id: &str,
    ) -> anyhow::Result<bool> {
        anyhow::ensure!(device_id.len() <= 80, "Invalid device identity.");
        caller.require_resources(
            &self.database,
            caller.principal().user_id(),
            &caller.custody(),
        )?;
        let mut tx = self.database.write_transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let now = i64::try_from(crate::storage::unix_timestamp()?)?;
        let revoked = machines::revoke_device_in(&mut tx, device_id, now).await?;
        tx.commit().await?;
        Ok(revoked)
    }

    /// Consumes the invitation and creates its device in one transaction. Replays never re-enroll.
    /// A lost successful response is recovered by authenticate_device using the saved client proof.
    pub async fn pair_device(
        &self,
        invitation_id: &str,
        invitation_secret: &[u8; 32],
        endpoint_id: &str,
        device_id: &str,
        device_name: &str,
        device_secret: &[u8; 32],
        now: i64,
    ) -> anyhow::Result<Principal> {
        anyhow::ensure!(
            now >= 0 && (20..=64).contains(&invitation_id.len()),
            "Invalid invitation."
        );
        anyhow::ensure!(
            endpoint_id.len() == 64 && endpoint_id.bytes().all(|c| c.is_ascii_hexdigit()),
            "Invalid endpoint identity."
        );
        validate_new_device_id(device_id)?;
        let name = kanto_contracts::machines::parse_device_name(device_name).ok_or_else(|| {
            anyhow::anyhow!("Device name must contain 1–64 printable characters.")
        })?;
        anyhow::ensure!(*device_secret != [0; 32], "Invalid device proof.");
        self.valid_invitation(invitation_id, invitation_secret, now)
            .await?;
        let claim_secret_hash = secret_hash(invitation_secret);
        let device_secret_hash = secret_hash(device_secret);
        // One atomic claim/insert; the domain then re-authenticates the saved proof.
        machines::consume_pairing_invitation(
            &self.database,
            invitation_id,
            &claim_secret_hash,
            endpoint_id,
            device_id,
            name,
            &device_secret_hash,
        )
        .await?;
        let now = i64::try_from(crate::storage::unix_timestamp()?)?;
        self.authenticate_device(endpoint_id, device_id, device_secret, now)
            .await
    }

    pub async fn devices(&self, principal: &Principal) -> anyhow::Result<Vec<IrohDevice>> {
        self.require_admin(principal).await?;
        self.list_iroh_devices().await
    }
}
