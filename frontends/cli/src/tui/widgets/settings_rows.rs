use super::text::field_view;
use crate::{
    render::display_text,
    tui::{
        editor::{Editor, Viewport},
        theme,
        widgets::fit_text,
    },
};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier},
    text::{Line, Span},
    Frame,
};
use unicode_width::UnicodeWidthStr;

use super::{hint_footer, section_head, setting_row};

#[derive(Clone, Copy)]
enum Field {
    Input,
    ReadOnly,
}

enum Row<'a> {
    Heading(&'a str),
    Text(String, bool, Color),
    EditorLine(String, Option<usize>, Option<u16>),
    Confirm(&'a str, &'a str, &'a str),
    Setting {
        name: &'a str,
        description: Option<&'a str>,
        always_describe: bool,
        control: Span<'a>,
        selected: bool,
        changed: bool,
        editor: Option<&'a Editor>,
        field: Option<Field>,
        column: Option<usize>,
    },
    Item(&'a str, &'a str, Line<'a>, bool),
}

#[derive(Default)]
pub(in crate::tui) struct SettingsRows<'a> {
    rows: Vec<Row<'a>>,
    focus: Option<usize>,
    field_columns: Option<u16>,
}

impl<'a> SettingsRows<'a> {
    pub fn with_field_columns(columns: u16) -> Self {
        Self {
            field_columns: Some(columns),
            ..Self::default()
        }
    }

    pub fn heading(&mut self, label: &'a str) {
        self.rows.push(Row::Heading(label));
    }

    pub fn text(&mut self, value: impl Into<String>) {
        self.rows.push(Row::Text(value.into(), false, theme::MUTED));
    }

    pub fn notice(&mut self, value: &str) {
        self.notice_with_tone(value, theme::MUTED);
    }

    pub fn action_notice(&mut self, value: &str) {
        self.notice_with_tone(value, theme::action_notice_color(value, theme::MUTED));
    }

    pub fn notice_with_tone(&mut self, value: &str, tone: Color) {
        if !value.is_empty() {
            self.rows.push(Row::Text(value.to_owned(), true, tone));
        }
    }

    pub fn editor_lines(&mut self, view: &Viewport, active: bool) {
        self.add_editor_lines(view, active, 0, None);
    }

    fn add_editor_lines(&mut self, view: &Viewport, active: bool, skip: usize, width: Option<u16>) {
        for (index, line) in view.lines.iter().enumerate().skip(skip) {
            let column = (active && index == view.cursor_row).then_some(view.cursor_column);
            if column.is_some() {
                self.focus = Some(self.rows.len());
            }
            self.rows.push(Row::EditorLine(line.clone(), column, width));
        }
    }

    pub fn row(
        &mut self,
        name: &'a str,
        description: Option<&'a str>,
        control: Span<'a>,
        selected: bool,
        changed: bool,
    ) {
        if selected {
            self.focus = Some(self.rows.len());
        }
        self.rows.push(Row::Setting {
            name,
            description,
            always_describe: false,
            control,
            selected,
            changed,
            editor: None,
            field: None,
            column: None,
        });
    }

    pub fn row_with_hint(
        &mut self,
        name: &'a str,
        hint: &'a str,
        control: Span<'a>,
        selected: bool,
        changed: bool,
    ) {
        self.row(name, Some(hint), control, selected, changed);
        if let Some(Row::Setting {
            always_describe, ..
        }) = self.rows.last_mut()
        {
            *always_describe = true;
        }
    }

    pub fn field(&mut self, name: &'a str, editor: &'a Editor, selected: bool, changed: bool) {
        self.field_with_hint(name, None, editor, selected, changed);
    }

    pub fn field_with_hint(
        &mut self,
        name: &'a str,
        hint: Option<&'a str>,
        editor: &'a Editor,
        selected: bool,
        changed: bool,
    ) {
        if let Some(hint) = hint {
            self.row_with_hint(name, hint, Span::raw(editor.text()), selected, changed);
        } else {
            self.row(name, None, Span::raw(editor.text()), selected, changed);
        }
        if let Some(Row::Setting {
            editor: slot,
            field,
            ..
        }) = self.rows.last_mut()
        {
            *slot = selected.then_some(editor);
            *field = Some(Field::Input);
        }
    }

    pub fn read_only_field(&mut self, name: &'a str, value: &'a str, selected: bool) {
        self.row(name, None, Span::raw(value), selected, false);
        if let Some(Row::Setting { field, .. }) = self.rows.last_mut() {
            *field = Some(Field::ReadOnly);
        }
    }

    pub fn field_preview(&mut self, name: &'a str, value: String, changed: bool) {
        self.row(name, None, Span::raw(value), false, changed);
        if let Some(Row::Setting { field, .. }) = self.rows.last_mut() {
            *field = Some(Field::Input);
        }
    }

    pub fn multiline_columns(width: u16) -> u16 {
        value_columns(width).saturating_sub(2).max(1)
    }

    pub fn multiline_field(
        &mut self,
        name: &'a str,
        editor: &'a Editor,
        width: u16,
        max_rows: usize,
        selected: bool,
        changed: bool,
    ) {
        let columns = value_columns(width);
        let view = editor.viewport(
            Self::multiline_columns(width),
            if selected { max_rows } else { 1 },
        );
        self.row(
            name,
            None,
            Span::raw(view.lines.first().cloned().unwrap_or_default()),
            selected,
            changed,
        );
        if let Some(Row::Setting { field, column, .. }) = self.rows.last_mut() {
            *field = Some(Field::Input);
            *column = (selected && view.cursor_row == 0).then_some(view.cursor_column);
        }
        if selected {
            self.add_editor_lines(&view, true, 1, Some(columns));
        }
    }

    pub fn confirm(&mut self, title: &'a str, value: &'a str, hint: &'a str) {
        self.focus = Some(self.rows.len());
        self.rows.push(Row::Confirm(title, value, hint));
    }

    pub fn item(
        &mut self,
        name: &'a str,
        detail: &'a str,
        control: impl Into<Line<'a>>,
        selected: bool,
    ) {
        if selected {
            self.focus = Some(self.rows.len());
        }
        self.rows
            .push(Row::Item(name, detail, control.into(), selected));
    }

    pub fn draw(
        self,
        frame: &mut Frame<'_>,
        area: Rect,
        footer: Rect,
        hints: &[(&str, u8)],
        caret: bool,
        no_color: bool,
    ) {
        if area.is_empty() {
            return;
        }
        let body = Rect {
            height: area.height.saturating_sub(1),
            ..area
        };
        let describe = area.width >= 70;
        let height = |row: &Row<'_>| {
            if matches!(row, Row::Confirm(..)) {
                return 4;
            }
            1 + u16::from(match row {
                Row::Setting {
                    description: Some(_),
                    always_describe,
                    ..
                } => describe || *always_describe,
                Row::Item(..) => true,
                _ => false,
            })
        };
        let end = self.focus.map_or(0, |index| {
            // Keep the focused row and a nearby action notice visible.
            self.rows[index..].iter().take(2).map(height).sum::<u16>()
        });
        let mut start = self.focus.unwrap_or(0);
        let mut used = end;
        while start > 0 && used + height(&self.rows[start - 1]) <= body.height {
            start -= 1;
            used += height(&self.rows[start]);
        }
        let muted = theme::style(no_color, theme::MUTED, theme::BG);
        let mut y = body.y;
        for row in self.rows.into_iter().skip(start) {
            let h = height(&row);
            if y + h > body.bottom() {
                break;
            }
            let rect = Rect::new(body.x, y, body.width, h);
            y += h;
            match row {
                Row::Heading(label) => frame.render_widget(
                    section_head(&display_text(label), rect.width, no_color),
                    rect,
                ),
                Row::Text(value, indented, tone) => {
                    let offset = 2 * u16::from(indented);
                    frame.render_widget(
                        Span::styled(
                            fit_text(
                                &display_text(&value),
                                usize::from(rect.width.saturating_sub(offset)),
                            ),
                            theme::style(no_color, tone, theme::BG),
                        ),
                        Rect::new(
                            rect.x + offset,
                            rect.y,
                            rect.width.saturating_sub(offset),
                            1,
                        ),
                    );
                }
                Row::Confirm(title, value, hint) => {
                    frame.render_widget(super::pane(rect.width, title, None, true, no_color), rect);
                    for (i, text) in [value, hint].into_iter().enumerate() {
                        let width = rect.width.saturating_sub(4);
                        frame.render_widget(
                            Span::styled(
                                fit_text(&display_text(text), usize::from(width)),
                                if i == 0 {
                                    theme::style(no_color, theme::TEXT, theme::BG)
                                } else {
                                    muted
                                },
                            ),
                            Rect::new(rect.x + 2, rect.y + 1 + i as u16, width, 1),
                        );
                    }
                }
                Row::EditorLine(text, column, columns) => {
                    let width = columns.unwrap_or_else(|| rect.width.saturating_sub(4));
                    let x =
                        columns.map_or(rect.x + 2, |width| rect.right().saturating_sub(width + 1));
                    let line = if columns.is_some() && width >= 3 {
                        let room = usize::from(width - 2);
                        input_box(&fit_text(&display_text(&text), room), room, no_color)
                    } else {
                        Line::from(Span::styled(
                            fit_text(&display_text(&text), usize::from(width)),
                            theme::style(no_color, theme::TEXT, theme::INPUT),
                        ))
                    };
                    frame.render_widget(line, Rect::new(x, rect.y, width, 1));
                    if let Some(column) = column.filter(|_| caret && width > 0) {
                        frame.set_cursor_position((
                            x + (column as u16 + u16::from(columns.is_some())).min(width - 1),
                            rect.y,
                        ));
                    }
                }
                Row::Item(name, detail, control, selected) => setting_row(
                    frame,
                    rect,
                    &display_text(name),
                    Some(Span::raw(display_text(detail))),
                    control,
                    selected,
                    false,
                    true,
                    no_color,
                ),
                Row::Setting {
                    name,
                    description,
                    always_describe: _,
                    control,
                    selected,
                    changed,
                    editor,
                    field,
                    column,
                } => {
                    let available = usize::from(rect.width.saturating_sub(5));
                    let room = (available / 2).max(available.saturating_sub(name.width()));
                    let room = room.min(44);
                    let columns = self
                        .field_columns
                        .unwrap_or_else(|| value_columns(rect.width));
                    let room = if field.is_some() {
                        usize::from(columns.saturating_sub(2))
                    } else {
                        room
                    };
                    let (control, column) = if let Some(editor) = editor {
                        let (value, column) = field_view(editor.text(), editor.cursor_byte(), room);
                        (
                            Span::styled(value, theme::style(no_color, theme::TEXT, theme::INPUT)),
                            Some(column),
                        )
                    } else {
                        (
                            Span::styled(
                                fit_text(&display_text(&control.content), room),
                                control.style,
                            ),
                            column,
                        )
                    };
                    let boxed = field.filter(|_| columns >= 3);
                    let trailing = match boxed {
                        Some(Field::Input) => {
                            let mut input = input_box(&control.content, room, no_color);
                            if selected {
                                for span in &mut input.spans {
                                    span.style.bg = None;
                                    span.style = theme::selected(no_color)
                                        .patch(span.style)
                                        .remove_modifier(Modifier::BOLD);
                                    if no_color {
                                        span.style = span.style.add_modifier(Modifier::REVERSED);
                                    }
                                }
                            }
                            input
                        }
                        Some(Field::ReadOnly) => {
                            let value = &control.content;
                            let padding = room.saturating_sub(value.width());
                            let paint = if selected {
                                theme::selected(no_color)
                            } else {
                                theme::style(no_color, theme::TEXT, theme::INPUT)
                            }
                            .fg(theme::color(no_color, theme::MUTED))
                            .remove_modifier(Modifier::BOLD);
                            Line::from(Span::styled(
                                format!(" {value}{} ", " ".repeat(padding)),
                                paint,
                            ))
                        }
                        None => Line::from(control),
                    };
                    let col = rect.right().saturating_sub(1 + trailing.width() as u16);

                    let desc = description.map(|text| Span::raw(display_text(text)));
                    setting_row(
                        frame,
                        rect,
                        &display_text(name),
                        desc,
                        trailing,
                        selected,
                        changed,
                        true,
                        no_color,
                    );
                    if let Some(column) = column.filter(|_| caret && room > 0) {
                        frame.set_cursor_position((
                            col + u16::from(boxed.is_some()) + column as u16,
                            rect.y,
                        ));
                    }
                }
            }
        }
        if !footer.is_empty() && !hints.is_empty() {
            frame.render_widget(hint_footer(hints, footer.width, no_color), footer);
        }
    }
}

fn input_box(value: &str, room: usize, no_color: bool) -> Line<'static> {
    let paint = theme::style(no_color, theme::TEXT, theme::INPUT)
        .remove_modifier(Modifier::BOLD | Modifier::REVERSED);
    let padding = " ".repeat(room.saturating_sub(value.width()));
    Line::from(vec![
        Span::styled("▏", paint.fg(theme::color(no_color, theme::LINE))),
        Span::styled(format!("{value}{padding} "), paint),
    ])
}

fn value_columns(width: u16) -> u16 {
    (width.saturating_sub(5) / 2).min(24)
}
