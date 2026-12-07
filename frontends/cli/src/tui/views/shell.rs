//! The actual home/active shell, also rendered by TestBackend. No effects here.
use super::super::projection::*;
use ratatui::layout::{Alignment, Rect};
use ratatui::style::Modifier;
#[cfg(test)]
use ratatui::style::Style;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use ratatui::Frame;
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

use crate::tui::theme::{
    self, style, ACCENT, BG, GROUND, MUTED, PURPLE, RAISED, TAB_ACTIVE, TAB_STRIP, TEXT,
};
use crate::tui::{
    events::TabId,
    todo_list,
    widgets::{self, fit_text},
};
use kanto_frontend_shared::presentation::row_status::RowStatus;

pub(crate) fn draw(frame: &mut Frame<'_>, p: &ShellProjection<'_>) -> RenderFeedback {
    draw_canvas(frame, frame.area(), p.no_color);
    let g = shell_geometry(frame.area(), p, true);
    draw_tabs(frame, g.tabs, p, false, |_| None);
    let feedback = draw_body(frame, g, p);
    if let Some(overlay) = p.overlay {
        draw_overlay(frame, g.overlay, overlay, p.no_color);
    }
    feedback
}

pub(crate) fn draw_canvas(frame: &mut Frame<'_>, area: Rect, no_color: bool) {
    frame.render_widget(Block::default().style(style(no_color, TEXT, GROUND)), area);
}

/// Same chat renderer in a workspace-constrained area; no duplicate global tabs.
#[cfg(test)]
pub(crate) fn draw_content(
    frame: &mut Frame<'_>,
    area: Rect,
    p: &ShellProjection<'_>,
) -> RenderFeedback {
    draw_body(frame, shell_geometry(area, p, false), p)
}

pub(in crate::tui) fn shell_geometry(
    area: Rect,
    p: &ShellProjection<'_>,
    tabs: bool,
) -> ShellGeometry {
    shell_geometry_with_bar(area, p, tabs, 0).0
}

pub(in crate::tui) fn shell_geometry_with_bar(
    area: Rect,
    p: &ShellProjection<'_>,
    tabs: bool,
    bar_rows: u16,
) -> (ShellGeometry, Rect) {
    let width = area
        .width
        .saturating_sub(if area.width >= 5 { 4 } else { 0 });
    let rows = if p.question.is_some() {
        question_lines(p, width).0.len() as u16
    } else {
        p.editor.viewport(width, 6).lines.len() as u16
    };
    let notice = notice_height(p);
    let reserved = bar_rows.min(area.height.saturating_sub(9));
    let mut g = ShellGeometry::layout(area, p.mode, tabs, notice + reserved, rows.max(1));
    let actual = g
        .composer
        .y
        .saturating_sub(g.notice.y)
        .saturating_sub(notice)
        .min(reserved);
    let bar = Rect::new(g.notice.x, g.notice.y, g.notice.width, actual);
    g.notice.y = bar.bottom();
    g.notice.height = (notice.min(1)).min(g.composer.y.saturating_sub(g.notice.y));
    (g, bar)
}

pub(in crate::tui) fn draw_body(
    frame: &mut Frame<'_>,
    mut g: ShellGeometry,
    p: &ShellProjection<'_>,
) -> RenderFeedback {
    if p.mode == ShellMode::Active && !g.chat_frame.is_empty() {
        let title = crate::render::display_text(p.title);
        let project = if p.project.is_empty() {
            String::new()
        } else {
            format!(" · {}", crate::render::display_text(p.project))
        };
        let usage = p
            .usage
            .map(|(used, max)| format!("{} / {}", tokens(used), tokens(max)));
        let focused = p.focus == FocusTarget::Transcript && p.overlay.is_none();
        if g.chat_frame.width >= 3 && g.chat_frame.height >= 3 {
            frame.render_widget(
                widgets::titled_pane(
                    g.chat_frame.width,
                    &title,
                    &project,
                    usage.as_deref(),
                    BG,
                    TEXT,
                    focused,
                    p.no_color,
                ),
                g.chat_frame,
            );
        } else {
            frame.render_widget(
                Block::new().style(style(p.no_color, TEXT, BG)),
                g.chat_frame,
            );
        }
    }
    let pinned = carve_pinned(&mut g, p);
    draw_branding(frame, g.branding, p.no_color);
    let (reading, blocks, copy_hits) = draw_transcript(frame, g, p);
    draw_pinned(frame, pinned, p);
    draw_notice(frame, g.notice, p);
    let question_view = draw_composer(frame, g, p);
    RenderFeedback {
        geometry: g,
        overlay_rows: 0,
        question_view,
        agent_numbers: 0,
        editor_width: g.editor.width,
        reading,
        blocks,
        copy_hits,
    }
}

pub(in crate::tui) fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        _ if n % 1000 == 0 => format!("{}k", n / 1000),
        _ => format!("{:.1}k", n as f64 / 1000.0),
    }
}

pub(crate) fn draw_status(frame: &mut Frame<'_>, area: Rect, p: &ShellProjection<'_>, unix: i64) {
    let minutes = unix.div_euclid(60).rem_euclid(1440);
    let time = format!("{}:{:02}", minutes / 60, minutes % 60);
    let percent = p
        .usage
        .map(|(used, max)| used.saturating_mul(100) / max.max(1));
    let project = crate::render::display_text(p.project);
    frame.render_widget(
        Paragraph::new(widgets::status_line(
            p.status_mode,
            &project,
            p.running_count,
            percent,
            &time,
            area.width,
            p.no_color,
        )),
        area,
    );
}

pub(crate) fn draw_navigation_toggle(
    frame: &mut Frame<'_>,
    area: Rect,
    open: bool,
    no_color: bool,
) {
    if area.is_empty() {
        return;
    }
    frame.render_widget(
        Paragraph::new(Line::from(vec![
            Span::styled(
                if area.width >= 10 { " ◆ kanto " } else { "" },
                style(no_color, ACCENT, TAB_STRIP).bold(),
            ),
            Span::styled(
                "≡",
                style(no_color, if open { ACCENT } else { MUTED }, TAB_STRIP),
            ),
        ])),
        area,
    );
}

pub(super) fn row_status_tone(status: RowStatus) -> ratatui::style::Color {
    match status {
        RowStatus::Ask | RowStatus::Question => theme::ORANGE,
        RowStatus::Limited | RowStatus::Idle => MUTED,
        RowStatus::Working => theme::PURPLE,
        RowStatus::Failed => theme::RED,
        RowStatus::Done => ACCENT,
    }
}

