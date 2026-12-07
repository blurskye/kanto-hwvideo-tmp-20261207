//! Safe identity views and owner initialization input. Sessions remain in adapters.
use serde::{Deserialize, Serialize};

pub const PASSWORD_LENGTH_MESSAGE: &str = "Use a password of 10 to 1024 bytes.";

/// Whether a new password fits the allowed UTF-8 byte length.
pub fn valid_password_length(password: &str) -> bool {
    (10..=1024).contains(&password.len())
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthStatus {
    pub setup_required: bool,
    pub authenticated: bool,
    #[serde(default)]
    pub principal_id: Option<String>,
    #[serde(default)]
    pub username: Option<String>,
    pub runtime_id: String,
    pub binding: Option<SessionBinding>,
    /// Whether the owner has a password for remote sign-in. Never a credential.
    #[serde(default)]
    pub has_password: bool,
}

/// The stored installation identity, preserving the case of its hexadecimal digits.
pub fn valid_runtime_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Public expectations, never bearer credentials. Authentication is still required.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionBinding {
    pub runtime_id: String,
    pub principal_id: String,
    pub session_id: String,
}
impl SessionBinding {
    pub fn is_valid(&self) -> bool {
        valid_runtime_id(&self.runtime_id)
            && !self.principal_id.is_empty()
            && self.principal_id.len() <= 256
            && self.session_id.len() == 64
            && self.session_id.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

// No Debug: initialization contains a password and single-use owner proof.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InitializeRuntimeRequest {
    pub initialization_token: String,
    pub username: String,
    pub password: String,
}
