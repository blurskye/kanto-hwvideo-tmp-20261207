use super::*;

/// Changes the confirmed screen the way a read of the runtime does, so the session's revisions
/// stay in order.
fn edit_screen(terminals: &mut Terminals, edit: impl FnOnce(&mut TerminalScreen)) {
    let request = terminals.tabs[terminals.selected]
        .session
        .read()
        .expect("a read can refresh the screen");
    let mut result = terminals.tabs[terminals.selected]
        .session
        .snapshot()
        .cloned()
        .expect("a started terminal has a screen");
    result.revision += 1;
    edit(result.screen.as_mut().expect("a screen"));
    terminals
        .apply(TerminalReply {
            request,
            result: Ok(result),
        })
        .unwrap();
}

/// Gives a screen the grid of `size`, with one letter per row.
fn resize_screen(screen: &mut TerminalScreen, size: TerminalSize) {
    screen.size = size;
    screen.rows = (0..size.rows)
        .map(|row| TerminalRow {
            cells: vec![
                cell(&char::from(b'a' + (row % 26) as u8).to_string());
                usize::from(size.cols)
            ],
            wrapped: false,
        })
        .collect();
    screen.cursor_row = 0;
    screen.cursor_col = 0;
}

fn screen_size(terminals: &mut Terminals, size: TerminalSize) {
    edit_screen(terminals, |screen| resize_screen(screen, size));
}

/// Accepts `request` with a screen of `size`, as the runtime does once a resize is applied.
fn accept_resized(terminals: &mut Terminals, request: TerminalRequest, size: TerminalSize) {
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
    if let Call::Command(command) = &request.call {
        result.next_sequence = command.sequence + 1;
    }
    resize_screen(result.screen.as_mut().unwrap(), size);
    terminals
        .apply(TerminalReply {
            request,
            result: Ok(result),
        })
        .unwrap();
}

/// Marks the terminal as gone, the way a read that finds no session does.
fn make_unavailable(terminals: &mut Terminals) {
    let request = terminals.tabs[terminals.selected]
        .session
        .read()
        .expect("a read finds the session");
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
}

fn row_text(buffer: &Buffer, y: u16) -> String {
    (0..buffer.area.width)
        .map(|x| buffer[(x, y)].symbol())
        .collect()
}

#[test]
fn header_body_and_single_status_have_exact_wide_narrow_and_tiny_geometry() {
    for (width, height) in [
        (0, 0),
        (0, 6),
        (1, 0),
        (1, 1),
        (2, 2),
        (3, 3),
        (24, 4),
        (40, 9),
        (100, 20),
        (204, 84),
    ] {
        let area = Rect::new(3, 2, width, height);
        let body = body_area(area);
        assert_eq!(
            body,
            Rect::new(3, 2 + height.min(1), width, height.saturating_sub(2))
        );
        let mut terminals = running();
        let size = fit_size(body.height, body.width);
        screen_size(&mut terminals, size);
        for no_color in [false, true] {
            let mut terminal = Terminal::new(TestBackend::new(212, 90)).unwrap();
            terminal
                .draw(|frame| {
                    frame.render_widget(
                        Paragraph::new(vec![Line::raw(".".repeat(212)); 90]),
                        frame.area(),
                    );
                    draw(frame, area, &terminals, no_color, true);
                })
                .unwrap();
            let buffer = terminal.backend().buffer();
            for y in 0..90 {
                for x in 0..212 {
                    if x < area.x || x >= area.right() || y < area.y || y >= area.bottom() {
                        assert_eq!(buffer[(x, y)].symbol(), ".", "paint escaped {area:?}");
                    } else if y >= body.y && y < body.bottom() {
                        let expected = if y - body.y < size.rows && x - body.x < size.cols {
                            char::from(b'a' + ((y - body.y) % 26) as u8).to_string()
                        } else {
                            " ".into()
                        };
                        assert_eq!(
                            buffer[(x, y)].symbol(),
                            expected,
                            "body cell at {x},{y} in {area:?}"
                        );
                    }
                }
            }
            if width >= 24 && height > 0 {
                assert!(!row_text(buffer, area.y).contains("running"));
            }
            if width >= 24 && height >= 2 {
                assert!(row_text(buffer, area.bottom() - 1).contains("INPUT"));
            }
        }
    }
}

