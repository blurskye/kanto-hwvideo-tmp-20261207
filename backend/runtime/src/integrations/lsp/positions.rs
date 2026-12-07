//! Wire encoding is negotiated; public/editor coordinates remain UTF-8 bytes.
use anyhow::{ensure, Context, Result};
use kanto_contracts::projects::language::ByteRange;
use serde_json::{json, Value};
#[derive(Clone, Copy)]
pub(super) enum Encoding {
    Utf8,
    Utf16,
    Utf32,
}
pub(super) struct Position {
    line: usize,
    column: std::ops::Range<usize>,
}
impl Position {
    pub fn at(text: &str, offset: u32) -> Result<Self> {
        let offset = offset as usize;
        ensure!(
            offset <= text.len() && text.is_char_boundary(offset),
            "Invalid UTF-8 document position."
        );
        let (mut line, mut start) = (0, 0);
        loop {
            let (end, next) = line_end(text, start);
            if offset <= end {
                break;
            }
            start = next.context("Position exceeds the last line.")?;
            ensure!(offset >= start, "Position is inside a CRLF line ending.");
            line += 1;
        }
        Ok(Self {
            line,
            column: start..offset,
        })
    }
}
impl Encoding {
    pub fn negotiate(value: Option<&str>) -> Result<Self> {
        match value.unwrap_or("utf-16") {
            "utf-8" => Ok(Self::Utf8),
            "utf-16" => Ok(Self::Utf16),
            "utf-32" => Ok(Self::Utf32),
            _ => anyhow::bail!("Server selected an unadvertised position encoding."),
        }
    }
    pub fn position(self, text: &str, position: Position) -> Value {
        let Position { line, column } = position;
        let column_text = &text[column];
        let character = match self {
            Self::Utf8 => column_text.len(),
            Self::Utf16 => column_text.encode_utf16().count(),
            Self::Utf32 => column_text.chars().count(),
        };
        json!({"line":line,"character":character})
    }
}

pub(super) struct Lines<'a> {
    text: &'a str,
    bounds: Vec<(usize, usize)>,
}

impl<'a> Lines<'a> {
    pub fn new(text: &'a str) -> Self {
        let mut bounds = Vec::new();
        let mut start = 0;
        loop {
            let (end, next) = line_end(text, start);
            bounds.push((start, end));
            let Some(next) = next else { break };
            start = next;
        }
        Self { text, bounds }
    }

    pub fn line(&self, index: usize) -> Option<(usize, &'a str)> {
        let &(start, end) = self.bounds.get(index)?;
        Some((start, &self.text[start..end]))
    }

    pub fn offset(&self, encoding: Encoding, position: &Value) -> Result<u32> {
        let line = wire_index(position, "line")? as usize;
        let character = wire_index(position, "character")? as usize;
        let &(start, end) = self.bounds.get(line).context("LSP line exceeds buffer.")?;
        let content = &self.text[start..end];
        let byte = match encoding {
            Encoding::Utf8 => {
                let character = character.min(content.len());
                ensure!(
                    content.is_char_boundary(character),
                    "LSP position splits a UTF-8 scalar."
                );
                character
            }
            Encoding::Utf16 | Encoding::Utf32 => {
                let mut units = 0;
                let mut found = None;
                for (byte, ch) in content.char_indices() {
                    if units == character {
                        found = Some(byte);
                        break;
                    }
                    units += match encoding {
                        Encoding::Utf16 => ch.len_utf16(),
                        _ => 1,
                    };
                }
                if found.is_none() && units <= character {
                    found = Some(content.len());
                }
                found.context("LSP position splits a scalar or exceeds the line.")?
            }
        };
        Ok((start + byte) as u32)
    }
    pub fn range(&self, encoding: Encoding, range: &Value) -> Result<ByteRange> {
        let start = self.offset(encoding, &range["start"])?;
        let end = self.offset(encoding, &range["end"])?;
        ensure!(start <= end, "Reversed LSP range.");
        Ok(ByteRange { start, end })
    }
}
/// Line and column, both starting at 1, of a UTF-8 byte offset. The column
/// counts characters.
pub(crate) fn line_column(text: &str, offset: u32) -> (u32, u32) {
    let offset = (offset as usize).min(text.len());
    let (mut line, mut start) = (1, 0);
    loop {
        let (end, next) = line_end(text, start);
        match next {
            Some(next) if offset >= next => {
                start = next;
                line += 1;
            }
            _ => {
                let column = text[start..offset.min(end)].chars().count() + 1;
                return (line, column as u32);
            }
        }
    }
}
/// The byte offset for a line and a character column that both start at 1.
pub(crate) fn offset_at(text: &str, line: u32, column: u32) -> Result<u32> {
    ensure!(line >= 1 && column >= 1, "Line and column start at 1.");
    let mut start = 0;
    for _ in 1..line {
        start = line_end(text, start)
            .1
            .with_context(|| format!("The file has fewer than {line} lines."))?;
    }
    let content = &text[start..line_end(text, start).0];
    let skip = column as usize - 1;
    let byte = content
        .char_indices()
        .nth(skip)
        .map(|(byte, _)| byte)
        .or_else(|| (content.chars().count() == skip).then_some(content.len()))
        .with_context(|| format!("Line {line} is shorter than column {column}."))?;
    Ok((start + byte) as u32)
}
pub(super) fn wire_index(position: &Value, key: &str) -> Result<u32> {
    position[key]
        .as_u64()
        .and_then(|value| u32::try_from(value).ok())
        .context("Invalid LSP position.")
}

