//! User-authored conversation intent, separate from agent plans and memory.

use serde::{Deserialize, Serialize};
pub mod browse;
pub mod calls;
pub mod captured_syntax;
pub mod drafts;
pub mod edit;
pub mod sessions;
pub mod steering;
pub mod transcript;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatGoal {
    pub chat_id: i64,
    pub revision: u64,
    pub value: Option<String>,
}