#[test]
fn poll_and_start_request_the_same_body_dimensions_in_every_mode_and_size() {
    for (width, height) in [
        (0, 0),
        (1, 1),
        (2, 2),
        (3, 3),
        (24, 4),
        (80, 12),
        (250, 100),
    ] {
        let area = Rect::new(7, 3, width, height);
        let expected = fit_size(body_area(area).height, body_area(area).width);
        let mut terminals = Terminals::new(scope());
        assert!(
            terminals.poll(area).is_none(),
            "sizing never starts a shell"
        );
        press(&mut terminals, KeyCode::F(2));
        let request = press(&mut terminals, KeyCode::Enter).unwrap();
        assert!(
            matches!(request.call, Call::Start(start) if start.size == expected && start.scope == scope())
        );

        let mut terminals = running();
        let original = terminals.tabs[0].session.snapshot().unwrap().clone();
        let request = terminals.poll(area).unwrap();
        if original.screen.as_ref().unwrap().size != expected {
            assert!(matches!(&request.call, Call::Command(command)
                if command.action == (TerminalAction::Resize { size: expected })
                    && command.session_id == "session-one" && command.scope == scope() && command.sequence == 1));
            // Until ACK, render the old captured cells, never a made-up screen.
            assert_eq!(terminals.tabs[0].session.snapshot().unwrap(), &original);
            let mut reply = original.clone();
            reply.revision += 1;
            reply.next_sequence += 1;
            let screen = reply.screen.as_mut().unwrap();
            screen.size = expected;
            screen.rows = vec![
                TerminalRow {
                    cells: vec![cell("x"); usize::from(expected.cols)],
                    wrapped: false
                };
                usize::from(expected.rows)
            ];
            terminals
                .apply(TerminalReply {
                    request,
                    result: Ok(reply),
                })
                .unwrap();
            assert!(
                matches!(terminals.poll(area).unwrap().call, Call::Read(_)),
                "ACK must not trigger resize oscillation"
            );
        } else {
            assert!(matches!(request.call, Call::Read(_)));
        }
        for details in [false, true] {
            let mut terminals = running();
            terminals.tabs[0].mode = ViewMode::Navigation;
            terminals.tabs[0].details = details;
            assert!(matches!(terminals.poll(area).unwrap().call, Call::Read(_)));
            assert_eq!(
                terminals.size, expected,
                "details/navigation share geometry without resizing the shell"
            );
        }
    }
}

