//! The one-line toast: centred 26px above the window's bottom edge, over everything, for 3.4s.
//! It never covers the chat's composer: while one is on screen the toast sits 12px above it.
//! It rises 8px into place while fading in over 160ms and fades back down over 120ms (the web's
//! `pop` with y 8 and no scale, eased `cubicOut`); reduced motion shows and hides it at once. A new
//! toast replaces the one showing and starts its time again. It never takes a click.
use crate::theme::{px, Theme, RADIUS, TEXT_SMALL};
use gpui::{div, prelude::*, App, Context, Entity, Global, Pixels, SharedString, Task, Window};
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

/// How long a toast stays before it leaves (the web's `notify`).
pub const SHOWN: Duration = Duration::from_millis(3400);
/// The overlay enter and exit every menu, popover and toast shares.
pub const ENTER: Duration = crate::motion::POP_ENTER;
pub const EXIT: Duration = crate::motion::POP_EXIT;
/// The toast's gap to the window's bottom edge, and how far it rises in.
const BOTTOM: f32 = 26.;
const RISE: f32 = 8.;
/// The gap between the toast and a composer it keeps clear of.
const ABOVE_COMPOSER: f32 = 12.;

pub struct Toast {
    text: Option<SharedString>,
    shown: Instant,
    leaving: Option<Instant>,
    _hide: Option<Task<()>>,
    _leave: Option<Task<()>>,
}

thread_local! {
    /// The composer's top edge in window pixels: the one painted in the last finished frame, and
    /// the one this frame is painting.
    static COMPOSER_TOP: Cell<(Option<Pixels>, Option<Pixels>)> = const { Cell::new((None, None)) };
}

/// The workspace calls this as each frame starts drawing: the composer painted in the frame
/// before is the one the toast keeps clear of now.
pub fn begin_frame() {
    COMPOSER_TOP.with(|cell| {
        let (_, painting) = cell.get();
        cell.set((painting, None));
    });
}

/// The chat's composer reports its top edge as it is placed, so a toast never covers it.
pub fn keep_clear_above(top: Pixels) {
    COMPOSER_TOP.with(|cell| {
        let (last, painting) = cell.get();
        cell.set((last, Some(painting.map_or(top, |other| other.min(top)))));
    });
}

fn composer_top() -> Option<Pixels> {
    COMPOSER_TOP.with(|cell| cell.get().0)
}

struct Host(Entity<Toast>);

impl Global for Host {}

/// Make the window's toast; the workspace draws it above everything else.
pub fn install(cx: &mut App) -> Entity<Toast> {
    let toast = cx.new(|_| Toast {
        text: None,
        shown: Instant::now(),
        leaving: None,
        _hide: None,
        _leave: None,
    });
    cx.set_global(Host(toast.clone()));
    toast
}

/// Show one line at the bottom of the window. Nothing shows before a workspace exists.
pub fn show(text: impl Into<SharedString>, cx: &mut App) {
    let Some(toast) = cx.try_global::<Host>().map(|host| host.0.clone()) else {
        return;
    };
    let text = text.into();
    toast.update(cx, |toast, cx| toast.show(text, cx));
}

/// The line showing now, if any.
#[cfg(test)]
pub fn shown(cx: &App) -> Option<String> {
    cx.try_global::<Host>()
        .and_then(|host| host.0.read(cx).text.as_ref().map(|text| text.to_string()))
}

/// Take the line away at once, so a test can check the next one.
#[cfg(test)]
pub fn dismiss(cx: &mut App) {
    if let Some(toast) = cx.try_global::<Host>().map(|host| host.0.clone()) {
        toast.update(cx, |toast, _| {
            toast.text = None;
            toast._hide = None;
            toast._leave = None;
        });
    }
}

impl Toast {
    fn show(&mut self, text: SharedString, cx: &mut Context<Self>) {
        // A toast already in place changes its words without rising in again.
        if self.text.is_none() || self.leaving.is_some() {
            self.shown = Instant::now();
        }
        self.text = Some(text);
        self.leaving = None;
        self._leave = None;
        self._hide = Some(cx.spawn(async move |toast, cx| {
            cx.background_executor().timer(SHOWN).await;
            let _ = toast.update(cx, |toast, cx| toast.leave(cx));
        }));
        cx.notify();
    }