pub(crate) fn draw_tabs(
    frame: &mut Frame<'_>,
    area: Rect,
    p: &ShellProjection<'_>,
    machine_focused: bool,
    row_status: impl Fn(TabId) -> Option<(RowStatus, char)>,
) {
    if area.is_empty() {
        return;
    }
    frame.render_widget(
        Block::default().style(style(p.no_color, MUTED, TAB_STRIP)),
        area,
    );
    let quiet = style(p.no_color, MUTED, TAB_STRIP);
    let mut room = area.width;
    let machine = crate::render::display_text(p.machine);
    if let Some(hit) = crate::tui::sidebar::machine_tab(area, &machine) {
        room -= hit.width + 2;
        let paint = if machine_focused {
            theme::selected(p.no_color).add_modifier(Modifier::UNDERLINED)
        } else {
            style(p.no_color, theme::SECONDARY, TAB_STRIP)
        };
        frame.render_widget(
            Span::styled(fit_text(&machine, hit.width as usize), paint),
            hit,
        );
        if machine_focused {
            frame.set_cursor_position((hit.x, hit.y));
        }
    }
    let add_width = if room >= 5 { 3 } else { 0 };
    room -= add_width;
    let capacity = (room / 18).max(1) as usize;
    let selected = p.tabs.iter().position(|tab| tab.selected).unwrap_or(0);
    let first = selected.saturating_sub(capacity.saturating_sub(1));
    let visible = p.tabs.len().saturating_sub(first).min(capacity).max(1);
    let after = first + visible < p.tabs.len();
    let before = first > 0 && room >= 7;
    let after = after && room >= 9;
    let mut x = area.x;
    if before {
        frame.render_widget(Span::styled("‹ ", quiet), Rect::new(x, area.y, 2, 1));
        x += 2;
    }
    let slot = (room.saturating_sub(2 * (u16::from(before) + u16::from(after))) / visible as u16)
        .clamp(1, 34);
    for tab in p.tabs.iter().skip(first).take(capacity) {
        let base = if tab.selected {
            if p.no_color {
                theme::selected(true)
            } else {
                style(false, TEXT, TAB_ACTIVE).bold()
            }
        } else {
            quiet
        };
        let status = row_status(tab.id);
        let (dot, tone) = match status {
            Some((status, glyph)) if glyph != ' ' => (glyph, row_status_tone(status)),
            _ => match tab.indicator {
                "starting" if status.is_none() => ('◐', theme::PURPLE),
                "dirty" => ('•', MUTED),
                "unconfirmed" | "unconfirmed operation" => ('!', theme::RED),
                _ => (' ', MUTED),
            },
        };
        let title = crate::render::display_text(tab.title);
        let prefix = if slot < 4 {
            ""
        } else if tab.selected {
            "▎"
        } else {
            " "
        };
        let tail = if dot == ' ' {
            0
        } else if slot >= 4 {
            2
        } else {
            1
        };
        let title = fit_text(
            &title,
            (slot as usize).saturating_sub(prefix.width() + tail),
        );
        let visible_dot = match tail {
            2 => format!(" {dot}"),
            1 => dot.to_string(),
            _ => String::new(),
        };
        let width = (prefix.width() + title.width() + visible_dot.width()).max(1) as u16;
        let line = Line::from(vec![
            Span::styled(prefix, base.fg(theme::color(p.no_color, ACCENT))),
            Span::styled(title, base),
            Span::styled(visible_dot, base.fg(theme::color(p.no_color, tone))),
        ]);
        frame.render_widget(
            Paragraph::new(line).style(base),
            Rect::new(x, area.y, width, 1),
        );
        x += (width + 1).min(slot);
    }
    if after && x + 2 <= area.right() {
        frame.render_widget(Span::styled(" ›", quiet), Rect::new(x, area.y, 2, 1));
        x += 2;
    }
    if add_width > 0 && x + add_width <= area.right() {
        frame.render_widget(
            Span::styled(" + ", quiet),
            Rect::new(x, area.y, add_width, 1),
        );
    }
}

pub(crate) struct VisualRow {
    pub source: SourceAnchor,
    /// A split diff paints two independent source cells in one terminal row.
    /// Either side must resolve here after resize, without retargeting a call.
    pub aliases: Vec<SourceAnchor>,
    /// Padding/gutter decoration inherits a source but is not its navigation target.
    pub padding: bool,
    /// Typed user surface identity, independent of color and source text.
    pub user_inset: bool,
    pub line: Line<'static>,
    pub copy_columns: Option<std::ops::Range<u16>>,
}

/// Styled grapheme wrapping with one source identity per visual row. This is
/// used for both row measurement and drawing; no logical/Paragraph offset mix
/// and no u16 scroll ceiling. Source content is never truncated to the viewport.
pub(crate) fn wrap_source_lines(lines: &[SourceLine], width: u16) -> Vec<VisualRow> {
    use crate::tui::widgets::Card;
    if width == 0 {
        return Vec::new();
    }
    if !lines
        .iter()
        .any(|line| matches!(line.layout, SourceLayout::CardTop { .. }))
    {
        return wrap_rows(lines, width);
    }
    let mut card: Option<Card> = None;
    let mut rows = Vec::new();
    for source in lines {
        let decoration = match &source.layout {
            SourceLayout::CardTop { trailing, tone } => {
                let new = Card::new(width.into(), *tone, source.line.style.fg.is_some());
                card = Some(new);
                let (line, columns) = new.rule(source.line.clone(), trailing, true);
                let copy_columns = if matches!(tone, CardTone::Code) {
                    columns
                } else {
                    None
                };
                Some((line, false, copy_columns))
            }
            SourceLayout::CardBottom => card.take().map(|card| {
                let (line, _) = card.rule(Line::default(), &Line::default(), false);
                (line, true, None)
            }),
            _ => None,
        };
        if let Some((line, padding, copy_columns)) = decoration {
            rows.push(VisualRow {
                source: source.anchor,
                aliases: Vec::new(),
                padding,
                user_inset: false,
                line,
                copy_columns,
            });
        } else if !matches!(source.layout, SourceLayout::CardBottom) {
            let mut wrapped = wrap_rows(
                std::slice::from_ref(source),
                card.map_or(width, Card::inner_width),
            );
            if let Some(card) = card {
                for row in &mut wrapped {
                    row.line = card.body(std::mem::take(&mut row.line));
                }
            }
            rows.extend(wrapped);
        }
    }
    rows
}

