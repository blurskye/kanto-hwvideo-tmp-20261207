use super::*;
use crossterm::event::{KeyEvent, KeyEventKind};

fn key(code: KeyCode, modifiers: KeyModifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}
#[test]
fn bracketed_paste_is_one_grapheme_safe_multiline_undo_transaction() {
    let mut editor = Editor::default();
    let result = handle_event(
        &mut editor,
        &Event::Paste("a👩‍💻e\u{301}界\r\nsecond\x1b\0".into()),
        2,
        false,
    );
    assert!(result.consumed && result.edited);
    assert_eq!(
        editor.text().as_bytes(),
        "a👩‍💻e\u{301}界\r\nsecond".as_bytes()
    );
    assert!(result.intent.is_none());
    handle_event(
        &mut editor,
        &key(KeyCode::Char('z'), KeyModifiers::CONTROL),
        2,
        false,
    );
    assert_eq!(editor.text(), "");
    handle_event(
        &mut editor,
        &key(KeyCode::Char('y'), KeyModifiers::CONTROL),
        2,
        false,
    );
    assert_eq!(
        editor.text().as_bytes(),
        "a👩‍💻e\u{301}界\r\nsecond".as_bytes()
    );
    handle_event(
        &mut editor,
        &key(KeyCode::Home, KeyModifiers::NONE),
        2,
        false,
    );
    handle_event(
        &mut editor,
        &key(KeyCode::Left, KeyModifiers::NONE),
        2,
        false,
    );
    handle_event(
        &mut editor,
        &key(KeyCode::Backspace, KeyModifiers::NONE),
        2,
        false,
    );
    assert_eq!(editor.text().as_bytes(), "a👩‍💻e\u{301}\r\nsecond".as_bytes());
}
#[test]
fn explicit_newline_conventions_do_not_send_and_plain_enter_returns_intent_without_clearing() {
    for event in [
        key(KeyCode::Enter, KeyModifiers::SHIFT),
        key(KeyCode::Enter, KeyModifiers::ALT),
        key(KeyCode::Char('j'), KeyModifiers::CONTROL),
    ] {
        let mut editor = Editor::default();
        editor.insert("draft");
        let result = handle_event(&mut editor, &event, 0, false);
        assert_eq!(editor.text(), "draft\n");
        assert!(result.intent.is_none());
        assert!(result.edited);
        let revision = editor.revision();
        let result = handle_event(
            &mut editor,
            &key(KeyCode::Enter, KeyModifiers::NONE),
            0,
            false,
        );
        assert_eq!(result.intent, Some(UiIntent::Send));
        assert_eq!(editor.revision(), revision);
        assert_eq!(editor.text(), "draft\n");
    }
}
#[test]
fn tiny_width_multiline_cursor_motion_keeps_buffer_and_undo() {
    let mut editor = Editor::default();
    editor.insert("界a\n👩‍💻b\nlast");
    let revision = editor.revision();
    for width in [0, 1, 2, 80, 0] {
        for code in [KeyCode::Up, KeyCode::Left, KeyCode::Right, KeyCode::Down] {
            let result = handle_event(&mut editor, &key(code, KeyModifiers::NONE), width, false);
            assert!(result.consumed && !result.edited);
            let view = editor.viewport(width.max(1), 1);
            assert!(view.cursor_column < width.max(1) as usize);
            assert_eq!(view.cursor_row, 0);
        }
    }
    assert_eq!(editor.text(), "界a\n👩‍💻b\nlast");
    assert_eq!(editor.revision(), revision);
    editor.undo();
    assert_eq!(editor.text(), "");
}
#[test]
fn prompt_does_not_steal_escape_stop_reading_or_shortcut_focus() {
    let mut editor = Editor::default();
    editor.insert("kept");
    let revision = editor.revision();
    for event in [
        key(KeyCode::Esc, KeyModifiers::NONE),
        key(KeyCode::Char('c'), KeyModifiers::CONTROL),
        key(KeyCode::PageUp, KeyModifiers::NONE),
        key(KeyCode::End, KeyModifiers::NONE),
        key(KeyCode::Char('k'), KeyModifiers::CONTROL),
    ] {
        let result = handle_event(&mut editor, &event, 80, false);
        assert!(!result.consumed);
        assert!(!result.edited);
        assert!(result.intent.is_none());
    }
    assert_eq!(editor.text(), "kept");
    assert_eq!(editor.revision(), revision);
}
#[test]
fn key_release_and_empty_enter_have_no_control_or_content_side_effects() {
    let mut editor = Editor::default();
    let release = Event::Key(KeyEvent::new_with_kind(
        KeyCode::Char('x'),
        KeyModifiers::NONE,
        KeyEventKind::Release,
    ));
    assert!(!handle_event(&mut editor, &release, 1, false).consumed);
    let result = handle_event(
        &mut editor,
        &key(KeyCode::Enter, KeyModifiers::NONE),
        1,
        false,
    );
    assert!(result.consumed);
    assert!(result.intent.is_none());
    assert!(editor.is_empty());
}
#[test]
fn empty_or_blank_enter_requests_a_send_only_with_attachments() {
    for text in ["", " \n\t"] {
        let mut editor = Editor::default();
        editor.insert(text);
        let enter = key(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(
            handle_event(&mut editor, &enter, 80, true).intent,
            Some(UiIntent::Send)
        );
        assert!(handle_event(&mut editor, &enter, 80, false)
            .intent
            .is_none());
    }
}

#[test]
fn shared_slash_completion_is_deliberate_revision_bound_and_undoable() {
    let mut editor = Editor::default();
    editor.insert("/p");
    let revision = editor.revision();
    assert_eq!(slash_suggestion(&editor), Some("/p"));
    assert!(!complete_slash(&mut editor, "/model", revision));
    assert_eq!(editor.text(), "/p");
    assert!(complete_slash(&mut editor, "/plan", revision));
    assert_eq!(editor.text(), "/plan ");
    assert!(slash_suggestion(&editor).is_none());
    editor.undo();
    assert_eq!(editor.text(), "/p");
    assert_eq!(editor.cursor_byte(), 2);
    assert!(
        !complete_slash(&mut editor, "/plan", revision),
        "equal text after Undo is a newer draft"
    );
    let revision = editor.revision();
    editor.left();
    assert!(slash_suggestion(&editor).is_none());
    assert!(!complete_slash(&mut editor, "/plan", revision));
    editor.right();
    assert!(complete_slash(&mut editor, "/plan", revision));
    assert_eq!(editor.cursor_byte(), editor.text().len());
}
#[test]
fn non_slash_and_completed_argument_tokens_have_no_completion_overlay_trigger() {
    let mut editor = Editor::default();
    for text in [
        "",
        "ordinary /plan",
        " /goal",
        "/plan request",
        "/goal\nrequest",
        "/plan\t",
    ] {
        editor.set(text);
        assert!(slash_suggestion(&editor).is_none(), "{text:?}");
    }
}
#[test]
fn invalid_drop_in_ranges_leave_editor_and_undo_untouched() {
    let mut editor = Editor::default();
    editor.insert("界");
    let revision = editor.revision();
    assert!(!editor.replace_range(1..2, "bad"));
    assert!(!editor.replace_range(0..99, "bad"));
    assert_eq!(editor.text(), "界");
    assert_eq!(editor.revision(), revision);
    editor.undo();
    assert_eq!(editor.text(), "");
}
