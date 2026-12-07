//! Quiet reserved rail / opaque narrow navigation. Never a modal or a dimmer.
use crate::tui::theme::{self, style, ACCENT, INPUT, LINE, MUTED, SECONDARY, SIDEBAR, TEXT};
use crate::tui::{
    sidebar::{local_date, RailGeometry, Sidebar, SECTIONS, SECTION_LABELS},
    widgets,
};
use kanto_frontend_shared::presentation::relative_time::{parse_timestamp, relative_time};
use ratatui::{
    layout::{Alignment, Rect},
    style::Modifier,
    text::{Line, Span},
    widgets::{Clear, Paragraph, Wrap},
    Frame,
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(in crate::tui) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    sidebar: &Sidebar,
    no_color: bool,
    focused: bool,
) {
    draw_at(
        frame,
        area,
        sidebar,
        no_color,
        focused,
        sidebar.draw_time,
        &jiff::tz::TimeZone::system(),
    );
}

pub(in crate::tui) fn draw_at(
    frame: &mut Frame<'_>,
    area: Rect,
    sidebar: &Sidebar,
    no_color: bool,
    focused: bool,
    now: i64,
    zone: &jiff::tz::TimeZone,
) {
    if area.is_empty() {
        return;
    }
    frame.render_widget(Clear, area);
    let base = style(no_color, TEXT, SIDEBAR);
    let active = theme::selected(no_color);
    let section = SECTIONS
        .iter()
        .position(|s| *s == sidebar.scope)
        .unwrap_or(2);
    frame.render_widget(
        widgets::titled_pane(
            area.width,
            SECTION_LABELS[section],
            "",
            None,
            SIDEBAR,
            TEXT,
            focused,
            no_color,
        ),
        area,
    );
    let g = RailGeometry::calculate(area);
    let selected = focused && sidebar.action_focused == Some(0);
    frame.render_widget(
        Paragraph::new(action_line("+ New chat", "^N", g.new_chat.width, no_color)).style(
            if selected {
                active.add_modifier(Modifier::UNDERLINED)
            } else {
                base
            },
        ),
        g.new_chat,
    );
    if selected && !g.new_chat.is_empty() {
        frame.set_cursor_position((g.new_chat.x, g.new_chat.y));
    }
    for (index, label) in ["Bots", "Projects", "Chats"].into_iter().enumerate() {
        let selected = sidebar.scope == SECTIONS[index];
        frame.render_widget(
            Paragraph::new(label)
                .alignment(Alignment::Center)
                .style(if selected {
                    if focused && sidebar.tabs_focused {
                        active.add_modifier(Modifier::UNDERLINED)
                    } else {
                        active
                    }
                } else {
                    style(no_color, MUTED, theme::PANEL)
                }),
            g.sections[index],
        );
        if selected && focused && sidebar.tabs_focused && !g.sections[index].is_empty() {
            frame.set_cursor_position((g.sections[index].x, g.sections[index].y));
        }
    }
    if let Some(title) = &sidebar.group_title {
        let crumb = Rect::new(
            g.rows.x,
            g.rows.y.saturating_sub(1),
            g.rows.width,
            u16::from(g.rows.y > g.sections[0].bottom()),
        );
        frame.render_widget(
            Paragraph::new(widgets::fit_text(
                &format!("Projects / {}", crate::render::display_text(title)),
                crumb.width as usize,
            ))
            .style(base),
            crumb,
        );
    }
    let focused = focused && !sidebar.tabs_focused && sidebar.action_focused.is_none();
    let rows = sidebar.palette.rows();
    let projection = sidebar.palette.projection(&rows);
    let query = projection.as_ref().map_or("", |p| p.query);
    let query_text = query_tail(
        &crate::render::display_text(query),
        g.query.width.saturating_sub(1) as usize,
    );
    if query.is_empty() {
        frame.render_widget(
            Paragraph::new(action_line("› Search", "^F", g.search.width, no_color)).style(base),
            g.search,
        );
    } else {
        frame.render_widget(
            Paragraph::new(format!("› {query_text}")).style(style(no_color, TEXT, INPUT)),
            g.search,
        );
    }
    let bots = sidebar.scope == crate::tui::palette::PickerScope::Bots;
    let row_height = if bots { 2 } else { 1 };
    let mut notice_y = g.rows.y;
    for (offset, day, index) in sidebar.row_slots_in(g.rows.height, now, zone) {
        if let Some(day) = day {
            let area = Rect::new(
                g.rows.x + 1,
                g.rows.y + offset,
                g.rows.width.saturating_sub(2),
                1,
            );
            let label = widgets::fit_text(day, area.width as usize);
            let rule = (area.width as usize).saturating_sub(label.width() + 1);
            frame.render_widget(
                Paragraph::new(Line::from(vec![
                    Span::styled(label, style(no_color, MUTED, SIDEBAR)),
                    Span::styled(
                        format!(" {}", "─".repeat(rule)),
                        style(no_color, LINE, SIDEBAR),
                    ),
                ])),
                area,
            );
        }
        let y = g.rows.y + offset + u16::from(day.is_some());
        notice_y = y + row_height;
        let row = &rows[index];
        let selected = projection.as_ref().is_some_and(|p| p.selected == index);
        let prefix = if selected { "▌ " } else { "  " };
        let chat_id = sidebar.palette.sidebar_chat_id(index).or_else(|| {
            sidebar
                .palette
                .sidebar_bot_id(index)
                .and_then(|id| sidebar.bot_chats.get(id).copied())
        });
        let metadata = chat_id.and_then(|id| sidebar.chats.get(&id));
        use kanto_frontend_shared::presentation::row_status::RowStatus;
        let status = chat_id.map_or(RowStatus::Idle, |id| sidebar.status_for(id));
        let glyph = sidebar.glyph(status);
        let when = metadata
            .filter(|_| status != RowStatus::Working)
            .map_or_else(String::new, |chat| {
                let at = parse_timestamp(&chat.summary.updated_at);
                if let Some(date) = at
                    .filter(|&at| at > 0 && now.saturating_sub(at) >= 7 * 86_400)
                    .and_then(|at| local_date(at, zone))
                {
                    date.strftime("%b %-d").to_string()
                } else {
                    relative_time(at, now)
                }
            });
        let width = g.rows.width.saturating_sub(2) as usize;
        let mark = if glyph != ' ' && width >= 3 {
            glyph.to_string()
        } else {
            String::new()
        };
        let when = if when.width() + mark.width() + 3 <= width {
            when
        } else {
            String::new()
        };
        let suffix = mark.width() + when.width() + usize::from(!when.is_empty());
        let title_width = width.saturating_sub(suffix + usize::from(suffix > 0));
        let label = widgets::fit_text(&crate::render::display_text(row.label), title_width);
        let padding = if suffix == 0 {
            0
        } else {
            width - suffix - label.width()
        };
        frame.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(
                    prefix,
                    style(
                        no_color,
                        if selected { ACCENT } else { MUTED },
                        if selected { theme::SELECTED } else { SIDEBAR },
                    ),
                ),
                Span::raw(label),
                Span::raw(" ".repeat(padding)),
                Span::styled(
                    mark,
                    theme::color(no_color, super::shell::row_status_tone(status)),
                ),
                Span::styled(
                    if when.is_empty() {
                        when
                    } else {
                        format!(" {when}")
                    },
                    theme::color(no_color, MUTED),
                ),
            ]))
            .style(if selected {
                active
            } else {
                style(
                    no_color,
                    if row.available { SECONDARY } else { MUTED },
                    SIDEBAR,
                )
            }),
            Rect::new(g.rows.x, y, g.rows.width, 1),
        );
        if bots {
            frame.render_widget(
                Paragraph::new(format!(
                    "  {}",
                    widgets::fit_text(
                        &crate::render::display_text(metadata.map_or("No chats yet", |chat| {
                            match status {
                                RowStatus::Idle | RowStatus::Done => chat.summary.title.as_str(),
                                status => status.label(),
                            }
                        })),
                        g.rows.width.saturating_sub(2) as usize,
                    )
                ))
                .style(if selected {
                    active.patch(theme::color(no_color, MUTED))
                } else {
                    style(no_color, MUTED, SIDEBAR)
                }),
                Rect::new(g.rows.x, y + 1, g.rows.width, 1),
            );
        }
    }
    if notice_y > g.rows.y {
        notice_y = (notice_y + 1).min(g.status.y);
    }
    let status_area = Rect::new(
        g.status.x,
        notice_y,
        g.status.width,
        g.status.bottom().saturating_sub(notice_y),
    );
    let status = sidebar.status();
    frame.render_widget(
        Paragraph::new(crate::render::display_text(status))
            .style(style(
                no_color,
                theme::action_notice_color(status, MUTED),
                SIDEBAR,
            ))
            .wrap(Wrap { trim: true }),
        status_area,
    );
    let mut hints = Vec::new();
    if !sidebar.back.is_empty() && g.back.width >= 6 {
        hints.push(("‹ Back", 0));
    }
    hints.extend([("↑↓ move", 3), ("Enter open", 2)]);
    if sidebar.palette.has_next() {
        hints.push(("Ctrl+↓ more", 1));
    }
    if sidebar.back.is_empty() {
        hints.extend([("Ctrl+→ chat", 3), ("F6 next", 3)]);
    }
    frame.render_widget(
        Paragraph::new(
            widgets::hint_footer(&hints, g.help.width, no_color)
                .style(style(no_color, MUTED, SIDEBAR)),
        ),
        g.help,
    );
    if focused && !g.query.is_empty() {
        frame.set_cursor_position((
            if query.is_empty() {
                g.search.x
            } else {
                g.query.x + query_text.width() as u16
            },
            g.query.y,
        ));
    }
}

fn action_line(label: &str, key: &str, width: u16, no_color: bool) -> Line<'static> {
    let width = usize::from(width);
    if label.width() + key.width() + 2 > width {
        return Line::raw(widgets::fit_text(label, width));
    }
    Line::from(vec![
        Span::raw(label.to_owned()),
        Span::styled(
            format!(
                "{}{key} ",
                " ".repeat(width - label.width() - key.width() - 1)
            ),
            style(no_color, MUTED, SIDEBAR),
        ),
    ])
}

fn query_tail(text: &str, width: usize) -> String {
    let mut start = text.len();
    let mut used = 0;
    for (offset, cluster) in text.grapheme_indices(true).rev() {
        if used + cluster.width() > width {
            break;
        }
        start = offset;
        used += cluster.width();
    }
    text[start..].into()
}