#[test]
fn hardware_cursor_matches_acknowledged_cells_and_never_the_header_or_status() {
    for (width, height) in [(1, 1), (2, 2), (1, 3), (3, 3), (8, 4), (24, 10)] {
        let area = Rect::new(4, 3, width, height);
        for (row, col, column) in [(0, 0, 0), (1, 7, 0), (0, 4, 3), (0, 1, 3)] {
            for focused in [false, true] {
                let mut terminals = running();
                edit_screen(&mut terminals, |screen| {
                    screen.cursor_row = row;
                    screen.cursor_col = col;
                });
                terminals.tabs[0].column = column;
                let mut terminal = Terminal::new(TestBackend::new(40, 20)).unwrap();
                terminal
                    .draw(|frame| {
                        frame.set_cursor_position((0, 0));
                        draw(frame, area, &terminals, false, focused);
                    })
                    .unwrap();
                let cursor = terminal.get_cursor_position().unwrap();
                let body = body_area(area);
                let projected = usize::from(col)
                    .checked_sub(column)
                    .filter(|col| *col < usize::from(body.width));
                if focused && row < body.height && projected.is_some() {
                    assert_eq!(
                        (cursor.x, cursor.y),
                        (body.x + projected.unwrap() as u16, body.y + row)
                    );
                    assert!(cursor.y < area.bottom() - 1);
                } else {
                    assert_eq!(
                        (cursor.x, cursor.y),
                        (0, 0),
                        "no out-of-body cursor may be set"
                    );
                }
            }
        }
    }
    for mode in [ViewMode::Input, ViewMode::Navigation] {
        for (details, scrollback, unavailable) in [
            (true, 0, false),
            (false, 1, false),
            (false, 0, true),
            (false, 0, false),
        ] {
            if mode == ViewMode::Input && !details && scrollback == 0 && !unavailable {
                continue;
            }
            let mut terminals = running();
            terminals.tabs[0].mode = mode;
            terminals.tabs[0].details = details;
            terminals.tabs[0].session.set_scrollback(scrollback);
            if unavailable {
                make_unavailable(&mut terminals);
            }
            let mut terminal = Terminal::new(TestBackend::new(40, 20)).unwrap();
            terminal
                .draw(|frame| {
                    frame.set_cursor_position((0, 0));
                    draw(frame, Rect::new(4, 3, 24, 10), &terminals, false, true);
                })
                .unwrap();
            let cursor = terminal.get_cursor_position().unwrap();
            assert_eq!((cursor.x, cursor.y), (0, 0));
        }
    }
}

#[test]
fn retained_session_header_tracks_lifecycle_selection_and_each_local_mode() {
    let mut terminals = running();
    navigate(&mut terminals);
    for _ in 0..8 {
        press(&mut terminals, KeyCode::F(5));
    }
    start_as(&mut terminals, "session-nine");
    for no_color in [false, true] {
        let buffer = paint(&terminals, 40, 6, no_color);
        assert!(!row_text(&buffer, 0).contains("Terminal"));
        assert!(!row_text(&buffer, 0).contains("running"));
        assert!(row_text(&buffer, 5).contains("9 running"));
        assert!(row_text(&buffer, 5).contains("INPUT"));
        assert!(row_text(&buffer, 5).contains("Full access"));
        let x = (0..40).find(|x| buffer[(*x, 0)].symbol() == "9").unwrap();
        if no_color {
            assert!(buffer[(x, 0)]
                .modifier
                .contains(Modifier::REVERSED | Modifier::BOLD));
            for cell in &buffer.content {
                assert_eq!(cell.fg, Color::Reset);
                assert_eq!(cell.bg, Color::Reset);
            }
        } else {
            assert_eq!(buffer[(x, 0)].bg, theme::SELECTED);
        }
    }
    terminals.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL), "owner");
    let buffer = paint(&terminals, 40, 6, false);
    assert!(!row_text(&buffer, 0).contains("running"));
    assert!(row_text(&buffer, 5).contains("NAVIGATION · 1 running"));
    let stop = press(&mut terminals, KeyCode::F(4)).unwrap();
    terminals
        .apply(TerminalReply {
            request: stop,
            result: Err(offline()),
        })
        .unwrap();
    let buffer = paint(&terminals, 80, 6, true);
    assert!(!row_text(&buffer, 0).contains("running"));
    assert!(row_text(&buffer, 5).contains("The terminal didn't answer."));
    assert!(row_text(&buffer, 5).contains("F3 retry"));
    let narrow_footer = row_text(&paint(&terminals, 30, 6, true), 5);
    assert!(narrow_footer.contains("… · F3 retry"));
    assert!(!terminals.can_retire());
    press(&mut terminals, KeyCode::F(1));
    assert!(row_text(&paint(&terminals, 80, 6, true), 5).contains("DETAILS"));
    assert!(!details(&terminals.tabs[0])
        .iter()
        .any(|line| line.to_string().contains("Request kept; F3 retries")));
}

