//! Crow's grapheme/visual-row composer, adapted to Kanto's terminal input owner.
//! Source: crow/src/tui/widgets/composer/{editing,layout}.rs. No runtime code.
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

#[derive(Clone, Default)]
pub(super) struct Editor {
    text: String,
    cursor: usize,
    desired_column: Option<usize>,
    history: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    revision: u64,
    secret: bool,
}

impl std::fmt::Debug for Editor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Editor")
            .field(
                "text",
                &if self.secret {
                    "[redacted]"
                } else {
                    &self.text
                },
            )
            .field("cursor", &self.cursor)
            .field("revision", &self.revision)
            .finish_non_exhaustive()
    }
}

/// Bounded edit history so Undo never grows with a long paste session.
const HISTORY_LIMIT: usize = 128;

#[derive(Clone, Debug)]
struct Snapshot {
    text: String,
    cursor: usize,
}

pub(super) struct Viewport {
    pub lines: Vec<String>,
    pub cursor_row: usize,
    pub cursor_column: usize,
}

struct Position {
    byte: usize,
    row: usize,
    column: usize,
}

impl Editor {
    pub fn secret() -> Self {
        Self {
            secret: true,
            ..Self::default()
        }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    /// Source byte position, not a terminal display column.
    pub fn cursor_byte(&self) -> usize {
        self.cursor
    }

    /// Deliberate completion/drop-in is one Undo transaction, unlike `set`.
    /// The caller captures content identity and rejects stale completions first.
    pub fn replace_range(&mut self, range: std::ops::Range<usize>, text: &str) -> bool {
        if range.start > range.end
            || range.end > self.text.len()
            || !self.text.is_char_boundary(range.start)
            || !self.text.is_char_boundary(range.end)
        {
            return false;
        }
        let text: String = text
            .chars()
            .filter(|c| matches!(*c, '\r' | '\n' | '\t') || !c.is_control())
            .collect();
        if &self.text[range.clone()] == text.as_str() {
            return false;
        }
        let before = self.snapshot();
        self.text.replace_range(range.clone(), &text);
        self.cursor = range.start + text.len();
        self.desired_column = None;
        self.push_undo(before);
        self.revision = self.revision.saturating_add(1);
        true
    }

    pub fn clear(&mut self) {
        self.text.clear();
        self.cursor = 0;
        self.desired_column = None;
        self.history.clear();
        self.redo.clear();
        self.revision = self.revision.saturating_add(1);
    }

    pub fn set(&mut self, text: &str) {
        self.clear();
        self.insert(text);
    }

    /// Loads saved text exactly. Rendering, not the editor, sanitizes it for the terminal.
    pub fn set_exact(&mut self, text: &str) {
        self.clear();
        self.text.push_str(text);
        self.cursor = self.text.len();
    }

    /// Identity of the current editable content, not its text. A submission
    /// captures this before awaiting admission; equal text after an edit is
    /// still a newer draft and must never be cleared or overwritten.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn insert(&mut self, text: &str) {
        self.replace_range(self.cursor..self.cursor, text);
    }

    pub fn undo(&mut self) {
        if let Some(snapshot) = self.history.pop() {
            self.redo.push(self.snapshot());
            self.restore(snapshot);
            self.revision = self.revision.saturating_add(1);
        }
    }

    pub fn redo(&mut self) {
        if let Some(snapshot) = self.redo.pop() {
            self.history.push(self.snapshot());
            self.restore(snapshot);
            self.revision = self.revision.saturating_add(1);
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            text: self.text.clone(),
            cursor: self.cursor,
        }
    }

    fn restore(&mut self, snapshot: Snapshot) {
        self.text = snapshot.text;
        self.cursor = snapshot.cursor.min(self.text.len());
        self.desired_column = None;
    }

    fn push_undo(&mut self, snapshot: Snapshot) {
        if self.secret {
            return;
        }
        self.history.push(snapshot);
        if self.history.len() > HISTORY_LIMIT {
            self.history.remove(0);
        }
        self.redo.clear();
    }

    pub fn left(&mut self) {
        self.cursor = self
            .text
            .grapheme_indices(true)
            .map(|(i, _)| i)
            .take_while(|i| *i < self.cursor)
            .last()
            .unwrap_or(0);
        self.desired_column = None;
    }

    pub fn right(&mut self) {
        self.cursor = self
            .text
            .grapheme_indices(true)
            .map(|(i, g)| i + g.len())
            .find(|i| *i > self.cursor)
            .unwrap_or(self.text.len());
        self.desired_column = None;
    }

