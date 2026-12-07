//! Authorized, bounded inspection of Kanto-owned context; never native replay or credentials.
use serde::{Deserialize, Serialize};
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InspectionRequest {
    pub chat_id: i64,
    pub before: Option<i64>,
    pub message_id: Option<i64>,
    pub offset: u32,
}
impl InspectionRequest {
    pub fn valid(&self) -> bool {
        self.chat_id > 0
            && self.before.is_none_or(|n| n > 0)
            && self.message_id.is_none_or(|n| n > 0)
            && (self.message_id.is_some() || self.offset == 0)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Injection {
    pub id: i64,
    pub label: String,
    pub role: String,
    pub text: String,
    pub total_chars: u64,
    /// Canonical insertion anchor; zero means before the first human message.
    #[serde(default)]
    pub after_message: Option<i64>,
    #[serde(default)]
    pub after_tool_call: Option<String>,
    /// False for historical assembly captures without a known original position.
    #[serde(default)]
    pub position_known: bool,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct RequestMetrics {
    pub provider: String,
    pub model: String,
    pub purpose: String,
    pub ttft_ms: Option<u64>,
    pub elapsed_ms: u64,
    pub generation_ms: Option<u64>,
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
}
impl RequestMetrics {
    pub fn tokens_per_second(&self) -> Option<f64> {
        let ms = self.generation_ms.filter(|ms| *ms > 0)?;
        Some(self.output_tokens? as f64 * 1000.0 / ms as f64)
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Default)]
pub struct InspectionPage {
    /// The original main-agent baseline is independent of the inspection page.
    #[serde(default)]
    pub baseline: Option<Injection>,
    pub injections: Vec<Injection>,
    pub next_before: Option<i64>,
    pub metrics: Option<RequestMetrics>,
}

/// Persisted position marker for a recorded injection: the public message it
/// follows. Opaque display data, never an authorization anchor.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CapturePosition {
    pub after_message: Option<i64>,
    /// Full display-only reasoning stored beside this compaction's checkpoint.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compaction_id: Option<i64>,
}
