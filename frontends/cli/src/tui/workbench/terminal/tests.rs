//! Pure retained-state/render fixtures: no process, transport, provider or PTY.
mod compact;
use super::*;
use crate::tui::{projection::WorkbenchSection, workbench::Workbench};
use kanto_client::connection::{ClientSession, ResourceContext};
use kanto_frontend_shared::terminal::TerminalFailure;
use ratatui::{backend::TestBackend, buffer::Buffer, Terminal};

fn scope() -> TerminalScope {
    TerminalScope {
        runtime_id: "machine".into(),
        project_directory_id: "project".into(),
        chat_id: 7,
    }
}
fn cell(text: &str) -> TerminalCell {
    TerminalCell {
        text: text.into(),
        wide: false,
        continuation: false,
        foreground: TerminalColor::Default,
        background: TerminalColor::Default,
        bold: false,
        dim: false,
        italic: false,
        underline: false,
        inverse: false,
    }
}
fn snapshot(session: &str) -> TerminalSnapshot {
    TerminalSnapshot {
        scope: scope(),
        session_id: session.into(),
        revision: 1,
        next_sequence: 1,
        status: TerminalStatus {
            phase: TerminalPhase::Running,
            exit_code: None,
            signal: None,
            cleanup_confirmed: false,
            output_bytes: 0,
            detail: None,
        },
        screen: Some(TerminalScreen {
            size: TerminalSize { rows: 2, cols: 8 },
            rows: vec![
                TerminalRow {
                    cells: vec![cell(" "); 8],
                    wrapped: false
                };
                2
            ],
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: true,
            scrollback: 0,
            scrollback_available: 200,
            modes: TerminalModes::default(),
        }),
    }
}
/// A running terminal, started by the user's F2 and Enter. Its confirmed start snapshot is shaped
/// by `edit`.
fn started(edit: impl FnOnce(&mut TerminalSnapshot)) -> Terminals {
    let mut terminals = Terminals::new(scope());
    terminals.size = TerminalSize { rows: 2, cols: 8 };
    press(&mut terminals, KeyCode::F(2));
    let request = press(&mut terminals, KeyCode::Enter).unwrap();
    let mut confirmed = snapshot("session-one");
    edit(&mut confirmed);
    terminals
        .apply(TerminalReply {
            request,
            result: Ok(confirmed),
        })
        .unwrap();
    terminals
}
#[test]
fn finished_terminal_rows_remain_reachable_after_shrinking() {
    let mut terminals = started(|snapshot| {
        snapshot.status.phase = TerminalPhase::Exited;
        snapshot.status.cleanup_confirmed = true;
        let screen = snapshot.screen.as_mut().unwrap();
        screen.size = TerminalSize { rows: 24, cols: 8 };
        screen.scrollback_available = 0;
        screen.rows = (0..24)
            .map(|row| TerminalRow {
                cells: format!("row-{row:02}  ")
                    .chars()
                    .map(|c| cell(&c.to_string()))
                    .collect(),
                wrapped: false,
            })
            .collect();
    });
    terminals.poll(Rect::new(0, 0, 30, 10));
    terminals.tabs[0].mode = ViewMode::Navigation;
    press(&mut terminals, KeyCode::Home);
    assert!(text(&paint(&terminals, 30, 10, false)).contains("row-00"));
    press(&mut terminals, KeyCode::End);
    assert!(text(&paint(&terminals, 30, 10, false)).contains("row-23"));
    assert!(terminals.tabs[0].session.pending().is_none());
}

