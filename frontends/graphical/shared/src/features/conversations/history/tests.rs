use super::*;
use crate::features::conversations::state::{ChatMessage, MessageRole};
use kanto_contracts::conversations::transcript::TranscriptMessage;

const PREVIEW: usize = CONTENT_CHARS as usize;

// Applicator fixtures below establish canonical projection/no-grafting. The
// production staging boundary is exercised separately at the end of this file.
fn replace(state: &mut AppState, page: TranscriptPage, through: i64) {
    super::apply_page(state, page, through);
}

#[test]
fn deferred_question_cards_stage_an_automatic_reload() {
    let mut state = selected_state();
    let mut entry = page_entry(10, "tool", "Answered", 8);
    entry.message.tool_name = Some("show".into());
    entry.presentation_deferred = true;
    super::replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![entry],
            next_before: None,
        },
        i64::MAX,
    );
    assert!(state.chat.history.replacement.is_some());
}

/// Multi-byte reasoning past two 4096-character chunks.
fn reasoning_body() -> String {
    let mut body = String::from("THINK-FIRST ");
    body.push_str(&"思考🙂é ".repeat(1200));
    body.push_str("THINK-MIDDLE ");
    body.push_str(&"x".repeat(3000));
    body.push_str(" THINK-FINAL ");
    body.push_str(&"尾部🙂".repeat(800));
    body
}

fn page_entry(id: i64, role: &str, content: &str, content_chars: u64) -> TranscriptEntry {
    TranscriptEntry {
        signed_out: None,
        message: TranscriptMessage {
            created_at: None,
            reminder_prompt_names: Vec::new(),
            sender: None,
            steered: false,
            bot_id: None,
            attachments: Vec::new(),
            id,
            chat_id: 7,
            role: role.into(),
            content: content.into(),
            tool_name: None,
            tool_title: None,
            tool_target: None,
            tool_success: None,
            tool_presentation_json: None,
        },
        content_chars,
        tool_call_id: None,
        presentation_deferred: false,
        usage_limit: None,
        failed_run: None,
    }
}

#[test]
fn saved_failed_turn_keeps_its_retry_permission() {
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    let mut entry = page_entry(42, "error", "Couldn't finish.", 16);
    entry.failed_run = Some(
        kanto_contracts::conversations::transcript::FailedRunNotice {
            run_id: "saved-run".into(),
            retry_allowed: true,
            reason: "Couldn't finish.".into(),
        },
    );
    let page = |entry| TranscriptPage {
        started_by: None,
        bot_ids: Vec::new(),
        running_since: None,
        project: None,
        seen_through: None,
        entries: vec![entry],
        next_before: None,
    };
    replace(&mut state, page(entry.clone()), 42);
    assert_eq!(
        super::super::transcript::retry::failed_run_id(&state),
        Some("saved-run")
    );
    entry.failed_run.as_mut().unwrap().retry_allowed = false;
    replace(&mut state, page(entry), 42);
    assert_eq!(super::super::transcript::retry::failed_run_id(&state), None);
}

/// Two distinct bodies that share their first `CONTENT_CHARS` scalars and
/// their total scalar count but differ in the tail. This is the shape that
/// made an id/prefix/length heuristic substitute one row's text for another's.
fn colliding_body(tail: &str) -> String {
    let mut body: String = "共享🙂é prefix "
        .repeat(600)
        .chars()
        .take(PREVIEW)
        .collect();
    body.push_str(tail);
    body
}

fn colliding_pair() -> (String, String) {
    (
        colliding_body(&"A".repeat(904)),
        colliding_body(&"B".repeat(904)),
    )
}

fn preview_of(body: &str) -> String {
    body.chars().take(PREVIEW).collect()
}

/// Mirror `run::push_message`: streamed rows take the client-local counter that
/// `history::replace` seeds from the last displayed snapshot row. Canonical
/// ids come from the shared database and can drift when another chat writes.
fn allocate_local(
    state: &mut AppState,
    role: MessageRole,
    content: String,
    persisted: bool,
) -> usize {
    let id = state.chat.next_message_id;
    state.chat.next_message_id += 1;
    state.chat.messages.push(ChatMessage {
        plan_request: false,
        attachments: Vec::new(),
        id,
        role,
        content,
        tool: None,
        persisted,
        reminder_names: Vec::new(),
    });
    id
}

/// A client that observed chat 7 through canonical row 39 with next_message_id
/// 40, exactly what the active-run snapshot leaves behind.
fn selected_state() -> AppState {
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![page_entry(39, "user", "prompt", 6)],
            next_before: None,
        },
        39,
    );
    state
}

