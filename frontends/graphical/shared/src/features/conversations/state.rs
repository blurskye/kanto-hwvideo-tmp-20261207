//! Conversation view state: transcript rows, tool presentation, composer
//! draft/upload retention and the sidebar chat projection.
use kanto_contracts::{
    conversations::{sessions::StoredChatSummary, transcript::TranscriptMessage},
    runs::questions::{PendingQuestion, QuestionStatus},
};
use kanto_frontend_shared::conversations::questions::AnswerDraft;
pub(crate) use kanto_frontend_shared::conversations::run_projection::{
    ToolCall as ToolCallDisplay, ToolStatus,
};
use std::collections::BTreeMap;

// Durable terminal meaning is shared with the terminal frontend (R7); this
// module only stores the graph's last observed ending per chat.
pub(crate) use kanto_frontend_shared::conversations::ending::RunEnding;
pub(crate) use kanto_frontend_shared::conversations::stored_tool::{
    stored_tool_call, stored_tool_status,
};

#[derive(Clone, PartialEq)]
pub(crate) struct ChatState {
    pub(crate) history: crate::features::conversations::history::History,
    pub(crate) developer_revision: u64,
    pub(crate) goal: Option<kanto_contracts::conversations::ChatGoal>,
    pub(crate) goal_pending: Option<(usize, u64)>,
    pub(crate) input: String,
    pub(crate) queue: super::queue::Queue,
    pub(crate) draft_activity: crate::features::draft::Activity,
    pub(crate) question_drafts: BTreeMap<String, (PendingQuestion, AnswerDraft)>,
    pub(crate) messages: Vec<ChatMessage>,
    pub(crate) next_message_id: usize,
    /// The local reasoning row still receiving text, not its persistence state.
    pub(crate) streaming_thought: Option<usize>,
    pub(crate) selected_chat: usize,
    pub(crate) loading_chat: bool,
    /// The transcript request that opened or reopened this view.
    pub(crate) transcript_load: crate::features::draft::Edit,
    pub(crate) runtime_unread: bool,
    pub(crate) runtime_read_failed: bool,
    pub(crate) pending_run_chat_id: Option<i64>,
    /// Chat, exact run, and (elapsed on the machine, local monotonic sample time).
    pub(crate) activity_run: Option<(i64, String, Option<(u64, f64)>)>,
    pub(crate) active_run_plan: bool,
    pub(crate) last_run_ending: Option<(i64, RunEnding)>,
    /// Exact chat and run that delivered a retryable failure on the live stream.
    /// Used until the canonical transcript has the failure notice.
    pub(crate) live_failed_run: Option<(i64, String)>,
    pub(crate) pending_submission: Option<crate::features::draft::Edit>,
    pub(crate) conversation_pending: bool,
    pub(crate) submission_notice: Option<String>,
    pub(crate) run_activity: Option<String>,
    pub(crate) activity_retry: Option<(i64, super::transcript::run_notice::Retry)>,
    pub(crate) pinned_project_id: Option<usize>,
    pub(crate) attachments: Vec<kanto_contracts::attachments::StoredAttachment>,
    pub(crate) attachment_uploads: usize,
    pub(crate) attachment_epoch: u64,
    pub(crate) context_usage: Option<kanto_contracts::conversations::sessions::ChatContextUsage>,
    /// Composer behavior effective for this machine/device. Device overrides in
    /// `features::appearance` take precedence when present.
    pub(crate) composer_motion: bool,
    pub(crate) composer_stick_to_bottom: bool,
    /// How tool calls show (the saved choice, or a session cycle of it).
    pub(crate) tool_calls: kanto_contracts::device_preferences::ToolCallView,
    /// How a codemode script's calls show (the saved choice).
    pub(crate) codemode_calls: kanto_contracts::device_preferences::CodemodeCallView,
    /// Folded runs the user opened, by the id of their first message.
    pub(crate) opened_tool_runs: std::collections::BTreeSet<usize>,
    /// Calls the user opened or closed one by one, by message id and the toggle epoch they were set in.
    pub(crate) tool_overrides: std::collections::BTreeMap<usize, (u64, bool)>,
    pub(crate) tool_toggle_epoch: u64,
    /// How received thinking is shown (the saved choice, or a session toggle of it).
    pub(crate) thinking: kanto_contracts::device_preferences::ThinkingView,
    /// The worktree the next send works in (a path inside the project); None is the project folder.
    pub(crate) worktree: Option<String>,
    /// The chat and project that `worktree` was picked for.
    pub(crate) worktree_for: Option<(usize, Option<String>)>,
    pub(crate) worktree_edit: crate::features::draft::Edit,
    pub(crate) worktree_restore_pending: bool,
    /// A send failed because this (provider, model) is gone; the composer asks for another model.
    pub(crate) model_unavailable: Option<(String, String)>,
    /// The kept signed-out message whose Retry is on its way.
    pub(crate) unsent_retry: Option<i64>,
}

