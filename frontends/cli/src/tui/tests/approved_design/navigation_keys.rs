//! Mounted pane focus versus workspace sections, with retained owners and loopback DTOs.
use super::*;

const SHIFT_CTRL: KeyModifiers = KeyModifiers::CONTROL.union(KeyModifiers::SHIFT);
const PAIRS: [(KeyCode, KeyCode); 3] = [
    (KeyCode::Left, KeyCode::Right),
    (KeyCode::Char('h'), KeyCode::Char('l')),
    (KeyCode::Char('H'), KeyCode::Char('L')),
];

fn section(app: &TuiApp) -> WorkbenchSection {
    app.selected()
        .workbench
        .pane
        .as_ref()
        .unwrap()
        .projection()
        .section
}
fn query(app: &TuiApp) -> String {
    let rows = app.sidebar.palette.rows();
    app.sidebar.palette.projection(&rows).unwrap().query.into()
}

#[test]
fn control_focus_keeps_both_panes_open_without_editing_or_cycling_at_every_width() {
    for no_color in [false, true] {
        for (width, height) in [(186, 46), (120, 36), (80, 24), (13, 7)] {
            let daemon = fixture_daemon();
            let runtime = runtime();
            let mut app = fixture_with_color(&daemon, &runtime, no_color);
            open(&mut app, "greeting.rs");
            key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
            paste(&mut app, "// retained\n");
            key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
            let address = file(&app) as *const _;
            let source = file(&app).source();
            let revision = file(&app).revision();
            let selection = file(&app).selections().to_vec();
            let cursor = app.selected().editor.cursor_byte();
            app.open_sidebar(None).unwrap();
            paste(&mut app, "retained query");
            let scope = app.sidebar.scope;
            for (left, right) in PAIRS {
                screen(&mut app, width, height);
                assert!(app.sidebar.focused);
                key(&mut app, left, KeyModifiers::CONTROL);
                assert!(
                    app.sidebar.focused,
                    "left edge must not wrap, close or go Back"
                );
                key(&mut app, right, KeyModifiers::CONTROL);
                screen(&mut app, width, height);
                assert!(!app.sidebar.focused && app.sidebar.visible);
                assert_eq!(app.selected().transcript.focus, FocusTarget::Composer);
                assert!(
                    app.workbench_geometry(app.sidebar.geometry(app.viewport).remaining)
                        .chat
                        .width
                        > 0,
                    "chat must really be painted when it receives focus"
                );
                assert_eq!(
                    app.cursor_style(),
                    crossterm::cursor::SetCursorStyle::SteadyBar
                );
                key(&mut app, right, KeyModifiers::CONTROL);
                screen(&mut app, width, height);
                assert_eq!(app.selected().transcript.focus, FocusTarget::Workbench);
                assert!(app
                    .workbench_geometry(app.sidebar.geometry(app.viewport).remaining)
                    .pane
                    .is_some());
                assert_eq!(
                    app.cursor_style(),
                    crossterm::cursor::SetCursorStyle::SteadyBlock
                );
                key(&mut app, right, KeyModifiers::CONTROL);
                assert_eq!(
                    section(&app),
                    WorkbenchSection::Editor,
                    "right edge must not cycle sections"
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
                assert_eq!(
                    app.selected()
                        .workbench
                        .pane
                        .as_ref()
                        .unwrap()
                        .projection()
                        .split_percent,
                    54
                );
                key(&mut app, left, KeyModifiers::CONTROL);
                key(&mut app, left, KeyModifiers::CONTROL);
                screen(&mut app, width, height);
                assert!(app.sidebar.visible && app.sidebar.focused);
                assert!(app.sidebar.geometry(app.viewport).rail.is_some());
                assert_eq!(app.sidebar.scope, scope);
                assert_eq!(query(&app), "retained query");
                assert_eq!(file(&app) as *const _, address);
                assert_eq!(file(&app).source(), source);
                assert_eq!(file(&app).revision(), revision);
                assert_eq!(file(&app).selections(), selection);
                assert_eq!(app.selected().editor.cursor_byte(), cursor);
                assert_eq!(app.selected().editor.text(), "retained composer 界👩‍💻");
                assert_eq!(
                    app.selected().context.attachments,
                    ["synthetic-saved-custody"]
                );
            }
            key(&mut app, KeyCode::Right, KeyModifiers::CONTROL);
            key(&mut app, KeyCode::Right, KeyModifiers::CONTROL);
            key(&mut app, KeyCode::Char('u'), KeyModifiers::NONE);
            assert_eq!(
                file(&app).source(),
                SOURCE,
                "Undo owner survived all focus transfers"
            );
            app.dispatch_intent(UiIntent::CloseWorkbench).unwrap();
            key(&mut app, KeyCode::Right, KeyModifiers::CONTROL);
            assert_eq!(app.selected().transcript.focus, FocusTarget::Composer);
            assert!(
                !app.selected().workbench.is_open(),
                "focus does not reopen a deliberately hidden pane"
            );
            assert_eq!(daemon.count(OPEN), 1);
            no_effects(&daemon);
        }
    }
}

#[test]
fn shifted_arrows_and_letters_switch_views_both_ways_without_resizing_or_effects() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, "greeting.rs");
    key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
    paste(&mut app, "// unsaved\n");
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    let address = file(&app) as *const _;
    let source = file(&app).source();
    let selected = app.selected_id();
    for (left, right) in PAIRS {
        for code in [left, right] {
            key(&mut app, code, KeyModifiers::ALT);
        }
        assert_eq!(section(&app), WorkbenchSection::Editor);
        key(&mut app, right, SHIFT_CTRL);
        assert_eq!(section(&app), WorkbenchSection::Subagents);
        key(&mut app, right, SHIFT_CTRL);
        assert_eq!(
            section(&app),
            WorkbenchSection::Terminal,
            "next wraps at last section"
        );
        key(&mut app, left, SHIFT_CTRL);
        assert_eq!(section(&app), WorkbenchSection::Subagents);
        key(&mut app, left, SHIFT_CTRL);
        assert_eq!(section(&app), WorkbenchSection::Editor);
        key(&mut app, left, SHIFT_CTRL);
        assert_eq!(section(&app), WorkbenchSection::Terminal);
        key(&mut app, left, SHIFT_CTRL);
        assert_eq!(
            section(&app),
            WorkbenchSection::Subagents,
            "previous wraps at first section"
        );
        key(&mut app, right, SHIFT_CTRL);
        assert_eq!(section(&app), WorkbenchSection::Terminal);
        key(&mut app, right, SHIFT_CTRL);
        assert_eq!(section(&app), WorkbenchSection::Editor);
        assert_eq!(app.selected().transcript.focus, FocusTarget::Workbench);
        assert_eq!(
            app.selected()
                .workbench
                .pane
                .as_ref()
                .unwrap()
                .projection()
                .split_percent,
            54
        );
        assert_eq!(file(&app) as *const _, address);
        assert_eq!(file(&app).source(), source);
    }
    key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
    assert_eq!(section(&app), WorkbenchSection::Subagents);
    key(&mut app, KeyCode::F(6), KeyModifiers::SHIFT);
    assert_eq!(section(&app), WorkbenchSection::Editor);
    key(&mut app, KeyCode::PageDown, SHIFT_CTRL);
    assert_eq!(
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .projection()
            .split_percent,
        56
    );
    key(&mut app, KeyCode::PageUp, SHIFT_CTRL);
    assert_eq!(
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .projection()
            .split_percent,
        54
    );
    assert_eq!(
        app.selected_id(),
        selected,
        "resize must not activate another global chat"
    );
    assert_eq!(daemon.count("/api/projects/terminal/start"), 0);
    assert_eq!(app.selected().editor.text(), "retained composer 界👩‍💻");
    no_effects(&daemon);
}

