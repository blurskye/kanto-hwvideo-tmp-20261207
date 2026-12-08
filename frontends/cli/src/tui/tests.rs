//! Mounted production input/render fixtures. No installed daemon, PTY, provider,
//! canonical HOME or credentials: synthetic public facts / explicit loopback only.
use super::test_support::{ansi_bytes, screen, screen_rows, visible_cells};
use super::*;
use kanto_client::connection::ResourceContext;
use kanto_contracts::device_preferences::ToolCallView;
use kanto_contracts::{
    conversations::transcript::{TranscriptEntry, TranscriptMessage},
    runs::SequencedAgentEvent,
};
use ratatui::{backend::TestBackend, Terminal};
use std::io::Write;
mod approved_design;
mod bot_asks;
mod flow;
mod observation;
mod questions;
mod scenes;
mod sidebar;
mod tools;

pub(super) fn app() -> TuiApp {
    TuiApp::new(TuiState {
        connection: Session::new(
            HttpConnection::new("http://127.0.0.1:1", "non-secret-fixture")
                .unwrap()
                .into(),
            ResourceContext {
                runtime_id: "fixture-runtime".into(),
                principal_id: "fixture-principal".into(),
                project_directory_id: Some("fixture-project".into()),
            },
        ),
        runtime: None,
        no_color: false,
        access: None,
        codemode: kanto_contracts::configuration::Codemode::Only,
    })
}
fn enable_fixture_vim(app: &mut TuiApp) {
    // Explicit manual opt-in for fixtures exercising the retained Vim grammar.
    // Do not change plain production defaults or relax Undo/source assertions.
    app.selected_mut()
        .workbench
        .pane
        .as_mut()
        .unwrap()
        .apply_editor_preferences(kanto_contracts::configuration::EditorPreferences {
            vim_mode: true,
            ..Default::default()
        })
        .unwrap();
}
fn key(app: &mut TuiApp, code: KeyCode, modifiers: KeyModifiers) -> bool {
    terminal::dispatch(app, Event::Key(KeyEvent::new(code, modifiers))).unwrap()
}
fn paste(app: &mut TuiApp, text: &str) {
    terminal::dispatch(app, Event::Paste(text.into())).unwrap();
}
fn entry(id: i64, role: &str, content: &str) -> TranscriptEntry {
    let message = serde_json::from_value::<TranscriptMessage>(serde_json::json!({
        "id":id,"chat_id":7,"role":role,"content":content,"created_at":1_700_000_000_i64,"tool_name":null,
        "tool_target":null,"tool_success":null,"tool_presentation_json":null
    }))
    .unwrap();
    TranscriptEntry {
        signed_out: None,
        content_chars: content.chars().count() as u64,
        message,
        tool_call_id: None,
        presentation_deferred: false,
        usage_limit: None,
        failed_run: None,
    }
}
pub(in crate::tui) fn user_messages(view: &ChatView) -> Vec<String> {
    view.transcript
        .lines()
        .iter()
        .filter(|line| matches!(line.layout, SourceLayout::UserHeader { .. }))
        .map(|line| {
            let target = view
                .transcript
                .block_target(BlockId(line.anchor.block))
                .unwrap();
            let ActionResult::Copy(source) = view
                .transcript
                .action(TranscriptAction::CopyBlock(target))
                .unwrap()
            else {
                panic!("expected user source");
            };
            source
        })
        .collect()
}

fn started(app: &mut TuiApp, owner: &RequestOwner, chat: i64) {
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::Started {
            generation: owner.request_generation,
            run_id: format!("fixture-run-{}", owner.tab.0),
            chat_id: chat,
        },
    })
    .unwrap();
}
fn observed(app: &mut TuiApp, owner: &RequestOwner, sequence: i64, event: AgentEvent) {
    let ticket = app
        .sessions
        .get(owner.tab)
        .unwrap()
        .run()
        .unwrap()
        .ticket
        .clone();
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::SequencedAgent(
            owner.request_generation,
            ticket,
            SequencedAgentEvent { sequence, event },
        ),
    })
    .unwrap();
}
#[test]
fn screen_projection_keeps_visible_cjk_combining_emoji_and_real_spaces_without_covered_cells() {
    let mut buffer = ratatui::buffer::Buffer::empty(Rect::new(0, 0, 16, 2));
    buffer.set_stringn(
        0,
        0,
        "已提交 e\u{301} 👩‍💻▎",
        16,
        ratatui::style::Style::default(),
    );
    buffer.set_stringn(0, 1, "未提交", 16, ratatui::style::Style::default());
    assert_eq!(
        visible_cells(&buffer),
        "已提交 e\u{301} 👩‍💻▎    未提交          "
    );
    assert_eq!(
        buffer[(1, 0)].symbol(),
        " ",
        "retained raw cell remains present, only its paint is covered"
    );
}

#[test]
fn read_code_panel_copy_is_explicit_exact_and_never_a_render_side_effect() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "read fixture".into())
        .unwrap();
    started(&mut app, &owner, 7);
    let raw =
        "src/café.rs (lines 41-42):\n41: fn café() {}\n42: \tTAIL\r\n\u{1b}]52;c;untrusted\u{7}";
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::ToolStarted {
            call_id: "copy-read".into(),
            name: "file_read".into(),
            target: Some("src/café.rs".into()),
            presentation_json: None,
        },
    );
    observed(
        &mut app,
        &owner,
        2,
        AgentEvent::ToolResult {
            call_id: "copy-read".into(),
            name: "file_read".into(),
            target: Some("src/café.rs".into()),
            presentation_json: None,
            output: raw.into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            duration_ms: Some(42),
        },
    );
    observed(&mut app, &owner, 3, AgentEvent::RunCompleted);
    app.selected_mut().transcript.transcript.open_all_activity();
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let image = screen(&mut app, 80, 24);
    assert!(image.contains("café.rs") && image.contains("c copy") && image.contains("42ms"));
    assert!(image.contains("41: fn café() {}"), "{image}");
    assert!(!image.contains("1  41:"), "no synthetic source locations");
    assert!(!image.contains('\u{1b}'));
    assert!(
        app.clipboard_request.is_none(),
        "tool output and drawing cannot write a clipboard"
    );
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    assert!(
        app.clipboard_request.is_none(),
        "opening a source menu cannot copy implicitly"
    );
    assert!(screen(&mut app, 80, 24).contains("Recorded output"));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        app.clipboard_request
            .take()
            .map(|request| request.text)
            .as_deref(),
        Some(raw)
    );
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    assert!(app.clipboard_request.is_none());
    assert_eq!(app.selected().editor.text(), "c");
}

#[test]
fn interrupted_run_shows_one_safe_line_instead_of_the_terminal_diagnostic() {
    let mut app = app();
    let owner = app
        .sessions
        .begin_submission(app.selected_id(), "request".into())
        .unwrap();
    started(&mut app, &owner, 7);
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::RunInterrupted {
            message: "Connection lost; inspect before retrying.".into(),
        },
    );
    assert!(!app.selected().transcript.running);
    assert!(app.selected().transcript.status.is_empty());
    let image = screen(&mut app, 100, 24);
    assert_eq!(image.matches("Couldn't finish.").count(), 1, "{image}");
    assert!(!image.contains("Connection lost; inspect"));
}

#[test]
fn new_materialize_background_close_reopen_keeps_actual_editor_address_and_undo() {
    let mut app = app();
    paste(&mut app, "界e\u{301}👩‍💻 unsent");
    let first = app.selected_id();
    let address = &app.selected().editor as *const _;
    let revision = app.selected().editor.revision();
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    assert_eq!(app.selected_id(), first);
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.revision(), revision);
    let owner = app
        .sessions
        .begin_submission(first, "captured request".into())
        .unwrap();
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    let second = app.selected_id();
    assert_ne!(second, first);
    paste(&mut app, "second draft");
    app.dispatch_intent(UiIntent::CloseTab(first)).unwrap();
    assert_eq!(app.close_confirmation, Some(first));
    key(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
    assert!(app.sessions.get(first).unwrap().is_closed());
    started(&mut app, &owner, 7);
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::AssistantDelta {
            text: "background answer".into(),
        },
    );
    observed(&mut app, &owner, 2, AgentEvent::RunCompleted);
    assert_eq!(app.selected().editor.text(), "second draft");
    assert!(app
        .sessions
        .get(first)
        .unwrap()
        .run()
        .unwrap()
        .ending
        .unwrap()
        .is_durable());
    app.dispatch_intent(UiIntent::ReopenTab).unwrap();
    assert_eq!(app.selected_id(), first);
    assert_eq!(&app.selected().editor as *const _, address);
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(!app.selected().editor.text().contains("second"));
    assert!(screen(&mut app, 186, 46).contains("background answer"));
}

#[test]
fn shortcut_reference_lists_the_wired_tab_move_chord() {
    let mut app = app();
    app.handle_shortcut(ShortcutAction::ShowShortcuts).unwrap();
    paste(&mut app, "move tabs");
    let screen = screen(&mut app, 80, 24);
    assert!(screen
        .lines()
        .any(|row| { row.contains("Move tabs") && row.contains("Ctrl+Alt+PgUp/PgDn") }));
}

#[test]
fn moving_tabs_keeps_dirty_pending_and_live_owners_and_paints_the_new_order() {
    let mut app = app();
    let first = app.selected_id();
    let live = app
        .sessions
        .begin_submission(first, "request".into())
        .unwrap();
    started(&mut app, &live, 7);
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    let second = app.selected_id();
    paste(&mut app, "draft");
    let pending = app
        .sessions
        .begin_submission(second, "draft".into())
        .unwrap();
    paste(&mut app, " newer");
    let address = app.selected() as *const _;
    let workbench = &app.selected().workbench as *const _;
    let generation = app.selected().selection_generation();
    key(
        &mut app,
        KeyCode::PageUp,
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    );
    assert_eq!(app.selected_id(), second);
    assert_eq!(app.selected() as *const _, address);
    assert_eq!(&app.selected().workbench as *const _, workbench);
    assert_eq!(app.selected().selection_generation(), generation);
    assert!(app.selected().pending().unwrap().owner.is_current(
        second,
        &app.state.connection,
        generation,
        pending.request_generation,
    ));
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            app.state.no_color = no_color;
            let text = screen(&mut app, width, height);
            assert!(text.find("New chat").unwrap() < text.find("request").unwrap());
            println!("moved tabs {width}x{height} NO_COLOR={no_color}:\n{text}");
        }
    }
    observed(
        &mut app,
        &live,
        1,
        AgentEvent::AssistantDelta {
            text: "still streaming".into(),
        },
    );
    assert_eq!(app.sessions.get(first).unwrap().run().unwrap().cursor, 1);
    started(&mut app, &pending, 8);
    assert_eq!(app.selected().editor.text(), "draft newer");
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(app.selected().editor.text(), "draft");
    key(
        &mut app,
        KeyCode::PageDown,
        KeyModifiers::CONTROL | KeyModifiers::ALT,
    );
    assert_eq!(app.selected_id(), second);
    assert_eq!(
        app.sessions
            .tabs(&app.state.connection, settings::resources)[0]
            .id,
        first
    );
    key(&mut app, KeyCode::PageUp, KeyModifiers::CONTROL);
    assert_eq!(app.selected_id(), first);
    app.dispatch_intent(UiIntent::CloseTab(first)).unwrap();
    assert_eq!(app.close_confirmation, Some(first));
}

