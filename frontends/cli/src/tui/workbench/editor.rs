//! Ratatui input/display adapter for the one shared retained Buffer engine.
//! Language parsing stays in the authorized backend; bytes never mean cells.
mod external;
mod language;
mod modal;
use crate::tui::theme;
use crossterm::event::{Event, KeyCode, KeyModifiers};
pub(super) use external::{handoff, HandoffError};
use kanto_client::{connection::ClientError, projects::language::LanguageConnection};
use kanto_contracts::projects::language::*;
pub(super) use kanto_frontend_shared::editor::{incremental_edit, language_id};
use kanto_frontend_shared::editor::{Buffer, BufferError, Motion, Selection};
pub(super) use language::{draw_language, execute, LanguageReply, LanguageRequest, LanguageState};
pub(super) use modal::{Action, Modal};
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) fn handle_input(event: &Event, buffer: &mut Buffer) -> Result<(), BufferError> {
    let revision = buffer.revision();
    match event {
        Event::Paste(text) => buffer.insert(revision, text),
        Event::Key(key) => {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            let shift = key.modifiers.contains(KeyModifiers::SHIFT);
            let motion = match key.code {
                KeyCode::Left => Some(Motion::Left),
                KeyCode::Right => Some(Motion::Right),
                KeyCode::Up => Some(Motion::Up),
                KeyCode::Down => Some(Motion::Down),
                KeyCode::Home => Some(Motion::Home),
                KeyCode::End => Some(Motion::End),
                KeyCode::PageUp => Some(Motion::PageUp),
                KeyCode::PageDown => Some(Motion::PageDown),
                _ => None,
            };
            if let Some(motion) = motion {
                // Ctrl+Alt+Up/Down adds a cursor using the engine's scalar column
                // coordinate; engine validation rejects overlaps atomically.
                if ctrl
                    && key.modifiers.contains(KeyModifiers::ALT)
                    && matches!(key.code, KeyCode::Up | KeyCode::Down)
                {
                    let mut selections = buffer.selections().to_vec();
                    let (line, column) =
                        buffer.position(selections.last().expect("primary caret").head);
                    let line = if key.code == KeyCode::Up {
                        line.saturating_sub(1)
                    } else {
                        (line + 1).min(buffer.line_count() - 1)
                    };
                    let byte = buffer.byte_at(line, column);
                    let range = buffer.line_range(line);
                    let text = buffer.slice(range.clone());
                    let byte = if byte == range.end {
                        byte
                    } else {
                        text.grapheme_indices(true)
                            .take_while(|(offset, _)| range.start + offset <= byte)
                            .last()
                            .map(|(offset, _)| range.start + offset)
                            .unwrap_or(range.start)
                    };
                    let new = Selection::caret(byte);
                    if !selections.contains(&new) {
                        selections.push(new);
                    }
                    return buffer.select(selections);
                }
                return buffer.move_selection(motion, shift);
            }
            match key.code {
                KeyCode::Char('z' | 'Z') if ctrl && shift => {
                    buffer.redo(revision)?;
                    Ok(())
                }
                KeyCode::Char('z') if ctrl => {
                    buffer.undo(revision)?;
                    Ok(())
                }
                KeyCode::Char('y') if ctrl => {
                    buffer.redo(revision)?;
                    Ok(())
                }
                KeyCode::Char('a') if ctrl => buffer.select(vec![Selection {
                    anchor: 0,
                    head: buffer.len(),
                }]),
                KeyCode::Backspace => buffer.delete(revision, true),
                KeyCode::Delete => buffer.delete(revision, false),
                KeyCode::Enter => buffer.insert(revision, modal::newline(buffer)),
                KeyCode::Tab if !ctrl => buffer.insert(revision, "\t"),
                KeyCode::Esc => buffer.select(vec![Selection::caret(buffer.selections()[0].head)]),
                KeyCode::Char(c)
                    if !ctrl && !key.modifiers.contains(KeyModifiers::ALT) && !c.is_control() =>
                {
                    buffer.insert(revision, &c.to_string())
                }
                _ => Ok(()),
            }
        }
        _ => Ok(()),
    }
}
#[derive(Default)]
pub(super) struct SearchForm {
    needle: String,
    replacement: String,
    replace_focus: bool,
    no_match: bool,
}
impl SearchForm {
    pub fn no_match(&self) -> bool {
        self.no_match
    }

