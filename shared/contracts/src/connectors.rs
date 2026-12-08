//! Safe connector configuration and effect intents. Credential writes are a separate,
//! protected input; no public view contains credential values or transport session data.
use serde::{Deserialize, Serialize};

/// Two provider reads can take 40 seconds before database admission starts.
pub const CONNECTOR_CHECK_ADMISSION: std::time::Duration = std::time::Duration::from_secs(75);
/// Leave room for SQLite's 30-second busy timeout at commit and for the reply.
pub const CONNECTOR_CHECK_DEADLINE: std::time::Duration = std::time::Duration::from_secs(115);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorService {
    Discord,
    Telegram,
    Slack,
}
impl ConnectorService {
    pub fn key(self) -> &'static str {
        match self {
            Self::Discord => "discord",
            Self::Telegram => "telegram",
            Self::Slack => "slack",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            Self::Discord => "Discord",
            Self::Telegram => "Telegram",
            Self::Slack => "Slack",
        }
    }
    pub fn supports_response_mode(self, mode: ResponseMode) -> bool {
        self != Self::Discord || mode == ResponseMode::MentionOrDirect
    }

    pub fn accepts_message(self, text: &str) -> bool {
        let limit = self.message_limit();
        !text.trim().is_empty() && text.chars().take(limit + 1).count() <= limit
    }

    pub fn message_limit(self) -> usize {
        match self {
            Self::Discord => 2000,
            Self::Telegram => 4096,
            Self::Slack => 4000,
        }
    }
}

