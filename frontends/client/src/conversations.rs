//! Typed conversation operations. The runtime owns validation and persistence.
#[cfg(all(test, feature = "in-process-client"))]
mod access_tests;
pub mod drafts;
use crate::connection::ClientError;
use crate::service::{ServiceConnection, Transport};
use kanto_contracts::conversations::sessions::*;
use kanto_contracts::conversations::transcript::TranscriptMessage;
use kanto_contracts::runs::access::{AccessScope, ChatAccessChoice};
use serde_json::json;
use std::future::Future;

/// Client-side placeholder for a transcript row with an unrecognized role.
pub const UNSUPPORTED_TRANSCRIPT_ROLE: &str = "unsupported";
/// The text shown instead of interpreting an unrecognized transcript row.
pub const UNSUPPORTED_TRANSCRIPT_MESSAGE: &str = "Unsupported message.";

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ServiceConnection<T> {
    pub async fn steer_chat(
        &self,
        chat_id: i64,
        run_id: String,
        text: String,
        attachments: Vec<String>,
        client_id: String,
    ) -> Result<(), SteerChatError> {
        let input = kanto_contracts::conversations::steering::SteerChat {
            run_id,
            text,
            attachments,
            client_id,
        };
        if chat_id <= 0 || !input.valid() {
            return Err(SteerChatError::Request(ClientError::InvalidRequest));
        }
        self.json(&format!("/api/chats/{chat_id}/steer"), json!(input))
            .await
            .map_err(|error| match error {
                // This route reserves 409 for a changed or closed run.
                ClientError::Conflict => SteerChatError::RunChanged,
                other => SteerChatError::Request(other),
            })
    }

    /// Mark the transcript read through a message the client has already received.
    pub async fn mark_read(&self, chat_id: i64, through: i64) -> Result<(), ClientError> {
        use crate::service::{Deadline, MAX_RESPONSE, UNARY_DEADLINE};
        if chat_id <= 0 || through <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        self.request_json(
            "PUT",
            &format!("/api/chats/{chat_id}/read"),
            json!(MarkChatRead { through }),
            Deadline::Unary(UNARY_DEADLINE),
            MAX_RESPONSE,
        )
        .await
    }

    pub async fn load_todos(
        &self,
        chat_id: i64,
    ) -> Result<Vec<kanto_contracts::todos::Todo>, ClientError> {
        if chat_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let todos: Vec<kanto_contracts::todos::Todo> = self
            .json("/api/conversations/todos", json!({"chat_id": chat_id}))
            .await?;
        kanto_contracts::todos::parse(&json!({"todos": todos}))
            .map_err(|_| ClientError::InvalidResponse)
    }

    /// Read the current comparison values for one chat.
    pub async fn chat_edit_snapshot(
        &self,
        chat_id: i64,
    ) -> Result<kanto_contracts::conversations::edit::ChatEditSnapshot, ClientError> {
        if chat_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let snapshot: kanto_contracts::conversations::edit::ChatEditSnapshot = self
            .json(
                "/api/conversations/edit-snapshot",
                json!({"chat_id": chat_id}),
            )
            .await?;
        if snapshot.last_message_id < 0 || snapshot.project_id.is_some_and(|id| id <= 0) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(snapshot)
    }

    /// Read summaries for known chat IDs without walking the sidebar.
    pub async fn chat_summaries(&self, ids: &[i64]) -> Result<Vec<StoredChatSummary>, ClientError> {
        if ids.len() > 100 || ids.iter().any(|id| *id <= 0) {
            return Err(ClientError::InvalidRequest);
        }
        let chats: Vec<StoredChatSummary> = self
            .json("/api/app/chats", json!({ "chat_ids": ids }))
            .await?;
        if chats.len() > ids.len() || chats.iter().any(|chat| !ids.contains(&chat.id)) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(chats)
    }

    /// Read every sidebar page for views that need a complete list.
    pub async fn all_chats(&self) -> Result<Vec<StoredChatSummary>, ClientError> {
        self.all_chats_with_revision().await.map(|(chats, _)| chats)
    }

    /// Return the sidebar ordering revision used for the loaded pages.
    pub async fn all_chats_with_revision(
        &self,
    ) -> Result<(Vec<StoredChatSummary>, i64), ClientError> {
        self.scan_chat_pages(None).await
    }

    /// Read pages only until the requested chat is found.
    pub async fn chat_summary(
        &self,
        chat_id: i64,
    ) -> Result<Option<StoredChatSummary>, ClientError> {
        if chat_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let (chats, _) = self.scan_chat_pages(Some(chat_id)).await?;
        Ok(chats.into_iter().next())
    }

    async fn scan_chat_pages(
        &self,
        chat_id: Option<i64>,
    ) -> Result<(Vec<StoredChatSummary>, i64), ClientError> {
        match self.read_chat_pages(chat_id).await {
            // A conflict invalidates the cursor and any rows already collected.
            Err(ClientError::Conflict) => self.read_chat_pages(chat_id).await,
            result => result,
        }
    }

    async fn read_chat_pages(
        &self,
        chat_id: Option<i64>,
    ) -> Result<(Vec<StoredChatSummary>, i64), ClientError> {
        use kanto_contracts::conversations::browse::{ChatGroup, ChatPageRequest};
        let mut chats = Vec::new();
        let mut seen = std::collections::HashSet::new();
        let mut after = None;
        loop {
            let page = self
                .chat_page(ChatPageRequest {
                    group: ChatGroup::All,
                    query: String::new(),
                    after,
                    limit: 100,
                })
                .await?;
            if !page.chats.iter().all(|chat| seen.insert(chat.id)) {
                return Err(ClientError::InvalidResponse);
            }
            if seen.len() > 10_000
                || (seen.len() == 10_000 && page.next.is_some() && chat_id.is_none())
            {
                return Err(ClientError::ResponseTooLarge);
            }
            chats.extend(
                page.chats
                    .into_iter()
                    .filter(|chat| chat_id.is_none_or(|id| chat.id == id)),
            );
            after = page.next;
            if after.is_none() || (chat_id.is_some() && !chats.is_empty()) {
                return Ok((chats, page.revision));
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum SteerChatError {
    RunChanged,
    Request(ClientError),
}

pub trait ConversationConnection {
    fn edit_chat(
        &self,
        request: kanto_contracts::conversations::edit::ChatEdit,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn transcript_page(
        &self,
        request: kanto_contracts::conversations::transcript::TranscriptRequest,
    ) -> impl Future<
        Output = Result<kanto_contracts::conversations::transcript::TranscriptPage, ClientError>,
    >;
    fn content_page(
        &self,
        request: kanto_contracts::conversations::transcript::ContentRequest,
    ) -> impl Future<Output = Result<kanto_contracts::conversations::transcript::ContentPage, ClientError>>;
    fn tool_presentation(
        &self,
        chat_id: i64,
        message_id: i64,
    ) -> impl Future<Output = Result<Option<String>, ClientError>>;
    fn chat_page(
        &self,
        request: kanto_contracts::conversations::browse::ChatPageRequest,
    ) -> impl Future<Output = Result<kanto_contracts::conversations::browse::ChatPage, ClientError>>;
    /// Every chat a search matches in a group, for "N matches".
    fn count_chat_matches(
        &self,
        group: kanto_contracts::conversations::browse::ChatGroup,
        query: String,
    ) -> impl Future<Output = Result<u64, ClientError>>;
    fn place_chat(
        &self,
        request: kanto_contracts::conversations::browse::ChatPlacement,
    ) -> impl Future<Output = Result<i64, ClientError>>;
    fn move_chat(
        &self,
        request: ChatProjectChange,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn create_chat(&self, title: String) -> impl Future<Output = Result<i64, ClientError>>;
    fn create_chat_with_bot(
        &self,
        title: String,
        bot_id: String,
    ) -> impl Future<Output = Result<i64, ClientError>>;
    fn fork_chat(
        &self,
        chat_id: i64,
        through_message_id: i64,
    ) -> impl Future<Output = Result<StoredChatSummary, ClientError>>;
    fn load_chat_runtime(
        &self,
        chat_id: i64,
    ) -> impl Future<Output = Result<Option<ChatRuntimeSelection>, ClientError>>;
    fn load_chat_context_usage(
        &self,
        chat_id: i64,
    ) -> impl Future<Output = Result<Option<ChatContextUsage>, ClientError>>;
    fn load_default_runtime(
        &self,
    ) -> impl Future<Output = Result<Option<DefaultRuntimeSelection>, ClientError>>;
    /// Change only the next-send access choice. Older/fake adapters must fail
    /// honestly; they cannot acknowledge by saving a stale runtime selection.
    fn save_chat_access(
        &self,
        _chat_id: i64,
        _scope: AccessScope,
    ) -> impl Future<Output = Result<(), ClientError>> {
        async { Err(ClientError::Incompatible) }
    }
    fn save_chat_runtime(
        &self,
        selection: ChatRuntimeSelection,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn list_projects(&self) -> impl Future<Output = Result<Vec<StoredProject>, ClientError>>;
    fn create_project(
        &self,
        title: String,
        location: Option<String>,
    ) -> impl Future<Output = Result<i64, ClientError>>;
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ServiceConnection<T> {
    /// Load one more text page and, if promised, the stored tool presentation.
    pub async fn extend_transcript_entry(
        &self,
        chat_id: i64,
        entry: &mut kanto_contracts::conversations::transcript::TranscriptEntry,
    ) -> Result<(), ClientError> {
        let offset = u32::try_from(entry.message.content.chars().count())
            .map_err(|_| ClientError::InvalidResponse)?;
        self.extend_transcript_entry_from(chat_id, entry, offset)
            .await?;
        Ok(())
    }

    /// Read a complete entry, advancing the checked scalar offset one page at a time.
    pub async fn hydrate_transcript_entry(
        &self,
        chat_id: i64,
        entry: &mut kanto_contracts::conversations::transcript::TranscriptEntry,
    ) -> Result<(), ClientError> {
        let mut offset = u32::try_from(entry.message.content.chars().count())
            .map_err(|_| ClientError::InvalidResponse)?;
        loop {
            offset = self
                .extend_transcript_entry_from(chat_id, entry, offset)
                .await?;
            if u64::from(offset) == entry.content_chars {
                return Ok(());
            }
        }
    }

    async fn extend_transcript_entry_from(
        &self,
        chat_id: i64,
        entry: &mut kanto_contracts::conversations::transcript::TranscriptEntry,
        mut offset: u32,
    ) -> Result<u32, ClientError> {
        use kanto_contracts::conversations::transcript::{ContentRequest, CONTENT_CHARS};

        let message = &mut entry.message;
        if message.chat_id != chat_id || u64::from(offset) > entry.content_chars {
            return Err(ClientError::InvalidResponse);
        }
        if u64::from(offset) < entry.content_chars {
            let request = ContentRequest {
                chat_id,
                message_id: message.id,
                offset,
            };
            if !request.valid() {
                return Err(ClientError::InvalidResponse);
            }
            let page = self.content_page(request).await?;
            if page.total_chars != entry.content_chars || page.text.is_empty() {
                return Err(ClientError::InvalidResponse);
            }
            message.content.push_str(&page.text);
            // content_page already checked the scalar count for this range.
            offset +=
                (entry.content_chars - u64::from(offset)).min(u64::from(CONTENT_CHARS)) as u32;
        }
        if entry.presentation_deferred {
            if message.tool_presentation_json.is_none() {
                message.tool_presentation_json = Some(
                    self.tool_presentation(chat_id, message.id)
                        .await?
                        .ok_or(ClientError::InvalidResponse)?,
                );
            }
            entry.presentation_deferred = false;
        }
        Ok(offset)
    }
}

impl<T: Transport> ConversationConnection for ServiceConnection<T> {
    async fn edit_chat(
        &self,
        request: kanto_contracts::conversations::edit::ChatEdit,
    ) -> Result<(), ClientError> {
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        self.json("/api/conversations/edit", json!({"request":request}))
            .await
    }
    async fn transcript_page(
        &self,
        request: kanto_contracts::conversations::transcript::TranscriptRequest,
    ) -> Result<kanto_contracts::conversations::transcript::TranscriptPage, ClientError> {
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let mut page: kanto_contracts::conversations::transcript::TranscriptPage = self
            .json("/api/conversations/transcript", json!({"request":request}))
            .await?;
        if page.seen_through.is_some_and(|seen| seen < 0)
            || page.entries.len() > usize::from(request.limit)
            || page.entries.iter().any(|e| {
                let inline_chars = e.message.content.chars().count() as u64;
                e.message.chat_id != request.chat_id
                    || inline_chars > e.content_chars
                    || e.message.id <= 0
                    || e.message.id > request.through
                    || e.message.id >= request.before.unwrap_or(i64::MAX)
            })
            || page
                .entries
                .windows(2)
                .any(|w| w[0].message.id >= w[1].message.id)
            || page
                .next_before
                .is_some_and(|id| page.entries.first().is_none_or(|e| e.message.id != id))
        {
            return Err(ClientError::InvalidResponse);
        }
        if let Some(project) = &page.project {
            if project.record.as_ref().is_some_and(|r| r.id <= 0)
                || project.directory.as_ref().is_some_and(|d| {
                    d.id.is_empty() || d.record_id != project.record.as_ref().map(|r| r.id)
                })
            {
                return Err(ClientError::InvalidResponse);
            }
        }
        for entry in &mut page.entries {
            if !matches!(
                entry.message.role.as_str(),
                "user"
                    | "assistant"
                    | "thinking"
                    | "tool"
                    | "compaction"
                    | "error"
                    | kanto_contracts::conversations::transcript::PROMPT_REMINDER_ROLE
            ) {
                // Keep the canonical position, not content or actions we cannot interpret.
                entry.message = TranscriptMessage {
                    created_at: entry.message.created_at,
                    reminder_prompt_names: Vec::new(),
                    sender: None,
                    id: entry.message.id,
                    chat_id: entry.message.chat_id,
                    role: UNSUPPORTED_TRANSCRIPT_ROLE.into(),
                    content: UNSUPPORTED_TRANSCRIPT_MESSAGE.into(),
                    steered: false,
                    attachments: Vec::new(),
                    tool_name: None,
                    tool_title: None,
                    tool_target: None,
                    tool_success: None,
                    tool_presentation_json: None,
                    bot_id: None,
                };
                entry.content_chars = UNSUPPORTED_TRANSCRIPT_MESSAGE.chars().count() as u64;
                entry.tool_call_id = None;
                entry.presentation_deferred = false;
                entry.usage_limit = None;
                entry.failed_run = None;
            } else if entry.usage_limit.as_ref().is_some_and(|notice| {
                entry.message.role != "error" || notice.run_id.trim().is_empty()
            }) || entry.failed_run.as_ref().is_some_and(|notice| {
                entry.message.role != "error"
                    || entry.usage_limit.is_some()
                    || notice.run_id.trim().is_empty()
            }) {
                return Err(ClientError::InvalidResponse);
            }
        }
        Ok(page)
    }
    async fn content_page(
        &self,
        request: kanto_contracts::conversations::transcript::ContentRequest,
    ) -> Result<kanto_contracts::conversations::transcript::ContentPage, ClientError> {
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let page: kanto_contracts::conversations::transcript::ContentPage = self
            .json("/api/conversations/content", json!({"request":request}))
            .await?;
        if !page.valid_for(&request) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn tool_presentation(
        &self,
        chat_id: i64,
        message_id: i64,
    ) -> Result<Option<String>, ClientError> {
        if chat_id <= 0 || message_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        self.json(
            "/api/conversations/presentation",
            json!({"chat_id":chat_id,"message_id":message_id}),
        )
        .await
    }
    async fn count_chat_matches(
        &self,
        group: kanto_contracts::conversations::browse::ChatGroup,
        query: String,
    ) -> Result<u64, ClientError> {
        let request = kanto_contracts::conversations::browse::ChatMatchCount { group, query };
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        self.json("/api/conversations/page/count", json!({"request":request}))
            .await
    }
    async fn chat_page(
        &self,
        request: kanto_contracts::conversations::browse::ChatPageRequest,
    ) -> Result<kanto_contracts::conversations::browse::ChatPage, ClientError> {
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let page: kanto_contracts::conversations::browse::ChatPage = self
            .json("/api/conversations/page", json!({"request":request}))
            .await?;
        let after = request.after.as_ref();
        if page.revision < 0
            || after.is_some_and(|after| after.revision != page.revision)
            || page
                .next
                .as_ref()
                .is_some_and(|next| next.revision != page.revision)
        {
            return Err(ClientError::StaleContext);
        }
        use std::{cmp::Reverse, collections::HashSet};
        if page.chats.len() > usize::from(request.limit) {
            return Err(ClientError::InvalidResponse);
        }
        let mut solo_ids = HashSet::new();
        let mut solo_bots = HashSet::new();
        if (request.group != kanto_contracts::conversations::browse::ChatGroup::BotThreads
            && !page.solo_threads.is_empty())
            || page.solo_threads.iter().any(|chat| {
                chat.id <= 0
                    || chat.bot_ids.len() != 1
                    || !solo_ids.insert(chat.id)
                    || !solo_bots.insert(chat.bot_ids[0].as_str())
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        fn cursor_key(
            cursor: &kanto_contracts::conversations::browse::ChatCursor,
        ) -> (i64, i64, Reverse<&str>, Reverse<i64>) {
            (
                cursor.bucket,
                cursor.position,
                Reverse(cursor.updated_at.as_str()),
                Reverse(cursor.id),
            )
        }
        let mut previous = after.map(cursor_key);
        let mut seen = HashSet::new();
        for chat in &page.chats {
            let Some(order) = chat.order else {
                return Err(ClientError::InvalidResponse);
            };
            let key = (
                order.bucket,
                order.position,
                Reverse(chat.updated_at.as_str()),
                Reverse(chat.id),
            );
            if !(0..=2).contains(&order.bucket)
                || order.position < 0
                || chat.updated_at.len() > 128
                || chat.id <= 0
                || after.is_some_and(|after| chat.id == after.id)
                || solo_ids.contains(&chat.id)
                || !seen.insert(chat.id)
                || previous.is_some_and(|previous| key <= previous)
            {
                return Err(ClientError::InvalidResponse);
            }
            previous = Some(key);
        }
        if page.next.as_ref().is_some_and(|next| {
            page.chats.is_empty()
                || !next.valid()
                || after.is_some_and(|after| !next.follows(after))
                || Some(cursor_key(next)) != previous
        }) {
            return Err(ClientError::InvalidResponse);
        }
        if request.after.as_ref().is_some_and(|after| {
            after.revision != page.revision
                || page.next.as_ref().is_some_and(|next| !next.follows(after))
        }) {
            return Err(ClientError::StaleContext);
        }
        Ok(page)
    }
    async fn place_chat(
        &self,
        request: kanto_contracts::conversations::browse::ChatPlacement,
    ) -> Result<i64, ClientError> {
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let expected = request
            .revision
            .checked_add(1)
            .ok_or(ClientError::InvalidRequest)?;
        let revision: i64 = self
            .json("/api/conversations/place", json!({"request":request}))
            .await?;
        if revision != expected {
            return Err(ClientError::InvalidResponse);
        }
        Ok(revision)
    }
    async fn move_chat(&self, request: ChatProjectChange) -> Result<(), ClientError> {
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        self.json("/api/conversations/project", json!({"request":request}))
            .await
    }
    async fn create_chat(&self, title: String) -> Result<i64, ClientError> {
        let id = self
            .json("/api/app/chat/create", json!({"title":title}))
            .await?;
        if id <= 0 {
            return Err(ClientError::InvalidResponse);
        }
        Ok(id)
    }
    async fn create_chat_with_bot(
        &self,
        title: String,
        bot_id: String,
    ) -> Result<i64, ClientError> {
        if bot_id.is_empty() || bot_id.len() > 256 {
            return Err(ClientError::InvalidRequest);
        }
        let id = self
            .json(
                "/api/app/chat/create",
                json!({"title":title,"bot_id":bot_id}),
            )
            .await?;
        if id <= 0 {
            return Err(ClientError::InvalidResponse);
        }
        Ok(id)
    }
    async fn fork_chat(
        &self,
        chat_id: i64,
        through_message_id: i64,
    ) -> Result<StoredChatSummary, ClientError> {
        if chat_id <= 0 || through_message_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let fork: StoredChatSummary = self
            .json(
                "/api/app/chat/fork",
                json!({"chat_id":chat_id,"through_message_id":through_message_id}),
            )
            .await?;
        if fork.id <= 0 || fork.id == chat_id {
            return Err(ClientError::InvalidResponse);
        }
        Ok(fork)
    }
    async fn load_default_runtime(&self) -> Result<Option<DefaultRuntimeSelection>, ClientError> {
        self.json("/api/app/runtime/default/load", json!({})).await
    }
    async fn list_projects(&self) -> Result<Vec<StoredProject>, ClientError> {
        self.json("/api/app/projects", json!({})).await
    }
    async fn create_project(
        &self,
        title: String,
        location: Option<String>,
    ) -> Result<i64, ClientError> {
        let id = self
            .json(
                "/api/app/project/create",
                json!({"title":title,"location":location}),
            )
            .await?;
        if id <= 0 {
            return Err(ClientError::InvalidResponse);
        }
        Ok(id)
    }
    async fn load_chat_runtime(
        &self,
        chat_id: i64,
    ) -> Result<Option<ChatRuntimeSelection>, ClientError> {
        if chat_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let row: Option<ChatRuntimeSelection> = self
            .json("/api/app/chat/runtime/load", json!({"chat_id":chat_id}))
            .await?;
        if row.as_ref().is_some_and(|r| r.chat_id != chat_id) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(row)
    }
    async fn load_chat_context_usage(
        &self,
        chat_id: i64,
    ) -> Result<Option<ChatContextUsage>, ClientError> {
        if chat_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let row: Option<ChatContextUsage> = self
            .json("/api/app/chat/context-usage", json!({"chat_id":chat_id}))
            .await?;
        if row.as_ref().is_some_and(|r| r.chat_id != chat_id) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(row)
    }
    async fn save_chat_access(&self, chat_id: i64, scope: AccessScope) -> Result<(), ClientError> {
        if chat_id <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let request = ChatAccessChoice {
            chat_id,
            access_scope: scope,
        };
        self.json("/api/conversations/access", json!({"request": request}))
            .await
    }
    async fn save_chat_runtime(&self, selection: ChatRuntimeSelection) -> Result<(), ClientError> {
        self.json("/api/app/chat/runtime/save", json!({"selection":selection}))
            .await
    }
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ServiceConnection<T> {
    pub async fn list_agents(
        &self,
    ) -> Result<Vec<kanto_contracts::configuration::StoredAgent>, ClientError> {
        self.json("/api/app/agents", json!({})).await
    }
}

#[cfg(all(test, feature = "in-process-client"))]
mod transcript_tests {
    use super::*;
    use crate::in_process::{InProcessBody, InProcessConnection};
    use kanto_contracts::conversations::transcript::{ContentPage, ContentRequest};

    #[tokio::test]
    async fn chat_summary_stops_early_and_full_listing_restarts_on_conflict() {
        use kanto_contracts::conversations::browse::{ChatCursor, ChatPage, ChatPageRequest};
        use std::sync::{
            atomic::{AtomicUsize, Ordering},
            Arc,
        };

        let calls = Arc::new(AtomicUsize::new(0));
        let requests = calls.clone();
        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            assert_eq!(path, "/api/conversations/page");
            let request: ChatPageRequest = serde_json::from_value(body["request"].clone()).unwrap();
            let call = requests.fetch_add(1, Ordering::Relaxed);
            let first = request.after.is_none();
            assert_eq!(first, matches!(call, 0 | 1 | 3));
            let revision = if call < 3 { 4 } else { 5 };
            if let Some(cursor) = request.after {
                assert_eq!(cursor.id, 100);
                assert_eq!(cursor.revision, revision);
            }
            if call == 2 {
                return Box::pin(async { Err(ClientError::Conflict) });
            }
            let page = ChatPage {
                project_count: None,
                solo_threads: Vec::new(),
                chats: (if first { 1..=100 } else { 101..=101 })
                    .map(|id| StoredChatSummary {
                        started_by: None,
                        running_since: None,
                        queued: false,
                        unread: 0,
                        id,
                        title: format!("Chat {id}"),
                        updated_at: "today".into(),
                        order: Some(kanto_contracts::conversations::browse::ChatOrder {
                            bucket: 1,
                            position: id,
                        }),
                        seen_through: None,
                        last_message_id: None,
                        project_id: Some(id % 2 + 1),
                        bot_ids: Vec::new(),
                        limited: false,
                        resets_at: None,
                        stop: None,
                    })
                    .collect(),
                next: first.then(|| ChatCursor {
                    bucket: 1,
                    position: 100,
                    updated_at: "today".into(),
                    id: 100,
                    revision,
                }),
                revision,
            };
            let bytes = serde_json::to_vec(&page).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        assert_eq!(connection.chat_summary(7).await.unwrap().unwrap().id, 7);
        assert_eq!(calls.load(Ordering::Relaxed), 1);

        let (chats, revision) = connection.all_chats_with_revision().await.unwrap();
        assert_eq!(revision, 5);
        assert_eq!(chats.len(), 101);
        assert_eq!(chats.last().unwrap().id, 101);
        assert_eq!(calls.load(Ordering::Relaxed), 5);
    }

    #[tokio::test]
    async fn match_count_posts_the_group_and_query() {
        use kanto_contracts::conversations::browse::{ChatGroup, ChatMatchCount};
        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            assert_eq!(path, "/api/conversations/page/count");
            let request: ChatMatchCount = serde_json::from_value(body["request"].clone()).unwrap();
            assert_eq!(request.group, ChatGroup::Project(3));
            assert_eq!(request.query, "plan");
            Box::pin(async { Ok(InProcessBody::from_bytes(b"42".to_vec())) })
        });
        assert_eq!(
            connection
                .count_chat_matches(ChatGroup::Project(3), "plan".into())
                .await
                .unwrap(),
            42
        );
        assert_eq!(
            connection
                .count_chat_matches(ChatGroup::Project(0), String::new())
                .await,
            Err(ClientError::InvalidRequest)
        );
    }

    #[tokio::test]
    async fn placement_forwards_the_anchor_and_rejects_stale_or_mismatched_replies() {
        use kanto_contracts::conversations::browse::ChatPlacement;
        for (reply, expected) in [
            (Ok(5), Ok(5)),
            (Ok(4), Err(ClientError::InvalidResponse)),
            (Err(ClientError::Conflict), Err(ClientError::Conflict)),
        ] {
            let connection = InProcessConnection::from_dispatch(move |path, body, _| {
                assert_eq!(path, "/api/conversations/place");
                assert_eq!(
                    body["request"],
                    json!({"chat_id":7,"anchor_id":9,"after":true,"revision":4})
                );
                let reply = reply.clone();
                Box::pin(async move {
                    reply.map(|revision| {
                        InProcessBody::from_bytes(revision.to_string().into_bytes())
                    })
                })
            });
            assert_eq!(
                connection
                    .place_chat(ChatPlacement {
                        chat_id: 7,
                        anchor_id: 9,
                        after: true,
                        revision: 4,
                    })
                    .await,
                expected
            );
        }
    }

    #[tokio::test]
    async fn current_todos_are_read_without_loading_transcript_pages() {
        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            assert_eq!(path, "/api/conversations/todos");
            assert_eq!(body["chat_id"], 7);
            Box::pin(async {
                Ok(InProcessBody::from_bytes(
                    br#"[{"content":"Still pending","status":"pending"}]"#.to_vec(),
                ))
            })
        });
        let todos = connection.load_todos(7).await.unwrap();
        assert_eq!(todos.len(), 1);
        assert_eq!(todos[0].content, "Still pending");
    }

    #[tokio::test]
    async fn transcript_page_preserves_failed_run_id_and_retry_eligibility() {
        use kanto_contracts::conversations::transcript::{FailedRunNotice, TranscriptRequest};

        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            assert_eq!(path, "/api/conversations/transcript");
            assert_eq!(body["request"]["chat_id"], 7);
            let entry = |id, retry_allowed| {
                json!({
                    "message": {"id": id, "chat_id": 7, "role": "error", "content": "Failed."},
                    "content_chars": 7,
                    "presentation_deferred": false,
                    "failed_run": {"run_id": format!("run-{id}"), "retry_allowed": retry_allowed, "reason": "Failed."},
                })
            };
            let reply = json!({"entries": [entry(9, false), entry(11, true)]}).to_string();
            Box::pin(async move { Ok(InProcessBody::from_bytes(reply.into_bytes())) })
        });
        let page = connection
            .transcript_page(TranscriptRequest {
                chat_id: 7,
                before: None,
                through: 11,
                limit: 20,
            })
            .await
            .unwrap();
        assert_eq!(page.entries.len(), 2);
        for (entry, (id, retry_allowed)) in page
            .entries
            .iter()
            .zip([("run-9", false), ("run-11", true)])
        {
            assert_eq!(
                entry.failed_run,
                Some(FailedRunNotice {
                    run_id: id.into(),
                    retry_allowed,
                    reason: "Failed.".into(),
                })
            );
        }
    }

    #[tokio::test]
    async fn unsupported_transcript_row_keeps_its_pagination_boundary() {
        use kanto_contracts::conversations::transcript::TranscriptRequest;

        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            assert_eq!(path, "/api/conversations/transcript");
            let entry = |id, role| {
                json!({
                    "message": {"id": id, "chat_id": 7, "role": role, "content": "body"},
                    "content_chars": 4,
                    "presentation_deferred": false,
                })
            };
            let reply = match body["request"]["before"].as_i64() {
                None => {
                    let mut unknown = entry(9, "new_role");
                    unknown["presentation_deferred"] = json!(true);
                    unknown["tool_call_id"] = json!("tool");
                    unknown["failed_run"] =
                        json!({"run_id":"run-9","retry_allowed":true,"reason":"Failed."});
                    json!({"entries": [unknown, entry(11, "assistant")], "next_before": 9})
                }
                Some(9) => json!({"entries": [entry(8, "user")]}),
                other => panic!("unexpected cursor: {other:?}"),
            };
            Box::pin(async move { Ok(InProcessBody::from_bytes(reply.to_string().into_bytes())) })
        });
        let mut request = TranscriptRequest {
            chat_id: 7,
            before: None,
            through: 11,
            limit: 2,
        };
        let page = connection.transcript_page(request.clone()).await.unwrap();
        let [unknown, assistant] = page.entries.as_slice() else {
            panic!("expected a mixed page, got {page:?}");
        };
        assert_eq!((unknown.message.id, page.next_before), (9, Some(9)));
        assert_eq!(unknown.message.role, UNSUPPORTED_TRANSCRIPT_ROLE);
        assert_eq!(unknown.message.content, UNSUPPORTED_TRANSCRIPT_MESSAGE);
        assert!(unknown.failed_run.is_none() && unknown.tool_call_id.is_none());
        assert!(!unknown.presentation_deferred);
        assert_eq!(assistant.message.role, "assistant");
        assert_eq!(assistant.message.content, "body");

        request.before = page.next_before;
        let older = connection.transcript_page(request).await.unwrap();
        assert_eq!(older.entries.len(), 1);
        assert_eq!(older.entries[0].message.id, 8);
    }

    #[tokio::test]
    async fn typed_content_reads_reject_gaps_and_keep_the_exact_captured_target() {
        for (text, valid) in [("中文🙂é", true), ("中文🙂", false), ("", false)] {
            let text = text.to_owned();
            let connection = InProcessConnection::from_dispatch(move |path, body, streaming| {
                assert_eq!(path, "/api/conversations/content");
                assert!(!streaming);
                let request: ContentRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(
                    (request.chat_id, request.message_id, request.offset),
                    (7, 90, 4096)
                );
                let bytes = serde_json::to_vec(&ContentPage {
                    text: text.clone(),
                    total_chars: 4100,
                })
                .unwrap();
                Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
            });
            let result = connection
                .content_page(ContentRequest {
                    chat_id: 7,
                    message_id: 90,
                    offset: 4096,
                })
                .await;
            assert_eq!(result.is_ok(), valid);
            if !valid {
                assert_eq!(result, Err(ClientError::InvalidResponse));
            }
        }
    }
}