fn wrap_rows(lines: &[SourceLine], width: u16) -> Vec<VisualRow> {
    let width = width as usize;
    let mut rows = Vec::new();
    for source in lines {
        if matches!(source.layout, SourceLayout::CardBottom) {
            continue;
        }
        if let SourceLayout::UserHeader { trailing } = &source.layout {
            let inner = width - user_left_inset(width as u16) as usize;
            let right_padding = usize::from(inner > 1);
            rows.push(VisualRow {
                source: source.anchor,
                aliases: Vec::new(),
                padding: true,
                user_inset: true,
                copy_columns: None,
                line: crate::tui::widgets::trailing_line(
                    source.line.clone(),
                    trailing,
                    inner - right_padding,
                    1,
                    " ",
                ),
            });
            continue;
        }
        if let SourceLayout::UserText { .. } = source.layout {
            let mut plain = source.clone();
            plain.layout = SourceLayout::Plain;
            let inner = width as u16 - user_left_inset(width as u16);
            let mut body = wrap_rows(&[plain], inner);
            for row in &mut body {
                row.user_inset = true;
            }
            rows.extend(body);
            continue;
        }
        if !matches!(source.layout, SourceLayout::Plain) {
            rows.extend(super::tool::wrap(source, width as u16));
            continue;
        }
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut cells = 0usize;
        let mut byte = source.anchor.byte;
        let mut row_anchor = source.anchor;
        // Just after the row's last space: (span index, byte length in that
        // span, cells, source byte). Prose wraps there instead of mid-word.
        let mut soft_break: Option<(usize, usize, usize, usize)> = None;
        for span in &source.line.spans {
            for grapheme in span.content.graphemes(true) {
                let mut count = if grapheme == "\t" {
                    4 - cells % 4
                } else {
                    grapheme.width()
                };
                if cells > 0 && cells.saturating_add(count) > width {
                    let mut next = Vec::new();
                    let mut next_byte = byte;
                    if let Some((index, len, at_cells, at_byte)) = soft_break.take() {
                        next = spans.split_off(index);
                        let head = next[0].content[..len].to_owned();
                        let tail = next[0].content[len..].to_owned();
                        spans.push(Span::styled(head, next[0].style));
                        next[0].content = tail.into();
                        if next[0].content.is_empty() {
                            next.remove(0);
                        }
                        cells -= at_cells;
                        next_byte = at_byte;
                    } else {
                        cells = 0;
                    }
                    rows.push(VisualRow {
                        source: row_anchor,
                        aliases: Vec::new(),
                        padding: false,
                        user_inset: false,
                        copy_columns: None,
                        line: Line::from(std::mem::replace(&mut spans, next))
                            .style(source.line.style),
                    });
                    row_anchor = SourceAnchor {
                        byte: next_byte,
                        ..source.anchor
                    };
                    // A word longer than the row still breaks where it must.
                    if cells > 0 && cells.saturating_add(count) > width {
                        rows.push(VisualRow {
                            source: row_anchor,
                            aliases: Vec::new(),
                            padding: false,
                            user_inset: false,
                            copy_columns: None,
                            line: Line::from(std::mem::take(&mut spans)).style(source.line.style),
                        });
                        cells = 0;
                        row_anchor = SourceAnchor {
                            byte,
                            ..source.anchor
                        };
                    }
                    if grapheme == "\t" {
                        count = 4 - cells % 4;
                    }
                }
                // Borrow ordinary graphemes and append adjacent equal styles;
                // one String/Span per grapheme needlessly amplified each redraw.
                let text = if count > width {
                    std::borrow::Cow::Borrowed("�")
                } else if grapheme == "\t" {
                    std::borrow::Cow::Owned(" ".repeat(count.min(width)))
                } else {
                    std::borrow::Cow::Borrowed(grapheme)
                };
                if let Some(previous) = spans
                    .last_mut()
                    .filter(|previous| previous.style == span.style)
                {
                    previous.content.to_mut().push_str(&text);
                } else {
                    spans.push(Span::styled(text.into_owned(), span.style));
                }
                cells += count.min(width);
                byte += grapheme.len();
                if grapheme == " " {
                    let len = spans.last().map_or(0, |span| span.content.len());
                    soft_break = Some((spans.len() - 1, len, cells, byte));
                } else if grapheme == "\t" {
                    // Tab stops depend on the column, so never carry one over.
                    soft_break = None;
                }
            }
        }
        rows.push(VisualRow {
            source: row_anchor,
            aliases: Vec::new(),
            padding: false,
            user_inset: false,
            copy_columns: None,
            line: Line::from(spans).style(source.line.style),
        });
    }
    rows
}

fn anchor_row(rows: &[VisualRow], source: SourceAnchor) -> usize {
    rows.iter()
        .enumerate()
        .rev()
        .find(|(_, row)| {
            !row.padding
                && std::iter::once(&row.source)
                    .chain(&row.aliases)
                    .any(|anchor| {
                        anchor.block == source.block
                            && anchor.line == source.line
                            && anchor.byte <= source.byte
                    })
        })
        .map(|(index, _)| index)
        .unwrap_or_else(|| {
            // A removed/collapsed source resolves toward its surviving block, not
            // automatically to latest. The transcript owner supplies canonical IDs.
            rows.iter()
                .position(|row| {
                    !row.padding
                        && (row.source.block, row.source.line) >= (source.block, source.line)
                })
                .unwrap_or(0)
        })
}

pub(crate) fn transcript_viewport(
    rows: &[VisualRow],
    height: u16,
    reading: ReadingPosition,
    scroll_rows: isize,
) -> (usize, ReadingPosition) {
    if rows.is_empty() || height == 0 {
        return (0, reading);
    }
    let bottom = rows.len().saturating_sub(height as usize);
    // Nothing sits above the viewport, so nothing can scroll: the newest rows stay in view.
    if bottom == 0 {
        return (0, ReadingPosition::FollowLatest);
    }
    let start = match reading {
        ReadingPosition::FollowLatest => bottom,
        ReadingPosition::Anchored {
            source,
            viewport_row,
        } => anchor_row(rows, source)
            .saturating_sub(viewport_row as usize)
            .min(bottom),
    };
    let moved = start.saturating_add_signed(scroll_rows).min(bottom);
    if scroll_rows > 0 && moved == bottom {
        return (moved, ReadingPosition::FollowLatest);
    }
    if scroll_rows == 0 {
        return (moved, reading);
    }
    // Preserve scroll position on breathing room/gutters without later resolving
    // their inherited anchor instead of the actual text or copy affordance.
    let target = if rows[moved].padding {
        rows.iter()
            .enumerate()
            .skip(moved)
            .find(|(_, row)| !row.padding)
            .map(|(index, _)| index)
            .unwrap_or(moved)
    } else {
        moved
    };
    (
        moved,
        ReadingPosition::Anchored {
            source: rows[target].source,
            viewport_row: target.saturating_sub(moved).min(u16::MAX as usize) as u16,
        },
    )
}