    pub fn handle(&mut self, event: &Event, buffer: &mut Buffer) -> Result<(), BufferError> {
        self.no_match = false;
        match event {
            Event::Key(key) if matches!(key.code, KeyCode::Tab | KeyCode::BackTab) => {
                self.replace_focus = !self.replace_focus
            }
            Event::Key(key)
                if key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                buffer.replace_all(buffer.revision(), &self.needle, &self.replacement)?;
            }
            Event::Key(key) if key.code == KeyCode::Enter => {
                self.no_match = !buffer.find_next(&self.needle)?;
            }
            Event::Key(key)
                if key.code == KeyCode::Char('a')
                    && key.modifiers.contains(KeyModifiers::CONTROL) =>
            {
                let hits = buffer.find(&self.needle, 128);
                if !hits.is_empty() {
                    buffer.select(
                        hits.into_iter()
                            .map(|r| Selection {
                                anchor: r.start,
                                head: r.end,
                            })
                            .collect(),
                    )?;
                }
            }
            _ => super::files::edit_field(
                if self.replace_focus {
                    &mut self.replacement
                } else {
                    &mut self.needle
                },
                event,
                1024,
            ),
        }
        Ok(())
    }
}
pub(super) fn search_height(height: u16) -> u16 {
    height.saturating_sub(1).min(3).max(u16::from(height > 0))
}

pub(super) fn draw_search(
    frame: &mut Frame<'_>,
    area: Rect,
    form: &SearchForm,
    no_color: bool,
    focused: bool,
) {
    if area.is_empty() {
        return;
    }
    let paint = theme::style(no_color, theme::TEXT, theme::INPUT);
    let mut y = area.y;
    for (replace, label, input) in [
        (false, "Find: ", form.needle.as_str()),
        (true, "Replace: ", form.replacement.as_str()),
    ] {
        let active = replace == form.replace_focus;
        if !active && area.height == 1 {
            continue;
        }
        let prefix = if usize::from(area.width) > label.width() {
            label
        } else {
            ""
        };
        let width = usize::from(area.width) - prefix.width();
        let (field, caret) = crate::tui::widgets::field_view(input, input.len(), width);
        frame.render_widget(
            Paragraph::new(format!("{prefix}{field}")).style(paint),
            Rect::new(area.x, y, area.width, 1),
        );
        if active && focused {
            frame.set_cursor_position((area.x + (prefix.width() + caret) as u16, y));
        }
        y += 1;
    }
    if y < area.bottom() {
        let hints = if form.no_match {
            Line::raw("No matches")
        } else {
            crate::tui::widgets::hint_footer(
                &[
                    ("Enter next", 0),
                    ("Tab field", 1),
                    ("Ctrl+Enter replace all", 2),
                    ("Ctrl+A multicursor", 3),
                    ("Esc Back", 1),
                ],
                area.width,
                no_color,
            )
        };
        frame.render_widget(
            Paragraph::new(hints).style(paint),
            Rect::new(area.x, y, area.width, 1),
        );
    } else if form.no_match && area.height == 2 {
        frame.render_widget(
            Paragraph::new("No matches").style(paint),
            Rect::new(
                area.x,
                area.y + u16::from(!form.replace_focus),
                area.width,
                1,
            ),
        );
    }
}

fn visible_range(buffer: &Buffer, head: usize) -> ByteRange {
    let mut start = buffer
        .line_range(buffer.view.top_line.min(buffer.line_count() - 1))
        .start;
    if head > start + 60 * 1024 {
        start = head.saturating_sub(32 * 1024);
        while !buffer.boundary(start) {
            start += 1;
        }
    }
    let last = (buffer.view.top_line + buffer.view.visible_lines)
        .min(buffer.line_count())
        .saturating_sub(1);
    let mut end = buffer.line_range(last).end.min(start + 64 * 1024);
    while !buffer.boundary(end) {
        end -= 1;
    }
    ByteRange {
        start: start as u32,
        end: end as u32,
    }
}

