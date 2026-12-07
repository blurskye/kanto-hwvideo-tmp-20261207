//! Session operations apply to the captured credential, not the latest saved file.
use crate::connection::ClientError;
use kanto_contracts::identity::{AuthStatus, InitializeRuntimeRequest, SessionBinding};
use std::future::Future;

/// Whether a principal can identify a paired device's owner.
pub fn valid_paired_principal(principal: &str) -> bool {
    !principal.trim().is_empty()
        && principal.len() <= 256
        && !principal.chars().any(char::is_control)
}

/// A transport whose cookie store commits the login response session. Native
/// login instead returns an explicit credential-bound connection; it must not
/// implement this interface while ignoring the response credential.
pub trait CookieIdentityConnection: IdentityConnection {
    fn login(
        &self,
        username: String,
        password: String,
    ) -> impl Future<Output = Result<SessionBinding, ClientError>>;
    fn initialize(
        &self,
        request: InitializeRuntimeRequest,
    ) -> impl Future<Output = Result<SessionBinding, ClientError>>;
}

pub trait IdentityConnection {
    fn auth_status(&self) -> impl Future<Output = Result<AuthStatus, ClientError>>;
    fn logout(&self) -> impl Future<Output = Result<(), ClientError>>;
    /// Sets this owner's remote password. Replacing one needs the current password.
    fn set_password(
        &self,
        password: String,
        current_password: Option<String>,
    ) -> impl Future<Output = Result<(), ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{ServiceConnection, Transport};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use serde_json::json;

#[cfg(all(target_arch = "wasm32", feature = "browser-client"))]
impl CookieIdentityConnection for crate::browser::BrowserConnection {
    async fn login(
        &self,
        username: String,
        password: String,
    ) -> Result<kanto_contracts::identity::SessionBinding, ClientError> {
        let binding = self
            .json(
                "/api/auth/login",
                json!({"username": username, "password": password}),
            )
            .await?;
        self.validate_login(binding)
    }
    async fn initialize(
        &self,
        request: kanto_contracts::identity::InitializeRuntimeRequest,
    ) -> Result<kanto_contracts::identity::SessionBinding, ClientError> {
        let binding = self
            .json("/api/provider/setup/complete", json!({"request": request}))
            .await?;
        self.validate_login(binding)
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> IdentityConnection for ServiceConnection<T> {
    async fn auth_status(&self) -> Result<AuthStatus, ClientError> {
        self.json("/api/auth/status", json!({})).await
    }
    async fn logout(&self) -> Result<(), ClientError> {
        self.json("/api/auth/logout", json!({})).await
    }
    async fn set_password(
        &self,
        password: String,
        current_password: Option<String>,
    ) -> Result<(), ClientError> {
        self.json(
            "/api/auth/password",
            json!({"password": password, "current_password": current_password}),
        )
        .await
    }
}
