//! Conservative line-local inline Markdown. Unmatched syntax remains literal;
//! no link activation, HTML execution or made-up code highlighting.
use super::{display_text, style, LINK, MUTED, PANEL};
use ratatui::{
    style::{Modifier, Style},
    text::Span,
};

pub(super) fn spans(raw: &str, base: Style, no_color: bool) -> Vec<Span<'static>> {
    let mut spans = Vec::new();
    parse(raw, base, no_color, 0, &mut spans);
    if spans.is_empty() {
        spans.push(Span::styled("", base));
    }
    spans
}
fn literal(out: &mut Vec<Span<'static>>, raw: &str, base: Style) {
    if !raw.is_empty() {
        out.push(Span::styled(display_text(raw), base));
    }
}
fn parse(raw: &str, base: Style, no_color: bool, depth: usize, out: &mut Vec<Span<'static>>) {
    if depth >= 8 {
        literal(out, raw, base);
        return;
    }
    let mut at = 0;
    let mut plain = 0;
    // Once no valid closer exists for a run size, later openers of the same
    // size cannot match either. Avoid repeated whole-tail scans on literal text.
    let mut unmatched_emphasis = [false; 6];
    while at < raw.len() {
        let tail = &raw[at..];
        let marker = tail.as_bytes()[0];
        if marker == b'\\' && tail.as_bytes().get(1).is_some_and(u8::is_ascii_punctuation) {
            literal(out, &raw[plain..at], base);
            literal(out, &tail[1..2], base);
            at += 2;
            plain = at;
            continue;
        }
        if marker == b'`' {
            let ticks = tail.bytes().take_while(|b| *b == b'`').count();
            if let Some(end) = closing_run(raw, at + ticks, b'`', ticks) {
                literal(out, &raw[plain..at], base);
                let code = &raw[at + ticks..end];
                let code =
                    if code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty() {
                        &code[1..code.len() - 1]
                    } else {
                        code
                    };
                let code_style = if no_color {
                    Style::default()
                } else {
                    style(LINK, false).bg(PANEL)
                };
                literal(out, code, code_style);
                at = end + ticks;
                plain = at;
                continue;
            }
            // An unfinished code span cannot swallow its punctuation or turn
            // the remaining code-like text into emphasis/links while streaming.
            break;
        }
        let image = tail.starts_with("![");
        if marker == b'[' || image {
            let label_at = at + usize::from(image) + 1;
            if let Some((label_end, destination_end)) = link(raw, label_at) {
                literal(out, &raw[plain..at], base);
                if image {
                    literal(out, "Image: ", base);
                }
                let link_style = base
                    .patch(style(LINK, no_color))
                    .add_modifier(Modifier::UNDERLINED);
                parse(
                    &raw[label_at..label_end],
                    link_style,
                    no_color,
                    depth + 1,
                    out,
                );
                literal(out, " (", style(MUTED, no_color));
                literal(
                    out,
                    &raw[label_end + 2..destination_end],
                    style(MUTED, no_color),
                );
                literal(out, ")", style(MUTED, no_color));
                at = destination_end + 1;
                plain = at;
                continue;
            }
        }
        if matches!(marker, b'*' | b'_') {
            let count = tail.bytes().take_while(|b| *b == marker).count();
            let before = raw[..at].chars().next_back();
            let after = tail[count..].chars().next();
            let slot = usize::from(marker == b'_') * 3 + count.min(3) - 1;
            let may_open = count <= 3
                && !unmatched_emphasis[slot]
                && after.is_some_and(|c| !c.is_whitespace())
                && (marker != b'_' || before.is_none_or(|c| !c.is_alphanumeric()));
            if may_open {
                if let Some(end) = closing_emphasis(raw, at + count, marker, count) {
                    literal(out, &raw[plain..at], base);
                    let modifier = match count {
                        1 => Modifier::ITALIC,
                        2 => Modifier::BOLD,
                        _ => Modifier::BOLD | Modifier::ITALIC,
                    };
                    parse(
                        &raw[at + count..end],
                        base.add_modifier(modifier),
                        no_color,
                        depth + 1,
                        out,
                    );
                    at = end + count;
                    plain = at;
                    continue;
                }
                unmatched_emphasis[slot] = true;
            }
            at += count;
            continue;
        }
        at += tail.chars().next().unwrap().len_utf8();
    }
    literal(out, &raw[plain..], base);
}
fn closing_run(raw: &str, mut at: usize, marker: u8, count: usize) -> Option<usize> {
    while at < raw.len() {
        let relative = raw.as_bytes()[at..].iter().position(|b| *b == marker)?;
        at += relative;
        let run = raw.as_bytes()[at..]
            .iter()
            .take_while(|b| **b == marker)
            .count();
        if run == count {
            return Some(at);
        }
        at += run;
    }
    None
}
fn closing_emphasis(raw: &str, mut at: usize, marker: u8, count: usize) -> Option<usize> {
    let start = at;
    while at < raw.len() {
        let byte = raw.as_bytes()[at];
        if byte == b'\\'
            && raw
                .as_bytes()
                .get(at + 1)
                .is_some_and(u8::is_ascii_punctuation)
        {
            at += 2;
            continue;
        }
        if byte == b'`' {
            let ticks = raw.as_bytes()[at..]
                .iter()
                .take_while(|b| **b == b'`')
                .count();
            let end = closing_run(raw, at + ticks, b'`', ticks)?;
            at = end + ticks;
            continue;
        }
        if byte == marker {
            let run = raw.as_bytes()[at..]
                .iter()
                .take_while(|b| **b == marker)
                .count();
            let before = raw[..at].chars().next_back();
            let after = raw[at + run..].chars().next();
            if at > start
                && run == count
                && before.is_some_and(|c| !c.is_whitespace())
                && (marker != b'_' || after.is_none_or(|c| !c.is_alphanumeric()))
            {
                return Some(at);
            }
            at += run;
            continue;
        }
        at += raw[at..].chars().next().unwrap().len_utf8();
    }
    None
}
fn link(raw: &str, label_at: usize) -> Option<(usize, usize)> {
    let mut nesting = 0usize;
    let mut escaped = false;
    let mut label_end = None;
    for (index, c) in raw[label_at..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '[' => {
                nesting += 1;
                if nesting > 8 {
                    return None;
                }
            }
            ']' if nesting == 0 => {
                label_end = Some(label_at + index);
                break;
            }
            ']' => nesting -= 1,
            _ => {}
        }
    }
    let label_end = label_end?;
    if !raw[label_end..].starts_with("](") {
        return None;
    }
    nesting = 0;
    escaped = false;
    for (index, c) in raw[label_end + 2..].char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match c {
            '\\' => escaped = true,
            '(' => {
                nesting += 1;
                if nesting > 8 {
                    return None;
                }
            }
            ')' if nesting == 0 => return Some((label_end, label_end + 2 + index)),
            ')' => nesting -= 1,
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn text(spans: &[Span<'_>]) -> String {
        spans.iter().map(|s| s.content.as_ref()).collect()
    }
    #[test]
    fn complete_spans_render_semantics_not_delimiters() {
        let rendered = spans(
            "**Strong** *café* __bold__ _文_ ***both*** `x_y` [docs](https://example.test/a_(b))",
            Style::default(),
            false,
        );
        assert_eq!(
            text(&rendered),
            "Strong café bold 文 both x_y docs (https://example.test/a_(b))"
        );
        assert!(rendered
            .iter()
            .any(|s| s.content == "Strong" && s.style.add_modifier.contains(Modifier::BOLD)));
        assert!(rendered
            .iter()
            .any(|s| s.content == "café" && s.style.add_modifier.contains(Modifier::ITALIC)));
        assert!(rendered
            .iter()
            .any(|s| s.content == "x_y" && s.style.bg == Some(PANEL)));
        assert!(rendered
            .iter()
            .any(|s| s.content == "docs" && s.style.add_modifier.contains(Modifier::UNDERLINED)));
    }
    #[test]
    fn incomplete_constructs_and_intraword_underscores_stay_readable() {
        for raw in [
            "*partial",
            "**partial*",
            "`partial *code*",
            "[docs](partial",
            "[not a link]",
            "snake_case_path",
            "** **",
        ] {
            assert_eq!(text(&spans(raw, Style::default(), false)), raw);
        }
    }
    #[test]
    fn escapes_nested_emphasis_images_and_exact_code_runs() {
        assert_eq!(
            text(&spans(
                r"\*literal\* **bold _inner_** `` `code` `` ![alt](file.png)",
                Style::default(),
                false
            )),
            "*literal* bold inner `code` Image: alt (file.png)"
        );
        assert_eq!(
            text(&spans("``not ` closed", Style::default(), false)),
            "``not ` closed"
        );
        assert_eq!(
            text(&spans(
                "**bold `**literal**` end**",
                Style::default(),
                false
            )),
            "bold **literal** end"
        );
    }
}
