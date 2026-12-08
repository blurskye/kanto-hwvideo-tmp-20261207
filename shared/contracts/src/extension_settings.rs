//! Immutable installation input and safe revisioned state. No paths, secrets or host grants.
use crate::extensions::ExtensionManifest;
use serde::{Deserialize, Serialize};

pub const MAX_EXTENSION_BUNDLE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
// One short-lived value per installed extension; boxing would change every constructor and pattern
// across the crates that share this wire type for a few hundred bytes on the stack.
#[allow(clippy::large_enum_variant)]
pub enum ExtensionBundle {
    Wasm {
        manifest: ExtensionManifest,
        modules: Vec<ModuleBytes>,
    },
    Instructions {
        id: String,
        name: String,
        version: String,
        text: String,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModuleBytes {
    pub id: String,
    pub bytes: Vec<u8>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstallExtension {
    pub expected_revision: Option<i64>,
    pub bundle: ExtensionBundle,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionRef {
    pub id: String,
    pub revision: i64,
}
impl ExtensionRef {
    /// Stable policy key for a tool from this installation, independent of revision.
    pub fn tool_policy_key(&self, tool: &str) -> String {
        tool_key(&self.id, tool)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ConfigureExtension {
    pub reference: ExtensionRef,
    pub enabled: bool,
    /// The tool policy revision used to read or change the on/off selection.
    pub policy_revision: i64,
    /// Selected tools; the authoritative three-way choices are in tool policy.
    pub allowed_tools: Vec<String>,
    pub instructions_granted: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RollbackExtension {
    pub reference: ExtensionRef,
    pub version_revision: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionView {
    pub reference: ExtensionRef,
    pub name: String,
    pub version: String,
    pub kind: ExtensionKind,
    pub enabled: bool,
    /// The tool policy revision used to read or change the on/off selection.
    pub policy_revision: i64,
    /// Selected tools; the authoritative three-way choices are in tool policy.
    pub allowed_tools: Vec<String>,
    pub instructions_granted: bool,
    pub available_tools: Vec<String>,
    pub digest: String,
    pub versions: Vec<i64>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionKind {
    Wasm,
    Instructions,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionPage {
    pub items: Vec<ExtensionView>,
    pub next_after: Option<String>,
}

pub const MAX_EXTENSION_PAGE_BYTES: usize = 4 * 1024 * 1024;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionVersionPage {
    pub reference: ExtensionRef,
    pub revisions: Vec<i64>,
    pub next_before: Option<i64>,
}
/// Policy identity for validated extension and tool IDs. Only colons need
/// escaping: a tilde is not allowed in either ID.
pub fn tool_key(extension: &str, tool: &str) -> String {
    format!(
        "extension:{}:{}",
        extension.replace(':', "~"),
        tool.replace(':', "~")
    )
}

impl ExtensionBundle {
    pub fn id(&self) -> &str {
        match self {
            Self::Wasm { manifest, .. } => &manifest.id,
            Self::Instructions { id, .. } => id,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instruction_import_preserves_exact_bytes_and_rejects_execution_fields() {
        let b = ExtensionBundle::Instructions {
            id: "bundle".into(),
            name: "日本語".into(),
            version: "1".into(),
            text: "🦀\r\n\nend\r\n".into(),
        };
        assert_eq!(
            serde_json::from_str::<ExtensionBundle>(&serde_json::to_string(&b).unwrap()).unwrap(),
            b
        );
        assert!(serde_json::from_str::<InstallExtension>(r#"{"expected_revision":null,"bundle":{"kind":"instructions","id":"x","name":"x","version":"1","text":""},"granted":true}"#).is_err());
    }
}
