use super::*;
use crate::tui::{
    theme,
    widgets::{self, SettingsRows},
};
use ratatui::{
    layout::{Alignment, Margin, Rect},
    text::{Line, Span},
    widgets::{Block, Clear, Padding, Paragraph},
    Frame,
};

use unicode_width::UnicodeWidthStr;

pub(in crate::tui) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    footer: Rect,
    owner: &Owner,
    no_color: bool,
) {
    if !owner.visible {
        return;
    }
    let Some(form) = &owner.form else {
        return;
    };
    if let Some(editor) = &form.editing {
        let inset = area.inner(Margin {
            horizontal: 2,
            vertical: 1,
        });
        let rect = super::super::hub::render::popup_rect(inset, 80, 24);
        if rect.height < 6 || rect.width < 6 {
            return;
        }
        frame.render_widget(Clear, rect);
        frame.render_widget(
            widgets::pane(
                rect.width,
                "Instructions for every agent",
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
        let base = theme::style(no_color, theme::TEXT, theme::BG);
        let body = Rect::new(
            inner.x,
            inner.y.saturating_add(1).min(inner.bottom()),
            inner.width,
            inner.height.saturating_sub(3),
        );
        let view = editor.viewport(body.width.saturating_sub(2), usize::from(body.height));
        frame.render_widget(
            Paragraph::new(view.lines.join("\n"))
                .block(Block::new().padding(Padding::horizontal(1)))
                .style(if form.edit_action == 0 {
                    theme::selected(no_color)
                } else {
                    base
                }),
            body,
        );
        let button = |label, index| {
            let mut span = widgets::chip(label, None, no_color);
            if form.edit_action == index {
                span.style = theme::selected(no_color);
            }
            span
        };
        let hint = match form.edit_action {
            1 => "Enter cancel",
            2 => "Enter save · Esc cancel",
            _ => "Ctrl+S save · Esc cancel",
        };
        frame.render_widget(
            Span::styled(hint, theme::style(no_color, theme::MUTED, theme::BG)),
            Rect::new(inner.x + 1, inner.bottom() - 2, inner.width - 2, 1),
        );
        let footer = Line::from(vec![button("Cancel", 1), Span::raw(" "), button("Save", 2)]);
        frame.render_widget(
            Paragraph::new(footer).alignment(Alignment::Right),
            Rect::new(inner.x + 1, inner.bottom() - 1, inner.width - 2, 1),
        );
        if form.edit_action == 0 && body.height > 0 {
            frame.set_cursor_position((
                body.x + 1 + view.cursor_column as u16,
                body.y + view.cursor_row as u16,
            ));
        }
        return;
    }
    let instructions = form
        .instructions
        .trim()
        .lines()
        .next()
        .filter(|line| !line.is_empty())
        .unwrap_or("None");
    // The hub has already reserved space for the page tabs. Keep this title
    // out of the focus-scrolled rows so only the form moves under both.
    let mut body = area;
    if !area.is_empty() {
        frame.render_widget(
            widgets::section_head("Context & memory", area.width, no_color),
            Rect { height: 1, ..area },
        );
        let heading_height = 1 + u16::from(area.height >= 5);
        body.y += heading_height;
        body.height -= heading_height;
    }
    let mut rows = SettingsRows::default();
    let label = "Instructions for every agent";
    let preview_room = area.width.saturating_sub(label.len() as u16 + 8).min(41);
    let preview = if instructions.width() <= usize::from(preview_room) {
        instructions
    } else {
        "Edit"
    };
    let show_status = |rows: &mut SettingsRows<'_>| {
        let status = if form.budget_conflict.is_some() {
            "Limits were turned off. Ctrl+B re-enables them; Ctrl+D discards edits."
        } else {
            form.status.as_str()
        };
        let tone = theme::action_notice_color(status, theme::MUTED);
        if status.width() > usize::from(area.width.saturating_sub(2)) {
            if let Some((first, rest)) = status.split_once(". ") {
                rows.notice_with_tone(&format!("{first}."), tone);
                rows.notice_with_tone(rest, tone);
                return;
            }
        }
        rows.notice_with_tone(status, tone);
    };
    rows.row(
        label,
        None,
        ratatui::text::Span::raw(format!("{preview}  ›")),
        form.selected == 0,
        form.instructions != form.baseline.instructions,
    );
    if form.selected == 0 {
        show_status(&mut rows);
    }
    rows.text("");
    rows.heading("Chat limits");
    rows.text("");
    rows.row(
        "Limits",
        None,
        widgets::toggle(form.enabled, no_color),
        false,
        form.enabled != form.baseline.enabled,
    );
    rows.text("");
    rows.row(
        "Codemode",
        None,
        widgets::dropdown_value(codemode_label(form.codemode), no_color),
        false,
        form.codemode != form.baseline.codemode,
    );
    rows.text("");
    for (index, (label, hint)) in [
        ("Model attempts", "Model requests per turn"),
        ("Tool calls", "Maximum calls per turn"),
        ("Seconds", "Time per turn"),
    ]
    .into_iter()
    .enumerate()
    {
        let selected = index + 1 == form.selected;
        if form.enabled {
            rows.field_with_hint(
                label,
                Some(hint),
                &form.fields[index],
                selected,
                form.fields[index].text() != form.baseline.values[index],
            );
        } else {
            rows.row_with_hint(
                label,
                hint,
                Span::styled("–", theme::style(no_color, theme::MUTED, theme::BG)),
                false,
                false,
            );
        }
        if selected {
            show_status(&mut rows);
        }
        rows.text("");
    }
    if form.close_guard {
        rows.notice(if form.pending.is_some() {
            "Saving… · h close · Esc keep editing"
        } else {
            "Unsaved changes · h close · d discard · Esc keep editing"
        });
    }
    let mut hints = Vec::new();
    if form.base.is_none() {
        hints.push(("F5 reload", 0));
    } else {
        if form.enabled {
            hints.push(("↑↓ move", 0));
        }
        if form.selected == 0 {
            hints.push(("Enter edit", 1));
        }
        hints.extend([("Ctrl+B limits", 1), ("Ctrl+T codemode", 2)]);
    }
    if form.reviewed.is_some() && form.dirty() {
        hints.push(("Ctrl+K keep edits", 0));
    }
    if form.dirty() && form.budget_conflict.is_none() {
        hints.push(("Ctrl+S save", 0));
    }
    hints.push(("Esc back", 0));
    rows.draw(
        frame,
        body,
        footer,
        &hints,
        !form.close_guard && form.base.is_some() && form.load.is_none(),
        no_color,
    );
}

fn codemode_label(mode: Codemode) -> &'static str {
    match mode {
        Codemode::Off => "Off",
        Codemode::On => "On",
        Codemode::Only => "Only",
    }
}
