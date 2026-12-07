use crate::tui::theme;
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

pub(in crate::tui) fn toggle(on: bool, no_color: bool) -> Span<'static> {
    let color = if on { theme::ACCENT } else { theme::MUTED };
    let paint = Style::default().fg(theme::color(no_color, color));
    if on {
        Span::styled("[✓] On", paint.bold())
    } else {
        Span::styled("[ ] Off", paint)
    }
}

pub(in crate::tui) fn dropdown_value(value: &str, no_color: bool) -> Span<'static> {
    Span::styled(
        format!(" {value}  ▾ "),
        theme::style(no_color, theme::TEXT, theme::RAISED),
    )
}

pub(in crate::tui) fn segmented(
    options: &[&str],
    selected: usize,
    no_color: bool,
) -> Line<'static> {
    let base = theme::style(no_color, theme::MUTED, theme::RAISED);
    let active = if no_color {
        base.add_modifier(Modifier::BOLD | Modifier::REVERSED)
    } else {
        theme::style(false, theme::TEXT, theme::LINE).bold()
    };
    let mut spans = Vec::new();
    for (i, label) in options.iter().enumerate() {
        if i != 0 {
            spans.push(Span::styled("│", base));
        }
        spans.push(Span::styled(
            format!(" {label} "),
            if i == selected { active } else { base },
        ));
    }
    Line::from(spans)
}

pub(in crate::tui) fn chip(label: &str, tone: Option<Color>, no_color: bool) -> Span<'static> {
    Span::styled(
        format!(" {label} "),
        theme::style(no_color, tone.unwrap_or(theme::TEXT), theme::RAISED),
    )
}
