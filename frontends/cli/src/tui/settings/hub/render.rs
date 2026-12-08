//! Draws the window: sections on the left (a header when narrow), rows or an
//! embedded screen on the right, and a status and hint line at the bottom.
use super::rows::{Control, Row};
use super::*;
use crate::tui::{
    theme,
    widgets::{self, fit_text},
};
use ratatui::{
    layout::{Alignment, Margin, Rect},
    style::Style,
    text::{Line, Span},
    widgets::{Block, Clear, Paragraph},
    Frame,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Where each part of the window sits, shared by drawing and hit testing.
pub(in crate::tui::settings) struct Geometry {
    pub(in crate::tui::settings) sections: Rect,
    pub(in crate::tui::settings) pane: Rect,
    pub(in crate::tui::settings) search: Rect,
    footer: Rect,
}

fn panel_rect(area: Rect) -> Rect {
    area.inner(Margin {
        horizontal: 1,
        vertical: 1,
    })
}
pub(in crate::tui::settings) fn geometry(area: Rect) -> Option<Geometry> {
    let inner = panel_rect(area).inner(Margin {
        horizontal: 2,
        vertical: 1,
    });
    if inner.width < 20 || inner.height < 6 {
        return None;
    }
    let body = Rect::new(inner.x, inner.y + 2, inner.width, inner.height - 3);
    let rail = match area.width {
        0..=60 => 0,
        61..=99 => 20,
        _ => 25,
    };
    let gap = if rail > 0 { rail + 3 } else { 0 };
    Some(Geometry {
        sections: Rect::new(body.x, body.y, rail, body.height),
        pane: Rect::new(body.x + gap, body.y, body.width - gap, body.height),
        search: Rect::new(inner.x, inner.y, inner.width, 1),
        footer: Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
    })
}

/// The first row shown: keeps the cursor on screen.
fn scroll(cursor: usize, height: usize) -> usize {
    cursor.saturating_add(1).saturating_sub(height.max(1))
}

pub(in crate::tui::settings) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    settings: &super::super::SettingsOwner,
    access: AccessScope,
    no_color: bool,
) {
    let owner = &settings.hub;
    // The tab strip and status bar remain visible; clear the chat between them.
    let body = area.inner(Margin {
        horizontal: 0,
        vertical: u16::from(area.height > 4),
    });
    frame.render_widget(Clear, body);
    crate::tui::views::shell::draw_canvas(frame, body, no_color);
    let rows = owner.visible_rows(access);
    let (count, changed) = match owner.section {
        Section::Context => settings.context.chrome(),
        Section::Mcp => settings.mcp.chrome(),
        Section::Skills => settings.skills.chrome(),
        Section::Memory => settings.memory.chrome(),
        _ => (
            rows.iter().filter(|row| row.selectable()).count(),
            rows.iter().filter(|row| row.changed).count(),
        ),
    };
    let changed = (changed > 0).then(|| format!("{changed} changed"));
    let rect = panel_rect(area);
    frame.render_widget(Clear, rect);
    frame.render_widget(
        widgets::pane(rect.width, "Settings", changed.as_deref(), false, no_color),
        rect,
    );
    let Some(geometry) = geometry(area) else {
        return;
    };
    draw_search(frame, geometry.search, owner, count, no_color);
    draw_sections(frame, &geometry, owner, no_color);
    let pane = page_body(geometry.pane, owner.section);
    if pane.y != geometry.pane.y {
        let pages = owner
            .section
            .pages()
            .iter()
            .map(|&(page, label)| {
                if owner.section == page {
                    format!("[{label}]")
                } else {
                    label.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join(" · ");
        frame.render_widget(
            Span::styled(
                clip(&pages, usize::from(pane.width)),
                theme::style(no_color, theme::MUTED, theme::BG),
            ),
            Rect {
                height: 1,
                ..geometry.pane
            },
        );
    }
    let embedded = owner.section.embedded() && owner.pane == Pane::Rows && !owner.filtering;
    let footer = draw_footer(frame, geometry.footer, owner, no_color);
    if owner.section.embedded() {
        draw_embedded(
            frame,
            pane,
            if embedded { footer } else { Rect::ZERO },
            settings,
            no_color,
        );
    } else {
        draw_pane(frame, pane, owner, &rows, no_color);
    }
    if let Some(modal) = owner.modal() {
        let locked = matches!(
            modal,
            Modal::Text {
                id: Id::LeaderKey,
                ..
            }
        ) && owner.leader_pending;
        let hint = if locked {
            Some("")
        } else if owner.config_writing()
            && matches!(modal, Modal::List { id, .. } if search::auto_save(id))
        {
            Some("Saving… · Esc done")
        } else {
            None
        };
        draw_modal(frame, geometry.pane, modal, hint, no_color);
    }
}

/// Leave room for grouped page tabs and a gutter above the section heading.
pub(super) fn page_body(pane: Rect, section: Section) -> Rect {
    let tabs = if !section.pages().is_empty() && pane.height >= 3 {
        1 + u16::from(pane.height >= 5)
    } else {
        0
    };
    Rect::new(pane.x, pane.y + tabs, pane.width, pane.height - tabs)
}

pub(super) fn page_at(pane: Rect, section: Section, x: u16, y: u16) -> Option<Section> {
    if y != pane.y || pane.height < 3 || x < pane.x || x >= pane.right() {
        return None;
    }
    let column = usize::from(x - pane.x);
    let mut start = 0;
    for &(page, label) in section.pages() {
        let end = start + label.width() + if section == page { 2 } else { 0 };
        if column >= start && column < end {
            return Some(page);
        }
        start = end + 3; // " · "
    }
    None
}

/// Replace controls before fitting text to the terminal.
fn clip(value: &str, width: usize) -> String {
    fit_text(&crate::render::display_text(value), width)
}

fn draw_search(frame: &mut Frame<'_>, area: Rect, owner: &Owner, count: usize, no_color: bool) {
    let base = theme::style(no_color, theme::TEXT, theme::INPUT);
    let muted = base.fg(theme::color(no_color, theme::MUTED));
    frame.render_widget(Block::new().style(base), area);
    let count = if count == 0 {
        String::new()
    } else if count == 1 {
        "1 setting".to_owned()
    } else {
        format!("{count} settings")
    };
    let count_width = count.width() as u16;
    let room = area.width.saturating_sub(count_width + 3);
    let (query, paint) = match &owner.filter {
        Some(editor) => (
            input_text(editor, false, owner.filtering, usize::from(room)),
            base,
        ),
        None => (clip("Search settings /", usize::from(room)), muted),
    };
    frame.render_widget(
        Span::styled(query, paint),
        Rect::new(area.x + 1, area.y, room, 1),
    );
    if count_width > 0 {
        frame.render_widget(
            Span::styled(count, muted),
            Rect::new(area.right() - count_width - 1, area.y, count_width, 1),
        );
    }
}

fn rail_rows(spaced: bool) -> Vec<(&'static str, Option<Section>)> {
    let mut rows = Vec::new();
    let mut group = "";
    for section in Section::ALL {
        if section.group() != group {
            if spaced && !group.is_empty() {
                rows.push(("", None));
            }
            group = section.group();
            rows.push((group, None));
        }
        rows.push((section.label(), Some(section)));
    }
    rows
}

fn rail_start(rows: &[(&str, Option<Section>)], section: Section, height: u16) -> usize {
    let cursor = rows
        .iter()
        .position(|(_, item)| *item == Some(section.rail()))
        .unwrap_or(0);
    scroll(cursor, usize::from(height))
}

pub(super) fn section_at(geometry: &Geometry, section: Section, y: u16) -> Option<Section> {
    let rows = rail_rows(geometry.sections.width > 20);
    let first = rail_start(&rows, section, geometry.sections.height);
    rows.get(first + usize::from(y - geometry.sections.y))?.1
}

fn draw_sections(frame: &mut Frame<'_>, geometry: &Geometry, owner: &Owner, no_color: bool) {
    let area = geometry.sections;
    if area.is_empty() {
        return;
    }
    let rows = rail_rows(area.width > 20);
    let first = rail_start(&rows, owner.section, area.height);
    for (line, (label, section)) in rows
        .into_iter()
        .skip(first)
        .take(usize::from(area.height))
        .enumerate()
    {
        let rect = Rect::new(area.x, area.y + line as u16, area.width, 1);
        if let Some(section) = section {
            let selected = Some(owner.section.rail()) == Some(section);
            widgets::setting_row(
                frame,
                rect,
                label,
                None,
                Line::default(),
                selected,
                false,
                selected,
                no_color,
            );
        } else {
            let muted = theme::style(no_color, theme::MUTED, theme::BG);
            frame.render_widget(
                Span::styled(label, muted),
                Rect::new(rect.x + 1, rect.y, rect.width - 1, 1),
            );
        }
    }
    let line = theme::style(no_color, theme::LINE, theme::BG);
    for y in area.y..area.bottom() {
        frame.render_widget(
            Span::styled("│", line),
            Rect::new(area.right() + 1, y, 1, 1),
        );
    }
}

fn draw_embedded(
    frame: &mut Frame<'_>,
    pane: Rect,
    footer: Rect,
    settings: &super::super::SettingsOwner,
    no_color: bool,
) {
    match settings.hub.section {
        Section::Context => {
            super::super::context::draw(frame, pane, footer, &settings.context, no_color)
        }
        Section::Mcp => super::super::mcp::draw(frame, pane, footer, &settings.mcp, no_color),
        Section::Skills => {
            super::super::skills::draw(frame, pane, footer, &settings.skills, no_color)
        }
        Section::Memory => {
            super::super::memory::draw(frame, pane, footer, &settings.memory, no_color)
        }
        _ => {}
    }
}

fn row_hint(row: &Row, width: u16, compact: bool) -> Option<&str> {
    row.error
        .as_deref()
        .filter(|error| !error.is_empty())
        .or_else(|| {
            if width >= 70
                || matches!(row.id, Id::BrowserAgent | Id::ImportCollision(_))
                || matches!(row.control, Control::Read | Control::Note)
                || (!compact && matches!(row.id, Id::Tool(_) | Id::ToolGroup(_)))
            {
                row.hint.as_deref()
            } else {
                None
            }
        })
}

fn is_heading(row: &Row) -> bool {
    row.control == Control::Read && row.value.is_empty() && !row.label.is_empty()
}

pub(super) fn row_at(
    pane: Rect,
    rows: &[Row],
    cursor: usize,
    y: u16,
    section: Section,
) -> Option<usize> {
    row_positions(pane, rows, cursor, section)
        .find(|(_, rect)| (rect.y..rect.bottom()).contains(&y))
        .map(|(index, _)| index)
}

fn row_positions(
    pane: Rect,
    rows: &[Row],
    cursor: usize,
    section: Section,
) -> impl Iterator<Item = (usize, Rect)> + '_ {
    let compact = matches!(section, Section::General | Section::Tools);
    let has_page_head = !rows.first().is_some_and(is_heading);
    let height = move |row: &Row| 1 + u16::from(row_hint(row, pane.width, compact).is_some());
    let group_height: usize = rows
        .iter()
        .map(|row| usize::from(height(row)) + usize::from(is_heading(row)))
        .sum();
    let spaced = compact
        || pane.width >= 70
        || group_height + 2 * usize::from(has_page_head) <= usize::from(pane.height);
    let top = ((1 + u16::from(spaced)) * u16::from(has_page_head)).min(pane.height);
    let body = Rect::new(pane.x, pane.y + top, pane.width, pane.height - top);
    let cursor = cursor.min(rows.len().saturating_sub(1));
    let mut first = cursor;
    let footprint = move |row: &Row| {
        let h = height(row);
        h + u16::from(
            compact
                || pane.width >= 70
                || (spaced && is_heading(row))
                || h > 1
                || row.id == Id::BrowserDefault,
        )
    };
    let mut used = rows.get(cursor).map_or(0, height);
    while first > 0 && used + footprint(&rows[first - 1]) <= body.height {
        first -= 1;
        used += footprint(&rows[first]);
    }
    rows.iter()
        .enumerate()
        .skip(first)
        .scan(body.y, move |y, (index, row)| {
            let height = height(row);
            if *y + height > body.bottom() {
                return None;
            }
            let rect = Rect::new(body.x, *y, body.width, height);
            *y += footprint(row);
            Some((index, rect))
        })
}

fn draw_pane(frame: &mut Frame<'_>, pane: Rect, owner: &Owner, rows: &[Row], no_color: bool) {
    if !rows.first().is_some_and(is_heading) && owner.section != Section::General {
        frame.render_widget(
            widgets::section_head(owner.section.label(), pane.width, no_color),
            Rect { height: 1, ..pane },
        );
    }
    if pane.height > 2 && rows.is_empty() && owner.filter.is_some() {
        frame.render_widget(
            Span::styled("No match", theme::style(no_color, theme::MUTED, theme::BG)),
            Rect::new(pane.x + 2, pane.y + 2, pane.width.saturating_sub(2), 1),
        );
    }
    for (index, area) in row_positions(pane, rows, owner.cursor(), owner.section) {
        let row = &rows[index];
        if is_heading(row) {
            frame.render_widget(
                widgets::section_head(&row.label, area.width, no_color),
                area,
            );
        } else {
            widgets::setting_row(
                frame,
                area,
                &clip(&row.label, usize::from(area.width)),
                row_hint(
                    row,
                    area.width,
                    matches!(owner.section, Section::General | Section::Tools),
                )
                .map(|text| {
                    let mut hint = Span::raw(crate::render::display_text(text));
                    if row.error.is_some() {
                        hint.style = hint
                            .style
                            .remove_modifier(ratatui::style::Modifier::BOLD)
                            .fg(theme::color(
                                no_color,
                                theme::action_notice_color(text, theme::MUTED),
                            ));
                    }
                    hint
                }),
                row_control(
                    owner,
                    row,
                    area.width,
                    owner.in_rows() && index == owner.cursor(),
                    no_color,
                ),
                row.selectable() && index == owner.cursor(),
                row.changed,
                row.enabled && row.control != Control::Note,
                no_color,
            );
        }
    }
}

fn row_control(
    owner: &Owner,
    row: &Row,
    width: u16,
    selected: bool,
    no_color: bool,
) -> Line<'static> {
    let content = usize::from(width.saturating_sub(3));
    let limit = if matches!(row.id, Id::Agent(_) | Id::BrowserAgent) {
        content.saturating_sub(row.label.width().min(content / 2) + 2)
    } else {
        content / 2
    };
    let action_glyph = matches!(
        row.id,
        Id::BrowserAdd | Id::BrowserReload | Id::ImportApply | Id::ImportFile | Id::ImportDiscard
    );
    if limit == 0 || (row.value.is_empty() && row.control != Control::Text && !action_glyph) {
        return Line::default();
    }
    let paint = |fg| Style::default().fg(theme::color(no_color, fg));
    let segment = matches!(
        row.id,
        Id::Transcript(_) | Id::ReduceMotion | Id::Access | Id::Codemode
    );
    if segment && row.enabled && width >= 64 {
        let options = owner.choice_options(&row.id);
        if let Some(selected) = options
            .iter()
            .position(|option| Some(&option.value) == row.choice.as_ref())
        {
            let labels: Vec<_> = options.iter().map(|option| option.label.as_str()).collect();
            let control = widgets::segmented(&labels, selected, no_color);
            if control.width() <= limit {
                return control;
            }
        }
    }
    let value = &row.value;
    let trailing = match row.control {
        Control::Toggle => widgets::toggle(value == "On", no_color),

        Control::Choice
            if (row.enabled || matches!(row.id, Id::ImportCollision(_)))
                && !matches!(row.id, Id::Model)
                && limit >= 6 =>
        {
            let mut dropdown = widgets::dropdown_value(&clip(value, limit - 5), no_color);
            if !row.enabled {
                dropdown.style = dropdown
                    .style
                    .fg(theme::color(no_color, theme::MUTED))
                    .add_modifier(ratatui::style::Modifier::DIM);
            }
            dropdown
        }
        Control::Action if action_glyph => Span::styled(
            "›",
            paint(if row.enabled {
                theme::SECONDARY
            } else {
                theme::MUTED
            }),
        ),
        Control::Text if row.enabled && limit >= 3 => Span::styled(
            format!(" {} ", clip(value, limit - 2)),
            if selected {
                theme::selected(no_color).remove_modifier(ratatui::style::Modifier::BOLD)
            } else {
                theme::style(no_color, theme::TEXT, theme::INPUT)
            },
        ),
        Control::Action | Control::List | Control::Choice if row.enabled && limit >= 4 => {
            Span::styled(
                format!("{}  ›", clip(value, limit - 3)),
                paint(theme::action_notice_color(value, theme::SECONDARY)),
            )
        }
        _ => Span::styled(
            clip(value, limit),
            paint(theme::action_notice_color(value, theme::MUTED)),
        ),
    };
    Line::from(trailing)
}

fn draw_footer(frame: &mut Frame<'_>, area: Rect, owner: &Owner, no_color: bool) -> Rect {
    let hints: &[(&str, u8)] = if owner.filtering {
        &[("Type to filter", 2), ("Enter done", 0), ("Esc clear", 0)]
    } else if owner.section.embedded() {
        if owner.pane == Pane::Rows {
            &[]
        } else {
            &[("↑↓ section", 2), ("Enter open", 0), ("Esc close", 0)]
        }
    } else if owner.pane == Pane::Sections {
        &[
            ("↑↓ section", 2),
            ("Tab rows", 3),
            ("Enter open", 0),
            ("/ search", 1),
            ("Esc close", 0),
        ]
    } else if owner.section == Section::Diagnostics {
        &[("↑↓ move", 0), ("Enter open", 0), ("Esc back", 0)]
    } else {
        &[
            ("↑↓ move", 0),
            ("Tab section", 3),
            ("Space toggle", 2),
            ("Enter change", 0),
            ("←→ change", 3),
            ("/ search", 1),
            ("Esc back", 0),
        ]
    };
    let status = clip(
        if owner.section.embedded() {
            ""
        } else {
            owner.status()
        },
        usize::from(area.width),
    );
    let status_width = status.width() as u16;
    let hint_width = area
        .width
        .saturating_sub(status_width + 3 * u16::from(status_width > 0));
    let hint_area = Rect {
        width: hint_width,
        ..area
    };
    if !hints.is_empty() {
        frame.render_widget(widgets::hint_footer(hints, hint_width, no_color), hint_area);
    }
    if status_width > 0 {
        frame.render_widget(
            Line::styled(status, theme::style(no_color, theme::ACCENT, theme::BG))
                .alignment(Alignment::Right),
            Rect::new(area.right() - status_width, area.y, status_width, 1),
        );
    }
    hint_area
}

/// Splits a line into pieces no wider than `width` characters, for long links.
pub(in crate::tui::settings) fn wrap_chars(line: &str, width: usize) -> Vec<String> {
    use unicode_width::UnicodeWidthChar;
    let mut lines = vec![String::new()];
    let mut used = 0;
    for ch in line.chars() {
        let size = ch.width().unwrap_or(0);
        if ch == '\n' || used + size > width.max(1) {
            lines.push(String::new());
            used = 0;
        }
        if ch != '\n' {
            lines.last_mut().unwrap().push(ch);
            used += size;
        }
    }
    lines
}

/// Keep the caret visible without ever exposing a secret, even during paste.
fn input_text(editor: &Editor, secret: bool, active: bool, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let (before, after) = editor.text().split_at(editor.cursor_byte());
    let caret = if active { "▏" } else { "" };
    let mut room = width.saturating_sub(caret.width());
    if secret {
        let count = before.chars().rev().take(room).count();
        room -= count;
        let following = after.chars().take(room).count();
        return format!("{}{caret}{}", "•".repeat(count), "•".repeat(following));
    }
    let mut start = before.len();
    for (index, grapheme) in before.grapheme_indices(true).rev() {
        let cells = crate::render::display_text(grapheme).width();
        if cells > room {
            break;
        }
        room -= cells;
        start = index;
    }
    let mut visible = crate::render::display_text(&before[start..]);
    visible.push_str(caret);
    for grapheme in after.graphemes(true) {
        if room == 0 {
            break;
        }
        let displayed = crate::render::display_text(grapheme);
        let cells = displayed.width();
        if cells > room {
            break;
        }
        room -= cells;
        visible.push_str(&displayed);
    }
    visible
}

/// The lines a modal shows, its title and its key hint.
fn modal_parts(modal: &Modal, rect: Rect) -> (String, Vec<String>, &'static str) {
    match modal {
        Modal::Choice { title, .. } => (
            title.clone(),
            Vec::new(),
            "↑↓ choose · Enter pick · Esc cancel",
        ),
        Modal::Text {
            id,
            title,
            editor,
            secret,
            error,
            ..
        } => {
            let mut lines = vec![format!(
                "› {}",
                input_text(editor, *secret, true, rect.width.saturating_sub(4) as usize)
            )];
            if *id == Id::BrowserAdd {
                lines.insert(0, "Name".into());
            }
            if let Some(error) = error {
                lines.extend(wrap_chars(error, rect.width.saturating_sub(2) as usize));
            }
            (
                title.clone(),
                lines,
                if *id == Id::ImportFile {
                    "Enter preview · Esc cancel"
                } else {
                    "Enter save · Esc cancel"
                },
            )
        }
        Modal::Custom {
            fields,
            cursor,
            error,
            ..
        } => {
            let mut lines: Vec<String> = ["Name", "Address", "Key"]
                .iter()
                .enumerate()
                .map(|(index, label)| {
                    let prefix =
                        format!("{} {label:<7} ", if index == *cursor { "›" } else { " " });
                    let text = input_text(
                        &fields[index],
                        index == 2,
                        index == *cursor,
                        rect.width.saturating_sub(12) as usize,
                    );
                    format!("{prefix}{text}")
                })
                .collect();
            if let Some(error) = error {
                lines.extend(wrap_chars(error, rect.width.saturating_sub(2) as usize));
            }
            (
                "Custom Provider".into(),
                lines,
                "Tab field · Enter save · Esc cancel",
            )
        }
        Modal::SearchCombine {
            fields,
            cursor,
            error,
        } => {
            let mut lines = Vec::new();
            for (index, label) in ["Provider", "Model"].into_iter().enumerate() {
                let selected = index == *cursor;
                let text = input_text(
                    &fields[index],
                    false,
                    selected,
                    rect.width.saturating_sub(12) as usize,
                );
                let marker = if selected { "›" } else { " " };
                lines.push(format!("{marker} {label:<8} {text}"));
            }
            if let Some(error) = error {
                lines.extend(wrap_chars(error, rect.width.saturating_sub(2) as usize));
            }
            (
                "Combine model".into(),
                lines,
                "Tab field · Enter save · Esc cancel",
            )
        }
        Modal::List {
            id,
            title,
            items,
            cursor,
            adding,
            error,
            ..
        } => {
            let body = usize::from(rect.height.saturating_sub(3));
            let mut errors = error
                .as_ref()
                .map(|error| wrap_chars(error, rect.width.saturating_sub(2) as usize))
                .unwrap_or_default();
            // Keep space for the editor and, when there is room, the selected item.
            let editor_rows = usize::from(adding.is_some());
            let item_rows = usize::from(!items.is_empty() && body > editor_rows + 1);
            errors.truncate(body.saturating_sub(editor_rows + item_rows));
            let room = body.saturating_sub(errors.len() + editor_rows);
            let mut lines: Vec<String> = items
                .iter()
                .enumerate()
                .skip(scroll(*cursor, room))
                .take(room)
                .map(|(index, item)| format!("{} {item}", if index == *cursor { "›" } else { " " }))
                .collect();
            if room > 0 && items.is_empty() && adding.is_none() {
                lines.push("No items yet. Press a to add one.".to_owned());
            }
            if let Some(editor) = adding {
                lines.push(format!(
                    "+ {}",
                    input_text(editor, false, true, rect.width.saturating_sub(4) as usize)
                ));
            }
            lines.extend(errors);
            (
                title.clone(),
                lines,
                if *id == Id::Search(SearchRow::Overrides) {
                    if adding.is_some() {
                        r#"["model", "provider"] · Enter add · Esc cancel"#
                    } else {
                        "a add · x remove · Esc done"
                    }
                } else {
                    "a add · x remove · Ctrl+↑↓ move · Esc done"
                },
            )
        }
        Modal::Info { title, lines, .. } => {
            let width = rect.width.saturating_sub(2) as usize;
            let wrapped = lines
                .iter()
                .flat_map(|line| wrap_chars(line, width))
                .collect();
            (title.clone(), wrapped, "↑↓ scroll · Enter close")
        }
        Modal::Confirm { question, .. } => (
            "Confirm".to_owned(),
            wrap_chars(question, rect.width.saturating_sub(2) as usize),
            "y confirm · Esc cancel · ↑↓ scroll",
        ),
    }
}

pub(super) fn modal_scroll_max(modal: &Modal, pane: Rect) -> usize {
    let width = pane.width.min(64).saturating_sub(2) as usize;
    let line_count = match modal {
        Modal::Text { id, error, .. } => {
            1 + usize::from(*id == Id::BrowserAdd)
                + error
                    .as_ref()
                    .map_or(0, |error| wrap_chars(error, width).len())
        }
        Modal::Custom { error, .. } => {
            3 + error
                .as_ref()
                .map_or(0, |error| wrap_chars(error, width).len())
        }
        Modal::Info { lines, .. } => lines.iter().map(|line| wrap_chars(line, width).len()).sum(),
        Modal::Confirm {
            id: Id::ConfirmConnection { .. } | Id::ConfirmOAuth { .. },
            question,
            ..
        } => wrap_chars(question, width).len(),
        _ => 0,
    };
    line_count.saturating_sub(pane.height.saturating_sub(3) as usize)
}

pub(in crate::tui::settings) fn popup_rect(pane: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(pane.width);
    let height = height.min(pane.height);
    Rect::new(
        pane.x + (pane.width - width) / 2,
        pane.y + (pane.height - height) / 2,
        width,
        height,
    )
}

pub(in crate::tui::settings) fn draw_modal(
    frame: &mut Frame<'_>,
    pane: Rect,
    modal: &Modal,
    action_hint: Option<&str>,
    no_color: bool,
) {
    let width = pane.width.min(64);
    if let Modal::Confirm { id, question, .. } = modal {
        if !matches!(id, Id::ConfirmConnection { .. } | Id::ConfirmOAuth { .. }) {
            let delete = matches!(id, Id::PoolDelete | Id::AgentField(_, AgentField::Delete));
            let (title, action) = if delete {
                (question.as_str(), "Delete")
            } else {
                ("Confirm", "Confirm")
            };
            crate::tui::widgets::confirmation(
                frame,
                popup_rect(pane, width, if delete { 3 } else { 5 }),
                title,
                (!delete).then_some(question.as_str()),
                (action, "  y "),
                "Esc ",
                delete,
                no_color,
            );
            return;
        }
    }
    let (title, lines, hint) = modal_parts(modal, Rect::new(0, 0, width, pane.height));
    let rows = match modal {
        Modal::Choice { options, .. } => options
            .iter()
            .map(|option| 1 + usize::from(option.hint.is_some()))
            .sum(),
        _ => lines.len(),
    };
    let wanted = rows.saturating_add(3).min(usize::from(pane.height)) as u16;
    let height = wanted.min(pane.height).max(pane.height.min(4));
    let rect = popup_rect(pane, width, height);
    let hint = action_hint.unwrap_or(hint);
    let base = theme::style(no_color, theme::TEXT, theme::BG);
    frame.render_widget(Clear, rect);
    frame.render_widget(
        widgets::pane(
            rect.width,
            &clip(&title, usize::from(width)),
            None,
            true,
            no_color,
        ),
        rect,
    );
    let inner = rect.inner(Margin {
        horizontal: 1,
        vertical: 1,
    });
    if inner.height == 0 {
        return;
    }
    let body = Rect::new(
        inner.x,
        inner.y,
        inner.width,
        inner.height.saturating_sub(1),
    );
    let body_height = usize::from(body.height);
    let scroll = match modal {
        Modal::Text { error_scroll, .. } | Modal::Custom { error_scroll, .. } => *error_scroll,
        Modal::Info { scroll, .. } | Modal::Confirm { scroll, .. } => *scroll,
        _ => 0,
    };
    let first = scroll.min(lines.len().saturating_sub(body_height));
    if let Modal::Choice {
        options, cursor, ..
    } = modal
    {
        let height = |option: &Opt| 1 + u16::from(option.hint.is_some() && body.height >= 2);
        let mut first = (*cursor).min(options.len().saturating_sub(1));
        let mut used = options.get(first).map_or(0, height);
        while first > 0 && used + height(&options[first - 1]) <= body.height {
            first -= 1;
            used += height(&options[first]);
        }
        let mut y = body.y;
        for (index, option) in options.iter().enumerate().skip(first) {
            let height = height(option);
            if y + height > body.bottom() {
                break;
            }
            widgets::list_row(
                frame,
                Rect::new(body.x, y, body.width, height),
                &clip(&option.label, usize::from(body.width)),
                option.hint.as_deref(),
                Span::raw(""),
                index == *cursor,
                false,
                no_color,
            );
            y += height;
        }
    } else {
        let first_error = match modal {
            Modal::Text {
                id, error: Some(_), ..
            } => 1 + usize::from(*id == Id::BrowserAdd),
            Modal::Custom { error: Some(_), .. } => 3,
            Modal::List { error: Some(_), .. } => lines.len().saturating_sub(1),
            Modal::SearchCombine { error: Some(_), .. } => 2,
            _ => usize::MAX,
        };
        let body_lines: Vec<Line<'static>> = lines
            .into_iter()
            .enumerate()
            .skip(first)
            .take(body_height)
            .map(|(index, mut line)| {
                if action_hint == Some("") {
                    line = line.replace('▏', "");
                }
                let selected = line.starts_with("› ") && !matches!(modal, Modal::Text { .. });
                let style = if index >= first_error {
                    base.fg(theme::color(no_color, theme::RED)).bold()
                } else if action_hint == Some("") {
                    base.add_modifier(ratatui::style::Modifier::DIM)
                } else if selected {
                    theme::selected(no_color)
                } else {
                    base
                };
                Line::from(Span::styled(clip(&line, inner.width as usize), style))
            })
            .collect();
        frame.render_widget(Paragraph::new(body_lines).style(base), body);
    }
    let footer = Rect::new(inner.x, inner.bottom() - 1, inner.width, 1);
    if let Modal::List {
        adding: Some(_),
        error: Some(error),
        ..
    } = modal
    {
        if body.height <= 1 {
            frame.render_widget(
                Span::styled(
                    clip(error, inner.width as usize),
                    base.fg(theme::color(no_color, theme::RED)).bold(),
                ),
                footer,
            );
            return;
        }
    }
    let hints: Vec<_> = hint
        .split(" · ")
        .map(|part| (part, u8::from(part.starts_with("PgUp"))))
        .collect();
    frame.render_widget(widgets::hint_footer(&hints, inner.width, no_color), footer);
}
