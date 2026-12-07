use crate::tui::{theme, widgets::fit_text};
use ratatui::{
    layout::Rect,
    text::{Line, Span},
    widgets::{Block, Paragraph},
    Frame,
};

pub(in crate::tui) fn list_row(
    frame: &mut Frame<'_>,
    area: Rect,
    label: &str,
    description: Option<&str>,
    trailing: Span<'_>,
    selected: bool,
    changed: bool,
    no_color: bool,
) {
    let limit = usize::from(area.width.saturating_sub(3)) / 2;
    let trailing = Line::from(Span::styled(
        fit_text(&trailing.content, limit),
        trailing.style,
    ));
    setting_row(
        frame,
        area,
        label,
        description.map(Span::raw),
        trailing,
        selected,
        changed,
        true,
        no_color,
    );
}

pub(in crate::tui) fn setting_row(
    frame: &mut Frame<'_>,
    area: Rect,
    label: &str,
    description: Option<Span<'_>>,
    trailing: Line<'_>,
    selected: bool,
    changed: bool,
    enabled: bool,
    no_color: bool,
) {
    if area.is_empty() {
        return;
    }
    let bg = if selected { theme::SELECTED } else { theme::BG };
    let fill = if selected {
        theme::selected(no_color)
    } else {
        theme::style(no_color, theme::TEXT, bg)
    };
    frame.render_widget(Block::new().style(fill), area);
    let label_y = area.y;
    let width = usize::from(area.width);
    let description = description.filter(|_| area.height > 1);
    if selected || changed {
        let marker = if selected { "▌" } else { "▎" };
        let paint = fill.fg(theme::color(no_color, theme::ACCENT));
        for y in label_y..label_y + 1 + u16::from(description.is_some()) {
            frame.render_widget(Span::styled(marker, paint), Rect::new(area.x, y, 1, 1));
        }
    }
    let content = width.saturating_sub(3);
    let mut trailing = trailing;
    if trailing.width() + 2 >= content && trailing.width() > 0 {
        // Prefer the control on the right over optional badges that precede it.
        let budget = content.saturating_sub(2) / 2;
        while trailing.spans.len() > 1 && trailing.width() > budget {
            trailing.spans.remove(0);
        }
        if let Some(span) = trailing
            .spans
            .last_mut()
            .filter(|span| span.width() > budget)
        {
            span.content = fit_text(&span.content, budget).into();
        }
    }
    let right_width = trailing.width();
    let label_room = content.saturating_sub(right_width + 2 * usize::from(right_width > 0));
    let label = fit_text(label, label_room);
    if label_room > 0 {
        let paint = if enabled {
            fill.bold()
        } else {
            fill.fg(theme::color(no_color, theme::MUTED))
        };
        frame.render_widget(
            Span::styled(label, paint),
            Rect::new(area.x + 2, label_y, label_room as u16, 1),
        );
    }
    if right_width > 0 && right_width <= content {
        frame.render_widget(
            trailing.style(fill),
            Rect::new(
                area.right() - 1 - right_width as u16,
                label_y,
                right_width as u16,
                1,
            ),
        );
    }
    if let Some(description) = description.filter(|_| content > 0) {
        let paint = fill
            .fg(theme::color(no_color, theme::MUTED))
            .patch(description.style);
        frame.render_widget(
            Paragraph::new(fit_text(&description.content, content)).style(paint),
            Rect::new(area.x + 2, label_y + 1, content as u16, 1),
        );
    }
}
