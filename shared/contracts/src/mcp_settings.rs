//! Credential-free MCP configuration. Discovery is a real external effect, not a grant.
use crate::{
    mcp::McpToolSummary,
    secrets::{SecretInput, SecretRef},
};

/// The settings JSON picker accepts at most 4 MiB of source configuration.
pub const MAX_MCP_IMPORT_BYTES: usize = 4 * 1024 * 1024;

/// Standard MCP config containing write-only environment values, never a settings view.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImportMcpServers {
    pub json: SecretInput,
    /// Optional project for imported stdio servers, otherwise owned by this machine.
    pub project_id: Option<String>,
}

use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpEnvironmentRef {
    pub name: String,
    pub secret: SecretRef,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum McpTransport {
    StreamableHttp {
        endpoint: String,
        bearer: Option<SecretRef>,
    },
    Stdio {
        executable: String,
        arguments: Vec<String>,
        project_id: String,
        environment: Vec<McpEnvironmentRef>,
    },
}
impl std::fmt::Debug for McpTransport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::StreamableHttp { bearer, .. } => f
                .debug_struct("StreamableHttp")
                .field("endpoint", &"[WITHHELD]")
                .field("bearer_reference", bearer)
                .finish(),
            Self::Stdio {
                project_id,
                environment,
                ..
            } => f
                .debug_struct("Stdio")
                .field("executable_and_arguments", &"[WITHHELD]")
                .field("project_id", project_id)
                .field("environment_references", environment)
                .finish(),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpDefinition {
    pub id: String,
    pub label: String,
    pub transport: McpTransport,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveMcpServer {
    pub expected_revision: Option<i64>,
    pub definition: McpDefinition,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpRef {
    pub id: String,
    pub revision: i64,
}
impl McpRef {
    /// Stable policy key for a tool from this installation, independent of revision.
    pub fn tool_policy_key(&self, tool: &str) -> String {
        format!("mcp:{}:{tool}", self.id)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigureMcpServer {
    pub reference: McpRef,
    /// Discovery can change without advancing the server revision.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_discovery: Option<DiscoveryState>,
    pub enabled: bool,
    /// The tool policy revision used to read or change the on/off selection.
    pub policy_revision: i64,
    /// Selected tools; the authoritative three-way choices are in tool policy.
    pub allowed_tools: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DiscoverMcpTools {
    pub reference: McpRef,
    pub operation_id: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryState {
    Never,
    Pending,
    Confirmed,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpDiscoveryView {
    pub operation_id: String,
    pub reference: McpRef,
    pub state: DiscoveryState,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpServerView {
    pub reference: McpRef,
    pub definition: McpDefinition,
    pub enabled: bool,
    /// The tool policy revision used to read or change the on/off selection.
    pub policy_revision: i64,
    /// Selected tools; the authoritative three-way choices are in tool policy.
    pub allowed_tools: Vec<String>,
    pub tools: Vec<McpToolSummary>,
    pub discovery: DiscoveryState,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McpPage {
    pub items: Vec<McpServerView>,
    pub next_after: Option<String>,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_raw_input_debug_never_prints_embedded_credential_or_arguments() {
        let input = McpTransport::StreamableHttp {
            endpoint: "https://user:secret@example.test/mcp".into(),
            bearer: None,
        };
        assert!(!format!("{input:?}").contains("secret"));
        let input = McpTransport::Stdio {
            executable: "program".into(),
            arguments: vec!["--token=secret".into()],
            project_id: "p".into(),
            environment: vec![],
        };
        assert!(!format!("{input:?}").contains("secret"));
    }
    #[test]
    fn inline_credentials_and_client_grants_cannot_be_configuration() {
        assert!(serde_json::from_str::<McpTransport>(r#"{"kind":"stdio","executable":"a","arguments":[],"project_id":"p","environment":[],"env":{"KEY":"secret"}}"#).is_err());
        assert!(serde_json::from_str::<DiscoverMcpTools>(
            r#"{"reference":{"id":"m","revision":1},"operation_id":"op","principal":"admin"}"#
        )
        .is_err());
    }
}
