use crate::{
    render::display_text,
    tui::{projection::OverlayProjection, theme, widgets::fit_text},
};
use ratatui::{
    layout::{Alignment, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::{Block, BorderType, Clear, Paragraph, Wrap},
    Frame,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use super::{chip, hint_footer, list_row, pane};

pub(in crate::tui) fn picker_budget(height: u16, searchable: bool, footer: bool) -> usize {
    usize::from(height.saturating_sub(3 + 3 * u16::from(searchable) + 2 * u16::from(footer)))
}

pub(in crate::tui) fn picker(
    frame: &mut Frame<'_>,
    area: Rect,
    p: &OverlayProjection<'_>,
    no_color: bool,
) {
    if area.width < 4 || area.height < 4 {
        return;
    }
    let paint = |fg| theme::style(no_color, fg, theme::BG);
    let hints = p
        .hints
        .iter()
        .map(|(hint, rank)| (display_text(hint), *rank))
        .collect::<Vec<_>>();
    let hints = hints
        .iter()
        .map(|(hint, rank)| (hint.as_str(), *rank))
        .collect::<Vec<_>>();
    let hint = hint_footer(&hints, area.width.saturating_sub(6), no_color);
    let hint = hint
        .spans
        .iter()
        .map(|span| span.content.as_ref())
        .collect::<String>();
    let block = pane(area.width, &display_text(p.title), None, true, no_color)
        .border_type(if p.searchable {
            BorderType::Plain
        } else {
            BorderType::Rounded
        })
        .title_bottom(Line::styled(format!(" {} ", hint), paint(theme::MUTED)).centered());
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let mut y = inner.y;
    let row = |y| Rect::new(inner.x, y, inner.width, 1);
    let rule = |frame: &mut Frame<'_>, y| {
        frame.render_widget(
            Span::styled("─".repeat(inner.width as usize), paint(theme::LINE)),
            row(y),
        );
    };
    if p.searchable && inner.height >= 3 {
        let input = theme::style(no_color, theme::TEXT, theme::INPUT);
        frame.render_widget(Block::new().style(input), row(y));
        let count = p
            .count
            .map(|(shown, total)| format!("{shown}/{total}"))
            .unwrap_or_default();
        let count_width = if count.width() + 5 < usize::from(inner.width) {
            count.width() as u16
        } else {
            0
        };
        if count_width > 0 {
            frame.render_widget(
                Span::styled(count, input.fg(theme::color(no_color, theme::MUTED))),
                Rect::new(inner.right() - count_width - 1, y, count_width, 1),
            );
        }
        let x = inner.x + 1;
        let w = inner
            .width
            .saturating_sub(2 + count_width + u16::from(count_width > 0));
        if w > 0 {
            let query = display_text(p.query);
            let text = if query.is_empty() {
                fit_text(p.placeholder, w as usize)
            } else {
                let skip = query
                    .graphemes(true)
                    .rev()
                    .scan(0, |used, g| {
                        *used += g.width();
                        (*used < usize::from(w)).then_some(g.len())
                    })
                    .sum::<usize>();
                query[query.len() - skip..].to_owned()
            };
            frame.set_cursor_position((
                x + if query.is_empty() {
                    0
                } else {
                    text.width() as u16
                },
                y,
            ));
            frame.render_widget(
                Span::styled(
                    text,
                    if query.is_empty() {
                        input.fg(theme::color(no_color, theme::MUTED))
                    } else {
                        input
                    },
                ),
                Rect::new(x, y, w, 1),
            );
        }
        rule(frame, y + 1);
        y += 2;
    }

    let left = inner.bottom().saturating_sub(y);
    let footer = p
        .footer
        .filter(|(_, selected)| left >= 3 || (*selected && left > 0));
    let footer_selected = footer.is_some_and(|(_, selected)| selected);
    let footer_rows = u16::from(footer.is_some()) + u16::from(footer.is_some() && left >= 3);
    let detail_rule = p.searchable && p.action_error.is_none();
    let extra_error_row = u16::from(
        p.action_error
            .is_some_and(|message| message.width() > usize::from(inner.width.saturating_sub(3))),
    );
    let detail_rows = 1 + u16::from(detail_rule) + extra_error_row;
    let detail = p
        .action_error
        .or_else(|| {
            (!footer_selected)
                .then(|| p.rows.get(p.selected).map(|row| row.detail))
                .flatten()
        })
        .filter(|detail| {
            !detail.is_empty()
                && inner.bottom().saturating_sub(y)
                    >= u16::from(!p.rows.is_empty()) + detail_rows + footer_rows
        });
    let end = inner.bottom() - footer_rows - detail_rows * u16::from(detail.is_some());
    let budget = usize::from(end.saturating_sub(y));
    let cost = |i: usize, first: usize| {
        1 + usize::from(
            !p.rows[i].group.is_empty() && (i == first || p.rows[i - 1].group != p.rows[i].group),
        )
    };
    let mut first = 0;
    if p.selected < p.rows.len() {
        while first < p.selected
            && (first..=p.selected).map(|i| cost(i, first)).sum::<usize>() > budget
        {
            first += 1;
        }
    }
    for i in first..p.rows.len() {
        if y >= end {
            break;
        }
        let item = &p.rows[i];
        if cost(i, first) > 1 {
            if end - y < 2 {
                if i != p.selected {
                    break;
                }
            } else {
                let group = fit_text(
                    &display_text(item.group),
                    inner.width.saturating_sub(3) as usize,
                );
                let line = "─".repeat(usize::from(inner.width).saturating_sub(3 + group.width()));
                frame.render_widget(
                    Line::from(vec![
                        Span::styled(format!("  {group} "), paint(theme::MUTED)),
                        Span::styled(line, paint(theme::LINE)),
                    ]),
                    row(y),
                );
                y += 1;
            }
        }
        let label = display_text(item.label);
        let trailing = Span::styled(
            display_text(item.trailing),
            ratatui::style::Style::default().fg(theme::color(no_color, theme::MUTED)),
        );
        let selected = i == p.selected && !footer_selected;
        list_row(
            frame,
            row(y),
            &label,
            None,
            trailing,
            selected,
            false,
            no_color,
        );
        if !item.available && !selected {
            frame
                .buffer_mut()
                .set_style(row(y), paint(theme::MUTED).add_modifier(Modifier::DIM));
        }
        y += 1;
    }
    if let Some(message) = p.empty.filter(|_| y < end) {
        let message_area = Rect::new(inner.x + 2, y, inner.width.saturating_sub(3), 1);
        frame.render_widget(
            Span::styled(
                fit_text(message, message_area.width as usize),
                paint(theme::MUTED),
            ),
            message_area,
        );
    }
    if let Some(detail) = detail {
        if detail_rule {
            rule(frame, end);
        }
        let detail_area = Rect::new(
            inner.x + 2,
            end + u16::from(detail_rule),
            inner.width.saturating_sub(3),
            1 + extra_error_row,
        );
        let detail = display_text(detail);
        if p.action_error.is_some() {
            frame.render_widget(
                Paragraph::new(detail)
                    .style(paint(theme::RED))
                    .wrap(Wrap { trim: true }),
                detail_area,
            );
        } else {
            frame.render_widget(
                Span::styled(
                    fit_text(&detail, detail_area.width as usize),
                    paint(theme::MUTED),
                ),
                detail_area,
            );
        }
    }
    if let Some((label, selected)) = footer {
        if footer_rows == 2 {
            rule(frame, inner.bottom() - 2);
        }
        list_row(
            frame,
            row(inner.bottom() - 1),
            label,
            None,
            Span::default(),
            selected,
            false,
            no_color,
        );
    }
}

pub(in crate::tui) fn confirmation(
    frame: &mut Frame<'_>,
    area: Rect,
    title: &str,
    message: Option<&str>,
    action: (&str, &str),
    cancel: &str,
    destructive: bool,
    no_color: bool,
) {
    if area.width < 4 || area.height < 3 + u16::from(message.is_some()) {
        return;
    }
    let block = pane(area.width, &display_text(title), None, true, no_color);
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    let width = inner.width.saturating_sub(2);
    if let Some(message) = message {
        let text = fit_text(&display_text(message), width as usize);
        frame.render_widget(
            Span::styled(text, theme::style(no_color, theme::TEXT, theme::BG)),
            Rect::new(inner.x + 1, inner.y, width, 1),
        );
    }
    let mut primary = chip(action.0, None, no_color);
    if destructive {
        primary.style = theme::style(no_color, theme::RED, theme::RED_BG).bold();
        if no_color {
            primary.style = primary.style.add_modifier(Modifier::REVERSED);
        }
    }
    let buttons = Line::from(vec![
        Span::styled(cancel, theme::style(no_color, theme::MUTED, theme::BG)),
        chip("Cancel", None, no_color),
        Span::styled(action.1, theme::style(no_color, theme::MUTED, theme::BG)),
        primary,
    ])
    .alignment(Alignment::Right);
    let footer = if buttons.width() <= usize::from(width) {
        (buttons, inner.x + 1, width)
    } else {
        let keys = format!("{} {}", cancel.trim(), action.1.trim());
        (
            Line::styled(
                fit_text(&keys, usize::from(inner.width)),
                theme::style(no_color, theme::TEXT, theme::BG),
            )
            .centered(),
            inner.x,
            inner.width,
        )
    };
    frame.render_widget(
        Paragraph::new(footer.0),
        Rect::new(footer.1, inner.bottom() - 1, footer.2, 1),
    );
}

pub(in crate::tui) fn toast_stack<'a>(
    frame: &mut Frame<'_>,
    area: Rect,
    toasts: impl IntoIterator<Item = (&'a str, ratatui::style::Color)>,
    no_color: bool,
) -> usize {
    if area.width < 8 || area.height < 4 {
        return 0;
    }
    let mut painted = 0;
    let mut y = area.y + 1;
    for (message, tone) in toasts {
        let width = (message.width() + 4)
            .min(120)
            .min(usize::from(area.width - 2)) as u16;
        let room = usize::from(width.saturating_sub(4)).max(1);
        let mut lines = 1;
        let mut used = 0;
        for word in message.split_whitespace() {
            let needed = word.width() + usize::from(used != 0);
            if used + needed > room {
                lines += 1;
                used = 0;
            }
            used += word.width();
        }
        let height = (lines + 2).min(7);
        let toast = super::toast(message, tone, no_color);
        if height > area.bottom().saturating_sub(y) {
            break;
        }
        let rect = Rect::new(area.right() - width - 1, y, width, height);
        frame.render_widget(Clear, rect);
        frame.render_widget(toast, rect);
        y += height;
        painted += 1;
    }
    painted
}
