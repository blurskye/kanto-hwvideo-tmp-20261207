//! Bounded server-side chat browsing. Cursors follow the persisted sidebar order.
use super::sessions::StoredChatSummary;
use serde::{Deserialize, Serialize};

pub const MAX_CHAT_QUERY_BYTES: usize = 512;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChatGroup {
    #[default]
    All,
    Unassigned,
    Project(i64),
    /// Page group bot chats and return the newest solo thread for each bot separately.
    BotThreads,
}
/// The persisted sidebar sort keys not already in a chat summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatOrder {
    pub bucket: i64,
    pub position: i64,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatCursor {
    pub bucket: i64,
    pub position: i64,
    pub updated_at: String,
    pub id: i64,
    pub revision: i64,
}
impl ChatCursor {
    pub fn valid(&self) -> bool {
        (0..=2).contains(&self.bucket)
            && self.position >= 0
            && self.id > 0
            && self.revision >= 0
            && self.updated_at.len() <= 128
    }

    /// Sidebar keyset: bucket and position ascend; updated time and ID descend.
    pub fn follows(&self, previous: &Self) -> bool {
        use std::cmp::Reverse;
        (
            self.bucket,
            self.position,
            Reverse(&self.updated_at),
            Reverse(self.id),
        ) > (
            previous.bucket,
            previous.position,
            Reverse(&previous.updated_at),
            Reverse(previous.id),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatPageRequest {
    pub group: ChatGroup,
    pub query: String,
    pub after: Option<ChatCursor>,
    pub limit: u16,
}
impl ChatPageRequest {
    pub fn valid(&self) -> bool {
        (1..=100).contains(&self.limit)
            && self.query.len() <= MAX_CHAT_QUERY_BYTES
            && !matches!(self.group, ChatGroup::Project(id) if id <= 0)
            && self.after.as_ref().is_none_or(ChatCursor::valid)
    }
}
/// Count every chat a search matches in a group, not just one page.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatMatchCount {
    pub group: ChatGroup,
    pub query: String,
}
impl ChatMatchCount {
    pub fn valid(&self) -> bool {
        self.query.len() <= MAX_CHAT_QUERY_BYTES
            && !matches!(self.group, ChatGroup::Project(id) if id <= 0)
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatPage {
    pub chats: Vec<StoredChatSummary>,
    /// Solo threads for BotThreads, independent of the group chat cursor.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub solo_threads: Vec<StoredChatSummary>,
    pub next: Option<ChatCursor>,
    /// Visible non-worker chat count for an unfiltered project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_count: Option<u64>,
    pub revision: i64,
}
/// Relative placement never needs a client to download the entire ordered list.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatPlacement {
    pub chat_id: i64,
    pub anchor_id: i64,
    pub after: bool,
    pub revision: i64,
}
impl ChatPlacement {
    pub fn valid(&self) -> bool {
        self.chat_id > 0
            && self.anchor_id > 0
            && self.chat_id != self.anchor_id
            && self.revision >= 0
    }
}
