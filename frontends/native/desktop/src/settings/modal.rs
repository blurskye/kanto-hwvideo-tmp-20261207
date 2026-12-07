//! Root-layer settings dialogs, sized to their content: a title row with the close button, the
//! body, and the buttons right under it. Pages keep their drafts and own the actions; footers use
//! the verbs Add, Save, Cancel and Remove.

use crate::theme::{px, Theme, RADIUS, RADIUS_PANEL, ROW};
use gpui::{
    anchored, deferred, div, point, prelude::*, AnchoredPositionMode, AnyElement, App, ClickEvent,
    Context, Div, FocusHandle, FontWeight, KeyDownEvent, MouseButton, Stateful, Subscription,
    Window,
};

/// The dialog width, and the larger one for dialogs with tables or long forms.
const WIDTH: f32 = 480.;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Motion {
    Standard,
    Provider,
    Shortcut,
}

/// A dialog with a body.
#[track_caller]
pub(crate) fn render<T: 'static>(
    title: &str,
    body: impl IntoElement,
    footer: impl IntoElement,
    theme: Theme,
    window: &Window,
    cx: &Context<T>,
    close: fn(&mut T, &mut Context<T>),
) -> AnyElement {
    dialog(
        title,
        Some(body.into_any_element()),
        Some(footer.into_any_element()),
        None,
        Motion::Standard,
        theme,
        window,
        cx,
        close,
    )
}

/// A dialog whose controls are in the body, without a footer band.
#[track_caller]
pub(super) fn body_only<T: 'static>(
    title: &str,
    body: impl IntoElement,
    theme: Theme,
    window: &Window,
    cx: &Context<T>,
    close: fn(&mut T, &mut Context<T>),
) -> AnyElement {
    dialog(
        title,
        Some(body.into_any_element()),
        None,
        None,
        Motion::Standard,
        theme,
        window,
        cx,
        close,
    )
}

/// A dialog whose controls are in the body, with a confirmation that can open over it. The
/// overlay fills the backdrop and stops its own clicks.
#[track_caller]
pub(crate) fn with_overlay<T: 'static>(
    title: &str,
    body: impl IntoElement,
    overlay: Option<AnyElement>,
    theme: Theme,
    window: &Window,
    cx: &Context<T>,
    close: fn(&mut T, &mut Context<T>),
) -> AnyElement {
    dialog(
        title,
        Some(body.into_any_element()),
        None,
        overlay,
        Motion::Standard,
        theme,
        window,
        cx,
        close,
    )
}

/// A confirmation: a title and its buttons, with no body band.
#[track_caller]
pub(crate) fn confirm<T: 'static>(
    title: &str,
    footer: impl IntoElement,
    theme: Theme,
    window: &Window,
    cx: &Context<T>,
    close: fn(&mut T, &mut Context<T>),
) -> AnyElement {
    dialog(
        title,
        None,
        Some(footer.into_any_element()),
        None,
        Motion::Standard,
        theme,
        window,
        cx,
        close,
    )
}

/// Shortcuts uses the kit's fade-only entrance, no exit animation, and no footer for built-ins.
#[track_caller]
pub(super) fn shortcut<T: 'static>(
    title: &str,
    body: Option<AnyElement>,
    footer: Option<AnyElement>,
    overlay: Option<AnyElement>,
    theme: Theme,
    window: &Window,
    cx: &Context<T>,
    close: fn(&mut T, &mut Context<T>),
) -> AnyElement {
    dialog(
        title,
        body,
        footer,
        overlay,
        Motion::Shortcut,
        theme,
        window,
        cx,
        close,
    )
}

/// The provider picker shares one fading dialog across its steps.
#[track_caller]
pub(super) fn provider<T: 'static>(
    title: &str,
    body: impl IntoElement,
    footer: impl IntoElement,
    theme: Theme,
    window: &Window,
    cx: &Context<T>,
    close: fn(&mut T, &mut Context<T>),
) -> AnyElement {
    dialog(
        title,
        Some(body.into_any_element()),
        Some(footer.into_any_element()),
        None,
        Motion::Provider,
        theme,
        window,
        cx,
        close,
    )
}

/// The Add provider dialog's height with its full list, which places its fixed top edge.
const PROVIDER_HEIGHT: f32 = 560.;

