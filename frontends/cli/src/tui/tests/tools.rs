//! Multiple calls at once: selected identity, per-file source choice and stale
//! copy rejection through the production key path. No host clipboard effects.
use super::*;
use kanto_contracts::device_preferences::ToolCallView;
use kanto_contracts::tools::project::{
    CommandOutcome, CommandStatus, FileChange, ProjectToolDetails,
};
use kanto_contracts::tools::{
    ToolPresentation, ToolPresentationKind as K, ToolSource as ReturnedSource, ToolSources,
};

fn begin() -> (TuiApp, RequestOwner) {
    let mut app = super::app();
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "Review the file changes and checks.".into())
        .unwrap();
    started(&mut app, &owner, 7);
    (app, owner)
}
fn add(
    app: &mut TuiApp,
    owner: &RequestOwner,
    sequence: i64,
    name: &str,
    p: ToolPresentation,
    output: &str,
) {
    observed(
        app,
        owner,
        sequence,
        AgentEvent::ToolResult {
            call_id: format!("tool-{sequence}"),
            name: name.into(),
            target: p.target.clone(),
            presentation_json: Some(serde_json::to_string(&p).unwrap()),
            output: output.into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
            duration_ms: Some(24),
        },
    );
}
fn finish(app: &mut TuiApp, owner: &RequestOwner, sequence: i64) {
    observed(app, owner, sequence, AgentEvent::RunCompleted);
    let view = &mut app.selected_mut().transcript;
    view.transcript.set_tool_calls(ToolCallView::Full);
    key(app, KeyCode::F(11), KeyModifiers::NONE);
}
pub(super) fn files() -> TuiApp {
    let (mut app, owner) = begin();
    for (index, (path, text)) in [
        ("src/config.rs", "pub const GREETING: &str = \"Hello\";\n"),
        (
            "tests/config.rs",
            "#[test]\nfn greeting_is_set() { assert!(!GREETING.is_empty()); }\n",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        add(
            &mut app,
            &owner,
            index as i64 + 1,
            "write_file",
            ToolPresentation {
                kind: K::Write,
                title: "Write file".into(),
                target: Some(path.into()),
                arguments: serde_json::json!({"path":path}),
                before: Some(String::new()),
                after: Some(text.into()),
                ..Default::default()
            },
            "{\"written\":true}",
        );
    }
    add(
        &mut app,
        &owner,
        3,
        "file_patch",
        ToolPresentation {
            kind: K::Edit,
            title: "Edit files".into(),
            target: Some("2 files".into()),
            project_details: Some(ProjectToolDetails::FileEdits {
                files: vec![
                    FileChange {
                        kind: kanto_contracts::tools::project::FileChangeKind::Modified,
                        path: "src/main.rs".into(),
                        before: "fn greeting() -> String {\n    \"Hello\".into()\n}\n".into(),
                        after: "fn greeting() -> String {\n    GREETING.into()\n}\n".into(),
                    },
                    FileChange {
                        kind: kanto_contracts::tools::project::FileChangeKind::Modified,
                        path: "tests/greeting.rs".into(),
                        before: "assert_eq!(greeting(), \"Hi\");\n".into(),
                        after: "assert_eq!(greeting(), \"Hello\");\n".into(),
                    },
                ],
                omitted_files: 0,
            }),
            ..Default::default()
        },
        "{\"changed_files\":2}",
    );
    finish(&mut app, &owner, 4);
    app
}
pub(super) fn results() -> TuiApp {
    let (mut app, owner) = begin();
    let outcome = CommandOutcome {
        scope: "fixture-scope".into(),
        status: CommandStatus::Exited,
        exit_code: Some(0),
        signal: None,
        stdout_bytes: 22,
        stderr_bytes: 0,
        output_lossy: false,
        output_truncated: false,
        cleanup_confirmed: true,
    };
    let output = format!(
        "{}\nProcess tree settled.\nstdout:\n2 passed; 0 failed\nstderr:\n",
        serde_json::to_string(&outcome).unwrap()
    );
    add(
        &mut app,
        &owner,
        1,
        "command_run",
        ToolPresentation {
            kind: K::Command,
            target: Some("cargo test".into()),
            arguments: serde_json::json!({"command":"cargo test","cwd":"."}),
            project_details: Some(ProjectToolDetails::Command(outcome)),
            ..Default::default()
        },
        &output,
    );
    add(
        &mut app,
        &owner,
        2,
        "grep",
        ToolPresentation {
            kind: K::Search,
            search_query: Some("greeting".into()),
            ..Default::default()
        },
        r#"{"matches":[{"path":"src/main.rs","line":1,"text":"fn greeting() -> String"},{"path":"tests/greeting.rs","line":1,"text":"assert_eq!(greeting(), \"Hello\");"}]}"#,
    );
    add(
        &mut app,
        &owner,
        3,
        "list_files",
        ToolPresentation {
            kind: K::List,
            target: Some("src/".into()),
            ..Default::default()
        },
        r#"{"entries":["config.rs","main.rs"]}"#,
    );
    add(
        &mut app,
        &owner,
        4,
        "subagent_start",
        ToolPresentation {
            kind: K::Delegate,
            target: Some("test reviewer".into()),
            ..Default::default()
        },
        r#"{"status":"running","summary":"Reviewing edge cases","run_id":"review-1"}"#,
    );
    add(
        &mut app,
        &owner,
        5,
        "search",
        ToolPresentation {
            kind: K::Search,
            search_query: Some("Rust string documentation".into()),
            sources: Some(ToolSources {
                links: vec![ReturnedSource {
                    title: "String — Rust standard library".into(),
                    url: "https://doc.rust-lang.org/std/string/struct.String.html".into(),
                    excerpt: Some("A UTF-8–encoded, growable string.".into()),
                }],
                more: false,
            }),
            ..Default::default()
        },
        "{\"links\":1}",
    );
    finish(&mut app, &owner, 6);
    app
}
#[test]
fn deferred_inspection_retries_without_losing_source_or_reading_position() {
    let presentation = serde_json::to_string(&ToolPresentation {
        kind: K::Write,
        title: "Write file".into(),
        before: Some("before\n".into()),
        after: Some("after 日本🙂\n".into()),
        ..Default::default()
    })
    .unwrap();
    let mut reads = 0;
    let service = Loopback::new(move |path, _| {
        assert_eq!(path, "/api/conversations/presentation");
        reads += 1;
        match reads {
            1 => (503, Vec::new(), false),
            2 => json(serde_json::json!("not a presentation")),
            3 => (403, Vec::new(), false),
            _ => json(serde_json::json!(presentation)),
        }
    });
    let runtime = runtime();
    let mut app = service.app(&runtime);
    let mut saved = entry(99, "tool", "original output 日本🙂\n");
    saved.message.tool_name = Some("file_write".into());
    saved.presentation_deferred = true;
    app.selected_mut()
        .transcript
        .transcript
        .upsert_entry(saved)
        .unwrap();
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
    let reading = ReadingPosition::Anchored {
        source: app.selected().transcript.inspector.as_ref().unwrap().2[1].anchor,
        viewport_row: 0,
    };
    app.selected_mut().transcript.inspector.as_mut().unwrap().3 = reading;
    let original = app.selected().transcript.inspector.clone().unwrap();
    let status = app.selected().transcript.status.clone();
    key(&mut app, KeyCode::Char('n'), KeyModifiers::NONE);
    pump(&mut app, |_| {
        service.count("/api/conversations/presentation") >= 2
    });
    assert_eq!(app.selected().transcript.status, status);
    let retained = app.selected().transcript.inspector.as_ref().unwrap();
    assert_eq!(retained.0, original.0);
    assert_eq!(retained.1, original.1);
    assert_eq!(retained.2[1].anchor, original.2[1].anchor);
    assert_eq!(retained.3, reading);
    assert!(screen(&mut app, 120, 36).contains("original output 日本🙂"));
    pump(&mut app, |app| {
        app.selected().transcript.inspection_read.is_none()
    });
    assert_eq!(service.count("/api/conversations/presentation"), 3);
    assert_eq!(app.selected().transcript.status, status);
    for width in [80, 120] {
        let shown = screen_rows(&mut app, width, 36).join("\n");
        assert!(screen(&mut app, width, 36).contains("original output 日本🙂"));
        assert_eq!(shown.matches("Couldn't open details.").count(), 1);
        println!("INSPECTOR_FAILURE_FRAME_{width}\n{shown}\nEND_INSPECTOR_FRAME");
    }
    key(&mut app, KeyCode::Char('n'), KeyModifiers::NONE);
    pump(&mut app, |app| {
        app.selected().transcript.inspection_read.is_none()
    });
    assert_eq!(service.count("/api/conversations/presentation"), 4);
    assert!(!screen(&mut app, 120, 36).contains("Couldn't open details"));
    assert_eq!(
        app.selected().transcript.inspector.as_ref().unwrap().1,
        ToolSource::After
    );
    key(&mut app, KeyCode::Char('n'), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(app.clipboard_request.take().unwrap().text, "after 日本🙂\n");
}

#[test]
fn inspection_headers_render_human_titles_and_source_labels_without_chat_notices() {
    let (mut app, owner) = begin();
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::ToolStarted {
            call_id: "tool-3".into(),
            name: "file_write".into(),
            target: Some("src/config.rs".into()),
            presentation_json: None,
        },
    );
    observed(
        &mut app,
        &owner,
        2,
        AgentEvent::ToolArgumentsDelta {
            call_id: "tool-3".into(),
            delta: r#"{"path":"src/config.rs"}"#.into(),
        },
    );
    add(
        &mut app,
        &owner,
        3,
        "file_write",
        ToolPresentation {
            kind: K::Write,
            target: Some("src/config.rs".into()),
            before: Some("before\n".into()),
            after: Some("after\n".into()),
            ..Default::default()
        },
        "written",
    );
    finish(&mut app, &owner, 4);
    let status = app.selected().transcript.status.clone();
    for (code, label) in [
        ('i', "Output"),
        ('a', "Arguments"),
        ('b', "Before"),
        ('n', "After"),
    ] {
        key(&mut app, KeyCode::Char(code), KeyModifiers::NONE);
        let (target, source, lines, _) = app.selected().transcript.inspector.as_ref().unwrap();
        let exact = app
            .selected()
            .transcript
            .transcript
            .tool_source_lines(target, *source)
            .unwrap();
        assert_eq!(
            lines[1..]
                .iter()
                .map(|line| line.anchor)
                .collect::<Vec<_>>(),
            exact.iter().map(|line| line.anchor).collect::<Vec<_>>()
        );
        for width in [80, 120] {
            let shown = screen(&mut app, width, 36);
            assert!(
                shown.contains(&format!("Wrote src/config.rs · {label}")),
                "{shown}"
            );
            assert!(
                !shown.contains("Succeeded") && !shown.contains("remaining source read pending")
            );
            if label == "After" {
                println!(
                    "INSPECTOR_FRAME_{width}\n{}\nEND_INSPECTOR_FRAME",
                    screen_rows(&mut app, width, 36).join("\n")
                );
            }
        }
        assert_eq!(app.selected().transcript.status, status);
    }
}

#[test]
fn spawned_agent_rows_show_the_profile_and_task_without_inventing_failed_workers() {
    for no_color in [false, true] {
        for (background, ok) in [(false, true), (true, true), (true, false)] {
            let mut app = TuiApp::new(TuiState {
                no_color,
                ..super::app().state
            });
            let tab = app.selected_id();
            let owner = app
                .sessions
                .begin_submission(tab, "Check tests".into())
                .unwrap();
            started(&mut app, &owner, 7);
            let p = ToolPresentation {
                kind: K::Delegate,
                title: "Start agent".into(),
                target: Some("agent-7".into()),
                arguments: serde_json::json!({"agent_id":"agent-7", "task":"Check the tests\nInclude edge cases", "background":background}),
                ..Default::default()
            };
            observed(
                &mut app,
                &owner,
                1,
                AgentEvent::ToolStarted {
                    call_id: "spawn".into(),
                    name: "subagent_start".into(),
                    target: p.target.clone(),
                    presentation_json: Some(serde_json::to_string(&p).unwrap()),
                },
            );
            let mut sequence = 2;
            if ok {
                observed(
                    &mut app,
                    &owner,
                    sequence,
                    AgentEvent::ChildRunStarted {
                        run_id: "child".into(),
                        agent_id: "agent-7".into(),
                        agent_name: "Sisyphus".into(),
                        task: "Check the tests".into(),
                        depth: 1,
                    },
                );
                sequence += 1;
            }
            observed(
                &mut app,
                &owner,
                sequence,
                AgentEvent::ToolResult {
                    call_id: "spawn".into(),
                    name: "subagent_start".into(),
                    target: p.target.clone(),
                    presentation_json: Some(serde_json::to_string(&p).unwrap()),
                    output: if !ok {
                        "Permission denied"
                    } else if background {
                        r#"{"run_id":"child"}"#
                    } else {
                        "Checked tests"
                    }
                    .into(),
                    ok,
                    outcome: Some(if ok {
                        kanto_contracts::runs::ToolOutcome::Success
                    } else {
                        kanto_contracts::runs::ToolOutcome::Failure
                    }),
                    duration_ms: Some(24),
                },
            );
            observed(&mut app, &owner, sequence + 1, AgentEvent::RunCompleted);
            if !no_color && background && ok {
                if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
                    crate::tui::test_support::dump_scene(
                        std::path::Path::new(&dir),
                        "subagent-spawn",
                        &mut app,
                    );
                }
            }
            for view in [
                ToolCallView::Full,
                ToolCallView::Minimal,
                ToolCallView::Compressed,
            ] {
                app.selected_mut()
                    .transcript
                    .transcript
                    .set_tool_calls(view);
                for (width, height) in [(80, 24), (160, 48)] {
                    let shown = screen(&mut app, width, height);
                    println!("Tool words {width}x{height} NO_COLOR={no_color} {view:?} background={background} ok={ok}:\n{shown}");
                    assert_eq!(
                        shown.contains("Spawned agent · Sisyphus · Check the tests"),
                        ok,
                        "{shown}"
                    );
                    assert_eq!(shown.contains("✓ Spawned agent"), ok, "{shown}");
                    assert!(!shown
                        .lines()
                        .any(|line| line.contains("agent-7") && line.contains("Spawned agent")));
                    assert_eq!(
                        shown.contains(if background {
                            "  background"
                        } else {
                            "  waits"
                        }),
                        ok && view != ToolCallView::Minimal,
                        "{shown}"
                    );
                    if !ok {
                        assert!(shown.contains("✗"), "{shown}");
                    }
                }
            }
            key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
            key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
            assert!(screen(&mut app, 160, 48).contains(if ok && background {
                "child"
            } else if ok {
                "Checked tests"
            } else {
                "Permission denied"
            }));
        }
    }
}

