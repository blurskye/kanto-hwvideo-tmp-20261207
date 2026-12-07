//! Mounted Dust-style workspace regressions. All backend replies below are
//! synthetic public DTOs, not Tree-sitter/LSP execution or host PTY evidence.
use super::*;
mod dust_fixture;
mod dust_language;
use dust_fixture::{daemon, Fault};

const PATH: &str = "src/greeting.rs";
const SOURCE: &str = "pub fn greeting(name: &str) -> String {\n  format!(\"Hello, {name}!\")\n}\n\n// 界e\u{301}👩‍💻\n";
const LIST: &str = "/api/projects/files/list";
const START: &str = "/api/projects/terminal/start";
const LANGUAGE_OPEN: &str = "/api/projects/language/open";
const LANGUAGE_CHANGE: &str = "/api/projects/language/change";
const SYNTAX: &str = "/api/projects/language/syntax";
const LSP: &str = "/api/projects/language/lsp";
const VALIDATE: &str = "/api/projects/language/validate-edits";

/// CompletedFrame is the oracle: TestBackend replay alone can retain the wrong
/// cell after a wide glyph. Use production render and identical root feedback.
fn painted(app: &mut TuiApp, width: u16, height: u16) -> ratatui::buffer::Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    let mut feedback = None;
    let area = Rect::new(0, 0, width, height);
    let completed = terminal
        .draw(|frame| {
            app.viewport = frame.area();
            app.prepare_navigation_draw(frame.area());
            feedback = Some(render(frame, app));
        })
        .unwrap();
    let buffer = completed.buffer.clone();
    app.feedback(feedback.unwrap());
    app.navigation_painted(area);
    buffer
}
fn tick(app: &mut TuiApp) {
    app.drain_runtime_events().unwrap();
    app.poll(Rect::new(0, 0, 186, 46)).unwrap();
    painted(app, 186, 46);
}
fn wait_io(app: &mut TuiApp, done: impl Fn() -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(8);
    loop {
        tick(app);
        if done() {
            return;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "synthetic request progression timed out"
        );
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
}
fn requests<T: serde::de::DeserializeOwned>(daemon: &Loopback, route: &str) -> Vec<T> {
    daemon
        .requests
        .lock()
        .unwrap()
        .iter()
        .filter(|(path, _)| path == route)
        .map(|(_, body)| serde_json::from_value(body["request"].clone()).unwrap())
        .collect()
}
fn inputs(daemon: &Loopback) -> Vec<(String, bool)> {
    requests::<TerminalCommand>(daemon, TERMINAL_COMMAND)
        .into_iter()
        .filter_map(|request| match request.action {
            TerminalAction::Input { text, paste } => Some((text, paste)),
            _ => None,
        })
        .collect()
}
fn input_bytes(daemon: &Loopback) -> String {
    inputs(daemon).into_iter().map(|(text, _)| text).collect()
}
fn terminal_focused(app: &TuiApp) -> bool {
    app.selected()
        .workbench
        .pane
        .as_ref()
        .unwrap()
        .terminal_focused()
}
fn dock_start(app: &mut TuiApp) {
    key(app, KeyCode::F(12), KeyModifiers::NONE);
    assert!(terminal_focused(app));
    tick(app); // start captures the actual dock geometry, not standalone size
    key(app, KeyCode::F(2), KeyModifiers::NONE);
    painted(app, 186, 46);
    key(app, KeyCode::Enter, KeyModifiers::NONE);
    await_text(app, "greeting ready");
}
pub(super) fn dump_editor_scene(dir: &std::path::Path) {
    let daemon = daemon(Fault::SaveRejected);
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    nested_tree(&mut app);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    open(&mut app, PATH);
    await_text(&mut app, "pub fn greeting");
    crate::tui::test_support::dump_scene(dir, "workbench-editor", &mut app);
    edited(&mut app);
    key(&mut app, KeyCode::Char('s'), KeyModifiers::CONTROL);
    await_text(&mut app, "Couldn't save the file.");
    crate::tui::test_support::dump_scene(dir, "workbench-editor-save-rejected", &mut app);
}

fn nested_tree(app: &mut TuiApp) {
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))
        .unwrap();
    await_text(app, "README.md");
    // Root, docs, src, tests, Cargo.toml, README.md: presentation sorts dirs first.
    key(app, KeyCode::Home, KeyModifiers::NONE);
    key(app, KeyCode::Down, KeyModifiers::NONE);
    key(app, KeyCode::Right, KeyModifiers::NONE);
    await_text(app, "usage.md");
    key(app, KeyCode::Home, KeyModifiers::NONE);
    for _ in 0..3 {
        key(app, KeyCode::Down, KeyModifiers::NONE);
    }
    key(app, KeyCode::Right, KeyModifiers::NONE);
    await_text(app, "greeting.rs");
    key(app, KeyCode::Right, KeyModifiers::NONE); // first child: src/tests
    key(app, KeyCode::Right, KeyModifiers::NONE); // expand only this child
    await_text(app, "unicode.rs");
}
fn edited(app: &mut TuiApp) -> String {
    key(app, KeyCode::Char('i'), KeyModifiers::NONE);
    paste(app, "// retained change\n");
    key(app, KeyCode::Esc, KeyModifiers::NONE);
    assert!(file(app).dirty());
    file(app).source()
}

