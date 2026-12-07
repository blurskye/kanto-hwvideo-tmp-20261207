//! Continuous canonical text: bounded reads append, never replace the visible prefix.
use super::*;
use crate::features::conversations::state::MessageRole;
use crate::platform::clipboard::Clipboard;

// Clipboard/platform bridges require one string. Fail explicitly rather than copy
// a prefix for bodies above this allocation bound. Reading uses separate chunks.
const COPY_MAX_BYTES: usize = 4 * 1024 * 1024;
const COPY_FAILURE: &str = "Couldn't copy the message.";

fn valid_chunk(page: &ContentPage, offset: u64, total: u64) -> bool {
    page.total_chars == total
        && offset <= total
        && page.text.chars().count() as u64 == (total - offset).min(u64::from(CONTENT_CHARS))
}

pub(super) fn append_content(
    state: &mut AppState,
    id: usize,
    offset: u32,
    total: u64,
    page: ContentPage,
) -> bool {
    if !valid_chunk(&page, u64::from(offset), total)
        || state.chat.history.chat != state.chat.selected_chat as i64
        || state
            .chat
            .history
            .entries
            .get(&id)
            .is_none_or(|metadata| metadata.0 != total)
        || state
            .chat
            .history
            .content_offsets
            .get(&id)
            .is_some_and(|offset| *offset != 0)
    {
        return false;
    }
    let Some(message) = state.chat.messages.iter_mut().find(|m| {
        m.persisted
            && m.id == id
            && matches!(
                m.role,
                MessageRole::Assistant | MessageRole::Thinking | MessageRole::User
            )
    }) else {
        return false;
    };
    if message.content.chars().count() as u64 != u64::from(offset) {
        return false;
    }
    message.content.push_str(&page.text);
    true
}

#[component]
pub(crate) fn ContinueMessage(
    app: Signal<AppState>,
    message_id: usize,
    total: u64,
    loaded: u64,
    epoch: u64,
) -> Element {
    let mut visible = use_signal(|| false);
    let mut pending = use_signal(|| false);
    let mut stopped = use_signal(|| None);
    let root_epoch = transcript_root_epoch();
    use_effect(use_reactive!(|(
        message_id,
        total,
        loaded,
        epoch,
        root_epoch,
    )| {
        let _ = root_epoch;
        let request = (message_id, total, loaded, epoch);
        if !visible() || pending() || stopped() == Some(request) || loaded >= total {
            return;
        }
        let source = run_view::capture(app);
        let current = move |source: &run_view::Source| {
            source.transcript_current() && app.peek().chat.history.epoch == epoch
        };
        if !current(&source) {
            return;
        }
        let Ok(offset) = u32::try_from(loaded) else {
            stopped.set(Some(request));
            return;
        };
        pending.set(true);
        spawn(async move {
            let result = quiet_read(
                || current(&source),
                || async {
                    source
                        .transcript_endpoint()?
                        .content_page(ContentRequest {
                            chat_id: source.chat_id,
                            message_id: message_id as i64,
                            offset,
                        })
                        .await
                },
            )
            .await;
            if current(&source) {
                let mut app = source.app;
                let appended = result.is_ok_and(|page| {
                    app.with_mut(|state| append_content(state, message_id, offset, total, page))
                });
                if appended {
                    // Give intersection/layout notifications ownership of the new end.
                    crate::platform::frame::next().await;
                } else {
                    stopped.set(Some(request));
                }
            }
            pending.set(false);
        });
    }));
    rsx! {
        if loaded < total {
            if stopped() == Some((message_id, total, loaded, epoch)) {
                Button { class: "kanto-button", onclick: move |_| stopped.set(None), "Retry loading text" }
            } else {
                Div { key: "end-{loaded}", class: "message-continuation", aria_label: "Message continuation",
                    onvisible: move |event: VisibleEvent| visible.set(event.is_intersecting().unwrap_or(false)),
                }
            }
        }
    }
}