#[test]
fn compressed_native_keys_expand_exploration_and_collapse_default_expanded_writes() {
    let (mut app, owner) = begin();
    add(
        &mut app,
        &owner,
        1,
        "file_read",
        ToolPresentation {
            kind: K::Read,
            target: Some("captured.rs".into()),
            after: Some("FULL CAPTURED READ\nLAST READ LINE\n".into()),
            ..Default::default()
        },
        "read receipt",
    );
    // Prose between the calls keeps them out of one folded run.
    observed(
        &mut app,
        &owner,
        2,
        AgentEvent::AssistantDelta {
            text: "Now the write.".into(),
        },
    );
    observed(&mut app, &owner, 3, AgentEvent::AssistantMessageCompleted);
    add(
        &mut app,
        &owner,
        4,
        "write_file",
        ToolPresentation {
            kind: K::Write,
            target: Some("written.rs".into()),
            before: Some(String::new()),
            after: Some("CAPTURED WRITE SOURCE\n".into()),
            ..Default::default()
        },
        "write receipt",
    );
    finish(&mut app, &owner, 5);
    let view = &mut app.selected_mut().transcript;
    view.transcript.set_tool_calls(ToolCallView::Compressed);
    view.transcript.open_all_activity();
    let compact = screen(&mut app, 120, 46);
    assert!(!compact.contains("FULL CAPTURED READ"));
    assert!(compact.contains("CAPTURED WRITE SOURCE"));
    assert_eq!(compact.matches("c copy…").count(), 1);
    assert!(compact.contains("Enter open · i inspect"));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(screen(&mut app, 120, 46).contains("LAST READ LINE"));
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    assert!(screen(&mut app, 120, 46).contains("Enter collapse · i inspect"));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(!screen(&mut app, 120, 46).contains("CAPTURED WRITE SOURCE"));
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    assert!(
        app.clipboard_request.is_none(),
        "opening the chooser is not a clipboard write"
    );
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert_eq!(
        app.clipboard_request.take().unwrap().text,
        "CAPTURED WRITE SOURCE\n"
    );
}
#[test]
fn multiple_calls_have_one_copy_affordance_and_exact_selected_file_custody() {
    let mut app = files();
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    let image = screen(&mut app, 186, 60);
    assert_eq!(image.matches("c copy…").count(), 1);
    assert!(image.contains("src/config.rs") && image.contains("tests/config.rs"));
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    assert!(app.clipboard_request.is_none());
    assert!(screen(&mut app, 186, 46).contains("After · tests/config.rs"));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let request = app.clipboard_request.take().unwrap();
    assert_eq!(
        request.text,
        "#[test]\nfn greeting_is_set() { assert!(!GREETING.is_empty()); }\n"
    );
    assert!(request.label.contains("tests/config.rs"));
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    assert!(screen(&mut app, 186, 46).contains("Applied file · tests/greeting.rs"));
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    let request = app.clipboard_request.take().unwrap();
    assert_eq!(request.text, "assert_eq!(greeting(), \"Hello\");\n");
    assert!(request.label.contains("tests/greeting.rs"));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(!screen(&mut app, 186, 60).contains("c copy"));
}
#[test]
fn source_picker_cannot_retarget_after_revision_or_tab_changes() {
    let mut app = super::app();
    let mut input = entry(99, "tool", "original receipt");
    input.tool_call_id = Some("same-call".into());
    input.message.tool_name = Some("file_read".into());
    input.message.tool_success = Some(true);
    app.selected_mut()
        .transcript
        .transcript
        .upsert_entry(input.clone())
        .unwrap();
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    app.selected_mut().transcript.status.clear();
    input.message.content = "original receipt, revised".into();
    input.content_chars = input.message.content.chars().count() as u64;
    app.selected_mut()
        .transcript
        .transcript
        .upsert_entry(input)
        .unwrap();
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.clipboard_request.is_none() && app.copy_menu.is_none());
    assert!(app.selected().transcript.status.is_empty());
    let mut app = files();
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    app.dispatch_intent(UiIntent::NewDraft).unwrap();
    app.selected_mut().transcript.status.clear();
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app.clipboard_request.is_none() && app.copy_menu.is_none());
    assert!(app.selected().transcript.status.is_empty());
}
#[test]
fn repeated_writes_to_the_same_path_copy_the_selected_call_not_latest_or_first() {
    let (mut app, owner) = begin();
    for (sequence, source) in [(1, "first version\n"), (2, "second version\n")] {
        add(
            &mut app,
            &owner,
            sequence,
            "write_file",
            ToolPresentation {
                kind: K::Write,
                target: Some("same.rs".into()),
                before: Some(String::new()),
                after: Some(source.into()),
                ..Default::default()
            },
            "receipt",
        );
    }
    finish(&mut app, &owner, 3);
    for (move_down, expected) in [(false, "first version\n"), (true, "second version\n")] {
        if move_down {
            key(&mut app, KeyCode::Down, KeyModifiers::NONE);
        }
        key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
        key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(app.clipboard_request.take().unwrap().text, expected);
    }
}
#[test]
fn incomplete_original_output_is_not_copyable_from_the_menu() {
    let mut app = refused_copy("prefix", 100);
    assert_eq!(
        app.copy_menu.as_ref().unwrap().action_error,
        Some("Couldn't copy.")
    );
    assert!(app.selected().transcript.status.is_empty());
    assert!(app.clipboard_request.is_none());
    assert!(!screen(&mut app, 80, 24).contains("unavailable"));
}