fn row(state: &AppState, id: usize) -> &ChatMessage {
    state
        .chat
        .messages
        .iter()
        .find(|message| message.id == id)
        .unwrap_or_else(|| panic!("missing row {id}"))
}

#[test]
fn attachment_only_history_keeps_the_files_without_inventing_message_text() {
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    let mut sent = page_entry(40, "user", "", 0);
    sent.message
        .attachments
        .push(kanto_contracts::attachments::StoredAttachment {
            id: "photo".into(),
            name: "Photo.png".into(),
            content_type: "image/png".into(),
            size: 123,
        });
    let files = sent.message.attachments.clone();
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![sent],
            next_before: None,
        },
        40,
    );
    assert!(state.chat.messages[0].content.is_empty());
    assert_eq!(state.chat.messages[0].attachments, files);
    assert!(
        state.chat.attachments.is_empty(),
        "History must not repopulate the draft"
    );
}

#[test]
fn a_terminal_refresh_does_not_trust_a_matching_local_row_even_without_an_id_gap() {
    // The common case: the streamed row and the durable row share an id, role
    // and length. That agreement still does not bind the local body to the
    // canonical row, so the authoritative preview is the only safe body.
    let mut state = selected_state();
    let body = reasoning_body();
    let preview = preview_of(&body);
    let total = body.chars().count() as u64;
    assert_eq!(
        allocate_local(&mut state, MessageRole::Thinking, body.clone(), true),
        40
    );

    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![page_entry(40, "thinking", &preview, total)],
            next_before: None,
        },
        40,
    );

    assert_eq!(row(&state, 40).content, preview);
    assert_eq!(state.chat.history.entries[&40], (total, false));
    assert_eq!(state.chat.next_message_id, 41);
}

#[test]
fn a_terminal_refresh_never_shows_another_rows_tail_after_a_canonical_id_gap() {
    // Snapshot ended at user 39. While the run streams, another chat consumes
    // DB40, so the durable thinking row lands at canonical 41 and the answer at
    // canonical 42. The local assistant at id 41 shares its id, length and
    // prefix with canonical thinking 41 but has a different tail.
    let mut state = selected_state();
    let (thinking, answer) = colliding_pair();
    let total = thinking.chars().count() as u64;
    assert_eq!(answer.chars().count() as u64, total);
    assert_eq!(
        allocate_local(&mut state, MessageRole::Thinking, thinking.clone(), true),
        40
    );
    assert_eq!(
        allocate_local(&mut state, MessageRole::Assistant, answer.clone(), true),
        41
    );

    let preview = preview_of(&thinking);
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![
                page_entry(41, "thinking", &preview, total),
                page_entry(42, "assistant", &preview_of(&answer), total),
            ],
            next_before: None,
        },
        i64::MAX,
    );

    assert_eq!(row(&state, 41).role, MessageRole::Thinking);
    assert_eq!(
        row(&state, 41).content,
        preview,
        "canonical thinking 41 must show its own preview, not the local answer"
    );
    assert_eq!(row(&state, 42).content, preview_of(&answer));
    assert_eq!(state.chat.history.entries[&41], (total, false));
    assert_eq!(state.chat.history.content_offsets.get(&41), None);
    assert!(
        state
            .chat
            .messages
            .iter()
            .all(|message| !message.content.contains(&"B".repeat(904))),
        "another row's tail must never be displayed"
    );
    // The next local turn allocates above the refreshed canonical rows.
    assert_eq!(state.chat.next_message_id, 43);
}

#[test]
fn a_terminal_refresh_never_shows_a_later_same_role_turns_tail() {
    // One two-turn run: thought A, assistant, tool, thought B. Another chat
    // takes DB40..42, so the durable rows are thinking 43, assistant 44,
    // tool 45, thinking 46. Thought A and B share prefix and total but differ
    // in the tail, and the local row at 43 is thought B.
    let mut state = selected_state();
    let (first, second) = colliding_pair();
    let total = first.chars().count() as u64;
    assert_eq!(
        allocate_local(&mut state, MessageRole::Thinking, first.clone(), true),
        40
    );
    assert_eq!(
        allocate_local(&mut state, MessageRole::Assistant, "answer".into(), true),
        41
    );
    assert_eq!(
        allocate_local(&mut state, MessageRole::Tool, "tool output".into(), true),
        42
    );
    assert_eq!(
        allocate_local(&mut state, MessageRole::Thinking, second.clone(), true),
        43
    );

    let preview = preview_of(&first);
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![
                page_entry(43, "thinking", &preview, total),
                page_entry(44, "assistant", "answer", 6),
                page_entry(45, "tool", "tool output", 11),
                page_entry(46, "thinking", &preview, total),
            ],
            next_before: None,
        },
        i64::MAX,
    );

    assert_eq!(
        row(&state, 43).content,
        preview,
        "the earlier thought must keep its own row"
    );
    assert_eq!(
        row(&state, 46).content,
        preview,
        "the later thought must keep its own row"
    );
    assert!(
        state
            .chat
            .messages
            .iter()
            .all(|message| !message.content.contains(&"B".repeat(904))),
        "a later same-role turn's tail must never be grafted"
    );
}

