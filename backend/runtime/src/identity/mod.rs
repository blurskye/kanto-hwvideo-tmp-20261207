//! Owns user sign-in, password hashing and saved sessions that can expire or be revoked.
//! `IdentityService::login`, `authenticate` and `revoke_session` manage sessions,
//! and successful verification produces a `Principal`.
//! It does not manage provider credentials or device pairing; `credentials` and
//! `machines` own those jobs.

mod bootstrap;
pub use bootstrap::SetupCodeRejected;
pub mod caller;
pub(crate) mod connector_delegation;
#[cfg(test)]
mod tests;

use crate::storage::db::queries::identity as identity_queries;

use crate::storage::db::Database;
use argon2::{
    password_hash::{phc::PasswordHash, PasswordHasher, PasswordVerifier},
    Argon2,
};
use base64::Engine;
use rand::{rngs::SysRng, TryRng};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::Semaphore;

pub const SESSION_SECONDS: i64 = 7 * 24 * 60 * 60;
/// Lifetime of a one-time browser sign-in link minted over the private socket.
pub const WEB_LINK_SECONDS: i64 = 180;

#[derive(Clone)]
pub struct IdentityService {
    database: Database,
    password_workers: Arc<Semaphore>,
}

/// Only verified session lookup constructs this value; callers cannot supply a user ID as proof.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Principal {
    user_id: String,
    role: String,
}

impl Principal {
    pub(crate) fn verified(user_id: String, role: String) -> Self {
        Self { user_id, role }
    }
    pub fn user_id(&self) -> &str {
        &self.user_id
    }
    pub fn is_admin(&self) -> bool {
        self.role == "admin"
    }
}

// Deliberately no Debug/Serialize: raw tokens must not enter logs or safe account DTOs.
pub struct Session {
    pub principal_id: String,
    pub token: String,
    pub expires_at: i64,
}

#[derive(Debug)]
pub enum AuthError {
    InvalidCredentials,
    InvalidNewPassword,
    RateLimited,
    Unavailable(anyhow::Error),
}

impl std::fmt::Display for AuthError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::InvalidCredentials => "Username or password is incorrect.",
            Self::InvalidNewPassword => kanto_contracts::identity::PASSWORD_LENGTH_MESSAGE,
            Self::RateLimited => "Too many sign-in attempts. Try again later.",
            Self::Unavailable(_) => "Identity service is unavailable.",
        })
    }
}
impl std::error::Error for AuthError {}
impl From<anyhow::Error> for AuthError {
    fn from(error: anyhow::Error) -> Self {
        Self::Unavailable(error)
    }
}

struct NewPassword<'a>(&'a str);

impl<'a> NewPassword<'a> {
    fn new(password: &'a str) -> Result<Self, AuthError> {
        if !kanto_contracts::identity::valid_password_length(password) {
            return Err(AuthError::InvalidNewPassword);
        }
        Ok(Self(password))
    }
}

impl IdentityService {
    pub fn new(database: Database) -> Self {
        Self {
            database,
            password_workers: Arc::new(Semaphore::new(2)),
        }
    }

