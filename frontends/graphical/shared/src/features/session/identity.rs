//! Verified paired mount metadata. These public labels scope private custody;
//! they never grant execution or stand in for a cookie/device credential.
use super::{Connection, Endpoint};
use kanto_client::{
    connection::{ClientError, ClientSession},
    identity::{valid_paired_principal, IdentityConnection},
};
use kanto_contracts::identity::{AuthStatus, SessionBinding};
use std::rc::Rc;

#[derive(Clone)]
pub(crate) struct VerifiedPairedOwner {
    session: Rc<ClientSession<Endpoint>>,
}
impl PartialEq for VerifiedPairedOwner {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.session, &other.session)
    }
}
impl Eq for VerifiedPairedOwner {}
impl VerifiedPairedOwner {
    pub(crate) fn matches_session(&self, session: &Rc<ClientSession<Endpoint>>) -> bool {
        Rc::ptr_eq(&self.session, session)
    }
    pub(crate) fn endpoint(&self) -> Endpoint {
        self.session.connection().clone()
    }
}

/// Call ONLY in the existing native/mobile verified-paired composition. A saved
/// ResourceContext alone cannot create this type. The exact endpoint must prove
/// its device authentication now; cached bootstrap and cookie replies refuse.
pub(crate) async fn verify_paired_owner(
    session: Rc<ClientSession<Endpoint>>,
) -> Result<VerifiedPairedOwner, ClientError> {
    let status = session.connection().auth_status().await?;
    verified_paired_status(
        &status,
        &session.context().runtime_id,
        &session.context().principal_id,
    )?;
    Ok(VerifiedPairedOwner { session })
}
fn valid_paired_scope(runtime: &str, principal: &str) -> bool {
    kanto_contracts::identity::valid_runtime_id(runtime) && valid_paired_principal(principal)
}
fn verified_paired_status(
    status: &AuthStatus,
    runtime: &str,
    principal: &str,
) -> Result<(), ClientError> {
    if !status.authenticated || status.setup_required {
        return Err(ClientError::Unauthorized);
    }
    if !valid_paired_scope(runtime, principal) || status.binding.is_some() {
        return Err(ClientError::InvalidResponse);
    }
    if status.runtime_id != runtime || status.principal_id.as_deref() != Some(principal) {
        return Err(ClientError::StaleContext);
    }
    Ok(())
}

#[derive(Clone, PartialEq, Eq)]
enum Proof {
    Cookie(SessionBinding),
    Paired(VerifiedPairedOwner),
}
/// Ephemeral verified owner, deliberately NOT serializable. Disk records retain
/// only their existing runtime/principal address and exact text/receipt format.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct OwnerIdentity {
    pub(crate) runtime_id: String,
    pub(crate) principal_id: String,
    proof: Proof,
}
impl std::fmt::Debug for OwnerIdentity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OwnerIdentity")
            .field("runtime", &self.runtime_id)
            .field("principal", &self.principal_id)
            .field("paired", &self.paired().is_some())
            .finish()
    }
}
impl From<SessionBinding> for OwnerIdentity {
    fn from(binding: SessionBinding) -> Self {
        Self {
            runtime_id: binding.runtime_id.clone(),
            principal_id: binding.principal_id.clone(),
            proof: Proof::Cookie(binding),
        }
    }
}
impl From<VerifiedPairedOwner> for OwnerIdentity {
    fn from(owner: VerifiedPairedOwner) -> Self {
        Self {
            runtime_id: owner.session.context().runtime_id.clone(),
            principal_id: owner.session.context().principal_id.clone(),
            proof: Proof::Paired(owner),
        }
    }
}
impl OwnerIdentity {
    pub(crate) fn cookie(&self) -> Option<&SessionBinding> {
        match &self.proof {
            Proof::Cookie(binding) => Some(binding),
            _ => None,
        }
    }
    pub(crate) fn paired(&self) -> Option<&VerifiedPairedOwner> {
        match &self.proof {
            Proof::Paired(owner) => Some(owner),
            _ => None,
        }
    }
    pub(crate) fn is_valid(&self) -> bool {
        match &self.proof {
            Proof::Cookie(binding) => {
                binding.is_valid()
                    && binding.runtime_id == self.runtime_id
                    && binding.principal_id == self.principal_id
                    && !self.principal_id.chars().any(char::is_control)
            }
            Proof::Paired(owner) => {
                valid_paired_scope(&self.runtime_id, &self.principal_id)
                    && owner.session.context().runtime_id == self.runtime_id
                    && owner.session.context().principal_id == self.principal_id
            }
        }
    }
    pub(crate) fn matches_status(&self, status: &AuthStatus) -> bool {
        self.is_valid()
            && match &self.proof {
                Proof::Cookie(binding) => {
                    status.authenticated
                        && !status.setup_required
                        && status.runtime_id == self.runtime_id
                        && status.principal_id.as_deref() == Some(self.principal_id.as_str())
                        && status.binding.as_ref() == Some(binding)
                }
                Proof::Paired(_) => {
                    verified_paired_status(status, &self.runtime_id, &self.principal_id).is_ok()
                }
            }
    }
    /// Physical device proof stays in the existing authenticated transport on
    /// EVERY backend request. This additional frontend check prevents exposing
    /// local private contents under a stale/cached paired mount.
    pub(crate) async fn verified_status(
        &self,
        connection: &Connection,
    ) -> Result<AuthStatus, ClientError> {
        if !self.is_valid() {
            return Err(ClientError::StaleContext);
        }
        // Source captures dispatch from this SAME session for paired owners.
        let endpoint = self
            .paired()
            .map(VerifiedPairedOwner::endpoint)
            .map(Ok)
            .unwrap_or_else(|| connection.endpoint.clone())?;
        let status = endpoint.auth_status().await?;
        if self.matches_status(&status) {
            Ok(status)
        } else {
            Err(ClientError::StaleContext)
        }
    }
}

#[cfg(test)]
mod tests;