#[test]
fn mounted_dust_dock_keeps_one_terminal_exact_ctrl_input_and_original_prefix_owner() {
    let daemon = daemon(Fault::None);
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, PATH);
    let changed = edited(&mut app);
    let address = file(&app) as *const _;
    let composer = app.selected().editor.text().to_owned();
    dock_start(&mut app);
    let sidebar = (app.sidebar.visible, app.sidebar.focused);
    for (code, expected) in [
        (KeyCode::Char('b'), "\x02"),
        (KeyCode::Left, "\x1b[1;5D"),
        (KeyCode::Right, "\x1b[1;5C"),
    ] {
        let before = input_bytes(&daemon);
        key(&mut app, code, KeyModifiers::CONTROL);
        wait_io(&mut app, || {
            input_bytes(&daemon) == format!("{before}{expected}")
        });
        assert!(terminal_focused(&app));
        assert_eq!(
            (app.sidebar.visible, app.sidebar.focused),
            sidebar,
            "Ctrl+B belongs to the shell"
        );
    }
    paste(&mut app, "echo 界\n");
    wait_io(&mut app, || {
        inputs(&daemon)
            .iter()
            .any(|(text, paste)| *paste && text == "echo 界\n")
    });
    key(&mut app, KeyCode::Char('\\'), KeyModifiers::CONTROL);
    key(&mut app, KeyCode::F(12), KeyModifiers::NONE); // release prefix to its originating shell
    assert!(!terminal_focused(&app));
    assert_eq!(file(&app).source(), changed);
    key(&mut app, KeyCode::F(12), KeyModifiers::NONE);
    key(&mut app, KeyCode::Char('n'), KeyModifiers::CONTROL); // must not complete the old chord
    wait_io(&mut app, || input_bytes(&daemon).ends_with("\x1c\x0e"));
    mode(&mut app, "INPUT");
    navigation(&mut app);
    let exact = input_bytes(&daemon);
    key(&mut app, KeyCode::Char('i'), KeyModifiers::NONE);
    assert_eq!(
        input_bytes(&daemon),
        exact,
        "navigation escape and i are local mode actions"
    );
    key(&mut app, KeyCode::F(12), KeyModifiers::SHIFT);
    assert!(!terminal_focused(&app));
    assert!(!screen(&mut app, 186, 46).contains("greeting ready"));
    key(&mut app, KeyCode::F(12), KeyModifiers::NONE);
    await_text(&mut app, "greeting ready");
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Terminal))
        .unwrap();
    await_text(&mut app, "greeting ready");
    key(&mut app, KeyCode::F(12), KeyModifiers::NONE);
    assert!(!terminal_focused(&app));
    assert_eq!(
        app.selected()
            .workbench
            .pane
            .as_ref()
            .unwrap()
            .projection()
            .section,
        WorkbenchSection::Editor
    );
    assert!(screen(&mut app, 186, 46).contains("greeting ready"));
    assert_eq!(file(&app) as *const _, address);
    key(&mut app, KeyCode::Char('u'), KeyModifiers::NONE);
    assert_eq!(file(&app).source(), SOURCE);
    assert!(!file(&app).dirty());
    assert_eq!(app.selected().editor.text(), composer);
    assert_eq!(
        app.selected().context.attachments,
        ["synthetic-saved-custody"]
    );
    assert_eq!(daemon.count(START), 1);
    assert_eq!(daemon.count(OPEN), 1);
    assert_eq!(
        input_bytes(&daemon),
        "\x02\x1b[1;5D\x1b[1;5Cecho 界\n\x1c\x0e"
    );
    no_effects(&daemon);
}

