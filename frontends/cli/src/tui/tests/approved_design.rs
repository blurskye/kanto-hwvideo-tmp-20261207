//! Approved-design mounted regressions and synthetic, scoped capture inputs.
//! This server serializes public DTOs only: no filesystem, Git, PTY or provider.
use super::*;
mod dust;
mod navigation_keys;
use kanto_contracts::projects::{
    editor::{FileRevision, FileSnapshot, FileTarget, SaveOutcome},
    language::*,
    terminal::*,
};
use kanto_contracts::runs::{
    workers::{Worker, WorkerTree},
    RunLifecycleState, RunPhase,
};
use kanto_frontend_shared::editor::Buffer;
use ratatui::style::{Color, Modifier};

const SOURCE: &str = "pub fn greeting(name: &str) -> String {\n    format!(\"Hello, {name}!\")\n}\n\n#[test]\nfn greets_by_name() {\n    assert_eq!(greeting(\"Kanto\"), \"Hello, Kanto!\");\n}\n";
const UNICODE: &str = "e\u{301}界👩‍💻\tname\r\nsecond line\r\n";
const OPEN: &str = "/api/projects/editor/open";
const TERMINAL_COMMAND: &str = "/api/projects/terminal/command";

fn typed<T: serde::Serialize>(value: T) -> (u16, Vec<u8>, bool) {
    json(serde_json::to_value(value).unwrap())
}
fn fixture_daemon() -> Loopback {
    workbench_daemon(false)
}
fn workbench_daemon(lost_action_replies: bool) -> Loopback {
    // The closure owns disposable simulated terminal snapshots, not a host process.
    let mut terminal: Option<TerminalSnapshot> = None;
    let mut inputs = 0;
    let mut refused_stop = false;
    Loopback::new(move |route, body| match route {
        OPEN => {
            let target: FileTarget = serde_json::from_value(body["target"].clone()).unwrap();
            assert_eq!(target.project_directory_id, "fixture-project");
            if target.path == "missing.rs" {
                return (404, b"null".to_vec(), false);
            }
            assert!(matches!(target.path.as_str(), "greeting.rs" | "unicode.rs"));
            typed(FileSnapshot {
                target,
                content: if body["target"]["path"] == "unicode.rs" {
                    UNICODE
                } else {
                    SOURCE
                }
                .into(),
                revision: FileRevision("ab".repeat(32)),
            })
        }
        "/api/projects/editor/save" => typed(SaveOutcome::Conflict {
            current_revision: FileRevision("cd".repeat(32)),
        }),
        "/api/projects/files/list" => json(serde_json::json!({"outcome":"page","page":{
            "target":body["request"]["target"],"revision":"11".repeat(32),
            "entries":[{"name":"greeting.rs","kind":"file"},{"name":"unicode.rs","kind":"file"}],
            "next_cursor":null,"scan_truncated":false,"skipped_non_utf8":0,"skipped_unsafe_names":0
        }})),
        "/api/projects/language/open" => {
            let request: OpenDocument = serde_json::from_value(body["request"].clone()).unwrap();
            typed(DocumentOpened {
                document: DocumentVersion {
                    scope: request.scope,
                    document_id: request.path,
                    revision: request.revision,
                },
                syntax: SyntaxSupport::PlainText,
            })
        }
        "/api/projects/language/change" => {
            let request: ChangeDocument = serde_json::from_value(body["request"].clone()).unwrap();
            typed(DocumentVersion {
                revision: request.next_revision,
                ..request.document
            })
        }
        "/api/projects/language/syntax" => {
            let request: SyntaxRequest = serde_json::from_value(body["request"].clone()).unwrap();
            typed(SyntaxView {
                document: request.document,
                queried_range: request.range,
                support: SyntaxSupport::PlainText,
                highlights: vec![],
                folds: vec![],
            })
        }
        "/api/conversations/transcript" => json(serde_json::json!({
            "entries":[],"next_before":null,
            "project":{"record":null,"directory":{"id":"fixture-project","label":"Greeting project","path":"/projects/greeting","record_id":null}}
        })),
        "/api/agent/workers" => {
            assert_eq!(body["chat_id"], 7);
            typed(WorkerTree {
                root_run_id: Some("synthetic-root".into()),
                root_chat_id: Some(7),
                workers: vec![
                    worker(
                        "synthetic-root",
                        7,
                        None,
                        "Build",
                        RunLifecycleState::Running,
                        "Review the greeting and its tests.",
                    ),
                    worker(
                        "synthetic-reviewer",
                        8,
                        Some("synthetic-root"),
                        "Code reviewer",
                        RunLifecycleState::Running,
                        "Check empty names and Unicode inputs.",
                    ),
                    worker(
                        "synthetic-tests",
                        9,
                        Some("synthetic-root"),
                        "Test reviewer",
                        RunLifecycleState::Completed,
                        "Review the greeting test expectation.",
                    ),
                ],
                more: false,
            })
        }
        "/api/agent/run/cancel" if lost_action_replies => {
            if std::mem::replace(&mut refused_stop, true) {
                (0, Vec::new(), false)
            } else {
                (422, b"null".to_vec(), false)
            }
        }
        "/api/agent/run/inspect" => {
            assert_eq!(body["run_id"], "synthetic-reviewer");
            typed(kanto_contracts::runs::AgentRunInspection {
                run_id: "synthetic-reviewer".into(),
                chat_id: 8,
                status: RunLifecycleState::Running,
                phase: RunPhase::Tool,
                parent_run_id: Some("synthetic-root".into()),
                root_run_id: "synthetic-root".into(),
                depth: 1,
                attempt: 1,
                last_sequence: 1,
                settled_through: None,
                elapsed_ms: None,
                latest_continuation_run_id: None,
                usage_limit: None,
                bot_id: None,
            })
        }
        kanto_contracts::daemon::observation::RUN_EVENTS => {
            assert_eq!(body["run_id"], "synthetic-reviewer");
            let frames = match body["after_sequence"].as_i64().unwrap() {
                0 => stream_frame(
                    1,
                    AgentEvent::AssistantDelta {
                        text: "Checking edge cases.".into(),
                    },
                ),
                1 => Vec::new(),
                cursor => panic!("unexpected reviewer cursor: {cursor}"),
            };
            (200, frames, true)
        }
        "/api/projects/terminal/start" => {
            let request: StartTerminal = serde_json::from_value(body["request"].clone()).unwrap();
            assert_eq!(request.scope.runtime_id, Loopback::RUNTIME_ID);
            assert_eq!(request.scope.project_directory_id, "fixture-project");
            assert_eq!(request.scope.chat_id, 7);
            assert_eq!(
                request.acknowledgement,
                Some(HostAccessAcknowledgement::FullHostAccess)
            );
            assert!(
                terminal.is_none(),
                "capture/test must not start a second session"
            );
            terminal = Some(TerminalSnapshot {
                scope: request.scope,
                session_id: "synthetic-terminal".into(),
                revision: 1,
                next_sequence: 1,
                status: TerminalStatus {
                    phase: TerminalPhase::Running,
                    exit_code: None,
                    signal: None,
                    cleanup_confirmed: false,
                    output_bytes: 96,
                    detail: None,
                },
                screen: Some(terminal_screen(request.size, 0, inputs)),
            });
            typed(TerminalResult::Ok(terminal.clone().unwrap()))
        }
        TERMINAL_COMMAND => {
            let request: TerminalCommand = serde_json::from_value(body["request"].clone()).unwrap();
            let snapshot = terminal.as_mut().expect("explicit start required");
            assert_eq!(request.scope, snapshot.scope);
            assert_eq!(request.session_id, snapshot.session_id);
            assert_eq!(request.sequence, snapshot.next_sequence);
            let size = match request.action {
                TerminalAction::Resize { size } => size,
                TerminalAction::Input { .. } => {
                    if lost_action_replies {
                        return (0, Vec::new(), false);
                    }
                    inputs += 1;
                    snapshot.screen.as_ref().unwrap().size
                }
                TerminalAction::Close => panic!("view/mode tests must not stop a process"),
            };
            snapshot.revision += 1;
            snapshot.next_sequence += 1;
            snapshot.screen = Some(terminal_screen(size, 0, inputs));
            typed(TerminalResult::Ok(snapshot.clone()))
        }
        "/api/projects/terminal/read" => {
            let request: ReadTerminal = serde_json::from_value(body["request"].clone()).unwrap();
            let snapshot = terminal.as_ref().expect("explicit start required");
            assert_eq!(request.scope, snapshot.scope);
            assert_eq!(request.session_id, snapshot.session_id);
            let mut reply = snapshot.clone();
            reply.screen = Some(terminal_screen(
                snapshot.screen.as_ref().unwrap().size,
                request.scrollback,
                inputs,
            ));
            typed(TerminalResult::Ok(reply))
        }
        // Effects other than the synthetic terminal protocol are deliberately absent.
        _ => (404, b"null".to_vec(), false),
    })
}
fn worker(
    id: &str,
    chat: i64,
    parent: Option<&str>,
    name: &str,
    status: RunLifecycleState,
    assignment: &str,
) -> Worker {
    Worker {
        run_id: id.into(),
        root_run_id: parent.unwrap_or(id).into(),
        chat_id: chat,
        parent_run_id: parent.map(str::to_owned),
        depth: if parent.is_some() { 1 } else { 0 },
        agent_id: None,
        created_at: None,
        started_at: None,
        ended_at: None,
        name: name.into(),
        bot_id: None,
        provider_id: None,
        model_id: None,
        status,
        phase: if status.is_active() {
            RunPhase::Tool
        } else {
            RunPhase::Terminal
        },
        assignment: assignment.into(),
        assignment_truncated: false,
        error: None,
    }
}
fn terminal_screen(size: TerminalSize, scrollback: usize, inputs: usize) -> TerminalScreen {
    let lines = [
        "/projects/greeting $ cat greeting.rs".to_owned(),
        "pub fn greeting(name: &str) -> String {".into(),
        "    format!(\"Hello, {name}!\")".into(),
        "}".into(),
        format!("Accepted inputs: {inputs}"),
        "/projects/greeting $ ".into(),
    ];
    let rows = (0..size.rows)
        .map(|row| {
            let chars: Vec<_> = lines
                .get(usize::from(row))
                .map(|s| s.chars().collect())
                .unwrap_or_default();
            TerminalRow {
                cells: (0..size.cols)
                    .map(|col| TerminalCell {
                        text: chars
                            .get(usize::from(col))
                            .copied()
                            .unwrap_or(' ')
                            .to_string(),
                        wide: false,
                        continuation: false,
                        foreground: TerminalColor::Rgb {
                            r: 210,
                            g: 220,
                            b: 230,
                        },
                        background: TerminalColor::Default,
                        bold: false,
                        dim: false,
                        italic: false,
                        underline: false,
                        inverse: false,
                    })
                    .collect(),
                wrapped: false,
            }
        })
        .collect();
    TerminalScreen {
        size,
        rows,
        cursor_row: 5.min(size.rows - 1),
        cursor_col: 20.min(size.cols - 1),
        cursor_visible: true,
        scrollback,
        scrollback_available: 40,
        modes: TerminalModes {
            bracketed_paste: true,
            ..Default::default()
        },
    }
}
fn fixture(daemon: &Loopback, runtime: &tokio::runtime::Runtime) -> TuiApp {
    fixture_with_color(daemon, runtime, false)
}
fn fixture_with_color(
    daemon: &Loopback,
    runtime: &tokio::runtime::Runtime,
    no_color: bool,
) -> TuiApp {
    let initial = daemon.app(runtime);
    let mut app = TuiApp::new(TuiState {
        no_color,
        ..initial.state
    });
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "Review the greeting function.".into())
        .unwrap();
    started(&mut app, &owner, 7);
    observed(&mut app, &owner, 1, AgentEvent::AssistantDelta { text: "The greeting borrows a name and returns a new string. Review its Unicode cases before saving.".into() });
    observed(&mut app, &owner, 2, AgentEvent::RunCompleted);
    pump(&mut app, |app| app.selected().workbench.pane.is_some());
    enable_fixture_vim(&mut app);
    paste(&mut app, "retained composer 界👩‍💻");
    app.selected_mut()
        .context
        .attachments
        .push("synthetic-saved-custody".into());
    app
}
fn file(app: &TuiApp) -> &Buffer {
    app.selected()
        .workbench
        .pane
        .as_ref()
        .unwrap()
        .selected_buffer()
        .unwrap()
}
fn open(app: &mut TuiApp, path: &str) {
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))
        .unwrap();
    key(app, KeyCode::F(7), KeyModifiers::NONE);
    paste(app, path);
    key(app, KeyCode::Enter, KeyModifiers::NONE);
    pump(app, |app| {
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .selected_buffer()
            .is_some_and(|buffer| buffer.target.path == path)
    });
}
fn mode(app: &mut TuiApp, expected: &str) {
    assert!(
        screen(app, 186, 46).contains(expected),
        "focused workspace must display {expected}"
    );
}
fn no_effects(daemon: &Loopback) {
    for route in [
        "/api/projects/editor/save",
        kanto_contracts::daemon::admission::START_RUN,
        kanto_contracts::daemon::admission::SUBMIT_COMPOSER,
        "/api/agent/run/cancel",
    ] {
        assert_eq!(daemon.count(route), 0, "unexpected effect: {route}");
    }
}

