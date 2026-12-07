//! Bounded transcript projections. Provider-native history never travels to the view.
use serde::{Deserialize, Serialize};

/// A non-message line marking a periodic prompt sent to the model.
pub const PROMPT_REMINDER_ROLE: &str = "prompt_reminder";

pub const PAGE_SIZE: u16 = 20;
pub const CONTENT_CHARS: u32 = 4096;
pub const INLINE_PRESENTATION_CHARS: usize = 16_384;
/// Deferred presentation limit in Unicode scalar values, not UTF-8 bytes.
pub const MAX_PRESENTATION_CHARS: usize = 524_288;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptRequest {
    pub chat_id: i64,
    /// Exclusive backwards keyset cursor; None starts at the snapshot's tail.
    pub before: Option<i64>,
    pub through: i64,
    pub limit: u16,
}
impl TranscriptRequest {
    pub fn valid(&self) -> bool {
        self.chat_id > 0
            && self.through >= 0
            && self.before.is_none_or(|id| id > 0)
            && (1..=PAGE_SIZE).contains(&self.limit)
    }
}
/// Public provenance of a line, independent of its provider-facing role.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MessageSender {
    Person,
    Agent,
    Bot {
        bot_id: String,
    },
    Schedule {
        schedule_id: String,
    },
    /// The installed connector accepted this line; no external identity is exposed.
    Connector,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct TranscriptMessage {
    #[serde(default)]
    pub steered: bool,
    /// Submitted files in selection order; bytes remain behind attachment authorization.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<crate::attachments::StoredAttachment>,
    pub id: i64,
    pub chat_id: i64,
    /// UTC Unix seconds; absent only on older servers or synthetic lines.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at: Option<i64>,
    /// Prompt names captured when this reminder was sent, in stack order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reminder_prompt_names: Vec<String>,
    pub role: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sender: Option<MessageSender>,
    #[serde(default)]
    pub tool_name: Option<String>,
    #[serde(default)]
    pub tool_title: Option<String>,
    #[serde(default)]
    pub tool_target: Option<String>,
    #[serde(default)]
    pub tool_success: Option<bool>,
    #[serde(default)]
    pub tool_presentation_json: Option<String>,
    /// The bot that wrote this reply, set on rows a bot's run produced.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptEntry {
    pub message: TranscriptMessage,
    pub content_chars: u64,
    /// Safe correlation ID only; not the surrounding native provider payload.
    pub tool_call_id: Option<String>,
    pub presentation_deferred: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage_limit: Option<UsageLimitNotice>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failed_run: Option<FailedRunNotice>,
    /// A user message kept because its account was signed out. Show
    /// "<provider_label> is signed out" with Retry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_out: Option<SignedOutSend>,
}

/// The account a kept message waits for.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedOutSend {
    pub provider_id: String,
    pub account_id: String,
    pub provider_label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FailedRunNotice {
    pub run_id: String,
    /// The stored turn remains eligible; admission still checks current authority and inputs.
    pub retry_allowed: bool,
    /// Why it failed, safe to show: one short line with secret values masked.
    pub reason: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsageLimitNotice {
    pub run_id: String,
    pub state: crate::runs::UsageLimitResume,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TranscriptPage {
    /// The bot that created this chat through a verified parent run, not a chat member.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    /// Current authoritative chat project; included on initial/refresh pages.
    #[serde(default)]
    pub project: Option<crate::projects::ProjectSelection>,
    /// The owner's seen mark, included on the initial transcript page.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seen_through: Option<i64>,
    /// The bots in this chat, lead first. Empty for a plain chat.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub bot_ids: Vec<String>,
    /// Unix seconds when the chat's current run started; absent when nothing
    /// runs or the run is still queued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_since: Option<i64>,
    pub entries: Vec<TranscriptEntry>,
    pub next_before: Option<i64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentRequest {
    pub chat_id: i64,
    pub message_id: i64,
    /// Unicode scalar offset, matching SQL substring semantics (not UTF-8 bytes).
    pub offset: u32,
}
impl ContentRequest {
    pub fn valid(&self) -> bool {
        self.chat_id > 0 && self.message_id > 0 && self.offset <= i32::MAX as u32 - CONTENT_CHARS
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContentPage {
    pub text: String,
    pub total_chars: u64,
}
impl ContentPage {
    /// Every supported transport must expose the same complete bounded range.
    /// Empty/short nonterminal chunks are gaps, not an end-of-message signal.
    pub fn valid_for(&self, request: &ContentRequest) -> bool {
        request.valid()
            && self.text.chars().count() as u64
                == self
                    .total_chars
                    .saturating_sub(u64::from(request.offset))
                    .min(u64::from(CONTENT_CHARS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scalar_ranges_reject_short_pages_and_preserve_unicode() {
        let request = ContentRequest {
            chat_id: 7,
            message_id: 41,
            offset: 4096,
        };
        assert!(ContentPage {
            text: "中文🙂é".into(),
            total_chars: 4100
        }
        .valid_for(&request));
        assert!(!ContentPage {
            text: "中文🙂".into(),
            total_chars: 4100
        }
        .valid_for(&request));
        assert!(!ContentPage {
            text: String::new(),
            total_chars: 4100
        }
        .valid_for(&request));
        assert!(!ContentPage {
            text: "x".repeat(4097),
            total_chars: 8193
        }
        .valid_for(&request));
        assert!(ContentPage {
            text: String::new(),
            total_chars: 10
        }
        .valid_for(&request));
    }
}
