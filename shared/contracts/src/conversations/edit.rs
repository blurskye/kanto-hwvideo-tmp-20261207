//! Explicit, compare-and-set sidebar actions. Deletion confirms the last message seen.
use serde::{Deserialize, Serialize};

/// Current values for confirming a chat edit. The watermark includes every message role.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatEditSnapshot {
    pub title: String,
    pub project_id: Option<i64>,
    pub project_title: Option<String>,
    pub last_message_id: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatAction {
    Rename { title: String },
    Delete { last_message_id: i64 },
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatEdit {
    pub chat_id: i64,
    pub expected_title: String,
    pub expected_project_id: Option<i64>,
    pub action: ChatAction,
}
impl ChatEdit {
    pub fn valid(&self) -> bool {
        self.chat_id > 0
            && self.expected_title.len() <= 16384
            && self.expected_project_id.is_none_or(|id| id > 0)
            && match &self.action {
                ChatAction::Rename { title } => {
                    !title.trim().is_empty()
                        && title.trim().chars().count() <= 80
                        && !title.chars().any(char::is_control)
                }
                ChatAction::Delete { last_message_id } => *last_message_id >= 0,
            }
    }
}