#[test]
fn control_alt_and_arrows_remain_shell_bytes_not_new_global_bindings() {
    for (code, modifiers, expected) in [
        (KeyCode::Char('b'), KeyModifiers::CONTROL, "\x02"),
        (KeyCode::Char('h'), KeyModifiers::CONTROL, "\x08"),
        (KeyCode::Char('l'), KeyModifiers::CONTROL, "\x0c"),
        (KeyCode::Left, KeyModifiers::CONTROL, "\x1b[1;5D"),
        (
            KeyCode::Right,
            KeyModifiers::CONTROL | KeyModifiers::SHIFT,
            "\x1b[1;6C",
        ),
        (KeyCode::Down, KeyModifiers::CONTROL, "\x1b[1;5B"),
        (KeyCode::Char('b'), KeyModifiers::ALT, "\x1bb"),
        (KeyCode::Left, KeyModifiers::ALT, "\x1b[1;3D"),
        (KeyCode::Right, KeyModifiers::NONE, "\x1b[C"),
    ] {
        let mut terminals = running();
        let request = terminals
            .handle_input(&key(code, modifiers), "owner")
            .unwrap();
        assert_eq!(input(&request), (expected, false));
        assert_eq!(terminals.tabs[0].mode, ViewMode::Input);
    }
}

#[test]
fn tab_transfer_flushes_a_prefix_only_to_its_original_session() {
    let mut terminals = running();
    press(&mut terminals, KeyCode::F(5));
    start_as(&mut terminals, "session-two");
    ctrl(&mut terminals, '\\');
    terminals.handle_input(&key(KeyCode::Tab, KeyModifiers::CONTROL), "owner");
    assert_eq!(terminals.selected, 0);
    assert!(!terminals.tabs[1].prefix);
    assert_eq!(terminals.tabs[1].session.queued_items(), 1);
    let read = poll(&mut terminals).unwrap();
    assert!(
        matches!(read.call, Call::Read(_)),
        "prefix cannot reach the newly selected session"
    );
    terminals.handle_input(&key(KeyCode::BackTab, KeyModifiers::CONTROL), "owner");
    let request = poll(&mut terminals).unwrap();
    assert_eq!(input(&request), ("\x1c", false));
    assert!(matches!(&request.call, Call::Command(command) if command.session_id == "session-two"));
}

#[test]
fn resize_event_or_rehosting_flushes_prefix_without_retargeting_unknown_input() {
    for use_event in [false, true] {
        let mut terminals = running();
        let read = poll(&mut terminals).unwrap();
        accept(&mut terminals, read);
        let request = press(&mut terminals, KeyCode::Char('a')).unwrap();
        let original = match &request.call {
            Call::Command(command) => command.clone(),
            _ => unreachable!(),
        };
        terminals
            .apply(TerminalReply {
                request,
                result: Err(offline()),
            })
            .unwrap();
        ctrl(&mut terminals, '\\');
        if use_event {
            terminals.handle_input(&Event::Resize(80, 24), "owner");
        } else {
            let read = terminals.poll(Rect::new(4, 9, 8, 4)).unwrap();
            assert!(matches!(&read.call, Call::Read(_)));
            // The sequence has not settled, so the original request is still held.
            accept(&mut terminals, read);
        }
        assert!(!terminals.tabs[0].prefix);
        assert_eq!(terminals.tabs[0].session.queued_items(), 1);
        let retry = press(&mut terminals, KeyCode::F(3)).unwrap();
        assert!(matches!(&retry.call, Call::Command(command) if command == &original));
        let mut acknowledgement = terminals.tabs[0].session.snapshot().unwrap().clone();
        acknowledgement.next_sequence = 2;
        acknowledgement.screen = None;
        terminals
            .apply(TerminalReply {
                request: retry,
                result: Ok(acknowledgement),
            })
            .unwrap();
        let read = poll(&mut terminals).unwrap();
        assert!(matches!(&read.call, Call::Read(_)));
        accept(&mut terminals, read);
        let prefix = poll(&mut terminals).unwrap();
        assert_eq!(input(&prefix), ("\x1c", false));
        assert!(
            matches!(&prefix.call, Call::Command(command) if command.session_id == "session-one" && command.sequence == 2)
        );
    }
}

