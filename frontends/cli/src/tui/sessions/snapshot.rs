//! Real read-only chat opening. No backend chat creation and no fake history.
use super::super::events::RequestOwner;
use crate::connection::Session;
use kanto_client::{connection::ClientError, conversations::ConversationConnection};
use kanto_contracts::{
    conversations::{
        sessions::ChatRuntimeSelection,
        transcript::{TranscriptPage, TranscriptRequest, PAGE_SIZE},
    },
    runs::ActiveAgentRun,
};

pub(crate) struct ChatSnapshot {
    pub(crate) owner: RequestOwner,
    pub(crate) runtime: Option<ChatRuntimeSelection>,
    pub(crate) active: Option<ActiveAgentRun>,
    pub(crate) todos: Vec<kanto_contracts::todos::Todo>,
    /// Includes the actual chat project. There is no chat_project client method
    /// in this source; do not substitute selected_project() or invocation cwd.
    pub(crate) history: TranscriptPage,
}
pub(crate) struct ValidatedChatSnapshot(ChatSnapshot);

impl ValidatedChatSnapshot {
    pub(crate) fn snapshot(&self) -> &ChatSnapshot {
        &self.0
    }
}

impl ChatSnapshot {
    #[cfg(test)]
    pub(crate) fn new(
        owner: RequestOwner,
        runtime: Option<ChatRuntimeSelection>,
        active: Option<ActiveAgentRun>,
        todos: Vec<kanto_contracts::todos::Todo>,
        history: TranscriptPage,
    ) -> Result<ValidatedChatSnapshot, ClientError> {
        Self {
            owner,
            runtime,
            active,
            todos,
            history,
        }
        .validate()
    }

    pub(super) fn owner(&self) -> &RequestOwner {
        &self.owner
    }

    pub(super) fn runtime(&self) -> Option<&ChatRuntimeSelection> {
        self.runtime.as_ref()
    }

    pub(crate) fn active(&self) -> Option<&ActiveAgentRun> {
        self.active.as_ref()
    }

    pub(crate) fn todos(&self) -> &[kanto_contracts::todos::Todo] {
        &self.todos
    }

    pub(crate) fn history(&self) -> &TranscriptPage {
        &self.history
    }

    pub(crate) fn validate(self) -> Result<ValidatedChatSnapshot, ClientError> {
        if self.valid() {
            Ok(ValidatedChatSnapshot(self))
        } else {
            Err(ClientError::InvalidResponse)
        }
    }

    fn valid(&self) -> bool {
        let chat = self.owner.source_chat;
        chat > 0
            && self.runtime.as_ref().is_none_or(|row| row.chat_id == chat)
            && self.active.as_ref().is_none_or(|run| {
                run.chat_id == chat
                    && !run.run_id.is_empty()
                    && run.status.is_active()
                    && run.snapshot_sequence >= 0
                    && run.transcript_message_id >= 0
                    && run.replay_after >= 0
                    && run.replay_after <= run.snapshot_sequence
            })
            && valid_transcript_page(
                &TranscriptRequest {
                    chat_id: chat,
                    before: None,
                    through: self
                        .active
                        .as_ref()
                        .map_or(i64::MAX, |run| run.transcript_message_id),
                    limit: PAGE_SIZE,
                },
                &self.history,
            )
    }
}

/// Validate a page against its captured keyset request BEFORE changing any row.
/// Missing older pages/content remain explicit; never infer completion from text.
pub(crate) fn valid_transcript_page(request: &TranscriptRequest, page: &TranscriptPage) -> bool {
    request.valid()
        && page.entries.len() <= usize::from(request.limit)
        && page.entries.iter().all(|entry| {
            let message = &entry.message;
            let chars = message.content.chars().count() as u64;
            message.chat_id == request.chat_id
                && message.id > 0
                && message.id <= request.through
                && request.before.is_none_or(|before| message.id < before)
                && message.role != "provider_context"
                && chars <= entry.content_chars
                && chars
                    == entry.content_chars.min(u64::from(
                        kanto_contracts::conversations::transcript::CONTENT_CHARS,
                    ))
        })
        && page
            .entries
            .windows(2)
            .all(|rows| rows[0].message.id < rows[1].message.id)
        && page.next_before.is_none_or(|cursor| {
            page.entries.len() == usize::from(request.limit)
                && page
                    .entries
                    .first()
                    .is_some_and(|entry| entry.message.id == cursor)
        })
        && page.project.as_ref().is_none_or(|project| {
            project.record.as_ref().is_none_or(|record| record.id > 0)
                && project.directory.as_ref().is_none_or(|directory| {
                    !directory.id.is_empty()
                        && directory.record_id == project.record.as_ref().map(|record| record.id)
                })
        })
}

/// Capture RequestOwner before spawn. install_snapshot must check this against
/// the retained owner's current actual epoch; comparing a capture with itself
/// here cannot establish that navigation/re-authentication has not occurred.
pub(crate) async fn load_chat_snapshot(
    owner: RequestOwner,
) -> Result<ValidatedChatSnapshot, ClientError> {
    if owner.source_chat <= 0 {
        return Err(ClientError::InvalidRequest);
    }
    let session: &Session = &owner.session;
    let runtime = session
        .connection()
        .load_chat_runtime(owner.source_chat)
        .await?;
    let active = session
        .active_run(owner.source_chat)
        .await
        .into_current(session)?;
    let through = active
        .as_ref()
        .map_or(i64::MAX, |run| run.transcript_message_id);
    let history = session
        .connection()
        .transcript_page(TranscriptRequest {
            chat_id: owner.source_chat,
            before: None,
            through,
            limit: PAGE_SIZE,
        })
        .await?;
    let todos = session.connection().load_todos(owner.source_chat).await?;
    ChatSnapshot {
        owner,
        runtime,
        active,
        todos,
        history,
    }
    .validate()
}