#[test]
fn a_preview_only_historical_row_never_absorbs_a_new_turns_body() {
    // Astra IDENTITY-2 shape: historical thinking 10 is known only as its
    // 4096-character preview, and a new run streams a same-prefix/equal-length
    // thought at local 40. No row may borrow the other's tail - not the old
    // preview-only row from the new body, and not the new row from a lookup
    // that ignores destination identity.
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    let (historical, incoming) = colliding_pair();
    let total = historical.chars().count() as u64;
    let preview = preview_of(&historical);
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![
                page_entry(10, "thinking", &preview, total),
                page_entry(39, "user", "prompt", 6),
            ],
            next_before: None,
        },
        39,
    );
    assert_eq!(state.chat.next_message_id, 40);
    assert_eq!(
        allocate_local(&mut state, MessageRole::Thinking, incoming.clone(), true),
        40
    );
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![
                page_entry(10, "thinking", &preview, total),
                page_entry(39, "user", "prompt", 6),
                page_entry(40, "thinking", &preview, total),
            ],
            next_before: None,
        },
        i64::MAX,
    );
    assert_eq!(
        row(&state, 10).content,
        preview,
        "the preview-only row keeps its own preview"
    );
    assert_eq!(
        row(&state, 40).content,
        preview,
        "the new row keeps the authoritative preview"
    );
    assert!(
        state
            .chat
            .messages
            .iter()
            .all(|message| !message.content.contains(&"B".repeat(904))),
        "a same-prefix body must never be assigned to another row"
    );
}

#[test]
fn a_refresh_never_keeps_an_unpersisted_live_body() {
    let body = reasoning_body();
    let preview = preview_of(&body);
    let total = body.chars().count() as u64;
    let mut state = selected_state();
    allocate_local(&mut state, MessageRole::Thinking, body, false);
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![page_entry(40, "thinking", &preview, total)],
            next_before: None,
        },
        40,
    );
    assert_eq!(row(&state, 40).content, preview);
}

#[test]
fn a_refresh_never_reuses_another_chats_completed_body() {
    let body = reasoning_body();
    let preview = preview_of(&body);
    let total = body.chars().count() as u64;
    let mut state = selected_state();
    allocate_local(&mut state, MessageRole::Thinking, body, true);
    // Rows loaded for a previous chat must not satisfy this chat's page.
    state.chat.history.chat = 6;
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![page_entry(40, "thinking", &preview, total)],
            next_before: None,
        },
        40,
    );
    assert_eq!(row(&state, 40).content, preview);
    assert_eq!(state.chat.history.chat, 7);
}

#[test]
fn a_terminal_preview_is_staged_without_binding_received_ids_or_shortening_text() {
    let mut state = selected_state();
    let body = reasoning_body();
    let total = body.chars().count() as u64;
    let local_id = allocate_local(&mut state, MessageRole::Assistant, body.clone(), true);
    let epoch = state.chat.history.epoch;
    let page = TranscriptPage {
        started_by: None,
        bot_ids: Vec::new(),
        running_since: None,
        project: None,
        seen_through: None,
        entries: vec![page_entry(90, "assistant", &preview_of(&body), total)],
        next_before: Some(90),
    };
    super::replace(&mut state, page, 90);
    assert_eq!(row(&state, local_id).content, body);
    assert!(!state.chat.history.entries.contains_key(&local_id));
    assert!(!state.chat.messages.iter().any(|m| m.id == 90));
    assert!(state.chat.history.replacement.is_some());
    assert!(state.chat.history.epoch > epoch);
    // This simulated successful swap uses ONLY a canonical read result. A
    // different tail proves no local prefix/length/ID matching is involved.
    let canonical = format!("{}CANONICAL-TAIL", "canonical 🙂 ".repeat(600));
    apply_page(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![page_entry(
                90,
                "assistant",
                &canonical,
                canonical.chars().count() as u64,
            )],
            next_before: Some(90),
        },
        90,
    );
    assert_eq!(row(&state, 90).content, canonical);
    assert!(state.chat.history.replacement.is_none());
}