#[test]
fn resized_body_reconciles_before_flushing_the_original_prefix_byte() {
    let mut terminals = running();
    ctrl(&mut terminals, '\\');
    let area = Rect::new(5, 8, 16, 8);
    let resize = terminals.poll(area).unwrap();
    assert!(!terminals.tabs[0].prefix);
    assert_eq!(terminals.tabs[0].session.queued_items(), 1);
    assert!(matches!(&resize.call, Call::Command(command)
        if command.action == (TerminalAction::Resize { size: TerminalSize { rows: 6, cols: 16 } })
            && command.session_id == "session-one"));
    assert!(terminals.poll(area).is_none());
    let original = match &resize.call {
        Call::Command(command) => command.clone(),
        _ => unreachable!(),
    };
    terminals
        .apply(TerminalReply {
            request: resize,
            result: Err(offline()),
        })
        .unwrap();
    let retry = press(&mut terminals, KeyCode::F(3)).unwrap();
    assert!(matches!(&retry.call, Call::Command(command) if command == &original));
    // The backend, not rendering, acknowledges the new grid.
    accept_resized(&mut terminals, retry, TerminalSize { rows: 6, cols: 16 });
    let prefix = terminals.poll(area).unwrap();
    assert_eq!(input(&prefix), ("\x1c", false));
    assert!(
        matches!(&prefix.call, Call::Command(command) if command.session_id == "session-one" && command.sequence == 2)
    );
}

#[test]
fn rendered_pty_colors_and_attributes_survive_without_coloring_no_color_frames() {
    let mut terminals = running();
    edit_screen(&mut terminals, |screen| {
        let source = &mut screen.rows[0].cells[0];
        source.text = "x".into();
        source.foreground = TerminalColor::Indexed { index: 196 };
        source.background = TerminalColor::Rgb { r: 1, g: 2, b: 3 };
        source.bold = true;
        source.underline = true;
    });
    let buffer = paint(&terminals, 40, 4, false);
    assert_eq!(buffer[(0, 1)].symbol(), "x");
    assert_eq!(buffer[(0, 1)].fg, Color::Indexed(196));
    assert_eq!(buffer[(0, 1)].bg, Color::Rgb(1, 2, 3));
    assert!(buffer[(0, 1)]
        .modifier
        .contains(Modifier::BOLD | Modifier::UNDERLINED));
    let buffer = paint(&terminals, 40, 4, true);
    assert_eq!(buffer[(0, 1)].symbol(), "x");
    assert!(buffer[(0, 1)]
        .modifier
        .contains(Modifier::BOLD | Modifier::UNDERLINED));
    for cell in &buffer.content {
        assert_eq!(cell.fg, Color::Reset);
        assert_eq!(cell.bg, Color::Reset);
    }
}

#[test]
fn explicit_details_and_notices_do_not_take_a_second_status_row() {
    let mut terminals = running();
    screen_size(&mut terminals, TerminalSize { rows: 4, cols: 80 });
    terminals.tabs[0].message = "The terminal didn't answer.".into();
    let buffer = paint(&terminals, 80, 6, false);
    assert_eq!(
        row_text(&buffer, 4),
        "d".repeat(80),
        "last body row is still PTY cells"
    );
    assert!(row_text(&buffer, 5).contains("The terminal didn't answer."));
    assert!(!details(&terminals.tabs[0])
        .iter()
        .any(|line| line.to_string().contains("retained diagnostic tail")));
    navigate(&mut terminals);
    press(&mut terminals, KeyCode::F(1));
    assert_eq!(body_area(Rect::new(0, 0, 80, 6)).height, 4);
    assert!(row_text(&paint(&terminals, 80, 6, false), 5).contains("Esc back"));
    assert!(terminals.tabs[0].session.pending().is_none());
}
