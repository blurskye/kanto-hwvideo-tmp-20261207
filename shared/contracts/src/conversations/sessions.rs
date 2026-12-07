//! Conversation projections and persisted selection intent, independent of transport/storage.
use crate::providers::ThinkingVariant;
use serde::{Deserialize, Serialize};
/// Metadata-only organization; neither a directory grant nor runtime selection.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatProjectChange {
    pub chat_id: i64,
    pub project_id: Option<i64>,
    pub expected_project_id: Option<i64>,
}
impl ChatProjectChange {
    pub fn valid(&self) -> bool {
        self.chat_id > 0
            && self.project_id.is_none_or(|id| id > 0)
            && self.expected_project_id.is_none_or(|id| id > 0)
    }
}

/// Move one chat before another in the captured sidebar snapshot. None means last.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredChatSummary {
    /// Bot proven to have created the opening run, not a member of this chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<String>,
    /// Visible assistant messages newer than this person’s read position.
    #[serde(default)]
    pub unread: u32,
    pub id: i64,
    pub title: String,
    pub updated_at: String,
    /// Present on paged sidebar reads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub order: Option<super::browse::ChatOrder>,
    /// No mark means the chat is treated as seen.
    pub seen_through: Option<i64>,
    pub last_message_id: Option<i64>,
    #[serde(default)]
    pub project_id: Option<i64>,
    /// The bots in this chat, in order. The first one leads and answers a message that
    /// mentions nobody. Empty for a plain chat.
    #[serde(default)]
    pub bot_ids: Vec<String>,
    /// The latest run stopped at a usage limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub limited: bool,
    /// Unix seconds, when reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop: Option<crate::runs::RunStop>,
    /// Unix seconds when the chat's current run started; absent when nothing runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub running_since: Option<i64>,
    /// A run is admitted but none has started yet ("Queued").
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub queued: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MarkChatRead {
    pub through: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ChatContextUsage {
    pub chat_id: i64,
    pub provider_id: String,
    pub model_id: String,
    pub input_tokens: u64,
    pub output_tokens: u64,
    #[serde(default)]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub input_cost: Option<f64>,
    #[serde(default)]
    pub output_cost: Option<f64>,
    #[serde(default)]
    pub cache_read_cost: Option<f64>,
    #[serde(default)]
    pub cache_write_cost: Option<f64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatRuntimeSelection {
    /// Next-send preference projection, not historical run authority. Other
    /// runtime-selection saves never modify this field; use ChatAccessChoice.
    #[serde(default)]
    pub access_scope: Option<crate::runs::access::AccessScope>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_selection: Option<crate::providers::pools::ModelSelection>,
    /// The chat's worktree inside the project; None is the project folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<String>,
    pub chat_id: i64,
    pub agent_id: String,
    pub provider_id: String,
    pub model_id: String,
    pub thinking_variant: ThinkingVariant,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DefaultRuntimeSelection {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_selection: Option<crate::providers::pools::ModelSelection>,
    pub agent_id: String,
    pub provider_id: String,
    pub model_id: String,
    pub thinking_variant: ThinkingVariant,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredProject {
    /// ID of the bot that originally registered this project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_by: Option<String>,
    pub id: i64,
    pub title: String,
    #[serde(default)]
    pub location: Option<String>,
}
