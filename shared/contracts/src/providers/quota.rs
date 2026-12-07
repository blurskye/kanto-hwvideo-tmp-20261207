//! Provider-neutral quota contract.
//!
//! Provider adapters own wire-format parsing and produce this normalized shape.
//! A successful arbitrary JSON response is not quota data until an adapter has
//! validated and translated it.

use serde::{Deserialize, Serialize};

/// Independent versioned reporting envelope; does not change persisted Window/Snapshot bytes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubjectSnapshot {
    pub provider_id: String,
    pub account_id: String,
    /// Verified upstream shared billing/allowance identity. None is NOT account equality evidence.
    pub verified_subject: Option<String>,
    pub revision: u64,
    pub observed_at: i64,
    /// Precise provider read time when known; catalog publication is not a read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub observed_at_millis: Option<i64>,
    pub fresh_until: i64,
    pub source: String,
    /// Confirmed provider permission, not inferred from a rounded percentage or countdown.
    pub ordinary_usage_allowed: Option<bool>,
    pub windows: Vec<MeasuredWindow>,
    pub benefits: Option<Vec<ResetBenefit>>,
    pub available_reset_count: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MeasuredWindow {
    pub window: Window,
    /// Adapter-confirmed native unit/window meaning, not a universal capacity percentage.
    pub unit: String,
    pub semantics: String,
    pub model_ids: Vec<String>,
    pub operation: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetBenefit {
    pub id: String,
    pub expires_at: Option<i64>,
    pub affected_windows: Vec<String>,
    pub available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", content = "data", rename_all = "snake_case")]
pub enum Status {
    Available(Snapshot),
    Unavailable,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub windows: Vec<Window>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Window {
    pub id: String,
    pub label: String,
    pub kind: WindowKind,
    pub period: Period,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remaining: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    /// RFC 3339 timestamp normalized by the provider adapter.
    pub reset_at: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub breakdown: Vec<Breakdown>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WindowKind {
    Requests,
    Tokens,
    Credits,
    ToolCalls,
    Other,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Period {
    Rolling { seconds: u64 },
    Weekly,
    Monthly,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Breakdown {
    pub id: String,
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_percent: Option<f64>,
}