#[test]
#[should_panic(expected = "unexpected effect: /api/v3/agent/composer/submit")]
fn no_effects_rejects_a_composer_submission() {
    let daemon = fixture_daemon();
    daemon.requests.lock().unwrap().push((
        kanto_contracts::daemon::admission::SUBMIT_COMPOSER.into(),
        serde_json::json!({}),
    ));
    no_effects(&daemon);
}

#[test]
fn mounted_normal_insert_escape_and_file_undo_do_not_consume_composer() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    let composer = app.selected().editor.text().to_owned();
    let composer_revision = app.selected().editor.revision();
    let composer_address = &app.selected().editor as *const _;
    open(&mut app, "greeting.rs");
    let address = file(&app) as *const _;
    let revision = file(&app).revision();
    mode(&mut app, "NORMAL");
    for character in "qz?!".chars() {
        assert!(!key(&mut app, KeyCode::Char(character), KeyModifiers::NONE));
    }
    paste(&mut app, "normal paste must not insert");
    assert!(!key(&mut app, KeyCode::Enter, KeyModifiers::NONE));
    assert_eq!(file(&app).source(), SOURCE);
    assert_eq!(file(&app).revision(), revision);
    key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
    mode(&mut app, "INSERT");
    key(&mut app, KeyCode::Char('Z'), KeyModifiers::NONE);
    let edited = format!("Z{SOURCE}");
    assert_eq!(file(&app).source(), edited);
    assert!(file(&app).dirty());
    assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
    mode(&mut app, "NORMAL");
    key(&mut app, KeyCode::Char('u'), KeyModifiers::NONE);
    assert_eq!(file(&app).source(), SOURCE);
    assert!(!file(&app).dirty());
    assert!(file(&app).can_redo());
    key(&mut app, KeyCode::Char('r'), KeyModifiers::CONTROL);
    assert_eq!(file(&app).source(), edited);
    assert!(file(&app).dirty());
    assert_eq!(file(&app).source_revision, FileRevision("ab".repeat(32)));
    assert_eq!(file(&app).target.project_directory_id, "fixture-project");
    assert_eq!(file(&app) as *const _, address);
    assert_eq!(&app.selected().editor as *const _, composer_address);
    assert_eq!(app.selected().editor.text(), composer);
    assert_eq!(app.selected().editor.revision(), composer_revision);
    assert_eq!(
        app.selected().context.attachments,
        ["synthetic-saved-custody"]
    );
    assert!(app.selected().pending().is_none());
    assert!(!app.selected().transcript.cancel_requested);
    key(&mut app, KeyCode::F(10), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('z'), KeyModifiers::CONTROL);
    assert!(
        app.selected().editor.is_empty(),
        "composer Undo still owns its original insertion"
    );
    assert_eq!(file(&app).source(), edited);
    assert_eq!(daemon.count(OPEN), 1);
    assert_eq!(
        daemon.count("/api/agent/run/inspect"),
        0,
        "Ctrl+R must not reconnect chat"
    );
    no_effects(&daemon);
}

