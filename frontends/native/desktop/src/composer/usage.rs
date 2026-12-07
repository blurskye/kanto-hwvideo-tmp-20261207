//! Provider-reported context and cost for the current chat and model. The ring and its percent
//! show only once the share is known; with nothing measured the toolbar gets the room back.
use super::{Composer, Menu};
use crate::{
    dropdown::{self, Placement},
    single_line::SingleLine,
    theme::{px, Theme, MENU_RADIUS, TEXT_CAPTION, TEXT_SMALL},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, Div, FontWeight, Hsla, MouseDownEvent,
    SharedString,
};

/// Whole percents, with "<1" for a share that is real but rounds to nothing.
fn format_percent(value: f64) -> String {
    if value > 0. && value < 1. {
        "<1".into()
    } else {
        format!("{}", value.round() as u64)
    }
}

/// Token counts the way the web shows them: 950, 12.3K, 1.2M.
fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.1}M", tokens as f64 / 1_000_000.)
    } else if tokens >= 1_000 {
        format!("{:.1}K", tokens as f64 / 1_000.)
    } else {
        tokens.to_string()
    }
}

/// Provider cost; an unreported or invalid figure is "—", never $0.
fn cost(value: Option<f64>) -> String {
    match value.filter(|value| value.is_finite() && *value >= 0.) {
        Some(0.) => "$0.00".into(),
        Some(value) if value < 0.01 => format!("${value:.4}"),
        Some(value) => format!("${value:.2}"),
        None => "—".into(),
    }
}

/// The arc's colour: green, the text colour from 80 %, red from 95 % (the mock's warn/full).
fn level(percent: f64, theme: Theme) -> Hsla {
    if percent >= 95. {
        theme.danger
    } else if percent >= 80. {
        theme.text
    } else {
        theme.success
    }
}

/// A row of the tooltip: the name muted at the left, the figure at the right.
fn row(label: &str, value: String, strong: bool, theme: Theme) -> Div {
    let weight = if strong {
        FontWeight::SEMIBOLD
    } else {
        FontWeight::NORMAL
    };
    div()
        .flex()
        .justify_between()
        .gap(px(16.))
        .child(
            div()
                .font_weight(weight)
                .text_color(if strong { theme.text } else { theme.muted })
                .child(label.to_owned()),
        )
        .child(
            div()
                .font_weight(weight)
                .text_color(if strong { theme.text } else { theme.secondary })
                .child(value),
        )
}

/// A group of rows under a hairline.
fn rows(theme: Theme) -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .mt(px(10.))
        .pt(px(10.))
        .border_t_1()
        .border_color(theme.line)
}

impl Composer {
    pub(super) fn context_control(
        &self,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let usage = self.state.context_usage;
        let percent = usage.percent()?;
        let runtime = &self.state.runtime;
        let model = runtime.model.as_ref()?;
        let share = format_percent(percent);
        let open = self.menu == Some(Menu::Usage);
        let ring = div()
            .relative()
            .flex_none()
            .size(px(20.))
            .child(
                gpui::svg()
                    .absolute()
                    .size_full()
                    .path("context/track.svg")
                    .text_color(theme.muted.opacity(0.45)),
            )
            .child(
                gpui::svg()
                    .absolute()
                    .size_full()
                    .path(SharedString::from(format!(
                        "context/{}.svg",
                        percent.round() as u8
                    )))
                    .text_color(level(percent, theme)),
            );
        let button = div()
            .id("context-usage")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(24.))
            .ml(px(6.))
            .mr(px(2.))
            .pl(px(2.))
            .pr(px(6.))
            .rounded_full()
            .text_color(theme.secondary)
            .when(open, |button| button.bg(theme.hover))
            .hover(|style| style.bg(theme.hover))
            .child(ring)
            .child(
                div()
                    .font_family(theme.mono)
                    .text_size(px(TEXT_CAPTION))
                    .line_height(px(TEXT_CAPTION))
                    .child(format!("{share}%")),
            )
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle(Menu::Usage, cx)));
        let motion = self.menu_motion(|menu| menu == Menu::Usage, crate::motion::POP_RISE);
        let panel = motion.map(|_| {
            let mut cost_rows =
                rows(theme).child(row("Cost", cost(usage.total_cost()), true, theme));
            for (label, value) in ["Input", "Cache read", "Cache write", "Output"]
                .into_iter()
                .zip(usage.costs)
            {
                cost_rows = cost_rows.child(row(label, cost(value), false, theme));
            }
            div()
                .w(px(292.))
                .p(px(12.))
                .rounded(px(MENU_RADIUS))
                .border_1()
                .border_color(theme.line_strong)
                .bg(theme.panel)
                .shadow(crate::theme::shadow(theme))
                .flex()
                .flex_col()
                .text_size(px(TEXT_CAPTION))
                .line_height(px(16.))
                .text_color(theme.secondary)
                .occlude()
                .child(
                    div()
                        .text_size(px(TEXT_SMALL))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme.text)
                        .child(format!("{share}% context")),
                )
                .child(
                    div()
                        .mt(px(8.))
                        .h(px(4.))
                        .rounded_full()
                        .overflow_hidden()
                        .bg(theme.selected)
                        .child(
                            div()
                                .h_full()
                                .w(gpui::relative(percent as f32 / 100.))
                                .bg(theme.accent),
                        ),
                )
                .child(rows(theme).child(row(
                    "Context",
                    format!(
                        "{} / {}",
                        usage.used.map_or_else(|| "—".into(), format_tokens),
                        usage.window.map_or_else(|| "—".into(), format_tokens)
                    ),
                    false,
                    theme,
                )))
                // The last reply's figures, when the Response stats setting shows them.
                .when(!self.state.stats.is_empty(), |panel| {
                    panel.child(
                        div()
                            .mt(px(6.))
                            .single_line()
                            .child(self.state.stats.clone()),
                    )
                })
                .child(cost_rows)
                .child(
                    div()
                        .mt(px(10.))
                        .pt(px(8.))
                        .border_t_1()
                        .border_color(theme.line)
                        .single_line()
                        .text_size(px(10.))
                        .line_height(px(14.))
                        .text_color(theme.muted)
                        .child(format!("{}/{}", runtime.provider, model.id)),
                )
                .into_any_element()
        });
        Some(dropdown::floating_with(
            button,
            panel,
            motion,
            Placement::Above { end: true },
            px(10.),
            cx.listener(|this, _: &MouseDownEvent, window, cx| this.close_menu(window, cx)),
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unreported_and_invalid_costs_are_not_zero() {
        assert_eq!(cost(None), "—");
        assert_eq!(cost(Some(f64::NAN)), "—");
        assert_eq!(cost(Some(-1.)), "—");
        assert_eq!(cost(Some(0.)), "$0.00");
        assert_eq!(cost(Some(0.0042)), "$0.0042");
        assert_eq!(cost(Some(1.5)), "$1.50");
    }
    #[test]
    fn context_share_rounds_like_the_mock() {
        assert_eq!(format_percent(0.4), "<1");
        assert_eq!(format_percent(0.), "0");
        assert_eq!(format_percent(42.5), "43");
        assert_eq!(format_percent(100.), "100");
        assert_eq!(format_tokens(950), "950");
        assert_eq!(format_tokens(12_345), "12.3K");
        assert_eq!(format_tokens(1_250_000), "1.2M");
    }
    #[test]
    fn the_arc_turns_to_text_then_red_as_the_window_fills() {
        let theme = Theme::dark();
        assert_eq!(level(10., theme), theme.success);
        assert_eq!(level(80., theme), theme.text);
        assert_eq!(level(95., theme), theme.danger);
    }
}
