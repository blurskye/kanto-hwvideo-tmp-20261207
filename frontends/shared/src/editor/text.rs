//! Persistent piece table. Undo shares immutable chunks, never copies a file per key.
use std::{borrow::Cow, ops::Range, sync::Arc};
use unicode_segmentation::{GraphemeCursor, GraphemeIncomplete};

const GRAPHEME_WINDOW_BYTES: usize = 64;

#[derive(Clone, Debug)]
struct Piece {
    text: Arc<str>,
    range: Range<usize>,
}
impl Piece {
    fn as_str(&self) -> &str {
        &self.text[self.range.clone()]
    }
}
#[derive(Clone, Debug)]
pub(super) struct Text {
    pieces: Vec<Piece>,
    len: usize,
    // UTF-8 byte offsets. Updated at the edit, not reparsed during rendering.
    lines: Vec<usize>,
}
impl Text {
    pub fn new(text: String) -> Self {
        let len = text.len();
        let mut lines = vec![0];
        lines.extend(
            text.bytes()
                .enumerate()
                .filter_map(|(i, b)| (b == b'\n').then_some(i + 1)),
        );
        let pieces = if len == 0 {
            vec![]
        } else {
            vec![Piece {
                text: text.into(),
                range: 0..len,
            }]
        };
        Self { pieces, len, lines }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }
    pub fn boundary(&self, byte: usize) -> bool {
        if byte > self.len {
            return false;
        }
        let mut offset = 0;
        for piece in &self.pieces {
            let end = offset + piece.range.len();
            if byte <= end {
                return piece
                    .text
                    .is_char_boundary(piece.range.start + byte - offset);
            }
            offset = end;
        }
        byte == self.len
    }
    fn byte(&self, byte: usize) -> Option<u8> {
        let mut offset = 0;
        for piece in &self.pieces {
            if byte < offset + piece.range.len() {
                return Some(piece.text.as_bytes()[piece.range.start + byte - offset]);
            }
            offset += piece.range.len();
        }
        None
    }
    fn chunks(&self, range: Range<usize>) -> impl Iterator<Item = &str> {
        let from = range.start;
        let through = range.end;
        self.pieces
            .iter()
            .scan(0, |offset, piece| {
                let start = *offset;
                *offset += piece.range.len();
                Some((start, piece))
            })
            .take_while(move |(start, _)| *start < through)
            .filter_map(move |(start, piece)| {
                let from = from.max(start);
                let end = through.min(start + piece.range.len());
                (from < end).then(|| {
                    &piece.text
                        [(piece.range.start + from - start)..(piece.range.start + end - start)]
                })
            })
    }
    pub fn slice(&self, range: Range<usize>) -> String {
        let mut out = String::with_capacity(range.len());
        for chunk in self.chunks(range) {
            out.push_str(chunk);
        }
        out
    }
    pub(super) fn window(&self, range: Range<usize>) -> Cow<'_, str> {
        if range.is_empty() {
            return Cow::Borrowed("");
        }
        let mut offset = 0;
        for piece in &self.pieces {
            let end = offset + piece.range.len();
            if range.start >= offset && range.end <= end {
                return Cow::Borrowed(
                    &piece.text[(piece.range.start + range.start - offset)
                        ..(piece.range.start + range.end - offset)],
                );
            }
            if range.start < end {
                break;
            }
            offset = end;
        }
        Cow::Owned(self.slice(range))
    }
    pub fn source(&self) -> String {
        self.slice(0..self.len)
    }
    pub fn line_range(&self, line: usize) -> Range<usize> {
        let line = line.min(self.lines.len() - 1);
        let start = self.lines[line];
        let mut end = self.lines.get(line + 1).copied().unwrap_or(self.len);
        if end > start && self.byte(end - 1) == Some(b'\n') {
            end -= 1;
            if end > start && self.byte(end - 1) == Some(b'\r') {
                end -= 1;
            }
        }
        start..end
    }
    pub fn position(&self, byte: usize) -> (usize, usize) {
        let line = self
            .lines
            .partition_point(|start| *start <= byte)
            .saturating_sub(1);
        let range = self.line_range(line);
        (
            line,
            self.chunks(range.start..byte.min(range.end))
                .map(|chunk| chunk.chars().count())
                .sum(),
        )
    }
    pub fn byte_at(&self, line: usize, column: usize) -> usize {
        let range = self.line_range(line);
        let mut remaining = column;
        let mut byte = range.start;
        for chunk in self.chunks(range.clone()) {
            for (offset, _) in chunk.char_indices() {
                if remaining == 0 {
                    return byte + offset;
                }
                remaining -= 1;
            }
            byte += chunk.len();
        }
        range.end
    }
    /// User geometry only. `boundary`, `position` and `byte_at` stay scalar/byte exact.
    fn grapheme_query<T>(
        &self,
        byte: usize,
        mut query: impl FnMut(&mut GraphemeCursor, &str, usize) -> Result<T, GraphemeIncomplete>,
    ) -> T {
        assert!(
            self.boundary(byte),
            "grapheme query requires a validated scalar offset"
        );
        let mut width = GRAPHEME_WINDOW_BYTES;
        let mut start = byte.saturating_sub(width);
        let mut end = byte.saturating_add(width).min(self.len);
        loop {
            while !self.boundary(start) {
                start -= 1;
            }
            while !self.boundary(end) {
                end += 1;
            }
            let chunk = self.window(start..end);
            // Retry against a larger contiguous window rather than feeding split
            // lookbehind to the cursor: ZWJ/Indic/RI context can span many pieces.
            // Borrow a single piece; copy only this window when it crosses a seam.
            let mut cursor = GraphemeCursor::new(byte, self.len, true);
            match query(&mut cursor, &chunk, start) {
                Ok(result) => return result,
                Err(GraphemeIncomplete::PreContext(_) | GraphemeIncomplete::PrevChunk) => {
                    assert!(start > 0, "grapheme cursor requested context before source");
                    start = start.saturating_sub(width);
                }
                Err(GraphemeIncomplete::NextChunk) => {
                    assert!(
                        end < self.len,
                        "grapheme cursor requested context after source"
                    );
                    end = end.saturating_add(width).min(self.len);
                }
                Err(GraphemeIncomplete::InvalidOffset) => {
                    unreachable!("validated contiguous grapheme window")
                }
            }
            // Unicode has no fixed cluster/context limit. Grow only as requested,
            // bounded by the actual source, never guess a boundary at a cutoff.
            width = width
                .saturating_mul(2)
                .min(self.len.max(GRAPHEME_WINDOW_BYTES));
        }
    }
    // Keep the piece position across windows, so reloading near either end
    // of an edited document does not have to walk all preceding pieces.
    fn grapheme_window(
        &self,
        range: Range<usize>,
        index: &mut usize,
        offset: &mut usize,
    ) -> (usize, Cow<'_, str>) {
        while range.start < *offset {
            *index -= 1;
            *offset -= self.pieces[*index].range.len();
        }
        while range.start >= *offset + self.pieces[*index].range.len() {
            *offset += self.pieces[*index].range.len();
            *index += 1;
        }

        let first = self.pieces[*index].as_str();
        let first_end = *offset + first.len();
        if range.end <= first_end {
            return (*offset, Cow::Borrowed(first));
        }

        let mut from = range.start - *offset;
        while !first.is_char_boundary(from) {
            from -= 1;
        }
        let start = *offset + from;
        let mut chunk = String::with_capacity(range.end - start);
        chunk.push_str(&first[from..]);
        let mut end = first_end;
        for piece in &self.pieces[*index + 1..] {
            let piece = piece.as_str();
            let mut through = (range.end - end).min(piece.len());
            while !piece.is_char_boundary(through) {
                through += 1;
            }
            chunk.push_str(&piece[..through]);
            end += through;
            if end >= range.end {
                break;
            }
        }
        (start, Cow::Owned(chunk))
    }

    pub fn graphemes_from<'a, T: 'a>(
        &'a self,
        mut byte: usize,
        reverse: bool,
        mut map: impl FnMut(&str) -> T + 'a,
    ) -> impl Iterator<Item = (usize, T)> + 'a {
        assert!(self.boundary(byte), "grapheme walk requires a valid offset");
        let mut index = 0;
        let mut offset = 0;
        let mut start = byte;
        let mut window = Cow::Borrowed("");
        let mut cursor = GraphemeCursor::new(byte, self.len, true);
        std::iter::from_fn(move || {
            let mut radius = GRAPHEME_WINDOW_BYTES;
            loop {
                let boundary = if reverse {
                    cursor.prev_boundary(&window, start)
                } else {
                    cursor.next_boundary(&window, start)
                };
                match boundary {
                    Ok(Some(next)) => {
                        let from = byte.min(next);
                        let end = byte.max(next);
                        byte = next;
                        return Some((from, map(&window[from - start..end - start])));
                    }
                    Ok(None) => return None,
                    Err(GraphemeIncomplete::InvalidOffset) => {
                        unreachable!("validated contiguous grapheme window")
                    }
                    Err(_) => {
                        // Keep seams inside a contiguous window. If Unicode
                        // needs more context, retry from the last boundary.
                        let range =
                            byte.saturating_sub(radius)..byte.saturating_add(radius).min(self.len);
                        (start, window) = self.grapheme_window(range, &mut index, &mut offset);
                        cursor = GraphemeCursor::new(byte, self.len, true);
                        radius = radius.saturating_mul(2);
                    }
                }
            }
        })
    }

    pub fn previous(&self, byte: usize) -> usize {
        self.grapheme_query(byte, |cursor, chunk, start| {
            cursor.prev_boundary(chunk, start)
        })
        .unwrap_or(0)
    }
    pub fn next(&self, byte: usize) -> usize {
        self.grapheme_query(byte, |cursor, chunk, start| {
            cursor.next_boundary(chunk, start)
        })
        .unwrap_or(self.len)
    }
    pub fn grapheme_floor(&self, byte: usize) -> usize {
        if self.grapheme_query(byte, |cursor, chunk, start| {
            cursor.is_boundary(chunk, start)
        }) {
            byte
        } else {
            self.previous(byte)
        }
    }
    pub fn grapheme_ceil(&self, byte: usize) -> usize {
        if self.grapheme_query(byte, |cursor, chunk, start| {
            cursor.is_boundary(chunk, start)
        }) {
            byte
        } else {
            self.next(byte)
        }
    }
    /// Apply sorted, non-overlapping ranges in the original text's coordinates.
    /// The caller has validated their bounds, UTF-8 boundaries and final size.
    pub fn replace_ranges(
        &mut self,
        mut ranges: impl Iterator<Item = Range<usize>>,
        inserted: &str,
    ) {
        let inserted: Arc<str> = Arc::from(inserted);
        let newlines: Vec<_> = inserted
            .bytes()
            .enumerate()
            .filter_map(|(i, byte)| (byte == b'\n').then_some(i + 1))
            .collect();
        let mut old_pieces = self
            .pieces
            .iter()
            .scan(0, |offset, piece| {
                let start = *offset;
                *offset += piece.range.len();
                Some((start, *offset, piece))
            })
            .peekable();
        let mut old_lines = self.lines.iter().copied().skip(1).peekable();
        let mut pieces: Vec<Piece> = Vec::with_capacity(self.pieces.len());
        let mut append_piece = |piece: Piece| {
            if let Some(last) = pieces.last_mut() {
                if Arc::ptr_eq(&last.text, &piece.text) && last.range.end == piece.range.start {
                    last.range.end = piece.range.end;
                    return;
                }
            }
            pieces.push(piece);
        };
        let mut lines = Vec::with_capacity(self.lines.len());
        lines.push(0);
        let (mut from, mut len) = (0, 0);
        loop {
            let range = ranges.next();
            let through = range.as_ref().map_or(self.len, |range| range.start);
            while let Some(&(start, end, piece)) = old_pieces.peek() {
                if start >= through {
                    break;
                }
                let kept_start = from.max(start);
                let kept_end = through.min(end);
                if kept_start < kept_end {
                    append_piece(Piece {
                        text: piece.text.clone(),
                        range: (piece.range.start + kept_start - start)
                            ..(piece.range.start + kept_end - start),
                    });
                }
                if end > through {
                    break;
                }
                old_pieces.next();
            }
            // A line start survives if the newline just before it survives.
            while let Some(&start) = old_lines.peek() {
                if start > through {
                    break;
                }
                old_lines.next();
                if start > from {
                    lines.push(len + start - from);
                }
            }
            len += through - from;
            let Some(range) = range else { break };
            if !inserted.is_empty() {
                append_piece(Piece {
                    text: inserted.clone(),
                    range: 0..inserted.len(),
                });
                lines.extend(newlines.iter().map(|offset| len + *offset));
                len += inserted.len();
            }
            from = range.end;
        }
        self.pieces = pieces;
        self.lines = lines;
        self.len = len;
    }
}