#[test]
fn mounted_visual_graphemes_paint_and_yank_exact_local_source() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, "unicode.rs");
    key(&mut app, KeyCode::Char('v'), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('l'), KeyModifiers::NONE);
    mode(&mut app, "VISUAL");
    let selected = file(&app).slice(file(&app).selections()[0].range());
    assert_eq!(
        selected, "e\u{301}界",
        "inclusive visual selection respects combining and wide graphemes"
    );
    let mut terminal = Terminal::new(TestBackend::new(186, 46)).unwrap();
    terminal::draw(&mut terminal, &mut app).unwrap();
    for symbol in ["e\u{301}", "界"] {
        assert!(
            terminal
                .backend()
                .buffer()
                .content
                .iter()
                .any(|cell| cell.symbol() == symbol
                    && (cell.bg == theme::ACCENT || cell.modifier.contains(Modifier::REVERSED))),
            "selection must paint {symbol}"
        );
    }
    key(&mut app, KeyCode::Char('y'), KeyModifiers::NONE);
    mode(&mut app, "NORMAL");
    assert_eq!(file(&app).source(), UNICODE);
    assert!(
        app.clipboard_request.is_none(),
        "y is a local register, not implicit system copy"
    );
    key(&mut app, KeyCode::Char('P'), KeyModifiers::SHIFT);
    assert_eq!(
        file(&app).source(),
        format!("{selected}{UNICODE}"),
        "put proves exact register custody, including combining bytes"
    );
    key(&mut app, KeyCode::Char('u'), KeyModifiers::NONE);
    assert_eq!(file(&app).source(), UNICODE);
    assert_eq!(daemon.count(OPEN), 1);
    no_effects(&daemon);
}

