//! Named references, safe metadata and protected write-only input. Provider
//! OAuth/account material has its own adapter owner and is not a named secret.
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretRef {
    pub id: String,
    pub revision: i64,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretConsumerKind {
    ToolEnvironment,
    HookEnvironment,
    ConnectorCredential,
    McpEnvironment,
    ProxyPassword,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretConsumer {
    pub kind: SecretConsumerKind,
    /// Stable configured tool/hook/connector/MCP/proxy ID, never its label.
    pub id: String,
    /// Environment slot or adapter credential field.
    pub slot: String,
}

impl SecretConsumer {
    /// Opts in to using this secret under its saved name in shell commands.
    pub fn shell() -> Self {
        Self {
            kind: SecretConsumerKind::ToolEnvironment,
            id: "command_run".into(),
            slot: "ENVIRONMENT".into(),
        }
    }
}
/// Display metadata only. The token, password or private key stays write-only.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SecretMetadata {
    Token,
    Account { username: String, note: String },
    Ssh,
}

impl SecretMetadata {
    pub fn is_valid(&self) -> bool {
        match self {
            Self::Account { username, note } => {
                username.len() <= 256
                    && !username.chars().any(char::is_control)
                    && note.len() <= 4096
                    && !note
                        .chars()
                        .any(|c| c.is_control() && c != '\n' && c != '\t')
            }
            Self::Token | Self::Ssh => true,
        }
    }
}

/// The private owner of a saved secret. A project ID is its registered directory ID.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum SecretOwner {
    #[default]
    You,
    Space {
        id: String,
    },
    Project {
        id: String,
    },
    Bot {
        id: String,
    },
}

impl SecretOwner {
    pub fn project_id(&self) -> Option<&str> {
        match self {
            Self::Project { id } => Some(id),
            _ => None,
        }
    }

    pub fn bot_id(&self) -> Option<&str> {
        match self {
            Self::Bot { id } => Some(id),
            _ => None,
        }
    }
}

/// A user-created secret namespace. Its ID is stable across renames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretSpace {
    pub id: String,
    pub name: String,
}

/// Namespaces granted to a saved project, not including its built-in namespace.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProjectSecretSpaces {
    pub project: crate::projects::SavedProjectIdentity,
    pub spaces: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretDefinition {
    pub name: String,
    /// Absent on old records (token) and on legacy updates (keep).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<SecretMetadata>,
    /// Exactly one namespace owns this secret.
    #[serde(default)]
    pub owner: SecretOwner,
    /// Integration grants; command use is authorized separately by secret name.
    pub consumers: Vec<SecretConsumer>,
    pub expires_at: Option<i64>,
}
impl SecretDefinition {
    /// Shell grants use the saved name as the environment slot.
    pub fn has_valid_shell_name(&self) -> bool {
        !self.consumers.contains(&SecretConsumer::shell())
            || valid_command_environment_slot(&self.name)
    }
}

/// Whether a secret can occupy this slot in a local command's environment.
pub fn valid_command_environment_slot(name: &str) -> bool {
    valid_environment_slot(name)
        && ![
            "CREDENTIALS_",
            "LISTEN_",
            "NOTIFY_",
            "WATCHDOG_",
            "LC_",
            "MALLOC_",
            "GLIBC_",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        && !matches!(
            name,
            "SSH_AUTH_SOCK"
                | "LANG"
                | "LANGUAGE"
                | "TZ"
                | "LOCPATH"
                | "GCONV_PATH"
                | "PAGER"
                | "PYTHONSTARTUP"
                | "PYTHONINSPECT"
                | "PYTHONWARNINGS"
                | "PERLIO"
                | "RUBYLIB"
                | "BASHOPTS"
                | "SHELLOPTS"
        )
}

/// Whether a name can be set as a secret environment variable.
pub fn valid_environment_slot(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .enumerate()
            .all(|(i, b)| b == b'_' || b.is_ascii_uppercase() || (i > 0 && b.is_ascii_digit()))
        && ![
            "LD_", "DYLD_", "GIT_", "DBUS_", "XDG_", "SYSTEMD_", "CARGO_", "RUSTUP_",
        ]
        .iter()
        .any(|prefix| name.starts_with(prefix))
        && !matches!(
            name,
            "PATH"
                | "HOME"
                | "SHELL"
                | "ENV"
                | "BASH_ENV"
                | "IFS"
                | "CDPATH"
                | "PYTHONPATH"
                | "PYTHONHOME"
                | "PERL5OPT"
                | "PERL5LIB"
                | "RUBYOPT"
                | "NODE_OPTIONS"
                | "RUSTC_WRAPPER"
                | "RUSTC"
                | "RUSTFLAGS"
                | "GLIBC_TUNABLES"
                | "TMPDIR"
                | "TMP"
                | "TEMP"
                | "SSL_CERT_FILE"
                | "SSL_CERT_DIR"
                | "REQUESTS_CA_BUNDLE"
                | "CURL_CA_BUNDLE"
                | "HTTP_PROXY"
                | "HTTPS_PROXY"
                | "ALL_PROXY"
                | "NO_PROXY"
        )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretState {
    Configured,
    Expired,
    Revoked,
    Unavailable,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretView {
    pub reference: SecretRef,
    pub definition: SecretDefinition,
    pub state: SecretState,
    pub updated_at: i64,
}
impl SecretView {
    pub fn can_supply_proxy_password(&self, proxy_id: &str) -> bool {
        self.state == SecretState::Configured
            && self.definition.owner == SecretOwner::You
            && self.definition.consumers.iter().any(|consumer| {
                consumer.kind == SecretConsumerKind::ProxyPassword
                    && consumer.id == proxy_id
                    && consumer.slot == "password"
            })
    }
}

/// A private key discovered by the daemon; only metadata leaves the machine.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshKeyCandidate {
    pub path: String,
    pub suggested_name: String,
    pub encrypted: bool,
}

/// A selection from the daemon's SSH folder, with its intended vault name.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshKeySelection {
    pub path: String,
    pub name: String,
}

/// Per-name outcome of importing keys; neither paths nor key contents are returned.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SshKeyImport {
    pub imported: Vec<String>,
    pub skipped: Vec<String>,
}

