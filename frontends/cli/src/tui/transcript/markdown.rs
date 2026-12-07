//! Raw Markdown and its cached presentation are separate. Each raw line keeps
//! one presentation identity; shell byte anchors address the rendered spans,
//! NOT `source` bytes. Only the open tail is reparsed during streaming.
mod code;
mod inline;

use crate::render::display_text;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

pub(super) use crate::tui::theme::{ACCENT, LINK, MUTED, PANEL, RED, TEXT};

pub(super) fn style(color: Color, no_color: bool) -> Style {
    if no_color {
        Style::default()
    } else {
        Style::default().fg(color)
    }
}
fn code_style(no_color: bool) -> Style {
    // Assistant examples flow with prose; tool evidence owns inset surfaces.
    style(TEXT, no_color)
}

#[derive(Clone, Copy, Default)]
struct Fence {
    marker: u8,
    count: usize,
    start: usize,
    language: code::Language,
    code: code::State,
}

pub(super) enum FenceLine {
    Plain,
    Open,
    Body(usize),
    Close,
}

// Keep the open line cheap to repaint. Newlines and completion parse the full
// source, and copy never uses this display limit.
const OPEN_LINE_BYTES: usize = 4096;

#[derive(Default)]
pub(super) struct Markdown {
    pub source: String,
    pub lines: Vec<Line<'static>>,
    starts: Vec<usize>,
    before: Vec<Fence>,
    settled: bool,
    end: Fence,
    pub parsed_lines: usize,
}
impl Markdown {
    pub fn replace(&mut self, source: String, reasoning: bool, no_color: bool, settled: bool) {
        if self.source == source && self.settled == settled && !self.lines.is_empty() {
            return;
        }
        self.source = source;
        self.settled = settled;
        self.lines.clear();
        self.starts.clear();
        self.before.clear();
        self.parse_from(0, Fence::default(), reasoning, no_color);
    }
    pub fn append(&mut self, delta: &str, reasoning: bool, no_color: bool) -> bool {
        if delta.is_empty() {
            return false;
        }
        let capped = !self.settled
            && self
                .starts
                .last()
                .is_some_and(|start| self.source.len() - start > OPEN_LINE_BYTES);
        self.source.push_str(delta);
        self.settled = false;
        if capped && !delta.contains('\n') {
            return false;
        }
        self.reparse_tail(reasoning, no_color);
        true
    }
    /// Completion settles only the last line. No history-wide token reparse.
    pub fn finish(&mut self, reasoning: bool, no_color: bool) {
        if self.settled {
            return;
        }
        self.settled = true;
        self.reparse_tail(reasoning, no_color);
    }
    pub fn restyle(&mut self, reasoning: bool, no_color: bool) {
        self.lines.clear();
        self.starts.clear();
        self.before.clear();
        self.parse_from(0, Fence::default(), reasoning, no_color);
    }
    fn reparse_tail(&mut self, reasoning: bool, no_color: bool) {
        let index = self.starts.len().saturating_sub(1);
        let start = self.starts.get(index).copied().unwrap_or(0);
        let fence = self.before.get(index).copied().unwrap_or_default();
        self.lines.truncate(index);
        self.starts.truncate(index);
        self.before.truncate(index);
        self.parse_from(start, fence, reasoning, no_color);
    }
    fn parse_from(&mut self, start: usize, mut fence: Fence, reasoning: bool, no_color: bool) {
        let mut offset = start;
        // split, not lines(): retain a stable identity for every trailing blank.
        for raw in self.source[start..].split('\n') {
            self.starts.push(offset);
            self.before.push(fence);
            let has_newline = offset + raw.len() < self.source.len();
            let display = if has_newline {
                raw.strip_suffix('\r').unwrap_or(raw)
            } else {
                raw
            };
            let complete = self.settled || has_newline;
            let capped = !complete && display.len() > OPEN_LINE_BYTES;
            let display = if capped {
                let mut end = OPEN_LINE_BYTES;
                while !display.is_char_boundary(end) {
                    end -= 1;
                }
                &display[..end]
            } else {
                display
            };
            let mut line = parse_line(
                display,
                &mut fence,
                self.starts.len() - 1,
                reasoning,
                no_color,
                complete,
            );
            if capped {
                line.spans.push(Span::styled("…", style(MUTED, no_color)));
            }
            self.lines.push(line);
            self.parsed_lines += 1;
            offset += raw.len() + 1;
        }
        self.end = fence;
    }
    pub fn open_fence(&self) -> bool {
        self.end.count != 0
    }
    pub fn has_fence(&self) -> bool {
        self.open_fence() || self.before.iter().any(|fence| fence.count != 0)
    }
    pub fn fence_line(&self, index: usize) -> FenceLine {
        let before = self.before[index];
        let after = self.before.get(index + 1).copied().unwrap_or(self.end);
        match (before.count, after.count) {
            (0, 0) => FenceLine::Plain,
            (0, _) => FenceLine::Open,
            (_, 0) => FenceLine::Close,
            _ => FenceLine::Body(index - before.start),
        }
    }
    pub fn fence_label(&self, index: usize) -> Option<&str> {
        let opening = self.source[self.starts[index]..]
            .lines()
            .next()?
            .trim_start();
        opening
            .trim_start_matches(['`', '~'])
            .split_whitespace()
            .next()
    }
    pub fn fenced_source(&self, index: usize) -> Option<&str> {
        if self.starts.get(index).is_none() || !matches!(self.fence_line(index), FenceLine::Open) {
            return None;
        }
        let closing = (index + 1..self.starts.len())
            .find(|&i| matches!(self.fence_line(i), FenceLine::Close))?;
        Some(&self.source[self.starts[index + 1]..self.starts[closing]])
    }
}
fn parse_line(
    raw: &str,
    fence: &mut Fence,
    index: usize,
    reasoning: bool,
    no_color: bool,
    complete: bool,
) -> Line<'static> {
    // Thinking reads like the answer's quiet aside: muted and italic, dim without color.
    let base = if reasoning {
        style(MUTED, no_color).add_modifier(if no_color {
            Modifier::ITALIC | Modifier::DIM
        } else {
            Modifier::ITALIC
        })
    } else {
        style(TEXT, no_color)
    };
    let trimmed = raw.trim_start_matches(' ');
    let indent = raw.len() - trimmed.len();
    let marker = trimmed.as_bytes().first().copied().unwrap_or(0);
    let count = trimmed.bytes().take_while(|b| *b == marker).count();
    if matches!(marker, b'`' | b'~') && count >= 3 && indent <= 3 {
        let info = &trimmed[count..];
        if fence.count == 0 && complete && (marker != b'`' || !info.contains('`')) {
            *fence = Fence {
                marker,
                count,
                start: index,
                language: code::Language::from_label(
                    info.split_whitespace().next().unwrap_or_default(),
                ),
                code: code::State::default(),
            };
            // Preserve the opening fence's line identity as quiet space. The
            // exact language/fence remains in source for inspection and copy.
            return Line::styled("", code_style(no_color));
        }
        if fence.marker == marker && count >= fence.count && info.trim().is_empty() && complete {
            *fence = Fence::default();
            // Quiet closing space, not a backtick fence. Keep its line identity.
            return Line::styled("", code_style(no_color));
        }
    }
    if fence.count > 0 {
        return if reasoning {
            Line::styled(display_text(raw), code_style(no_color))
        } else {
            code::line(raw, fence.language, &mut fence.code, no_color)
        };
    }
    let hashes = trimmed.bytes().take_while(|b| *b == b'#').count();
    if complete
        && indent <= 3
        && (1..=6).contains(&hashes)
        && (trimmed.len() == hashes || trimmed.as_bytes().get(hashes) == Some(&b' '))
    {
        let mut heading = trimmed[hashes..].trim();
        let end = heading.trim_end_matches('#');
        if end.ends_with(' ') {
            heading = end.trim_end();
        }
        let heading_style = style(ACCENT, no_color).add_modifier(Modifier::BOLD);
        return Line::from(inline::spans(heading, heading_style, no_color));
    }
    let mut spans = Vec::new();
    let mut content = raw;
    if trimmed.starts_with("- ") || trimmed.starts_with("* ") || trimmed.starts_with("+ ") {
        spans.push(Span::styled(
            format!("{}• ", &raw[..indent]),
            style(ACCENT, no_color),
        ));
        content = &trimmed[2..];
    } else if indent <= 3 && trimmed.starts_with("> ") {
        spans.push(Span::styled("│ ", style(MUTED, no_color)));
        content = &trimmed[2..];
    }
    spans.extend(inline::spans(content, base, no_color));
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn text(line: &Line<'_>) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }
    #[test]
    fn partial_tail_parses_only_changed_lines_and_keeps_source() {
        let mut md = Markdown::default();
        md.replace("# Heading\n- café `co".into(), false, false, false);
        let first = md.lines[0].clone();
        let count = md.parsed_lines;
        md.append(
            "de` [文](https://example.test)\n```rust\n\tlet x = 1;\r\n```\n",
            false,
            false,
        );
        assert_eq!(md.lines[0], first);
        assert_eq!(md.parsed_lines - count, 5);
        assert_eq!(
            md.source,
            "# Heading\n- café `code` [文](https://example.test)\n```rust\n\tlet x = 1;\r\n```\n"
        );
        assert_eq!(text(&md.lines[0]), "Heading");
        assert_eq!(text(&md.lines[1]), "• café code 文 (https://example.test)");
        assert_eq!(text(&md.lines[2]), "");
        assert_eq!(text(&md.lines[3]), " let x = 1;");
        assert_eq!(text(&md.lines[4]), "");
        assert_eq!(text(md.lines.last().unwrap()), "");
    }
    #[test]
    fn multilingual_long_reasoning_code_never_clips_or_invents_highlights() {
        let mut md = Markdown::default();
        let original = format!(
            "{}\n~~~unknown\n{}\n~~~",
            "中文 café 👩‍💻 e\u{301}".repeat(12_000),
            "αβγ\n".repeat(70_000)
        );
        md.replace(original.clone(), true, false, true);
        assert_eq!(md.source, original);
        assert!(md.lines.len() > 65_535);
        assert!(md.lines[0].width() > 24_000);
        assert_eq!(text(&md.lines[2]), "αβγ");
        assert_eq!(md.lines[2].style.fg, Some(TEXT));
        assert_eq!(md.lines[2].style.bg, None);
    }
    #[test]
    fn open_heading_and_fence_wait_for_line_boundary_or_completion() {
        let mut md = Markdown::default();
        md.replace("# Streaming".into(), false, false, false);
        assert_eq!(text(&md.lines[0]), "# Streaming");
        md.append("\n```ru", false, false);
        assert_eq!(text(&md.lines[0]), "Streaming");
        assert_eq!(text(&md.lines[1]), "```ru");
        let count = md.parsed_lines;
        md.append("st\n# plain code\n```", false, false);
        assert_eq!(text(&md.lines[1]), "");
        assert_eq!(text(&md.lines[2]), "# plain code");
        assert_eq!(text(&md.lines[3]), "```");
        assert_eq!(md.parsed_lines - count, 3);
        let first = md.lines[..3].to_vec();
        let count = md.parsed_lines;
        md.finish(false, false);
        assert_eq!(md.parsed_lines - count, 1);
        assert_eq!(&md.lines[..3], first.as_slice());
        assert_eq!(text(&md.lines[3]), "");
    }
    #[test]
    fn mismatched_fences_and_backticks_in_code_remain_literal() {
        let mut md = Markdown::default();
        md.replace(
            "````text\n```\n*literal* [x](y)\n~~~\n````".into(),
            false,
            false,
            true,
        );
        assert_eq!(text(&md.lines[0]), "");
        assert_eq!(text(&md.lines[1]), "```");
        assert_eq!(text(&md.lines[2]), "*literal* [x](y)");
        assert_eq!(text(&md.lines[3]), "~~~");
        assert_eq!(text(&md.lines[4]), "");
    }
    #[test]
    fn no_color_retains_semantic_rendering_without_surface_colors() {
        let mut md = Markdown::default();
        md.replace(
            "## Title\n**bold** and `code`\n```rust\nlet x = 1;\n```".into(),
            false,
            true,
            true,
        );
        assert_eq!(text(&md.lines[0]), "Title");
        assert_eq!(text(&md.lines[1]), "bold and code");
        for line in &md.lines {
            assert!(line.style.fg.is_none() && line.style.bg.is_none());
            assert!(line
                .spans
                .iter()
                .all(|s| s.style.fg.is_none() && s.style.bg.is_none()));
        }
    }
}