#[test]
fn mounted_file_modes_survive_global_tabs_and_retain_close_reopen() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, "greeting.rs");
    key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
    paste(&mut app, "// retained\n");
    open(&mut app, "unicode.rs");
    mode(&mut app, "NORMAL");
    key(&mut app, KeyCode::Tab, KeyModifiers::CONTROL);
    assert_eq!(file(&app).target.path, "greeting.rs");
    mode(&mut app, "INSERT");
    // Take the address after both file tabs exist; adding tabs may grow their Vec.
    let address = file(&app) as *const _;
    let source = file(&app).source();
    let id = app.selected_id();
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    let other = app.selected_id();
    assert_ne!(id, other);
    paste(&mut app, "other chat");
    key(&mut app, KeyCode::PageUp, KeyModifiers::CONTROL);
    assert_eq!(app.selected_id(), id);
    mode(&mut app, "INSERT");
    assert_eq!(file(&app) as *const _, address);
    app.dispatch_intent(UiIntent::CloseTab(id)).unwrap();
    assert_eq!(app.close_confirmation, Some(id));
    key(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
    assert!(app.sessions.get(id).unwrap().is_closed());
    assert_eq!(app.selected().editor.text(), "other chat");
    app.dispatch_intent(UiIntent::ReopenTab).unwrap();
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))
        .unwrap();
    assert_eq!(app.selected_id(), id);
    mode(&mut app, "INSERT");
    assert_eq!(file(&app) as *const _, address);
    assert_eq!(file(&app).source(), source);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('u'), KeyModifiers::NONE);
    assert_eq!(file(&app).source(), SOURCE);
    assert_eq!(
        app.selected().context.attachments,
        ["synthetic-saved-custody"]
    );
    assert_eq!(
        daemon.count(OPEN),
        2,
        "retained files must not be fetched/replaced"
    );
    no_effects(&daemon);
}

#[test]
fn mounted_overlays_find_and_path_forms_precede_vim_grammar() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, "greeting.rs");
    let revision = file(&app).revision();
    app.dispatch_intent(UiIntent::OpenPicker(PickerKind::Commands))
        .unwrap();
    for character in "vinu".chars() {
        key(&mut app, KeyCode::Char(character), KeyModifiers::NONE);
    }
    assert!(app.selected().transcript.palette.is_open());
    assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
    assert_eq!(app.selected().transcript.focus, FocusTarget::Workbench);
    mode(&mut app, "NORMAL");
    key(&mut app, KeyCode::Char('f'), KeyModifiers::CONTROL);
    for character in "greeting".chars() {
        key(&mut app, KeyCode::Char(character), KeyModifiers::NONE);
    }
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        file(&app).slice(file(&app).selections()[0].range()),
        "greeting"
    );
    assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
    key(&mut app, KeyCode::F(7), KeyModifiers::NONE);
    for character in "vinu.rs".chars() {
        key(&mut app, KeyCode::Char(character), KeyModifiers::NONE);
    }
    assert!(screen(&mut app, 186, 46).contains("vinu.rs"));
    assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
    mode(&mut app, "NORMAL");
    assert_eq!(file(&app).source(), SOURCE);
    assert_eq!(file(&app).revision(), revision);
    assert_eq!(
        daemon.count(OPEN),
        1,
        "cancelled path input must not open a file"
    );
    no_effects(&daemon);
}

