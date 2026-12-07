//! Backend-only proof minted from the installed runtime's ACTUAL authenticated
//! session/device. No public JSON grants, Debug, serialization or raw-token view.
use crate::{
    configuration::network::HttpDispatchGuard,
    credentials::CredentialCustody,
    identity::Principal,
    machines::{DeviceAuthority, MachineAccessError},
    resources::{Admission, RuntimeResources},
    storage::db::queries::{
        credentials::named::{http_identity as queries, Denied},
        machines,
        runs::original_authority,
    },
};
use std::{future::Future, pin::Pin};

#[cfg(any(test, feature = "test-support"))]
pub mod test_support;

/// The original caller's session, device or owner authority no longer matches.
#[derive(Debug)]
pub struct CallerRevoked;

impl std::fmt::Display for CallerRevoked {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("The original sign-in or paired device is no longer authorized.")
    }
}

impl std::error::Error for CallerRevoked {}

#[derive(Debug)]
pub enum CallerRefusal {
    Invalid,
    Stopping,
}

impl std::fmt::Display for CallerRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Invalid => "Caller is no longer authenticated.",
            Self::Stopping => "Runtime is stopping.",
        })
    }
}

impl std::error::Error for CallerRefusal {}

impl CallerRefusal {
    pub fn is_invalid(error: &anyhow::Error) -> bool {
        matches!(error.downcast_ref::<Self>(), Some(Self::Invalid))
            || error.is::<CallerRevoked>()
            || matches!(
                error.downcast_ref::<MachineAccessError>(),
                Some(MachineAccessError::DeviceProofRefused(_))
            )
            || matches!(error.downcast_ref::<Denied>(), Some(Denied::Authority))
    }
}

#[derive(Clone)]
pub struct AuthenticatedCaller {
    resources: RuntimeResources,
    principal: Principal,
    authority: Authority,
    owner_epoch: i64,
}
#[derive(Clone)]
enum Authority {
    Session {
        hash: String,
        epoch: i64,
    },
    Device {
        authority: DeviceAuthority,
        epoch: i64,
    },
}

/// Backend-only, non-replayable provenance. Only an actually verified caller
/// can construct it; no raw token/device secret, Debug or serialization.
pub(crate) struct OriginalAuthorityCapture {
    principal: String,
    owner_epoch: i64,
    origin: OriginalAuthorityOrigin,
}
pub(crate) enum OriginalAuthorityOrigin {
    Session {
        hash: String,
        epoch: i64,
    },
    Device {
        id: String,
        endpoint: String,
        hash: String,
        epoch: i64,
    },
}
impl OriginalAuthorityCapture {
    pub(crate) fn principal(&self) -> &str {
        &self.principal
    }
    pub(crate) fn owner_epoch(&self) -> i64 {
        self.owner_epoch
    }
    pub(crate) fn origin(&self) -> &OriginalAuthorityOrigin {
        &self.origin
    }
}
fn revocation_error(error: anyhow::Error) -> anyhow::Error {
    if matches!(error.downcast_ref::<Denied>(), Some(Denied::Authority)) {
        CallerRevoked.into()
    } else {
        error
    }
}

