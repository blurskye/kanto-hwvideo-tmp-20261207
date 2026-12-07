//! Synthetic producer for real-renderer acceptance; no daemon or provider.
use super::*;

pub(super) fn start(mut app: Signal<AppState>) {
    let id = {
        let mut state = app.write();
        if state.chat.pending_run_chat_id.is_some() {
            return;
        }
        let user_id = state.chat.next_message_id;
        let mut prompt = message(user_id, "Generate synthetic burst output.".into());
        prompt.role = MessageRole::User;
        state.chat.messages.push(prompt);
        let id = user_id + 1;
        state.chat.next_message_id += 2;
        state.chat.pending_run_chat_id = Some(state.chat.selected_chat as i64);
        let mut row = message(id, String::new());
        row.persisted = false;
        row.role = MessageRole::Assistant;
        state.chat.messages.push(row);
        id
    };
    spawn(async move {
        for index in 0..12 {
            let mut state = app.write();
            let Some(row) = state
                .chat
                .messages
                .iter_mut()
                .find(|row| row.id == id && !row.persisted)
            else {
                return;
            };
            row.content.push_str(&format!("\n\n**Burst {index}** — 漢字🙂 e\u{301}. Rust-owned streaming stays formatted, preserves the editor and yields to the reader.\n\n```rust\nlet burst = {index};\n```\n"));
            drop(state);
            futures_timer::Delay::new(std::time::Duration::from_millis(90)).await;
        }
        if app
            .peek()
            .chat
            .messages
            .last()
            .is_some_and(|last| last.id == id && !last.persisted)
        {
            finish(app);
        }
    });
}

pub(super) fn finish(mut app: Signal<AppState>) {
    let mut state = app.write();
    if let Some(last) = state.chat.messages.last_mut() {
        last.persisted = true;
    }
    state.chat.pending_run_chat_id = None;
}

/// Long multilingual reasoning with first/middle/final markers; the middle
/// marker intentionally sits beyond the first 4096-character preview.
fn reasoning_text() -> String {
    let mut body = String::from("THINK-FIRST ");
    body.push_str(&"思考🙂é ".repeat(1200));
    body.push_str("THINK-MIDDLE ");
    body.push_str(&"x".repeat(8000));
    body.push_str(" THINK-FINAL ");
    body.push_str(&"尾部🙂".repeat(2000));
    body
}

/// F13: stream a reasoning row through the real reveal/transcript components.
/// Leaves the row unpersisted with the run flag cleared once every chunk landed.
pub(super) fn start_thinking(mut app: Signal<AppState>) {
    let body = reasoning_text();
    let id = {
        let mut state = app.write();
        if state.chat.pending_run_chat_id.is_some() {
            return;
        }
        let id = state.chat.next_message_id;
        state.chat.next_message_id += 1;
        state.chat.messages.push(ChatMessage {
            plan_request: false,
            attachments: Vec::new(),
            id,
            role: MessageRole::Thinking,
            content: String::new(),
            tool: None,
            persisted: false,
            reminder_names: Vec::new(),
        });
        state.chat.pending_run_chat_id = Some(state.chat.selected_chat as i64);
        id
    };
    spawn(async move {
        let chunks = body.chars().collect::<Vec<_>>();
        for chunk in chunks.chunks(480) {
            let text: String = chunk.iter().collect();
            let mut state = app.write();
            let Some(row) = state
                .chat
                .messages
                .iter_mut()
                .find(|row| row.id == id && !row.persisted)
            else {
                return;
            };
            row.content.push_str(&text);
            drop(state);
            futures_timer::Delay::new(std::time::Duration::from_millis(40)).await;
        }
        let mut state = app.write();
        if state.chat.pending_run_chat_id == Some(state.chat.selected_chat as i64) {
            state.chat.pending_run_chat_id = None;
        }
    });
}

fn reasoning_entry(
    state: &AppState,
    id: usize,
    body: &str,
) -> kanto_contracts::conversations::transcript::TranscriptEntry {
    let preview: String = body
        .chars()
        .take(kanto_contracts::conversations::transcript::CONTENT_CHARS as usize)
        .collect();
    kanto_contracts::conversations::transcript::TranscriptEntry {
        signed_out: None,
        message: kanto_contracts::conversations::transcript::TranscriptMessage {
            created_at: None,
            reminder_prompt_names: Vec::new(),
            sender: None,
            steered: false,
            bot_id: None,
            attachments: Vec::new(),
            id: id as i64,
            chat_id: state.chat.selected_chat as i64,
            role: "thinking".into(),
            content: preview,
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            tool_presentation_json: None,
        },
        content_chars: body.chars().count() as u64,
        tool_call_id: None,
        presentation_deferred: false,
        usage_limit: None,
        failed_run: None,
    }
}

/// F14: the authoritative post-run transcript refresh. The client cannot
/// prove a canonical row id for the locally numbered stream, so the full
/// streamed text is not grafted onto the page row: the row shows the honest
/// 4096-character preview plus a content pager (fetching the tail needs the
/// real daemon; the static fixture connection only answers goal requests).
pub(super) fn settle_thinking(mut app: Signal<AppState>) {
    let Some((id, body)) = app.with_mut(|state| {
        let message = state
            .chat
            .messages
            .iter_mut()
            .find(|message| message.role == MessageRole::Thinking && !message.persisted)?;
        message.persisted = true;
        state.chat.pending_run_chat_id = None;
        Some((message.id, message.content.clone()))
    }) else {
        return;
    };
    app.with_mut(|state| {
        let entry = reasoning_entry(state, id, &body);
        crate::features::conversations::history::replace(
            state,
            kanto_contracts::conversations::transcript::TranscriptPage {
                started_by: None,
                bot_ids: Vec::new(),
                running_since: None,
                project: None,
                seen_through: None,
                entries: vec![entry],
                next_before: None,
            },
            id as i64,
        );
    });
}

/// F15: a fresh client load of the same durable reasoning: only the preview is
/// available and paging is required for the rest.
pub(super) fn reload_thinking(mut app: Signal<AppState>) {
    let Some(id) = app.with_mut(|state| {
        let message = state
            .chat
            .messages
            .iter_mut()
            .find(|message| message.role == MessageRole::Thinking)?;
        message.persisted = true;
        Some(message.id)
    }) else {
        return;
    };
    // A prior F14 refresh already replaced the row with the preview, so the
    // durable total must come from the fixture's synthetic body, not from the
    // slice currently mounted.
    let body = reasoning_text();
    app.with_mut(|state| {
        state.chat.messages.clear();
        let entry = reasoning_entry(state, id, &body);
        crate::features::conversations::history::replace(
            state,
            kanto_contracts::conversations::transcript::TranscriptPage {
                started_by: None,
                bot_ids: Vec::new(),
                running_since: None,
                project: None,
                seen_through: None,
                entries: vec![entry],
                next_before: None,
            },
            id as i64,
        );
    });
}

/// F16: collapse/reopen every reasoning row without losing the loaded range.
pub(super) fn toggle_reasoning(mut app: Signal<AppState>) {
    app.with_mut(|state| {
        use kanto_contracts::device_preferences::ThinkingView;
        state.chat.thinking = if state.chat.thinking == ThinkingView::Full {
            ThinkingView::Compressed
        } else {
            ThinkingView::Full
        };
    });
}
