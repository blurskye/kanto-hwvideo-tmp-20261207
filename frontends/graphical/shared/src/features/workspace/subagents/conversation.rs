//! A subagent conversation has its own reader; the main chat and its draft stay untouched.
use super::{Scope, Stamp, REVALIDATE_MS};
use crate::{
    features::{
        conversations::{
            history,
            state::{ChatMessage, MessageRole},
        },
        run_view,
    },
    models::AppState,
    platform::frame,
};
use dioxus::prelude::*;
use kanto_client::{
    connection::{ClientError, RunEvents, RunSubmissionConnection, RuntimeConnection},
    conversations::ConversationConnection,
};
use kanto_contracts::conversations::transcript::{
    ContentRequest, TranscriptEntry, TranscriptPage, TranscriptRequest, PAGE_SIZE,
};
use kanto_frontend_shared::conversations::{
    replay::{unsettled_replay, ReplayWindow},
    run_projection::{MessageRole as LiveRole, RunProjection},
};

struct SavedMessage {
    id: i64,
    call_id: Option<String>,
    total: u64,
    presentation_deferred: bool,
    message: ChatMessage,
    extra_content: String,
    expanded_presentation: Option<Option<String>>,
}

impl From<TranscriptEntry> for SavedMessage {
    fn from(entry: TranscriptEntry) -> Self {
        Self {
            id: entry.message.id,
            call_id: entry.tool_call_id.clone(),
            total: entry.content_chars,
            presentation_deferred: entry.presentation_deferred,
            message: history::project(entry),
            extra_content: String::new(),
            expanded_presentation: None,
        }
    }
}

impl SavedMessage {
    fn offset(&self) -> usize {
        self.message.content.chars().count() + self.extra_content.chars().count()
    }

    fn needs_presentation(&self) -> bool {
        self.presentation_deferred && self.expanded_presentation.is_none()
    }

    fn has_more(&self) -> bool {
        self.needs_presentation() || (self.offset() as u64) < self.total
    }

    fn displayed(&self) -> ChatMessage {
        let mut message = self.message.clone();
        message.content.push_str(&self.extra_content);
        if let Some(tool) = &mut message.tool {
            tool.details.push_str(&self.extra_content);
            if let Some(presentation) = &self.expanded_presentation {
                tool.presentation_json.clone_from(presentation);
            }
        }
        message
    }

    fn same_preview(&self, other: &Self) -> bool {
        self.id == other.id
            && self.total == other.total
            && self.call_id == other.call_id
            && self.presentation_deferred == other.presentation_deferred
            && self.message == other.message
    }
}

struct ConversationState {
    saved: Vec<SavedMessage>,
    before: Option<i64>,
    through: i64,
    live: RunProjection,
    error: Option<ClientError>,
    loaded: bool,
    stamp: Option<Stamp>,
}

impl ConversationState {
    fn new(chat: i64) -> Self {
        Self {
            saved: Vec::new(),
            before: None,
            through: i64::MAX,
            live: RunProjection::new(chat),
            error: None,
            loaded: false,
            stamp: None,
        }
    }

    fn refresh(&mut self, chat: i64, through: i64, page: TranscriptPage) {
        let first = page.entries.first().map(|entry| entry.message.id);
        let keep = if page.next_before.is_some() {
            self.saved
                .partition_point(|row| first.is_some_and(|id| row.id < id))
        } else {
            0
        };
        let previous = self.saved.split_off(keep);
        if keep == 0 {
            self.before = page.next_before;
        }
        let mut previous = previous.into_iter().peekable();
        for entry in page.entries {
            let row = SavedMessage::from(entry);
            while previous.peek().is_some_and(|old| old.id < row.id) {
                previous.next();
            }
            let row = if previous.peek().is_some_and(|old| old.same_preview(&row)) {
                previous.next().expect("matching saved row")
            } else {
                row
            };
            self.saved.push(row);
        }
        self.through = through;
        self.live = RunProjection::new(chat);
        self.error = None;
        self.loaded = true;
    }