#[test]
fn mounted_dust_resize_uses_acknowledged_dock_geometry_and_input_keeps_resize_chords() {
    let daemon = daemon(Fault::None);
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, PATH);
    dock_start(&mut app);
    let start: Vec<StartTerminal> = requests(&daemon, START);
    let initial = start[0].size;
    // Compact terminal chrome has one header and one status row in a height-12 dock.
    assert_eq!(initial.rows, 10);
    key(
        &mut app,
        KeyCode::Up,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    wait_io(&mut app, || input_bytes(&daemon) == "\x1b[1;6A");
    assert!(
        requests::<TerminalCommand>(&daemon, TERMINAL_COMMAND)
            .iter()
            .all(|r| !matches!(r.action, TerminalAction::Resize { .. })),
        "INPUT owns the resize chord literally"
    );
    key(&mut app, KeyCode::F(12), KeyModifiers::NONE);
    key(
        &mut app,
        KeyCode::Up,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    wait_io(&mut app, || {
        requests::<TerminalCommand>(&daemon, TERMINAL_COMMAND).iter().any(|r|
        matches!(r.action, TerminalAction::Resize { size } if size.rows == initial.rows + 2 && size.cols == initial.cols))
    });
    key(
        &mut app,
        KeyCode::Down,
        KeyModifiers::CONTROL | KeyModifiers::SHIFT,
    );
    wait_io(&mut app, || {
        requests::<TerminalCommand>(&daemon, TERMINAL_COMMAND)
            .iter()
            .filter_map(|r| match r.action {
                TerminalAction::Resize { size } => Some(size),
                _ => None,
            })
            .last()
            == Some(initial)
    });
    assert_eq!(file(&app).source(), SOURCE);
    assert_eq!(daemon.count(START), 1);
    no_effects(&daemon);
}

#[test]
fn mounted_dust_forms_and_nonpress_f12_do_not_transfer_focus_or_start_a_terminal() {
    use crossterm::event::KeyEventKind;
    let daemon = daemon(Fault::None);
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    open(&mut app, PATH);
    for opener in [
        (KeyCode::F(7), KeyModifiers::NONE),
        (KeyCode::Char('f'), KeyModifiers::CONTROL),
        (KeyCode::F(9), KeyModifiers::NONE),
    ] {
        key(&mut app, opener.0, opener.1);
        painted(&mut app, 186, 46);
        key(&mut app, KeyCode::F(12), KeyModifiers::NONE);
        assert!(!terminal_focused(&app));
        key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    }
    for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
        terminal::dispatch(
            &mut app,
            Event::Key(KeyEvent::new_with_kind(
                KeyCode::F(12),
                KeyModifiers::NONE,
                kind,
            )),
        )
        .unwrap();
        assert!(!terminal_focused(&app));
    }
    assert_eq!(file(&app).source(), SOURCE);
    assert_eq!(daemon.count(START), 0);
    no_effects(&daemon);
}

#[test]
fn mounted_dust_nested_tree_is_lazy_exact_and_retains_dirty_buffers_in_narrow_drawer() {
    use kanto_contracts::projects::file_tree::ListDirectory;
    let daemon = daemon(Fault::None);
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    nested_tree(&mut app);
    let listed: Vec<_> = requests::<ListDirectory>(&daemon, LIST)
        .into_iter()
        .map(|r| r.target.path)
        .collect();
    assert_eq!(
        listed,
        ["", "docs", "src", "src/tests"],
        "no recursive or ambient listing"
    );
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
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
    assert_eq!(file(&app).target.path, "src/tests/unicode.rs");
    let changed = edited(&mut app);
    let address = file(&app) as *const _;
    key(&mut app, KeyCode::Char('e'), KeyModifiers::CONTROL);
    let narrow = painted(&mut app, 60, 24);
    assert!(narrow
        .content
        .iter()
        .map(|c| c.symbol())
        .collect::<String>()
        .contains(" unicode.rs"));
    key(&mut app, KeyCode::Left, KeyModifiers::NONE); // file -> src/tests
    key(&mut app, KeyCode::Left, KeyModifiers::NONE); // collapse
    assert!(!screen(&mut app, 60, 24).contains(" unicode.rs"));
    key(&mut app, KeyCode::Right, KeyModifiers::NONE); // cached expansion
    assert!(screen(&mut app, 60, 24).contains(" unicode.rs"));
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    assert_eq!(file(&app) as *const _, address);
    assert_eq!(file(&app).source(), changed);
    key(&mut app, KeyCode::Char('u'), KeyModifiers::NONE);
    assert_eq!(file(&app).source(), SOURCE);
    assert_eq!(daemon.count(LIST), 4);
    assert_eq!(daemon.count(OPEN), 1);
    no_effects(&daemon);
}