fn running() -> Terminals {
    started(|_| {})
}
/// Starts the selected tab as `session`, the way F2 and Enter do.
fn start_as(terminals: &mut Terminals, session: &str) {
    press(terminals, KeyCode::F(2));
    let request = press(terminals, KeyCode::Enter).unwrap();
    terminals
        .apply(TerminalReply {
            request,
            result: Ok(snapshot(session)),
        })
        .unwrap();
}
fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}
fn press(terminals: &mut Terminals, code: KeyCode) -> Option<TerminalRequest> {
    terminals.handle_input(&key(code, KeyModifiers::NONE), "owner-epoch")
}
fn ctrl(terminals: &mut Terminals, code: char) -> Option<TerminalRequest> {
    terminals.handle_input(
        &key(KeyCode::Char(code), KeyModifiers::CONTROL),
        "owner-epoch",
    )
}
fn navigate(terminals: &mut Terminals) {
    assert!(ctrl(terminals, '\\').is_none());
    assert!(ctrl(terminals, 'n').is_none());
    assert_eq!(
        terminals.tabs[terminals.selected].mode,
        ViewMode::Navigation
    );
}
fn input(request: &TerminalRequest) -> (&str, bool) {
    match &request.call {
        Call::Command(TerminalCommand {
            action: TerminalAction::Input { text, paste },
            ..
        }) => (text, *paste),
        _ => panic!("expected typed input, not start/stop/resize/read"),
    }
}
fn poll(terminals: &mut Terminals) -> Option<TerminalRequest> {
    terminals.poll(Rect::new(0, 0, 8, 4))
}
fn accept(terminals: &mut Terminals, request: TerminalRequest) {
    let tab = terminals
        .tabs
        .iter()
        .find(|tab| tab.session.accepts(&request))
        .unwrap();
    let mut result = tab
        .session
        .snapshot()
        .cloned()
        .unwrap_or_else(|| snapshot("session-one"));
    result.revision += 1;
    match &request.call {
        Call::Command(command) => result.next_sequence = command.sequence + 1,
        Call::Read(read) => result.screen.as_mut().unwrap().scrollback = read.scrollback,
        Call::Start(_) => {}
    }
    terminals
        .apply(TerminalReply {
            request,
            result: Ok(result),
        })
        .unwrap();
}
fn paint(terminals: &Terminals, width: u16, height: u16, no_color: bool) -> Buffer {
    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
    terminal
        .draw(|frame| {
            let area = frame.area();
            draw(frame, area, terminals, no_color, true);
        })
        .unwrap();
    terminal.backend().buffer().clone()
}
fn text(buffer: &Buffer) -> String {
    buffer.content.iter().map(|cell| cell.symbol()).collect()
}

#[test]
fn input_ordinary_vim_keys_escape_and_control_keys_are_exact_shell_input() {
    for (code, expected) in [
        (KeyCode::Char('j'), "j"),
        (KeyCode::Char('k'), "k"),
        (KeyCode::Char('h'), "h"),
        (KeyCode::Char('l'), "l"),
        (KeyCode::Char('i'), "i"),
        (KeyCode::Esc, "\x1b"),
        (KeyCode::Enter, "\r"),
    ] {
        let mut terminals = running();
        let request = press(&mut terminals, code).unwrap();
        assert_eq!(input(&request), (expected, false));
        assert_eq!(terminals.tabs[0].mode, ViewMode::Input);
    }
    for (letter, expected) in [('c', "\x03"), ('n', "\x0e")] {
        let mut terminals = running();
        assert_eq!(
            input(&ctrl(&mut terminals, letter).unwrap()),
            (expected, false)
        );
    }
}

#[test]
fn paste_retains_exact_unicode_and_backend_bracketed_paste_authority() {
    let mut terminals = started(|confirmed| {
        confirmed.screen.as_mut().unwrap().modes.bracketed_paste = true;
    });
    let source = "j\nk\té👩‍💻界e\u{301}\r\n";
    let request = terminals
        .handle_input(&Event::Paste(source.into()), "owner")
        .unwrap();
    assert_eq!(
        input(&request),
        (source, true),
        "no client ESC wrapping or newline rewriting"
    );
    accept(&mut terminals, request);
    for rejected in [
        String::new(),
        "\x1b[200~payload".into(),
        "x".repeat(MAX_INPUT_BYTES + 1),
    ] {
        assert!(terminals
            .handle_input(&Event::Paste(rejected), "owner")
            .is_none());
        assert!(terminals.tabs[0].session.pending().is_none());
        assert!(terminals.tabs[0].message.contains("Paste not sent"));
    }
}