    fn fail(&mut self, chat: i64, error: ClientError) {
        if matches!(error, ClientError::Unauthorized | ClientError::Forbidden) {
            self.saved.clear();
            self.live = RunProjection::new(chat);
            self.before = None;
        }
        self.error = Some(error);
    }

    fn messages(&self) -> Vec<(String, ChatMessage)> {
        let mut messages = self
            .saved
            .iter()
            .map(|row| (format!("saved-{}", row.id), row.displayed()))
            .collect::<Vec<_>>();
        for (index, row) in self.live.messages.iter().enumerate() {
            let existing = row.tool.as_ref().and_then(|tool| {
                self.saved
                    .iter()
                    .position(|saved| saved.call_id.as_deref() == Some(tool.id.as_str()))
            });
            let mut message = ChatMessage {
                id: index,
                role: match row.role {
                    LiveRole::Thinking => MessageRole::Thinking,
                    LiveRole::Assistant => MessageRole::Assistant,
                    LiveRole::Tool => MessageRole::Tool,
                },
                content: row.content.clone(),
                tool: row.tool.clone(),
                persisted: row.persisted,
                plan_request: false,
                attachments: Vec::new(),
                reminder_names: Vec::new(),
            };
            if let Some(at) = existing {
                let saved = &messages[at].1;
                message.id = saved.id;
                if let (Some(tool), Some(previous)) = (&mut message.tool, &saved.tool) {
                    if tool.target.is_none() {
                        tool.target = previous.target.clone();
                    }
                    if tool.presentation_json.is_none() {
                        tool.presentation_json = previous.presentation_json.clone();
                    }
                    if tool.arguments_json.is_empty() {
                        tool.arguments_json.clone_from(&previous.arguments_json);
                    }
                }
                messages[at].1 = message;
            } else {
                messages.push((format!("live-{index}"), message));
            }
        }
        messages
    }
}

async fn read_page(
    source: &run_view::Source,
    chat_id: i64,
    through: i64,
    before: Option<i64>,
) -> Result<TranscriptPage, ClientError> {
    source.revalidate().await?;
    let page = source
        .endpoint()?
        .transcript_page(TranscriptRequest {
            chat_id,
            through,
            before,
            limit: PAGE_SIZE,
        })
        .await?;
    source.revalidate().await?;
    Ok(page)
}

// If more than one page arrived during the run, bridge the gap before
// joining the new tail to the already-loaded history.
async fn read_tail(
    source: &run_view::Source,
    chat: i64,
    through: i64,
    state: Signal<ConversationState>,
) -> Result<TranscriptPage, ClientError> {
    let last = state.peek().saved.last().map(|row| row.id);
    let mut tail = read_page(source, chat, through, None).await?;
    let mut pages = Vec::new();
    if let Some(last) = last {
        while let Some(before) = tail.next_before.filter(|before| *before > last) {
            let earlier = read_page(source, chat, through, Some(before)).await?;
            pages.push(earlier.entries);
            tail.next_before = earlier.next_before;
        }
    }
    if !pages.is_empty() {
        tail.entries = pages
            .into_iter()
            .rev()
            .flatten()
            .chain(tail.entries)
            .collect();
    }
    Ok(tail)
}

#[derive(Clone, Copy, PartialEq)]
enum More {
    Earlier(i64),
    Message(i64),
}