fn await_text(app: &mut TuiApp, text: &str) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        app.drain_runtime_events().unwrap();
        if screen(app, 186, 46).contains(text) {
            return;
        }
        app.poll(Rect::new(0, 0, 186, 46)).unwrap();
        assert!(
            std::time::Instant::now() < deadline,
            "expected {text}\n{}",
            screen(app, 186, 46)
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
fn start_terminal(app: &mut TuiApp) {
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Terminal))
        .unwrap();
    app.poll(Rect::new(0, 0, 186, 46)).unwrap();
    key(app, KeyCode::F(2), KeyModifiers::NONE);
    key(app, KeyCode::Enter, KeyModifiers::NONE);
    await_text(app, "Accepted inputs: 0");
}
pub(super) fn dump_workbench_scenes(dir: &std::path::Path) {
    use crate::tui::test_support::dump_scene;

    dust::dump_editor_scene(dir);
    let daemon = workbench_daemon(true);
    let runtime = runtime();
    let mut editor = fixture(&daemon, &runtime);
    open(&mut editor, "greeting.rs");
    key(&mut editor, KeyCode::F(7), KeyModifiers::NONE);
    paste(&mut editor, "missing.rs");
    key(&mut editor, KeyCode::Enter, KeyModifiers::NONE);
    await_text(&mut editor, "Couldn't open the file.");
    dump_scene(dir, "file-open-refused", &mut editor);
    key(&mut editor, KeyCode::Char('i'), KeyModifiers::NONE);
    paste(&mut editor, "// Review greeting\n");
    key(&mut editor, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut editor, KeyCode::Char('s'), KeyModifiers::CONTROL);
    await_text(&mut editor, "The file changed. Review it before saving.");
    dump_scene(dir, "file-conflict", &mut editor);

    let mut app = fixture(&daemon, &runtime);
    start_terminal(&mut app);
    dump_scene(dir, "workbench-terminal", &mut app);
    key(&mut app, KeyCode::Char('x'), KeyModifiers::NONE);
    await_text(&mut app, "The terminal didn't answer.");
    dump_scene(dir, "terminal-uncertain", &mut app);

    let mut workers = fixture(&daemon, &runtime);
    workers
        .dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Subagents))
        .unwrap();
    key(&mut workers, KeyCode::Char('r'), KeyModifiers::NONE);
    pump(&mut workers, |app| {
        app.selected()
            .workbench
            .subagents
            .as_ref()
            .is_some_and(|pane| pane.nodes.len() == 3)
    });
    inspect_reviewer(&mut workers);
    crate::tui::test_support::dump_scene(dir, "workbench-subagents", &mut workers);
    key(&mut workers, KeyCode::Char('s'), KeyModifiers::NONE);
    crate::tui::test_support::dump_scene(dir, "workbench-stop-worker", &mut workers);
    key(&mut workers, KeyCode::Char('y'), KeyModifiers::NONE);
    dump_scene(dir, "workbench-worker-stopping", &mut workers);
    await_text(&mut workers, "Couldn't stop the worker.");
    dump_scene(dir, "worker-stop-refused", &mut workers);
    key(&mut workers, KeyCode::Char('s'), KeyModifiers::NONE);
    key(&mut workers, KeyCode::Char('y'), KeyModifiers::NONE);
    await_text(&mut workers, "The worker may not have stopped.");
    dump_scene(dir, "worker-stop-uncertain", &mut workers);

    key(&mut workers, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut workers, KeyCode::Down, KeyModifiers::NONE);
    workers.state.runtime = None;
    key(&mut workers, KeyCode::Enter, KeyModifiers::NONE);
    await_text(&mut workers, "Couldn't open the worker.");
    dump_scene(dir, "worker-open-refused", &mut workers);
}

fn navigation(app: &mut TuiApp) {
    key(app, KeyCode::Char('\\'), KeyModifiers::CONTROL);
    key(app, KeyCode::Char('n'), KeyModifiers::CONTROL);
    mode(app, "NAVIGATION");
}
#[test]
fn mounted_terminal_input_and_navigation_have_distinct_request_semantics() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    start_terminal(&mut app);
    mode(&mut app, "INPUT");
    for (index, (code, modifiers)) in [
        (KeyCode::Char('j'), KeyModifiers::NONE),
        (KeyCode::Char('k'), KeyModifiers::NONE),
        (KeyCode::Esc, KeyModifiers::NONE),
        (KeyCode::Char('b'), KeyModifiers::CONTROL),
    ]
    .into_iter()
    .enumerate()
    {
        assert!(!key(&mut app, code, modifiers));
        await_text(&mut app, &format!("Accepted inputs: {}", index + 1));
    }
    navigation(&mut app);
    let count = daemon.count(TERMINAL_COMMAND);
    for code in [KeyCode::Char('k'), KeyCode::Char('j'), KeyCode::Esc] {
        assert!(!key(&mut app, code, KeyModifiers::NONE));
    }
    assert_eq!(
        daemon.count(TERMINAL_COMMAND),
        count,
        "local navigation cannot write shell input"
    );
    key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
    mode(&mut app, "INPUT");
    paste(&mut app, "h l");
    await_text(&mut app, "Accepted inputs: 5");
    let requests = daemon.requests.lock().unwrap();
    let inputs: Vec<_> = requests
        .iter()
        .filter(|(path, body)| {
            path == TERMINAL_COMMAND && body["request"]["action"]["kind"] == "input"
        })
        .map(|(_, body)| {
            (
                body["request"]["action"]["text"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
                body["request"]["action"]["paste"].as_bool().unwrap(),
            )
        })
        .collect();
    assert_eq!(
        inputs,
        [
            ("j".into(), false),
            ("k".into(), false),
            ("\u{1b}".into(), false),
            ("\u{2}".into(), false),
            ("h l".into(), true)
        ]
    );
    drop(requests);
    assert_eq!(daemon.count("/api/projects/terminal/start"), 1);
    assert_eq!(app.selected().editor.text(), "retained composer 界👩‍💻");
    no_effects(&daemon);
}