#[test]
fn focus_and_section_keys_respect_command_search_path_and_language_forms() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, "greeting.rs");
    let controls = [
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Char('h'),
        KeyCode::Char('l'),
        KeyCode::Char('H'),
        KeyCode::Char('L'),
    ];
    app.dispatch_intent(UiIntent::OpenPicker(PickerKind::Commands))
        .unwrap();
    for modifiers in [KeyModifiers::CONTROL, SHIFT_CTRL] {
        for code in controls {
            key(&mut app, code, modifiers);
        }
    }
    assert!(app.selected().transcript.palette.is_open());
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    for (code, modifiers) in [
        (KeyCode::F(7), KeyModifiers::NONE),
        (KeyCode::Char('f'), KeyModifiers::CONTROL),
        (KeyCode::Char(':'), KeyModifiers::NONE),
        (KeyCode::F(9), KeyModifiers::NONE),
    ] {
        key(&mut app, code, modifiers);
        for modifiers in [KeyModifiers::CONTROL, SHIFT_CTRL] {
            for code in controls {
                key(&mut app, code, modifiers);
            }
        }
        key(&mut app, KeyCode::PageDown, SHIFT_CTRL);
        key(&mut app, KeyCode::F(6), KeyModifiers::NONE);
        let pane = app.selected().workbench.pane.as_ref().unwrap();
        assert!(pane.projection().open);
        assert_eq!(section(&app), WorkbenchSection::Editor);
        assert_eq!(app.selected().transcript.focus, FocusTarget::Workbench);
        assert_eq!(pane.projection().split_percent, 54);
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    }
    key(&mut app, KeyCode::Left, KeyModifiers::CONTROL);
    assert_eq!(app.selected().transcript.focus, FocusTarget::Composer);
    assert_eq!(file(&app).source(), SOURCE);
    no_effects(&daemon);
}