#[test]
fn last_dirty_draft_retain_close_opens_empty_home_without_reopening_closed_custody() {
    let mut app = app();
    paste(&mut app, "retained dirty draft");
    let id = app.selected_id();
    let address = &app.selected().editor as *const _;
    app.dispatch_intent(UiIntent::CloseTab(id)).unwrap();
    key(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
    assert!(app.sessions.get(id).unwrap().is_closed());
    assert_ne!(app.selected_id(), id);
    assert!(app.selected().editor.is_empty());
    app.dispatch_intent(UiIntent::ReopenTab).unwrap();
    assert_eq!(app.selected_id(), id);
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.text(), "retained dirty draft");
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(app.selected().editor.is_empty());
}

#[test]
fn implicit_close_fallback_releases_only_expired_view_loading_not_draft_custody() {
    let mut app = app();
    let first = app.selected_id();
    app.sessions
        .begin_submission(first, "pending admission".into())
        .unwrap();
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    let second = app.selected_id();
    paste(&mut app, "fallback draft 界");
    let address = &app.selected().editor as *const _;
    let old_read = app
        .sessions
        .capture_request(second, RequestKind::View)
        .unwrap();
    app.selected_mut().transcript.history_pending = true;
    app.selected_mut().transcript.content_pending = true;
    app.dispatch_intent(UiIntent::ActivateTab(first)).unwrap();
    app.dispatch_intent(UiIntent::CloseTab(first)).unwrap();
    key(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
    assert_eq!(app.selected_id(), second);
    assert!(!app.selected().transcript.history_pending);
    assert!(!app.selected().transcript.content_pending);
    let status = app.selected().transcript.status.clone();
    app.apply_completion(Completion::History(
        old_read,
        TranscriptRequest {
            chat_id: 7,
            before: None,
            through: i64::MAX,
            limit: PAGE_SIZE,
        },
        Err(ClientError::Offline),
    ))
    .unwrap();
    assert_eq!(app.selected().transcript.status, status);
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.text(), "fallback draft 界");
    assert!(app.sessions.get(first).unwrap().pending().is_some());
}

#[test]
fn unknown_admission_never_resends_or_loses_custody_and_late_started_is_single_use() {
    let mut app = app();
    paste(&mut app, "original");
    let first = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(first, "original".into())
        .unwrap();
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::SubmissionFailed {
            generation: owner.request_generation,
            definite: false,
            message: "lost response".into(),
        },
    })
    .unwrap();
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    assert!(
        app.sessions
            .get(first)
            .unwrap()
            .pending()
            .unwrap()
            .uncertain
    );
    app.dispatch_intent(UiIntent::ActivateTab(first)).unwrap();
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.sessions.get(first).unwrap().pending().is_some());
    paste(&mut app, " newer");
    started(&mut app, &owner, 7);
    started(&mut app, &owner, 7);
    assert_eq!(app.selected().chat_id(), 7);
    assert_eq!(app.selected().editor.text(), "original newer");
    assert_eq!(
        user_messages(&app.selected().transcript),
        ["original"],
        "duplicate admission must not duplicate the message or consume newer input"
    );
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(app.selected().editor.text(), "original");
}

#[test]
fn view_aba_errors_and_new_epoch_cannot_mutate_selected_draft_or_palette() {
    let mut app = app();
    let first = app.selected_id();
    let owner = app
        .sessions
        .capture_request(first, RequestKind::View)
        .unwrap();
    // Pending prevents idempotent New reuse; the original admission stays owned.
    app.sessions
        .begin_submission(first, "pending".into())
        .unwrap();
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    app.dispatch_intent(UiIntent::ActivateTab(first)).unwrap();
    let status = app.selected().transcript.status.clone();
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::CommandResult(owner.request_generation, Err("stale error".into())),
    })
    .unwrap();
    assert_eq!(app.selected().transcript.status, status);
    let mut wrong = owner;
    wrong.session = Session::new(
        wrong.session.connection().clone(),
        wrong.session.context().clone(),
    );
    app.apply_runtime_envelope(RuntimeEnvelope {
        payload: RuntimeEvent::Failed(wrong.request_generation, "wrong epoch".into()),
        owner: wrong,
    })
    .unwrap();
    assert_eq!(app.selected().transcript.status, status);
}

#[test]
fn palette_actual_access_selection_preserves_draft_caret_undo_and_escape_precedes_stop() {
    let mut app = app();
    paste(&mut app, "draft 👩‍💻");
    app.selected_mut()
        .context
        .attachments
        .push("saved-custody".into());
    let address = &app.selected().editor as *const _;
    let revision = app.selected().editor.revision();
    app.dispatch_intent(UiIntent::OpenPicker(PickerKind::Access))
        .unwrap();
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        app.selected().context.selected_access,
        Some(kanto_contracts::runs::access::AccessScope::WorkspaceWrite)
    );
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.revision(), revision);
    app.selected_mut().transcript.running = true;
    app.dispatch_intent(UiIntent::OpenPicker(PickerKind::Commands))
        .unwrap();
    paste(&mut app, "model");
    assert!(screen(&mut app, 80, 24).contains("model"));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!app.selected().transcript.cancel_requested);
    assert_eq!(app.selected().editor.text(), "draft 👩‍💻");
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(app.selected().editor.is_empty());
    assert_eq!(app.selected().context.attachments, ["saved-custody"]);
}

#[test]
fn production_reasoning_shortcut_never_collapses_ordinary_answers_or_original_tool_output() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app.sessions.begin_submission(id, "ask".into()).unwrap();
    started(&mut app, &owner, 7);
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::AssistantDelta {
            text: "ordinary complete answer".into(),
        },
    );
    observed(
        &mut app,
        &owner,
        2,
        AgentEvent::ToolStarted {
            call_id: "call".into(),
            name: "file_read".into(),
            target: Some("fixture.rs".into()),
            presentation_json: None,
        },
    );
    observed(
        &mut app,
        &owner,
        3,
        AgentEvent::ToolResult {
            call_id: "call".into(),
            name: "file_read".into(),
            target: Some("fixture.rs".into()),
            presentation_json: None,
            output: "original tool source".into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            duration_ms: None,
        },
    );
    app.selected_mut()
        .transcript
        .transcript
        .set_tool_calls(ToolCallView::Full);
    let body = |app: &TuiApp| {
        app.selected()
            .transcript
            .transcript
            .lines()
            .iter()
            .flat_map(|line| line.line.spans.iter().map(|span| span.content.as_ref()))
            .collect::<String>()
    };
    let before = body(&app);
    assert!(before.contains("ordinary complete answer"));
    assert!(before.contains("original tool source"));
    key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
    assert_eq!(body(&app), before);
    assert_eq!(
        app.selected().transcript.status,
        "No thinking content in this chat"
    );
}

