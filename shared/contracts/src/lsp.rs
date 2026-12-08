//! LSP wire contracts. The session/registry behaviour lives in
//! `kanto_runtime::integrations::lsp`.
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LspServerConfig {
    pub id: String,
    pub language_id: String,
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
    #[serde(default)]
    pub file_extensions: Vec<String>,
}

/// A language server the daemon knows how to set up. `path` is where it is installed on the
/// daemon's machine, or None when it is not installed there.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct KnownLspServer {
    pub id: String,
    pub language_id: String,
    /// The program's name on the daemon's search path.
    pub command: String,
    pub args: Vec<String>,
    pub file_extensions: Vec<String>,
    pub path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LspResult {
    pub ok: bool,
    #[serde(default)]
    pub output: Value,
}