pub(super) struct Glyph {
    pub bytes: Range<usize>,
    pub column: usize,
    pub width: usize,
    pub text: String,
}
fn line_width(text: &str, start: usize) -> usize {
    text.graphemes(true).fold(start, |column, grapheme| {
        column
            + if grapheme == "\t" {
                4 - column % 4
            } else if grapheme.chars().any(char::is_control) {
                // The display replaces control characters with single-cell glyphs.
                grapheme.chars().count()
            } else {
                grapheme.width().max(1)
            }
    })
}
fn glyphs(text: &str, start: usize) -> impl Iterator<Item = Glyph> + '_ {
    let mut column = 0;
    text.grapheme_indices(true).map(move |(byte, grapheme)| {
        let value = if grapheme == "\t" {
            " ".repeat(4 - column % 4)
        } else {
            crate::render::display_text(grapheme)
        };
        let width = UnicodeWidthStr::width(value.as_str()).max(1);
        let text = if UnicodeWidthStr::width(value.as_str()) == 0 {
            format!("◌{value}")
        } else {
            value
        };
        let glyph = Glyph {
            bytes: start + byte..start + byte + grapheme.len(),
            column,
            width,
            text,
        };
        column += width;
        glyph
    })
}
pub(super) fn byte_at_cell(buffer: &Buffer, line: usize, column: usize) -> usize {
    let range = buffer.line_range(line);
    let text = buffer.slice(range.clone());
    let byte = glyphs(&text, range.start)
        .find(|g| column < g.column + g.width)
        .map(|g| g.bytes.start)
        .unwrap_or(range.end);
    byte
}
fn cell_at_byte(buffer: &Buffer, line: usize, byte: usize) -> usize {
    let range = buffer.line_range(line);
    let text = buffer.slice(range.clone());
    let mut end = 0;
    for glyph in glyphs(&text, range.start) {
        if byte < glyph.bytes.end {
            return glyph.column;
        }
        end = glyph.column + glyph.width;
    }
    end
}
fn syntax_style(capture: &str) -> Style {
    let color = if capture.starts_with("comment") {
        theme::SYNTAX_COMMENT
    } else if capture.starts_with("string") {
        theme::SYNTAX_STRING
    } else if capture.starts_with("keyword") {
        theme::SYNTAX_KEYWORD
    } else if capture.starts_with("number") || capture.starts_with("constant") {
        theme::SYNTAX_NUMBER
    } else if capture.starts_with("function") {
        theme::SYNTAX_FUNCTION
    } else if capture.starts_with("type") {
        theme::SYNTAX_TYPE
    } else {
        theme::TEXT
    };
    Style::default().fg(color)
}
pub(super) fn visible_row(
    buffer: &Buffer,
    line: usize,
    left: usize,
    width: usize,
    syntax: &[SyntaxSpan],
    no_color: bool,
) -> Line<'static> {
    let range = buffer.line_range(line);
    let text = buffer.slice(range.clone());
    let mut spans = vec![];
    let mut syntax = syntax.iter().peekable();
    for glyph in glyphs(&text, range.start) {
        if glyph.column >= left + width {
            break;
        }
        if glyph.column + glyph.width <= left {
            continue;
        }
        let selected = buffer
            .selections()
            .iter()
            .any(|s| s.range().start < glyph.bytes.end && s.range().end > glyph.bytes.start);
        let mut style = if no_color {
            Style::default()
        } else {
            while syntax
                .peek()
                .is_some_and(|s| s.range.end as usize <= glyph.bytes.start)
            {
                syntax.next();
            }
            syntax
                .peek()
                .filter(|s| (s.range.start as usize) < glyph.bytes.end)
                .map(|s| syntax_style(&s.capture))
                .unwrap_or_default()
        };
        if selected {
            style = if no_color {
                style.add_modifier(Modifier::REVERSED)
            } else {
                style.fg(theme::GROUND).bg(theme::ACCENT)
            };
        }
        // Partially clipped wide glyphs are spaces, never half a cell or guessed byte.
        let output = if glyph.column < left || glyph.column + glyph.width > left + width {
            " ".repeat((glyph.column + glyph.width).min(left + width) - glyph.column.max(left))
        } else {
            glyph.text
        };
        spans.push(Span::styled(output, style));
    }
    let end_cell = cell_at_byte(buffer, line, range.end);
    if end_cell >= left
        && end_cell < left + width
        && buffer
            .selections()
            .iter()
            .any(|s| s.range().start <= range.end && s.range().end > range.end)
    {
        spans.push(Span::styled(
            " ",
            if no_color {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                theme::style(false, theme::GROUND, theme::ACCENT)
            },
        ));
    }
    Line::from(spans)
}
pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    buffer: &Buffer,
    language: &LanguageState,
    modal: &Modal,
    no_color: bool,
    focused: bool,
) {
    if area.is_empty() {
        return;
    }
    let gutter = (buffer.line_count().to_string().len() as u16 + 2).min(area.width);
    let width = usize::from(area.width.saturating_sub(gutter));
    let primary = modal.caret(buffer);
    let (caret_line, _) = buffer.position(primary);
    let caret_cell = cell_at_byte(buffer, caret_line, primary);
    // Horizontal viewport uses display cells; Buffer's scalar left_column is
    // deliberately not reused as a terminal cell coordinate.
    let left = caret_cell.saturating_sub(width.saturating_sub(1));
    for row in 0..usize::from(area.height) {
        let line = buffer.view.top_line + row;
        if line >= buffer.line_count() {
            break;
        }
        let y = area.y + row as u16;
        frame.render_widget(
            Line::from(vec![
                Span::styled(
                    format!(
                        "{:>digits$} ",
                        line + 1,
                        digits = usize::from(gutter.saturating_sub(2))
                    ),
                    theme::style(
                        no_color,
                        if line == caret_line {
                            theme::TEXT
                        } else {
                            theme::MUTED
                        },
                        theme::PANEL,
                    ),
                ),
                Span::styled("│", theme::style(no_color, theme::LINE, theme::PANEL)),
            ]),
            Rect::new(area.x, y, gutter, 1),
        );
        let syntax = if no_color {
            &[]
        } else {
            language.highlights(buffer, buffer.line_range(line).start)
        };
        frame.render_widget(
            Paragraph::new(visible_row(buffer, line, left, width, syntax, no_color)).style(
                theme::style(
                    no_color,
                    theme::TEXT,
                    if focused && line == caret_line {
                        theme::RAISED
                    } else {
                        theme::PANEL
                    },
                ),
            ),
            Rect::new(area.x + gutter, y, area.width.saturating_sub(gutter), 1),
        );
    }
    // Additional cursors remain visible and editable, not merely stored.
    for selection in buffer.selections().iter().skip(1) {
        let (line, _) = buffer.position(selection.head);
        let column = cell_at_byte(buffer, line, selection.head);
        if line >= buffer.view.top_line
            && line < buffer.view.top_line + usize::from(area.height)
            && column >= left
            && column - left < width
        {
            let cell = &mut frame.buffer_mut()[(
                area.x + gutter + (column - left) as u16,
                area.y + (line - buffer.view.top_line) as u16,
            )];
            cell.set_style(Style::default().add_modifier(Modifier::REVERSED));
        }
    }
    if focused
        && caret_line >= buffer.view.top_line
        && caret_line < buffer.view.top_line + usize::from(area.height)
        && width > 0
    {
        let position = (
            area.x + gutter + (caret_cell - left).min(width - 1) as u16,
            area.y + (caret_line - buffer.view.top_line) as u16,
        );
        if matches!(
            modal.cursor_style(),
            crossterm::cursor::SetCursorStyle::SteadyBlock
        ) {
            let cell = &mut frame.buffer_mut()[position];
            cell.set_style(if no_color {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                theme::style(false, theme::GROUND, theme::ACCENT)
            });
        }
        frame.set_cursor_position(position);
    }
}
