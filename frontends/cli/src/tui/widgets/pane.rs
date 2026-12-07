use crate::tui::{theme, widgets::fit_text};
use ratatui::{
    layout::Alignment,
    style::{Color, Modifier},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Padding, Paragraph, Wrap},
};
use unicode_width::UnicodeWidthStr;

pub(in crate::tui) fn pane(
    width: u16,
    title: &str,
    right: Option<&str>,
    focused: bool,
    no_color: bool,
) -> Block<'static> {
    let room = title_room(width);
    let right = right
        .filter(|s| !s.is_empty() && room >= 9)
        .map(|s| fit_text(s, (room / 2).saturating_sub(3)));
    framed(
        room,
        title,
        "",
        right.as_deref(),
        theme::BG,
        theme::ACCENT,
        focused,
        no_color,
    )
}

pub(in crate::tui) fn titled_pane(
    width: u16,
    title: &str,
    detail: &str,
    right: Option<&str>,
    background: Color,
    title_color: Color,
    focused: bool,
    no_color: bool,
) -> Block<'static> {
    let room = title_room(width);
    let right = right.filter(|s| !s.is_empty() && s.width() + 3 <= room / 2);
    framed(
        room,
        title,
        detail,
        right,
        background,
        title_color,
        focused,
        no_color,
    )
}

fn title_room(width: u16) -> usize {
    // Reserve the corners before budgeting the titles.
    usize::from(width.saturating_sub(2))
}

fn framed(
    room: usize,
    title: &str,
    detail: &str,
    right: Option<&str>,
    background: Color,
    title_color: Color,
    focused: bool,
    no_color: bool,
) -> Block<'static> {
    let paint = |fg| theme::style(no_color, fg, background);
    let mut border = paint(if focused { theme::ACCENT } else { theme::LINE });
    if focused && no_color {
        border = border.add_modifier(Modifier::BOLD);
    }
    let mut block = Block::new()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .style(paint(theme::TEXT))
        .border_style(border);
    let left_room = room.saturating_sub(right.map_or(0, |s| s.width() + 4));
    if !title.is_empty() && left_room >= 4 {
        let budget = left_room - 3;
        let title = fit_text(title, budget);
        let detail_room = budget.saturating_sub(title.width());
        let mut spans = vec![Span::styled("─", border)];
        if !detail.is_empty() && detail_room >= 5 {
            spans.push(Span::styled(format!(" {title}"), paint(title_color).bold()));
            let detail = fit_text(detail, detail_room);
            spans.push(Span::styled(format!("{detail} "), paint(theme::MUTED)));
        } else {
            spans.push(Span::styled(
                format!(" {title} "),
                paint(title_color).bold(),
            ));
        }
        block = block.title(Line::from(spans));
    }
    if let Some(right) = right {
        block = block.title(
            Line::from(vec![
                Span::styled(format!(" {right} "), paint(theme::MUTED)),
                Span::styled("─", border),
            ])
            .alignment(Alignment::Right),
        );
    }
    block
}

pub(in crate::tui) fn section_head(title: &str, width: u16, no_color: bool) -> Line<'static> {
    let width = usize::from(width);
    if width == 0 {
        return Line::default();
    }
    let title = fit_text(title, width);
    let remaining = width.saturating_sub(title.width());
    let mut spans = vec![Span::styled(
        title,
        theme::style(no_color, theme::ACCENT, theme::BG).bold(),
    )];
    if remaining > 1 {
        spans.push(Span::styled(
            format!(" {}", "─".repeat(remaining - 1)),
            theme::style(no_color, theme::LINE, theme::BG),
        ));
    }
    Line::from(spans)
}

pub(in crate::tui) fn toast(message: &str, tone: Color, no_color: bool) -> Paragraph<'_> {
    let style = theme::style(no_color, tone, theme::BG);
    Paragraph::new(message)
        .style(style)
        .wrap(Wrap { trim: true })
        .block(
            Block::new()
                .borders(Borders::ALL)
                .border_type(BorderType::Rounded)
                .padding(Padding::horizontal(1))
                .border_style(style),
        )
}
