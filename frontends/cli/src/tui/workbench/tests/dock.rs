use super::*;

#[test]
fn dock_reuses_terminal_owner_and_retains_file_mode_undo_and_prefix_bytes() {
    let (mut workspace, script, session) = workspace();
    start(&mut workspace, &script, &session);
    open(&mut workspace, &script, &session, "main.rs", "saved");
    let file_id = workspace.files.tabs[0].id;
    press(&mut workspace, KeyCode::Char('i'));
    workspace.handle_input(&Event::Paste("local ".into()));
    assert_eq!(workspace.selected_buffer().unwrap().source(), "local saved");
    assert!(!workspace.dock.visible);
    assert!(press(&mut workspace, KeyCode::F(12)).jobs.is_empty());
    assert_eq!(workspace.section, WorkbenchSection::Editor);
    assert!(workspace.terminal_focused());
    assert!(!workspace.handles_navigation(KeyEvent::new(KeyCode::Left, KeyModifiers::CONTROL)));
    assert!(workspace
        .handle_input(&key(KeyCode::Char('\\'), KeyModifiers::CONTROL))
        .jobs
        .is_empty());
    assert!(press(&mut workspace, KeyCode::F(12)).jobs.is_empty());
    assert!(workspace.dock.visible && !workspace.terminal_focused());
    assert_eq!(workspace.files.tabs[0].id, file_id);
    assert_eq!(workspace.selected_buffer().unwrap().source(), "local saved");
    press(&mut workspace, KeyCode::F(12));
    assert!(
        press(&mut workspace, KeyCode::Char('x')).jobs.is_empty(),
        "input queues behind released prefix"
    );
    script
        .state
        .lock()
        .unwrap()
        .terminals
        .push_back(Ok(snapshot(2, 2, TerminalPhase::Running, false)));
    let jobs = workspace.poll(Rect::new(0, 0, 100, 36));
    settle(&mut workspace, &session, jobs);
    {
        let state = script.state.lock().unwrap();
        assert_eq!(state.starts.len(), 1);
        assert_eq!(state.commands.len(), 1);
        assert_eq!(state.commands[0].session_id, "terminal-one");
        assert_eq!(
            state.commands[0].action,
            TerminalAction::Input {
                text: "\x1cx".into(),
                paste: false
            }
        );
        assert!(state.save_requests.is_empty());
    }
    press(&mut workspace, KeyCode::F(12));
    // Leaving and returning did not reset the file's INSERT mode or Undo chain.
    workspace.handle_input(&Event::Paste("more ".into()));
    assert_eq!(
        workspace.selected_buffer().unwrap().source(),
        "local more saved"
    );
    press(&mut workspace, KeyCode::Esc);
    press(&mut workspace, KeyCode::Char('u'));
    assert_eq!(workspace.selected_buffer().unwrap().source(), "local saved");
    workspace.handle_input(&key(KeyCode::F(12), KeyModifiers::SHIFT));
    assert!(!workspace.dock.visible && !workspace.terminal_focused());
    assert!(
        !workspace.can_retire(),
        "hidden running terminal and dirty source stay retained"
    );
}

#[test]
fn dock_focus_keys_are_not_repeated_or_taken_from_editor_forms() {
    let (mut workspace, script, session) = workspace();
    open(&mut workspace, &script, &session, "main.rs", "source");
    press(&mut workspace, KeyCode::F(7));
    assert!(workspace.files.input_is_modal());
    press(&mut workspace, KeyCode::F(12));
    assert!(!workspace.dock.visible);
    press(&mut workspace, KeyCode::Esc);
    press(&mut workspace, KeyCode::F(12));
    assert!(workspace.terminal_focused());
    let mut event = KeyEvent::new(KeyCode::F(12), KeyModifiers::NONE);
    event.kind = KeyEventKind::Repeat;
    workspace.handle_input(&Event::Key(event));
    assert!(workspace.terminal_focused());
    event.kind = KeyEventKind::Release;
    workspace.handle_input(&Event::Key(event));
    assert!(workspace.terminal_focused());
    assert!(
        script.state.lock().unwrap().starts.is_empty(),
        "showing the dock is not host-process consent"
    );
}

#[test]
fn standalone_terminal_and_dock_share_focus_and_narrow_rendering() {
    let (mut workspace, script, session) = workspace();
    start(&mut workspace, &script, &session);
    assert!(press(&mut workspace, KeyCode::F(12)).jobs.is_empty());
    assert_eq!(workspace.section, WorkbenchSection::Editor);
    assert!(workspace.dock.visible && !workspace.terminal_focused());
    for (width, height) in [(186, 46), (80, 24), (40, 12), (13, 7), (1, 1)] {
        for no_color in [false, true] {
            for terminal_focused in [false, true] {
                workspace.dock.terminal_focused = terminal_focused;
                let mut terminal =
                    ratatui::Terminal::new(ratatui::backend::TestBackend::new(width, height))
                        .unwrap();
                let mut projection = workspace.projection();
                projection.no_color = no_color;
                terminal
                    .draw(|frame| draw(frame, frame.area(), &projection))
                    .unwrap();
                if no_color {
                    assert!(terminal
                        .backend()
                        .buffer()
                        .content
                        .iter()
                        .all(|cell| cell.fg == ratatui::style::Color::Reset
                            && cell.bg == ratatui::style::Color::Reset));
                }
            }
        }
    }
    workspace.open(WorkbenchSection::Terminal);
    assert!(workspace.terminal_focused());
    assert_eq!(script.state.lock().unwrap().starts.len(), 1);
}