#[test]
fn terminal_input_receives_control_navigation_and_shifted_aliases_exactly() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    start_terminal(&mut app);
    let cases = [
        (KeyCode::Char('h'), KeyModifiers::CONTROL, "\x08"),
        (KeyCode::Char('l'), KeyModifiers::CONTROL, "\x0c"),
        (KeyCode::Left, KeyModifiers::CONTROL, "\x1b[1;5D"),
        (KeyCode::Right, KeyModifiers::CONTROL, "\x1b[1;5C"),
        (KeyCode::Left, SHIFT_CTRL, "\x1b[1;6D"),
        (KeyCode::Right, SHIFT_CTRL, "\x1b[1;6C"),
        (KeyCode::Char('h'), SHIFT_CTRL, "\x08"),
        (KeyCode::Char('H'), SHIFT_CTRL, "\x08"),
        (KeyCode::Char('l'), SHIFT_CTRL, "\x0c"),
        (KeyCode::Char('L'), SHIFT_CTRL, "\x0c"),
        (KeyCode::PageUp, SHIFT_CTRL, "\x1b[5;6~"),
        (KeyCode::PageDown, SHIFT_CTRL, "\x1b[6;6~"),
        (KeyCode::Left, KeyModifiers::ALT, "\x1b[1;3D"),
        (KeyCode::Right, KeyModifiers::ALT, "\x1b[1;3C"),
        (KeyCode::Char('['), KeyModifiers::ALT, "\x1b["),
        (KeyCode::Char(']'), KeyModifiers::ALT, "\x1b]"),
    ];
    let tab = app.selected_id();
    for (index, (code, modifiers, _)) in cases.iter().enumerate() {
        key(&mut app, *code, *modifiers);
        await_text(&mut app, &format!("Accepted inputs: {}", index + 1));
        assert_eq!(app.selected_id(), tab);
        assert_eq!(app.selected().transcript.focus, FocusTarget::Workbench);
        let pane = app.selected().workbench.pane.as_ref().unwrap();
        assert!(pane.projection().open);
        assert_eq!(section(&app), WorkbenchSection::Terminal);
        assert_eq!(pane.projection().split_percent, 54);
    }
    {
        let requests = daemon.requests.lock().unwrap();
        let inputs: Vec<_> = requests
            .iter()
            .filter(|(path, body)| {
                path == TERMINAL_COMMAND && body["request"]["action"]["kind"] == "input"
            })
            .map(|(_, body)| body["request"]["action"]["text"].as_str().unwrap())
            .collect();
        assert_eq!(
            inputs,
            cases.iter().map(|(_, _, bytes)| *bytes).collect::<Vec<_>>()
        );
    }
    navigation(&mut app);
    let count = daemon.count(TERMINAL_COMMAND);
    key(&mut app, KeyCode::Char('h'), KeyModifiers::CONTROL);
    assert_eq!(app.selected().transcript.focus, FocusTarget::Composer);
    assert!(app.selected().workbench.is_open());
    key(&mut app, KeyCode::Char('l'), KeyModifiers::CONTROL);
    mode(&mut app, "NAVIGATION");
    key(&mut app, KeyCode::Char('l'), KeyModifiers::CONTROL);
    assert_eq!(
        section(&app),
        WorkbenchSection::Terminal,
        "focus at right edge does not cycle"
    );
    key(&mut app, KeyCode::Char('L'), SHIFT_CTRL);
    assert_eq!(section(&app), WorkbenchSection::Editor);
    key(&mut app, KeyCode::Char('H'), SHIFT_CTRL);
    mode(&mut app, "NAVIGATION");
    assert_eq!(
        daemon.count(TERMINAL_COMMAND),
        count,
        "local navigation never writes the shell"
    );
    assert_eq!(daemon.count("/api/projects/terminal/start"), 1);
    no_effects(&daemon);
}