/// Values may enter only a protected authenticated write operation. Never
/// serialize this into generic frontend storage, diagnostics or events.
#[derive(Serialize, Deserialize)]
#[serde(transparent)]
pub struct SecretInput(String);
impl SecretInput {
    pub fn new(value: String) -> Self {
        Self(value)
    }
    pub fn expose_for_write(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for SecretInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretInput([REDACTED])")
    }
}
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveSecretRequest {
    /// New records accept a stable client-generated ID for lost-ACK inspection.
    pub id: String,
    /// None creates; Some replaces metadata under an exact revision.
    pub expected_revision: Option<i64>,
    pub definition: SecretDefinition,
    /// None or empty means Keep, NOT revoke. Never prefill a saved value.
    pub replacement: Option<SecretInput>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChangeSecretRequest {
    pub reference: SecretRef,
}

/// Associate a personal secret with a registered project without copying its value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetProjectSecretGrant {
    pub reference: SecretRef,
    pub project: crate::projects::SavedProjectIdentity,
    pub granted: bool,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SecretAuditAction {
    Created,
    Replaced,
    MetadataChanged,
    ProjectGranted,
    ProjectGrantRemoved,
    Revoked,
    Deleted,
    Resolved,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretAuditView {
    pub sequence: i64,
    pub reference: SecretRef,
    pub action: SecretAuditAction,
    pub consumer: Option<SecretConsumer>,
    pub at: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretAuditPage {
    pub entries: Vec<SecretAuditView>,
    pub next_before: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretList {
    pub items: Vec<SecretView>,
    pub next_after: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn user_created_namespace_owner_follows_the_wire_shape() {
        let owner = SecretOwner::Space { id: "team".into() };
        assert_eq!(
            serde_json::to_value(&owner).unwrap(),
            serde_json::json!({"kind":"space","id":"team"})
        );
    }

    #[test]
    fn input_debug_and_safe_views_never_expose_values() {
        let value = SecretInput::new("private-🗝\r\nvalue".into());
        assert_eq!(format!("{value:?}"), "SecretInput([REDACTED])");
        assert_eq!(value.expose_for_write(), "private-🗝\r\nvalue");
        let safe = serde_json::json!({
            "reference": {"id": "secret", "revision": 1},
            "definition": {"name": "Name", "owner": {"kind": "you"}, "consumers": [], "expires_at": null},
            "state": "configured", "updated_at": 1
        });
        let view: SecretView = serde_json::from_value(safe.clone()).unwrap();
        let serialized = serde_json::to_value(&view).unwrap();
        let mut keys: Vec<_> = serialized
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        keys.sort_unstable();
        assert_eq!(keys, ["definition", "reference", "state", "updated_at"]);
        assert_eq!(serialized, safe);
        let mut injected = safe;
        injected["value"] = "leak".into();
        assert!(serde_json::from_value::<SecretView>(injected).is_err());
    }
    #[test]
    fn write_intent_cannot_carry_verified_principal_or_grants() {
        let base = serde_json::json!({"id":"secret", "expected_revision":null, "definition":{"name":"Name","owner":{"kind":"you"},"consumers":[],"expires_at":null}, "replacement":"write-only"});
        assert!(serde_json::from_value::<SaveSecretRequest>(base.clone()).is_ok());
        for field in ["principal_id", "grants", "runtime", "permission_snapshot"] {
            let mut value = base.clone();
            value[field] = serde_json::json!("forged");
            assert!(serde_json::from_value::<SaveSecretRequest>(value).is_err());
        }
    }
}
