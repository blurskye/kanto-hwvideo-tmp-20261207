use super::*;
use crossterm::event::KeyEvent;
use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, FileTarget};

fn buffer(source: &str) -> Buffer {
    Buffer::open(FileSnapshot {
        target: FileTarget {
            project_directory_id: "project-a".into(),
            path: "src/a.rs".into(),
        },
        revision: FileRevision("ab".repeat(32)),
        content: source.into(),
    })
    .unwrap()
}
fn event(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}
fn press(modal: &mut Modal, buffer: &mut Buffer, code: KeyCode) {
    assert!(matches!(
        modal.handle(&event(code), buffer, false).unwrap(),
        Action::None
    ));
}
fn keys(modal: &mut Modal, buffer: &mut Buffer, keys: &str) {
    for c in keys.chars() {
        press(modal, buffer, KeyCode::Char(c));
    }
}
fn selected(buffer: &Buffer) -> String {
    buffer.slice(buffer.selections()[0].range())
}

#[test]
fn default_plain_manual_vim_switch_preserves_ime_undo_and_exact_bytes() {
    let mut buffer = buffer("日本\r\nlast\n");
    let mut modal = Modal::default();
    assert_eq!(modal.label(), "PLAIN");
    keys(&mut modal, &mut buffer, "i:w");
    assert_eq!(buffer.source(), "i:w日本\r\nlast\n");
    let revision = buffer.revision();
    let selection = buffer.selections().to_vec();
    buffer.start_composition();
    buffer.update_composition("漢字".into());
    assert!(matches!(
        modal.set_vim(true, &buffer),
        Err(BufferError::Composing)
    ));
    assert_eq!(buffer.preedit(), "漢字");
    assert_eq!(modal.label(), "PLAIN");
    buffer.cancel_composition();
    modal.set_vim(true, &buffer).unwrap();
    assert_eq!(modal.label(), "NORMAL");
    assert_eq!(buffer.revision(), revision);
    assert_eq!(buffer.selections(), selection);
    modal.set_vim(false, &buffer).unwrap();
    buffer.undo(buffer.revision()).unwrap();
    assert_eq!(buffer.source(), "i:日本\r\nlast\n");
}
#[test]
fn normal_unknown_and_paste_never_mutate_insert_escape_undo_redo_use_retained_engine() {
    let mut buffer = buffer("ab");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, "qz!界");
    modal
        .handle(&Event::Paste("not inserted".into()), &mut buffer, false)
        .unwrap();
    assert_eq!(modal.mode, Mode::Normal);
    assert_eq!(buffer.revision(), 0);
    assert!(matches!(modal.cursor_style(), SetCursorStyle::SteadyBlock));
    keys(&mut modal, &mut buffer, "i");
    assert!(matches!(modal.cursor_style(), SetCursorStyle::SteadyBar));
    modal
        .handle(&Event::Paste("é👩‍💻".into()), &mut buffer, false)
        .unwrap();
    assert_eq!(buffer.source(), "é👩‍💻ab");
    press(&mut modal, &mut buffer, KeyCode::Esc);
    assert_eq!(modal.mode, Mode::Normal);
    assert_eq!(modal.caret(&buffer), "é".len());
    keys(&mut modal, &mut buffer, "u");
    assert_eq!(buffer.source(), "ab");
    modal
        .handle(
            &Event::Key(KeyEvent::new(KeyCode::Char('r'), KeyModifiers::CONTROL)),
            &mut buffer,
            false,
        )
        .unwrap();
    assert_eq!(buffer.source(), "é👩‍💻ab");
    assert!(buffer.dirty());
    assert_eq!(buffer.source_revision, FileRevision("ab".repeat(32)));
}
#[test]
fn inclusive_forward_and_reverse_visual_graphemes_yank_is_only_local() {
    let mut buffer = buffer("e\u{301}👩‍💻界\tZ\r\nnext");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, "vl");
    assert_eq!(selected(&buffer), "e\u{301}👩‍💻");
    assert_eq!(modal.caret(&buffer), "e\u{301}".len());
    keys(&mut modal, &mut buffer, "y");
    assert_eq!(modal.mode, Mode::Normal);
    assert!(!buffer.dirty());
    keys(&mut modal, &mut buffer, "p");
    assert_eq!(buffer.source(), "e\u{301}e\u{301}👩‍💻👩‍💻界\tZ\r\nnext");
    keys(&mut modal, &mut buffer, "u0llvh");
    assert_eq!(selected(&buffer), "👩‍💻界");
    assert_eq!(modal.caret(&buffer), "e\u{301}".len());
    keys(&mut modal, &mut buffer, "d");
    assert_eq!(buffer.source(), "e\u{301}\tZ\r\nnext");
    keys(&mut modal, &mut buffer, "u");
    assert_eq!(buffer.source(), "e\u{301}👩‍💻界\tZ\r\nnext");
}
#[test]
fn x_counts_never_split_clusters_or_crlf_and_horizontal_motion_stays_on_line() {
    let mut buffer = buffer("e\u{301}👩‍💻界\r\nnext");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, "2x");
    assert_eq!(buffer.source(), "界\r\nnext");
    keys(&mut modal, &mut buffer, "u$lll");
    assert_eq!(modal.caret(&buffer), "e\u{301}👩‍💻".len());
    keys(&mut modal, &mut buffer, "x");
    assert_eq!(buffer.source(), "e\u{301}👩‍💻\r\nnext");
    keys(&mut modal, &mut buffer, "j0hhh");
    assert_eq!(buffer.position(modal.caret(&buffer)).0, 1);
}
#[test]
fn linewise_selection_yank_delete_paste_and_undo_keep_exact_delimiters() {
    let mut buffer = buffer("one\r\ntwo\r\nthree");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, "Vj");
    assert_eq!(selected(&buffer), "one\r\ntwo\r\n");
    keys(&mut modal, &mut buffer, "yG");
    assert!(!buffer.dirty());
    keys(&mut modal, &mut buffer, "p");
    assert_eq!(buffer.source(), "one\r\ntwo\r\nthree\r\none\r\ntwo");
    keys(&mut modal, &mut buffer, "ugg2dd");
    assert_eq!(buffer.source(), "three");
    keys(&mut modal, &mut buffer, "uGdd");
    assert_eq!(buffer.source(), "one\r\ntwo");
    keys(&mut modal, &mut buffer, "uGyy2P");
    assert_eq!(buffer.source(), "one\r\ntwo\r\nthree\r\nthree\r\nthree");
    keys(&mut modal, &mut buffer, "uGyyggVp");
    assert_eq!(buffer.source(), "three\r\ntwo\r\nthree");
    keys(&mut modal, &mut buffer, "u");
    assert_eq!(buffer.source(), "one\r\ntwo\r\nthree");
    keys(&mut modal, &mut buffer, "ggyyGVp");
    assert_eq!(buffer.source(), "one\r\ntwo\r\none\r\n");
    keys(&mut modal, &mut buffer, "u");
    assert_eq!(buffer.source(), "one\r\ntwo\r\nthree");
}
#[test]
fn final_terminated_line_delete_does_not_remove_previous_line_ending() {
    let mut buffer = buffer("a\r\nb\r\n");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, "jdd");
    assert_eq!(buffer.source(), "a\r\n");
    keys(&mut modal, &mut buffer, "Gdd");
    assert_eq!(buffer.source(), "a");
}
#[test]
fn linewise_paste_at_unterminated_end_drops_only_the_register_delimiter() {
    let mut source = buffer("é\n");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut source, "yy");
    let mut target = buffer("one\r\ntwo");
    keys(&mut modal, &mut target, "Gp");
    assert_eq!(target.source(), "one\r\ntwo\r\né");
}
#[test]
fn insert_entries_open_lines_and_escape_preserve_crlf_and_no_cross_line_escape() {
    let mut buffer = buffer("  a\r\nb");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, "IX");
    press(&mut modal, &mut buffer, KeyCode::Esc);
    assert_eq!(buffer.source(), "  Xa\r\nb");
    keys(&mut modal, &mut buffer, "A!");
    press(&mut modal, &mut buffer, KeyCode::Esc);
    assert_eq!(buffer.source(), "  Xa!\r\nb");
    keys(&mut modal, &mut buffer, "o");
    assert_eq!(buffer.source(), "  Xa!\r\n\r\nb");
    press(&mut modal, &mut buffer, KeyCode::Esc);
    assert_eq!(buffer.position(modal.caret(&buffer)).0, 1);
    keys(&mut modal, &mut buffer, "Oup");
    press(&mut modal, &mut buffer, KeyCode::Enter);
    assert_eq!(buffer.source(), "  Xa!\r\nup\r\n\r\n\r\nb");
    press(&mut modal, &mut buffer, KeyCode::Esc);
    keys(&mut modal, &mut buffer, "gg0aQ");
    press(&mut modal, &mut buffer, KeyCode::Esc);
    assert!(buffer.source().starts_with(" Q Xa!"));
}
#[test]
fn word_and_count_motions_land_on_grapheme_boundaries() {
    let mut buffer = buffer("alpha  e\u{301}cho::界\r\nlast");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, "w");
    assert_eq!(modal.caret(&buffer), 7);
    keys(&mut modal, &mut buffer, "e");
    assert_eq!(selected(&buffer), "");
    assert_eq!(
        buffer.slice(modal.caret(&buffer)..modal.caret(&buffer) + 1),
        "o"
    );
    keys(&mut modal, &mut buffer, "b");
    assert_eq!(modal.caret(&buffer), 7);
    keys(&mut modal, &mut buffer, "2w");
    assert_eq!(
        buffer.slice(modal.caret(&buffer)..buffer.line_range(0).end),
        "界"
    );
    keys(&mut modal, &mut buffer, "2gg");
    assert_eq!(buffer.position(modal.caret(&buffer)).0, 1);
    keys(&mut modal, &mut buffer, "1G");
    assert_eq!(modal.caret(&buffer), 0);
    keys(&mut modal, &mut buffer, "dg");
    assert_eq!(
        buffer.revision(),
        0,
        "unsupported operator motion never deletes"
    );
}
#[test]
fn locked_pending_or_unknown_blocks_every_edit_but_keeps_navigation_and_visual_yank() {
    let mut buffer = buffer("abc");
    let mut modal = Modal::vim();
    for c in ['i', 'a', 'I', 'A', 'o', 'O', 'x', 'p', 'P', 'u'] {
        assert!(matches!(
            modal
                .handle(&event(KeyCode::Char(c)), &mut buffer, true)
                .unwrap(),
            Action::Notice(_)
        ));
    }
    modal
        .handle(&event(KeyCode::Char('d')), &mut buffer, true)
        .unwrap();
    assert!(matches!(
        modal
            .handle(&event(KeyCode::Char('d')), &mut buffer, true)
            .unwrap(),
        Action::Notice(_)
    ));
    for c in ['v', 'l', 'y'] {
        modal
            .handle(&event(KeyCode::Char(c)), &mut buffer, true)
            .unwrap();
    }
    assert_eq!(modal.register.as_ref().unwrap().0, "ab");
    assert_eq!(buffer.revision(), 0);
    keys(&mut modal, &mut buffer, "i");
    assert!(matches!(
        modal
            .handle(&Event::Paste("no".into()), &mut buffer, true)
            .unwrap(),
        Action::Notice(_)
    ));
    assert!(matches!(
        modal
            .handle(&event(KeyCode::Backspace), &mut buffer, true)
            .unwrap(),
        Action::Notice(_)
    ));
    modal
        .handle(&event(KeyCode::Right), &mut buffer, true)
        .unwrap();
    assert_eq!(buffer.source(), "abc");
}
#[test]
fn command_form_is_bounded_explicit_and_never_evaluates_shell_or_force_commands() {
    let mut buffer = buffer("a");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, ":w");
    assert!(matches!(
        modal
            .handle(&event(KeyCode::Enter), &mut buffer, false)
            .unwrap(),
        Action::Save
    ));
    keys(&mut modal, &mut buffer, ":q");
    assert!(matches!(
        modal
            .handle(&event(KeyCode::Enter), &mut buffer, false)
            .unwrap(),
        Action::Close
    ));
    for command in [":wq", ":q!", ":!echo hi"] {
        keys(&mut modal, &mut buffer, command);
        assert!(matches!(
            modal
                .handle(&event(KeyCode::Enter), &mut buffer, false)
                .unwrap(),
            Action::Notice(_)
        ));
    }
    assert_eq!(buffer.revision(), 0);
}
#[test]
fn mode_changes_do_not_replace_buffer_or_cancel_ime_and_insert_paste_is_one_transaction() {
    let mut buffer = buffer("a");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, "i");
    buffer.start_composition();
    buffer.update_composition("日本".into());
    assert!(matches!(
        modal.handle(&event(KeyCode::Esc), &mut buffer, false),
        Err(BufferError::Composing)
    ));
    assert_eq!(modal.mode, Mode::Insert);
    assert_eq!(buffer.preedit(), "日本");
    buffer.commit_composition("日本").unwrap();
    modal
        .handle(&Event::Paste("\r\n界👩‍💻".into()), &mut buffer, false)
        .unwrap();
    press(&mut modal, &mut buffer, KeyCode::Esc);
    keys(&mut modal, &mut buffer, "u");
    assert_eq!(buffer.source(), "日本a");
    keys(&mut modal, &mut buffer, "u");
    assert_eq!(buffer.source(), "a");
}
#[test]
fn empty_file_and_empty_visual_line_are_safe() {
    let mut buffer = buffer("");
    let mut modal = Modal::vim();
    keys(&mut modal, &mut buffer, "hjkl0$ggGwbexVyddu");
    assert_eq!(buffer.source(), "");
    keys(&mut modal, &mut buffer, "i");
    press(&mut modal, &mut buffer, KeyCode::Enter);
    press(&mut modal, &mut buffer, KeyCode::Esc);
    keys(&mut modal, &mut buffer, "ggV");
    assert_eq!(selected(&buffer), "\n");
    let row = super::super::visible_row(&buffer, 0, 0, 10, &[], true);
    assert!(row.spans[0]
        .style
        .add_modifier
        .contains(ratatui::style::Modifier::REVERSED));
}
#[test]
fn reverse_visual_long_selection_queries_syntax_at_included_caret_not_exclusive_far_edge() {
    let mut buffer = buffer(&format!("a\n{}\nz", "b".repeat(70_000)));
    let mut modal = Modal::vim();
    buffer.view.visible_lines = 1;
    keys(&mut modal, &mut buffer, "GVgg");
    modal.reveal(&mut buffer);
    assert_eq!(modal.caret(&buffer), 0);
    assert_eq!(buffer.selections()[0].range(), 0..buffer.len());
    let range = super::super::visible_range(&buffer, modal.caret(&buffer));
    assert_eq!(range.start, 0);
    assert_eq!(range.end, 1);
}

impl Modal {
    pub fn vim() -> Self {
        Self {
            enabled: true,
            mode: Mode::Normal,
            ..Self::default()
        }
    }
}