    /// Start the exit now; the toast is gone once it has faded.
    fn leave(&mut self, cx: &mut Context<Self>) {
        if self.text.is_none() || self.leaving.is_some() {
            return;
        }
        self.leaving = Some(Instant::now());
        cx.notify();
        self._leave = Some(cx.spawn(async move |toast, cx| {
            cx.background_executor().timer(EXIT).await;
            let _ = toast.update(cx, |toast, cx| {
                toast.text = None;
                toast.leaving = None;
                cx.notify();
            });
        }));
    }
}

/// How far in the toast is (1 = in place, fully shown) and whether it is still moving.
fn progress(shown: Instant, leaving: Option<Instant>, now: Instant, motion: bool) -> (f32, bool) {
    if !motion {
        return (if leaving.is_some() { 0. } else { 1. }, false);
    }
    let (start, duration) = match leaving {
        Some(at) => (at, EXIT),
        None => (shown, ENTER),
    };
    let t = (now.saturating_duration_since(start).as_secs_f32() / duration.as_secs_f32()).min(1.);
    let eased = cubic_out(t);
    match leaving {
        Some(_) => (1. - eased, t < 1.),
        None => (eased, t < 1.),
    }
}

use crate::motion::cubic_out;

impl Render for Toast {
    fn render(&mut self, window: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let Some(text) = self.text.clone() else {
            return div().absolute();
        };
        let theme = Theme::for_appearance(window.appearance());
        let (shown, moving) = progress(self.shown, self.leaving, Instant::now(), theme.motion);
        if moving {
            window.request_animation_frame();
        }
        let viewport = window.viewport_size();
        let mut bottom = px(BOTTOM);
        if let Some(top) = composer_top() {
            bottom = bottom.max(viewport.height - top + px(ABOVE_COMPOSER));
        }
        let card = div()
            .debug_selector(|| "toast".into())
            .max_w(viewport.width - px(32.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(theme.line_strong)
            .bg(theme.raised)
            .shadow(crate::theme::shadow(theme))
            .text_size(px(TEXT_SMALL))
            .text_color(theme.text)
            .whitespace_nowrap()
            .overflow_hidden()
            .text_ellipsis()
            .child(text);
        div()
            .absolute()
            .left_0()
            .right_0()
            .bottom(bottom - px(RISE * (1. - shown)))
            .flex()
            .justify_center()
            .opacity(shown)
            .child(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::TestAppContext;

    #[test]
    fn a_toast_rises_in_over_160ms_and_fades_out_over_120ms() {
        let start = Instant::now();
        assert_eq!(progress(start, None, start, true), (0., true));
        let (half, moving) = progress(start, None, start + ENTER / 2, true);
        assert!(moving && half > 0.5 && half < 1.);
        assert_eq!(progress(start, None, start + ENTER, true), (1., false));
        let leaving = start + SHOWN;
        assert_eq!(progress(start, Some(leaving), leaving, true), (1., true));
        assert_eq!(
            progress(start, Some(leaving), leaving + EXIT, true),
            (0., false)
        );
    }

    #[test]
    fn reduced_motion_shows_and_hides_at_once() {
        let start = Instant::now();
        assert_eq!(progress(start, None, start, false), (1., false));
        assert_eq!(progress(start, Some(start), start, false), (0., false));
    }

    #[test]
    fn the_toast_keeps_clear_of_the_composer_painted_last_frame() {
        begin_frame();
        begin_frame();
        assert_eq!(composer_top(), None);
        keep_clear_above(gpui::px(700.));
        assert_eq!(composer_top(), None);
        begin_frame();
        assert_eq!(composer_top(), Some(gpui::px(700.)));
        begin_frame();
        assert_eq!(composer_top(), None);
    }

    #[gpui::test]
    fn a_toast_stays_for_its_time_and_a_new_one_starts_it_again(cx: &mut TestAppContext) {
        cx.update(|cx| {
            install(cx);
            show("Deleted Standup.", cx);
        });
        cx.executor().advance_clock(Duration::from_millis(3000));
        cx.update(|cx| {
            assert_eq!(shown(cx).as_deref(), Some("Deleted Standup."));
            show("Deleted Review.", cx);
        });
        cx.executor().advance_clock(SHOWN);
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(shown(cx).as_deref(), Some("Deleted Review.")));
        cx.executor().advance_clock(EXIT);
        cx.run_until_parked();
        cx.update(|cx| assert_eq!(shown(cx), None));
    }
}