fn assert_neutral(app: &mut TuiApp, width: u16, height: u16) {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal::draw(&mut terminal, app).unwrap();
    for cell in &terminal.backend().buffer().content {
        assert_eq!(
            cell.fg,
            Color::Reset,
            "NO_COLOR foreground at {width}x{height}"
        );
        assert_eq!(
            cell.bg,
            Color::Reset,
            "NO_COLOR background at {width}x{height}"
        );
    }
    let ansi = ansi_bytes(app, width, height);
    for sequence in [b"38;2;", b"48;2;"] {
        assert!(
            !ansi
                .windows(sequence.len())
                .any(|window| window == sequence),
            "NO_COLOR must not emit RGB SGR"
        );
    }
}
#[test]
fn mounted_no_color_modes_and_tiny_frames_preserve_source() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture_with_color(&daemon, &runtime, true);
    open(&mut app, "unicode.rs");
    for code in [
        KeyCode::Esc,
        KeyCode::Char('i'),
        KeyCode::Esc,
        KeyCode::Char('v'),
        KeyCode::Char('l'),
    ] {
        key(&mut app, code, KeyModifiers::NONE);
        for (width, height) in [(186, 46), (80, 24), (13, 7), (2, 2), (1, 1)] {
            assert_neutral(&mut app, width, height);
        }
    }
    assert_eq!(file(&app).source(), UNICODE);
    start_terminal(&mut app);
    for (width, height) in [(186, 46), (80, 24), (13, 7), (1, 1)] {
        assert_neutral(&mut app, width, height);
    }
    navigation(&mut app);
    assert_neutral(&mut app, 80, 24);
    no_effects(&daemon);
}

fn inspect_reviewer(app: &mut TuiApp) {
    let pane = app.selected().workbench.subagents.as_ref().unwrap();
    let target = pane
        .rows()
        .iter()
        .position(|(id, _, _)| id == "synthetic-reviewer")
        .unwrap();
    let selected = pane.selected;
    for _ in target..selected {
        key(app, KeyCode::Up, KeyModifiers::NONE);
    }
    for _ in selected..target {
        key(app, KeyCode::Down, KeyModifiers::NONE);
    }
    key(app, KeyCode::Enter, KeyModifiers::NONE);
    pump(app, |app| {
        let pane = app.selected().workbench.subagents.as_ref().unwrap();
        pane.detail_run.as_deref() == Some("synthetic-reviewer")
            && pane.nodes["synthetic-reviewer"].cursor == 1
    });
}
#[test]
fn mounted_subagent_inspection_uses_scoped_facts_without_effects_or_color_leaks() {
    for no_color in [false, true] {
        let daemon = fixture_daemon();
        let runtime = runtime();
        let mut app = fixture_with_color(&daemon, &runtime, no_color);
        app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Subagents))
            .unwrap();
        key(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
        pump(&mut app, |app| {
            app.selected()
                .workbench
                .subagents
                .as_ref()
                .unwrap()
                .nodes
                .len()
                == 3
        });
        inspect_reviewer(&mut app);
        let reviewer =
            &app.selected().workbench.subagents.as_ref().unwrap().nodes["synthetic-reviewer"];
        assert_eq!(reviewer.inspection.as_ref().unwrap().chat_id, 8);
        assert_eq!(
            reviewer.inspection.as_ref().unwrap().status,
            RunLifecycleState::Running
        );
        assert!(screen(&mut app, 186, 46).contains("Check empty names and Unicode inputs."));
        for (width, height) in [(186, 46), (80, 24), (13, 7), (1, 1)] {
            if no_color {
                assert_neutral(&mut app, width, height);
            } else {
                screen(&mut app, width, height);
            }
        }
        assert!(!key(&mut app, KeyCode::Esc, KeyModifiers::NONE));
        assert!(app
            .selected()
            .workbench
            .subagents
            .as_ref()
            .unwrap()
            .detail_run
            .is_none());
        assert_eq!(app.selected().editor.text(), "retained composer 界👩‍💻");
        assert_eq!(daemon.count("/api/agent/workers"), 1);
        assert_eq!(daemon.count("/api/agent/run/inspect"), 1);
        assert_eq!(daemon.count("/api/projects/terminal/start"), 0);
        no_effects(&daemon);
    }
}

#[test]
fn composer_subagent_sequences_retain_both_drafts() {
    check_composer_subagent_sequences(None);
}

pub(super) fn dump_subagent_scenes(dir: &std::path::Path) {
    check_composer_subagent_sequences(Some(dir));
}