impl Default for ChatState {
    fn default() -> Self {
        Self {
            goal: None,
            goal_pending: None,
            input: String::new(),
            queue: Default::default(),
            draft_activity: Default::default(),
            question_drafts: BTreeMap::new(),
            history: Default::default(),
            developer_revision: 0,
            messages: Vec::new(),
            next_message_id: 1,
            streaming_thought: None,
            selected_chat: 0,
            loading_chat: false,
            transcript_load: Default::default(),
            runtime_unread: false,
            runtime_read_failed: false,
            pending_run_chat_id: None,
            activity_run: None,
            active_run_plan: false,
            last_run_ending: None,
            live_failed_run: None,
            pending_submission: None,
            conversation_pending: false,
            submission_notice: None,
            run_activity: None,
            activity_retry: None,
            pinned_project_id: None,
            attachments: Vec::new(),
            attachment_uploads: 0,
            attachment_epoch: 0,
            context_usage: None,
            composer_motion: true,
            composer_stick_to_bottom: false,
            tool_calls: Default::default(),
            codemode_calls: Default::default(),
            opened_tool_runs: Default::default(),
            tool_overrides: Default::default(),
            tool_toggle_epoch: 0,
            thinking: Default::default(),
            worktree: None,
            worktree_for: None,
            worktree_edit: Default::default(),
            worktree_restore_pending: false,
            model_unavailable: None,
            unsent_retry: None,
        }
    }
}

impl ChatState {
    pub(super) fn settle_question(&mut self, question: &PendingQuestion) {
        if question.status != QuestionStatus::Pending
            && question.chat_id == self.selected_chat as i64
            && self
                .question_drafts
                .get(&question.id)
                .is_some_and(|(definition, _)| definition.same_definition(question))
        {
            self.question_drafts.remove(&question.id);
        }
    }

    pub(super) fn settle_tool_question(&mut self, tool: Option<&ToolCallDisplay>) {
        if !self.question_drafts.is_empty() {
            if let Some(question) = tool
                .and_then(kanto_frontend_shared::presentation::tool_views::presentation)
                .and_then(|presentation| presentation.question)
            {
                self.settle_question(&question);
            }
        }
    }

