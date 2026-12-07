//! The one tooltip look: the interface font (a tooltip is drawn outside the window's root, so it
//! inherits none of its text style), on the raised surface with the strong hairline and the
//! panel shadow. It pops in as every other overlay does.
use crate::theme::{px, Theme, RADIUS};
use gpui::{div, prelude::*, AnyElement, Context, SharedString, Window};

/// A tooltip that says one thing, as the mock's `title`: a name, or where a click leads.
pub(crate) struct TextTooltip(pub(crate) SharedString);

impl Render for TextTooltip {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        body(self.0.clone(), window)
    }
}

/// `.tooltip(text(...))`: the builder GPUI's `tooltip` takes, for a plain text tooltip.
pub(crate) fn text(
    text: impl Into<SharedString>,
) -> impl Fn(&mut Window, &mut gpui::App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |_, cx| cx.new(|_| TextTooltip(text.clone())).into()
}

pub(crate) fn body(text: impl Into<SharedString>, window: &Window) -> AnyElement {
    let theme = Theme::for_appearance(window.appearance());
    let text = text.into();
    crate::motion::pop(
        "tooltip",
        crate::motion::POP_DROP,
        div()
            .font(gpui::Font {
                family: theme.sans.into(),
                features: crate::theme::font_features(),
                fallbacks: None,
                weight: gpui::FontWeight::NORMAL,
                style: gpui::FontStyle::Normal,
            })
            .text_size(px(11.))
            .line_height(px(16.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(theme.line_strong)
            .bg(theme.raised)
            .text_color(theme.text)
            .shadow(crate::theme::shadow(theme))
            .child(text),
    )
}