#[test]
fn chord_enters_read_only_navigation_and_return_input_does_not_type_i_or_enter() {
    for return_key in [KeyCode::Char('i'), KeyCode::Enter] {
        let mut terminals = running();
        navigate(&mut terminals);
        assert!(!terminals.input_cursor_visible());
        assert!(press(&mut terminals, KeyCode::Char('k')).is_none());
        assert_eq!(terminals.tabs[0].session.scrollback(), 1);
        let request = poll(&mut terminals).unwrap();
        assert!(
            matches!(&request.call, Call::Read(read) if read.scope == scope()
            && read.session_id == "session-one" && read.scrollback == 1 && read.after_revision.is_none())
        );
        accept(&mut terminals, request);
        assert!(press(&mut terminals, return_key).is_none());
        assert_eq!(terminals.tabs[0].mode, ViewMode::Input);
        assert_eq!(terminals.tabs[0].session.scrollback(), 0);
        assert!(
            !terminals.input_cursor_visible(),
            "old history snapshot has no live cursor"
        );
        assert_eq!(
            input(&press(&mut terminals, KeyCode::Char('j')).unwrap()),
            ("j", false)
        );
    }
}

#[test]
fn navigation_clamps_history_and_horizontal_capture_without_commands_or_resizing() {
    let mut terminals = running();
    navigate(&mut terminals);
    for _ in 0..300 {
        assert!(press(&mut terminals, KeyCode::Char('k')).is_none());
    }
    assert_eq!(terminals.tabs[0].session.scrollback(), 200);
    for _ in 0..300 {
        assert!(press(&mut terminals, KeyCode::Char('j')).is_none());
    }
    assert_eq!(terminals.tabs[0].session.scrollback(), 0);
    let request = terminals.poll(Rect::new(0, 0, 4, 4)).unwrap();
    assert!(
        matches!(&request.call, Call::Read(_)),
        "NAVIGATION cannot resize the process"
    );
    accept(&mut terminals, request);
    for _ in 0..20 {
        press(&mut terminals, KeyCode::Char('l'));
    }
    assert_eq!(terminals.tabs[0].column, 4);
    for _ in 0..20 {
        press(&mut terminals, KeyCode::Char('h'));
    }
    assert_eq!(terminals.tabs[0].column, 0);
    assert!(terminals
        .handle_input(&Event::Paste("rm -rf anything".into()), "owner")
        .is_none());
    assert_eq!(terminals.tabs[0].session.queued_items(), 0);
    assert!(terminals.tabs[0].session.pending().is_none());
    assert!(press(&mut terminals, KeyCode::Esc).is_none());
    assert_eq!(terminals.tabs[0].mode, ViewMode::Navigation);
}

#[test]
fn pending_queue_is_paused_in_navigation_and_resumes_only_in_input() {
    let mut terminals = running();
    let first = press(&mut terminals, KeyCode::Char('a')).unwrap();
    assert!(press(&mut terminals, KeyCode::Char('b')).is_none());
    navigate(&mut terminals);
    accept(&mut terminals, first);
    let read = poll(&mut terminals).unwrap();
    assert!(matches!(&read.call, Call::Read(_)));
    assert_eq!(terminals.tabs[0].session.queued_items(), 1);
    accept(&mut terminals, read);
    press(&mut terminals, KeyCode::Enter);
    assert_eq!(input(&poll(&mut terminals).unwrap()), ("b", false));
}

#[test]
fn unknown_chords_preserve_prefix_and_key_without_invoking_local_actions() {
    for (code, expected) in [
        (KeyCode::Char('x'), "\x1cx"),
        (KeyCode::Esc, "\x1c\x1b"),
        (KeyCode::F(4), "\x1c\x1bOS"),
        (KeyCode::F(5), "\x1c\x1b[15~"),
    ] {
        let mut terminals = running();
        assert!(ctrl(&mut terminals, '\\').is_none());
        assert!(press(&mut terminals, code).is_none());
        assert_eq!(terminals.tabs.len(), 1);
        assert_eq!(terminals.tabs[0].mode, ViewMode::Input);
        assert_eq!(input(&poll(&mut terminals).unwrap()), (expected, false));
    }
    let mut terminals = running();
    ctrl(&mut terminals, '\\');
    ctrl(&mut terminals, '\\');
    assert_eq!(input(&poll(&mut terminals).unwrap()), ("\x1c\x1c", false));
}