fn draw_branding(frame: &mut Frame<'_>, area: Rect, no_color: bool) {
    if area.height == 0 {
        return;
    }
    let rows = [
        "█  █  ▄▀▀▄  █▄  █  ▀▀█▀▀  ▄▀▀▄",
        "█▄▀   █▄▄█  █ █ █    █    █  █",
        "█ ▀▄  █  █  █  ▀█    █    ▀▄▄▀",
    ];
    frame.render_widget(
        Paragraph::new(
            rows.into_iter()
                .map(|row| Line::from(Span::styled(row, style(no_color, ACCENT, GROUND))))
                .collect::<Vec<_>>(),
        )
        .alignment(Alignment::Center),
        area,
    );
}

fn user_left_inset(width: u16) -> u16 {
    if width >= 12 {
        2
    } else {
        u16::from(width >= 2)
    }
}
fn draw_rows(
    frame: &mut Frame<'_>,
    area: Rect,
    user_surface: Rect,
    rows: impl Iterator<Item = VisualRow>,
    cover: Rect,
    no_color: bool,
) {
    if area.is_empty() {
        return;
    }
    for (i, mut row) in rows.take(area.height as usize).enumerate() {
        let strip = Rect::new(area.x, area.y + i as u16, area.width, 1);
        let inset = if row.user_inset {
            user_left_inset(strip.width)
        } else {
            0
        };
        let content = Rect::new(strip.x + inset, strip.y, strip.width - inset, 1);
        // Avoid leaving the band's fill floating beside an opaque picker.
        let covered = cover.x <= strip.x
            && strip.x < cover.right()
            && cover.y <= strip.y
            && strip.y < cover.bottom();
        let background = if row.user_inset {
            if covered {
                BG
            } else {
                RAISED
            }
        } else {
            row.line.style.bg.unwrap_or(BG)
        };
        if row.user_inset || row.line.style.bg.is_some() {
            let painted = if row.user_inset {
                strip.intersection(user_surface)
            } else {
                strip
            };
            frame.render_widget(
                Block::default().style(style(no_color, TEXT, background)),
                painted,
            );
        }
        if row.user_inset && inset >= 2 {
            frame.render_widget(
                Paragraph::new("▌").style(style(no_color, ACCENT, RAISED)),
                Rect::new(area.x, content.y, 1, 1),
            );
        }
        if no_color {
            row.line.style.fg = None;
            row.line.style.bg = None;
            for span in &mut row.line.spans {
                span.style.fg = None;
                span.style.bg = None;
            }
        }
        frame.render_widget(
            Paragraph::new(row.line).style(style(no_color, TEXT, background)),
            content,
        );
    }
}
/// A short bar in the left margin beside items that just arrived. It turns
/// dim, then disappears, so nothing changes once the transcript is idle.
fn draw_fresh(
    frame: &mut Frame<'_>,
    area: Rect,
    blocks: &[Option<SourceAnchor>],
    p: &ShellProjection<'_>,
) {
    if p.fresh.is_empty() || p.no_color || area.width < 12 || area.x == 0 {
        return;
    }
    for (row, block) in blocks.iter().enumerate().take(area.height as usize) {
        let Some(&(_, bright)) = p
            .fresh
            .iter()
            .find(|(id, _)| Some(*id) == block.map(|anchor| anchor.block))
        else {
            continue;
        };
        let color = if bright { theme::ACCENT } else { theme::LINE };
        let cell = &mut frame.buffer_mut()[(area.x - 1, area.y + row as u16)];
        cell.set_symbol("▎");
        cell.set_fg(color);
    }
}
/// Take the bottom of the transcript area for the todo list, never more than a third of it.
fn carve_pinned(g: &mut ShellGeometry, p: &ShellProjection<'_>) -> Rect {
    let wanted = todo_list::lines(p.pinned, p.no_color, todo_list::PREFERRED_ROWS).len();
    let rows = (wanted as u16).min(g.transcript.height / 3);
    g.transcript.height -= rows;
    Rect::new(
        g.transcript.x,
        g.transcript.bottom(),
        g.transcript.width,
        rows,
    )
}
fn draw_pinned(frame: &mut Frame<'_>, area: Rect, p: &ShellProjection<'_>) {
    let inset = user_left_inset(area.width);
    let width = area.width - inset - if area.width >= 12 { inset } else { 0 };
    let rows = todo_list::lines(p.pinned, p.no_color, area.height as usize);
    for (i, line) in rows.into_iter().enumerate() {
        frame.render_widget(
            Paragraph::new(line),
            Rect::new(area.x + inset, area.y + i as u16, width, 1),
        );
    }
}
/// The block shown on each of the `height` rows that start at `start`.
fn painted_blocks(rows: &[VisualRow], start: usize, height: u16) -> Vec<Option<SourceAnchor>> {
    rows.iter()
        .skip(start)
        .take(height as usize)
        .map(|row| (!row.padding).then_some(row.source))
        .collect()
}
fn draw_transcript(
    frame: &mut Frame<'_>,
    g: ShellGeometry,
    p: &ShellProjection<'_>,
) -> (
    ReadingPosition,
    Vec<Option<SourceAnchor>>,
    Vec<(Rect, SourceAnchor)>,
) {
    let area = g.transcript;
    if area.height == 0 || area.width == 0 {
        return (p.reading, Vec::new(), Vec::new());
    }
    let rows = wrap_source_lines(p.transcript, area.width);
    let (start, reading) = transcript_viewport(&rows, area.height, p.reading, p.scroll_rows);
    let visible = rows.len().saturating_sub(start).min(area.height as usize) as u16;
    // Content that fits sits on the bottom rows, so the newest message is right above the band.
    let lead = area.height - visible;
    let mut blocks: Vec<Option<SourceAnchor>> = vec![None; lead as usize];
    blocks.extend(painted_blocks(&rows, start, visible));
    let end = start + visible as usize;
    let copy_hits = rows[start..end]
        .iter()
        .enumerate()
        .filter_map(|(index, row)| {
            let columns = row.copy_columns.as_ref()?;
            Some((
                Rect::new(
                    area.x + columns.start,
                    area.y + lead + index as u16,
                    columns.end - columns.start,
                    1,
                ),
                row.source,
            ))
        })
        .collect();
    let cut_band = |before: usize, after: usize| {
        let (before, after) = (rows.get(before)?, rows.get(after)?);
        (before.user_inset && after.user_inset && before.source.block == after.source.block)
            .then_some(before.source.block)
    };
    let cut_top = start
        .checked_sub(1)
        .and_then(|before| cut_band(before, start));
    let cut_bottom = end.checked_sub(1).and_then(|before| cut_band(before, end));
    let visible_rows = rows
        .into_iter()
        .skip(start)
        .take(visible as usize)
        .map(|mut row| {
            if row.user_inset
                && [cut_top, cut_bottom].contains(&Some(row.source.block))
                && row
                    .line
                    .spans
                    .iter()
                    .all(|span| span.content.trim().is_empty())
            {
                // Keep the scroll position but omit an empty stripe on a clipped band.
                row.user_inset = false;
            }
            row
        });
    draw_rows(
        frame,
        Rect::new(area.x, area.y + lead, area.width, visible),
        g.user_surface,
        visible_rows,
        g.overlay,
        p.no_color,
    );
    draw_fresh(frame, area, &blocks, p);
    (reading, blocks, copy_hits)
}