impl AuthenticatedCaller {
    pub async fn from_session(resources: RuntimeResources, token: String) -> anyhow::Result<Self> {
        anyhow::ensure!(super::valid_session_token(&token), CallerRefusal::Invalid);
        let hash = super::token_hash(&token);
        let mut tx = resources.store.database.transaction().await?;
        let now = i64::try_from(crate::storage::unix_timestamp()?)?;
        let (user, owner_epoch, epoch) = queries::caller_session(&mut tx, &hash, now)
            .await?
            .ok_or(CallerRefusal::Invalid)?;
        drop(tx);
        anyhow::ensure!(
            !resources.handles.lifecycle.is_stopping(),
            CallerRefusal::Stopping
        );
        let caller = Self {
            resources,
            principal: Principal::verified(user, "admin".into()),
            authority: Authority::Session { hash, epoch },
            owner_epoch,
        };
        caller.check_resources()?;
        Ok(caller)
    }
    pub async fn from_device(
        resources: RuntimeResources,
        authority: DeviceAuthority,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(
            authority.connector_grant_runtime_matches(&resources.store.database),
            CallerRefusal::Invalid
        );
        let principal = authority.principal().clone();
        anyhow::ensure!(principal.is_admin(), CallerRefusal::Invalid);
        let mut tx = resources.store.database.transaction().await?;
        let owner_epoch = original_authority::owner_epoch_in(&mut tx, principal.user_id())
            .await?
            .ok_or(CallerRefusal::Invalid)?;
        let (device, endpoint, hash) = authority.connector_grant_origin();
        let epoch =
            machines::device_epoch(&mut tx, principal.user_id(), &device, &endpoint, &hash).await?;
        drop(tx);
        anyhow::ensure!(
            !resources.handles.lifecycle.is_stopping(),
            CallerRefusal::Stopping
        );
        let caller = Self {
            resources,
            principal,
            authority: Authority::Device { authority, epoch },
            owner_epoch,
        };
        caller.check_resources()?;
        Ok(caller)
    }
    /// Stable opaque origin binding for an accepted call. Capture contains
    /// hashes/epochs only; raw session/device secrets are never serialized.
    pub(crate) async fn origin_fingerprint_in(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> anyhow::Result<String> {
        use sha2::{Digest, Sha256};
        let capture = self.capture_original_in(tx).await?;
        let origin = match capture.origin() {
            OriginalAuthorityOrigin::Session { hash, epoch } => {
                serde_json::json!(["session", hash, epoch])
            }
            OriginalAuthorityOrigin::Device {
                id,
                endpoint,
                hash,
                epoch,
            } => serde_json::json!(["device", id, endpoint, hash, epoch]),
        };
        Ok(
            data_encoding::HEXLOWER.encode(&Sha256::digest(serde_json::to_vec(&(
                capture.principal(),
                capture.owner_epoch(),
                origin,
            ))?)),
        )
    }
    /// Compare sealed ingress origin without exposing a token/device secret.
    pub(crate) fn same_origin(&self, other: &Self) -> bool {
        self.principal == other.principal
            && self.owner_epoch == other.owner_epoch
            && match (&self.authority, &other.authority) {
                (
                    Authority::Session { hash: a, epoch: ae },
                    Authority::Session { hash: b, epoch: be },
                ) => a == b && ae == be,
                (
                    Authority::Device {
                        authority: a,
                        epoch: ae,
                    },
                    Authority::Device {
                        authority: b,
                        epoch: be,
                    },
                ) => a.connector_grant_origin() == b.connector_grant_origin() && ae == be,
                _ => false,
            }
    }
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    pub(crate) fn is_paired_device(&self) -> bool {
        matches!(&self.authority, Authority::Device { .. })
    }
    pub(crate) fn resources(&self) -> &RuntimeResources {
        &self.resources
    }
    pub(crate) fn custody(&self) -> CredentialCustody {
        self.resources.credentials.clone()
    }
    pub async fn verify(&self) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.resources.handles.lifecycle.is_stopping(),
            CallerRefusal::Stopping
        );
        let mut tx = self.resources.store.database.transaction().await?;
        self.verify_in_transaction(&mut tx).await
    }
    /// Order closing admission against session/device revocation using the
    /// same SQLite writer reservation. No database rows need to change.
    pub async fn request_runtime_stop(&self) -> anyhow::Result<()> {
        let mut tx = tokio::time::timeout(
            kanto_contracts::daemon::SHUTDOWN_WRITER_TIMEOUT,
            self.resources.store.database.write_transaction(),
        )
        .await??;
        self.verify_in_transaction(&mut tx).await?;
        self.resources.handles.lifecycle.request_stop();
        drop(tx);
        Ok(())
    }

    /// A local metadata writer checks original authority in the SAME transaction
    /// as its conditional mutation. No provider/device network request occurs here.
    pub(crate) async fn verify_in_transaction(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.resources.handles.lifecycle.is_stopping(),
            CallerRefusal::Stopping
        );
        self.verify_retained_observation_in_transaction(tx).await?;
        anyhow::ensure!(
            !self.resources.handles.lifecycle.is_stopping(),
            CallerRefusal::Stopping
        );
        Ok(())
    }
    /// Original epoch predicate for previously sealed readers and the owned
    /// publication of already-received engine evidence during shutdown. SAME
    /// resources/session/device/owner; stopping admission is not logout. This
    /// check alone grants no mutation: the retained writer also requires the
    /// original run binding, physical owner and queued evidence. Never permits
    /// a reservation, tool, Generation or fresh observation admission.
    pub(crate) async fn verify_retained_observation_in_transaction(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> anyhow::Result<()> {
        self.check_resources()?;
        match &self.authority {
            Authority::Session { hash, epoch } => {
                let now = i64::try_from(crate::storage::unix_timestamp()?)?;
                let current = queries::caller_session(tx, hash, now).await?;
                anyhow::ensure!(
                    current.is_some_and(|(user, owner, session)| {
                        user == self.principal.user_id()
                            && owner == self.owner_epoch
                            && session == *epoch
                    }),
                    CallerRevoked
                );
            }
            Authority::Device { authority, epoch } => {
                let principal = self.principal.user_id();
                let (device, endpoint, hash) = authority.connector_grant_origin();
                anyhow::ensure!(
                    original_authority::owner_epoch_in(tx, principal).await?
                        == Some(self.owner_epoch)
                        && machines::device_epoch(tx, principal, &device, &endpoint, &hash)
                            .await
                            .map_err(revocation_error)?
                            == *epoch,
                    CallerRevoked
                );
            }
        }
        Ok(())
    }
    pub(crate) async fn admit_for(
        &self,
        database: &crate::storage::db::Database,
        principal: &str,
        custody: &CredentialCustody,
    ) -> anyhow::Result<Admission> {
        self.require_resources(database, principal, custody)?;
        self.verify().await?;
        self.resources
            .handles
            .lifecycle
            .try_admit()
            .ok_or_else(|| anyhow::anyhow!("Runtime stopped before admission."))
    }
    /// Backend composition identity check; not authority or a public wire grant.
    pub fn runtime_matches(&self, resources: &RuntimeResources) -> bool {
        self.resources
            .store
            .database
            .same_instance(&resources.store.database)
            && std::sync::Arc::ptr_eq(
                &self.resources.handles.lifecycle,
                &resources.handles.lifecycle,
            )
            && self
                .resources
                .credentials
                .store()
                .shares_lock_with(resources.credentials.store())
            && std::sync::Arc::ptr_eq(
                self.resources.credentials.operations(),
                resources.credentials.operations(),
            )
            && std::sync::Arc::ptr_eq(
                &self.resources.handles.provider_operations,
                &resources.handles.provider_operations,
            )
            && std::sync::Arc::ptr_eq(
                &self.resources.store.provider_operations,
                &resources.store.provider_operations,
            )
    }
    fn check_resources(&self) -> anyhow::Result<()> {
        self.require_resources(
            &self.resources.store.database,
            self.principal.user_id(),
            &self.resources.credentials,
        )
    }

    pub(crate) fn require_resources(
        &self,
        database: &crate::storage::db::Database,
        principal: &str,
        custody: &CredentialCustody,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.resources.store.database.same_instance(database)
                && self.principal.user_id() == principal
                && self
                    .resources
                    .credentials
                    .store()
                    .shares_lock_with(custody.store())
                && std::sync::Arc::ptr_eq(
                    self.resources.credentials.operations(),
                    custody.operations()
                )
                && std::sync::Arc::ptr_eq(
                    &self.resources.store.provider_operations,
                    custody.operations()
                )
                && std::sync::Arc::ptr_eq(
                    &self.resources.handles.provider_operations,
                    custody.operations()
                ),
            anyhow::Error::new(Denied::Authority)
                .context("Request and captured runtime resources do not match.")
        );
        Ok(())
    }
    pub(crate) fn owner(&self) -> &std::sync::Arc<crate::resources::RuntimeLifecycle> {
        &self.resources.handles.lifecycle
    }

    /// Exact installed execution/custody identity, not merely equal principal.
    pub(crate) fn require_original_context(
        &self,
        context: &crate::runs::coordinator::RunContext<'_>,
        principal: &Principal,
    ) -> anyhow::Result<()> {
        self.require_resources(context.database, principal.user_id(), &context.credentials)?;
        anyhow::ensure!(
            self.principal() == principal
                && std::sync::Arc::ptr_eq(self.owner(), &context.handles.lifecycle)
                && std::sync::Arc::ptr_eq(
                    &self.resources.handles.provider_operations,
                    &context.handles.provider_operations
                )
                && std::sync::Arc::ptr_eq(
                    &self.resources.handles.provider_sessions,
                    &context.handles.provider_sessions
                )
                && std::sync::Arc::ptr_eq(
                    &self.resources.handles.running_runs,
                    &context.handles.running_runs
                )
                && self.resources.data_dir == context.data_dir
                && self
                    .resources
                    .credential_store
                    .shares_lock_with(&context.credential_store),
            "Original run caller belongs to another installed execution owner."
        );
        Ok(())
    }

    /// Capture ONLY after the acceptance writer has acquired its reservation.
    /// Verifies the original epochs rather than borrowing a newer equal login.
    pub(crate) async fn capture_original_in(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
    ) -> anyhow::Result<OriginalAuthorityCapture> {
        self.verify_in_transaction(tx).await?;
        let origin = match &self.authority {
            Authority::Session { hash, epoch } => OriginalAuthorityOrigin::Session {
                hash: hash.clone(),
                epoch: *epoch,
            },
            Authority::Device { authority, epoch } => {
                let (id, endpoint, hash) = authority.connector_grant_origin();
                OriginalAuthorityOrigin::Device {
                    id,
                    endpoint,
                    hash,
                    epoch: *epoch,
                }
            }
        };
        Ok(OriginalAuthorityCapture {
            principal: self.principal.user_id().to_owned(),
            owner_epoch: self.owner_epoch,
            origin,
        })
    }
}
impl HttpDispatchGuard for AuthenticatedCaller {
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(self.verify())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn actual_paired_device_epoch_denies_disable_enable_aba_and_another_runtime() {
        let root =
            std::env::temp_dir().join(format!("kanto-caller-device-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
        let session = store
            .identity()
            .issue_session(
                "owner",
                i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap(),
            )
            .await
            .unwrap();
        let owner = AuthenticatedCaller::from_session(resources.clone(), session.token)
            .await
            .unwrap();
        let machines = store.machines();
        let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        let invite = "invite_AAAAAAAAAAAAAAAAAAAAAA";
        let device = "dev_AAAAAAAAAAAAAAAAAAAAAA";
        let endpoint = "a".repeat(64);
        machines
            .create_pairing_invitation(
                &owner,
                invite,
                &crate::machines::secret_hash(&[1; 32]),
                now + 900,
                now,
            )
            .await
            .unwrap();
        machines
            .pair_device(
                invite,
                &[1; 32],
                &endpoint,
                device,
                "Fixture phone",
                &[3; 32],
                now,
            )
            .await
            .unwrap();
        let authority = machines
            .authenticate_device_authority(&endpoint, device, &[3; 32], now)
            .await
            .unwrap();
        let caller = AuthenticatedCaller::from_device(resources.clone(), authority.clone())
            .await
            .unwrap();
        machines::fixture_device_enabled(&store.database, device, false).await;
        machines::fixture_device_enabled(&store.database, device, true).await;
        authority.revalidate().await.unwrap(); // Equal current bytes, but epoch differs.
        assert!(caller.verify().await.is_err());
        let other_root = std::env::temp_dir().join(format!(
            "kanto-caller-device-other-{}",
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir(&other_root).unwrap();
        let other_store =
            crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &other_root)
                .await
                .unwrap();
        other_store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let other = RuntimeResources::from_store(other_store, &other_root).unwrap();
        assert!(AuthenticatedCaller::from_device(other, authority)
            .await
            .is_err());
        std::fs::remove_dir_all(other_root).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn owner_disable_enable_aba_does_not_revive_a_captured_session() {
        let root =
            std::env::temp_dir().join(format!("kanto-caller-owner-aba-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
        let session = store
            .identity()
            .issue_session(
                "owner",
                i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap(),
            )
            .await
            .unwrap();
        let caller = AuthenticatedCaller::from_session(resources.clone(), session.token)
            .await
            .unwrap();
        assert!(caller.runtime_matches(&resources));
        queries::fixture_admin_enabled(&store.database, "owner", false).await;
        queries::fixture_admin_enabled(&store.database, "owner", true).await;
        assert!(
            caller.verify().await.is_err(),
            "equal final role/enablement is not the captured owner epoch"
        );
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn original_session_revocation_new_login_and_runtime_stop_do_not_revive_caller() {
        let root =
            std::env::temp_dir().join(format!("kanto-caller-caller-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
        let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        let session = store.identity().issue_session("owner", now).await.unwrap();
        let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
            .await
            .unwrap();
        caller.verify().await.unwrap();
        store
            .identity()
            .revoke_session(&session.token)
            .await
            .unwrap();
        let second = store.identity().issue_session("owner", now).await.unwrap();
        let fresh = AuthenticatedCaller::from_session(resources.clone(), second.token)
            .await
            .unwrap();
        assert!(caller.verify().await.is_err());
        fresh.verify().await.unwrap();
        resources.handles.lifecycle.request_stop();
        assert!(fresh.verify().await.is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
}