#[test]
fn prefix_before_paste_preserves_order_and_paste_boundary() {
    let mut terminals = running();
    ctrl(&mut terminals, '\\');
    assert!(terminals
        .handle_input(&Event::Paste("é\njk".into()), "owner")
        .is_none());
    let prefix = poll(&mut terminals).unwrap();
    assert_eq!(input(&prefix), ("\x1c", false));
    accept(&mut terminals, prefix);
    assert_eq!(input(&poll(&mut terminals).unwrap()), ("é\njk", true));
}

#[test]
fn releases_do_not_complete_prefix_or_acknowledge_start() {
    let mut terminals = running();
    ctrl(&mut terminals, '\\');
    let mut release = KeyEvent::new(KeyCode::Char('n'), KeyModifiers::CONTROL);
    release.kind = KeyEventKind::Release;
    assert!(terminals
        .handle_input(&Event::Key(release), "owner")
        .is_none());
    assert!(terminals.tabs[0].prefix);
    ctrl(&mut terminals, 'n');
    assert_eq!(terminals.tabs[0].mode, ViewMode::Navigation);
    let mut terminals = Terminals::new(scope());
    press(&mut terminals, KeyCode::F(2));
    release.code = KeyCode::Enter;
    assert!(terminals
        .handle_input(&Event::Key(release), "owner")
        .is_none());
    assert!(terminals.acknowledgement);
    assert!(terminals.tabs[0].session.pending().is_none());
}

#[test]
fn prefix_capacity_reserves_its_byte_and_unknown_key_rejection_does_not_lose_it() {
    let mut terminals = running();
    terminals.tabs[0]
        .session
        .queue_text(&"a".repeat(MAX_INPUT_BYTES - 1));
    ctrl(&mut terminals, '\\');
    assert!(terminals.tabs[0].prefix);
    assert!(press(&mut terminals, KeyCode::Char('x')).is_none());
    assert!(terminals.tabs[0].message.contains("wasn't sent"));
    let first = poll(&mut terminals).unwrap();
    assert_eq!(input(&first).0.len(), MAX_INPUT_BYTES - 1);
    accept(&mut terminals, first);
    assert_eq!(input(&poll(&mut terminals).unwrap()), ("\x1c", false));
}

#[test]
fn modes_and_prefix_custody_belong_to_retained_session_not_selected_tab() {
    let mut terminals = running();
    navigate(&mut terminals);
    press(&mut terminals, KeyCode::Char('k'));
    press(&mut terminals, KeyCode::F(5));
    assert_eq!(terminals.tabs[1].mode, ViewMode::Input);
    assert!(terminals.tabs[1].session.snapshot().is_none());
    assert!(
        poll(&mut terminals).is_none(),
        "new tab does not start by polling"
    );
    start_as(&mut terminals, "session-two");
    ctrl(&mut terminals, '\\');
    terminals.release_prefix(); // Root focus/chat transfer seam.
    terminals.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL), "owner");
    assert_eq!(terminals.selected, 0);
    assert_eq!(terminals.tabs[0].mode, ViewMode::Navigation);
    assert_eq!(terminals.tabs[0].session.scrollback(), 1);
    assert!(!terminals.tabs[0].prefix);
    terminals.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL), "owner");
    assert_eq!(terminals.selected, 1);
    assert_eq!(terminals.tabs[1].mode, ViewMode::Input);
    assert!(!terminals.tabs[1].prefix);
    ctrl(&mut terminals, 'n');
    let request = poll(&mut terminals).unwrap();
    assert_eq!(input(&request), ("\x1c\x0e", false));
    assert!(matches!(&request.call, Call::Command(command) if command.session_id == "session-two"));
}