#[test]
fn mounted_dust_wrong_project_listing_cannot_publish_names_or_open_a_file() {
    let daemon = daemon(Fault::DirectoryScope);
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    app.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))
        .unwrap();
    app.poll(Rect::new(0, 0, 186, 46)).unwrap();
    pump(&mut app, |_| daemon.count(LIST) > 0);
    let visible = screen(&mut app, 186, 46);
    assert!(!visible.contains("README.md") && !visible.contains("Cargo.toml"));
    key(&mut app, KeyCode::Down, KeyModifiers::NONE);
    key(&mut app, KeyCode::Enter, KeyModifiers::NONE);
    assert!(app
        .selected()
        .workbench
        .pane
        .as_ref()
        .unwrap()
        .selected_buffer()
        .is_none());
    assert_eq!(daemon.count(OPEN), 0);
    no_effects(&daemon);
}

#[test]
fn mounted_dust_no_color_completed_frame_wide_cells_and_tiny_focus_keep_source() {
    let daemon = daemon(Fault::None);
    let runtime = runtime();
    let mut app = fixture_with_color(&daemon, &runtime, true);
    open(&mut app, PATH);
    dock_start(&mut app);
    key(&mut app, KeyCode::F(12), KeyModifiers::NONE);
    let frame = painted(&mut app, 186, 46);
    // Distinguish source (next grapheme é), terminal (next glyph g), and the
    // retained composer, which independently contains its own wide character.
    for next in ["e\u{301}", "g"] {
        let cells = frame
            .content
            .windows(3)
            .find(|c| c[0].symbol() == "界" && c[2].symbol() == next)
            .expect("source and terminal must each render their own wide glyph");
        assert_eq!(
            cells[1].symbol(),
            " ",
            "wide continuation cell is not a second glyph"
        );
    }
    assert!(frame.content.iter().any(|c| c.symbol() == "e\u{301}"));
    assert!(frame.content.iter().any(|c| c.symbol() == "👩‍💻"));
    for terminal_focus in [false, true] {
        if terminal_focus {
            key(&mut app, KeyCode::F(12), KeyModifiers::NONE);
        }
        assert_eq!(terminal_focused(&app), terminal_focus);
        for (width, height) in [(186, 46), (120, 36), (80, 24), (13, 7), (2, 2), (1, 1)] {
            let frame = painted(&mut app, width, height);
            assert_eq!(frame.area, Rect::new(0, 0, width, height));
            for cell in &frame.content {
                assert_eq!(cell.fg, Color::Reset);
                assert_eq!(cell.bg, Color::Reset);
            }
            let bytes = ansi_bytes(&mut app, width, height);
            for rgb in [b"38;2;", b"48;2;"] {
                assert!(!bytes.windows(rgb.len()).any(|w| w == rgb));
            }
            assert_eq!(file(&app).source(), SOURCE);
            assert_eq!(terminal_focused(&app), terminal_focus);
        }
    }
    assert_eq!(daemon.count(START), 1);
    no_effects(&daemon);
}

#[test]
fn mounted_dust_small_window_keeps_tree_rows_source_and_terminal_visible() {
    let daemon = daemon(Fault::None);
    let runtime = runtime();
    let mut app = fixture(&daemon, &runtime);
    nested_tree(&mut app);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    open(&mut app, PATH);
    dock_start(&mut app);
    key(&mut app, KeyCode::F(12), KeyModifiers::NONE);
    for terminal_focus in [false, true] {
        if terminal_focus {
            key(&mut app, KeyCode::F(12), KeyModifiers::NONE);
        }
        for (width, height) in [(186, 46), (120, 36), (80, 24)] {
            let frame = painted(&mut app, width, height);
            let visible = frame
                .content
                .iter()
                .map(|cell| cell.symbol())
                .collect::<String>();
            assert!(
                visible.contains(" tests"),
                "{width}x{height}: show actual tree rows, not only Files chrome"
            );
            assert!(
                !visible.contains("fixture-project"),
                "authorized project ID is not explorer chrome"
            );
            assert_eq!(
                visible.matches("Explorer").count(),
                1,
                "one root header, not stacked root labels"
            );
            assert!(
                visible.contains("pub fn greeting"),
                "{width}x{height}: source remains visible"
            );
            assert!(
                visible.contains("greeting ready"),
                "{width}x{height}: dock remains visible"
            );
            assert_eq!(
                visible.matches("F9 language").count(),
                1,
                "one discoverable language hint, not duplicated chrome"
            );
            assert_eq!(terminal_focused(&app), terminal_focus);
            assert_eq!(file(&app).source(), SOURCE);
        }
    }
    assert_eq!(daemon.count(START), 1);
    no_effects(&daemon);
}
