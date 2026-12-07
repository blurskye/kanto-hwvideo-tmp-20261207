//! Provider account records. Credential material is referenced, never
//! returned: these records carry presence only.

pub mod observation;
pub mod scoped;
pub mod service;

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod tests;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderAccount {
    pub method: String,
    pub region: String,
    pub id: String,
    pub provider_id: String,
    pub label: String,
    pub enabled: bool,
    pub credential_present: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderToolBinding {
    pub tool_name: String,
    pub provider_id: String,
    pub account_id: String,
    pub enabled: bool,
    pub authorization_policy: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionAttempt {
    pub id: String,
    pub provider_id: String,
    /// The connection method the sign-in starts; empty for the company's default.
    pub method: String,
    pub account_id: Option<String>,
    pub auth_kind: String,
    pub status: String,
    pub verification_uri: Option<String>,
    pub user_code: Option<String>,
    pub expires_at: Option<i64>,
    pub error: Option<String>,
}

impl ConnectionAttempt {
    /// Not yet connected, failed or expired.
    pub fn unfinished(&self) -> bool {
        matches!(
            self.status.as_str(),
            "outcome_unknown"
                | "authorizing"
                | "browser_authorization_required"
                | "device_code_required"
        )
    }
}
