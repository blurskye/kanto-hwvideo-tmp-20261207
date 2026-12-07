//! Safe exported-tool account bindings; credentials stay in the daemon.
use serde::{Deserialize, Serialize};
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportedToolAccountView {
    pub id: String,
    pub label: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExportedToolBindingView {
    pub name: String,
    pub label: String,
    pub description: String,
    pub provider_id: String,
    pub provider_label: String,
    pub experimental: bool,
    pub enabled: bool,
    pub account_id: Option<String>,
    pub authorization_policy: String,
    pub accounts: Vec<ExportedToolAccountView>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UpdateExportedToolBindingRequest {
    pub tool_name: String,
    /// Values last read by this client; checked together under the provider lock.
    pub expected_account_id: Option<String>,
    pub expected_enabled: bool,
    pub account_id: String,
    pub enabled: bool,
}