fn check_composer_subagent_sequences(capture: Option<&std::path::Path>) {
    for no_color in [false, true] {
        let daemon = fixture_daemon();
        let runtime = runtime();
        let mut app = fixture_with_color(&daemon, &runtime, no_color);
        let main = app.selected_id();
        let revision = app.selected().editor.revision();
        app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Subagents))
            .unwrap();
        key(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
        pump(&mut app, |app| {
            app.selected()
                .workbench
                .subagents
                .as_ref()
                .unwrap()
                .nodes
                .len()
                == 3
        });
        app.dispatch_intent(UiIntent::CloseWorkbench).unwrap();
        assert!(screen(&mut app, 80, 24).contains("2 subagents · 1 done"));
        let dir = if no_color { None } else { capture };
        if let Some(dir) = dir {
            let pane = app.selected_mut().workbench.subagents.as_mut().unwrap();
            let mut worker_node = pane.nodes["synthetic-reviewer"].clone();
            worker_node.run_id = "synthetic-verify".into();
            worker_node.worker = Some(worker(
                "synthetic-verify",
                10,
                Some("synthetic-root"),
                "Vega",
                RunLifecycleState::Running,
                "Verify the proposed change.",
            ));
            pane.nodes.insert(worker_node.run_id.clone(), worker_node);
            super::super::test_support::dump_scene(
                std::path::Path::new(dir),
                "subagent-bar",
                &mut app,
            );
        }
        key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert!(screen(&mut app, 80, 24).contains("Main chat"));
        if let Some(dir) = &dir {
            super::super::test_support::dump_scene(
                std::path::Path::new(dir),
                "subagent-bar-open",
                &mut app,
            );
            app.selected_mut()
                .workbench
                .subagents
                .as_mut()
                .unwrap()
                .nodes
                .remove("synthetic-verify");
            assert!(!screen(&mut app, 80, 24).contains("Main chat"));
            key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
            assert!(screen(&mut app, 80, 24).contains("Main chat"));
        }
        key(&mut app, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.selected().chat_id(), 8);
        assert!(screen(&mut app, 80, 24).contains("Talking to Code reviewer"));
        if let Some(dir) = &dir {
            super::super::test_support::dump_scene(
                std::path::Path::new(dir),
                "subagent-bar-viewing",
                &mut app,
            );
        }
        paste(&mut app, "worker draft");
        let child = app.selected_id();
        for (code, expected) in [
            (KeyCode::Up, 7),
            (KeyCode::Right, 8),
            (KeyCode::Left, 7),
            (KeyCode::Char('2'), 9),
            (KeyCode::Right, 7),
            (KeyCode::Left, 9),
            (KeyCode::Up, 7),
        ] {
            key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
            if matches!(code, KeyCode::Char('1'..='9')) {
                screen(&mut app, 80, 24);
            }
            key(&mut app, code, KeyModifiers::NONE);
            assert_eq!(app.selected().chat_id(), expected);
            assert_eq!(app.selected().transcript.focus, FocusTarget::Composer);
            for (width, height) in [(80, 24), (160, 48)] {
                let painted = screen(&mut app, width, height);
                if expected == 7 {
                    assert!(painted.contains("retained composer"));
                } else if expected == 8 {
                    assert!(painted.contains("worker draft"));
                }
                if no_color {
                    assert_neutral(&mut app, width, height);
                }
            }
        }
        assert_eq!(app.selected_id(), main);
        assert_eq!(app.selected().editor.text(), "retained composer 界👩‍💻");
        assert_eq!(app.selected().editor.revision(), revision);
        assert_eq!(
            app.sessions.get(child).unwrap().editor.text(),
            "worker draft"
        );
        assert_eq!(
            app.selected().context.attachments,
            ["synthetic-saved-custody"]
        );
        for node in app
            .selected_mut()
            .workbench
            .subagents
            .as_mut()
            .unwrap()
            .nodes
            .values_mut()
        {
            if let Some(worker) = node.worker.as_mut() {
                worker.status = RunLifecycleState::Completed;
            }
        }
        assert!(!screen(&mut app, 80, 24).contains("Ctrl+X ↓"));
        assert_eq!(daemon.count("/api/agent/workers"), 1);
        no_effects(&daemon);
    }
}

#[test]
fn mounted_composer_subagent_prefix_cancels_without_leaking_to_new_owners() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    let main = app.selected_id();
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Subagents))
        .unwrap();
    key(&mut app, KeyCode::Char('r'), KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.selected()
            .workbench
            .subagents
            .as_ref()
            .unwrap()
            .nodes
            .len()
            == 3
    });
    key(&mut app, KeyCode::F(10), KeyModifiers::NONE);
    for cancel in [KeyCode::Esc, KeyCode::Char('q'), KeyCode::F(11)] {
        key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
        assert!(!key(&mut app, cancel, KeyModifiers::NONE));
        app.sidebar_prompt_focus();
        key(&mut app, KeyCode::Down, KeyModifiers::NONE);
        assert_eq!(app.selected_id(), main);
        assert!(app
            .selected()
            .workbench
            .subagents
            .as_ref()
            .unwrap()
            .composer_prefix
            .is_none());
    }
    key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    app.dispatch_intent(UiIntent::ActivateTab(main)).unwrap();
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    assert_eq!(app.selected_id(), main);
    key(&mut app, KeyCode::Char('x'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Char('m'), KeyModifiers::ALT);
    assert!(app
        .selected()
        .workbench
        .subagents
        .as_ref()
        .unwrap()
        .composer_prefix
        .is_none());
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(app.selected().editor.text(), "retained composer 界👩‍💻");
    no_effects(&daemon);
}