    pub fn backspace(&mut self) {
        let end = self.cursor;
        self.left();
        let start = self.cursor;
        self.cursor = end;
        self.replace_range(start..end, "");
    }

    pub fn delete(&mut self) {
        let start = self.cursor;
        self.right();
        let end = self.cursor;
        self.cursor = start;
        self.replace_range(start..end, "");
    }

    pub fn home(&mut self) {
        self.cursor = self
            .text
            .grapheme_indices(true)
            .take_while(|(start, grapheme)| start + grapheme.len() <= self.cursor)
            .filter(|(_, grapheme)| is_line_break(grapheme))
            .map(|(start, grapheme)| start + grapheme.len())
            .last()
            .unwrap_or(0);
        self.desired_column = None;
    }

    pub fn end(&mut self) {
        self.cursor = self
            .text
            .grapheme_indices(true)
            .find(|(start, grapheme)| *start >= self.cursor && is_line_break(grapheme))
            .map_or(self.text.len(), |(start, _)| start);
        self.desired_column = None;
    }

    pub fn vertical(&mut self, delta: isize, width: u16) {
        let (lines, positions) = visual_layout(&self.text, width.max(1) as usize);
        let current = positions.iter().rev().find(|p| p.byte == self.cursor);
        if let Some(current) = current {
            let column = self.desired_column.unwrap_or(current.column);
            let row = current
                .row
                .saturating_add_signed(delta)
                .min(lines.len() - 1);
            if let Some(position) = positions
                .iter()
                .filter(|p| p.row == row)
                .min_by_key(|p| p.column.abs_diff(column))
            {
                self.cursor = position.byte;
            }
            self.desired_column = Some(column);
        }
    }

    pub fn viewport(&self, width: u16, max_rows: usize) -> Viewport {
        let width = width.max(1) as usize;
        let (lines, positions) = visual_layout(&self.text, width);
        let position = positions.iter().rev().find(|p| p.byte == self.cursor);
        let row = position.map_or(0, |p| p.row);
        let column = position.map_or(0, |p| p.column);
        let count = lines.len().min(max_rows.clamp(1, 6));
        let first = row.saturating_sub(count - 1).min(lines.len() - count);
        Viewport {
            lines: lines[first..first + count].to_vec(),
            cursor_row: row - first,
            cursor_column: column.min(width - 1),
        }
    }
}

fn is_line_break(grapheme: &str) -> bool {
    matches!(grapheme, "\n" | "\r\n" | "\r")
}

