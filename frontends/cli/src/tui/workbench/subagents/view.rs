//! Compact hierarchy with a separate retained read-only detail viewport.
use super::*;
use crate::tui::{
    rendering::SPINNER,
    widgets::{self, fit_text},
};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

pub(super) fn name(run: &RunNode) -> &str {
    run.worker
        .as_ref()
        .map(|worker| worker.name.as_str())
        .or_else(|| run.child_label.as_ref().map(|(name, _)| name.as_str()))
        .filter(|name| !name.is_empty())
        .unwrap_or(kanto_frontend_shared::conversations::run_projection::UNKNOWN_CHILD_NAME)
}

pub(super) fn row_label(run: &RunNode) -> String {
    let task = run.parent_run_id.as_ref().and_then(|_| {
        run.worker
            .as_ref()
            .map(|worker| worker.assignment.as_str())
            .or_else(|| run.child_label.as_ref().map(|(_, task)| task.as_str()))
    });
    kanto_frontend_shared::conversations::run_projection::child_run_label(
        Some(name(run)),
        task.map(theme::task_line),
    )
}
pub(super) fn status(run: &RunNode) -> &'static str {
    match run.ending {
        Some(RunEnding::Completed) => "Done",
        Some(RunEnding::Cancelled) => "Cancelled",
        Some(RunEnding::Failed) => "Didn't finish",
        Some(RunEnding::Interrupted) => "Interrupted",
        _ if stopping(run) => "Stopping",
        _ => match run.status() {
            Some(RunLifecycleState::Completed) => "Done",
            Some(RunLifecycleState::Cancelled) => "Cancelled",
            Some(RunLifecycleState::Failed) => "Didn't finish",
            Some(RunLifecycleState::Interrupted) => "Interrupted",
            Some(RunLifecycleState::Queued) => "Queued",
            Some(RunLifecycleState::Running) => "Running",
            Some(RunLifecycleState::Cancelling) => "Stopping",
            None => "Worker",
        },
    }
}
pub(super) fn elapsed(run: &RunNode, now: i64) -> Option<String> {
    let start = run.started_at?;
    let end = match run.ended_at {
        Some(end) => end,
        None if run.settled() => return None,
        None => now,
    };
    let total = end.saturating_sub(start).max(0);
    let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
    Some(if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    })
}
fn stop_notice(stop: &StopState) -> Option<&str> {
    match stop {
        StopState::Pending(_) | StopState::Received => None,
        StopState::Unknown(_) => Some("The worker may not have stopped. Press s to retry."),
        StopState::Failed(_) => Some("Couldn't stop the worker."),
    }
}

fn stopping(run: &RunNode) -> bool {
    !run.settled()
        && (matches!(run.stop, Some(StopState::Pending(_) | StopState::Received))
            || run.status() == Some(RunLifecycleState::Cancelling))
}

