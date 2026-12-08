//! Owns chat history, goals, drafts, forks, message editing and inspection views.
//! `service::create_chat`, `service::load_chat`, `goals::save_chat_goal` and
//! `forks::fork_chat` are the main entry points.
//! It does not run the agent loop; `runs` owns execution and
//! `storage::db::queries::conversations` owns conversation database queries.

/// The chat vanished or another writer changed the expected goal revision.
#[derive(Debug)]
pub struct GoalConflict;
impl std::fmt::Display for GoalConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Chat is missing or its goal changed; reload before updating.")
    }
}
impl std::error::Error for GoalConflict {}

/// Missing chats and chats the caller can no longer change look the same.
#[derive(Debug)]
pub struct ChatUnavailable;

impl std::fmt::Display for ChatUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Chat is unavailable.")
    }
}

impl std::error::Error for ChatUnavailable {}

/// A durable row used by storage and provider replay, not a wire type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredMessage {
    pub steered: bool,
    /// Submitted files in selection order; bytes remain behind attachment authorization.
    pub attachments: Vec<kanto_contracts::attachments::StoredAttachment>,
    pub id: i64,
    pub chat_id: i64,
    pub role: String,
    pub content: String,
    pub tool_name: Option<String>,
    pub tool_title: Option<String>,
    pub tool_target: Option<String>,
    pub tool_success: Option<bool>,
    pub tool_presentation_json: Option<String>,
    pub provider_payload_json: Option<String>,
    /// The bot that wrote this reply, set on rows a bot's run produced.
    pub bot_id: Option<String>,
}

pub mod captured_syntax;
pub mod drafts;
pub mod edit;
pub mod forks;
pub mod goals;
pub mod inspection;
pub mod order;
pub mod service;
pub mod transcript;

#[cfg(test)]
mod tests;

pub mod calls;