fn draw_composer(
    frame: &mut Frame<'_>,
    g: ShellGeometry,
    p: &ShellProjection<'_>,
) -> Option<QuestionViewport> {
    frame.render_widget(
        Block::default().style(style(p.no_color, TEXT, RAISED)),
        g.composer,
    );
    if g.composer.width == 0 || g.composer.height == 0 {
        return None;
    }
    let question_view = if p.question.is_some() {
        draw_question(frame, p, g)
    } else {
        draw_prompt(frame, g, p);
        None
    };
    draw_composer_controls(frame, g, p);
    question_view
}

fn draw_prompt(frame: &mut Frame, g: ShellGeometry, p: &ShellProjection<'_>) {
    let viewport = p
        .editor
        .viewport(g.editor.width.max(1), g.editor.height.max(1) as usize);
    let lines = if p.editor.is_empty() {
        vec![Line::from(Span::styled(
            "Ask anything…",
            style(p.no_color, MUTED, RAISED),
        ))]
    } else {
        viewport
            .lines
            .iter()
            .map(|line| Line::from(line.clone()))
            .collect()
    };
    frame.render_widget(
        Paragraph::new(lines).style(style(p.no_color, TEXT, RAISED)),
        g.editor,
    );
    if g.prompt.width > 0 {
        let focused = p.focus == FocusTarget::Composer && p.overlay.is_none();
        let paint = if focused {
            style(p.no_color, ACCENT, RAISED).bold()
        } else {
            style(p.no_color, MUTED, RAISED)
        };
        frame.render_widget(Paragraph::new("›").style(paint), g.prompt);
    }
    if p.focus == FocusTarget::Composer
        && p.overlay.is_none()
        && g.editor.width > 0
        && g.editor.height > 0
    {
        frame.set_cursor_position((
            (g.editor.x + viewport.cursor_column as u16).min(g.editor.right() - 1),
            (g.editor.y + viewport.cursor_row as u16).min(g.editor.bottom() - 1),
        ));
    }
}
fn draw_composer_controls(frame: &mut Frame, g: ShellGeometry, p: &ShellProjection<'_>) {
    if !g.toolbar.is_empty() {
        frame.render_widget(
            Block::new().style(style(p.no_color, TEXT, GROUND)),
            g.toolbar,
        );
        let access = crate::render::display_text(p.access);
        let access_width = if access.width() + 5 <= g.toolbar.width as usize {
            access.width() as u16
        } else {
            0
        };
        let left_width = g
            .toolbar
            .width
            .saturating_sub(access_width + 2 * u16::from(access_width > 0));
        let agent = p.agent.map(crate::render::display_text);
        let model = crate::render::display_text(p.model);
        let effort = p.effort.map(crate::render::display_text);
        let meta = |part: &Option<String>| part.as_ref().map_or(0, |part| part.width() + 3);
        let effort =
            effort.filter(|part| part.width() + 3 + meta(&agent) + 5 <= left_width as usize);
        let agent =
            agent.filter(|part| part.width() + 3 + meta(&effort) + 5 <= left_width as usize);
        let model = fit_text(
            &model,
            (left_width as usize).saturating_sub(meta(&agent) + meta(&effort)),
        );
        let paint = |fg| style(p.no_color, fg, GROUND);
        let mut spans = Vec::new();
        if let Some(agent) = agent {
            spans.push(Span::styled(agent, paint(PURPLE)));
            spans.push(Span::styled(" · ", paint(MUTED)));
        }
        spans.push(Span::styled(model, paint(TEXT).bold()));
        if let Some(effort) = effort {
            spans.push(Span::styled(" · ", paint(MUTED)));
            spans.push(Span::styled(effort, paint(theme::SECONDARY)));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(g.toolbar.x, g.toolbar.y, left_width, 1),
        );
        if access_width > 0 {
            let tone = match p.access {
                "Workspace write" => theme::GREEN,
                "Full access" => theme::RED,
                _ => MUTED,
            };
            frame.render_widget(
                Span::styled(access, paint(tone)),
                Rect::new(
                    g.toolbar.right() - access_width,
                    g.toolbar.y,
                    access_width,
                    1,
                ),
            );
        }
    }
    if !g.hints.is_empty() {
        let mut line = widgets::hint_footer(
            &[("? shortcuts", 0), ("/ commands", 1)],
            g.hints.width,
            p.no_color,
        );
        line.style = style(p.no_color, MUTED, GROUND);
        frame.render_widget(Paragraph::new(line), g.hints);
    }
}