/// Exact platform resource IDs, not names. Source is the Discord guild, Telegram
/// chat, or Slack team ID. A thread never grants access to its parent by itself.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExternalDestination {
    pub source_id: String,
    pub conversation_id: String,
    pub thread_id: Option<String>,
    pub direct: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorAction {
    ReceiveText,
    SendText,
    ReplyInThread,
    Attachments,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResponseMode {
    MentionOrDirect,
    AllPermitted,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorAccess {
    pub destinations: Vec<ExternalDestination>,
    /// Empty means deny everyone, never everyone. Role expansion is not implicit.
    pub sender_ids: Vec<String>,
    pub actions: Vec<ConnectorAction>,
    pub response_mode: ResponseMode,
}
impl ConnectorAccess {
    pub fn permits_message(&self, destination: &ExternalDestination) -> bool {
        self.destinations.contains(destination)
            && self.actions.contains(&ConnectorAction::SendText)
            && (destination.thread_id.is_none()
                || self.actions.contains(&ConnectorAction::ReplyInThread))
    }
}

impl Default for ConnectorAccess {
    fn default() -> Self {
        Self {
            destinations: vec![],
            sender_ids: vec![],
            actions: vec![],
            response_mode: ResponseMode::MentionOrDirect,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorDraft {
    pub service: ConnectorService,
    pub label: String,
    /// Existing durable Bot.id. The Bot resolves its Agent profile separately.
    pub bot_id: String,
    pub access: ConnectorAccess,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorDefinition {
    pub id: String,
    pub revision: i64,
    pub draft: ConnectorDraft,
}

/// Never Debug; never returned, cached, exported, or prefilled from storage.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorCredentialWrite {
    pub bot_token: String,
    /// Slack Socket Mode only, app token with connections:write.
    pub app_token: Option<String>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveConnector {
    /// Stable write identity retained across an unconfirmed acknowledgement.
    pub operation_id: String,
    /// None creates; updates require the matching positive revision.
    pub id: Option<String>,
    pub expected_revision: Option<i64>,
    pub draft: ConnectorDraft,
    /// None or empty bot token means Keep existing; never Revoke.
    pub replacement: Option<ConnectorCredentialWrite>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SwitchConnector {
    pub bot_id: String,
    pub expected_binding_revision: i64,
    pub expected_connection_id: Option<String>,
    pub connection_id: Option<String>,
    pub expected_connection_revision: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotConnectorBinding {
    pub bot_id: String,
    pub revision: i64,
    pub connection_id: Option<String>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorStatus {
    Saved,
    Starting,
    Connected,
    Paused,
    Disconnected,
    ReconnectRequired,
    Retired,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorView {
    pub definition: ConnectorDefinition,
    pub status: ConnectorStatus,
    pub binding: BotConnectorBinding,
    pub credential_configured: bool,
    pub platform_identity: Option<String>,
    pub last_activity_at: Option<i64>,
    pub explanation: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LifecycleAction {
    Pause,
    Reconnect,
    Disconnect,
    Remove,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorLifecycle {
    pub id: String,
    pub expected_revision: i64,
    pub action: LifecycleAction,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorRevision {
    pub id: String,
    pub expected_revision: i64,
}
/// A short-lived pairing challenge. Never retain in settings or diagnostics.
#[derive(Serialize, Deserialize)]
pub struct ConnectorPairCode {
    pub code: String,
    pub expires_at: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorPairCandidate {
    pub sender_id: String,
    pub destination: ExternalDestination,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CredentialCheck {
    pub connection_id: String,
    pub revision: i64,
    pub identity: String,
    pub checked_at: i64,
    pub scopes: Vec<String>,
    pub explanation: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TestConnectorMessage {
    pub operation_id: String,
    pub connection: ConnectorRevision,
    pub expected_binding_revision: i64,
    pub destination: ExternalDestination,
    /// Explicit external text, retained exactly. Never auto split/retry.
    pub text: String,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeliveryState {
    Pending,
    Claimed,
    Sent,
    Rejected,
    Unknown,
    Blocked,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DeliveryView {
    pub id: String,
    pub state: DeliveryState,
    pub explanation: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorDeliveryRequest {
    pub operation_id: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorActivity {
    pub sequence: i64,
    pub connection_id: String,
    pub kind: String,
    pub at: i64,
    pub explanation: String,
    pub work_id: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConnectorActivityRequest {
    pub id: String,
    pub after: i64,
    pub limit: u16,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectorActivityPage {
    pub items: Vec<ConnectorActivity>,
    pub next: i64,
    pub has_more: bool,
}

/// Saved intent only: these fields cannot represent authenticated or admitted
/// authority. Runtime seals current origin/resource revisions separately.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConnectorTool {
    Glob,
    Grep,
    FileRead,
    FilePatch,
}
impl ConnectorTool {
    pub fn name(self) -> &'static str {
        match self {
            Self::Glob => "glob",
            Self::Grep => "grep",
            Self::FileRead => "file_read",
            Self::FilePatch => "file_patch",
        }
    }
}
impl PartialOrd for ConnectorTool {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}
impl Ord for ConnectorTool {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.name().cmp(other.name())
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ExactInference {
    pub provider_id: String,
    pub account_id: String,
    pub model_id: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ConnectorRestrictions {
    pub destination: ExternalDestination,
    pub sender_id: String,
    pub project_directory_id: Option<String>,
    pub inference: ExactInference,
    pub tools: std::collections::BTreeSet<ConnectorTool>,
    pub limits: crate::tasks::TaskLimits,
}
#[derive(Debug)]
pub struct ConnectorRestrictionError(pub &'static str);
impl std::fmt::Display for ConnectorRestrictionError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for ConnectorRestrictionError {}
impl ConnectorRestrictions {
    pub fn validate(&self) -> Result<(), ConnectorRestrictionError> {
        let fail = |s| Err(ConnectorRestrictionError(s));
        if self.sender_id.is_empty()
            || self.sender_id.len() > 128
            || !self.sender_id.bytes().all(|b| b.is_ascii_alphanumeric())
        {
            return fail("Use an exact sender ID.");
        }
        if [
            &self.inference.provider_id,
            &self.inference.account_id,
            &self.inference.model_id,
        ]
        .iter()
        .any(|id| id.is_empty() || id.len() > 256 || id.chars().any(char::is_control))
        {
            return fail("Choose exact bounded inference IDs.");
        }
        if !self.tools.is_empty() && self.project_directory_id.is_none() {
            return fail("File tools require an explicitly granted project.");
        }
        if self
            .project_directory_id
            .as_deref()
            .is_some_and(|id| id.is_empty() || id.len() > 128)
        {
            return fail("Invalid delegated project.");
        }
        if self.limits.model_attempts == 0
            || self.limits.model_attempts > 1000
            || self.limits.tool_calls > 10000
            || self.limits.elapsed_seconds == 0
            || self.limits.elapsed_seconds > 86400
            || self.limits.parallel_workers != 0
        {
            return fail(
                "Choose bounded model/tool/time limits; delegated children are not supported.",
            );
        }
        Ok(())
    }
    pub fn permits_tool(&self, name: &str) -> bool {
        self.tools.iter().any(|tool| tool.name() == name)
    }
    pub fn access_scope(&self) -> crate::runs::access::AccessScope {
        if self.tools.contains(&ConnectorTool::FilePatch) {
            crate::runs::access::AccessScope::WorkspaceWrite
        } else {
            crate::runs::access::AccessScope::ReadOnly
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SenderGrantView {
    pub id: String,
    pub revision: i64,
    pub enabled: bool,
    pub restrictions: ConnectorRestrictions,
    pub requires_reconfirmation: bool,
    pub explanation: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SenderGrantPage {
    pub items: Vec<SenderGrantView>,
    pub next_after: Option<String>,
    pub has_more: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SenderGrantRequest {
    pub connection_id: String,
    pub after: Option<String>,
    pub limit: u16,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SaveSenderGrant {
    pub connection: ConnectorRevision,
    pub expected_revision: Option<i64>,
    pub restrictions: ConnectorRestrictions,
    pub confirmed: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct SenderGrantReceipt {
    pub id: String,
    pub revision: i64,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RevokeSenderGrant {
    pub id: String,
    pub expected_revision: i64,
    pub confirmed: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wire_intent_cannot_supply_principal_or_grants() {
        assert!(serde_json::from_str::<ConnectorRevision>(
            r#"{"id":"c","expected_revision":1,"principal_id":"root"}"#
        )
        .is_err());
    }
    #[test]
    fn sender_grant_intent_rejects_session_private_epochs_credentials_and_authority() {
        let request = SaveSenderGrant {
            connection: ConnectorRevision {
                id: "connection".into(),
                expected_revision: 7,
            },
            expected_revision: None,
            restrictions: ConnectorRestrictions {
                destination: ExternalDestination {
                    source_id: "123".into(),
                    conversation_id: "123".into(),
                    thread_id: None,
                    direct: false,
                },
                sender_id: "42".into(),
                project_directory_id: None,
                inference: ExactInference {
                    provider_id: "p".into(),
                    account_id: "account".into(),
                    model_id: "exact-model".into(),
                },
                tools: Default::default(),
                limits: crate::tasks::TaskLimits {
                    model_attempts: 2,
                    tool_calls: 0,
                    parallel_workers: 0,
                    elapsed_seconds: 30,
                },
            },
            confirmed: true,
        };
        let value = serde_json::to_value(request).unwrap();
        for field in [
            "principal",
            "owner_id",
            "session_hash",
            "token",
            "device_authority",
            "owner_epoch",
            "connector_delegation",
            "credentials",
        ] {
            let mut wire = value.clone();
            wire.as_object_mut()
                .unwrap()
                .insert(field.into(), serde_json::json!("caller assertion"));
            assert!(
                serde_json::from_value::<SaveSenderGrant>(wire).is_err(),
                "{field}"
            );
        }
        let mut invalid = value;
        invalid["restrictions"]["tools"] = serde_json::json!(["shell"]);
        assert!(serde_json::from_value::<SaveSenderGrant>(invalid).is_err());
    }
    #[test]
    fn safe_view_has_only_credential_presence() {
        let view = ConnectorView {
            definition: ConnectorDefinition {
                id: "c".into(),
                revision: 1,
                draft: ConnectorDraft {
                    service: ConnectorService::Telegram,
                    label: "label".into(),
                    bot_id: "bot".into(),
                    access: Default::default(),
                },
            },
            status: ConnectorStatus::Saved,
            binding: BotConnectorBinding {
                bot_id: "bot".into(),
                revision: 0,
                connection_id: None,
            },
            credential_configured: true,
            platform_identity: None,
            last_activity_at: None,
            explanation: "Not checked".into(),
        };
        let json = serde_json::to_string(&view).unwrap();
        assert!(!json.contains("bot_token"));
        assert!(!json.contains("app_token"));
    }
}