/// Build from the canonical ID, not any streamed row/prefix/length heuristic.
pub(crate) async fn whole_content(
    source: &run_view::Source,
    id: usize,
    total: u64,
    epoch: u64,
) -> Result<String, ClientError> {
    if total > COPY_MAX_BYTES as u64 {
        return Err(ClientError::ResponseTooLarge);
    }
    let mut text = String::new();
    let mut offset = 0_u64;
    while offset < total {
        if !source.transcript_current() || source.app.peek().chat.history.epoch != epoch {
            return Err(ClientError::StaleContext);
        }
        let page = source
            .transcript_endpoint()?
            .content_page(ContentRequest {
                chat_id: source.chat_id,
                message_id: id as i64,
                offset: offset as u32,
            })
            .await?;
        if !valid_chunk(&page, offset, total) {
            return Err(ClientError::InvalidResponse);
        }
        offset += page.text.chars().count() as u64;
        if text.len().saturating_add(page.text.len()) > COPY_MAX_BYTES {
            return Err(ClientError::ResponseTooLarge);
        }
        text.push_str(&page.text);
    }
    Ok(text)
}

pub(crate) async fn copy_message(
    source: &run_view::Source,
    message_id: usize,
    content: String,
    metadata: Option<(u64, bool)>,
    epoch: u64,
    offset: u32,
    clipboard: &Clipboard,
) -> Result<(), String> {
    let text = if let Some((total, _)) =
        metadata.filter(|(total, _)| offset != 0 || content.chars().count() as u64 != *total)
    {
        whole_content(source, message_id, total, epoch)
            .await
            .map_err(|error| match error {
                ClientError::ResponseTooLarge => "This message is over 4 MiB, too large to copy.",
                ClientError::StaleContext => "Conversation changed. Nothing was copied.",
                ClientError::InvalidResponse => "This message changed. Nothing was copied.",
                _ => COPY_FAILURE,
            })?
    } else if content.len() > COPY_MAX_BYTES {
        return Err("This message is over 4 MiB, too large to copy.".into());
    } else {
        content
    };
    if !source.transcript_current() || source.app.peek().chat.history.epoch != epoch {
        return Err("Conversation changed. Nothing was copied.".into());
    }
    clipboard
        .write(text)
        .await
        .map_err(|_| COPY_FAILURE.to_owned())
}

#[component]
pub(crate) fn MessageCopy(
    mut app: Signal<AppState>,
    message_id: usize,
    content: String,
    metadata: Option<(u64, bool)>,
    epoch: u64,
    offset: u32,
    label: &'static str,
) -> Element {
    let clipboard = use_context::<Clipboard>();
    let mut pending = use_signal(|| false);
    let mut copied = use_signal(|| false);
    let mut generation = use_signal(|| 0_u64);
    rsx! {
        Button { class: "transcript-copy", disabled: pending(), aria_label: if copied() { "Copied" } else { label }, title: label,
            onclick: move |_| {
                if pending() { return; }
                let source = run_view::capture(app);
                let content = content.clone();
                let clipboard = clipboard.clone();
                generation += 1;
                let request = *generation.peek();
                pending.set(true); copied.set(false);
                crate::features::notice::withdraw(app, COPY_FAILURE);
                spawn(async move {
                    let result = copy_message(&source, message_id, content, metadata, epoch, offset, &clipboard).await;
                    if !source.transcript_current() || source.app.peek().chat.history.epoch != epoch {
                        if let Ok(mut value) = pending.try_write() { *value = false; }
                        return;
                    }
                    match result {
                        Ok(()) => copied.set(true),
                        Err(failure) => {
                            crate::features::notice::show(app, failure);
                        },
                    }
                    pending.set(false);
                    if copied() {
                        futures_timer::Delay::new(std::time::Duration::from_millis(1600)).await;
                        if *generation.peek() == request { copied.set(false); }
                    }
                });
            },
            svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, view_box: "0 0 24 24",
                if copied() { path { d: "m5 12 4 4L19 6" } }
                else { rect { x: "8", y: "8", width: "11", height: "11", rx: "2" } path { d: "M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" } }
            }
        }
    }
}

/// Terminal refreshes must not replace a received full answer with a preview.
/// Read the canonical rows completely before that swap. The old transcript stays
/// mounted on failure; this never binds a local ID to a canonical row.
pub(super) async fn hydrate_replacement(
    source: &run_view::Source,
    mut page: TranscriptPage,
    epoch: u64,
) -> Result<TranscriptPage, ClientError> {
    restore_question_cards(source, &mut page).await?;
    for entry in &mut page.entries {
        if matches!(
            entry.message.role.as_str(),
            "assistant" | "thinking" | "user"
        ) && entry.message.content.chars().count() as u64 != entry.content_chars
        {
            entry.message.content = whole_content(
                source,
                entry.message.id as usize,
                entry.content_chars,
                epoch,
            )
            .await?;
        }
    }
    if !source.transcript_current() {
        return Err(ClientError::StaleContext);
    }
    Ok(page)
}