#[test]
fn oversized_output_is_not_copyable_from_the_menu() {
    let text = "x".repeat(1024 * 1024 + 1);
    let app = refused_copy(&text, text.len());
    assert_eq!(
        app.copy_menu.as_ref().unwrap().action_error,
        Some("That's too much text to copy.")
    );
    assert!(app.selected().transcript.status.is_empty());
    assert!(app.clipboard_request.is_none());
}

pub(super) fn dump_copy_refusal(dir: &std::path::Path) {
    let mut app = refused_copy("prefix", 100);
    crate::tui::test_support::dump_scene(dir, "copy-refusal", &mut app);
    let text = "x".repeat(1024 * 1024 + 1);
    let mut app = refused_copy(&text, text.len());
    crate::tui::test_support::dump_scene(dir, "copy-too-large", &mut app);
}

fn refused_copy(text: &str, content_chars: usize) -> TuiApp {
    let mut app = super::app();
    app.selected_mut().transcript.status.clear();
    let mut input = entry(101, "tool", text);
    input.message.tool_name = Some("file_read".into());
    input.content_chars = content_chars as u64;
    app.selected_mut()
        .transcript
        .transcript
        .upsert_entry(input)
        .unwrap();
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    app
}
#[test]
fn copy_without_a_selection_does_not_fall_back_to_first_tool() {
    let mut app = files();
    app.selected_mut().transcript.focused_tool = None;
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    assert!(app.copy_menu.is_none() && app.clipboard_request.is_none());
    assert!(app.selected().transcript.status.contains("Select a tool"));
}
#[test]
fn ctrl_o_and_a_click_work_while_reading_a_folded_group() {
    use crossterm::event::{Event, KeyEvent, MouseButton, MouseEvent, MouseEventKind};
    let (mut app, owner) = begin();
    let numeric_path = format!("{} files", usize::MAX);
    for (sequence, path) in [(1, numeric_path.as_str()), (2, "second.rs")] {
        add(
            &mut app,
            &owner,
            sequence,
            "file_read",
            ToolPresentation {
                kind: K::Read,
                target: Some(path.into()),
                ..Default::default()
            },
            "contents",
        );
    }
    observed(&mut app, &owner, 3, AgentEvent::RunCompleted);
    app.selected_mut()
        .transcript
        .transcript
        .set_tool_calls(ToolCallView::Compressed);
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE); // open the containing turn
    assert!(screen(&mut app, 120, 46).contains("2 tools"));

    // Ctrl+O reaches the toggle even though the transcript has focus.
    let ctrl_o = Event::Key(KeyEvent::new(KeyCode::Char('o'), KeyModifiers::CONTROL));
    crate::tui::terminal::dispatch(&mut app, ctrl_o.clone()).unwrap();
    assert!(screen(&mut app, 120, 46).contains("second.rs"));
    crate::tui::terminal::dispatch(&mut app, ctrl_o.clone()).unwrap();
    crate::tui::terminal::dispatch(&mut app, ctrl_o).unwrap();
    app.selected_mut().transcript.transcript.open_all_activity();

    let mut terminal = Terminal::new(TestBackend::new(120, 46)).unwrap();
    terminal::draw(&mut terminal, &mut app).unwrap();
    let buffer = terminal.backend().buffer();
    let row = (0..46u16)
        .find(|y| {
            (0..120u16)
                .map(|x| buffer[(x, *y)].symbol())
                .collect::<String>()
                .contains("2 tools")
        })
        .expect("folded summary row");
    assert!(!screen(&mut app, 120, 46).contains("second.rs"));
    crate::tui::terminal::dispatch(
        &mut app,
        Event::Mouse(MouseEvent {
            kind: MouseEventKind::Down(MouseButton::Left),
            column: 110, // inside the transcript, right of the navigation rail
            row,
            modifiers: KeyModifiers::NONE,
        }),
    )
    .unwrap();
    let opened = screen(&mut app, 120, 46);
    assert!(
        opened.contains(numeric_path.as_str()) && opened.contains("second.rs"),
        "{opened}"
    );
}