    pub async fn login(
        &self,
        username: &str,
        password: &str,
        now: i64,
    ) -> Result<Session, AuthError> {
        let username = username.trim();
        if !(2..=64).contains(&username.len())
            || password.is_empty()
            || password.len() > 1024
            || now < 0
        {
            return Err(AuthError::InvalidCredentials);
        }
        // Global budget bounds work/storage even when attackers invent new usernames.
        // It is charged first: a per-username limiter row is allocated only while this
        // budget allows, so invented usernames cannot grow the limiter table unbounded.
        if !self.claim_attempt("login:global", now, 60, 100).await?
            || !self
                .claim_attempt(&format!("login:{}", token_hash(username)), now, 900, 10)
                .await?
        {
            return Err(AuthError::RateLimited);
        }
        let permit = self
            .password_workers
            .clone()
            .try_acquire_owned()
            .map_err(|_| AuthError::RateLimited)?;
        let credential = self.password_credential(username).await?;
        let password = password.to_owned();
        let verified_user = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            match credential {
                Some((user, hash)) => {
                    password_matches_hash(&hash, &password).then_some((user, hash))
                }
                None => {
                    // Unknown users incur the same password KDF work, without storing their input.
                    let _ = Argon2::default().hash_password(password.as_bytes());
                    None
                }
            }
        })
        .await
        .map_err(|error| AuthError::Unavailable(error.into()))?
        .ok_or(AuthError::InvalidCredentials)?;
        self.issue_verified_session(&verified_user.0, now, Some(&verified_user.1))
            .await
            .map_err(Into::into)
    }

    pub async fn issue_session(&self, user_id: &str, now: i64) -> anyhow::Result<Session> {
        self.issue_verified_session(user_id, now, None).await
    }

    async fn issue_verified_session(
        &self,
        user_id: &str,
        now: i64,
        password_hash: Option<&str>,
    ) -> anyhow::Result<Session> {
        anyhow::ensure!(
            now >= 0 && self.user_role(user_id).await?.is_some(),
            "User is not enabled."
        );
        let mut bytes = [0; 32];
        SysRng.try_fill_bytes(&mut bytes)?;
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        let expires_at = now
            .checked_add(SESSION_SECONDS)
            .ok_or_else(|| anyhow::anyhow!("Invalid session time."))?;
        identity_queries::create_verified_session(
            &self.database,
            &token_hash(&token),
            user_id,
            expires_at,
            now,
            password_hash,
        )
        .await?;
        Ok(Session {
            principal_id: user_id.to_owned(),
            token,
            expires_at,
        })
    }

    pub async fn authenticate(&self, token: &str, now: i64) -> anyhow::Result<Option<Principal>> {
        if !valid_session_token(token) || now < 0 {
            return Ok(None);
        }
        self.session_principal(&token_hash(token), now).await
    }

    pub async fn revoke_session(&self, token: &str) -> anyhow::Result<()> {
        self.delete_session(&token_hash(token)).await
    }

    pub async fn hash_password(&self, password: &str) -> anyhow::Result<String> {
        self.hash_new_password(NewPassword::new(password)?).await
    }

    async fn hash_new_password(&self, password: NewPassword<'_>) -> anyhow::Result<String> {
        let permit = self
            .password_workers
            .clone()
            .try_acquire_owned()
            .map_err(|_| anyhow::anyhow!("Password service is busy. Try again."))?;
        let password = password.0.to_owned();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            Argon2::default()
                .hash_password(password.as_bytes())
                .map(|hash| hash.to_string())
                .map_err(|_| anyhow::anyhow!("Password could not be secured."))
        })
        .await?
    }

    /// Create the identity schema. Safe to run repeatedly against real records.
    pub async fn migrate(&self) -> anyhow::Result<()> {
        identity_queries::migrate(&self.database).await
    }

    pub(super) async fn session_principal(
        &self,
        hash: &str,
        now: i64,
    ) -> anyhow::Result<Option<Principal>> {
        Ok(
            identity_queries::session_principal(&self.database, hash, now)
                .await?
                .map(|(user_id, role)| Principal::verified(user_id, role)),
        )
    }

    pub(super) async fn delete_session(&self, hash: &str) -> anyhow::Result<()> {
        identity_queries::delete_session(&self.database, hash).await
    }

    pub(super) async fn claim_attempt(
        &self,
        id: &str,
        now: i64,
        seconds: i64,
        limit: i64,
    ) -> anyhow::Result<bool> {
        identity_queries::claim_attempt(&self.database, id, now, seconds, limit).await
    }

    pub async fn owner_configured(&self) -> anyhow::Result<bool> {
        identity_queries::owner_configured(&self.database).await
    }

    pub async fn password_credential(
        &self,
        username: &str,
    ) -> anyhow::Result<Option<(String, String)>> {
        identity_queries::password_credential(&self.database, username).await
    }

    /// Display metadata for an already authenticated principal, never identity proof.
    pub async fn username(&self, principal: &Principal) -> anyhow::Result<Option<String>> {
        identity_queries::username(&self.database, principal.user_id()).await
    }

    pub async fn user_role(&self, id: &str) -> anyhow::Result<Option<String>> {
        identity_queries::role(&self.database, id).await
    }

    pub async fn create_initial_admin(
        &self,
        user_id: &str,
        username: &str,
        password_hash: &str,
        now: i64,
    ) -> anyhow::Result<()> {
        identity_queries::create_initial_admin(
            &self.database,
            user_id,
            username,
            password_hash,
            now,
        )
        .await
    }

    /// First owner created by this machine's own user. It has no password, so
    /// password sign-in is unavailable until one is set.
    pub async fn create_local_owner(
        &self,
        user_id: &str,
        username: &str,
        now: i64,
    ) -> anyhow::Result<()> {
        identity_queries::create_local_owner(&self.database, user_id, username, now).await
    }

    pub async fn owner_user_id(&self) -> anyhow::Result<Option<String>> {
        identity_queries::owner_user_id(&self.database).await
    }

    /// A one-time browser sign-in link for an enabled user. Only its hash is stored.
    pub async fn create_web_link(&self, user_id: &str, now: i64) -> anyhow::Result<String> {
        anyhow::ensure!(
            now >= 0 && self.user_role(user_id).await?.is_some(),
            "User is not enabled."
        );
        let mut bytes = [0; 32];
        SysRng.try_fill_bytes(&mut bytes)?;
        let token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        let expires_at = now
            .checked_add(WEB_LINK_SECONDS)
            .ok_or_else(|| anyhow::anyhow!("Invalid link time."))?;
        identity_queries::create_web_link(
            &self.database,
            &token_hash(&token),
            user_id,
            expires_at,
            now,
        )
        .await?;
        Ok(token)
    }

    /// Consumes a link and issues the ordinary session it stands for. Unknown,
    /// already used and expired links all return `None`.
    pub async fn redeem_web_link(&self, token: &str) -> anyhow::Result<Option<Session>> {
        if token.len() != 43
            || !token
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
        {
            return Ok(None);
        }
        let mut bytes = [0; 32];
        SysRng.try_fill_bytes(&mut bytes)?;
        let session_token = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes);
        Ok(identity_queries::claim_web_link(
            &self.database,
            &token_hash(token),
            &token_hash(&session_token),
            SESSION_SECONDS,
        )
        .await?
        .map(|(principal_id, expires_at)| Session {
            principal_id,
            token: session_token,
            expires_at,
        }))
    }

    pub async fn has_password(&self, user_id: &str) -> anyhow::Result<bool> {
        Ok(identity_queries::password_hash(&self.database, user_id)
            .await?
            .is_some())
    }

    /// Sets or replaces an owner's password for remote sign-in. Once a password
    /// exists, `current` must match the stored hash, and the replacement applies
    /// only while that same hash is still stored, so two concurrent changes cannot
    /// both succeed. Current-password checks have their own per-account budget.
    pub async fn change_password(
        &self,
        caller: &crate::identity::caller::AuthenticatedCaller,
        current: Option<&str>,
        password: &str,
        now: i64,
    ) -> Result<(), AuthError> {
        let password = NewPassword::new(password)?;
        if current.is_some_and(|value| value.is_empty() || value.len() > 1024) {
            return Err(AuthError::InvalidCredentials);
        }
        let user_id = caller.principal().user_id();
        caller.require_resources(&self.database, user_id, &caller.custody())?;
        caller.verify().await?;
        let stored = identity_queries::password_hash(&self.database, user_id).await?;
        if let Some(stored) = &stored {
            let current = current.ok_or(AuthError::InvalidCredentials)?;
            if !self
                .claim_attempt(&format!("change-password:{user_id}"), now, 900, 10)
                .await?
            {
                return Err(AuthError::RateLimited);
            }
            if !self.verify_stored(stored.clone(), current).await? {
                return Err(AuthError::InvalidCredentials);
            }
        }
        let hash = self.hash_new_password(password).await?;
        self.store_changed_password(caller, stored.as_deref(), &hash, now)
            .await
    }

    async fn store_changed_password(
        &self,
        caller: &crate::identity::caller::AuthenticatedCaller,
        stored: Option<&str>,
        hash: &str,
        now: i64,
    ) -> Result<(), AuthError> {
        let user_id = caller.principal().user_id();
        let mut tx = self.database.write_transaction().await?;
        let origin = caller.capture_original_in(&mut tx).await?;
        let keep_hash = match origin.origin() {
            crate::identity::caller::OriginalAuthorityOrigin::Session { hash, .. } => {
                Some(hash.as_str())
            }
            crate::identity::caller::OriginalAuthorityOrigin::Device { .. } => None,
        };
        let changed = match stored {
            None => {
                identity_queries::insert_password_hash(&mut tx, user_id, hash, now, keep_hash)
                    .await?
            }
            Some(stored) => {
                identity_queries::replace_password_hash(
                    &mut tx, user_id, stored, hash, now, keep_hash,
                )
                .await?
            }
        };
        if !changed {
            return Err(password_changed());
        }
        tx.commit().await?;
        Ok(())
    }

    /// Checks a stored hash on a password worker, because Argon2 is deliberately slow.
    async fn verify_stored(&self, stored: String, password: &str) -> Result<bool, AuthError> {
        let permit = self
            .password_workers
            .clone()
            .try_acquire_owned()
            .map_err(|_| AuthError::RateLimited)?;
        let password = password.to_owned();
        tokio::task::spawn_blocking(move || {
            let _permit = permit;
            password_matches_hash(&stored, &password)
        })
        .await
        .map_err(|error| AuthError::Unavailable(error.into()))
    }
}