#[test]
fn thinking_disclosure_is_available_while_reading_and_never_changes_answer_or_draft() {
    for no_color in [false, true] {
        for (width, height) in [(80, 24), (120, 36), (186, 46)] {
            let mut app = app();
            app.state.no_color = no_color;
            let owner = app
                .sessions
                .begin_submission(app.selected_id(), "ask".into())
                .unwrap();
            started(&mut app, &owner, 7);
            observed(
                &mut app,
                &owner,
                1,
                AgentEvent::ThinkingDelta {
                    text: "original thinking body".into(),
                },
            );
            let streaming = screen(&mut app, width, height);
            assert!(streaming.contains("original thinking body"));
            observed(
                &mut app,
                &owner,
                2,
                AgentEvent::AssistantDelta {
                    text: "ordinary answer".into(),
                },
            );
            observed(&mut app, &owner, 3, AgentEvent::RunCompleted);
            paste(&mut app, "next draft");
            key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
            // Finished thinking stays shown, as pi shows it; Ctrl+T hides and shows it.
            let expanded = screen(&mut app, width, height);
            assert!(
                expanded.contains("original thinking body") && expanded.contains("ordinary answer")
            );
            key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
            let collapsed = screen(&mut app, width, height);
            assert!(
                !collapsed.contains("original thinking body")
                    && collapsed.contains("ordinary answer")
            );
            key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
            assert!(screen(&mut app, width, height).contains("original thinking body"));
            for visible in [&streaming, &expanded, &collapsed] {
                assert!(!visible.contains("▾ Thinking") && !visible.contains("▸ Thinking"));
                assert!(
                    !visible.contains("ctrl+t to expand"),
                    "no replacement disclosure row"
                );
            }
            assert_eq!(app.selected().editor.text(), "next draft");
            key(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
            assert_eq!(app.selected().transcript.focus, FocusTarget::Overlay);
            assert_eq!(app.selected().editor.text(), "next draft");
        }
    }
}

#[test]
fn terminal_native_composer_exposes_pickers_without_web_control_strip() {
    let mut app = app();
    paste(&mut app, "retained prompt");
    let address = &app.selected().editor as *const _;
    let visible = screen(&mut app, 186, 46);
    assert!(!visible.contains("Branch: Auto") && !visible.contains("Worktree: Auto"));
    assert!(!visible.contains("Main | Default | Default"));
    assert!(
        !visible.contains("ctrl+p"),
        "shortcut lists live in help and the palette"
    );
    key(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
    assert_eq!(app.selected().transcript.focus, FocusTarget::Overlay);
    assert!(screen(&mut app, 186, 46).contains("Commands"));
    paste(&mut app, "open files");
    assert!(screen(&mut app, 186, 46).contains("Open files and editor"));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.text(), "retained prompt");
    key(&mut app, KeyCode::BackTab, KeyModifiers::SHIFT);
    assert_eq!(app.selected().transcript.focus, FocusTarget::Overlay);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(app.selected().editor.text(), "retained prompt");
}

#[test]
fn new_chat_centers_the_logo_above_a_composer_on_the_last_rows() {
    let mut app = app();
    let rows = screen_rows(&mut app, 120, 36);
    let logo = rows
        .iter()
        .position(|row| row.contains("█  █  ▄▀▀▄"))
        .expect("logo");
    let prompt = rows
        .iter()
        .position(|row| row.contains("Ask anything…"))
        .expect("composer");
    let status = rows
        .iter()
        .position(|row| row.contains("Workspace write"))
        .expect("status line");
    assert!(logo < prompt, "the logo sits above the composer");
    assert!(prompt >= rows.len() - 6, "the composer is at the bottom");
    assert!(status > prompt && status == rows.len() - 3);
    assert!(
        rows[rows.len() - 1].contains("CHAT"),
        "the mode badge anchors the shell"
    );
    let screen = rows.concat();
    assert!(!screen.contains("ctrl+p"));
    assert!(!screen.contains("No project selected"));
}

#[test]
fn chat_with_messages_keeps_the_composer_on_the_last_rows() {
    let mut app = app();
    let view = &mut app.selected_mut().transcript.transcript;
    view.upsert_entry(entry(1, "user", "first question"))
        .unwrap();
    view.upsert_entry(entry(2, "assistant", "first answer"))
        .unwrap();
    let rows = screen_rows(&mut app, 120, 36);
    let answer = rows
        .iter()
        .position(|row| row.contains("first answer"))
        .expect("newest message");
    let prompt = rows
        .iter()
        .position(|row| row.contains("Ask anything…"))
        .expect("composer");
    assert!(answer < prompt);
    assert!(
        prompt - answer <= 4,
        "the newest message sits right above the band"
    );
    assert!(prompt >= rows.len() - 6, "the composer is at the bottom");
    assert!(!rows.concat().contains("ctrl+p"));
}

#[test]
fn page_up_in_a_short_chat_keeps_the_newest_message_above_the_band() {
    let mut app = app();
    app.selected_mut()
        .transcript
        .transcript
        .upsert_entry(entry(1, "assistant", "short answer"))
        .unwrap();
    key(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
    let rows = screen_rows(&mut app, 120, 36);
    let answer = rows
        .iter()
        .position(|row| row.contains("short answer"))
        .expect("newest message");
    let prompt = rows
        .iter()
        .position(|row| row.contains("Ask anything…"))
        .expect("composer");
    assert!(
        prompt - answer <= 4,
        "scrolling a chat that fits must not move it to the top"
    );
}

#[test]
fn a_saved_access_choice_shows_in_the_status_line() {
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut app = app();
            app.state.no_color = no_color;
            app.selected_mut().saved_next_access =
                Some(kanto_contracts::runs::access::AccessScope::FullAccess);
            let rows = screen_rows(&mut app, width, height);
            let text = rows.join("\n");
            assert!(text.contains("Full access"), "{text}");
            assert!(!text.contains("Unrestricted"));
            assert!(!text.contains("Access on send"));
            println!("Composer access {width}x{height} NO_COLOR={no_color}\n{text}");
        }
    }
}

#[test]
fn reopening_an_idle_retained_chat_discovers_later_work_and_keeps_the_draft() {
    use std::sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    };
    let later = Arc::new(AtomicBool::new(false));
    let changed = later.clone();
    let daemon = Loopback::new(move |path, _| match path {
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/app/chat/runtime/load" => json(serde_json::Value::Null),
        "/api/agent/run/active" if changed.load(Ordering::SeqCst) => json(serde_json::json!({
            "run_id": "phone-run", "chat_id": 7, "status": "running", "mode": "build", "snapshot_sequence": 0,
            "transcript_message_id": 1, "replay_after": 0, "pending_questions": []
        })),
        "/api/agent/run/active" => json(serde_json::Value::Null),
        "/api/conversations/transcript" => json(
            serde_json::to_value(TranscriptPage {
                started_by: None,
                bot_ids: Vec::new(),
                running_since: None,
                project: None,
                seen_through: None,
                next_before: None,
                entries: if changed.load(Ordering::SeqCst) {
                    vec![entry(1, "user", "sent from phone")]
                } else {
                    vec![]
                },
            })
            .unwrap(),
        ),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.open_chat(7).unwrap();
    pump(&mut app, |app| app.selected().snapshot_loaded());
    paste(&mut app, "my unsent draft");
    later.store(true, Ordering::SeqCst);
    app.open_chat(7).unwrap();
    pump(&mut app, |app| app.selected().run().is_some());
    assert_eq!(app.selected().run().unwrap().ticket.run_id, "phone-run");
    assert_eq!(app.selected().editor.text(), "my unsent draft");
    assert!(app.selected().transcript.content.contains_key(&1));
}

#[test]
fn a_chat_without_a_saved_access_shows_the_access_a_send_uses() {
    let daemon = Loopback::new(|path, _body| match path {
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/app/chat/runtime/load" => json(
            serde_json::to_value(
                kanto_contracts::conversations::sessions::ChatRuntimeSelection {
                    chat_id: 7,
                    agent_id: "saved-agent".into(),
                    provider_id: "saved-provider".into(),
                    model_id: "saved-model".into(),
                    thinking_variant: Default::default(),
                    access_scope: None,
                    model_selection: None,
                    worktree: None,
                },
            )
            .unwrap(),
        ),
        "/api/agent/run/active" => json(serde_json::Value::Null),
        "/api/conversations/transcript" => json(
            serde_json::to_value(TranscriptPage {
                started_by: None,
                bot_ids: Vec::new(),
                running_since: None,
                project: None,
                seen_through: None,
                next_before: None,
                entries: vec![],
            })
            .unwrap(),
        ),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.open_chat(7).unwrap();
    pump(&mut app, |app| app.selected().snapshot_loaded());
    let screen = screen_rows(&mut app, 120, 36).concat();
    assert!(screen.contains("Workspace write"));
    assert!(!screen.contains("Access on send"));
}

#[test]
fn an_older_request_finishing_late_keeps_the_newer_failure_notice() {
    let mut app = app();
    let view = &mut app.selected_mut().transcript;
    let kind = "Couldn't confirm the project change";
    view.fail(kind, 3, format!("{kind}: newest"));
    view.fail(kind, 1, format!("{kind}: older"));
    view.succeed(kind, 2);
    assert_eq!(view.status, format!("{kind}: newest"));
    view.succeed(kind, 4);
    assert!(
        view.status.is_empty(),
        "a newer success clears its own failure"
    );
}

/// A stored tool message with the presentation the daemon keeps for it.
fn tool_entry(
    id: i64,
    name: &str,
    kind: &str,
    title: &str,
    target: &str,
    output: &str,
) -> TranscriptEntry {
    let presentation = serde_json::json!({
        "version": 1, "kind": kind, "title": title, "target": target, "arguments": {},
        "before": null, "after": null, "preview_omitted": null, "duration_ms": null,
    })
    .to_string();
    let message = serde_json::from_value::<TranscriptMessage>(serde_json::json!({
        "id": id, "chat_id": 7, "role": "tool", "content": output, "created_at": 1_700_000_000_i64,
        "tool_name": name, "tool_title": title, "tool_target": target, "tool_success": true,
        "tool_presentation_json": presentation,
    }))
    .unwrap();
    TranscriptEntry {
        signed_out: None,
        content_chars: output.chars().count() as u64,
        message,
        tool_call_id: None,
        presentation_deferred: false,
        usage_limit: None,
        failed_run: None,
    }
}

/// One string per terminal row, and each row's first content cell background, as a person sees the screen.
fn screen_cells(
    app: &mut TuiApp,
    width: u16,
    height: u16,
) -> (Vec<String>, Vec<ratatui::style::Color>) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal::draw(&mut terminal, app).unwrap();
    let buffer = terminal.backend().buffer();
    let rows = buffer
        .content
        .chunks(width as usize)
        .map(|row| row.iter().map(|cell| cell.symbol()).collect())
        .collect();
    let backgrounds = (0..height).map(|y| buffer[(width / 2, y)].bg).collect();
    (rows, backgrounds)
}

#[test]
fn an_empty_answer_between_tool_calls_takes_no_row() {
    use crate::tui::theme::RAISED;
    let mut app = app();
    let view = &mut app.selected_mut().transcript.transcript;
    view.set_tool_calls(ToolCallView::Compressed);
    view.upsert_entry(entry(1, "user", "Make the composer sit at the bottom."))
        .unwrap();
    view.upsert_entry(entry(2, "assistant", "")).unwrap();
    view.upsert_entry(tool_entry(
        3,
        "file_read",
        "read",
        "Read",
        "src/projection.rs",
        "pub(crate) struct ShellGeometry;",
    ))
    .unwrap();
    view.upsert_entry(entry(4, "assistant", "")).unwrap();
    view.upsert_entry(tool_entry(
        5,
        "file_read",
        "read",
        "Read",
        "src/shell.rs",
        "fn draw() {}",
    ))
    .unwrap();
    view.upsert_entry(entry(6, "assistant", "")).unwrap();
    view.upsert_entry(tool_entry(
        7,
        "command_run",
        "command",
        "Run command",
        "cargo test",
        "test result: ok",
    ))
    .unwrap();
    view.upsert_entry(entry(
        8,
        "assistant",
        "- Pinned to the bottom.\n- Tests pass.",
    ))
    .unwrap();
    let (rows, backgrounds) = screen_cells(&mut app, 120, 36);
    let user = rows
        .iter()
        .position(|row| row.contains("Make the composer sit at the bottom"))
        .expect("user message");
    let folded = rows
        .iter()
        .position(|row| row.contains("3 steps"))
        .expect("folded turn row");
    // The shaded user band ends where its shading stops; exactly one blank row follows it.
    let band_end = (user..folded)
        .take_while(|&y| backgrounds[y] == RAISED)
        .last()
        .unwrap_or(user);
    assert_eq!(
        folded,
        band_end + 3,
        "one blank line and the speaker header between the user band and the tool card"
    );
    assert!(rows[band_end + 1].trim_matches(['│', ' ']).is_empty());
}

#[test]
fn an_empty_saved_agent_shows_the_main_agent_named_by_the_agent_list() {
    // The name comes from the daemon's list, not a constant: this fake list names the main agent Orion.
    let daemon = Loopback::new(|path, _body| match path {
        "/api/app/agents" => json(serde_json::json!([{
            "id": "coding", "name": "Orion", "is_main_agent": true, "is_subagent": false,
            "description": "", "icon": "", "provider": "openai", "model": "gpt-5.6-luna",
            "default_thinking_variant": "default", "prompt": "",
        }])),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.selected_mut().saved_runtime = Some(
        kanto_contracts::conversations::sessions::ChatRuntimeSelection {
            chat_id: 7,
            agent_id: String::new(),
            provider_id: "openai".into(),
            model_id: "gpt-5.6-luna".into(),
            thinking_variant: Default::default(),
            access_scope: None,
            model_selection: None,
            worktree: None,
        },
    );
    app.load_agents();
    pump(&mut app, |app| !app.agents.is_empty());
    let screen = screen_rows(&mut app, 120, 36).concat();
    assert!(screen.contains("Orion · gpt-5.6-luna"));
}

#[test]
fn a_chat_with_no_agent_to_name_shows_only_the_model() {
    let mut app = app();
    app.selected_mut().saved_runtime = Some(
        kanto_contracts::conversations::sessions::ChatRuntimeSelection {
            chat_id: 7,
            agent_id: String::new(),
            provider_id: "openai".into(),
            model_id: "gpt-5.6-luna".into(),
            thinking_variant: Default::default(),
            access_scope: None,
            model_selection: None,
            worktree: None,
        },
    );
    let screen = screen_rows(&mut app, 120, 36).concat();
    assert!(screen.contains("gpt-5.6-luna"));
    assert!(
        !screen.contains("· gpt-5.6-luna"),
        "no separator without an agent name"
    );
}

#[test]
fn unavailable_runtime_stop_never_claims_a_request_or_releases_custody() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app.sessions.begin_submission(id, "pending".into()).unwrap();
    started(&mut app, &owner, 7);
    app.dispatch_intent(UiIntent::Stop).unwrap();
    assert!(!app.selected().transcript.cancel_requested);
    assert!(app
        .selected()
        .transcript
        .status
        .contains("stop wasn't sent"));
    assert!(
        app.selected()
            .blockers(app.selected().workbench.blockers())
            .live
    );
}

#[test]
fn sparse_snapshot_tail_at_floor_is_not_dropped_and_terminal_cannot_be_downgraded() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app.sessions.begin_submission(id, "ask".into()).unwrap();
    app.sessions
        .admit(
            &owner,
            RunTicket {
                run_id: "run".into(),
                chat_id: 7,
                accepted_sequence: 5,
            },
        )
        .unwrap();
    let ticket = app.selected().run().unwrap().ticket.clone();
    for (sequence, event) in [
        (
            3,
            AgentEvent::ThinkingDelta {
                text: "unfinished tail".into(),
            },
        ),
        (
            5,
            AgentEvent::AssistantDelta {
                text: "unfinished answer".into(),
            },
        ),
        (6, AgentEvent::RunCompleted),
    ] {
        app.apply_runtime_envelope(RuntimeEnvelope {
            owner: owner.clone(),
            payload: RuntimeEvent::SequencedAgent(
                owner.request_generation,
                ticket.clone(),
                SequencedAgentEvent { sequence, event },
            ),
        })
        .unwrap();
    }
    let before = screen(&mut app, 120, 36);
    assert!(before.contains("unfinished answer"));
    app.apply_runtime_envelope(RuntimeEnvelope {
        owner: owner.clone(),
        payload: RuntimeEvent::Failed(owner.request_generation, "late read error".into()),
    })
    .unwrap();
    assert_eq!(
        app.selected().run().unwrap().ending,
        Some(RunEnding::Completed)
    );
    assert_eq!(screen(&mut app, 120, 36), before);
}

#[test]
fn production_shell_resize_preserves_anchor_and_unicode_editor_at_tiny_sizes() {
    let mut app = app();
    app.selected_mut()
        .transcript
        .transcript
        .upsert_entry(entry(1, "assistant", &"0123456789界e\u{301}\n".repeat(200)))
        .unwrap();
    paste(&mut app, "kept 👩‍💻");
    screen(&mut app, 186, 46);
    key(&mut app, KeyCode::PageUp, KeyModifiers::NONE);
    screen(&mut app, 186, 46);
    let anchor = app.selected().reading;
    assert!(matches!(anchor, ReadingPosition::Anchored { .. }));
    for (width, height) in [(120, 36), (80, 24), (13, 7), (3, 2), (1, 1)] {
        screen(&mut app, width, height);
        assert_eq!(app.selected().reading, anchor);
        assert_eq!(app.selected().editor.text(), "kept 👩‍💻");
    }
    key(&mut app, KeyCode::End, KeyModifiers::NONE);
    assert_eq!(app.selected().reading, ReadingPosition::FollowLatest);
}

#[test]
fn workspace_real_callbacks_default_closed_narrow_focus_and_resize_retained() {
    let mut app = app();
    let id = app.selected_id();
    let owner = app.sessions.begin_submission(id, "ask".into()).unwrap();
    started(&mut app, &owner, 7);
    let session = app.selected().session().clone();
    app.selected_mut()
        .workbench
        .mount(&session, 7, "fixture-project", id)
        .unwrap();
    assert!(
        !app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .projection()
            .open
    );
    paste(&mut app, "composer draft");
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Subagents))
        .unwrap();
    assert!(screen(&mut app, 186, 46).contains("Subagents"));
    // Ctrl+C is consumed by the real pane, never a composer clear/run stop.
    key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(app.selected().editor.text(), "composer draft");
    assert!(!app.selected().transcript.cancel_requested);
    key(
        &mut app,
        KeyCode::PageDown,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    let split = app
        .selected()
        .workbench
        .pane
        .as_ref()
        .unwrap()
        .projection()
        .split_percent;
    assert_eq!(split, 56);
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))
        .unwrap();
    assert!(screen(&mut app, 80, 24).contains("Editor"));
    key(&mut app, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(app.selected().transcript.focus, FocusTarget::Composer);
    assert_eq!(
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .projection()
            .split_percent,
        split
    );
    assert!(
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .projection()
            .open
    );
    assert!(
        screen(&mut app, 80, 24).contains("composer draft"),
        "narrow focus exposes chat without closing the workspace"
    );
    key(&mut app, KeyCode::Right, KeyModifiers::CONTROL);
    assert!(screen(&mut app, 80, 24).contains("Editor"));
}