#[component]
pub(super) fn Conversation(
    app: Signal<AppState>,
    scope: Scope,
    chat: i64,
    active: bool,
) -> Element {
    let identity = use_memo(move || Stamp::capture(&app.read()));
    let mut retry = use_signal(|| 0_u64);
    let mut idle = use_signal(|| None);
    let mut more = use_signal(|| None::<More>);
    let mut more_error = use_signal(|| false);
    let mut state = use_signal(move || ConversationState::new(chat));
    let live = crate::features::attention::use_live(app);
    let root_chat = scope.chat_id;
    let changes = use_memo(use_reactive!(|(chat, root_chat)| {
        (live.worker_revision(root_chat), live.chat_running(chat))
    }));
    use_effect(move || {
        let current = changes();
        if idle().is_some_and(|observed| observed != current) {
            idle.set(None);
            retry += 1;
        }
    });
    let reader_scope = scope.clone();
    let _reader = use_resource(use_reactive!(|(active, chat, reader_scope)| {
        let scope = reader_scope;
        let stamp = identity();
        let _ = retry();
        let source = run_view::capture(app);
        async move {
            if !active || chat <= 0 || !scope.current(&app.peek()) {
                return;
            }
            idle.set(None);
            if state.peek().stamp.as_ref() != Some(&stamp) {
                let mut fresh = ConversationState::new(chat);
                fresh.stamp = Some(stamp.clone());
                state.set(fresh);
            }
            let mut retries = 0;
            let mut settled = None::<String>;
            loop {
                let observed = *changes.peek();
                let result = async {
                    source.revalidate().await?;
                    let run = source
                        .endpoint()?
                        .active_run(chat)
                        .await?
                        .filter(|run| settled.as_ref() != Some(&run.run_id));
                    let through = run
                        .as_ref()
                        .map_or(i64::MAX, |run| run.transcript_message_id);
                    let page = read_tail(&source, chat, through, state).await?;
                    if !stamp.current(&app.peek()) {
                        return Err(ClientError::StaleContext);
                    }
                    state.write().refresh(chat, through, page);
                    let Some(run) = run else {
                        return Ok(None);
                    };
                    let mut stream = source
                        .endpoint()?
                        .subscribe_run(&run.run_id, run.replay_after)
                        .await?;
                    let mut replay = ReplayWindow::default();
                    let mut replaying = run.snapshot_sequence > run.replay_after;
                    let mut checked_at = frame::now();
                    while let Some(event) = stream.next().await? {
                        if !source.current() || !stamp.current(&app.peek()) {
                            return Err(ClientError::StaleContext);
                        }
                        if frame::now() - checked_at >= REVALIDATE_MS {
                            source.revalidate().await?;
                            checked_at = frame::now();
                            if !source.current() || !stamp.current(&app.peek()) {
                                return Err(ClientError::StaleContext);
                            }
                        }
                        if replaying {
                            let at = event.sequence;
                            replay
                                .push(event)
                                .map_err(|_| ClientError::ResponseTooLarge)?;
                            if at < run.snapshot_sequence {
                                continue;
                            }
                            let events = std::mem::take(&mut replay)
                                .into_frames()
                                .into_iter()
                                .map(|frame| frame.event)
                                .collect::<Vec<_>>();
                            let mut state = state.write();
                            for event in unsettled_replay(&events) {
                                state.live.apply(&event);
                            }
                            replaying = false;
                        } else {
                            state.write().live.apply(&event.event);
                        }
                        if state.peek().live.ending.is_some() {
                            return Ok(Some(run.run_id.clone()));
                        }
                    }
                    Err(ClientError::Offline)
                }
                .await;
                if !source.current() || !stamp.current(&app.peek()) {
                    return;
                }
                match result {
                    Err(error) => {
                        let transient = matches!(
                            error,
                            ClientError::Offline | ClientError::Rejected(500..=599)
                        );
                        state.write().fail(chat, error);
                        if transient && retries < 3 {
                            retries += 1;
                            futures_timer::Delay::new(std::time::Duration::from_secs(2)).await;
                            continue;
                        }
                    }
                    Ok(Some(run_id)) => {
                        // Settlement is durable. Refresh once, using the new
                        // active run's cutoff if this worker already continued.
                        settled = Some(run_id);
                        retries = 0;
                        continue;
                    }
                    Ok(None) if observed != *changes.peek() => {
                        retries = 0;
                        continue;
                    }
                    Ok(None) => {}
                }
                idle.set(Some(observed));
                return;
            }
        }
    }));
    let _pages = use_resource(use_reactive!(|(active, chat, scope)| {
        let action = more();
        let stamp = identity();
        let source = run_view::capture(app);
        async move {
            let Some(action) = action else {
                return;
            };
            if !active || !scope.current(&app.peek()) {
                more.set(None);
                return;
            }
            let result = async {
                match action {
                    More::Earlier(before) => {
                        let through = state.peek().through;
                        let page = read_page(&source, chat, through, Some(before)).await?;
                        if !stamp.current(&app.peek()) {
                            return Err(ClientError::StaleContext);
                        }
                        let mut state = state.write();
                        if state.before == Some(before) && state.through == through {
                            state.before = page.next_before;
                            state
                                .saved
                                .splice(0..0, page.entries.into_iter().map(SavedMessage::from));
                        }
                    }
                    More::Message(id) => {
                        let (offset, total, deferred) = {
                            let state = state.peek();
                            let Some(row) = state.saved.iter().find(|row| row.id == id) else {
                                return Ok(());
                            };
                            (row.offset(), row.total, row.needs_presentation())
                        };
                        source.revalidate().await?;
                        let endpoint = source.endpoint()?;
                        let content = if (offset as u64) < total {
                            let page = endpoint
                                .content_page(ContentRequest {
                                    chat_id: chat,
                                    message_id: id,
                                    offset: u32::try_from(offset)
                                        .map_err(|_| ClientError::ResponseTooLarge)?,
                                })
                                .await?;
                            if page.total_chars != total {
                                return Err(ClientError::InvalidResponse);
                            }
                            page.text
                        } else {
                            String::new()
                        };
                        let presentation = if deferred {
                            endpoint.tool_presentation(chat, id).await?
                        } else {
                            None
                        };
                        source.revalidate().await?;
                        if !stamp.current(&app.peek()) {
                            return Err(ClientError::StaleContext);
                        }
                        if let Some(row) = state.write().saved.iter_mut().find(|row| row.id == id) {
                            if row.total == total && row.offset() == offset {
                                row.extra_content.push_str(&content);
                                if deferred {
                                    row.expanded_presentation = Some(presentation);
                                }
                            }
                        }
                    }
                }
                Ok(())
            }
            .await;
            more.set(None);
            if source.current() && stamp.current(&app.peek()) {
                match result {
                    Err(error @ (ClientError::Unauthorized | ClientError::Forbidden)) => {
                        state.write().fail(chat, error);
                    }
                    result => more_error.set(result.is_err()),
                }
            }
        }
    }));
    let shown = state.read();
    let pending = more().is_some();
    let messages = shown.messages();
    rsx! {
        section { class: "kanto-subagent-conversation", aria_label: "Subagent conversation",
            if !shown.loaded && shown.error.is_none() { crate::components::shared::loading::Loading { label: "Loading conversation" } }
            if let Some(error) = &shown.error {
                p { class: "kanto-workspace-error", role: "alert", "Conversation unavailable: {error}" }
                button { r#type: "button", class: "kanto-workspace-text-button", onclick: move |_| retry += 1, "Reconnect conversation" }
            }
            if more_error() {
                p { class: "kanto-workspace-error", role: "alert", "Couldn't load more." }
            }
            if let Some(before) = shown.before {
                button { r#type: "button", class: "kanto-workspace-text-button", disabled: pending,
                    onclick: move |_| more.set(Some(More::Earlier(before))),
                    "Earlier messages"
                }
            }
            for (index, (key, message)) in messages.into_iter().enumerate() {
                div { key: "{key}",
                    ConversationMessage { message }
                    if let Some(row) = shown.saved.get(index).filter(|row| row.has_more()) {
                        {
                            let id = row.id;
                            rsx! {
                                button { r#type: "button", class: "kanto-workspace-text-button", disabled: pending,
                                    onclick: move |_| more.set(Some(More::Message(id))),
                                    "Read more"
                                }
                            }
                        }
                    }
                }
            }
            if let Some(error) = shown.live.error.as_deref().or(shown.live.terminal_message.as_deref()) {
                p { class: "kanto-workspace-error", "{error}" }
            }
            if shown.loaded && shown.error.is_none() && shown.saved.is_empty() && shown.live.messages.is_empty() {
                p { class: "kanto-workspace-meta", "No messages yet." }
            }
        }
    }
}

#[component]
fn ConversationMessage(message: ChatMessage) -> Element {
    use crate::features::conversations::transcript::Markdown;
    let role = match message.role {
        MessageRole::User => "user",
        MessageRole::Thinking => "thinking",
        MessageRole::Error => "error",
        MessageRole::Stopped => "stopped",
        MessageRole::Unsupported => "unsupported",
        MessageRole::Tool => "tool",
        MessageRole::Compaction => "compaction",
        MessageRole::Reminder => "reminder",
        MessageRole::Assistant => "assistant",
    };
    rsx! {
        article { class: "kanto-subagent-message", "data-role": role,
            match message.role {
                MessageRole::Thinking => rsx! {
                    details { summary { "Thought" }
                        Markdown { content: message.content, class: "kanto-subagent-prose" }
                    }
                },
                MessageRole::Tool => rsx! {
                    if let Some(tool) = message.tool {
                        details { class: "kanto-subagent-tool",
                            summary { "{tool.title}" }
                            crate::features::tool_message::ToolDetails { tool, epoch: 0 }
                        }
                    }
                },
                MessageRole::User => rsx! {
                    p { class: "kanto-subagent-request", "{message.content}" }
                },
                _ => rsx! { Markdown { content: message.content, class: "kanto-subagent-prose" } },
            }
            if !message.attachments.is_empty() {
                p { class: "kanto-workspace-meta", "Open the conversation to view its attachments." }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::runs::AgentEvent;

    #[test]
    fn live_answers_and_reasoning_keep_all_received_text() {
        let mut state = ConversationState::new(7);
        for _ in 0..2000 {
            state.live.apply(&AgentEvent::ThinkingDelta {
                text: "研究🙂".into(),
            });
        }
        state.live.apply(&AgentEvent::ThinkingCompleted);
        state.live.apply(&AgentEvent::AssistantDelta {
            text: "Answer".into(),
        });
        state.live.apply(&AgentEvent::AssistantMessageCompleted);
        let messages = state.messages();
        assert_eq!(messages[0].1.content, "研究🙂".repeat(2000));
        assert_eq!(messages[1].1.content, "Answer");
        assert_eq!(messages[0].1.role, MessageRole::Thinking);
        assert_eq!(messages[1].1.role, MessageRole::Assistant);
    }

    #[test]
    fn live_tool_result_updates_the_saved_call_without_duplicate_rows() {
        let page = serde_json::from_value(serde_json::json!({
            "entries": [{
                "message": {
                    "id": 5, "chat_id": 7, "role": "tool", "content": "before",
                    "tool_name": "file_read", "tool_title": "Read", "tool_success": null
                },
                "content_chars": 6, "tool_call_id": "call-1", "presentation_deferred": false
            }],
            "next_before": null
        }))
        .unwrap();
        let mut state = ConversationState::new(7);
        state.refresh(7, 5, page);
        state.live.apply(&AgentEvent::ToolResult {
            call_id: "call-1".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
            output: "完整\r\n\tTAIL".into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            duration_ms: Some(4),
        });
        let messages = state.messages();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].0, "saved-5");
        assert_eq!(messages[0].1.id, 5);
        assert_eq!(
            messages[0].1.tool.as_ref().unwrap().details,
            "完整\r\n\tTAIL"
        );
    }

    #[test]
    fn conversation_keeps_full_answers_reasoning_and_errors() {
        let mut dom = VirtualDom::new(|| {
            rsx! {
                for (id, role, content) in [
                    (1, MessageRole::User, "Check <source>".to_owned()),
                    (2, MessageRole::Thinking, format!("{}reasoning end", "long ".repeat(2000))),
                    (3, MessageRole::Assistant, format!("{}answer end", "text ".repeat(2000))),
                    (4, MessageRole::Error, "Exact failure".to_owned()),
                ] {
                    ConversationMessage { message: ChatMessage {
                        id, role, content, plan_request: false, tool: None, persisted: true, attachments: Vec::new(),
                        reminder_names: Vec::new(),
                    } }
                }
            }
        });
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        for text in [
            "Check &#60;source&#62;",
            "reasoning end",
            "answer end",
            "Exact failure",
            "data-role=\"error\"",
        ] {
            assert!(html.contains(text), "Missing {text}");
        }
        assert!(!html.contains("<source>"));
    }
}
