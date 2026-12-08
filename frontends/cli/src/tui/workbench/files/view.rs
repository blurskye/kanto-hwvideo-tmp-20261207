//! Cell-native explorer chrome; the workspace owns its only outer border.
use super::*;

pub(super) fn editor_area(area: Rect, browser: &Browser) -> Rect {
    const MIN_EDITOR: u16 = 40;
    const MIN_TREE: u16 = 28;
    if area.width >= MIN_TREE + MIN_EDITOR + 1 {
        let tree = browser
            .width
            .clamp(MIN_TREE, 60)
            .min(area.width - MIN_EDITOR - 1);
        Rect::new(
            area.x + tree + 1,
            area.y,
            area.width - tree - 1,
            area.height,
        )
    } else if browser.focused {
        Rect::new(area.x, area.y, 0, area.height)
    } else {
        area
    }
}
pub(super) fn draw_browser(
    frame: &mut Frame<'_>,
    area: Rect,
    browser: &Browser,
    notice: &str,
    no_color: bool,
    focused: bool,
) {
    if area.is_empty() {
        return;
    }
    let active = focused && browser.focused;
    let muted = theme::style(no_color, theme::MUTED, theme::PANEL);
    let footer = u16::from(area.height >= 3);
    let notice = if notice.is_empty() {
        browser.error.as_deref()
    } else {
        Some(notice)
    };
    let summary = browser.listing_summary();
    let footer_summary = summary.as_deref().filter(|text| {
        footer > 0
            && notice.is_none()
            && unicode_width::UnicodeWidthStr::width(*text) <= usize::from(area.width)
    });
    let row_summary = if footer_summary.is_none() {
        summary.as_deref()
    } else {
        None
    };
    let rows = browser.rows();
    // The actual root is the sticky Files header, not a second '/' row below an
    // internal project ID. Home/collapse/expand keep their original identities.
    draw_row(
        frame,
        Rect::new(area.x, area.y, area.width, 1),
        browser,
        &rows[0],
        row_summary,
        no_color,
        active,
    );
    let children = &rows[1..];
    let height = usize::from(area.height.saturating_sub(1 + footer));
    let top = browser.viewport_top(height);
    for (screen, row) in children.iter().skip(top).take(height).enumerate() {
        draw_row(
            frame,
            Rect::new(area.x, area.y + 1 + screen as u16, area.width, 1),
            browser,
            row,
            row_summary,
            no_color,
            active,
        );
    }
    if footer == 0 {
        return;
    }
    let hints: &[(&str, u8)] = if active && browser.has_next_page() {
        &[("m next page", 0), ("Enter open", 1), ("← parent", 2)]
    } else if active {
        &[("Enter open", 0), ("← parent", 1)]
    } else {
        &[("Ctrl+E focus", 0)]
    };
    let footer_area = Rect::new(area.x, area.bottom() - 1, area.width, 1);
    if let Some(notice) = notice.or(footer_summary) {
        frame.render_widget(
            Paragraph::new(crate::render::display_text(notice)).style(muted),
            footer_area,
        );
    } else {
        frame.render_widget(
            crate::tui::widgets::hint_footer(hints, area.width, no_color),
            footer_area,
        );
    }
}

fn draw_row(
    frame: &mut Frame<'_>,
    area: Rect,
    browser: &Browser,
    row: &tree::Row,
    summary: Option<&str>,
    no_color: bool,
    active: bool,
) {
    let selected = row.kind.is_some() && row.path == browser.selected;
    let root = row.kind == Some(EntryKind::Directory) && row.path.is_empty();
    let foreground = match row.kind {
        Some(EntryKind::Symlink | EntryKind::Other) => theme::ORANGE,
        None => theme::MUTED,
        _ => theme::TEXT,
    };
    let mut style = if selected && active {
        theme::selected(no_color)
    } else if selected && no_color {
        theme::style(true, foreground, theme::PANEL).add_modifier(Modifier::REVERSED)
    } else {
        theme::style(
            no_color,
            foreground,
            if selected {
                theme::RAISED
            } else {
                theme::PANEL
            },
        )
    };
    if root || row.kind == Some(EntryKind::Directory) {
        style = style.add_modifier(Modifier::BOLD);
    }
    let marker = match row.kind {
        Some(EntryKind::Directory) if browser.expanded(&row.path) => " ",
        Some(EntryKind::Directory) => " ",
        Some(EntryKind::File) => " ",
        Some(EntryKind::Symlink) => "↗ ",
        Some(EntryKind::Other) => "! ",
        None => "",
    };
    let width = usize::from(area.width);
    let marker_width = unicode_width::UnicodeWidthStr::width(marker);
    // Leave a cell for the folder name besides its marker and the separating space.
    let summary = summary
        .filter(|_| selected)
        .map(|text| tab_label(text, width.saturating_sub(marker_width + 3)))
        .filter(|text| !text.is_empty())
        .map_or_else(String::new, |text| format!(" {text}"));
    let summary_width = unicode_width::UnicodeWidthStr::width(summary.as_str());
    let budget = width.saturating_sub(summary_width + 12);
    let ancestry = if row.depth.saturating_mul(2) > budget && budget > 0 {
        format!("…{}", " ".repeat(budget - 1))
    } else if budget > 0 {
        row.guides.clone()
    } else {
        String::new()
    };
    let prefix = format!(" {ancestry}{marker}");
    let cells = unicode_width::UnicodeWidthStr::width(prefix.as_str());
    let name = if root { "Explorer" } else { &row.name };
    let label = tab_label(name, width.saturating_sub(cells + summary_width));
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                prefix,
                ratatui::style::Style::default().fg(theme::color(no_color, theme::MUTED)),
            ),
            Span::raw(label),
            Span::raw(summary),
        ]))
        .style(style),
        area,
    );
    if selected && active {
        frame.set_cursor_position((area.x + (cells as u16).min(area.width - 1), area.y));
    }
}