#[test]
fn quit_guard_checks_closed_unknown_admission_and_unavailable_memory_is_request_free() {
    let mut app = app();
    paste(&mut app, "/memory secret-query");
    let id = app.selected_id();
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        app.selected().transcript.status,
        "Couldn't load the memories."
    );
    assert!(app.pipes.is_empty());
    assert!(app.selected().pending().is_none());
    app.sessions.begin_submission(id, "unknown".into()).unwrap();
    app.dispatch_intent(UiIntent::CloseTab(id)).unwrap();
    key(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
    assert!(!app.guarded_quit());
}

#[test]
fn composer_project_for_saved_chat_uses_captured_connection_and_acknowledged_owner() {
    let (ack, wait) = std::sync::mpsc::channel();
    let daemon = Loopback::new(move |route, body| match route {
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/conversations/transcript" => json(serde_json::json!({
            "entries":[],"next_before":null,"project":null
        })),
        "/api/workspaces/list" => json(serde_json::json!([
            {"id":"registered-id","label":"Garden","path":"/work/garden"}
        ])),
        "/api/projects/open" => {
            assert_eq!(
                *body,
                serde_json::json!({"target":{"Registered":"registered-id"},"chat_id":7})
            );
            wait.recv_timeout(std::time::Duration::from_secs(8))
                .unwrap();
            opened_garden(body, "registered-id")
        }
        _ => json(serde_json::Value::Null),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.dispatch_intent(UiIntent::OpenChat(7)).unwrap();
    pump(&mut app, |app| app.selected().snapshot_loaded());
    paste(&mut app, "keep this draft");
    app.selected_mut()
        .context
        .attachments
        .push("kept-file".into());
    let tab = app.selected_id();
    key(&mut app, KeyCode::Char('p'), KeyModifiers::CONTROL);
    paste(&mut app, "Choose project");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .palette
            .rows()
            .iter()
            .any(|row| row.label == "Garden")
    });
    let owner = app.selected().transcript.picker_owner.clone().unwrap();
    assert_eq!(owner.source_chat, 7);
    assert_eq!(owner.session.context().runtime_id, Loopback::RUNTIME_ID);
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |_| daemon.count("/api/projects/open") == 1);
    assert!(app.selected().chat_project.is_none());
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    ack.send(()).unwrap();
    pump(&mut app, |app| {
        app.sessions
            .get(tab)
            .unwrap()
            .effective_project()
            .as_deref()
            == Some("registered-id")
    });
    let original = app.sessions.get(tab).unwrap();
    assert_eq!(original.chat_id(), 7);
    assert_eq!(
        original.session().context().runtime_id,
        Loopback::RUNTIME_ID
    );
    assert_eq!(original.editor.text(), "keep this draft");
    assert_eq!(original.context.attachments, ["kept-file"]);
    assert!(app.selected().editor.is_empty());
    assert!(app.selected().chat_project.is_none());
    assert_eq!(daemon.count("/api/workspaces/list"), 1);
}

#[test]
fn composer_project_for_unsent_draft_uses_registered_identity_on_its_machine() {
    let daemon = Loopback::new(|route, body| match route {
        "/api/workspaces/list" => json(serde_json::json!([
            {"id":"opaque-id","label":"Garden","path":"/work/garden"}
        ])),
        "/api/projects/open" => {
            assert_eq!(
                *body,
                serde_json::json!({"target":{"Registered":"opaque-id"},"chat_id":null})
            );
            opened_garden(body, "opaque-id")
        }
        _ => json(serde_json::Value::Null),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    paste(&mut app, "unsent café");
    app.selected_mut()
        .context
        .attachments
        .push("kept-file".into());
    let tab = app.selected_id();
    app.handle_command("/project").unwrap();
    pump(&mut app, |app| {
        app.selected()
            .transcript
            .palette
            .rows()
            .iter()
            .any(|row| row.label == "Garden")
    });
    let owner = app.selected().transcript.picker_owner.clone().unwrap();
    assert_eq!(owner.source_chat, 0);
    assert_eq!(owner.session.context().runtime_id, Loopback::RUNTIME_ID);
    paste(&mut app, "/work/garden");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.selected().effective_project().as_deref() == Some("opaque-id")
    });
    assert_eq!(daemon.count("/api/projects/open"), 1);
    assert_eq!(app.selected_id(), tab);
    assert_eq!(app.selected().chat_id(), 0);
    assert_eq!(app.selected().editor.text(), "unsent café");
    assert_eq!(app.selected().context.attachments, ["kept-file"]);
}

