//! Local retained editor model. Bytes are explicit UTF-8 boundaries, not DOM UTF-16.
//! User motion/deletion uses extended graphemes; programmatic edits remain scalar-exact.
use super::text::Text;
use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, SaveFile, MAX_FILE_BYTES};
use std::ops::Range;

const MAX_CURSORS: usize = 128;
const MAX_UNDO: usize = 128;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    pub anchor: usize,
    pub head: usize,
}
impl Selection {
    pub fn caret(byte: usize) -> Self {
        Self {
            anchor: byte,
            head: byte,
        }
    }
    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BufferError {
    StaleRevision,
    InvalidSelection,
    Overlap,
    TooLarge,
    TooManySelections,
    Composing,
    Platform,
}
impl std::fmt::Display for BufferError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::StaleRevision => "The buffer changed; the operation was not applied.",
            Self::InvalidSelection => "Selection must lie on UTF-8 boundaries.",
            Self::Overlap => "Overlapping cursors cannot be edited as one transaction.",
            Self::TooLarge => "Editor file exceeds the 256 KiB limit.",
            Self::TooManySelections => {
                "This operation supports at most 128 selections; nothing was replaced."
            }
            Self::Composing => "Finish composing before changing the buffer.",
            Self::Platform => {
                "The platform could not focus or scroll the editor. Your buffer was kept."
            }
        })
    }
}
#[derive(Clone, Debug)]
struct Version {
    text: Text,
    selections: Vec<Selection>,
    content_id: u64,
}
#[derive(Clone, Debug)]
struct Transaction {
    before: Version,
    after: Version,
}
#[derive(Clone, Debug)]
struct Composition {
    revision: u64,
    selections: Vec<Selection>,
    pub preedit: String,
}
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ViewState {
    pub top_line: usize,
    pub top_fraction: f64,
    pub left_column: usize,
    pub visible_lines: usize,
}
#[derive(Clone, Debug)]
pub struct SaveTicket {
    pub request: SaveFile,
    pub content_id: u64,
    pub revision: u64,
}
#[derive(Clone, Debug)]
pub struct Buffer {
    pub target: kanto_contracts::projects::editor::FileTarget,
    pub source_revision: FileRevision,
    current: Version,
    revision: u64,
    next_content_id: u64,
    saved_content_id: u64,
    saved: Version,
    undo: Vec<Transaction>,
    redo: Vec<Transaction>,
    composition: Option<Composition>,
    pub view: ViewState,
}
#[derive(Clone, Copy)]
pub enum Motion {
    Left,
    Right,
    Up,
    Down,
    PageUp,
    PageDown,
    Home,
    End,
}