    pub(crate) fn clear_attachments(&mut self) {
        self.attachments.clear();
        self.attachment_uploads = 0;
        self.attachment_epoch = self.attachment_epoch.wrapping_add(1);
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct ChatMessage {
    pub(crate) attachments: Vec<kanto_contracts::attachments::StoredAttachment>,
    pub(crate) id: usize,
    pub(crate) role: MessageRole,
    pub(crate) content: String,
    pub(crate) plan_request: bool,
    pub(crate) tool: Option<ToolCallDisplay>,
    pub(crate) persisted: bool,
    /// A reminder line's prompt names, in stack order; empty otherwise.
    pub(crate) reminder_names: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum MessageRole {
    Compaction,
    Assistant,
    /// A failed run's saved note. Shown as an error, never as a reply.
    Error,
    /// A prompt reminder this turn sent (Settings › Prompts, every N turns).
    /// Shown as a quiet line under your message; it holds no model input.
    Reminder,
    Stopped,
    Unsupported,
    Thinking,
    Tool,
    User,
}

#[derive(Clone, PartialEq)]
pub(crate) struct SidebarChat {
    pub(crate) id: usize,
    pub(crate) title: String,
    pub(crate) project_id: Option<usize>,
}

pub(crate) fn sidebar_chat_from_store(chat: StoredChatSummary) -> SidebarChat {
    SidebarChat {
        id: chat.id as usize,
        title: chat.title,
        project_id: chat.project_id.map(|id| id as usize),
    }
}

pub(crate) fn chat_message_from_store(
    message: TranscriptMessage,
    tool_call_id: Option<String>,
) -> ChatMessage {
    let plan_request =
        message.role == "user" && message.tool_title.as_deref() == Some("Plan request");
    let role = match message.role.as_str() {
        "user" => MessageRole::User,
        "thinking" => MessageRole::Thinking,
        "tool" => MessageRole::Tool,
        "compaction" => MessageRole::Compaction,
        "error" if message.content.trim() == "Run cancelled." => MessageRole::Stopped,
        "error" => MessageRole::Error,
        "assistant" => MessageRole::Assistant,
        kanto_contracts::conversations::transcript::PROMPT_REMINDER_ROLE => MessageRole::Reminder,
        _ => MessageRole::Unsupported,
    };
    let compaction_label = (role == MessageRole::Compaction).then(|| {
        message
            .tool_title
            .clone()
            .unwrap_or_else(|| "Compaction".into())
    });
    let tool = (role == MessageRole::Tool).then(|| stored_tool_call(&message, tool_call_id));

    ChatMessage {
        attachments: message.attachments,
        id: message.id as usize,
        role,
        content: if role == MessageRole::Unsupported {
            kanto_client::conversations::UNSUPPORTED_TRANSCRIPT_MESSAGE.into()
        } else {
            compaction_label.unwrap_or(message.content)
        },
        plan_request,
        tool,
        persisted: true,
        reminder_names: if role == MessageRole::Reminder {
            message.reminder_prompt_names
        } else {
            Vec::new()
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clearing_attachments_invalidates_in_flight_uploads() {
        let mut chat = ChatState::default();
        chat.attachments
            .push(kanto_contracts::attachments::StoredAttachment {
                id: "att-1".into(),
                name: "notes.txt".into(),
                content_type: "text/plain".into(),
                size: 12,
            });
        chat.attachment_uploads = 2;

        chat.clear_attachments();

        assert!(chat.attachments.is_empty());
        assert_eq!(chat.attachment_uploads, 0);
        assert_eq!(chat.attachment_epoch, 1);
    }

    #[test]
    fn stored_tools_require_explicit_settlement_and_preserve_exact_output() {
        let output = "未知🙂\r\n\tTAIL\n";
        for (success, expected) in [
            (None, ToolStatus::Unknown),
            (Some(true), ToolStatus::Succeeded),
            (Some(false), ToolStatus::Failed),
        ] {
            for name in ["file_read", "command_run"] {
                let message: TranscriptMessage = serde_json::from_value(serde_json::json!({
                    "id": 7, "chat_id": 3, "role": "tool", "content": output,
                    "tool_name": name, "tool_success": success
                }))
                .unwrap();
                let projected = chat_message_from_store(message, None);
                assert_eq!(projected.content, output);
                let tool = projected.tool.unwrap();
                assert_eq!(tool.status, expected);
                assert_eq!(tool.details, output);
            }
        }
    }

    #[test]
    fn a_prompt_reminder_row_is_a_reminder_line_not_an_unknown_row() {
        let message: TranscriptMessage = serde_json::from_value(serde_json::json!({
            "id": 9, "chat_id": 3, "role": "prompt_reminder", "content": "Prompt reminder"
        }))
        .unwrap();
        let projected = chat_message_from_store(message, None);
        assert_eq!(projected.role, MessageRole::Reminder);
        assert_eq!(projected.content, "Prompt reminder");
    }

    #[test]
    fn sidebar_chat_projection_keeps_store_identity_and_project() {
        let chat = sidebar_chat_from_store(StoredChatSummary {
            started_by: None,
            running_since: None,
            queued: false,
            unread: 0,
            order: None,
            id: 7,
            title: "Thread seven".into(),
            updated_at: "2026-01-01T00:00:00Z".into(),
            seen_through: None,
            last_message_id: None,
            project_id: Some(3),
            bot_ids: Vec::new(),
            limited: false,
            resets_at: None,
            stop: None,
        });
        assert_eq!(chat.id, 7);
        assert_eq!(chat.title, "Thread seven");
        assert_eq!(chat.project_id, Some(3));
    }
}