#[test]
fn tools_and_script_modes_render_at_terminal_sizes_without_changing_execution() {
    use kanto_contracts::device_preferences::CodemodeCallView;
    for no_color in [false, true] {
        for (width, height) in [(80, 24), (160, 48)] {
            let mut app = super::app();
            app.state.no_color = no_color;
            let mut app = TuiApp::new(app.state);
            let id = app.selected_id();
            let owner = app
                .sessions
                .begin_submission(id, "Read the file".into())
                .unwrap();
            started(&mut app, &owner, 7);
            add(
                &mut app,
                &owner,
                1,
                "exec",
                ToolPresentation {
                    arguments: serde_json::json!({"code":"return tools.read();"}),
                    ..Default::default()
                },
                "script output",
            );
            add(
                &mut app,
                &owner,
                2,
                "read",
                ToolPresentation {
                    kind: K::Read,
                    parent_call_id: Some("tool-1".into()),
                    script_method: Some("file.read".into()),
                    target: Some("lib.rs".into()),
                    ..Default::default()
                },
                "file contents",
            );
            finish(&mut app, &owner, 3);
            let view = &mut app.selected_mut().transcript.transcript;
            view.set_codemode_calls(CodemodeCallView::Tools);
            let tools = screen(&mut app, width, height);
            assert!(tools.contains("lib.rs"), "{tools}");
            app.selected_mut()
                .transcript
                .transcript
                .set_codemode_calls(CodemodeCallView::Script);
            let script = screen(&mut app, width, height);
            assert!(
                script.contains("Ran a script · 1 tool")
                    && script.contains("file.read")
                    && script.contains("script output"),
                "{script}"
            );
            assert_eq!(
                app.state.codemode,
                kanto_contracts::configuration::Codemode::Only
            );
        }
    }
}