fn question_lines(
    p: &ShellProjection<'_>,
    width: u16,
) -> (Vec<Line<'static>>, Option<(usize, usize)>, usize) {
    use kanto_contracts::runs::questions::QuestionKind;

    let Some(q) = &p.question else {
        return (Vec::new(), None, 0);
    };
    if width == 0 {
        return (Vec::new(), None, 0);
    }
    let surface = |fg| style(p.no_color, fg, RAISED);
    let hint = |label: &'static str| Line::styled(label, surface(MUTED));
    let name = crate::render::display_text(p.agent.unwrap_or("Assistant"));
    let mut head = vec![
        Span::styled(name, surface(PURPLE).bold()),
        Span::styled(" asks", surface(MUTED)),
    ];
    if q.count > 1 {
        head.push(Span::styled(
            format!(" · {} of {}", q.step + 1, q.count),
            surface(MUTED),
        ));
    }
    let dismiss = if q.held {
        Line::default()
    } else {
        hint("Esc Dismiss")
    };
    let mut lines = vec![widgets::trailing_line(
        Line::from(head),
        &dismiss,
        usize::from(width),
        2,
        " ",
    )];
    let wrap = |line: Line<'static>| {
        let source = SourceLine {
            anchor: SourceAnchor {
                block: 0,
                line: 0,
                byte: 0,
            },
            line,
            layout: SourceLayout::Plain,
        };
        wrap_rows(&[source], width).into_iter().map(|row| row.line)
    };
    for header in q.title.into_iter().chain(q.item.header.as_deref()) {
        lines.extend(wrap(Line::styled(
            crate::render::display_text(header),
            surface(MUTED),
        )));
    }
    for line in q.item.question.lines() {
        lines.extend(wrap(Line::styled(
            crate::render::display_text(line),
            surface(TEXT),
        )));
    }
    let mut cursor = None;
    let choices_start = lines.len();
    let mut selected_row = choices_start;
    if let Some(editor) = q.answer {
        let controls = if q.held {
            ""
        } else if q.item.kind == QuestionKind::Choice || q.step > 0 {
            "Shift+Tab Back  Enter Send"
        } else {
            "Enter Send"
        };
        let width = usize::from(width);
        let field_width = if !controls.is_empty() && controls.width() + 2 < width {
            width - controls.width() - 2
        } else {
            width
        };
        let editor = editor.filter(|editor| !editor.is_empty());
        let (text, column) = editor.map_or_else(
            || ("Your answer".into(), 0),
            |editor| widgets::field_view(editor.text(), editor.cursor_byte(), field_width),
        );
        let field = Line::styled(text, surface(if editor.is_some() { TEXT } else { MUTED }));
        cursor = Some((column, lines.len()));
        lines.push(widgets::trailing_line(
            field,
            &hint(controls),
            width,
            2,
            " ",
        ));
    } else if q.item.kind == QuestionKind::Checkbox {
        let label = if q.checked { "[x] Yes" } else { "[ ] Yes" };
        let line = Line::styled(label, surface(TEXT));
        let width = usize::from(width);
        let controls: &[&str] = if q.held {
            &[]
        } else if q.step > 0 {
            &[
                "Shift+Tab Back  Space  Enter Send",
                "⇧Tab Space Enter",
                "Space  Enter Send",
                "Space Enter",
            ]
        } else {
            &["Space  Enter Send", "Space Enter"]
        };
        let controls = controls
            .iter()
            .copied()
            .find(|text| line.width() + 2 + text.width() <= width)
            .unwrap_or_default();
        lines.push(widgets::trailing_line(line, &hint(controls), width, 2, " "));
    } else {
        for (index, (label, description)) in q
            .item
            .options
            .iter()
            .map(|option| (option.label.as_str(), option.description.as_deref()))
            .chain(q.item.allow_other.then_some(("Other…", None)))
            .enumerate()
        {
            let focused = q.option == index && !q.held;
            if q.option == index {
                selected_row = lines.len();
            }
            let mark = if q.item.multi_select && index < q.item.options.len() {
                if q.selected.contains(&index) {
                    "[x] "
                } else {
                    "[ ] "
                }
            } else if q.held && q.selected.contains(&index) {
                "✓ "
            } else {
                ""
            };
            let tone = if focused {
                ACCENT
            } else if index == q.item.options.len() {
                MUTED
            } else {
                TEXT
            };
            lines.extend(wrap(Line::from(vec![
                Span::styled(format!("{}  ", index + 1), surface(tone).bold()),
                Span::styled(
                    format!("{mark}{}", crate::render::display_text(label)),
                    surface(tone),
                ),
            ])));
            if let Some(description) = description {
                for line in description.lines() {
                    lines.extend(wrap(Line::styled(
                        format!("   {}", crate::render::display_text(line)),
                        surface(MUTED),
                    )));
                }
            }
        }
        if !q.held && (q.step > 0 || q.item.multi_select) {
            let actions = match (q.step > 0, q.item.multi_select) {
                (true, true) => "Shift+Tab Back  Enter Send",
                (true, false) => "Shift+Tab Back",
                _ => "Enter Send",
            };
            lines.push(hint(actions));
        }
    }
    if let Some(error) = q.error {
        lines.extend(wrap(Line::styled(error, surface(theme::RED))));
    }
    (lines, cursor, selected_row)
}

fn draw_question(
    frame: &mut Frame<'_>,
    p: &ShellProjection<'_>,
    g: ShellGeometry,
) -> Option<QuestionViewport> {
    let q = p.question.as_ref()?;
    let focused =
        matches!(p.focus, FocusTarget::Composer | FocusTarget::Transcript) && p.overlay.is_none();
    if g.composer.width >= 5 && g.composer.height >= g.editor.height + 2 {
        frame.render_widget(
            Block::new()
                .borders(Borders::ALL)
                .border_style(style(p.no_color, MUTED, RAISED)),
            g.composer,
        );
    }
    let (mut lines, mut cursor, selected) = question_lines(p, g.editor.width);
    let height = usize::from(g.editor.height);
    let mut view = QuestionViewport {
        scroll: 0,
        page_rows: height,
        max_scroll: 0,
    };
    if height > 0 && lines.len() > height {
        let pinned = cursor.map_or(selected, |(_, row)| row);
        let mut head = lines.remove(0);
        let answer = lines.remove(pinned.saturating_sub(1).min(lines.len() - 1));
        let show_head = height >= 3;
        let rows = height - usize::from(show_head) - 1;
        // In the smallest layout the page keys alternate between the answer
        // and individual prompt rows rather than making the prompt unreachable.
        let max_scroll = lines.len().saturating_sub(rows);
        let scroll = if q.held { 0 } else { q.scroll.min(max_scroll) };
        let mut visible = Vec::with_capacity(height);
        if show_head {
            head = widgets::trailing_line(
                head,
                &Line::styled(
                    if q.held { "" } else { "PgUp/PgDn · Esc" },
                    style(p.no_color, MUTED, RAISED),
                ),
                usize::from(g.editor.width),
                2,
                " ",
            );
            visible.push(head);
        }
        if rows == 0 && scroll > 0 {
            visible.extend(lines.into_iter().skip(scroll - 1).take(1));
            cursor = None;
        } else {
            visible.extend(lines.into_iter().skip(scroll).take(rows));
            cursor = cursor.map(|(col, _)| (col, visible.len()));
            visible.push(answer);
        }
        lines = visible;
        view = QuestionViewport {
            scroll,
            page_rows: rows,
            max_scroll,
        };
    }
    frame.render_widget(
        Paragraph::new(lines).style(style(p.no_color, TEXT, RAISED)),
        g.editor,
    );
    if focused && !q.held && g.editor.width > 0 {
        if let Some((col, row)) = cursor.filter(|(_, row)| *row < height) {
            frame.set_cursor_position((g.editor.x + col as u16, g.editor.y + row as u16));
        }
    }
    (!q.held).then_some(view)
}

fn routine_status(status: &str) -> bool {
    matches!(
        status,
        "" | "idle" | "completed" | "generating" | "history loaded"
    )
}
/// The problems and the things to act on, as one line. Routine status never shows.
fn notice_text(p: &ShellProjection<'_>) -> String {
    let mut notices = Vec::new();
    if !p.activity.is_empty() {
        notices.push(p.activity.to_owned());
    } else if !routine_status(p.status) {
        // Statuses are often lowercase run states ("failed: …"); show them as sentences.
        let status = crate::render::display_text(p.status);
        let mut chars = status.chars();
        notices.push(chars.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(chars).collect()
        }));
    }
    if p.attachments > 0 {
        notices.push(format!("{} attached", p.attachments));
    }
    notices.join(" · ")
}
fn notice_height(p: &ShellProjection<'_>) -> u16 {
    let text = notice_text(p);
    if text.is_empty() {
        0
    } else {
        1 + u16::from(notice_tone(p, &text) != MUTED)
    }
}