#[test]
fn mounted_wide_sidebar_yields_editor_escape_and_guarded_close() {
    use crossterm::cursor::SetCursorStyle;
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, "greeting.rs");
    key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
    paste(&mut app, "// kept\n");
    app.open_sidebar(None).unwrap();
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))
        .unwrap();
    screen(&mut app, 186, 46);
    assert!(app.sidebar.visible && !app.sidebar.focused);
    assert_eq!(app.cursor_style(), SetCursorStyle::SteadyBar);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(app.sidebar.visible && !app.sidebar.focused);
    assert_eq!(app.selected().transcript.focus, FocusTarget::Workbench);
    assert_eq!(app.cursor_style(), SetCursorStyle::SteadyBlock);
    key(&mut app, KeyCode::F(8), KeyModifiers::NONE);
    assert_eq!(file(&app).source(), format!("// kept\n{SOURCE}"));
    assert!(app.sidebar.visible && !app.sidebar.focused);
    app.dispatch_intent(UiIntent::OpenPicker(PickerKind::Commands))
        .unwrap();
    assert_eq!(app.cursor_style(), SetCursorStyle::SteadyBar);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(app.cursor_style(), SetCursorStyle::SteadyBlock);
    for (sequence, mode_key) in [
        (b"\x1b[2 q".as_slice(), None),
        (b"\x1b[6 q".as_slice(), Some('i')),
    ] {
        if let Some(character) = mode_key {
            key(&mut app, KeyCode::Char(character), KeyModifiers::NONE);
        }
        assert!(ansi_bytes(&mut app, 186, 46)
            .windows(sequence.len())
            .any(|bytes| bytes == sequence));
    }
    no_effects(&daemon);
}

#[test]
fn mounted_focus_transfer_releases_terminal_chord_to_its_original_session() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    start_terminal(&mut app);
    key(&mut app, KeyCode::Char('\\'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::F(10), KeyModifiers::NONE);
    assert_eq!(app.selected().transcript.focus, FocusTarget::Composer);
    key(&mut app, KeyCode::F(10), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('n'), KeyModifiers::CONTROL);
    await_text(&mut app, "Accepted inputs: 1");
    mode(&mut app, "INPUT");
    let requests = daemon.requests.lock().unwrap();
    let inputs: String = requests
        .iter()
        .filter(|(path, body)| {
            path == TERMINAL_COMMAND && body["request"]["action"]["kind"] == "input"
        })
        .map(|(_, body)| body["request"]["action"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(inputs, "\u{1c}\u{e}");
    drop(requests);
    assert_eq!(daemon.count("/api/projects/terminal/start"), 1);
    no_effects(&daemon);
}

#[test]
fn mounted_resize_keeps_terminal_focus_and_releases_prefix_before_new_grid() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    app.open_sidebar(None).unwrap();
    start_terminal(&mut app);
    screen(&mut app, 186, 46);
    assert!(app.sidebar.visible && !app.sidebar.focused);
    key(&mut app, KeyCode::Char('\\'), KeyModifiers::CONTROL);
    terminal::dispatch(&mut app, Event::Resize(80, 24)).unwrap();
    screen(&mut app, 80, 24);
    assert!(
        !app.sidebar.focused && app.sidebar.visible,
        "narrow layout must not steal terminal focus"
    );
    assert_eq!(app.selected().transcript.focus, FocusTarget::Workbench);
    assert!(app.sidebar.geometry(app.viewport).rail.is_none());
    app.poll(Rect::new(0, 0, 80, 24)).unwrap();
    key(&mut app, KeyCode::Char('n'), KeyModifiers::CONTROL);
    // Resize/read acknowledgement may batch these bytes into one or two exact
    // input commands. Wait for delivery, not a particular transport batching.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        app.drain_runtime_events().unwrap();
        app.poll(Rect::new(0, 0, 80, 24)).unwrap();
        if daemon.requests.lock().unwrap().iter().any(|(route, body)| {
            route == TERMINAL_COMMAND
                && body["request"]["action"]["text"]
                    .as_str()
                    .is_some_and(|text| text.ends_with('\u{e}'))
        }) {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "resize must deliver the retained prefix and Ctrl+N to the same shell"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    mode(&mut app, "INPUT");
    let requests = daemon.requests.lock().unwrap();
    let inputs: String = requests
        .iter()
        .filter(|(path, body)| {
            path == TERMINAL_COMMAND && body["request"]["action"]["kind"] == "input"
        })
        .map(|(_, body)| body["request"]["action"]["text"].as_str().unwrap())
        .collect();
    assert_eq!(inputs, "\u{1c}\u{e}");
    drop(requests);
    no_effects(&daemon);
}

#[test]
fn mounted_workspace_copy_is_explicit_exact_and_bounded() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, "unicode.rs");
    key(&mut app, KeyCode::Char('v'), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('l'), KeyModifiers::NONE);
    screen(&mut app, 186, 46);
    assert!(app.clipboard_request.is_none());
    key(&mut app, KeyCode::Char('c'), KeyModifiers::CONTROL);
    assert_eq!(app.clipboard_request.take().unwrap().text, "e\u{301}界");
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    app.request_workspace_copy("x".repeat(1024 * 1024 + 1), "too large");
    assert!(app.clipboard_request.is_none());
    no_effects(&daemon);
}