#[track_caller]
fn dialog<T: 'static>(
    title: &str,
    body: Option<AnyElement>,
    footer: Option<AnyElement>,
    overlay: Option<AnyElement>,
    motion: Motion,
    theme: Theme,
    window: &Window,
    cx: &Context<T>,
    close: fn(&mut T, &mut Context<T>),
) -> AnyElement {
    let viewport = window.viewport_size();
    let has_body = body.is_some();
    let tallest = viewport.height - px(48.);
    let tallest = if tallest < px(720.) {
        tallest
    } else {
        px(720.)
    };
    let provider_top = ((viewport.height - px(PROVIDER_HEIGHT)) / 2.).max(px(24.));
    let tallest = if motion == Motion::Provider {
        tallest.min(viewport.height - provider_top - px(24.))
    } else {
        tallest
    };
    let mut card = div()
        .id("settings-dialog-card")
        .w(px(WIDTH))
        .max_w(viewport.width - px(32.))
        .max_h(tallest)
        .flex()
        .flex_col()
        .rounded(px(RADIUS_PANEL))
        .border_1()
        .border_color(theme.line_strong)
        .bg(theme.panel)
        .text_color(theme.text)
        .text_size(px(13.))
        .overflow_hidden()
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(|_, _, cx| cx.stop_propagation())
        .child(
            div()
                .flex_none()
                .min_h(px(48.))
                .pt(px(8.))
                .pr(px(10.))
                .pb(px(8.))
                .pl(px(16.))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .when(has_body, |s| s.border_b_1().border_color(theme.line))
                .child(
                    div()
                        .min_w_0()
                        .text_size(px(14.))
                        .line_height(px(20.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.to_owned()),
                )
                .when(motion != Motion::Shortcut, |s| {
                    s.child(
                        div()
                            .id("settings-dialog-close")
                            // Start with the form or footer, not the close button.
                            .tab_index(1)
                            .size(px(ROW))
                            .flex_none()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(RADIUS))
                            .text_color(theme.muted)
                            .hover(move |s| s.bg(theme.hover))
                            .focus(move |s| s.bg(theme.hover))
                            .when(motion == Motion::Provider, |s| {
                                s.active(move |s| s.bg(theme.selected))
                            })
                            .cursor_pointer()
                            .on_click(
                                cx.listener(move |this, _: &ClickEvent, _, cx| close(this, cx)),
                            )
                            .child(crate::icons::icon(
                                crate::icons::KIT_X,
                                px(14.),
                                theme.muted,
                            )),
                    )
                }),
        );
    if let Some(body) = body {
        card = card.child(
            div()
                .id("settings-dialog-body")
                .flex_shrink()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(16.))
                .child(body),
        );
    }
    if let Some(footer) = footer {
        card = card.child(
            div()
                .flex_none()
                .px(px(16.))
                .py(px(10.))
                .border_t_1()
                .border_color(theme.line)
                .child(footer),
        );
    }
    // Every dialog pops in as the mock's overlay-in: 160ms, rising 4px, cubic-out.
    let card = crate::motion::pop("settings-dialog-enter", crate::motion::POP_RISE, card);
    // The Add provider dialog keeps its top edge still while its filtered list grows and shrinks:
    // it sits where a dialog of its usual height would be centred, and only its bottom moves.
    let content = if motion == Motion::Provider {
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_start()
            .pt(provider_top)
            .child(card)
    } else {
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(card)
    };
    let location = std::panic::Location::caller();
    deferred(
        anchored()
            .position_mode(AnchoredPositionMode::Window)
            .position(point(px(0.), px(0.)))
            .child(FocusScope {
                key: (location.file(), location.line() as usize),
                element: div()
                    .id("settings-dialog")
                    .w(viewport.width)
                    .h(viewport.height)
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(gpui::rgba(0x00000099))
                    .occlude()
                    .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                        if event.keystroke.key == "escape" {
                            cx.stop_propagation();
                            close(this, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| close(this, cx)))
                    .child(content)
                    .children(overlay),
            }),
    )
    .priority(5)
    .into_any_element()
}

#[derive(IntoElement)]
struct FocusScope {
    key: (&'static str, usize),
    element: Stateful<Div>,
}

struct DialogFocus {
    handle: FocusHandle,
    _focus_out: Subscription,
}

impl RenderOnce for FocusScope {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state =
            window.use_keyed_state(self.key, cx, |window, cx: &mut Context<DialogFocus>| {
                let opener = window.focused(cx).map(|handle| handle.downgrade());
                let handle = cx.focus_handle();
                let mounted = cx.weak_entity();
                let scope = handle.clone();
                let focus_out = window.on_focus_out(&handle, cx, move |event, window, cx| {
                    // A removed control's handle may already be gone. Don't steal focus
                    // if it moved deliberately, including into another dialog.
                    let blurred = event.blurred;
                    if !window.is_window_active()
                        || window
                            .focused(cx)
                            .is_some_and(|current| blurred.upgrade().as_ref() != Some(&current))
                    {
                        return;
                    }
                    let mounted = mounted.clone();
                    let scope = scope.clone();
                    let opener = opener.clone();
                    // GPUI has already painted and installed the frame's input handler.
                    window.on_next_frame(move |window, cx| {
                        let previous = blurred.upgrade();
                        if !window.is_window_active()
                            || window
                                .focused(cx)
                                .is_some_and(|current| previous.as_ref() != Some(&current))
                        {
                            return;
                        }
                        if mounted.upgrade().is_some() {
                            window.focus(&scope);
                            tab_within(&scope, false, window, cx);
                        } else if let Some(opener) = opener
                            .and_then(|focus| focus.upgrade())
                            .filter(|opener| previous.as_ref() != Some(opener))
                        {
                            window.focus(&opener);
                        } else {
                            window.blur();
                        }
                    });
                });
                let scope = handle.clone();
                let mounted = cx.weak_entity();
                window.on_next_frame(move |window, cx| {
                    if mounted.upgrade().is_some() && !scope.contains_focused(window, cx) {
                        window.focus(&scope);
                        tab_within(&scope, false, window, cx);
                    }
                });
                DialogFocus {
                    handle,
                    _focus_out: focus_out,
                }
            });
        let focus = state.read(cx).handle.clone();
        self.element
            .track_focus(&focus)
            .tab_group()
            .capture_key_down(move |event, window, cx| {
                if event.keystroke.key == "tab" {
                    tab_within(&focus, event.keystroke.modifiers.shift, window, cx);
                    cx.stop_propagation();
                }
            })
    }
}

fn tab_within(scope: &FocusHandle, backwards: bool, window: &mut Window, cx: &App) {
    let mut first = None;
    loop {
        if backwards {
            window.focus_prev();
        } else {
            window.focus_next();
        }
        let focused = window.focused(cx);
        if focused
            .as_ref()
            .is_some_and(|focus| focus != scope && scope.contains(focus, window))
        {
            return;
        }
        if focused.is_none() || focused == first {
            window.focus(scope);
            return;
        }
        if first.is_none() {
            first = focused;
        }
    }
}