fn notice_tone(p: &ShellProjection<'_>, text: &str) -> ratatui::style::Color {
    if !p.activity.is_empty() {
        MUTED
    } else if matches!(
        p.status,
        crate::tui::runs::STOP_UNCONFIRMED
            | crate::tui::runs::GOAL_UNCONFIRMED
            | crate::tui::runs::GOAL_CREATE_UNCONFIRMED
            | crate::tui::runs::OBSERVATION_LOST
            | crate::tui::runs::GOAL_PLAN_UNCONFIRMED
            | "Check the chat before sending again."
            | crate::tui::commands::JOB_STOP_UNCONFIRMED
            | crate::tui::terminal::EDITOR_HANDOFF_UNCONFIRMED
    ) {
        theme::ORANGE
    } else {
        theme::action_notice_color(text, MUTED)
    }
}

fn draw_notice(frame: &mut Frame<'_>, area: Rect, p: &ShellProjection<'_>) {
    let text = notice_text(p);
    if area.is_empty() || text.is_empty() {
        return;
    }
    let width = usize::from(area.width);
    let line = if p.status == crate::tui::leader::MENU && text.starts_with(p.status) {
        let mut line = String::new();
        for entry in text.split(" · ") {
            let needed = entry.width() + if line.is_empty() { 0 } else { 3 };
            if line.width() + needed > width {
                break;
            }
            if !line.is_empty() {
                line.push_str(" · ");
            }
            line.push_str(entry);
        }
        line
    } else {
        fit_text(&text, width)
    };
    frame.render_widget(
        Paragraph::new(line).style(style(p.no_color, notice_tone(p, &text), GROUND)),
        area,
    );
}

pub(in crate::tui) fn place_picker(
    shell: ShellGeometry,
    chat_area: Rect,
    centered: Rect,
    overlay: &OverlayProjection<'_>,
) -> (Rect, usize) {
    let composer = shell.composer;
    let top = chat_area.y + u16::from(shell.chat_frame.height >= 3);
    let error_width = overlay
        .action_error
        .map_or(0, |message| message.len().saturating_add(5) as u16);
    let (x, bottom, width, height) = (
        composer.x,
        composer.y,
        chat_area
            .right()
            .saturating_sub(composer.x + 1)
            .min(68.max(error_width)),
        composer.y.saturating_sub(top).min(25),
    );
    // An expanded workspace can hide the composer completely.
    let (x, bottom, width, height) = if chat_area.is_empty() {
        (
            centered.x,
            centered.bottom(),
            centered.width,
            centered.height,
        )
    } else {
        (x, bottom, width, height)
    };
    let budget = widgets::picker_budget(height, true, overlay.footer.is_some());
    let mut groups = 0;
    let mut previous = "";
    for row in overlay.rows {
        groups += usize::from(!row.group.is_empty() && previous != row.group);
        previous = row.group;
    }
    let detail_rule = overlay.searchable
        && overlay.action_error.is_none()
        && overlay
            .rows
            .get(overlay.selected)
            .is_some_and(|row| !row.detail.is_empty());
    let wanted = overlay.rows.len()
        + groups
        + 3
        + 2 * usize::from(overlay.searchable)
        + 2 * usize::from(overlay.footer.is_some())
        + usize::from(overlay.empty.is_some())
        + usize::from(detail_rule)
        + usize::from(
            overlay
                .action_error
                .is_some_and(|message| message.len() > usize::from(width.saturating_sub(5))),
        );
    let height = height.min(wanted.max(6) as u16);
    (Rect::new(x, bottom - height, width, height), budget)
}

pub(in crate::tui) fn clear_behind_modal(
    frame: &mut Frame<'_>,
    behind: Rect,
    modal: Rect,
    no_color: bool,
) {
    let strip = behind.intersection(Rect::new(behind.x, modal.y, behind.width, modal.height));
    frame.render_widget(ratatui::widgets::Clear, strip);
    frame.render_widget(Block::default().style(style(no_color, TEXT, BG)), strip);
}

pub(crate) fn draw_overlay(
    frame: &mut Frame<'_>,
    area: Rect,
    p: &OverlayProjection<'_>,
    no_color: bool,
) {
    widgets::picker(frame, area, p, no_color);
}

#[cfg(test)]
mod approved;
#[cfg(test)]
mod overlay_tests;