#[test]
fn enter_mode_render_and_poll_never_start_and_explicit_stop_never_fakes_cleanup() {
    let mut terminals = Terminals::new(scope());
    assert!(press(&mut terminals, KeyCode::Enter).is_none());
    terminals.handle_input(&key(KeyCode::PageUp, KeyModifiers::SHIFT), "owner");
    assert!(press(&mut terminals, KeyCode::Char('i')).is_none());
    assert!(poll(&mut terminals).is_none());
    let painted = paint(&terminals, 80, 20, false);
    let shown = text(&painted);
    assert!(shown.contains("No terminal yet. F2 starts one (full access)."));
    assert!(shown.contains("input wasn't sent."));
    assert!(terminals.tabs[0].session.pending().is_none());
    press(&mut terminals, KeyCode::F(2));
    assert!(terminals.tabs[0].session.pending().is_none());
    let start = press(&mut terminals, KeyCode::Enter).unwrap();
    assert!(
        matches!(&start.call, Call::Start(request) if request.acknowledgement == Some(HostAccessAcknowledgement::FullHostAccess))
    );
    accept(&mut terminals, start);
    assert_eq!(terminals.tabs[0].mode, ViewMode::Input);
    navigate(&mut terminals);
    let stop = press(&mut terminals, KeyCode::F(4)).unwrap();
    assert!(
        matches!(&stop.call, Call::Command(command) if command.action == TerminalAction::Close)
    );
    assert!(!terminals.can_retire());
    assert!(terminals.tabs[0].session.pending().is_some());
    terminals
        .apply(TerminalReply {
            request: stop,
            result: Err(offline()),
        })
        .unwrap();
    assert!(terminals.tabs[0]
        .message
        .contains("The terminal didn't answer."));
    assert!(!terminals.can_retire());
    assert!(terminals.tabs[0].stop_check.is_some());
    terminals.tabs[0].stop_check.as_mut().unwrap().due = Some(Instant::now());
    let check = poll(&mut terminals).unwrap();
    assert!(matches!(&check.call, Call::Read(read) if read.session_id == "session-one"));
    let mut closed = snapshot("session-one");
    closed.revision = 3;
    closed.status.phase = TerminalPhase::Closed;
    closed.status.cleanup_confirmed = true;
    terminals
        .apply(TerminalReply {
            request: check,
            result: Ok(closed),
        })
        .unwrap();
    assert!(terminals.can_retire());
    assert!(terminals.tabs[0].message.is_empty());
}

/// The failure a call returns when the runtime cannot be reached. Such a call may or may not have
/// run.
fn offline() -> TerminalFailure {
    TerminalFailure {
        message: "The selected runtime could not be reached. Work was not resubmitted.".into(),
        definite: false,
        missing: false,
        not_running: false,
    }
}

#[test]
fn late_error_and_same_sequence_reconciliation_stay_with_originating_session() {
    let mut terminals = running();
    let request = press(&mut terminals, KeyCode::Char('j')).unwrap();
    let original = match &request.call {
        Call::Command(command) => command.clone(),
        _ => unreachable!(),
    };
    press(&mut terminals, KeyCode::F(5));
    terminals
        .apply(TerminalReply {
            request,
            result: Err(offline()),
        })
        .unwrap();
    assert!(!terminals.tabs[0].message.is_empty());
    assert!(terminals.tabs[1].message.is_empty());
    assert!(!text(&paint(&terminals, 90, 18, false)).contains("Request kept"));
    terminals.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL), "owner");
    let retry = press(&mut terminals, KeyCode::F(3)).unwrap();
    assert!(matches!(&retry.call, Call::Command(command) if command == &original));
    assert!(terminals.tabs[0]
        .message
        .contains("The terminal didn't answer."));
}

