//! Test-only terminal rendering, for text assertions and offline frame dumps.
use super::{terminal, TuiApp};
use ratatui::{
    backend::{CrosstermBackend, TestBackend},
    buffer::{Buffer, CellWidth},
    layout::Rect,
    Terminal, TerminalOptions, Viewport,
};
use std::{io::Write, path::Path};

fn frame(app: &mut TuiApp, width: u16, height: u16) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal::draw(&mut terminal, app).unwrap();
    terminal.backend().buffer().clone()
}

pub(super) fn screen(app: &mut TuiApp, width: u16, height: u16) -> String {
    visible_cells(&frame(app, width, height))
}

pub(in crate::tui) fn screen_rows(app: &mut TuiApp, width: u16, height: u16) -> Vec<String> {
    visible_rows(&frame(app, width, height)).collect()
}

pub(super) fn visible_cells(buffer: &Buffer) -> String {
    visible_rows(buffer).collect()
}

fn visible_rows(buffer: &Buffer) -> impl Iterator<Item = String> + '_ {
    buffer
        .content
        .chunks(usize::from(buffer.area.width.max(1)))
        .map(|row| {
            let mut text = String::new();
            let mut covered = 0;
            for cell in row {
                // Match the terminal draw protocol: wide glyphs cover following cells.
                if covered == 0 {
                    text.push_str(cell.symbol());
                }
                covered = covered.max(cell.cell_width()).saturating_sub(1);
            }
            text
        })
}

pub(in crate::tui) fn dump_scene(dir: &Path, name: &str, app: &mut TuiApp) {
    for (width, height) in [(120, 40), (80, 24), (60, 20)] {
        dump_frame(dir, name, app, width, height);
    }
}

/// Follow the terminal palette as well as the app's default colours. The
/// uncoloured ANSI can be rendered against either light or dark terminal defaults.
pub(in crate::tui) fn dump_terminal_scene(dir: &Path, name: &str, app: &mut TuiApp) {
    dump_scene(dir, name, app);
    let original = std::mem::replace(&mut app.state.no_color, true);
    dump_scene(dir, &format!("{name}-terminal-palette"), app);
    app.state.no_color = original;
}

pub(super) fn dump_frame(dir: &Path, name: &str, app: &mut TuiApp, width: u16, height: u16) {
    // Let the capture job render every fixture with the terminal's own palette,
    // without changing the fixture's assertions or the app's default colors.
    let original = app.state.no_color;
    app.state.no_color |= std::env::var_os("NO_COLOR").is_some();
    // Connected, synthetic provider selection for captures without a fixture pin.
    let previous = app.editor_preferences.clone();
    if app.default_runtime().is_none() {
        use kanto_contracts::{
            configuration::Configuration, conversations::sessions::DefaultRuntimeSelection,
            providers::ThinkingVariant,
        };
        app.editor_preferences.observe(
            &app.state.connection,
            Configuration {
                revision: i64::MAX,
                default_runtime: Some(DefaultRuntimeSelection {
                    agent_id: "Sisyphus".into(),
                    provider_id: "opencode-zen".into(),
                    model_id: "DeepSeek V4.1 Flash".into(),
                    model_selection: None,
                    thinking_variant: ThinkingVariant::Medium,
                }),
                ..Default::default()
            },
        );
    }
    std::fs::create_dir_all(dir).unwrap();
    let path = dir.join(format!("{name}-{width}x{height}"));
    std::fs::write(
        path.with_extension("txt"),
        screen_rows(app, width, height).join("\n"),
    )
    .unwrap();
    std::fs::write(path.with_extension("ans"), ansi_bytes(app, width, height)).unwrap();
    app.state.no_color = original;
    app.editor_preferences = previous;
}

/// Same production full-frame Crossterm bytes used by capture and NO_COLOR checks.
pub(super) fn ansi_bytes(app: &mut TuiApp, width: u16, height: u16) -> Vec<u8> {
    #[derive(Clone)]
    struct Capture(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
    impl Write for Capture {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let bytes = std::sync::Arc::new(std::sync::Mutex::new(b"\x1b[2J\x1b[H".to_vec()));
    let backend = CrosstermBackend::new(Capture(bytes.clone()));
    let mut terminal = Terminal::with_options(
        backend,
        TerminalOptions {
            viewport: Viewport::Fixed(Rect::new(0, 0, width, height)),
        },
    )
    .unwrap();
    terminal::draw(&mut terminal, app).unwrap();
    // Use the same production mode/focus decision as the live terminal loop.
    crossterm::execute!(Capture(bytes.clone()), app.cursor_style()).unwrap();
    let output = bytes.lock().unwrap().clone();
    output
}
