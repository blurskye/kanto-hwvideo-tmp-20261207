//! Owner-managed OpenAI-compatible model aliases and scoped client keys.
use crate::providers::pools::ModelSelection;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ServedModel {
    pub name: String,
    pub selection: ModelSelection,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelServingSettings {
    pub revision: i64,
    pub enabled: bool,
    pub lan: bool,
    pub port: u16,
    pub models: Vec<ServedModel>,
}

impl Default for ModelServingSettings {
    fn default() -> Self {
        Self {
            revision: 0,
            enabled: false,
            lan: false,
            port: 8721,
            models: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateServingKey {
    pub label: String,
    pub expires_at: Option<i64>,
    /// Empty grants all currently served names.
    pub models: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServingKeyView {
    pub id: String,
    pub label: String,
    pub preview: String,
    pub expires_at: Option<i64>,
    pub models: Vec<String>,
    pub created_at: i64,
    pub last_used: Option<i64>,
}

/// The bearer is shown only in the creation ACK. Do not store it in settings.
#[derive(Serialize, Deserialize)]
pub struct CreatedServingKey {
    pub key: ServingKeyView,
    pub bearer: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModelServingView {
    pub settings: ModelServingSettings,
    pub keys: Vec<ServingKeyView>,
}