#[test]
fn rejected_input_is_shown_once_without_leaking_or_repeating_it() {
    let mut terminals = running();
    let request = press(&mut terminals, KeyCode::Char('j')).unwrap();
    terminals
        .apply(TerminalReply {
            request,
            result: Err(TerminalFailure {
                message: "PRIVATE TERMINAL REJECTION".into(),
                definite: true,
                missing: false,
                not_running: false,
            }),
        })
        .unwrap();
    let screen = text(&paint(&terminals, 80, 24, false));
    assert_eq!(screen.matches("Couldn't send the keys.").count(), 1);
    assert!(!screen.contains("PRIVATE TERMINAL REJECTION"));
    assert!(terminals.tabs[0].session.pending().is_none());
    assert!(!terminals.can_retire());
    assert!(matches!(poll(&mut terminals).unwrap().call, Call::Read(_)));
}

#[test]
fn missing_runtime_session_is_detached_not_running_and_does_not_lose_custody() {
    let mut terminals = running();
    let request = poll(&mut terminals).unwrap();
    terminals
        .apply(TerminalReply {
            request,
            result: Err(TerminalFailure {
                message: "The terminal session is gone.".into(),
                definite: false,
                missing: true,
                not_running: false,
            }),
        })
        .unwrap();
    assert!(terminals.tabs[0].message.is_empty());
    assert!(!terminals.input_cursor_visible());
    assert!(
        !terminals.can_retire(),
        "NotFound is not physical cleanup proof"
    );
    assert!(poll(&mut terminals).is_none());
    assert!(press(&mut terminals, KeyCode::Char('j')).is_none());
    assert!(matches!(
        press(&mut terminals, KeyCode::F(3)).unwrap().call,
        Call::Read(_)
    ));
}

#[test]
fn explicitly_forgetting_a_missing_terminal_releases_its_quit_blocker() {
    let mut terminals = running();
    let request = poll(&mut terminals).unwrap();
    terminals
        .apply(TerminalReply {
            request,
            result: Err(TerminalFailure {
                message: "The terminal session is gone.".into(),
                definite: false,
                missing: true,
                not_running: false,
            }),
        })
        .unwrap();
    assert!(!terminals.can_retire());
    assert!(
        !terminals.tabs[0]
            .session
            .snapshot()
            .unwrap()
            .status
            .cleanup_confirmed
    );
    assert!(press(&mut terminals, KeyCode::F(4)).is_none());
    assert!(
        !terminals.can_retire(),
        "opening the confirmation does not forget"
    );
    assert!(press(&mut terminals, KeyCode::Char('y')).is_none());
    assert!(terminals.can_retire());
    assert!(terminals.tabs[0].message.is_empty());
}

#[test]
fn read_errors_label_last_observation_and_cleanup_alone_can_retire_unsent_input() {
    let mut terminals = running();
    let request = poll(&mut terminals).unwrap();
    terminals
        .apply(TerminalReply {
            request,
            result: Err(offline()),
        })
        .unwrap();
    assert_eq!(
        terminals.tabs[0].state_label(),
        "not current · last known screen"
    );
    assert!(terminals.input_cursor_visible());
    let request = press(&mut terminals, KeyCode::F(3)).unwrap();
    accept(&mut terminals, request);
    assert_eq!(terminals.tabs[0].state_label(), "running");
    assert!(terminals.input_cursor_visible());
    ctrl(&mut terminals, '\\');
    let request = poll(&mut terminals).unwrap();
    let mut ended = snapshot("session-one");
    ended.revision = 3;
    ended.status.phase = TerminalPhase::Eof;
    terminals
        .apply(TerminalReply {
            request,
            result: Ok(ended.clone()),
        })
        .unwrap();
    assert!(terminals.tabs[0].prefix);
    assert!(!terminals.can_retire());
    assert_eq!(terminals.tabs[0].state_label(), "EOF");
    let request = poll(&mut terminals).unwrap();
    ended.revision = 4;
    ended.status.phase = TerminalPhase::Closed;
    ended.status.cleanup_confirmed = true;
    terminals
        .apply(TerminalReply {
            request,
            result: Ok(ended),
        })
        .unwrap();
    assert!(!terminals.tabs[0].prefix);
    assert!(terminals.can_retire());
    assert!(terminals.tabs[0].message.is_empty());
}

