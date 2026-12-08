use crate::tui::theme;
use ratatui::text::Line;
use unicode_width::UnicodeWidthStr;

/// Rank zero is essential; larger ranks are dropped first, preserving display order.
pub(in crate::tui) fn hint_footer(
    hints: &[(&str, u8)],
    width: u16,
    no_color: bool,
) -> Line<'static> {
    const SEPARATOR: &str = " · ";
    let mut visible = hints.to_vec();
    let width = usize::from(width);
    let mut ellipsis = false;
    let text = loop {
        let mut text = visible
            .iter()
            .map(|(text, _)| *text)
            .collect::<Vec<_>>()
            .join(SEPARATOR);
        if ellipsis && width > 0 {
            if !text.is_empty() {
                text.push_str(SEPARATOR);
            }
            text.push('…');
        }
        if text.width() <= width {
            break text;
        }
        let Some((index, (_, rank))) = visible
            .iter()
            .enumerate()
            .max_by_key(|(_, (_, rank))| *rank)
        else {
            break String::new();
        };
        ellipsis |= *rank == 0;
        visible.remove(index);
    };
    Line::styled(text, theme::style(no_color, theme::MUTED, theme::BG))
}

/// Pack whole fields; the mode and clock take priority over secondary details.
pub(in crate::tui) fn status_line(
    mode: &str,
    project: &str,
    count: usize,
    context: Option<u64>,
    time: &str,
    width: u16,
    no_color: bool,
) -> Line<'static> {
    use ratatui::{style::Modifier, text::Span};
    let width = usize::from(width);
    let base = theme::style(no_color, theme::MUTED, theme::TAB_STRIP);
    let badge = format!(" {mode} ");
    let badge_style = if no_color {
        base.add_modifier(Modifier::REVERSED | Modifier::BOLD)
    } else {
        theme::style(false, theme::GROUND, theme::ACCENT).bold()
    };
    if badge.width() > width {
        return Line::styled(" ".repeat(width), base);
    }
    let mut spans = vec![Span::styled(badge.clone(), badge_style)];
    let mut used = badge.width();
    let clock = format!(" {time} ");
    let clock_width = if used + 1 + clock.width() <= width {
        clock.width()
    } else {
        0
    };
    let budget = width.saturating_sub(clock_width + usize::from(clock_width > 0));
    let running = (count > 0).then(|| format!("{count} running"));
    let running_width = running.as_ref().map_or(0, |text| text.width() + 1);
    let show_running = running.is_some() && used + running_width <= budget;
    // Keep the left-hand details ahead of the context percentage. If both
    // won't fit, keep the running count rather than cutting a field in half.
    let reserved = if show_running { running_width + 2 } else { 0 };
    let show_project = !project.is_empty() && used + project.width() + 2 + reserved <= budget;
    let secondary = base.fg(theme::color(no_color, theme::SECONDARY));
    if show_project {
        used += project.width() + 2;
        spans.push(Span::styled(format!("  {project}"), secondary));
    }
    if let Some(running) = running.filter(|_| show_running) {
        let prefix = if show_project { " · " } else { " " };
        used += prefix.width() + running.width();
        spans.push(Span::styled(
            format!("{prefix}{running}"),
            base.fg(theme::color(no_color, theme::ORANGE)),
        ));
    }
    let context = context.map(|n| format!("{n}% ctx "));
    let context = context.filter(|text| used + text.width() <= budget);
    let trailing = clock_width + context.as_ref().map_or(0, |text| text.width());
    spans.push(Span::raw(" ".repeat(width.saturating_sub(used + trailing))));
    if let Some(context) = context {
        spans.push(Span::styled(context, secondary));
    }
    if clock_width > 0 {
        spans.push(Span::styled(
            clock,
            theme::style(no_color, theme::TEXT, theme::RAISED),
        ));
    }
    Line::from(spans).style(base)
}
