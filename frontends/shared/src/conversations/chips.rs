//! Draft chips and their readable Markdown form. Only the draft contains pill tokens.

use std::{collections::HashMap, fmt::Write, ops::Range};

use pulldown_cmark::{Event, Parser, Tag, TagEnd};

pub const PASTE_LINES: usize = 12;

pub fn line_count(text: &str) -> usize {
    text.strip_suffix('\n').unwrap_or(text).split('\n').count()
}

pub fn is_large_paste(text: &str) -> bool {
    line_count(text) > PASTE_LINES || text.encode_utf16().count() > 2_000
}

pub type LineRange = (u32, u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChipKind {
    File {
        path: String,
        lines: Option<LineRange>,
    },
    Agent {
        name: String,
    },
    Paste {
        text: String,
    },
    Terminal {
        source: Option<String>,
        text: String,
        note: String,
    },
    Editor {
        path: String,
        lines: Option<LineRange>,
        text: String,
        note: String,
    },
    Browser {
        source: Option<String>,
        text: String,
        note: String,
    },
    Quote {
        text: String,
        note: String,
    },
}

fn excerpt(text: &str, limit: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(limit) {
        Some(_) => {
            let end = flat.char_indices().nth(limit - 1).unwrap().0;
            format!("{}…", flat[..end].trim_end())
        }
        None => flat,
    }
}

fn line_label(text: &str) -> String {
    match line_count(text) {
        1 => "1 line".into(),
        n => format!("{n} lines"),
    }
}

fn range_label(lines: LineRange) -> String {
    let (first, last) = lines;
    if first == last {
        format!("L{first}")
    } else {
        format!("L{first}–{last}")
    }
}

impl ChipKind {
    pub fn label(&self) -> String {
        match self {
            Self::File { path, lines } => match lines {
                Some(lines) => format!("{path} · {}", range_label(*lines)),
                None => path.clone(),
            },
            Self::Agent { name } => name.clone(),
            Self::Paste { text } => format!("Pasted · {}", line_label(text)),
            Self::Terminal { source, text, .. } => {
                format!(
                    "{} · {}",
                    source.as_deref().unwrap_or("Terminal"),
                    line_label(text)
                )
            }
            Self::Editor { path, lines, .. } => {
                let name = path.rsplit('/').next().unwrap_or_default();
                format!("{name} · {}", lines.map(range_label).unwrap_or_default())
            }
            Self::Browser { source, text, .. } => {
                format!(
                    "{} · “{}”",
                    source.as_deref().unwrap_or("Page"),
                    excerpt(text, 18)
                )
            }
            Self::Quote { text, .. } => format!("“{}”", excerpt(text, 24)),
        }
    }
}

/// Every token starts with a thin space and ends with one. A chip with an icon
/// also leads with an em space, which renderers paint the icon into; an agent is
/// its name only, so its pill is padded evenly.
const THIN: char = '\u{2009}';
const ICON_LEAD: &str = "\u{2003}\u{2009}";
const NAME_LEAD: &str = "\u{2009}";
const ID_BYTES: usize = 8 * '\u{fe00}'.len_utf8();

fn lead(kind: &ChipKind) -> &'static str {
    match kind {
        ChipKind::Agent { .. } => NAME_LEAD,
        _ => ICON_LEAD,
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chip {
    pub kind: ChipKind,
    id: u32,
    token: String,
}

impl Chip {
    /// The token also serves as the chip's identity within a draft: the hidden id
    /// keeps two chips with the same label apart, and every token for the same
    /// label has the same size.
    pub fn new(kind: ChipKind, existing: &[Self]) -> Self {
        let id = existing.last().map_or(0, |chip| chip.id + 1);
        // No thin space in the label, so it can never hold another chip's id.
        let label = kind.label().replace([THIN, ' '], "\u{a0}");
        let lead = lead(&kind);
        let mut token =
            String::with_capacity(lead.len() + ID_BYTES + label.len() + THIN.len_utf8());
        token.push_str(lead);
        // The fixed-width identity is invisible; the label supplies the pill's width.
        for shift in (0..8).rev() {
            token.push(char::from_u32(0xfe00 + ((id >> (shift * 4)) & 0xf)).unwrap());
        }
        token.push_str(&label);
        token.push(THIN);
        Self { kind, id, token }
    }

    pub fn token(&self) -> &str {
        &self.token
    }

    /// What the pill says, without the icon.
    pub fn label(&self) -> String {
        self.shown().replace('\u{a0}', " ")
    }

    /// The token's label part, with its no-break spaces.
    fn shown(&self) -> &str {
        let start = lead(&self.kind).len() + ID_BYTES;
        &self.token[start..self.token.len() - THIN.len_utf8()]
    }

    fn id(&self) -> &str {
        let lead = lead(&self.kind).len();
        &self.token[lead..lead + ID_BYTES]
    }
}

/// The surviving tokens in draft order, using UTF-8 byte ranges.
pub fn spans<'a>(draft: &str, chips: &'a [Chip]) -> Vec<(Range<usize>, &'a Chip)> {
    let mut tokens: HashMap<_, _> = chips.iter().map(|chip| (chip.id(), chip)).collect();
    let mut found = Vec::new();
    let mut end = 0;
    // Each token's id follows the thin space that ends its lead.
    for (thin, _) in draft.match_indices(THIN) {
        if tokens.is_empty() {
            break;
        }
        let id_start = thin + THIN.len_utf8();
        let Some(id) = draft.get(id_start..id_start + ID_BYTES) else {
            continue;
        };
        let Some(chip) = tokens.get(id).copied() else {
            continue;
        };
        let Some(start) = id_start.checked_sub(lead(&chip.kind).len()) else {
            continue;
        };
        if start < end {
            continue;
        }
        if draft
            .get(start..)
            .is_some_and(|rest| rest.starts_with(chip.token()))
        {
            end = start + chip.token().len();
            found.push((start..end, chip));
            tokens.remove(id);
        }
    }
    found
}

/// Replace a selection (in UTF-8 bytes) with a token and return the new caret.
pub fn insert_token(draft: &mut String, selection: Range<usize>, chip: &Chip) -> Option<usize> {
    if selection.start > selection.end {
        return None;
    }
    let before = draft.get(..selection.start)?;
    let after = draft.get(selection.end..)?;
    let lead = if before.ends_with(char::is_whitespace) || before.is_empty() {
        ""
    } else {
        " "
    };
    let tail = if after.starts_with(' ') { "" } else { " " };
    let replacement = format!("{lead}{}{tail}", chip.token());
    let caret = selection.start + replacement.len();
    draft.replace_range(selection, &replacement);
    Some(caret)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteDirection {
    Backward,
    Forward,
}

/// Delete the entire chip at the caret and return the new caret and removed chip.
/// As in the composer mock, the space just after a token is removed with it.
pub fn delete_token<'a>(
    draft: &mut String,
    chips: &'a [Chip],
    caret: usize,
    direction: DeleteDirection,
) -> Option<(usize, &'a Chip)> {
    let (mut range, chip) = spans(draft, chips)
        .into_iter()
        .find(|(range, _)| match direction {
            DeleteDirection::Backward => range.start < caret && caret <= range.end,
            DeleteDirection::Forward => range.contains(&caret),
        })?;
    if draft[range.end..].starts_with(' ') {
        range.end += 1;
    }
    let caret = range.start;
    draft.replace_range(range, "");
    Some((caret, chip))
}

fn longest_ticks(text: &str) -> usize {
    text.split(|ch| ch != '\u{60}')
        .map(str::len)
        .max()
        .unwrap_or_default()
}

fn code_span(text: &str) -> String {
    let ticks = "\u{60}".repeat(longest_ticks(text) + 1);
    // CommonMark removes one space from both ends of a padded code span.
    let pad = if text.starts_with(['\u{60}', ' ']) || text.ends_with(['\u{60}', ' ']) {
        if text.bytes().all(|byte| byte == b' ') {
            ""
        } else {
            " "
        }
    } else {
        ""
    };
    format!("{ticks}{pad}{text}{pad}{ticks}")
}

fn file_reference(path: &str, lines: Option<LineRange>) -> String {
    let path = code_span(path);
    match lines {
        Some((first, last)) if first != last => format!("[{path}#L{first}-{last}]"),
        Some((line, _)) => format!("[{path}#L{line}]"),
        None => format!("[{path}]"),
    }
}

const PASTED: &str = "Pasted";
const TERMINAL: &str = "Terminal";
const EDITOR: &str = "Editor";
const PAGE: &str = "Page";
const QUOTE: &str = "Quote";

fn quote_block(out: &mut String, heading: &str, source: Option<&str>, note: &str, text: &str) {
    let _ = write!(out, "> **{heading}**");
    if let Some(source) = source {
        let _ = write!(out, " · {source}");
    }
    if !note.is_empty() {
        let _ = write!(out, " — {note}");
    }
    for line in text.split('\n') {
        let _ = write!(out, "\n> {line}");
    }
}

/// Expand chip tokens into Markdown using only visible references and blocks.
/// Names, paths, sources and notes are single-line, like the corresponding controls.
pub fn expand(draft: &str, chips: &[Chip]) -> String {
    let mut out = String::with_capacity(draft.len());
    let mut from = 0;
    for (range, chip) in spans(draft, chips) {
        out.push_str(&draft[from..range.start]);
        from = range.end;
        match &chip.kind {
            ChipKind::File { path, lines } => out.push_str(&file_reference(path, *lines)),
            ChipKind::Agent { name } => {
                let _ = write!(out, "**{}**", code_span(&format!("@{name}")));
            }
            kind => {
                if range.start != 0 {
                    out.push_str("\n\n");
                }
                match kind {
                    ChipKind::Paste { text } => {
                        let fence = "\u{60}".repeat((longest_ticks(text) + 1).max(3));
                        quote_block(
                            &mut out,
                            PASTED,
                            None,
                            "",
                            &format!("{fence}\n{text}\n{fence}"),
                        );
                    }
                    ChipKind::Terminal { source, text, note } => {
                        quote_block(
                            &mut out,
                            TERMINAL,
                            source.as_deref().map(code_span).as_deref(),
                            note,
                            text,
                        );
                    }
                    ChipKind::Editor {
                        path,
                        lines,
                        text,
                        note,
                    } => {
                        quote_block(
                            &mut out,
                            EDITOR,
                            Some(&file_reference(path, *lines)),
                            note,
                            text,
                        );
                    }
                    ChipKind::Browser { source, text, note } => {
                        quote_block(
                            &mut out,
                            PAGE,
                            source.as_deref().map(code_span).as_deref(),
                            note,
                            text,
                        );
                    }
                    ChipKind::Quote { text, note } => {
                        quote_block(&mut out, QUOTE, None, note, text)
                    }
                    ChipKind::File { .. } | ChipKind::Agent { .. } => unreachable!(),
                }
                if range.end != draft.len() {
                    out.push_str("\n\n");
                }
            }
        }
    }
    out.push_str(&draft[from..]);
    out
}

fn take_file_suffix(rest: &str) -> Option<(Option<LineRange>, usize)> {
    let (suffix, _) = rest.split_once(']')?;
    let lines = if suffix.is_empty() {
        None
    } else {
        let suffix = suffix.strip_prefix("#L")?;
        let (first, last) = suffix.split_once('-').unwrap_or((suffix, suffix));
        let (first, last) = (first.parse().ok()?, last.parse().ok()?);
        (first <= last).then_some(())?;
        Some((first, last))
    };
    Some((lines, suffix.len() + 1))
}

fn take_note(rest: &str) -> Option<String> {
    if rest.is_empty() {
        Some(String::new())
    } else {
        Some(rest.strip_prefix(" — ")?.into())
    }
}

/// Separate the optional code-formatted source (a name or a file reference) and note.
fn take_source(rest: &str, file: bool) -> Option<(Option<String>, Option<LineRange>, String)> {
    let Some(rest) = rest.strip_prefix(" · ") else {
        return (!file).then(|| take_note(rest).map(|note| (None, None, note)))?;
    };
    let code = if file { rest.strip_prefix('[')? } else { rest };
    let (Event::Code(text), range) = Parser::new(code).into_offset_iter().nth(1)? else {
        return None;
    };
    if range.start != 0 {
        return None;
    }
    let rest = &code[range.end..];
    let (lines, end) = if file {
        take_file_suffix(rest)?
    } else {
        (None, 0)
    };
    Some((Some(text.into_string()), lines, take_note(&rest[end..])?))
}

fn parse_block(block: &str) -> Option<(usize, ChipKind)> {
    let (heading, body) = block.strip_prefix("> **")?.split_once('\n')?;
    let (heading, rest) = heading.split_once("**")?;
    let mut end = block.len() - body.len();
    let mut text = String::new();
    for (index, line) in body.split('\n').enumerate() {
        let Some(line_body) = line.strip_prefix('>') else {
            break;
        };
        if index != 0 {
            text.push('\n');
            end += 1;
        }
        text.push_str(line_body.strip_prefix(' ').unwrap_or(line_body));
        end += line.len();
    }
    if end == block.len() - body.len() {
        return None;
    }
    let kind = match heading {
        QUOTE => ChipKind::Quote {
            text,
            note: take_note(rest)?,
        },
        PASTED if rest.is_empty() => {
            let (fence, text) = text.split_once('\n')?;
            if fence.len() < 3 || !fence.bytes().all(|byte| byte == 0x60) {
                return None;
            }
            let text = text.strip_suffix(fence)?.strip_suffix('\n')?.into();
            ChipKind::Paste { text }
        }
        TERMINAL | PAGE | EDITOR => {
            let (source, lines, note) = take_source(rest, heading == EDITOR)?;
            match heading {
                TERMINAL => ChipKind::Terminal { source, text, note },
                PAGE => ChipKind::Browser { source, text, note },
                _ => ChipKind::Editor {
                    path: source?,
                    lines,
                    text,
                    note,
                },
            }
        }
        _ => return None,
    };
    Some((end, kind))
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ChipDraft {
    pub text: String,
    pub chips: Vec<Chip>,
}

/// Restore inline tokens from Markdown. Literal Markdown in the same reference
/// or labeled block form is indistinguishable from a chip and is read as one.
pub fn parse(markdown: &str) -> ChipDraft {
    parse_chips(markdown, |_| {})
}

/// The byte ranges in the rebuilt draft, in the same order as its chips.
pub fn parse_with_spans(markdown: &str) -> (ChipDraft, Vec<Range<usize>>) {
    let mut spans = Vec::new();
    let draft = parse_chips(markdown, |range| spans.push(range));
    (draft, spans)
}

fn parse_chips(markdown: &str, mut emit: impl FnMut(Range<usize>)) -> ChipDraft {
    let mut draft = ChipDraft::default();
    let mut from = 0;
    let mut quote_depth = 0;
    for (event, range) in Parser::new(markdown).into_offset_iter() {
        let candidate = match event {
            Event::Start(Tag::BlockQuote(_)) => {
                quote_depth += 1;
                if quote_depth != 1 || range.start < from {
                    continue;
                }
                parse_block(&markdown[range.clone()]).map(|(len, kind)| {
                    let start = range.start;
                    let end = start + len;
                    let before = markdown[from..start].ends_with("\n\n");
                    let after = markdown[end..].starts_with("\n\n");
                    (
                        start - if before { 2 } else { 0 }..end + if after { 2 } else { 0 },
                        kind,
                    )
                })
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                quote_depth -= 1;
                None
            }
            Event::Code(text) if quote_depth == 0 && range.start >= from => {
                let before = &markdown[from..range.start];
                let after = &markdown[range.end..];
                if before.ends_with('[') {
                    take_file_suffix(after).map(|(lines, len)| {
                        (
                            range.start - 1..range.end + len,
                            ChipKind::File {
                                path: text.into_string(),
                                lines,
                            },
                        )
                    })
                } else if before.ends_with("**") && after.starts_with("**") {
                    text.strip_prefix('@')
                        .filter(|name| !name.is_empty())
                        .map(|name| {
                            (
                                range.start - 2..range.end + 2,
                                ChipKind::Agent { name: name.into() },
                            )
                        })
                } else {
                    None
                }
            }
            _ => None,
        };
        if let Some((range, kind)) = candidate {
            let chip = Chip::new(kind, &draft.chips);
            draft.text.push_str(&markdown[from..range.start]);
            let start = draft.text.len();
            draft.text.push_str(chip.token());
            emit(start..draft.text.len());
            draft.chips.push(chip);
            from = range.end;
        }
    }
    draft.text.push_str(&markdown[from..]);
    draft
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chip_labels_cannot_contain_another_chips_display_token() {
        let short = Chip::new(
            ChipKind::Agent {
                name: "worker".into(),
            },
            &[],
        );
        let long_path = format!("before{}after", short.token());
        let long = Chip::new(
            ChipKind::File {
                path: long_path.clone(),
                lines: None,
            },
            std::slice::from_ref(&short),
        );
        let draft = format!("{} {}", long.token(), short.token());
        let chips = [short, long];
        assert_eq!(
            expand(&draft, &chips),
            format!("[{}] **{}**", code_span(&long_path), code_span("@worker"))
        );
    }

    #[test]
    fn selected_context_labels_identify_the_source() {
        let quote = ChipKind::Quote {
            text: "Keep this".into(),
            note: String::new(),
        };
        let editor = ChipKind::Editor {
            path: "src/main.rs".into(),
            lines: Some((2, 4)),
            text: "abc".into(),
            note: String::new(),
        };
        let terminal = ChipKind::Terminal {
            source: None,
            text: "one\ntwo\nthree".into(),
            note: String::new(),
        };
        let page = ChipKind::Browser {
            source: None,
            text: "A long sentence from the page".into(),
            note: String::new(),
        };
        assert_eq!(quote.label(), "“Keep this”");
        assert_eq!(page.label(), "Page · “A long sentence f…”");
        assert_eq!(editor.label(), "main.rs · L2–4");
        assert_eq!(terminal.label(), "Terminal · 3 lines");
    }

    #[test]
    fn large_pastes_get_distinct_tokens_and_delete_whole() {
        assert!(!is_large_paste(&"a\n".repeat(12)));
        assert!(is_large_paste(&"a\n".repeat(13)));
        assert!(!is_large_paste(&"a".repeat(2000)));
        assert!(is_large_paste(&"a".repeat(2001)));

        let paste = ChipKind::Paste {
            text: "a\nb\n".into(),
        };
        let first = Chip::new(paste.clone(), &[]);
        let second = Chip::new(paste, std::slice::from_ref(&first));
        assert_eq!(first.label(), "Pasted · 2 lines");
        assert_eq!(second.label(), "Pasted · 2 lines");
        assert_ne!(first.token(), second.token());

        let mut draft = "See @p now".to_owned();
        let end = insert_token(&mut draft, 4..6, &second).unwrap();
        for (caret, direction) in [
            (end, DeleteDirection::Backward),
            (4, DeleteDirection::Forward),
        ] {
            let mut edited = draft.clone();
            assert_eq!(
                delete_token(&mut edited, std::slice::from_ref(&second), caret, direction),
                Some((4, &second))
            );
            assert_eq!(edited, "See now");
        }
    }

    #[test]
    fn repeated_references_have_distinct_fixed_size_tokens() {
        let markdown = "[`same`] ".repeat(4096);
        let draft = parse(&markdown);
        assert_eq!(draft.chips.len(), 4096);
        let size = draft.chips[0].token().len();
        assert!(draft.chips.iter().all(|chip| chip.token().len() == size));
        assert_eq!(expand(&draft.text, &draft.chips), markdown);
    }

    #[test]
    fn markdown_restores_all_chip_kinds_and_preserves_plain_text() {
        let kinds = [
            ChipKind::File {
                path: "@src/lib#L7.rs".into(),
                lines: Some((2, 4)),
            },
            ChipKind::Agent {
                name: "Grace Hopper".into(),
            },
            ChipKind::Paste {
                text: "code\n```rust\n> code\n```\n".into(),
            },
            ChipKind::Terminal {
                source: Some("Terminal 1 — shell".into()),
                text: "$ ls\nresult\n".into(),
                note: "Look here".into(),
            },
            ChipKind::Editor {
                path: "src/main.rs".into(),
                lines: Some((5, 5)),
                text: "  fn main() {}".into(),
                note: "".into(),
            },
            ChipKind::Browser {
                source: None,
                text: "Selected paragraph.".into(),
                note: "".into(),
            },
            ChipKind::Quote {
                text: "One line\n\nAnother line".into(),
                note: "Why?".into(),
            },
        ];
        let mut draft = ChipDraft {
            text: "Hi ☕, see".into(),
            chips: Vec::new(),
        };
        for kind in kinds {
            let chip = Chip::new(kind, &draft.chips);
            let markdown = expand(chip.token(), std::slice::from_ref(&chip));
            let parsed = parse(&markdown);
            assert_eq!(parsed.chips.len(), 1, "{markdown}");
            assert_eq!(parsed.chips[0].kind, chip.kind, "{markdown}");
            assert_eq!(expand(&parsed.text, &parsed.chips), markdown);
            let caret = draft.text.len();
            insert_token(&mut draft.text, caret..caret, &chip).unwrap();
            draft.chips.push(chip);
        }
        draft.text.push_str("please.\n\nKeep this spacing.  ");
        let markdown = expand(&draft.text, &draft.chips);
        assert!(markdown.contains("@Grace Hopper"));
        assert!(markdown.ends_with("please.\n\nKeep this spacing.  "));
        assert_eq!(parse(&markdown), draft, "{markdown}");

        let phone = "What about this?\n\n> **Quote** — Why?\n> One line\n> \n> Another line";
        assert_eq!(parse(phone).chips[0].kind, draft.chips[6].kind);

        let plain = "Hello @Grace Hopper, mail a@b.net.\n\n> Ordinary quote\n\n```md\n> **Quote**\n> Not a chip.\n```\n";
        let parsed = parse(plain);
        assert!(parsed.chips.is_empty());
        assert_eq!(expand(&parsed.text, &parsed.chips), plain);
    }
}
