//! Explains why calls are unavailable in this app.

use crate::motion;
use crate::theme::{px, Theme};
use gpui::{
    div, hsla, prelude::*, rgba, ClickEvent, Context, EventEmitter, FocusHandle, FontWeight,
    IntoElement, KeyDownEvent, MouseButton, Render, Window,
};

pub enum CallEvent {
    Close,
}

pub struct CallSheet {
    /// The sheet takes the keyboard when it opens, so Enter cannot reach the composer.
    focus: FocusHandle,
    focus_pending: bool,
}

impl EventEmitter<CallEvent> for CallSheet {}

impl CallSheet {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            focus_pending: true,
        }
    }
}

impl Render for CallSheet {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let card = div()
            .w(px(440.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(16.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.bg)
            // A press inside the card does not reach the scrim behind it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .h(px(32.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(15.))
                            .line_height(px(20.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(theme.text)
                            .child("Call"),
                    )
                    .child(
                        div()
                            .id("call-close")
                            .h(px(32.))
                            .px(px(10.))
                            .flex()
                            .items_center()
                            .rounded(px(6.))
                            .border_1()
                            .border_color(theme.line)
                            .text_size(px(13.))
                            .text_color(theme.text)
                            .cursor_pointer()
                            .child("Close")
                            .on_click(
                                cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(CallEvent::Close)),
                            ),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .text_size(px(13.))
                    .line_height(px(17.333))
                    .text_color(theme.text)
                    .child("This app can't use the microphone for calls. Use the web app."),
            );
        let scrim = div()
            .id("call-scrim")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|_, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    cx.emit(CallEvent::Close);
                }
            }))
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .w_full()
            .h_full()
            .flex()
            .items_center()
            .justify_center()
            .bg(
                if matches!(
                    window.appearance(),
                    gpui::WindowAppearance::Dark | gpui::WindowAppearance::VibrantDark
                ) {
                    hsla(0., 0., 0., 0.28)
                } else {
                    rgba(0x00000047).into()
                },
            )
            .on_click(cx.listener(|_, _: &ClickEvent, _, cx| cx.emit(CallEvent::Close)))
            .child(motion::rise(
                "call-card",
                motion::SLOW,
                card.into_any_element(),
            ));
        motion::fade("call-scrim", motion::FAST, scrim)
    }
}
