//! Backend-only delegated authority. External senders are NOT login principals.
//! Saved restrictions are explicit upper bounds, never the owner's admin tools.
pub use kanto_contracts::connectors::{ConnectorRestrictions, ConnectorTool, ExactInference};
use serde::{Deserialize, Serialize};

/// Only the policy owner constructs this from a committed verified event and
/// current grant. Deserialize is for protected stored-snapshot recovery ONLY.
/// No Debug: session hashes and external sender identifiers are private custody.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub(crate) struct DelegatedAuthority {
    pub(crate) event_id: String,
    pub(crate) grant_id: String,
    pub(crate) grant_revision: i64,
    pub(crate) owner_id: String,
    pub(crate) bot_id: String,
    pub(crate) connection_id: String,
    pub(crate) connection_revision: i64,
    pub(crate) binding_revision: i64,
    pub(crate) conversation_key: String,
    pub(crate) owner_epoch: i64,
    pub(crate) bot_epoch: i64,
    pub(crate) project_epoch: Option<i64>,
    pub(crate) account_epoch: i64,
    pub(crate) account_scope_epoch: i64,
    pub(crate) session_epoch: i64,
    pub(crate) restrictions: ConnectorRestrictions,
}

/// Session proof comes from authenticated ingress, not public grant requests.
/// No Debug/Serialize/readback; raw session tokens are never retained here.
#[derive(Clone)]
pub struct GrantSession {
    pub(crate) owner_id: String,
    pub(crate) token_hash: String,
    runtime_owner: String,
    owner_epoch: i64,
    origin_epoch: i64,
}
impl GrantSession {
    pub(crate) fn require_runtime(
        &self,
        database: &crate::storage::db::Database,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.runtime_owner
                == crate::storage::db::queries::connectors::delegation::runtime_owner_token(
                    database
                ),
            "Connector grant proof belongs to another runtime generation."
        );
        Ok(())
    }
    pub(crate) async fn require_current(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
        now: i64,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            crate::storage::db::queries::connectors::delegation::origin_epochs(
                tx,
                &self.owner_id,
                &self.token_hash,
                now
            )
            .await?
                == Some((self.owner_epoch, self.origin_epoch)),
            "Connector granting session/device or owner was revoked while this request waited."
        );
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn fixture(
        database: &crate::storage::db::Database,
        owner: &str,
        hash: &str,
    ) -> Self {
        Self {
            owner_id: owner.into(),
            token_hash: hash.into(),
            runtime_owner:
                crate::storage::db::queries::connectors::delegation::runtime_owner_token(database)
                    .into(),
            owner_epoch: 1,
            origin_epoch: 1,
        }
    }
    /// Ingress supplies an opaque proof minted by real pairing authentication,
    /// never a client-provided principal, endpoint, hash or device label.
    pub async fn from_device(
        database: &crate::storage::db::Database,
        principal: &super::Principal,
        authority: crate::machines::DeviceAuthority,
    ) -> anyhow::Result<Self> {
        authority.revalidate().await?;
        anyhow::ensure!(
            principal.is_admin() && authority.principal() == principal,
            "Connector granting device principal differs from this request."
        );
        anyhow::ensure!(
            authority.connector_grant_runtime_matches(database),
            "Connector granting device belongs to another runtime generation."
        );
        let (device, endpoint, secret_hash) = authority.connector_grant_origin();
        let key = format!(
            "device_{}",
            crate::integrations::communication::event_digest(&serde_json::to_vec(&(
                &device,
                &endpoint,
                &secret_hash
            ))?)
        );
        let mut tx = database.write_transaction().await?;
        crate::storage::db::queries::connectors::delegation::register_device_origin(
            &mut tx,
            principal.user_id(),
            &key,
            &device,
            &endpoint,
            &secret_hash,
        )
        .await?;
        let (owner_epoch, origin_epoch) =
            crate::storage::db::queries::connectors::delegation::origin_epochs(
                &mut tx,
                principal.user_id(),
                &key,
                crate::storage::unix_timestamp()? as i64,
            )
            .await?
            .ok_or_else(|| anyhow::anyhow!("Connector device grant origin is unavailable."))?;
        tx.commit().await?;
        Ok(Self {
            owner_id: principal.user_id().into(),
            token_hash: key,
            runtime_owner:
                crate::storage::db::queries::connectors::delegation::runtime_owner_token(database)
                    .into(),
            owner_epoch,
            origin_epoch,
        })
    }
    pub async fn verify(
        database: &crate::storage::db::Database,
        principal: &super::Principal,
        token: &str,
    ) -> anyhow::Result<Self> {
        let now = crate::storage::unix_timestamp()? as i64;
        let verified = super::IdentityService::new(database.clone())
            .authenticate(token, now)
            .await?;
        anyhow::ensure!(
            principal.is_admin() && verified.as_ref() == Some(principal),
            "Connector delegation requires a current verified administrator session."
        );
        let token_hash = super::token_hash(token);
        let mut tx = database.transaction().await?;
        let (owner_epoch, origin_epoch) =
            crate::storage::db::queries::connectors::delegation::origin_epochs(
                &mut tx,
                principal.user_id(),
                &token_hash,
                now,
            )
            .await?
            .ok_or_else(|| anyhow::anyhow!("Connector session grant origin is unavailable."))?;
        tx.commit().await?;
        Ok(Self {
            owner_id: principal.user_id().into(),
            token_hash,
            runtime_owner:
                crate::storage::db::queries::connectors::delegation::runtime_owner_token(database)
                    .into(),
            owner_epoch,
            origin_epoch,
        })
    }
}
