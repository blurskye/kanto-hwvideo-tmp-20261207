use crate::tui::editor::Editor;
use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

pub(super) fn insert_bounded(editor: &mut Editor, text: &str, limit: usize) -> bool {
    if text.len() > limit.saturating_sub(editor.text().len()) {
        return false;
    }
    editor.insert(text);
    true
}

/// Common text keys; panels keep their own paste limits and submit/navigation keys.
pub(super) fn edit_key(editor: &mut Editor, key: &KeyEvent, limit: usize) {
    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
    match key.code {
        KeyCode::Char('z') if ctrl => editor.undo(),
        KeyCode::Char('y') if ctrl => editor.redo(),
        KeyCode::Char('u') if ctrl => {
            editor.replace_range(0..editor.text().len(), "");
        }
        KeyCode::Char(c)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER) =>
        {
            insert_bounded(editor, c.encode_utf8(&mut [0; 4]), limit);
        }
        KeyCode::Backspace => editor.backspace(),
        KeyCode::Delete => editor.delete(),
        KeyCode::Left => editor.left(),
        KeyCode::Right => editor.right(),
        KeyCode::Home => editor.home(),
        KeyCode::End => editor.end(),
        _ => {}
    }
}
