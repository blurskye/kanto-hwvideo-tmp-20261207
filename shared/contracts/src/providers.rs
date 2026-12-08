//! Provider-independent reasoning selection wire values.
use serde::{Deserialize, Serialize};
pub mod accounts;
pub mod catalog;
pub mod inventory;
pub mod metadata;
pub mod model_rules;
pub mod operations;
pub mod payg;
pub mod pools;
pub mod quota;
pub mod tools;
pub mod usage;
pub mod wire;

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderFailureReason {
    QuotaExceeded,
    Authentication,
    RateLimit,
    Overloaded,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ThinkingVariant {
    #[default]
    Default,
    None,
    Minimal,
    Low,
    Medium,
    High,
    XHigh,
    Max,
}
impl ThinkingVariant {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::None => "None",
            Self::Minimal => "Minimal",
            Self::Low => "Low",
            Self::Medium => "Medium",
            Self::High => "High",
            Self::XHigh => "XHigh",
            Self::Max => "Max",
        }
    }
    pub fn from_label(label: &str) -> Self {
        match label {
            "None" => Self::None,
            "Minimal" => Self::Minimal,
            "Low" => Self::Low,
            "Medium" => Self::Medium,
            "High" => Self::High,
            "XHigh" => Self::XHigh,
            "Max" => Self::Max,
            _ => Self::Default,
        }
    }
    pub fn from_wire(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "none" => Some(Self::None),
            "minimal" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "medium" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" => Some(Self::XHigh),
            "max" => Some(Self::Max),
            _ => None,
        }
    }
}

/// Provider-independent speed selection. Speed is a model capability dimension,
/// never a separate model slug: adapters advertise which variants a model
/// accepts and how to encode the chosen one on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum SpeedVariant {
    #[default]
    Default,
    Normal,
    Fast,
}
impl SpeedVariant {
    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Normal => "Normal",
            Self::Fast => "Fast",
        }
    }
    pub fn from_label(label: &str) -> Self {
        match label {
            "Normal" => Self::Normal,
            "Fast" => Self::Fast,
            _ => Self::Default,
        }
    }
    pub fn from_wire(value: &str) -> Option<Self> {
        match value.to_ascii_lowercase().as_str() {
            "normal" | "standard" => Some(Self::Normal),
            "fast" | "priority" => Some(Self::Fast),
            _ => None,
        }
    }
    /// The variant actually applied when the user keeps the agent default.
    #[must_use]
    pub fn resolve(self) -> Self {
        match self {
            Self::Default => Self::Normal,
            variant => variant,
        }
    }
}