#[test]
fn response_copy_queues_full_latest_completed_answer_not_streaming_or_tool_text() {
    let (mut app, owner) = begin();
    let exact = "  **Answer** 日本🙂\n".repeat(300);
    let mut saved = entry(
        1,
        "assistant",
        &exact.chars().take(4096).collect::<String>(),
    );
    saved.content_chars = exact.chars().count() as u64;
    app.selected_mut()
        .transcript
        .transcript
        .upsert_entry(entry(2, "assistant", "older"))
        .unwrap();
    // Canonical message IDs, not insertion order, determine the latest answer.
    saved.message.id = 3;
    app.selected_mut()
        .transcript
        .transcript
        .upsert_entry(saved)
        .unwrap();
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::AssistantDelta {
            text: "unfinished".into(),
        },
    );
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    app.selected_mut().transcript.content_pending = true;
    key(
        &mut app,
        KeyCode::Char('C'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert!(app.clipboard_request.is_none());
    let target = app
        .selected()
        .transcript
        .transcript
        .last_response()
        .unwrap();
    assert_eq!(
        app.selected().transcript.block_copy.as_ref(),
        Some(&(target.clone(), "Copy last response"))
    );
    let request = app
        .selected()
        .transcript
        .transcript
        .next_content_request(target.block)
        .unwrap();
    let tab = app.selected_id();
    let copy_owner = app
        .sessions
        .capture_request(tab, RequestKind::View)
        .unwrap();
    app.selected_mut().transcript.content_read = (copy_owner.request_generation, 0);
    app.dispatch_intent(UiIntent::ActivateTab(tab)).unwrap();
    assert!(app.selected().transcript.content_pending);
    app.apply_completion(Completion::Content(
        copy_owner,
        request,
        Ok(ContentPage {
            text: exact.chars().skip(4096).collect(),
            total_chars: exact.chars().count() as u64,
        }),
    ))
    .unwrap();
    assert_eq!(app.clipboard_request.take().unwrap().text, exact);
    add(
        &mut app,
        &owner,
        2,
        "read",
        ToolPresentation::default(),
        "not the answer",
    );
    key(
        &mut app,
        KeyCode::Char('c'),
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    assert_eq!(app.clipboard_request.take().unwrap().text, exact);
}

#[test]
fn terminal_copy_feedback_distinguishes_emission_unsupported_and_failure() {
    struct CopyInput {
        result: Option<anyhow::Result<bool>>,
    }
    impl terminal::InputSource for CopyInput {
        fn next_event(&mut self, _: std::time::Duration) -> anyhow::Result<Option<Event>> {
            unreachable!()
        }
        fn copy_text(&mut self, text: &str) -> anyhow::Result<bool> {
            assert_eq!(text, "answer 日本🙂");
            self.result.take().unwrap()
        }
    }
    for no_color in [false, true] {
        for (width, height) in [(80, 24), (160, 48)] {
            for outcome in [0, 1, 2, 3] {
                let mut app = super::app();
                app.state.no_color = no_color;
                app.clipboard_copy = true;
                app.selected_mut()
                    .transcript
                    .transcript
                    .upsert_entry(entry(1, "assistant", "answer 日本🙂"))
                    .unwrap();
                key(
                    &mut app,
                    KeyCode::Char('c'),
                    KeyModifiers::CONTROL | KeyModifiers::SHIFT,
                );
                assert!(app.toasts.is_empty());
                assert!(app.clipboard_request.is_some());
                app.clipboard_copy = outcome != 3;
                let mut input = CopyInput {
                    result: Some(match outcome {
                        0 | 3 => Ok(true),
                        1 => Ok(false),
                        _ => Err(anyhow::anyhow!("raw IO error")),
                    }),
                };
                let now = std::time::Instant::now();
                let feedback = terminal::copy_pending(&mut app, &mut input, now);
                assert_eq!(feedback.is_some(), outcome != 3);
                let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                terminal::draw(&mut terminal, &mut app).unwrap();
                assert_eq!(input.result.is_some(), outcome == 3);
                let shown = visible_cells(terminal.backend().buffer());
                assert_eq!(shown.contains("Copy request sent"), outcome == 0);
                assert_eq!(
                    shown.contains("Couldn't copy"),
                    outcome == 1 || outcome == 2
                );
                assert!(
                    !shown.contains("raw IO error") && !shown.contains("Clipboard unavailable")
                );
                println!(
                    "copy {width}x{height} NO_COLOR={no_color} outcome={outcome}:\n{:?}",
                    terminal.backend().buffer()
                );
            }
        }
    }
}

#[test]
fn copy_feedback_expires_without_clearing_a_newer_failure() {
    struct Emitted;
    impl terminal::InputSource for Emitted {
        fn next_event(&mut self, _: std::time::Duration) -> anyhow::Result<Option<Event>> {
            unreachable!()
        }
        fn copy_text(&mut self, _: &str) -> anyhow::Result<bool> {
            Ok(true)
        }
    }
    let mut app = super::app();
    app.clipboard_copy = true;
    app.selected_mut()
        .transcript
        .transcript
        .upsert_entry(entry(1, "assistant", "answer"))
        .unwrap();
    let now = std::time::Instant::now();
    for newer in [false, true] {
        app.toasts.clear();
        key(
            &mut app,
            KeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        terminal::copy_pending(&mut app, &mut Emitted, now).unwrap();
        if newer {
            app.status("Couldn't save");
        }
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        for (elapsed, visible) in [(3999, true), (4000, false)] {
            terminal
                .draw(|frame| {
                    rendering::render_at(
                        frame,
                        &app,
                        now + std::time::Duration::from_millis(elapsed),
                    );
                })
                .unwrap();
            let shown = visible_cells(terminal.backend().buffer());
            assert_eq!(shown.contains("Copy request sent"), visible);
            assert_eq!(shown.contains("Couldn't save"), newer);
        }
    }
}

#[test]
fn response_copy_disabled_queues_nothing() {
    for no_color in [false, true] {
        let mut app = super::app();
        app.state.no_color = no_color;
        let mut app = TuiApp::new(app.state);
        app.selected_mut()
            .transcript
            .transcript
            .upsert_entry(entry(1, "assistant", "answer"))
            .unwrap();
        app.clipboard_copy = false;
        key(
            &mut app,
            KeyCode::Char('c'),
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
        );
        app.handle_shortcut(ShortcutAction::CopyLastResponse)
            .unwrap();
        for (width, height) in [(80, 24), (160, 48)] {
            assert!(screen(&mut app, width, height).contains("answer"));
            assert!(app.clipboard_request.is_none());
        }
    }
}

#[test]
fn folded_reasoning_copies_full_unicode_after_authorized_paging() {
    for no_color in [false, true] {
        let mut app = super::app();
        app.state.no_color = no_color;
        let mut app = TuiApp::new(app.state);
        let exact = "  日本🙂 e\u{301}\n".repeat(600);
        let mut saved = entry(1, "thinking", &exact.chars().take(4096).collect::<String>());
        saved.content_chars = exact.chars().count() as u64;
        let block = app
            .selected_mut()
            .transcript
            .transcript
            .upsert_entry(saved)
            .unwrap();
        key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
        key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
        key(&mut app, KeyCode::Down, KeyModifiers::NONE);
        for (width, height) in [(80, 24), (160, 48)] {
            let shown = screen(&mut app, width, height);
            assert!(
                shown.contains("Copy reasoning") && !shown.contains("日本"),
                "{shown}"
            );
        }
        app.selected_mut().transcript.content_pending = true;
        key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
        assert!(app.clipboard_request.is_none());
        let target = app
            .selected()
            .transcript
            .transcript
            .reasoning_target(block)
            .unwrap();
        assert_eq!(
            app.selected().transcript.block_copy.as_ref(),
            Some(&(target, "Copy reasoning"))
        );
        let request = app
            .selected()
            .transcript
            .transcript
            .next_content_request(block)
            .unwrap();
        let owner = app
            .sessions
            .capture_request(app.selected_id(), RequestKind::View)
            .unwrap();
        app.apply_completion(Completion::Content(
            owner,
            request,
            Ok(ContentPage {
                text: exact.chars().skip(4096).collect(),
                total_chars: exact.chars().count() as u64,
            }),
        ))
        .unwrap();
        assert_eq!(app.clipboard_request.as_ref().unwrap().text, exact);
        struct IdleInput {
            waited: bool,
            copied: Option<String>,
        }
        impl terminal::InputSource for IdleInput {
            fn next_event(&mut self, _: std::time::Duration) -> anyhow::Result<Option<Event>> {
                if self.waited {
                    anyhow::bail!("end of input");
                }
                self.waited = true;
                Ok(None)
            }
            fn copy_text(&mut self, text: &str) -> anyhow::Result<bool> {
                self.copied = Some(text.into());
                Ok(true)
            }
        }
        let mut input = IdleInput {
            waited: false,
            copied: None,
        };
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        assert!(terminal::run_loop(&mut terminal, &mut app, &mut input).is_err());
        assert_eq!(input.copied.as_deref(), Some(exact.as_str()));
        app.clipboard_copy = false;
        key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
        assert!(app.clipboard_request.is_none());
        key(&mut app, KeyCode::Char('t'), KeyModifiers::CONTROL);
        assert!(screen(&mut app, 80, 24).contains("日本"));
    }
}

#[test]
fn stale_reasoning_copy_never_retargets_changed_text() {
    let (mut app, owner) = begin();
    observed(
        &mut app,
        &owner,
        1,
        AgentEvent::ThinkingDelta {
            text: "received".into(),
        },
    );
    key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    let block = app.selected().transcript.focused_tool.unwrap();
    let target = app
        .selected()
        .transcript
        .transcript
        .reasoning_target(block)
        .unwrap();
    observed(
        &mut app,
        &owner,
        2,
        AgentEvent::ThinkingDelta {
            text: " more".into(),
        },
    );
    app.copy_block(target, "Copy reasoning").unwrap();
    assert!(app.clipboard_request.is_none());
    key(&mut app, KeyCode::Char('c'), KeyModifiers::NONE);
    assert_eq!(app.clipboard_request.take().unwrap().text, "received more");
}

#[test]
fn tool_views_cycle_through_production_keys_at_terminal_sizes() {
    for no_color in [false, true] {
        for (width, height) in [(80, 24), (160, 48)] {
            let mut app = super::app();
            app.state.no_color = no_color;
            let mut app = TuiApp::new(app.state);
            for (id, path) in [(1, "first.rs"), (2, "second.rs")] {
                let mut input = entry(id, "tool", "saved body");
                input.message.tool_name = Some("file_read".into());
                input.message.tool_success = Some(id == 1);
                input.message.tool_presentation_json = Some(
                    serde_json::to_string(&ToolPresentation {
                        kind: K::Read,
                        title: "Read".into(),
                        target: Some(path.into()),
                        ..Default::default()
                    })
                    .unwrap(),
                );
                app.selected_mut()
                    .transcript
                    .transcript
                    .upsert_entry(input)
                    .unwrap();
            }
            key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
            for mode in [
                ToolCallView::Minimal,
                ToolCallView::Compressed,
                ToolCallView::Full,
            ] {
                assert_eq!(app.selected().transcript.transcript.tool_calls(), mode);
                app.selected_mut().transcript.transcript.open_all_activity();
                key(&mut app, KeyCode::F(11), KeyModifiers::NONE);
                let before = screen(&mut app, width, height);
                assert_eq!(before.contains("saved body"), mode == ToolCallView::Full);
                assert_eq!(before.contains("✗ 1"), true);
                if mode != ToolCallView::Compressed {
                    assert!(
                        before.contains("first.rs") && before.contains("second.rs"),
                        "{mode:?} {width}x{height}:\n{before}"
                    );
                }
                key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
                let after = screen(&mut app, width, height);
                if mode == ToolCallView::Compressed {
                    assert!(after.contains("first.rs") && after.contains("second.rs"));
                } else {
                    assert_ne!(before, after);
                }
                key(&mut app, KeyCode::Char('o'), KeyModifiers::CONTROL);
            }
            assert_eq!(
                app.selected().transcript.transcript.tool_calls(),
                ToolCallView::Minimal
            );
        }
    }
}
