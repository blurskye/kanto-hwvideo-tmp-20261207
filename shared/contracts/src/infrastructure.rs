//! Redacted infrastructure configuration shared by ingress and frontend clients.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InfrastructureSettings {
    pub database_kind: String,
    pub database_source: String,
    pub storage_kind: String,
    pub storage_source: String,
    pub storage_path: String,
    pub vector_kind: String,
    pub vector_source: String,
    /// Revision of the stored infrastructure status.
    #[serde(default)]
    pub revision: i64,
    #[serde(default)]
    pub write_state: String,
    #[serde(default)]
    pub storage_path_source: String,
}