#[test]
fn defaults_use_charcoal_ansi_remains_exact_and_no_color_keeps_visible_selection() {
    let terminals = running();
    let buffer = paint(&terminals, 60, 12, false);
    assert_eq!(buffer[(1, 0)].symbol(), "1");
    assert_eq!(buffer[(1, 0)].bg, theme::SELECTED);
    assert_eq!(buffer[(10, 0)].symbol(), "─");
    assert_eq!(buffer[(10, 0)].bg, theme::PANEL);
    assert_eq!(buffer[(0, 1)].bg, theme::PANEL);
    assert_eq!(buffer[(0, 1)].fg, theme::TEXT);
    assert_eq!(buffer[(1, 11)].bg, theme::SELECTED);
    let buffer = paint(&terminals, 60, 12, true);
    for cell in &buffer.content {
        assert_eq!(cell.fg, Color::Reset);
        assert_eq!(cell.bg, Color::Reset);
    }
    assert_eq!(buffer[(1, 0)].symbol(), "1");
    assert!(buffer[(1, 0)]
        .modifier
        .contains(Modifier::REVERSED | Modifier::BOLD));
    assert!(!buffer[(10, 0)].modifier.contains(Modifier::REVERSED));
    let mut ansi = cell("x");
    ansi.foreground = TerminalColor::Indexed { index: 196 };
    ansi.background = TerminalColor::Rgb { r: 1, g: 2, b: 3 };
    ansi.underline = true;
    let styled = cell_style(&ansi, false);
    assert_eq!(styled.fg, Some(Color::Indexed(196)));
    assert_eq!(styled.bg, Some(Color::Rgb(1, 2, 3)));
    assert!(cell_style(&ansi, true)
        .add_modifier
        .contains(Modifier::UNDERLINED));
}