fn visual_layout(text: &str, width: usize) -> (Vec<String>, Vec<Position>) {
    let mut lines = vec![String::new()];
    let mut positions = vec![Position {
        byte: 0,
        row: 0,
        column: 0,
    }];
    let (mut row, mut column) = (0, 0usize);
    for (start, grapheme) in text.grapheme_indices(true) {
        let end = start + grapheme.len();
        if is_line_break(grapheme) {
            row += 1;
            column = 0;
            lines.push(String::new());
        } else {
            let mut cells = if grapheme == "\t" {
                4 - column % 4
            } else {
                grapheme.width()
            };
            if column > 0 && column.saturating_add(cells) > width {
                row += 1;
                column = 0;
                lines.push(String::new());
                positions.push(Position {
                    byte: start,
                    row,
                    column,
                });
                if grapheme == "\t" {
                    cells = 4;
                }
            }
            if grapheme == "\t" {
                cells = cells.min(width);
                lines[row].push_str(&" ".repeat(cells));
            } else {
                lines[row].push_str(grapheme);
            }
            column += cells;
        }
        positions.push(Position {
            byte: end,
            row,
            column,
        });
    }
    // Unlike a clamped cursor on the last glyph, a full row needs a real next-row caret.
    if column >= width {
        lines.push(String::new());
        positions.push(Position {
            byte: text.len(),
            row: row + 1,
            column: 0,
        });
    }
    (lines, positions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graphemes_paste_wrapping_and_resize_keep_the_buffer_and_caret() {
        let mut editor = Editor::default();
        editor.insert("a👩‍💻e\u{301}界\r\nnext\x1b");
        assert_eq!(editor.text(), "a👩‍💻e\u{301}界\r\nnext");
        editor.home();
        editor.left();
        editor.backspace();
        assert_eq!(editor.text(), "a👩‍💻e\u{301}\r\nnext");
        editor.left();
        editor.delete();
        assert_eq!(editor.text(), "a👩‍💻\r\nnext");
        let before = editor.text().to_owned();
        for width in [2, 8, 80, 3] {
            let view = editor.viewport(width, 6);
            assert!(view.cursor_column < width as usize);
            assert!(view.cursor_row < view.lines.len());
        }
        assert_eq!(editor.text(), before);
        editor.set("abcd");
        let view = editor.viewport(4, 6);
        assert_eq!((view.cursor_row, view.cursor_column), (1, 0));
        editor.set("one\ntwo\nthree\nfour\nfive\nsix\nseven");
        assert_eq!(editor.viewport(80, 6).lines.len(), 6);
        editor.vertical(-1, 80);
        editor.insert("!");
        assert!(editor.text().contains("six!"));
    }

    #[test]
    fn exact_mixed_line_endings_survive_layout_completion_and_undo() {
        let source = "日本 ▎e\u{301}\r\nlast\rlone\n\n";
        let mut editor = Editor::default();
        editor.insert(source);
        assert_eq!(editor.text().as_bytes(), source.as_bytes());
        for width in [1, 4, 80] {
            let view = editor.viewport(width, 6);
            assert!(view.lines.iter().all(|line| !line.contains(['\r', '\n'])));
            assert_eq!(editor.text().as_bytes(), source.as_bytes());
        }
        editor.home();
        editor.vertical(-2, 80);
        editor.end();
        assert!(source.is_char_boundary(editor.cursor_byte()));
        assert!(
            !(editor.cursor_byte() > 0
                && source.as_bytes()[editor.cursor_byte() - 1] == b'\r'
                && source.as_bytes().get(editor.cursor_byte()) == Some(&b'\n'))
        );
        assert!(editor.replace_range(0.."日本".len(), "保持\r\n"));
        assert_eq!(editor.text(), "保持\r\n ▎e\u{301}\r\nlast\rlone\n\n");
        editor.undo();
        assert_eq!(editor.text().as_bytes(), source.as_bytes());
        editor.redo();
        assert!(editor.text().starts_with("保持\r\n"));
    }

    #[test]
    fn undo_and_redo_restore_grapheme_edits_with_their_caret() {
        let mut editor = Editor::default();
        editor.insert("a👩‍💻e\u{301}");
        assert_eq!(editor.text(), "a👩‍💻e\u{301}");
        editor.left();
        editor.backspace();
        assert_eq!(editor.text(), "ae\u{301}");
        editor.undo();
        assert_eq!(editor.text(), "a👩‍💻e\u{301}");
        editor.redo();
        assert_eq!(editor.text(), "ae\u{301}");
        editor.undo();
        editor.undo();
        assert_eq!(editor.text(), "");
        editor.redo();
        assert_eq!(editor.text(), "a👩‍💻e\u{301}");
    }

    #[test]
    fn no_op_deletes_do_not_create_undo_steps() {
        let mut editor = Editor::default();
        editor.backspace();
        editor.delete();
        editor.undo();
        assert_eq!(editor.text(), "");
        editor.insert("kept");
        editor.undo();
        assert_eq!(editor.text(), "");
        editor.redo();
        assert_eq!(editor.text(), "kept");
    }

    #[test]
    fn revision_marks_content_identity_not_text_equality() {
        let mut editor = Editor::default();
        let empty = editor.revision();
        editor.backspace();
        editor.delete();
        assert_eq!(editor.revision(), empty, "no-op edits are not newer drafts");
        editor.insert("hello");
        let submitted = editor.revision();
        assert_ne!(submitted, empty);
        editor.insert("x");
        editor.backspace();
        assert_eq!(editor.text(), "hello");
        assert_ne!(
            editor.revision(),
            submitted,
            "equal text after an edit is still a newer draft"
        );
        editor.undo();
        assert_ne!(editor.revision(), submitted);
        editor.clear();
        editor.insert("hello");
        assert_ne!(editor.revision(), submitted);
        editor.left();
        editor.right();
        editor.home();
        editor.end();
        let moved = editor.revision();
        editor.left();
        assert_eq!(
            editor.revision(),
            moved,
            "caret movement alone is not an edit"
        );
    }
}

#[cfg(test)]
mod secret_tests {
    use super::Editor;

    #[test]
    fn secret_edits_never_enter_undo_or_redo_history() {
        let mut editor = Editor::secret();
        editor.insert("test-secret");
        assert!(!format!("{editor:?}").contains("test-secret"));
        editor.backspace();
        assert!(editor.history.is_empty() && editor.redo.is_empty());
        editor.undo();
        assert_eq!(editor.text(), "test-secre");
    }
}