fn password_changed() -> AuthError {
    AuthError::Unavailable(anyhow::anyhow!(
        "The password changed while it was being replaced. Try again."
    ))
}

/// Whether `password` is the one `hash` was made from. Callers run it on a
/// password worker, because Argon2 is deliberately slow.
fn password_matches_hash(hash: &str, password: &str) -> bool {
    PasswordHash::new(hash).ok().is_some_and(|parsed| {
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
}

#[cfg(test)]
mod persistence_tests {
    use super::*;
    use crate::storage::db::queries::identity::*;

    async fn database() -> Database {
        let database = Database::connect("sqlite::memory:").await.unwrap();
        migrate(&database).await.unwrap();
        database
    }

    #[tokio::test]
    async fn initial_admin_claim_is_single_use_and_keeps_owner_enabled() {
        let database = database().await;
        create_initial_admin(&database, "owner-id", "owner", "hash", 1)
            .await
            .unwrap();
        assert!(
            create_initial_admin(&database, "other-id", "other", "hash", 2)
                .await
                .is_err()
        );
        assert!(owner_configured(&database).await.unwrap());
        assert_eq!(
            password_credential(&database, "owner")
                .await
                .unwrap()
                .unwrap()
                .0,
            "owner-id"
        );
        assert_eq!(
            role(&database, "owner-id").await.unwrap().as_deref(),
            Some("admin")
        );
        assert_eq!(
            username(&database, "owner-id").await.unwrap().as_deref(),
            Some("owner")
        );
    }

    #[tokio::test]
    async fn session_lookup_requires_a_live_session() {
        let database = database().await;
        create_initial_admin(&database, "owner-id", "owner", "hash", 1)
            .await
            .unwrap();
        create_verified_session(&database, "token-hash", "owner-id", 10, 1, None)
            .await
            .unwrap();
        assert!(session_principal(&database, "token-hash", 9)
            .await
            .unwrap()
            .is_some());
        assert!(session_principal(&database, "token-hash", 10)
            .await
            .unwrap()
            .is_none());
        delete_session(&database, "token-hash").await.unwrap();
        assert!(session_principal(&database, "token-hash", 9)
            .await
            .unwrap()
            .is_none());
    }

    #[tokio::test]
    async fn local_owner_has_no_password_and_web_links_work_once_in_time() {
        let identity = IdentityService::new(database().await);
        identity
            .create_local_owner("owner-id", "owner", 1)
            .await
            .unwrap();
        assert_eq!(
            identity.owner_user_id().await.unwrap().as_deref(),
            Some("owner-id")
        );
        assert!(matches!(
            identity.login("owner", "any password", 2).await,
            Err(AuthError::InvalidCredentials)
        ));
        let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        let link = identity.create_web_link("owner-id", now).await.unwrap();
        let session = identity
            .redeem_web_link(&link)
            .await
            .unwrap()
            .expect("the first use of a live link signs in");
        assert_eq!(session.principal_id, "owner-id");
        assert!(
            identity.redeem_web_link(&link).await.unwrap().is_none(),
            "a link is single use"
        );
        let expired = identity
            .create_web_link("owner-id", now - WEB_LINK_SECONDS)
            .await
            .unwrap();
        assert!(
            identity.redeem_web_link(&expired).await.unwrap().is_none(),
            "an expired link never signs in"
        );
        assert!(identity
            .redeem_web_link("not-a-minted-link-token-of-the-right-length")
            .await
            .unwrap()
            .is_none());
    }
}

/// A domain-separated public expectation label. It cannot authenticate a caller
/// and is deliberately distinct from the stored credential hash.
pub fn session_binding(token: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"kanto/session-expectation/1\0");
    hash.update(token.as_bytes());
    data_encoding::HEXLOWER.encode(&hash.finalize())
}

fn valid_session_token(token: &str) -> bool {
    token.len() == 43
        && token
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-')
}

pub(crate) fn setup_username(value: &str) -> anyhow::Result<&str> {
    let value = value.trim();
    anyhow::ensure!(
        (2..=64).contains(&value.len()),
        "Username must contain 2–64 bytes."
    );
    Ok(value)
}

pub fn token_hash(token: &str) -> String {
    data_encoding::HEXLOWER.encode(&Sha256::digest(token.as_bytes()))
}

pub fn secrets_match(left: impl AsRef<[u8]>, right: impl AsRef<[u8]>) -> bool {
    use subtle::ConstantTimeEq;
    bool::from(Sha256::digest(left.as_ref()).ct_eq(&Sha256::digest(right.as_ref())))
}