impl Buffer {
    pub fn open(file: FileSnapshot) -> Result<Self, BufferError> {
        if file.content.len() > MAX_FILE_BYTES {
            return Err(BufferError::TooLarge);
        }
        let current = Version {
            text: Text::new(file.content),
            selections: vec![Selection::caret(0)],
            content_id: 0,
        };
        Ok(Self {
            target: file.target,
            source_revision: file.revision,
            saved: current.clone(),
            current,
            revision: 0,
            next_content_id: 1,
            saved_content_id: 0,
            undo: vec![],
            redo: vec![],
            composition: None,
            view: ViewState {
                visible_lines: 32,
                ..Default::default()
            },
        })
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn dirty(&self) -> bool {
        self.current.content_id != self.saved_content_id
    }
    pub fn composing(&self) -> bool {
        self.composition.is_some()
    }
    pub fn preedit(&self) -> &str {
        self.composition
            .as_ref()
            .map(|c| c.preedit.as_str())
            .unwrap_or("")
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() && !self.composing()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty() && !self.composing()
    }
    pub fn source(&self) -> String {
        self.current.text.source()
    }
    /// Last opened/acknowledged source, not a fresh filesystem observation.
    /// Unknown saves do not advance this checkpoint.
    pub fn saved_snapshot(&self) -> FileSnapshot {
        FileSnapshot {
            target: self.target.clone(),
            revision: self.source_revision.clone(),
            content: self.saved.text.source(),
        }
    }
    pub fn len(&self) -> usize {
        self.current.text.len()
    }
    /// Whether the current buffer has no text.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub fn boundary(&self, byte: usize) -> bool {
        self.current.text.boundary(byte)
    }
    pub fn selections(&self) -> &[Selection] {
        &self.current.selections
    }
    pub fn line_count(&self) -> usize {
        self.current.text.line_count()
    }
    pub fn line_range(&self, line: usize) -> Range<usize> {
        self.current.text.line_range(line)
    }
    pub fn slice(&self, range: Range<usize>) -> String {
        self.current.text.slice(range)
    }
    /// The grapheme starting at a validated grapheme boundary, and its end.
    pub fn grapheme_at(&self, byte: usize) -> (std::borrow::Cow<'_, str>, usize) {
        let text = &self.current.text;
        let end = text.next(byte);
        (text.window(byte..end), end)
    }
    /// Map graphemes in either direction from a grapheme boundary, with their byte starts.
    pub fn graphemes_from<'a, T: 'a>(
        &'a self,
        byte: usize,
        reverse: bool,
        map: impl FnMut(&str) -> T + 'a,
    ) -> impl Iterator<Item = (usize, T)> + 'a {
        self.current.text.graphemes_from(byte, reverse, map)
    }
    /// The grapheme boundary strictly before a valid byte offset, or zero.
    pub fn previous_grapheme_boundary(&self, byte: usize) -> usize {
        self.current.text.previous(byte)
    }
    /// Snap a valid scalar offset to the start of its grapheme.
    pub fn grapheme_floor(&self, byte: usize) -> usize {
        self.current.text.grapheme_floor(byte)
    }
    pub fn position(&self, byte: usize) -> (usize, usize) {
        self.current.text.position(byte)
    }
    pub fn byte_at(&self, line: usize, column: usize) -> usize {
        self.current.text.byte_at(line, column)
    }
    fn ready(&self, expected: u64) -> Result<(), BufferError> {
        if expected != self.revision {
            Err(BufferError::StaleRevision)
        } else if self.composing() {
            Err(BufferError::Composing)
        } else {
            Ok(())
        }
    }
    fn validate_selections(&self, selections: &[Selection]) -> Result<(), BufferError> {
        if selections.len() > MAX_CURSORS {
            return Err(BufferError::TooManySelections);
        }
        if selections.is_empty()
            || selections.iter().any(|s| {
                !self.current.text.boundary(s.anchor) || !self.current.text.boundary(s.head)
            })
        {
            return Err(BufferError::InvalidSelection);
        }
        let mut ranges: Vec<_> = selections.iter().map(|s| s.range()).collect();
        ranges.sort_by_key(|r| (r.start, r.end));
        if ranges
            .windows(2)
            .any(|pair| pair[0].end > pair[1].start || pair[0].start == pair[1].start)
        {
            return Err(BufferError::Overlap);
        }
        Ok(())
    }
    pub fn select(&mut self, selections: Vec<Selection>) -> Result<(), BufferError> {
        self.ready(self.revision)?;
        self.validate_selections(&selections)?;
        self.current.selections = selections;
        Ok(())
    }
    /// One atomic transaction, all coordinates refer to the same pre-edit revision.
    pub fn insert(&mut self, expected: u64, text: &str) -> Result<(), BufferError> {
        self.ready(expected)?;
        self.replace(expected, self.current.selections.clone(), text)
    }
    /// Replace one ordered byte range without first changing the current selection.
    pub fn replace_range(&mut self, range: Range<usize>, text: &str) -> Result<(), BufferError> {
        if range.start > range.end {
            return Err(BufferError::InvalidSelection);
        }
        self.replace(
            self.revision,
            vec![Selection {
                anchor: range.start,
                head: range.end,
            }],
            text,
        )
    }

    /// Cut the primary selection, returning exactly the graphemes removed.
    pub fn cut_primary(&mut self) -> Result<Option<String>, BufferError> {
        self.ready(self.revision)?;
        let range = self.current.selections[0].range();
        if range.is_empty() {
            return Ok(None);
        }
        let text = &self.current.text;
        let range = text.grapheme_floor(range.start)..text.grapheme_ceil(range.end);
        let cut = self.slice(range.clone());
        self.replace_range(range, "")?;
        Ok(Some(cut))
    }

    fn replace(
        &mut self,
        expected: u64,
        selections: Vec<Selection>,
        text: &str,
    ) -> Result<(), BufferError> {
        self.ready(expected)?;
        self.validate_selections(&selections)?;
        let removed: usize = selections.iter().map(|s| s.range().len()).sum();
        let inserted = text
            .len()
            .checked_mul(selections.len())
            .ok_or(BufferError::TooLarge)?;
        if self.len() - removed + inserted > MAX_FILE_BYTES {
            return Err(BufferError::TooLarge);
        }
        let unchanged = selections.iter().all(|s| self.slice(s.range()) == text);
        if unchanged && selections.iter().all(|s| s.anchor == s.head) {
            return Ok(());
        }
        let before = self.current.clone();
        let mut ordered: Vec<_> = selections
            .iter()
            .enumerate()
            .map(|(index, s)| (index, s.range()))
            .collect();
        ordered.sort_by_key(|(_, r)| r.start);
        let mut carets = vec![Selection::default(); selections.len()];
        let mut shift = 0isize;
        for (index, range) in &ordered {
            let head = range
                .start
                .checked_add_signed(shift)
                .expect("validated edit")
                + text.len();
            carets[*index] = Selection::caret(head);
            shift += text.len() as isize - range.len() as isize;
        }
        if !unchanged {
            self.current
                .text
                .replace_ranges(ordered.into_iter().map(|(_, range)| range), text);
            self.current.content_id = self.next_content_id;
            self.next_content_id += 1;
        }
        let mut unique = Vec::with_capacity(carets.len());
        for caret in carets {
            if !unique.contains(&caret) {
                unique.push(caret);
            }
        }
        self.current.selections = unique;
        self.revision += 1;
        self.undo.push(Transaction {
            before,
            after: self.current.clone(),
        });
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.reveal_primary();
        Ok(())
    }
    pub fn delete(&mut self, expected: u64, backward: bool) -> Result<(), BufferError> {
        self.ready(expected)?;
        let selections = self
            .current
            .selections
            .iter()
            .map(|s| {
                let text = &self.current.text;
                if s.anchor != s.head {
                    let range = s.range();
                    let start = text.grapheme_floor(range.start);
                    let end = text.grapheme_ceil(range.end);
                    if s.anchor < s.head {
                        Selection {
                            anchor: start,
                            head: end,
                        }
                    } else {
                        Selection {
                            anchor: end,
                            head: start,
                        }
                    }
                } else if backward {
                    Selection {
                        anchor: text.previous(s.head),
                        head: text.grapheme_ceil(s.head),
                    }
                } else {
                    Selection {
                        anchor: text.grapheme_floor(s.head),
                        head: text.next(s.head),
                    }
                }
            })
            .collect();
        // Expansion can make scalar-exact programmatic selections overlap. The
        // normal batch validation rejects that before any text/history changes.
        self.replace(expected, selections, "")
    }
    pub fn undo(&mut self, expected: u64) -> Result<bool, BufferError> {
        self.ready(expected)?;
        let Some(transaction) = self.undo.pop() else {
            return Ok(false);
        };
        self.current = transaction.before.clone();
        self.revision += 1;
        self.redo.push(transaction);
        self.reveal_primary();
        Ok(true)
    }
    pub fn redo(&mut self, expected: u64) -> Result<bool, BufferError> {
        self.ready(expected)?;
        let Some(transaction) = self.redo.pop() else {
            return Ok(false);
        };
        self.current = transaction.after.clone();
        self.revision += 1;
        self.undo.push(transaction);
        self.reveal_primary();
        Ok(true)
    }
    pub fn move_selection(&mut self, motion: Motion, extend: bool) -> Result<(), BufferError> {
        self.ready(self.revision)?;
        let selections: Vec<_> = self
            .current
            .selections
            .iter()
            .map(|selection| {
                let text = &self.current.text;
                let head = match motion {
                    Motion::Left if !extend && selection.anchor != selection.head => {
                        text.grapheme_floor(selection.range().start)
                    }
                    Motion::Right if !extend && selection.anchor != selection.head => {
                        text.grapheme_ceil(selection.range().end)
                    }
                    Motion::Left => text.previous(selection.head),
                    Motion::Right => text.next(selection.head),
                    _ => {
                        let (line, column) = self.position(selection.head);
                        let range = self.line_range(line);
                        let byte = match motion {
                            Motion::Up => self.byte_at(line.saturating_sub(1), column),
                            Motion::Down => {
                                self.byte_at((line + 1).min(self.line_count() - 1), column)
                            }
                            Motion::PageUp => self.byte_at(
                                line.saturating_sub(self.view.visible_lines.clamp(1, 160)),
                                column,
                            ),
                            Motion::PageDown => self.byte_at(
                                (line + self.view.visible_lines.clamp(1, 160))
                                    .min(self.line_count() - 1),
                                column,
                            ),
                            Motion::Home => range.start,
                            Motion::End => range.end,
                            Motion::Left | Motion::Right => {
                                unreachable!("horizontal motion handled above")
                            }
                        };
                        // Columns remain scalar coordinates, not guessed glyph widths.
                        text.grapheme_floor(byte)
                    }
                };
                let anchor = if !extend {
                    head
                } else if head < selection.anchor {
                    text.grapheme_ceil(selection.anchor)
                } else {
                    text.grapheme_floor(selection.anchor)
                };
                Selection { anchor, head }
            })
            .collect();
        // Converging carets collapse; they must never duplicate the next insertion.
        let mut unique = Vec::new();
        for selection in selections {
            if !unique.contains(&selection) {
                unique.push(selection);
            }
        }
        self.select(unique)?;
        self.reveal_primary();
        Ok(())
    }
    pub fn reveal_primary(&mut self) {
        let line = self.position(self.current.selections[0].head).0;
        let height = self.view.visible_lines.clamp(1, 160);
        if line < self.view.top_line {
            self.view.top_line = line;
            self.view.top_fraction = 0.0;
        } else if line >= self.view.top_line + height {
            self.view.top_line = line + 1 - height;
            self.view.top_fraction = 0.0;
        }
        let column = self.position(self.current.selections[0].head).1;
        if column < self.view.left_column {
            self.view.left_column = column;
        } else if column >= self.view.left_column + 120 {
            self.view.left_column = column + 1 - 120;
        }
    }
    pub fn find(&self, needle: &str, limit: usize) -> Vec<Range<usize>> {
        if needle.is_empty() {
            return vec![];
        }
        self.source()
            .match_indices(needle)
            .take(limit.min(MAX_CURSORS))
            .map(|(start, text)| start..start + text.len())
            .collect()
    }
    pub fn find_next(&mut self, needle: &str) -> Result<bool, BufferError> {
        self.ready(self.revision)?;
        let source = self.source();
        if needle.is_empty() {
            return Ok(false);
        }
        let start = self.current.selections[0].range().end;
        let found = source[start..]
            .find(needle)
            .map(|i| start + i)
            .or_else(|| source[..start].find(needle));
        let Some(from) = found else {
            return Ok(false);
        };
        self.select(vec![Selection {
            anchor: from,
            head: from + needle.len(),
        }])?;
        self.reveal_primary();
        Ok(true)
    }
    pub fn replace_all(
        &mut self,
        expected: u64,
        needle: &str,
        replacement: &str,
    ) -> Result<usize, BufferError> {
        self.ready(expected)?;
        if needle.is_empty() {
            return Ok(0);
        }
        // No silently partial Replace all: the batch limit is explicit.
        let ranges: Vec<_> = self
            .source()
            .match_indices(needle)
            .take(MAX_CURSORS + 1)
            .map(|(start, text)| Selection {
                anchor: start,
                head: start + text.len(),
            })
            .collect();
        if ranges.len() > MAX_CURSORS {
            return Err(BufferError::TooManySelections);
        }
        let count = ranges.len();
        if count > 0 {
            self.replace(expected, ranges, replacement)?;
        }
        Ok(count)
    }
    pub fn start_composition(&mut self) {
        if self.composition.is_none() {
            self.composition = Some(Composition {
                revision: self.revision,
                selections: self.current.selections.clone(),
                preedit: String::new(),
            });
        }
    }
    pub fn update_composition(&mut self, preedit: String) {
        if let Some(composition) = &mut self.composition {
            composition.preedit = preedit;
        }
    }
    pub fn commit_composition(&mut self, text: &str) -> Result<(), BufferError> {
        let Some(composition) = self.composition.take() else {
            return Ok(());
        };
        if text.is_empty() {
            return Ok(());
        } // cancelled composition preserves selected source
        self.replace(composition.revision, composition.selections, text)
    }
    pub fn cancel_composition(&mut self) {
        self.composition = None;
    }
    pub fn save_ticket(&self) -> Result<SaveTicket, BufferError> {
        self.ready(self.revision)?;
        Ok(SaveTicket {
            request: SaveFile {
                target: self.target.clone(),
                expected_revision: self.source_revision.clone(),
                content: self.source(),
            },
            content_id: self.current.content_id,
            revision: self.revision,
        })
    }
    /// Explicit discard restores the last acknowledged source in THIS model.
    /// It is undoable; Undo restores dirty state and therefore the root guard.
    pub fn discard(&mut self, expected: u64) -> Result<(), BufferError> {
        self.ready(expected)?;
        if !self.dirty() {
            return Ok(());
        }
        let before = self.current.clone();
        self.current = self.saved.clone();
        self.undo.push(Transaction {
            before,
            after: self.current.clone(),
        });
        if self.undo.len() > MAX_UNDO {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision = self
            .revision
            .checked_add(1)
            .expect("editor revision exhausted");
        let top = self.view.top_line.min(self.line_count() - 1);
        if top != self.view.top_line {
            self.view.top_line = top;
            self.view.top_fraction = 0.0;
        }
        self.reveal_primary();
        Ok(())
    }
    /// Explicitly adopt an inspected disk checkpoint without changing text or Undo.
    pub fn adopt_checkpoint(
        &mut self,
        expected: u64,
        file: &FileSnapshot,
    ) -> Result<(), BufferError> {
        self.ready(expected)?;
        if file.target != self.target || !file.revision.valid() {
            return Err(BufferError::StaleRevision);
        }
        if file.content.len() > MAX_FILE_BYTES {
            return Err(BufferError::TooLarge);
        }
        let content_id = if file.content == self.source() {
            self.current.content_id
        } else {
            let id = self.next_content_id;
            self.next_content_id = self
                .next_content_id
                .checked_add(1)
                .expect("editor content identity exhausted");
            id
        };
        self.source_revision = file.revision.clone();
        self.saved_content_id = content_id;
        self.saved = Version {
            text: Text::new(file.content.clone()),
            selections: vec![Selection::caret(0)],
            content_id,
        };
        self.revision = self
            .revision
            .checked_add(1)
            .expect("editor revision exhausted");
        Ok(())
    }
    /// An ack advances only the saved checkpoint, never overwrites newer text/Undo.
    pub fn acknowledge(&mut self, ticket: &SaveTicket, file: &FileSnapshot) -> bool {
        if file.target != self.target
            || file.content != ticket.request.content
            || !file.revision.valid()
            || self.source_revision != ticket.request.expected_revision
        {
            return false;
        }
        self.source_revision = file.revision.clone();
        self.saved_content_id = ticket.content_id;
        self.saved = Version {
            text: Text::new(file.content.clone()),
            selections: vec![Selection::caret(0)],
            content_id: ticket.content_id,
        };
        true
    }
}

#[cfg(test)]
mod tests;