// Explicit loopback service: scoped synthetic public DTOs, never installed data.
struct Loopback {
    origin: String,
    requests: std::sync::Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for Loopback {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            if let Err(panic) = thread.join() {
                // Preserve the test's original failure during unwinding.
                if !std::thread::panicking() {
                    std::panic::resume_unwind(panic);
                }
            }
        }
    }
}
impl Loopback {
    // The SAME synthetic DTO connection identity, never backend authority.
    const RUNTIME_ID: &'static str = "1234567890abcdef1234567890abcdef";
    fn new(
        mut script: impl FnMut(&str, &serde_json::Value) -> (u16, Vec<u8>, bool) + Send + 'static,
    ) -> Self {
        use std::io::Read;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::spawn(move || {
            'serve: while !stopped.load(std::sync::atomic::Ordering::SeqCst) {
                let (mut socket, _) = match listener.accept() {
                    Ok(value) => value,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        continue;
                    }
                    Err(error) => panic!("{error}"),
                };
                socket
                    .set_read_timeout(Some(std::time::Duration::from_secs(3)))
                    .unwrap();
                let mut bytes = Vec::new();
                let mut chunk = [0u8; 4096];
                let header_end = loop {
                    let read = match socket.read(&mut chunk) {
                        Ok(0) => continue 'serve, // cancelled before a complete request
                        Ok(read) => read,
                        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {
                            continue 'serve;
                        }
                        Err(error) => panic!("fixture request headers: {error}"),
                    };
                    bytes.extend_from_slice(&chunk[..read]);
                    if let Some(index) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                        break index + 4;
                    }
                };
                let header = String::from_utf8_lossy(&bytes[..header_end]);
                let route = header
                    .lines()
                    .next()
                    .unwrap()
                    .split_whitespace()
                    .nth(1)
                    .unwrap()
                    .to_owned();
                let length = header
                    .lines()
                    .find_map(|line| {
                        line.split_once(':')
                            .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                while bytes.len() < header_end + length {
                    let read = match socket.read(&mut chunk) {
                        Ok(0) => continue 'serve,
                        Ok(read) => read,
                        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {
                            continue 'serve;
                        }
                        Err(error) => panic!("fixture request body: {error}"),
                    };
                    bytes.extend_from_slice(&chunk[..read]);
                }
                let body = serde_json::from_slice(&bytes[header_end..header_end + length])
                    .unwrap_or(serde_json::Value::Null);
                recorded.lock().unwrap().push((route.clone(), body.clone()));
                let (status, body, stream) = script(&route, &body);
                if status == 0 {
                    continue;
                } // intentionally lose a processed response
                let kind = if stream {
                    "application/stream+json"
                } else {
                    "application/json"
                };
                // The client may cancel a view read during tab changes or runtime
                // teardown. A disconnected peer is not a fixture server failure;
                // required admissions/effects are still checked by each test.
                let response = format!(
                    "HTTP/1.1 {status} fixture\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                if let Err(error) = socket
                    .write_all(response.as_bytes())
                    .and_then(|_| socket.write_all(&body))
                {
                    assert!(
                        matches!(
                            error.kind(),
                            std::io::ErrorKind::BrokenPipe | std::io::ErrorKind::ConnectionReset
                        ),
                        "fixture response {route}: {error}"
                    );
                }
            }
        });
        Self {
            origin,
            requests,
            stop,
            thread: Some(thread),
        }
    }
    fn count(&self, route: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(path, _)| path == route)
            .count()
    }
    fn app(&self, runtime: &tokio::runtime::Runtime) -> TuiApp {
        let mut app = app();
        let mut context = app.state.connection.context().clone();
        context.runtime_id = Self::RUNTIME_ID.into();
        let session = Session::new(
            HttpConnection::new(&self.origin, "fixture-only")
                .unwrap()
                .into(),
            context,
        );
        app = TuiApp::new(TuiState {
            connection: session,
            runtime: Some(runtime.handle().clone()),
            ..app.state
        });
        app
    }
}
fn json(value: serde_json::Value) -> (u16, Vec<u8>, bool) {
    (200, serde_json::to_vec(&value).unwrap(), false)
}
fn opened_garden(body: &serde_json::Value, id: &str) -> (u16, Vec<u8>, bool) {
    json(serde_json::json!({
        "target": body["target"],
        "chat_id": body["chat_id"],
        "selection": {
            "record": {"id": 1, "title": "Garden", "location": "/work/garden"},
            "directory": {"id": id, "label": "Garden", "path": "/work/garden", "record_id": 1}
        }
    }))
}
fn original_admission(body: &serde_json::Value, run: &str, chat: i64) -> (u16, Vec<u8>, bool) {
    use kanto_contracts::runs::{submissions::*, StartedAgentRun};
    let submitted: SubmitComposerRun = serde_json::from_value(body["submitted"].clone()).unwrap();
    assert!(submitted.reference.is_valid());
    assert_eq!(submitted.reference.runtime_id, Loopback::RUNTIME_ID);
    assert!(submitted.composer_draft.is_none());
    json(
        serde_json::to_value(ComposerAdmission {
            receipt: ComposerSubmissionReceipt {
                reference: submitted.reference,
                run: StartedAgentRun {
                    run_id: run.into(),
                    chat_id: chat,
                    title: "fixture".into(),
                },
                user_message_id: 1,
                accepted_at: 1,
                draft: ComposerDraftDisposition::NotSubmitted,
            },
            startup: ComposerStartup::BoundaryReturned,
        })
        .unwrap(),
    )
}
fn canonical_user(body: &serde_json::Value, prompt: &str) -> (u16, Vec<u8>, bool) {
    let request: TranscriptRequest = serde_json::from_value(body["request"].clone()).unwrap();
    assert!(request.valid());
    assert_eq!(request.chat_id, 7);
    json(
        serde_json::to_value(TranscriptPage {
            started_by: None,
            bot_ids: Vec::new(),
            running_since: None,
            project: None,
            seen_through: None,
            entries: if request.through > 0 {
                vec![entry(1, "user", prompt)]
            } else {
                vec![]
            },
            next_before: None,
        })
        .unwrap(),
    )
}
fn stream_frame(sequence: i64, event: AgentEvent) -> Vec<u8> {
    crate::app::tests::stream_frame(SequencedAgentEvent { sequence, event })
}
fn pump(app: &mut TuiApp, done: impl Fn(&TuiApp) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    while !done(app) {
        app.drain_runtime_events().unwrap();
        assert!(std::time::Instant::now() < deadline, "fixture timeout");
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

#[test]
fn returning_to_a_chat_reloads_expired_initial_history_before_allowing_send() {
    use std::sync::mpsc;
    use std::time::Duration;

    let timeout = Duration::from_secs(8);
    let (requested, old_request) = mpsc::channel();
    let (release_old, release) = mpsc::channel();
    let mut loads = 0;
    let daemon = Loopback::new(move |path, body| match path {
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/app/chat/runtime/load" => {
            std::thread::sleep(std::time::Duration::from_millis(30));
            json(
                serde_json::to_value(
                    kanto_contracts::conversations::sessions::ChatRuntimeSelection {
                        chat_id: 7,
                        agent_id: "saved-agent".into(),
                        provider_id: "saved-provider".into(),
                        model_id: "saved-model".into(),
                        thinking_variant: Default::default(),
                        access_scope: None,
                        model_selection: None,
                        worktree: Some("/fixture/project-worktree".into()),
                    },
                )
                .unwrap(),
            )
        }
        "/api/agent/run/active" => json(serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => {
            assert_eq!(
                body["submitted"]["intent"]["worktree"],
                "/fixture/project-worktree"
            );
            original_admission(body, "continued-run", 7)
        }
        "/api/conversations/transcript" => {
            let mut page = TranscriptPage {
                started_by: None,
                bot_ids: Vec::new(),
                running_since: None,
                project: None,
                seen_through: None,
                next_before: None,
                entries: Vec::new(),
            };
            if body["request"]["through"] != 0 {
                if body["request"]["before"] == 2 {
                    page.entries.push(entry(1, "user", "older history"));
                } else {
                    loads += 1;
                    if loads == 1 {
                        requested.send(()).unwrap();
                        release.recv_timeout(timeout).unwrap();
                        return canonical_user(body, "stale history");
                    }
                    assert_eq!(loads, 2);
                    let limit = i64::from(kanto_contracts::conversations::transcript::PAGE_SIZE);
                    page.entries = (2..=limit + 1)
                        .map(|id| {
                            entry(
                                id,
                                "user",
                                if id == 2 { "fresh history" } else { "history" },
                            )
                        })
                        .collect();
                    page.next_before = Some(2);
                }
            }
            json(serde_json::to_value(page).unwrap())
        }
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    app.open_chat(7).unwrap();
    let id = app.selected_id();
    old_request.recv_timeout(timeout).unwrap();
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    release_old.send(()).unwrap();

    let deadline = std::time::Instant::now() + timeout;
    loop {
        let completion = app
            .receiver
            .recv_timeout(deadline.saturating_duration_since(std::time::Instant::now()))
            .unwrap();
        let stale = if let Completion::Snapshot(owner, result) = &completion {
            assert_eq!(owner.tab, id);
            let snapshot = result.as_ref().unwrap();
            assert_eq!(
                snapshot.snapshot().history.entries[0].message.content,
                "stale history"
            );
            true
        } else {
            false
        };
        app.apply_completion(completion).unwrap();
        if stale {
            break;
        }
    }
    assert!(!app.sessions.get(id).unwrap().snapshot_loaded());
    app.dispatch_intent(UiIntent::ActivateTab(id)).unwrap();
    paste(&mut app, "keep my draft");
    assert!(!app.send_message().unwrap());
    assert_eq!(app.selected().editor.text(), "keep my draft");
    assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 0);
    pump(&mut app, |app| app.selected().snapshot_loaded());
    assert_eq!(
        app.selected().saved_runtime.as_ref().unwrap().model_id,
        "saved-model"
    );
    assert!(app.selected().transcript.content.contains_key(&2));
    let messages = user_messages(&app.selected().transcript);
    assert!(messages.iter().any(|text| text == "fresh history"));
    assert!(!messages.iter().any(|text| text == "stale history"));
    assert_eq!(app.selected().editor.text(), "keep my draft");
    app.selected_mut().set_title("Named chat".into());
    app.load_older().unwrap();
    assert!(app.selected().transcript.history_pending);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.selected().pending().is_some());
    pump(&mut app, |app| {
        app.selected()
            .run()
            .is_some_and(|run| run.ticket.run_id == "continued-run")
    });
    assert_eq!(app.selected().title(), "Named chat");
}

#[test]
fn production_enter_freezes_pins_and_routes_admission_and_terminal_to_hidden_origin() {
    let daemon = Loopback::new(|path, body| match path {
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/app/runtime/default/load" => {
            std::thread::sleep(std::time::Duration::from_millis(30));
            json(serde_json::Value::Null)
        }
        "/api/v3/agent/composer/submit" => original_admission(body, "captured-run", 7),
        kanto_contracts::daemon::observation::RUN_SNAPSHOT => {
            assert_eq!(body["run_id"], "captured-run");
            json(
                serde_json::json!({"run_id":"captured-run","chat_id":7,"status":"completed","mode":"build","snapshot_sequence":2,"transcript_message_id":1,"replay_after":0}),
            )
        }
        "/api/conversations/transcript" => canonical_user(body, "send through Enter"),
        kanto_contracts::daemon::observation::RUN_EVENTS => {
            assert_eq!(body["run_id"], "captured-run");
            assert_eq!(body["after_sequence"], 0);
            (
                200,
                [
                    stream_frame(
                        1,
                        AgentEvent::AssistantDelta {
                            text: "origin answer".into(),
                        },
                    ),
                    stream_frame(2, AgentEvent::RunCompleted),
                ]
                .concat(),
                true,
            )
        }
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    paste(&mut app, "send through Enter");
    app.selected_mut().context.selected_access =
        Some(kanto_contracts::runs::access::AccessScope::ReadOnly);
    app.selected_mut().context.attachments = vec!["captured-custody".into()];
    app.selected_mut().context.bot = Some("durable-bot".into());
    app.selected_mut().context.agent = Some("main-profile".into());
    app.selected_mut().context.provider = Some("captured-provider".into());
    app.selected_mut().context.account = Some("captured-account".into());
    app.selected_mut().context.model = Some("exact-model/version".into());
    let id = app.selected_id();
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    app.selected_mut().context.selected_access =
        Some(kanto_contracts::runs::access::AccessScope::FullAccess);
    app.selected_mut()
        .context
        .attachments
        .push("new-pin".into());
    app.selected_mut().context.agent = Some("next-profile".into());
    app.selected_mut().context.model = Some("next-model".into());
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    let selected = app.selected_id();
    paste(&mut app, "another owner");
    pump(&mut app, |app| {
        app.sessions
            .get(id)
            .unwrap()
            .run()
            .is_some_and(|run| run.ending == Some(RunEnding::Completed))
    });
    assert_eq!(app.selected_id(), selected);
    assert_eq!(app.selected().editor.text(), "another owner");
    let requests = daemon.requests.lock().unwrap();
    let starts = requests
        .iter()
        .filter(|(route, _)| route == "/api/v3/agent/composer/submit")
        .collect::<Vec<_>>();
    assert_eq!(starts.len(), 1);
    let submitted: kanto_contracts::runs::submissions::SubmitComposerRun =
        serde_json::from_value(starts[0].1["submitted"].clone()).unwrap();
    assert_eq!(
        submitted.intent.access_scope,
        kanto_contracts::runs::access::AccessScope::ReadOnly
    );
    assert_eq!(submitted.intent.prompt, "send through Enter");
    assert_eq!(submitted.intent.attachment_ids, ["captured-custody"]);
    assert_eq!(submitted.intent.bot_id.as_deref(), Some("durable-bot"));
    assert_eq!(submitted.intent.agent_id.as_deref(), Some("main-profile"));
    assert_eq!(
        submitted.intent.preferred_provider_id.as_deref(),
        Some("captured-provider")
    );
    assert_eq!(
        submitted.intent.preferred_account_id.as_deref(),
        Some("captured-account")
    );
    assert_eq!(
        submitted.intent.preferred_model_id.as_deref(),
        Some("exact-model/version")
    );
    assert!(!requests.iter().any(|(route, _)| matches!(
        route.as_str(),
        "/api/v2/agent/run/start" | "/api/agent/run/inspect" | "/api/agent/run/active"
    )));
    assert_eq!(
        user_messages(&app.sessions.get(id).unwrap().transcript),
        ["send through Enter"],
        "the canonical admitted user row must replace, not duplicate, the sent message"
    );
    drop(requests);
    assert_eq!(
        app.sessions.get(id).unwrap().context.attachments,
        ["captured-custody", "new-pin"]
    );
    app.dispatch_intent(UiIntent::ActivateTab(id)).unwrap();
    assert!(screen(&mut app, 186, 46).contains("origin answer"));
}

#[test]
fn production_goal_continuation_freezes_original_choices_and_never_consumes_newer_hidden_draft() {
    let daemon = Loopback::new(|path, body| match path {
        "/api/conversations/todos" => json(serde_json::json!([])),
        "/api/conversations/goal/create" => {
            std::thread::sleep(std::time::Duration::from_millis(30));
            json(serde_json::json!({"chat_id":7,"revision":1,"value":body["value"]}))
        }
        "/api/app/runtime/default/load"
        | "/api/app/chat/runtime/load"
        | "/api/conversations/access" => json(serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => original_admission(body, "captured-run", 7),
        kanto_contracts::daemon::observation::RUN_SNAPSHOT => {
            assert_eq!(body["run_id"], "captured-run");
            json(
                serde_json::json!({"run_id":"captured-run","chat_id":7,"status":"completed","mode":"build","snapshot_sequence":1,"transcript_message_id":1,"replay_after":0}),
            )
        }
        "/api/conversations/transcript" => canonical_user(body, "Ship safely"),
        kanto_contracts::daemon::observation::RUN_EVENTS => {
            assert_eq!(body["run_id"], "captured-run");
            assert_eq!(body["after_sequence"], 0);
            (200, stream_frame(1, AgentEvent::RunCompleted), true)
        }
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    paste(&mut app, "/goal Ship safely");
    app.selected_mut().context.selected_access =
        Some(kanto_contracts::runs::access::AccessScope::ReadOnly);
    app.selected_mut().context.attachments = vec!["original-custody".into()];
    app.selected_mut().context.bot = Some("original-durable-bot".into());
    app.selected_mut().context.agent = Some("original-agent-profile".into());
    app.selected_mut().context.provider = Some("original-provider".into());
    app.selected_mut().context.account = Some("original-account".into());
    app.selected_mut().context.model = Some("original-model".into());
    let protocol = kanto_contracts::providers::catalog::ModelProtocol::OpenAiResponses;
    let original_pin = ModelPin {
        provider_id: "original-provider".into(),
        account_id: "original-account".into(),
        model_id: "original-model".into(),
        catalog_revision: 1,
        protocol,
    };
    app.selected_mut().transcript.model_pin = Some(original_pin.clone());
    let id = app.selected_id();
    let address = &app.selected().editor as *const _;
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    app.selected_mut().editor.clear();
    paste(&mut app, "next draft 界👩‍💻");
    app.selected_mut().context.selected_access =
        Some(kanto_contracts::runs::access::AccessScope::FullAccess);
    app.selected_mut()
        .context
        .attachments
        .push("later-custody".into());
    app.selected_mut().context.agent = Some("later-agent-profile".into());
    app.selected_mut().context.model = Some("later-model".into());
    app.selected_mut().transcript.model_pin = Some(ModelPin {
        model_id: "later-model".into(),
        ..original_pin
    });
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    let selected = app.selected_id();
    assert_ne!(selected, id);
    paste(&mut app, "other owner");
    pump(&mut app, |app| {
        app.sessions
            .get(id)
            .unwrap()
            .run()
            .is_some_and(|run| run.ending == Some(RunEnding::Completed))
    });
    assert_eq!(app.selected_id(), selected);
    assert_eq!(app.selected().editor.text(), "other owner");
    let requests = daemon.requests.lock().unwrap();
    let starts = requests
        .iter()
        .filter(|(route, _)| route == "/api/v3/agent/composer/submit")
        .collect::<Vec<_>>();
    assert_eq!(starts.len(), 1);
    let submitted: kanto_contracts::runs::submissions::SubmitComposerRun =
        serde_json::from_value(starts[0].1["submitted"].clone()).unwrap();
    assert_eq!(submitted.intent.chat_id, 7);
    assert_eq!(submitted.intent.mode, AgentRunMode::Plan);
    assert_eq!(submitted.intent.prompt, "Ship safely");
    assert_eq!(
        submitted.intent.model_selection,
        Some(kanto_contracts::providers::pools::ModelSelection::Direct {
            provider_id: "original-provider".into(),
            account_id: "original-account".into(),
            model_id: "original-model".into(),
            protocol,
        })
    );
    assert_eq!(
        submitted.intent.access_scope,
        kanto_contracts::runs::access::AccessScope::ReadOnly
    );
    assert_eq!(submitted.intent.attachment_ids, ["original-custody"]);
    assert_eq!(
        submitted.intent.bot_id.as_deref(),
        Some("original-durable-bot")
    );
    assert_eq!(
        submitted.intent.agent_id.as_deref(),
        Some("original-agent-profile")
    );
    assert_eq!(
        submitted.intent.preferred_provider_id.as_deref(),
        Some("original-provider")
    );
    assert_eq!(
        submitted.intent.preferred_account_id.as_deref(),
        Some("original-account")
    );
    assert_eq!(
        submitted.intent.preferred_model_id.as_deref(),
        Some("original-model")
    );
    assert!(!requests.iter().any(|(route, _)| matches!(
        route.as_str(),
        "/api/v2/agent/run/start" | "/api/agent/run/inspect" | "/api/agent/run/active"
    )));
    drop(requests);
    app.dispatch_intent(UiIntent::ActivateTab(id)).unwrap();
    assert_eq!(&app.selected().editor as *const _, address);
    assert_eq!(app.selected().editor.text(), "next draft 界👩‍💻");
    assert_eq!(
        app.selected().context.attachments,
        ["original-custody", "later-custody"]
    );
    assert_eq!(
        app.selected().context.selected_access,
        Some(kanto_contracts::runs::access::AccessScope::FullAccess)
    );
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(app.selected().editor.is_empty());
}

#[test]
fn slash_filter_runs_a_command_or_completes_without_sending() {
    let mut app = app();
    paste(&mut app, "/sett");
    assert_eq!(
        app.selected().transcript.palette.rows()[0].label,
        "/settings"
    );
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.selected().transcript.settings.visible());
    assert!(app.selected().editor.is_empty());

    let mut plan = self::app();
    paste(&mut plan, "/pl");
    key(&mut plan, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(plan.selected().editor.text(), "/plan ");
    assert!(plan.selected().pending().is_none() && plan.selected().run().is_none());
    key(&mut plan, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(plan.selected().editor.text(), "/pl");
    key(&mut plan, KeyCode::Char('a'), KeyModifiers::NONE);
    key(&mut plan, KeyCode::Tab, KeyModifiers::NONE);
    assert_eq!(plan.selected().editor.text(), "/plan ");
    assert_eq!(plan.selected().editor.cursor_byte(), 6);
}

#[test]
fn prompt_history_only_replaces_an_empty_draft_or_an_unedited_recall() {
    let mut app = app();
    let chat = app.selected_mut();
    for (id, role, text) in [
        (1, "user", "First prompt"),
        (2, "assistant", "The answer"),
        (3, "user", "Second prompt"),
    ] {
        chat.transcript
            .transcript
            .upsert_entry(entry(id, role, text))
            .unwrap();
    }
    for (older, expected) in [
        (true, "Second prompt"),
        (true, "First prompt"),
        (false, "Second prompt"),
        (false, ""),
    ] {
        assert_eq!(chat.recall_prompt(older), Some(true));
        assert_eq!(chat.editor.text(), expected);
    }
    chat.editor.insert("Keep this draft");
    assert_eq!(chat.recall_prompt(true), None);
    assert_eq!(chat.recall_prompt(false), None);
    assert_eq!(chat.editor.text(), "Keep this draft");
}

#[test]
fn slash_exact_enter_uses_the_mounted_goal_parser() {
    let daemon = Loopback::new(|path, _| match path {
        "/api/conversations/goal" => {
            json(serde_json::json!({"chat_id":7,"revision":2,"value":"saved goal\nnext step"}))
        }
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let owner = app
        .sessions
        .capture_request(app.selected_id(), RequestKind::Mutation)
        .unwrap();
    app.sessions.bind_goal(&owner, 7).unwrap();
    app.sessions.finish_request(&owner).unwrap();
    for c in "/goal".chars() {
        key(&mut app, KeyCode::Char(c), KeyModifiers::NONE);
    }
    assert!(app.selected().transcript.palette.is_open());
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.selected().transcript.status == "Goal loaded."
    });
    let (lines, _) = app.selected().transcript.read_surface.as_ref().unwrap();
    let text: Vec<_> = lines.iter().map(|line| line.line.to_string()).collect();
    assert!(text.iter().any(|line| line == "saved goal"));
    assert!(text.iter().any(|line| line == "next step"));
    assert_eq!(daemon.count("/api/conversations/goal"), 1);
    assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 0);
    assert!(app.selected().editor.is_empty());
}

#[test]
fn slash_advertised_extra_completions_insert_without_opening_controls() {
    for name in [
        "/settings",
        "/help",
        "/remote",
        "/mcp",
        "/skills",
        "/memory",
        "/plan",
        "/goal",
        "/projects",
        "/stop",
    ] {
        let mut app = app();
        app.selected_mut().transcript.running = name == "/stop";
        paste(&mut app, name);
        assert!(app
            .selected()
            .transcript
            .palette
            .rows()
            .iter()
            .any(|row| row.label == name));
        key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
        assert_eq!(app.selected().editor.text(), format!("{name} "));
        assert!(!app.selected().transcript.palette.is_open());
        assert_eq!(app.selected().transcript.status, "idle");
        assert!(app.selected().pending().is_none() && app.selected().run().is_none());
    }
}

#[test]
fn slash_escape_suppresses_suggestions_until_the_draft_changes() {
    let mut app = app();
    paste(&mut app, "/g");
    assert!(screen(&mut app, 160, 48).contains("[objective | --clear | --forget]"));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    for code in [KeyCode::Left, KeyCode::Right, KeyCode::Tab] {
        key(&mut app, code, KeyModifiers::NONE);
        assert!(!app.selected().transcript.palette.is_open());
    }
    key(&mut app, KeyCode::Char('o'), KeyModifiers::NONE);
    assert!(app.selected().transcript.palette.is_open());
    assert_eq!(app.selected().editor.text(), "/go");
}

#[test]
fn saved_goal_conflict_and_lost_reply_allow_read_only_recovery() {
    for status in [409, 0] {
        let daemon = Loopback::new(move |path, _| match path {
            "/api/conversations/goal" => {
                json(serde_json::json!({"chat_id":7,"revision":2,"value":"saved goal"}))
            }
            "/api/conversations/goal/save" => (status, b"null".to_vec(), false),
            _ => (404, b"null".to_vec(), false),
        });
        let runtime = runtime();
        let mut app = daemon.app(&runtime);
        let id = app.selected_id();
        let owner = app
            .sessions
            .capture_request(id, RequestKind::Mutation)
            .unwrap();
        app.sessions.bind_goal(&owner, 7).unwrap();
        app.sessions.finish_request(&owner).unwrap();
        app.handle_command("/goal requested goal").unwrap();
        pump(&mut app, |app| {
            app.selected().transcript.status
                == if status == 409 {
                    "Couldn't save the goal."
                } else {
                    runs::GOAL_UNCONFIRMED
                }
        });
        assert_eq!(app.selected().transcript.goal_pending, status == 0);
        app.selected_mut().editor.set("/goal ");
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        pump(&mut app, |app| {
            app.selected().transcript.status == "Goal loaded."
        });
        let transcript = &app.selected().transcript;
        let (lines, _) = transcript.read_surface.as_ref().unwrap();
        assert!(lines
            .iter()
            .any(|line| line.line.to_string() == "saved goal"));
        assert!(!transcript.goal_pending);
        assert!(
            !app.selected()
                .blockers(app.selected().workbench.blockers())
                .pending_effect
        );
        assert_eq!(daemon.count("/api/conversations/goal/save"), 1);
    }
}

#[test]
fn production_unknown_goal_keeps_effect_custody_and_blocks_duplicate_command_without_a_run() {
    let runtime = runtime();
    for text in ["/goal --forget", " /goal  --forget ", "/goal\t--forget"] {
        let daemon = Loopback::new(|path, _| match path {
            "/api/conversations/goal/create" => (0, Vec::new(), false),
            _ => (404, b"null".to_vec(), false),
        });
        let mut app = daemon.app(&runtime);
        paste(&mut app, "/goal retained goal");
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        pump(&mut app, |app| {
            app.selected()
                .transcript
                .status
                .contains("Couldn't confirm the goal was saved")
        });
        assert!(app.selected().transcript.goal_pending);
        app.dispatch_intent(UiIntent::Send).unwrap();
        assert_eq!(daemon.count("/api/conversations/goal/create"), 1);
        assert_eq!(daemon.count("/api/v2/agent/run/start"), 0);
        assert!(
            app.selected()
                .blockers(app.selected().workbench.blockers())
                .pending_effect
        );
        assert_eq!(app.selected().editor.text(), "/goal retained goal");

        app.selected_mut().editor.set(text);
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.selected().transcript.goal_pending);
        assert!(app.selected().transcript.unknown_goal.is_none());
        assert!(app.selected().editor.is_empty());

        // The same option is also read-only with no unconfirmed write.
        app.selected_mut().editor.set(text);
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(!app.selected().transcript.goal_pending);
        assert_eq!(
            app.selected().transcript.status,
            "No unconfirmed new goal to forget."
        );
        app.selected_mut().editor.set("");
        assert!(app.guarded_quit());
        assert_eq!(daemon.count("/api/conversations/goal/create"), 1);
    }
}

#[test]
fn transport_loss_retries_once_then_keeps_the_uncertain_send_and_newer_draft() {
    for status in [0, 503] {
        let daemon = Loopback::new(move |path, body| match path {
            "/api/app/runtime/default/load" => json(serde_json::Value::Null),
            "/api/v3/agent/composer/submit" => {
                let submitted: kanto_contracts::runs::submissions::SubmitComposerRun =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                assert!(submitted.reference.is_valid());
                assert_eq!(submitted.intent.prompt, "submitted");
                std::thread::sleep(std::time::Duration::from_millis(25));
                (status, b"null".to_vec(), false)
            }
            "/api/v3/agent/composer/submission/status" => json(
                serde_json::to_value(
                    kanto_contracts::runs::submissions::ComposerSubmissionStatus::NotObserved,
                )
                .unwrap(),
            ),
            _ => (404, b"null".to_vec(), false),
        });
        let runtime = runtime();
        let mut app = daemon.app(&runtime);
        paste(&mut app, "submitted");
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        paste(&mut app, " newer 界👩‍💻");
        pump(&mut app, |app| !app.selected().transcript.running);
        assert_eq!(app.selected().editor.text(), "submitted newer 界👩‍💻");
        assert!(app
            .selected()
            .pending()
            .is_some_and(|receipt| receipt.uncertain));
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        // The uncertain send is observed, never retransmitted.
        assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 1);
        assert_eq!(daemon.count("/api/v3/agent/composer/submission/status"), 3);
        assert_eq!(daemon.count("/api/v2/agent/run/start"), 0);
        assert_eq!(
            daemon.count(kanto_contracts::daemon::observation::RUN_SNAPSHOT),
            0
        );
        key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(app.selected().editor.text(), "submitted");
    }
}

#[test]
fn only_a_definite_initial_refusal_releases_the_submission_without_a_receipt() {
    for (status, lookup_status, definite) in [
        (400, 200, true),
        (400, 0, true),
        (422, 200, true),
        (401, 200, false),
        (403, 200, false),
        (404, 200, false),
        (503, 400, false),
    ] {
        let daemon = Loopback::new(move |path, body| match path {
            "/api/app/runtime/default/load" => json(serde_json::Value::Null),
            "/api/v3/agent/composer/submit" => {
                let submitted: kanto_contracts::runs::submissions::SubmitComposerRun =
                    serde_json::from_value(body["submitted"].clone()).unwrap();
                assert!(submitted.reference.is_valid());
                assert_eq!(submitted.intent.prompt, "submitted");
                std::thread::sleep(std::time::Duration::from_millis(25));
                (status, b"null".to_vec(), false)
            }
            "/api/v3/agent/composer/submission/status" if lookup_status == 200 => json(
                serde_json::to_value(
                    kanto_contracts::runs::submissions::ComposerSubmissionStatus::NotObserved,
                )
                .unwrap(),
            ),
            "/api/v3/agent/composer/submission/status" => (lookup_status, b"null".to_vec(), false),
            _ => (404, b"null".to_vec(), false),
        });
        let runtime = runtime();
        let mut app = daemon.app(&runtime);
        paste(&mut app, "submitted");
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        paste(&mut app, " newer 界👩‍💻");
        pump(&mut app, |app| !app.selected().transcript.running);
        assert_eq!(app.selected().editor.text(), "submitted newer 界👩‍💻");
        if definite {
            assert!(app.selected().pending().is_none());
            assert_eq!(app.selected().transcript.status, runs::SEND_FAILED);
        } else {
            assert!(app
                .selected()
                .pending()
                .is_some_and(|pending| pending.uncertain));
            assert_eq!(
                app.selected().transcript.status,
                "Check the chat before sending again."
            );
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        }
        key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
        assert_eq!(app.selected().editor.text(), "submitted");
        assert_eq!(daemon.count("/api/v3/agent/composer/submit"), 1);
        assert_eq!(daemon.count("/api/v2/agent/run/start"), 0);
    }
}

#[test]
fn production_workspace_path_open_completion_and_dirty_undo_survive_back_and_tab_switch() {
    let daemon = Loopback::new(|path, body| match path {
        "/api/projects/editor/open" => json(
            serde_json::json!({"target":body["target"],"content":"saved source\n","revision":"ab".repeat(32)}),
        ),
        _ => (404, b"null".to_vec(), false),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    let id = app.selected_id();
    let session = app.selected().session().clone();
    app.selected_mut()
        .workbench
        .mount(&session, 7, "fixture-project", id)
        .unwrap();
    enable_fixture_vim(&mut app);
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))
        .unwrap();
    key(&mut app, KeyCode::F(7), KeyModifiers::NONE);
    paste(&mut app, "fixture.rs");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .selected_buffer()
            .is_some()
    });
    let address = app
        .selected()
        .workbench
        .pane
        .as_ref()
        .unwrap()
        .selected_buffer()
        .unwrap() as *const _;
    key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
    paste(&mut app, "edited 👩‍💻");
    assert!(app
        .selected()
        .workbench
        .pane
        .as_ref()
        .unwrap()
        .selected_buffer()
        .unwrap()
        .dirty());
    key(&mut app, KeyCode::Left, KeyModifiers::CONTROL);
    app.sessions.begin_submission(id, "pending".into()).unwrap();
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    app.dispatch_intent(UiIntent::ActivateTab(id)).unwrap();
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))
        .unwrap();
    assert_eq!(
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .selected_buffer()
            .unwrap() as *const _,
        address
    );
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert_eq!(
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .selected_buffer()
            .unwrap()
            .source(),
        "saved source\n"
    );
    assert_eq!(daemon.count("/api/projects/editor/open"), 1);
}