#[test]
fn projectless_subagents_keep_focus_and_skip_unavailable_sections_without_a_fake_project() {
    let daemon = fixture_daemon();
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    app.selected_mut().workbench.pane = None;
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Subagents))
        .unwrap();
    for (left, right) in PAIRS {
        key(&mut app, left, SHIFT_CTRL);
        key(&mut app, right, SHIFT_CTRL);
    }
    assert!(app.selected().workbench.projectless_subagents_open);
    assert_eq!(app.selected().workbench.projectless_split, 54);
    assert!(app.selected().workbench.pane.is_none());
    key(&mut app, KeyCode::PageDown, SHIFT_CTRL);
    assert_eq!(app.selected().workbench.projectless_split, 56);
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
    key(&mut app, KeyCode::Char('s'), KeyModifiers::NONE);
    assert!(app
        .selected()
        .workbench
        .subagents
        .as_ref()
        .unwrap()
        .input_is_modal());
    key(&mut app, KeyCode::Char('h'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Char('L'), SHIFT_CTRL);
    assert_eq!(app.selected().transcript.focus, FocusTarget::Workbench);
    assert!(app
        .selected()
        .workbench
        .subagents
        .as_ref()
        .unwrap()
        .input_is_modal());
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('h'), KeyModifiers::CONTROL);
    assert!(app.selected().workbench.projectless_subagents_open);
    assert_eq!(app.selected().transcript.focus, FocusTarget::Composer);
    assert!(screen(&mut app, 80, 24).contains("retained composer"));
    key(&mut app, KeyCode::Char('l'), KeyModifiers::CONTROL);
    assert!(screen(&mut app, 80, 24).contains("Subagents"));
    assert!(app.selected().workbench.pane.is_none());
    no_effects(&daemon);
}

#[test]
fn missing_panes_and_modal_confirmation_never_turn_focus_shortcuts_into_edits() {
    let mut app = super::super::app();
    paste(&mut app, "retained draft");
    app.selected_mut().editor.left();
    let cursor = app.selected().editor.cursor_byte();
    let revision = app.selected().editor.revision();
    for modifiers in [KeyModifiers::CONTROL, SHIFT_CTRL] {
        for (left, right) in PAIRS {
            key(&mut app, left, modifiers);
            key(&mut app, right, modifiers);
        }
    }
    assert_eq!(app.selected().editor.cursor_byte(), cursor);
    assert_eq!(app.selected().editor.revision(), revision);
    assert!(!app.sidebar.visible && !app.selected().workbench.is_open());
    app.open_sidebar(None).unwrap();
    app.close_confirmation = Some(app.selected_id());
    key(&mut app, KeyCode::Right, KeyModifiers::CONTROL);
    key(&mut app, KeyCode::Right, SHIFT_CTRL);
    assert!(app.sidebar.focused && app.close_confirmation.is_some());
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    terminal::dispatch(
        &mut app,
        Event::Key(KeyEvent::new_with_kind(
            KeyCode::Right,
            KeyModifiers::CONTROL,
            crossterm::event::KeyEventKind::Release,
        )),
    )
    .unwrap();
    assert!(app.sidebar.focused, "release events never move focus");
    assert_eq!(app.selected().editor.text(), "retained draft");
}
