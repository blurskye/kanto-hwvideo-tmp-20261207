//! Account connection material is write-only; reads expose presence, not secrets.
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConnectProviderAccountRequest {
    #[serde(default)]
    pub method: String,
    /// The hosting region the method offers; empty when it has none.
    #[serde(default)]
    pub region: String,
    /// Retained before submission. Lost ACK never authorizes another identity.
    pub operation_id: String,
    /// Observed publication revision for an existing connection; None for new.
    pub expected_revision: Option<i64>,
    /// Empty for a new daemon-allocated identity; explicit for an existing connection.
    pub id: String,
    pub provider_id: String,
    pub label: String,
    pub credential: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UpdateProviderAccountRequest {
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub region: String,
    pub operation_id: String,
    pub expected_revision: i64,
    pub id: String,
    pub provider_id: String,
    pub label: String,
    pub enabled: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderAccountView {
    #[serde(default)]
    pub method: String,
    #[serde(default)]
    pub region: String,
    /// Plain setup guidance for a connection that is not ready.
    #[serde(default)]
    pub connection_message: Option<String>,
    /// Actual observed scope revision; None for an unclaimed legacy row.
    #[serde(default)]
    pub revision: Option<i64>,
    /// Present only on a matching connect/metadata ACK, never inferred from presence.
    #[serde(default)]
    pub operation_id: Option<String>,
    #[serde(default)]
    pub claim_required: bool,
    pub id: String,
    pub provider_id: String,
    pub label: String,
    pub enabled: bool,
    /// Credential requirement satisfied, including no-credential adapters.
    pub credential_present: bool,
    /// Who the account is signed in as and its plan, as the provider last reported them.
    #[serde(default)]
    pub signed_in_as: Option<String>,
    #[serde(default)]
    pub plan: Option<String>,
}
impl ProviderAccountView {
    /// Whether this account can be selected for use.
    pub fn is_ready(&self) -> bool {
        self.enabled
            && self.credential_present
            && !self.claim_required
            && self.connection_message.is_none()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RefreshProviderAccountRequest {
    pub provider_id: String,
    pub account_id: String,
    pub operation_id: String,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AccountRefreshView {
    pub operation_id: String,
    pub revision: i64,
    pub usage: super::usage::ProviderUsageView,
}

/// Read-only reconciliation of an originally accepted account effect. No
/// credential hash/value, prompt, headers or OAuth code enters this projection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountOperationView {
    pub kind: AccountOperationKind,
    pub id: String,
    pub provider_id: String,
    pub account_id: Option<String>,
    pub status: String,
    #[serde(default)]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AccountOperationKind {
    CredentialReplacement,
    MetadataUpdate,
    ObservationRefresh,
    OAuthSignIn,
    OAuthRedirect,
    Unknown,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountOperationPage {
    pub operations: Vec<AccountOperationView>,
    pub has_more: bool,
}

/// The account and revision observed before starting sign-in again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OAuthTarget {
    pub account_id: String,
    pub expected_revision: i64,
}

/// An attempt retained by the caller before dispatch. A new sign-in has no target.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OAuthStartIntent {
    pub provider_id: String,
    pub method: String,
    pub attempt_id: String,
    pub flow: OAuthFlow,
    pub target: Option<OAuthTarget>,
}

impl OAuthStartIntent {
    pub fn matches_acknowledgement(&self, attempt: &OAuthAttemptView) -> bool {
        attempt.id == self.attempt_id
            && attempt.provider_id == self.provider_id
            && attempt.account_id.as_deref()
                == self
                    .target
                    .as_ref()
                    .map(|target| target.account_id.as_str())
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OAuthAttemptView {
    pub id: String,
    pub provider_id: String,
    pub status: String,
    pub verification_uri: Option<String>,
    pub user_code: Option<String>,
    pub account_id: Option<String>,
    pub error: Option<String>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OAuthFlow {
    Browser,
    DeviceCode,
}
#[cfg(test)]
mod retained_operation_tests {
    use super::*;
    #[test]
    fn connection_keeps_exact_write_only_input_and_rejects_public_authority() {
        let request = ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "original".into(),
            expected_revision: Some(7),
            id: "stable".into(),
            provider_id: "custom".into(),
            label: " 字\r\n\n".into(),
            credential: "protected-fixture\r\n".into(),
        };
        let mut wire = serde_json::to_value(&request).unwrap();
        assert_eq!(wire["operation_id"], "original");
        assert_eq!(wire["expected_revision"], 7);
        let decoded: ConnectProviderAccountRequest = serde_json::from_value(wire.clone()).unwrap();
        assert!(decoded.label == request.label && decoded.credential == request.credential);
        wire["principal_id"] = "administrator".into();
        assert!(serde_json::from_value::<ConnectProviderAccountRequest>(wire).is_err());
        let receipt = AccountOperationView {
            kind: AccountOperationKind::CredentialReplacement,
            id: "credential-edit:original".into(),
            provider_id: "custom".into(),
            account_id: Some("stable".into()),
            status: "outcome_unknown".into(),
            error: None,
        };
        let public = serde_json::to_string(&receipt).unwrap();
        assert!(
            !public.contains("protected-fixture")
                && !public.contains("credential\":")
                && !public.contains("hash")
        );
    }
    #[test]
    fn unknown_account_revision_is_not_fabricated_as_zero() {
        let view: ProviderAccountView = serde_json::from_value(serde_json::json!({"id":"legacy","provider_id":"custom","label":"Legacy","enabled":false,"credential_present":false,"claim_required":true})).unwrap();
        assert!(view.revision.is_none() && view.operation_id.is_none());
    }
}

impl OAuthFlow {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Browser => "Browser OAuth",
            Self::DeviceCode => "Device code",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_has_credential_field() {
        let value = serde_json::to_string(&ProviderAccountView {
            region: String::new(),
            method: String::new(),
            connection_message: None,
            revision: None,
            operation_id: None,
            claim_required: false,
            id: "a".into(),
            provider_id: "p".into(),
            label: "l".into(),
            enabled: true,
            credential_present: true,
            signed_in_as: None,
            plan: None,
        })
        .unwrap();
        assert!(!value.contains("api_key"));
        assert!(!value.contains("credential_blob"));
    }
}

/// Number of configured pool targets affected by an account removal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AccountRemoval {
    pub pool_routes: u64,
}