#[test]
fn successful_ui_commands_consume_their_draft_but_unknown_and_failed_commands_keep_it() {
    for command in ["/settings", "/help", "/commands"] {
        let mut app = app();
        app.selected_mut().editor.insert(command);
        app.send_message().unwrap();
        assert!(app.selected().editor.is_empty(), "{command}");
        app.selected_mut().editor.undo();
        assert_eq!(app.selected().editor.text(), command);
    }
    for command in ["/unknown", "/resume nope", "/jobs", "/editor", "/terminal"] {
        let mut app = app();
        app.selected_mut().editor.insert(command);
        app.send_message().unwrap();
        assert_eq!(app.selected().editor.text(), command);
    }
    for command in ["/editor", "/terminal"] {
        let mut app = app();
        let id = app.selected_id();
        let owner = app.sessions.begin_submission(id, "ask".into()).unwrap();
        started(&mut app, &owner, 7);
        let session = app.selected().session().clone();
        app.selected_mut()
            .workbench
            .mount(&session, 7, "fixture-project", id)
            .unwrap();
        app.selected_mut().editor.set(command);
        app.handle_command(command).unwrap();
        assert!(app.selected().workbench.is_open());
        assert!(app.selected().editor.is_empty());
    }
    for (success, edit) in [(true, false), (false, false), (true, true)] {
        let daemon = Loopback::new(move |_, _| {
            if success {
                json(serde_json::json!([]))
            } else {
                (400, b"null".to_vec(), false)
            }
        });
        let runtime = runtime();
        let mut app = daemon.app(&runtime);
        app.selected_mut().editor.insert("/accounts provider");
        app.send_message().unwrap();
        if edit {
            app.selected_mut().editor.insert(" edited");
        }
        pump(&mut app, |app| {
            app.selected().transcript.command_draft.is_none()
        });
        assert_eq!(
            app.selected().editor.text(),
            if edit {
                "/accounts provider edited"
            } else if success {
                ""
            } else {
                "/accounts provider"
            }
        );
    }
}

