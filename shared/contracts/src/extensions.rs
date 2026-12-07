//! Extension API contracts.
//!
//! The runtime owns installation, discovery and sandboxed JSON-tool invocation.
//! Manifests describe modules and contributions; clients receive safe summaries.

use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExtensionManifest {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub capabilities: ExtensionCapabilities,
    #[serde(default)]
    pub wasm: Vec<WasmModule>,
    #[serde(default)]
    pub contributes: ExtensionContributions,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExtensionCapabilities {
    #[serde(default)]
    pub tools: Vec<String>,
    #[serde(default)]
    pub workflow_nodes: Vec<String>,
    #[serde(default)]
    pub channels: Vec<String>,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub skills: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct WasmModule {
    /// Stable module id inside this extension, e.g. `main` or `github_tools`.
    pub id: String,
    /// Relative path from the extension directory to a `.wasm` artifact.
    pub path: String,
    /// ABI understood by the host. Defaults to the supported JSON ABI.
    #[serde(default = "default_wasm_abi")]
    pub abi: String,
    #[serde(default)]
    pub permissions: ExtensionPermissions,
}

fn default_wasm_abi() -> String {
    "kanto:json-v0".to_owned()
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExtensionPermissions {
    #[serde(default)]
    pub filesystem: Vec<FilesystemPermission>,
    #[serde(default)]
    pub network: Vec<NetworkPermission>,
    #[serde(default)]
    pub providers: Vec<String>,
    #[serde(default)]
    pub auth: Vec<String>,
    #[serde(default)]
    pub ui: Vec<UiPermission>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct FilesystemPermission {
    pub scope: String,
    #[serde(default)]
    pub read: bool,
    #[serde(default)]
    pub write: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct NetworkPermission {
    pub host: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct UiPermission {
    pub surface: ExtensionSurface,
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionSurface {
    Sidebar,
    TopBar,
    Composer,
    ChatMessage,
    Settings,
    AgentEditor,
    CommandPalette,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct ExtensionContributions {
    #[serde(default)]
    pub tools: Vec<ToolContribution>,
    #[serde(default)]
    pub providers: Vec<ProviderContribution>,
    #[serde(default)]
    pub commands: Vec<CommandContribution>,
    #[serde(default)]
    pub sidebar: Vec<SidebarContribution>,
    #[serde(default)]
    pub panels: Vec<PanelContribution>,
    #[serde(default)]
    pub workflow_nodes: Vec<WorkflowNodeContribution>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct ToolContribution {
    pub id: String,
    pub title: String,
    pub description: String,
    /// JSON schema object passed to providers as the tool parameters.
    pub parameters: serde_json::Value,
    pub module: String,
    pub function: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct ProviderContribution {
    pub id: String,
    pub label: String,
    pub module: String,
    #[serde(default)]
    pub auth: ProviderAuthContribution,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ProviderAuthContribution {
    #[default]
    None,
    ApiKey {
        placeholder: Option<String>,
        key_url: Option<String>,
    },
    OAuth {
        provider: String,
        authorize_url: String,
        token_url: String,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct CommandContribution {
    pub id: String,
    pub title: String,
    pub module: String,
    pub function: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct SidebarContribution {
    pub id: String,
    pub title: String,
    pub icon: Option<String>,
    pub module: String,
    pub function: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct PanelContribution {
    pub id: String,
    pub title: String,
    pub surface: ExtensionSurface,
    pub module: String,
    pub function: String,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
pub struct WorkflowNodeContribution {
    pub id: String,
    pub title: String,
    pub module: String,
    pub function: String,
    pub input_schema: serde_json::Value,
    pub output_schema: serde_json::Value,
}

/// Maximum description length used in extension discovery.
pub const MAX_DISCOVERY_DESCRIPTION_CHARS: usize = 128;

/// Installed-extension projection for clients. The host keeps discovery,
/// validation and lifecycle; this is the safe read shape.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct InstalledExtensionSummary {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: Option<String>,
}
impl From<ExtensionManifest> for InstalledExtensionSummary {
    fn from(manifest: ExtensionManifest) -> Self {
        Self {
            id: manifest.id,
            name: manifest.name.chars().take(128).collect(),
            version: manifest.version.chars().take(64).collect(),
            description: manifest
                .description
                .map(|text| text.chars().take(MAX_DISCOVERY_DESCRIPTION_CHARS).collect()),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WasmInvocationResult {
    pub output: Value,
}

#[cfg(test)]
mod tests {
    #[test]
    fn wasm_modules_default_to_the_supported_json_abi() {
        let missing = r#"{"id":"main","path":"main.wasm"}"#;
        assert_eq!(
            serde_json::from_str::<super::WasmModule>(missing)
                .unwrap()
                .abi,
            "kanto:json-v0"
        );
        let explicit = r#"{"id":"main","path":"main.wasm","abi":"kanto:json-v0"}"#;
        assert_eq!(
            serde_json::from_str::<super::WasmModule>(explicit)
                .unwrap()
                .abi,
            "kanto:json-v0"
        );
    }
}
