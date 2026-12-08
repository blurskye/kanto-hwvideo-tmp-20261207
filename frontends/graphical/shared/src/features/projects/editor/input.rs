//! The browser input receiver owns only uncommitted OS text, never file contents.
//!
//! The receiver's native value holds the text typed since it was last cleared.
//! `acknowledged` is the part of that value the buffer has already taken, so an
//! event adds only what lies past it. The native value is not cleared while the
//! user types: a clear reaches the native control later, and a keystroke before
//! then would repeat text. The receiver is cleared when it loses focus, where no
//! keystroke is expected.
//! Composition data is typed Dioxus 0.7 input; local Rust edits own all Undo.
use super::buffer::{Buffer, BufferError};

#[derive(Clone, Default)]
pub(super) struct InputSession {
    acknowledged: String,
}

impl InputSession {
    /// The native text the buffer has already taken.
    pub fn acknowledged(&self) -> &str {
        &self.acknowledged
    }
    /// Call after the native value has been cleared.
    pub fn forget(&mut self) {
        self.acknowledged.clear();
    }
    pub fn start(&mut self, buffer: &mut Buffer) {
        buffer.start_composition();
    }
    pub fn end(&mut self, buffer: &mut Buffer, text: String) -> Result<(), BufferError> {
        let result = buffer.commit_composition(&text);
        // The native value holds the composed text. It is consumed even if the buffer refused it.
        self.acknowledged.push_str(&text);
        result
    }
    pub fn input(&mut self, buffer: &mut Buffer, value: String) -> Result<(), BufferError> {
        let text = added(&self.acknowledged, &value);
        if buffer.composing() {
            buffer.update_composition(text);
            return Ok(());
        }
        // Consumed even if the buffer refuses it (for example, over its size bound),
        // so a later event cannot replay the refused text.
        self.acknowledged = value;
        if text.is_empty() {
            return Ok(());
        }
        buffer.insert(buffer.revision(), &text)
    }
}

/// The text that `value` adds to `acknowledged`. A keystroke appends. Any other
/// native edit keeps only the changed middle, so text is never repeated.
fn added(acknowledged: &str, value: &str) -> String {
    if let Some(rest) = value.strip_prefix(acknowledged) {
        return rest.to_owned();
    }
    let old: Vec<char> = acknowledged.chars().collect();
    let new: Vec<char> = value.chars().collect();
    let prefix = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
    let suffix = old[prefix..]
        .iter()
        .rev()
        .zip(new[prefix..].iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    new[prefix..new.len() - suffix].iter().collect()
}

#[cfg(test)]
mod tests {
    use super::super::buffer::Selection;
    use super::*;
    use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, FileTarget};

    fn open(content: &str) -> Buffer {
        Buffer::open(FileSnapshot {
            target: FileTarget {
                project_directory_id: "grant".into(),
                path: "a".into(),
            },
            revision: FileRevision("ab".repeat(32)),
            content: content.into(),
        })
        .unwrap()
    }

    #[test]
    fn composition_commit_is_acknowledged_so_its_echo_adds_nothing() {
        let mut b = open("tail");
        let mut input = InputSession::default();
        input.start(&mut b);
        input.input(&mut b, "に".into()).unwrap();
        input.input(&mut b, "日本".into()).unwrap();
        assert_eq!(b.source(), "tail");
        input.end(&mut b, "日本".into()).unwrap();
        assert_eq!(b.source(), "日本tail");
        input.input(&mut b, "日本".into()).unwrap();
        assert_eq!(b.source(), "日本tail");
        assert_eq!(b.revision(), 1);
        input.input(&mut b, "日本日本".into()).unwrap();
        assert_eq!(b.source(), "日本日本tail");
    }

    #[test]
    fn typing_appends_only_the_new_native_text() {
        let mut b = open("");
        let mut input = InputSession::default();
        input.input(&mut b, "a".into()).unwrap();
        input.input(&mut b, "ab".into()).unwrap();
        input.input(&mut b, "aba".into()).unwrap();
        assert_eq!(b.source(), "aba");
    }

    #[test]
    fn a_forgotten_native_value_does_not_hide_the_next_keystroke() {
        let mut b = open("");
        let mut input = InputSession::default();
        input.input(&mut b, "a".into()).unwrap();
        input.forget();
        input.input(&mut b, "a".into()).unwrap();
        assert_eq!(b.source(), "aa");
    }

    #[test]
    fn combining_composition_commit_echo_and_grapheme_delete_share_retained_undo() {
        let mut b = open("e\r\n");
        b.select(vec![Selection::caret(1)]).unwrap();
        let source_revision = b.source_revision.clone();
        let mut input = InputSession::default();
        input.start(&mut b);
        input.input(&mut b, "\u{301}".into()).unwrap();
        assert_eq!(b.source(), "e\r\n");
        assert_eq!(b.preedit(), "\u{301}");
        assert_eq!(b.delete(0, true), Err(BufferError::Composing));
        input.end(&mut b, "\u{301}".into()).unwrap();
        input.input(&mut b, "\u{301}".into()).unwrap();
        assert_eq!(b.source(), "e\u{301}\r\n");
        assert_eq!(b.revision(), 1, "the final input echo is not another edit");
        b.delete(1, true).unwrap();
        assert_eq!(b.source(), "\r\n");
        b.undo(2).unwrap();
        assert_eq!(b.source(), "e\u{301}\r\n");
        b.undo(3).unwrap();
        assert_eq!(b.source(), "e\r\n");
        assert_eq!(b.selections(), &[Selection::caret(1)]);
        assert!(!b.dirty());
        assert_eq!(b.source_revision, source_revision);
        b.redo(4).unwrap();
        assert_eq!(b.source(), "e\u{301}\r\n");
    }

    #[test]
    fn zwj_composition_keeps_reverse_multiselections_and_one_undo_transaction() {
        let mut b = open("one/two");
        let selections = vec![
            Selection { anchor: 3, head: 0 },
            Selection { anchor: 7, head: 4 },
        ];
        b.select(selections.clone()).unwrap();
        let mut input = InputSession::default();
        input.start(&mut b);
        input.input(&mut b, "👩🏽‍".into()).unwrap();
        input.end(&mut b, "👩🏽‍🚀".into()).unwrap();
        input.input(&mut b, "👩🏽‍🚀".into()).unwrap();
        assert_eq!(b.source(), "👩🏽‍🚀/👩🏽‍🚀");
        assert_eq!(b.revision(), 1);
        b.delete(1, true).unwrap();
        assert_eq!(b.source(), "/");
        b.undo(2).unwrap();
        assert_eq!(b.source(), "👩🏽‍🚀/👩🏽‍🚀");
        b.undo(3).unwrap();
        assert_eq!(b.source(), "one/two");
        assert_eq!(b.selections(), selections);
        assert!(!b.dirty());
    }
}