#[test]
fn open_folder_submits_on_captured_machine_and_waits_for_matching_ack() {
    let (ack, wait) = std::sync::mpsc::channel();
    let daemon = Loopback::new(move |route, body| match route {
        "/api/workspaces/list" => json(serde_json::json!([])),
        "/api/projects/open" => {
            assert_eq!(
                *body,
                serde_json::json!({"target":{"Directory":"/work/garden"},"chat_id":null})
            );
            wait.recv_timeout(std::time::Duration::from_secs(8))
                .unwrap();
            opened_garden(body, "garden")
        }
        _ => json(serde_json::Value::Null),
    });
    let runtime = runtime();
    let mut app = daemon.app(&runtime);
    paste(&mut app, "keep this draft");
    app.selected_mut()
        .context
        .attachments
        .push("kept-file".into());
    app.dispatch_intent(UiIntent::OpenPicker(PickerKind::Projects))
        .unwrap();
    pump(&mut app, |app| {
        !app.selected().transcript.palette.rows().is_empty()
    });
    key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!app.selected().transcript.palette.is_open());
    paste(&mut app, "/work/garden");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    pump(&mut app, |_| daemon.count("/api/projects/open") == 1);
    assert!(app.selected().transcript.folder.is_some());
    assert!(app.selected().chat_project.is_none());
    let stale = app
        .sessions
        .capture_request(app.selected_id(), RequestKind::View)
        .unwrap();
    let wrong = serde_json::from_value(serde_json::json!({"record":null,"directory":{"id":"wrong","label":"Wrong","path":"/work/wrong"}})).unwrap();
    app.apply_completion(Completion::Folder(
        stale,
        picker::ProjectReply::Opened(wrong),
    ))
    .unwrap();
    assert!(app.selected().transcript.folder.is_some());
    assert!(app.selected().chat_project.is_none());
    let tab = app.selected_id();
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    ack.send(()).unwrap();
    pump(&mut app, |app| {
        app.sessions.get(tab).unwrap().transcript.folder.is_none()
    });
    let original = app.sessions.get(tab).unwrap();
    assert_eq!(original.effective_project().as_deref(), Some("garden"));
    assert_eq!(
        original.session().context().runtime_id,
        Loopback::RUNTIME_ID
    );
    assert_eq!(original.editor.text(), "keep this draft");
    assert_eq!(original.context.attachments, ["kept-file"]);
    assert!(app.selected().chat_project.is_none());
}