#[test]
fn a_new_chat_with_no_previous_snapshot_also_stages_a_long_answer_refresh() {
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    let body = reasoning_body();
    allocate_local(&mut state, MessageRole::Assistant, body.clone(), true);
    super::replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![page_entry(
                90,
                "assistant",
                &preview_of(&body),
                body.chars().count() as u64,
            )],
            next_before: None,
        },
        90,
    );
    assert!(state.chat.history.replacement.is_some());
    assert_eq!(state.chat.messages[0].content, body);
}

#[test]
fn refreshed_tail_keeps_older_canonical_rows_loaded_text_and_disclosures() {
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    let body = reasoning_body();
    let total = body.chars().count() as u64;
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![
                page_entry(10, "tool", "expanded tool", 13),
                page_entry(40, "assistant", &body, total),
            ],
            next_before: Some(9),
        },
        40,
    );
    state.chat.opened_tool_runs.insert(10);
    state.chat.tool_overrides.insert(10, (3, true));
    replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![
                page_entry(40, "assistant", &preview_of(&body), total),
                page_entry(41, "assistant", "new", 3),
            ],
            next_before: Some(39),
        },
        41,
    );
    assert_eq!(
        state
            .chat
            .messages
            .iter()
            .map(|row| row.id)
            .collect::<Vec<_>>(),
        [10, 40, 41]
    );
    assert_eq!(row(&state, 10).content, "expanded tool");
    assert_eq!(row(&state, 40).content, body);
    assert_eq!(state.chat.history.before, Some(9));
    assert!(state.chat.opened_tool_runs.contains(&10));
    assert_eq!(state.chat.tool_overrides[&10], (3, true));
}

#[test]
fn replacing_a_snapshot_keeps_paging_metadata_and_invalidates_pending_reads() {
    let mut state = AppState::default();
    state.chat.selected_chat = 7;
    let original = state.chat.history.generation.clone();
    super::replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![
                page_entry(40, "assistant", "visible part", 50_000),
                page_entry(41, "assistant", "last", 50_000),
            ],
            next_before: Some(40),
        },
        41,
    );
    assert_eq!(state.chat.messages.len(), 2);
    assert_eq!(state.chat.messages[0].content, "visible part");
    assert_eq!(state.chat.history.before, Some(40));
    assert_eq!(state.chat.history.through, 41);
    assert_eq!(state.chat.history.entries[&40].0, 50_000);
    assert_eq!(state.chat.next_message_id, 42);
    assert_ne!(original, state.chat.history.generation);
    let epoch = state.chat.history.epoch;
    state.chat.history.pending = true;
    state.chat.history.content_offsets.insert(40, 4096);
    super::replace(
        &mut state,
        TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: vec![],
            next_before: None,
        },
        0,
    );
    assert!(!state.chat.history.pending);
    assert!(state.chat.history.entries.is_empty());
    assert!(state.chat.history.content_offsets.is_empty());
    assert!(state.chat.history.epoch > epoch);
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn replacement_read_retries_without_shortening_received_output_and_stops_when_stale() {
    let mut state = selected_state();
    let body = reasoning_body();
    allocate_local(&mut state, MessageRole::Assistant, body.clone(), true);
    let mut calls = 0;
    let page = quiet_read(
        || true,
        || {
            calls += 1;
            assert_eq!(state.chat.messages.last().unwrap().content, body);
            std::future::ready(if calls == 1 {
                Err(ClientError::Offline)
            } else {
                Ok(TranscriptPage {
                    started_by: None,
                    bot_ids: Vec::new(),
                    running_since: None,
                    project: None,
                    seen_through: None,
                    entries: vec![page_entry(
                        90,
                        "assistant",
                        &body,
                        body.chars().count() as u64,
                    )],
                    next_before: None,
                })
            })
        },
    )
    .await
    .unwrap();
    apply_page(&mut state, page, 90);
    assert_eq!(calls, 2);
    assert_eq!(row(&state, 90).content, body);
    let current = std::cell::Cell::new(true);
    assert_eq!(
        quiet_read(
            || current.get(),
            || {
                current.set(false);
                std::future::ready(Ok("stale replacement"))
            }
        )
        .await,
        Err(ClientError::StaleContext)
    );
    assert_eq!(row(&state, 90).content, body);
}
