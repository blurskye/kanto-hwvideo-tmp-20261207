//! Call intent and safe media projections. PCM is transient and never canonical history.
use crate::runs::access::AccessScope;
use serde::{Deserialize, Serialize};

/// 100 ms of mono PCM16 at 24 kHz.
pub const MIN_TURN_BYTES: usize = 4_800;

/// Call operation IDs are 1–128 ASCII letters, digits, hyphens or underscores.
pub fn valid_call_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StartCall {
    /// Retain before the first await; also the call ID for inspect/end after a lost ACK.
    pub operation_id: String,
    /// Zero atomically creates an empty conversation; CallView returns its real ID.
    pub chat_id: i64,
    pub agent_id: Option<String>,
    pub access_scope: AccessScope,
    pub project_directory_id: Option<String>,
    pub transcribe: bool,
}
/// A durable start outcome. A refused ID cannot be accepted by a later retry.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CallStart {
    Accepted(CallView),
    Refused { call_id: String, message: String },
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CallState {
    Active,
    Ended,
    Unknown,
}
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CallEndReason {
    HangUp,
    Expired,
    Idle,
    ProviderClosed,
    RuntimeRestarted,
    AuthorityRevoked,
    TransportUnknown,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CallView {
    pub id: String,
    pub chat_id: i64,
    pub state: CallState,
    pub provider_id: String,
    pub account_id: String,
    pub model: String,
    pub voice: String,
    pub transcription_model: Option<String>,
    pub capture_limit_seconds: u16,
    pub ends_at: i64,
    pub end_reason: Option<CallEndReason>,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct VoiceTurnUpload {
    pub call_id: String,
    pub turn: u32,
    pub pcm16_b64: String,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CallRef {
    pub call_id: String,
}
/// One push-to-talk press. Its turn is the monotonic number that press uploads, so the runtime
/// fences a late interrupt or release for an older press.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CallPress {
    pub call_id: String,
    pub turn: u32,
}
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct VoiceTurnReceipt {
    pub turn: u32,
    pub run_id: String,
    pub steering: bool,
}
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CallStreamEvent {
    Audio {
        response: String,
        sequence: u64,
        pcm16_b64: String,
    },
    ResponseAudioDone {
        response: String,
    },
    State {
        view: CallView,
    },
    Ended {
        reason: CallEndReason,
    },
}