fn draw_stop_confirmation(frame: &mut Frame<'_>, area: Rect, name: &str, no_color: bool) {
    let title = format!("Stop {}?", safe(name));
    let width = (title.width() + 5).max(28).min(usize::from(area.width)) as u16;
    let height = area.height.min(4);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    widgets::confirmation(
        frame,
        rect,
        &title,
        None,
        ("Stop", "  y "),
        "Esc ",
        true,
        no_color,
    );
}
pub(crate) fn render<C: Clone>(
    frame: &mut Frame<'_>,
    area: Rect,
    pane: &SubagentsPane<C>,
    reduced_motion: bool,
    no_color: bool,
) {
    if area.is_empty() {
        return;
    }
    let base = theme::style(no_color, theme::TEXT, theme::PANEL);
    let muted = theme::style(no_color, theme::MUTED, theme::PANEL);
    frame.render_widget(Paragraph::new("").style(base), area);
    let rows = pane.rows();
    let selection = pane
        .detail_run
        .as_deref()
        .or_else(|| rows.get(pane.selected).map(|(id, _, _)| id.as_str()));
    let clock = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let spinner = if reduced_motion {
        SPINNER[0]
    } else {
        SPINNER[(clock.as_millis() / 80) as usize % SPINNER.len()]
    };
    let mut body = area;
    let action_notice = selection
        .and_then(|id| pane.nodes.get(id))
        .and_then(|run| run.stop.as_ref())
        .and_then(stop_notice)
        .or_else(|| selection.and_then(|id| pane.nodes.get(id)?.follow_error))
        .or(pane.error.as_deref());
    let hints: &[(&str, u8)] = if pane.detail_run.is_some() {
        &[
            ("Esc list", 0),
            ("j/k scroll", 1),
            ("h/l pan", 2),
            ("v details", 4),
            ("y copy", 2),
            ("s stop", 2),
            ("u updates", 2),
            ("o chat", 1),
        ]
    } else {
        &[
            ("j/k select", 0),
            ("Enter open", 0),
            ("r refresh", 2),
            ("u updates", 2),
            ("s stop", 1),
            ("o chat", 1),
            ("v details", 4),
        ]
    };
    let footer = action_notice
        .map(|text| {
            let tone = theme::action_notice_color(text, theme::ORANGE);
            Line::styled(
                fit_text(&safe(text), usize::from(body.width)),
                theme::style(no_color, tone, theme::RAISED),
            )
        })
        .unwrap_or_else(|| widgets::hint_footer(hints, body.width, no_color));
    frame.render_widget(footer, Rect::new(body.x, body.bottom() - 1, body.width, 1));
    body.height -= 1;
    if body.is_empty() {
        return;
    }
    let wide = body.width >= 78 && body.height >= 5;
    let list_width = if wide {
        // Only widen the list when the task preview needs the extra room.
        let preferred = rows
            .iter()
            .filter_map(|(id, depth, _)| {
                let run = pane.nodes.get(id)?;
                let time = elapsed(run, clock.as_secs() as i64).unwrap_or_default();
                let label = safe(&row_label(run));
                Some(label.width() + depth.saturating_mul(2) + time.len() + 4)
            })
            .max()
            .unwrap_or_default();
        let min = (body.width / 3).clamp(23, 38);
        let max = (body.width / 2).min(60);
        preferred.clamp(usize::from(min), usize::from(max)) as u16
    } else {
        body.width
    };
    if wide || pane.detail_run.is_none() {
        let list = Rect::new(body.x, body.y, list_width, body.height);
        let mut lines = Vec::new();
        let list_notice = match (pane.refresh_failed, pane.roster_loaded, pane.more) {
            (true, false, _) => Some("Couldn't load workers. Press r to retry."),
            (true, true, true) => Some("Last known workers (partial). Press r to refresh."),
            (true, true, false) => Some("Last known workers. Press r to refresh."),
            (false, _, true) => Some("Partial list. See the chat for other workers."),
            (false, _, false) => None,
        };
        if let Some(notice) = list_notice {
            lines.push(Line::styled(
                fit_text(notice, usize::from(list.width)),
                muted,
            ));
        }

        let visible = (list.height as usize).saturating_sub(lines.len());
        let top = pane.selected.saturating_sub(visible.saturating_sub(1));
        for (index, (id, depth, _)) in rows.iter().enumerate().skip(top).take(visible) {
            let Some(run) = pane.nodes.get(id) else {
                continue;
            };
            let (glyph, color) = if stopping(run) {
                (spinner, theme::ACCENT)
            } else {
                match status(run) {
                    "Done" => ("✓", theme::GREEN),
                    "Didn't finish" | "Cancelled" | "Interrupted" => ("×", theme::RED),
                    "Running" => ("●", theme::ACCENT),
                    _ => ("○", theme::MUTED),
                }
            };
            let indent = " ".repeat((*depth * 2).min(list.width.saturating_sub(10) as usize));
            let time = elapsed(run, clock.as_secs() as i64).unwrap_or_default();
            let width = list.width as usize;
            let label = fit_text(
                &safe(&row_label(run)),
                width.saturating_sub(indent.len() + time.len() + 4),
            );
            let shown = safe(name(run));
            let split = if label.starts_with(&shown) {
                shown.len()
            } else {
                label.len()
            };
            let (shown_name, task) = label.split_at(split);
            let padding = width.saturating_sub(indent.len() + label.width() + time.len() + 3);
            let style = if index == pane.selected {
                theme::selected(no_color)
            } else {
                base
            };
            lines.push(
                Line::from(vec![
                    ratatui::text::Span::raw(format!(" {indent}")),
                    ratatui::text::Span::styled(
                        glyph,
                        ratatui::style::Style::default().fg(theme::color(no_color, color)),
                    ),
                    ratatui::text::Span::raw(" "),
                    ratatui::text::Span::styled(
                        shown_name.to_owned(),
                        ratatui::style::Style::default().fg(theme::color(no_color, theme::TEXT)),
                    ),
                    ratatui::text::Span::raw(format!("{task}{}{time}", " ".repeat(padding))),
                ])
                .style(style),
            );
        }
        if rows.is_empty() && !pane.refresh_failed && !pane.more {
            let label = if pane.roster_loaded {
                "No subagents yet"
            } else {
                "Workers not loaded"
            };
            lines.push(Line::styled(label, muted));
        }
        frame.render_widget(Paragraph::new(lines).style(base), list);
    }
    if wide {
        for y in body.y..body.bottom() {
            frame.render_widget(
                Paragraph::new("│").style(theme::style(no_color, theme::LINE, theme::PANEL)),
                Rect::new(body.x + list_width, y, 1, 1),
            );
        }
    }
    let detail_area = if wide {
        Rect::new(
            body.x + list_width + 1,
            body.y,
            body.width.saturating_sub(list_width + 1),
            body.height,
        )
    } else {
        body
    };
    if wide || pane.detail_run.is_some() {
        let mut detail = detail_area;
        if let Some(run) = selection
            .and_then(|id| pane.nodes.get(id))
            .filter(|run| !wide || stopping(run))
        {
            let heading = safe(name(run));
            let heading = if stopping(run) {
                format!("{spinner} {heading}")
            } else {
                heading
            };
            frame.render_widget(
                Paragraph::new(fit_text(&heading, usize::from(detail.width))).style(base.bold()),
                Rect::new(detail.x, detail.y, detail.width, 1),
            );
            detail.y += 1;
            detail.height -= 1;
        }
        let source = selection
            .map(|id| pane.visible_source(id))
            .unwrap_or_default();
        let top = if pane.detail_run.is_some() {
            pane.detail_top
        } else {
            0
        };
        let lines = source
            .lines()
            .skip(top)
            .take(detail.height as usize)
            .map(|line| Line::from(cells(&safe(line), pane.left, detail.width as usize)))
            .collect::<Vec<_>>();
        frame.render_widget(Paragraph::new(lines).style(base), detail);
    }
    if let Some(capture) = &pane.stop_confirmation {
        let worker = pane
            .nodes
            .get(&capture.run_id)
            .map(name)
            .unwrap_or("worker");
        draw_stop_confirmation(
            frame,
            if wide { detail_area } else { area },
            worker,
            no_color,
        );
    }
}

/// Terminal-safe display, not clipboard/source mutation. No raw escape reaches Ratatui.
pub(super) fn safe(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\t' => "    ".into(),
            '\u{1b}' => "␛".into(),
            '\r' => "␍".into(),
            '\n' => "␊".into(),
            c if c.is_control() => format!("\\u{{{:x}}}", c as u32),
            c => c.to_string(),
        })
        .collect()
}
/// Cell clipping never splits a grapheme or wide character. Long lines remain horizontally navigable.
pub(super) fn cells(text: &str, skip: usize, width: usize) -> String {
    let mut result = String::new();
    let (mut column, mut used) = (0usize, 0usize);
    for grapheme in text.graphemes(true) {
        let size = UnicodeWidthStr::width(grapheme);
        if column < skip {
            column += size;
            continue;
        }
        if used.saturating_add(size) > width {
            break;
        }
        result.push_str(grapheme);
        used += size;
        column += size;
    }
    result
}