#[cfg(test)]
mod tests {
    use super::*;
    fn source(text: String) -> SourceLine {
        SourceLine {
            anchor: SourceAnchor {
                block: 1,
                line: 0,
                byte: 0,
            },
            line: Line::from(text),
            layout: SourceLayout::Plain,
        }
    }
    #[test]
    fn notice_shows_only_real_problems_directly_above_the_band() {
        let editor = crate::tui::editor::Editor::default();
        let mut p = ShellProjection {
            mode: ShellMode::Active,
            focus: FocusTarget::Composer,
            no_color: false,
            tabs: &[],
            editor: &editor,
            question: None,
            transcript: &[],
            reading: ReadingPosition::FollowLatest,
            scroll_rows: 0,
            status: "completed",
            agent: Some("Build"),
            model: "Model",
            effort: None,
            title: "",
            project: "",
            usage: None,
            status_mode: "CHAT",
            running_count: 0,
            access: "Read only",
            machine: "",
            attachments: 0,
            activity: "",
            fresh: &[],
            overlay: None,
            pinned: &[],
        };
        let area = Rect::new(0, 0, 80, 24);
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 24)).unwrap();
        let mut paint = |p: &ShellProjection<'_>| {
            terminal
                .draw(|frame| {
                    draw_content(frame, area, p);
                })
                .unwrap();
            terminal.backend().buffer().clone()
        };
        let rows = |buffer: &ratatui::buffer::Buffer| -> Vec<String> {
            buffer
                .content
                .chunks(80)
                .map(|row| row.iter().map(|cell| cell.symbol()).collect())
                .collect()
        };
        let g = shell_geometry(area, &p, false);
        let buffer = paint(&p);
        let lines = rows(&buffer);
        assert!(lines[g.editor.y as usize].contains("› Ask anything…"));
        assert!(lines[g.toolbar.y as usize].contains("Build · Model"));
        assert!(lines[g.toolbar.y as usize].contains("Read only"));
        assert!(lines[g.hints.y as usize].contains("? shortcuts · / commands"));
        assert_eq!(g.notice.height, 0);
        assert_eq!(buffer[(0, g.composer.bottom() - 1)].bg, RAISED);
        assert_eq!(buffer[(g.toolbar.x, g.toolbar.y)].bg, GROUND);

        p.status = "Save outcome unknown; edits retained";
        p.attachments = 2;
        let g = shell_geometry(area, &p, false);
        let lines = rows(&paint(&p));
        assert!(lines[g.notice.y as usize]
            .contains("Save outcome unknown; edits retained · 2 attached"));

        p.status = "Couldn't send the message.";
        p.attachments = 0;
        let g = shell_geometry(area, &p, false);
        let buffer = paint(&p);
        assert!(rows(&buffer)[g.notice.y as usize].contains(p.status));
        assert_eq!(buffer[(g.notice.x, g.notice.y)].fg, theme::RED);

        p.status = "completed";
        p.activity = "⠋ Working · 14s · Esc Esc to stop";
        let g = shell_geometry(area, &p, false);
        let lines = rows(&paint(&p));
        assert!(lines[g.notice.y as usize].contains(p.activity));
        assert_eq!(lines.concat().matches("Working").count(), 1);
    }
    #[test]
    fn transcript_surface_background_fills_padding_and_remaining_cells() {
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(40, 4)).unwrap();
        terminal
            .draw(|frame| {
                draw_canvas(frame, frame.area(), false);
                let row = VisualRow {
                    source: SourceAnchor {
                        block: 1,
                        line: 0,
                        byte: 0,
                    },
                    aliases: Vec::new(),
                    padding: false,
                    user_inset: false,
                    copy_columns: None,
                    line: Line::styled("short", Style::default().bg(theme::PANEL)),
                };
                draw_rows(
                    frame,
                    Rect::new(2, 1, 36, 1),
                    frame.area(),
                    std::iter::once(row),
                    Rect::default(),
                    false,
                );
            })
            .unwrap();
        for x in 2..38 {
            assert_eq!(
                terminal.backend().buffer()[(x, 1)].bg,
                theme::PANEL,
                "surface hole at {x}"
            );
        }
        assert_eq!(terminal.backend().buffer()[(1, 1)].bg, GROUND);
        assert_eq!(terminal.backend().buffer()[(38, 1)].bg, GROUND);
    }
    #[test]
    fn production_overlay_sanitizes_untrusted_metadata_without_changing_query_source() {
        let rows = [OverlayRow {
            label: "\u{1b}[31mLABEL",
            detail: "\u{7}DETAIL",
            available: true,
            group: "",
            trailing: "",
        }];
        let raw_query = "\u{1b}[31mQUERY\u{202e}";
        let projection = OverlayProjection {
            title: "\u{1b}[31mTITLE",
            query: raw_query,
            searchable: true,
            rows: &rows,
            selected: 0,
            placeholder: "Search…",
            count: Some((2, 2)),
            empty: None,
            action_error: None,
            hints: &[("\u{7}HINT", 0)],
            footer: None,
        };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(80, 20)).unwrap();
        terminal
            .draw(|frame| draw_overlay(frame, Rect::new(0, 0, 76, 14), &projection, false))
            .unwrap();
        let visible = terminal
            .backend()
            .buffer()
            .content
            .iter()
            .map(|cell| cell.symbol())
            .collect::<String>();
        for expected in [
            "?[31mTITLE",
            "?[31mQUERY�",
            "?[31mLABEL",
            "?DETAIL",
            "?HINT",
        ] {
            assert!(visible.contains(expected), "{expected}");
        }
        assert!(!visible.chars().any(char::is_control));
        assert!(!visible.contains('\u{202e}'));
        assert_eq!(projection.query, raw_query);
    }
    #[test]
    fn wrapping_keeps_every_grapheme_and_source_byte_without_u16_ceiling() {
        let text = "a界e\u{301}👩‍💻".repeat(40);
        let rows = wrap_source_lines(&[source(text.clone())], 7);
        let joined = rows
            .iter()
            .flat_map(|row| row.line.spans.iter().map(|span| span.content.as_ref()))
            .collect::<String>();
        assert_eq!(joined, text);
        assert!(rows
            .iter()
            .all(|row| text.is_char_boundary(row.source.byte)));
        let rows = wrap_source_lines(&[source("x".repeat(70_000))], 1);
        let (start, _) = transcript_viewport(&rows, 4, ReadingPosition::FollowLatest, 0);
        assert_eq!(start, 69_996);
        assert_eq!(rows[start].source.byte, 69_996);
    }
    #[test]
    fn prose_wraps_between_words_and_long_words_still_break() {
        let text = |rows: &[VisualRow]| {
            rows.iter()
                .map(|row| row.line.spans.iter().map(|s| s.content.as_ref()).collect())
                .collect::<Vec<String>>()
        };
        let rows = wrap_source_lines(&[source("point number eleven explains".into())], 16);
        assert_eq!(text(&rows), ["point number ", "eleven explains"]);
        assert_eq!(rows[1].source.byte, "point number ".len());
        let rows = wrap_source_lines(&[source("ab abcdefghij".into())], 6);
        assert_eq!(text(&rows), ["ab ", "abcdef", "ghij"]);
        assert_eq!(rows[2].source.byte, "ab abcdef".len());
    }
    #[test]
    fn wrapping_coalesces_equal_styles_instead_of_allocating_a_span_per_grapheme() {
        let rows = wrap_source_lines(&[source("word 界🙂 ".repeat(20))], 80);
        assert!(rows.len() > 1);
        assert!(rows.iter().all(|row| row.line.spans.len() == 1));
        let mut styled = source(String::new());
        styled.line = Line::from(vec![
            Span::raw("plain"),
            Span::styled("red", Style::default().fg(ratatui::style::Color::Red)),
        ]);
        let rows = wrap_source_lines(&[styled], 80);
        assert_eq!(rows[0].line.spans.len(), 2);
        assert_eq!(rows[0].line.spans[0].content, "plain");
        assert_eq!(rows[0].line.spans[1].content, "red");
    }
    #[test]
    fn page_up_source_survives_growth_and_resize_then_end_follows() {
        let rows = wrap_source_lines(&[source("0123456789".repeat(100))], 10);
        let (first, anchor) = transcript_viewport(&rows, 5, ReadingPosition::FollowLatest, -10);
        assert_eq!(first, 85);
        let grown = wrap_source_lines(&[source("0123456789".repeat(140))], 10);
        assert_eq!(transcript_viewport(&grown, 5, anchor, 0), (85, anchor));
        let resized = wrap_source_lines(&[source("0123456789".repeat(140))], 20);
        assert_eq!(transcript_viewport(&resized, 5, anchor, 0), (42, anchor));
        assert_eq!(
            transcript_viewport(&grown, 5, anchor, 200).1,
            ReadingPosition::FollowLatest
        );
    }
}