#[test]
fn open_folder_chooser_and_form_render_and_cancel_without_selection_or_write() {
    let daemon = Loopback::new(|route, _| match route {
        "/api/workspaces/list" => json(serde_json::json!([])),
        _ => json(serde_json::Value::Null),
    });
    let runtime = runtime();
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            let mut app = daemon.app(&runtime);
            app.state.no_color = no_color;
            paste(&mut app, "keep this draft");
            app.selected_mut()
                .context
                .attachments
                .push("kept-file".into());
            let project = app.selected().effective_project();
            app.dispatch_intent(UiIntent::OpenPicker(PickerKind::Projects))
                .unwrap();
            pump(&mut app, |app| {
                !app.selected().transcript.palette.rows().is_empty()
            });
            paste(&mut app, "no matching project");
            assert!(app.selected().transcript.palette.rows().is_empty());
            assert!(screen(&mut app, width, height).contains("Open folder…"));
            key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
            key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            let form = screen(&mut app, width, height);
            for label in [
                "Open directory",
                "On the selected machine",
                "Folder",
                "~/projects/kanto",
                "Cancel",
                "Open",
            ] {
                assert!(form.contains(label), "{width}×{height}: {label}");
            }
            paste(&mut app, "/work/cancelled");
            if no_color {
                key(&mut app, KeyCode::Tab, KeyModifiers::NONE);
                key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
            } else {
                key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
            }
            assert!(app.selected().transcript.folder.is_none());
            assert_eq!(app.selected().effective_project(), project);
            assert_eq!(app.selected().editor.text(), "keep this draft");
            assert_eq!(app.selected().context.attachments, ["kept-file"]);
        }
    }
    assert_eq!(daemon.count("/api/projects/open"), 0);
}

#[test]
fn settings_shortcut_and_palette_open_the_hub_not_model_settings() {
    let mut app = app();
    app.handle_shortcut(ShortcutAction::OpenSettings).unwrap();
    let hub = screen(&mut app, 80, 24);
    assert!(hub.contains("General") && hub.contains("Providers"));
    assert!(!hub.contains("Loading") && !hub.contains("Not loaded"));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    app.handle_shortcut(ShortcutAction::CommandPalette).unwrap();
    paste(&mut app, "app.settings.open");
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let hub = screen(&mut app, 80, 24);
    assert!(hub.contains("General") && hub.contains("Providers"));
}

#[test]
fn command_and_read_only_reference_overlays_render_at_both_terminal_sizes() {
    for (width, height) in [(80, 24), (160, 48)] {
        for no_color in [false, true] {
            for reference in [false, true] {
                let mut app = app();
                app.state.no_color = no_color;
                if reference {
                    key(&mut app, KeyCode::Char('/'), KeyModifiers::CONTROL);
                } else {
                    app.handle_shortcut(ShortcutAction::CommandPalette).unwrap();
                }
                let text = screen(&mut app, width, height);
                assert!(text.contains(if reference {
                    "All shortcuts"
                } else {
                    "Commands"
                }));
                assert!(text.contains(if reference {
                    "Close"
                } else {
                    "Choose Main agent"
                }));
                println!(
                    "overlay {width}x{height} NO_COLOR={no_color} reference={reference}:\n{text}"
                );
                if reference {
                    paste(&mut app, "app.runtime.mainAgent.select");
                    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
                    assert!(app.selected().transcript.palette.is_open());
                    assert!(screen(&mut app, width, height).contains("Choose Main agent"));
                    assert!(app.selected().context.agent.is_none());
                }
            }
        }
    }
}