// LSP recognizes LF, CRLF and CR line endings. The bytes between CR and
// LF are not a representable wire position; never clamp or guess an offset.
fn line_end(text: &str, start: usize) -> (usize, Option<usize>) {
    let Some(relative) = text.as_bytes()[start..]
        .iter()
        .position(|byte| matches!(byte, b'\r' | b'\n'))
    else {
        return (text.len(), None);
    };
    let end = start + relative;
    let crlf = text.as_bytes()[end] == b'\r' && text.as_bytes().get(end + 1) == Some(&b'\n');
    (end, Some(end + if crlf { 2 } else { 1 }))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bare_cr_and_mixed_line_endings_remain_exact() {
        let text = "é\r🙂\r\n字\n";
        let lines = Lines::new(text);
        for encoding in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            for byte in [0, 2, 3, 7, 9, 12, 13] {
                assert_eq!(
                    lines
                        .offset(
                            encoding,
                            &encoding.position(text, Position::at(text, byte).unwrap())
                        )
                        .unwrap(),
                    byte
                );
            }
            assert!(Position::at(text, 8).is_err());
            assert_eq!(
                lines
                    .offset(encoding, &json!({"line":1,"character":2147483647}))
                    .unwrap(),
                7
            );
            assert_eq!(
                lines
                    .offset(encoding, &json!({"line":3,"character":2147483647}))
                    .unwrap(),
                13
            );
        }
    }
    #[test]
    fn line_and_column_start_at_one_and_count_characters() {
        let text = "é🙂\r\n字x\nlast";
        assert_eq!(line_column(text, 0), (1, 1));
        assert_eq!(line_column(text, 6), (1, 3));
        assert_eq!(line_column(text, 8), (2, 1));
        assert_eq!(line_column(text, 11), (2, 2));
        assert_eq!(line_column(text, 12), (2, 3));
        assert_eq!(line_column(text, 13), (3, 1));
        assert_eq!(offset_at(text, 2, 2).unwrap(), 11);
        assert_eq!(offset_at(text, 1, 3).unwrap(), 6);
        assert_eq!(offset_at(text, 3, 5).unwrap(), text.len() as u32);
        assert!(offset_at(text, 3, 6).is_err());
        assert!(offset_at(text, 4, 1).is_err());
        assert!(offset_at(text, 0, 1).is_err());
        for offset in [0, 2, 6, 11, 12, 13, 17] {
            let (line, column) = line_column(text, offset);
            assert_eq!(offset_at(text, line, column).unwrap(), offset);
        }
    }
    #[test]
    fn unicode_and_crlf_roundtrip() {
        let text = "é🙂\r\n字x\n";
        let lines = Lines::new(text);
        for encoding in [Encoding::Utf8, Encoding::Utf16, Encoding::Utf32] {
            for byte in [0, 2, 6, 8, 11, 12, 13] {
                assert_eq!(
                    lines
                        .offset(
                            encoding,
                            &encoding.position(text, Position::at(text, byte).unwrap())
                        )
                        .unwrap(),
                    byte
                );
            }
        }
        assert!(lines
            .offset(Encoding::Utf16, &json!({"line":0,"character":2}))
            .is_err());
        assert!(lines
            .offset(Encoding::Utf8, &json!({"line":0,"character":1}))
            .is_err());
        assert!(lines
            .offset(Encoding::Utf16, &json!({"line":12,"character":0}))
            .is_err());
    }
}