#[test]
fn unicode_hostile_cells_and_tiny_offset_viewports_never_paint_outside_the_pane() {
    let terminals = started(|confirmed| {
        let screen = confirmed.screen.as_mut().unwrap();
        screen.rows[0].cells[0] = cell("界");
        screen.rows[0].cells[0].wide = true;
        screen.rows[0].cells[1].continuation = true;
        screen.rows[0].cells[2] = cell("\x1b]52;hostile");
        screen.rows[0].cells[3] = cell("e\u{301}");
    });
    for no_color in [false, true] {
        for (width, height) in [(0, 0), (1, 1), (2, 2), (3, 3), (8, 6), (15, 9)] {
            let area = Rect::new(3, 2, width, height);
            let mut terminal = Terminal::new(TestBackend::new(24, 15)).unwrap();
            terminal
                .draw(|frame| {
                    frame.render_widget(
                        Paragraph::new(vec![Line::raw(".".repeat(24)); 15]),
                        frame.area(),
                    );
                    draw(frame, area, &terminals, no_color, true);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            for y in 0..15 {
                for x in 0..24 {
                    if x < area.x || x >= area.right() || y < area.y || y >= area.bottom() {
                        assert_eq!(buffer[(x, y)].symbol(), ".");
                    }
                    assert!(!buffer[(x, y)].symbol().chars().any(char::is_control));
                }
            }
            if width >= 8 && height >= 6 {
                assert_eq!(buffer[(3, 3)].symbol(), "界");
                assert_eq!(buffer[(5, 3)].symbol(), "�");
                assert_eq!(buffer[(6, 3)].symbol(), "e\u{301}");
            }
        }
    }
}

#[test]
fn terminal_details_hide_transport_text_and_keep_shell_input_paused() {
    let mut terminals = running();
    let mut raw = snapshot("session-one");
    raw.status.detail = Some("FINAL DETAIL".into());
    raw.status.exit_code = Some(17);
    raw.status.signal = Some("SIGTERM".into());
    let request = terminals.tabs[0].session.read().unwrap();
    raw.revision = 2;
    terminals
        .apply(TerminalReply {
            request,
            result: Ok(raw),
        })
        .unwrap();
    navigate(&mut terminals);
    assert!(press(&mut terminals, KeyCode::F(1)).is_none());
    assert!(terminals.tabs[0].details);
    let screen = text(&paint(&terminals, 80, 24, false));
    assert!(!screen.contains("FINAL DETAIL"));
    assert!(!screen.contains("session-one"));
    assert!(!screen.contains("cleanup"));
    assert!(screen.contains("Exit code: 17"));
    assert!(screen.contains("Signal: SIGTERM"));
    assert!(screen.contains("Full access"));
    assert!(!terminals.can_retire());
    for _ in 0..20 {
        assert!(press(&mut terminals, KeyCode::Char('j')).is_none());
    }
    assert_eq!(terminals.tabs[0].detail_scroll, 20);
    assert!(terminals.tabs[0].session.pending().is_none());
    assert!(press(&mut terminals, KeyCode::Esc).is_none());
    assert_eq!(terminals.tabs[0].mode, ViewMode::Navigation);
}

fn workspace() -> Workbench<()> {
    Workbench::new(
        ClientSession::new(
            (),
            ResourceContext {
                runtime_id: "machine".into(),
                principal_id: "principal".into(),
                project_directory_id: Some("project".into()),
            },
        ),
        7,
        "owner".into(),
    )
    .unwrap()
}

#[test]
fn workspace_square_chrome_filled_internal_tabs_and_body_geometry_are_preserved() {
    let mut workspace = workspace();
    assert!(!workspace.projection().open);
    workspace.open(WorkbenchSection::Subagents);
    assert_eq!(
        workspace
            .geometry(Rect::new(0, 0, 186, 40))
            .pane
            .unwrap()
            .width,
        99
    );
    for no_color in [false, true] {
        for (width, height) in [(1, 1), (13, 7), (80, 24)] {
            let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
            terminal
                .draw(|frame| {
                    let mut projection = workspace.projection();
                    projection.no_color = no_color;
                    projection.context_label = Some("real-project");
                    let area = frame.area();
                    super::super::draw_with(frame, area, &projection, |section, _, body| {
                        assert_eq!(section, WorkbenchSection::Subagents);
                        assert_eq!(
                            body,
                            Rect::new(1, 2, width.saturating_sub(2), height.saturating_sub(4))
                        );
                        true
                    });
                })
                .unwrap();
            if width >= 13 {
                let buffer = terminal.backend().buffer();
                assert_eq!(buffer[(0, 0)].symbol(), "╭");
                assert_eq!(buffer[(width - 1, height - 2)].symbol(), "╯");
                assert!(text(buffer).contains("Subagents"));
                let active_x = (1..width - 1)
                    .find(|x| buffer[(*x, 1)].symbol() == "S")
                    .unwrap();
                let active = &buffer[(active_x, 1)];
                if no_color {
                    assert!(active.modifier.contains(Modifier::REVERSED));
                } else {
                    assert_eq!(active.bg, theme::SELECTED);
                }
            }
        }
    }
}

#[test]
fn close_and_section_change_release_prefix_but_keep_original_input_custody() {
    let mut workspace = workspace();
    workspace.terminals = running();
    workspace.open(WorkbenchSection::Terminal);
    workspace.handle_input(&key(KeyCode::Char('\\'), KeyModifiers::CONTROL));
    workspace.close_view();
    assert!(!workspace.terminals.tabs[0].prefix);
    assert_eq!(workspace.terminals.tabs[0].session.queued_items(), 1);
    assert!(!workspace.can_retire());
    assert!(workspace.poll(Rect::new(0, 0, 80, 24)).is_empty());
    workspace.open(WorkbenchSection::Terminal);
    assert_eq!(
        workspace.terminal_cursor_kind(),
        Some(crossterm::cursor::SetCursorStyle::SteadyBlock)
    );
    workspace.handle_input(&key(KeyCode::Char('\\'), KeyModifiers::CONTROL));
    workspace.handle_input(&key(KeyCode::F(6), KeyModifiers::NONE));
    assert!(!workspace.terminals.tabs[0].prefix);
    assert!(workspace.terminal_cursor_kind().is_none());
    assert_eq!(workspace.terminals.tabs[0].session.queued_items(), 2);
}