pub(super) async fn restore_question_cards(
    source: &run_view::Source,
    page: &mut TranscriptPage,
) -> Result<(), ClientError> {
    for entry in &mut page.entries {
        if entry.presentation_deferred
            && matches!(
                entry.message.tool_name.as_deref(),
                Some("show" | "ask_user")
            )
        {
            entry.message.tool_presentation_json = source
                .transcript_endpoint()?
                .tool_presentation(source.chat_id, entry.message.id)
                .await?;
            entry.presentation_deferred = entry.message.tool_presentation_json.is_none();
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn continuation_retries_without_losing_the_loaded_prefix() {
        let mut state = AppState::default();
        state.chat.selected_chat = 7;
        state.chat.history.chat = 7;
        state.chat.history.entries.insert(4, (5, false));
        state
            .chat
            .messages
            .push(crate::features::conversations::state::ChatMessage {
                id: 4,
                role: MessageRole::Assistant,
                content: "中文🙂".into(),
                persisted: true,
                plan_request: false,
                attachments: vec![],
                tool: None,
                reminder_names: Vec::new(),
            });
        let mut calls = 0;
        let page = quiet_read(
            || true,
            || {
                calls += 1;
                assert_eq!(state.chat.messages[0].content, "中文🙂");
                std::future::ready(if calls == 1 {
                    Err(ClientError::Offline)
                } else {
                    Ok(ContentPage {
                        text: "é尾".into(),
                        total_chars: 5,
                    })
                })
            },
        )
        .await
        .unwrap();
        assert_eq!(calls, 2);
        assert!(append_content(&mut state, 4, 3, 5, page));
        assert_eq!(state.chat.messages[0].content, "中文🙂é尾");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn copy_read_and_clipboard_failures_are_safe_and_whole_text_still_loads() {
        fn fixture() -> Element {
            use futures_util::FutureExt;
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            let mut app = use_signal(AppState::default);
            use_hook(move || {
                app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "alice".into(),
                    session_id: "b".repeat(64),
                });
                app.write().chat.selected_chat = 7;
                let mut source = run_view::capture(app);
                assert_eq!(
                    whole_content(&source, 4, 5, 0).now_or_never().unwrap(),
                    Err(ClientError::Unauthorized)
                );
                source.connection.endpoint = Ok(
                    kanto_client::in_process::InProcessConnection::from_dispatch(|_, body, _| {
                        let offset = body["request"]["offset"].as_u64().unwrap() as usize;
                        let text: String = "界"
                            .repeat(4100)
                            .chars()
                            .skip(offset)
                            .take(CONTENT_CHARS as usize)
                            .collect();
                        Box::pin(async move {
                            Ok(kanto_client::in_process::InProcessBody::from_bytes(
                                serde_json::to_vec(&ContentPage {
                                    text,
                                    total_chars: 4100,
                                })
                                .unwrap(),
                            ))
                        })
                    }),
                );
                assert_eq!(
                    whole_content(&source, 4, 4100, 0)
                        .now_or_never()
                        .unwrap()
                        .unwrap(),
                    "界".repeat(4100)
                );
                assert_eq!(
                    copy_message(
                        &source,
                        4,
                        "complete".into(),
                        None,
                        0,
                        0,
                        &Clipboard::default()
                    )
                    .now_or_never()
                    .unwrap(),
                    Err(COPY_FAILURE.into())
                );
            });
            rsx! {}
        }
        VirtualDom::new(fixture).rebuild_in_place();
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn missing_optional_preview_keeps_tool_text() {
        fn fixture() -> Element {
            use futures_util::FutureExt;
            let relay = crate::features::authority_retirement::provide();
            crate::features::authority_retirement::provide_root_authority(&relay.capture());
            let mut app = use_signal(AppState::default);
            use_hook(move || {
                app.write().auth.binding = Some(kanto_contracts::identity::SessionBinding {
                    runtime_id: "a".repeat(32),
                    principal_id: "alice".into(),
                    session_id: "b".repeat(64),
                });
                app.write().chat.selected_chat = 7;
                let mut source = run_view::capture(app);
                source.connection.endpoint = Ok(
                    kanto_client::in_process::InProcessConnection::from_dispatch(|_, _, _| {
                        Box::pin(async {
                            Ok(kanto_client::in_process::InProcessBody::from_bytes(
                                b"null".to_vec(),
                            ))
                        })
                    }),
                );
                let page = serde_json::from_value(serde_json::json!({
                    "project": null, "next_before": null, "entries": [{
                        "message": {"id": 4, "chat_id": 7, "role": "tool", "content": "text", "tool_name": "show"},
                        "content_chars": 4, "tool_call_id": null, "presentation_deferred": true
                    }]
                })).unwrap();
                let page = hydrate_replacement(&source, page, 0)
                    .now_or_never()
                    .unwrap()
                    .unwrap();
                assert_eq!(page.entries[0].message.content, "text");
                assert!(page.entries[0].message.tool_presentation_json.is_none());
                assert!(app.peek().ui.notice.text().is_none());
            });
            rsx! {}
        }
        VirtualDom::new(fixture).rebuild_in_place();
    }

    #[test]
    fn plan_decoration_does_not_change_canonical_paging_offsets() {
        for total in [4097usize, 4100, 9000] {
            let prompt = format!(
                "{}甲乙丙丁戊己{}",
                "界".repeat(4096),
                "尾".repeat(total.saturating_sub(4102))
            );
            let prompt: String = prompt.chars().take(total).collect();
            let total = prompt.chars().count() as u64;
            let stored = serde_json::from_value(serde_json::json!({
                "id": 4, "chat_id": 7, "role": "user", "tool_title": "Plan request",
                "content": prompt.chars().take(4096).collect::<String>()
            }))
            .unwrap();
            let message =
                crate::features::conversations::state::chat_message_from_store(stored, None);
            assert!(message.plan_request);
            let mut state = AppState::default();
            state.chat.selected_chat = 7;
            state.chat.history.chat = 7;
            state.chat.history.entries.insert(4, (total, false));
            state.chat.messages.push(message);
            let mut offset = 4096usize;
            while offset < total as usize {
                let text: String = prompt
                    .chars()
                    .skip(offset)
                    .take(CONTENT_CHARS as usize)
                    .collect();
                let next = offset + text.chars().count();
                assert!(append_content(
                    &mut state,
                    4,
                    offset as u32,
                    total,
                    ContentPage {
                        text,
                        total_chars: total
                    }
                ));
                offset = next;
            }
            assert_eq!(state.chat.messages[0].content, prompt);
        }
    }

    #[test]
    fn unicode_chunks_append_without_replacing_the_prefix_or_accepting_gaps() {
        let mut state = AppState::default();
        state.chat.selected_chat = 7;
        state.chat.history.chat = 7;
        state.chat.history.entries.insert(4, (5, false));
        state
            .chat
            .messages
            .push(crate::features::conversations::state::ChatMessage {
                plan_request: false,
                attachments: Vec::new(),
                id: 4,
                role: MessageRole::Assistant,
                content: "中文🙂".into(),
                tool: None,
                persisted: true,
                reminder_names: Vec::new(),
            });
        assert!(!append_content(
            &mut state,
            4,
            2,
            5,
            ContentPage {
                text: "é尾".into(),
                total_chars: 5
            }
        ));
        assert!(!append_content(
            &mut state,
            4,
            3,
            5,
            ContentPage {
                text: "é".into(),
                total_chars: 5
            }
        ));
        assert!(!append_content(
            &mut state,
            4,
            3,
            5,
            ContentPage {
                text: "é尾".into(),
                total_chars: 6
            }
        ));
        assert!(append_content(
            &mut state,
            4,
            3,
            5,
            ContentPage {
                text: "é尾".into(),
                total_chars: 5
            }
        ));
        assert_eq!(state.chat.messages[0].content, "中文🙂é尾");
        assert!(!append_content(
            &mut state,
            4,
            3,
            5,
            ContentPage {
                text: "é尾".into(),
                total_chars: 5
            }
        ));
    }
    #[test]
    fn a_noncanonical_live_row_never_accepts_a_canonical_range() {
        let mut state = AppState::default();
        state
            .chat
            .messages
            .push(crate::features::conversations::state::ChatMessage {
                plan_request: false,
                attachments: Vec::new(),
                id: 4,
                role: MessageRole::Assistant,
                // A settled received row can be `persisted` without a canonical ID
                // binding. Missing canonical metadata must still reject the range.
                content: "received".into(),
                tool: None,
                persisted: true,
                reminder_names: Vec::new(),
            });
        assert!(!append_content(
            &mut state,
            4,
            8,
            9,
            ContentPage {
                text: "!".into(),
                total_chars: 9
            }
        ));
    }
}
