//! The "+" button. A click picks files to upload at once. Holding it for 450ms, right-clicking it
//! or pressing the context-menu key opens Saved files instead, and the click that ends a hold
//! picks nothing. Held, it sinks to .86 over 450ms and springs back in 120ms when let go (the
//! mock's ComposerActions and .composer-add). There is no menu.

use super::{Composer, ComposerEvent};
use crate::{
    icons,
    motion::Transition,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, ClickEvent, Context, KeyDownEvent, Keystroke, MouseButton, MouseDownEvent,
    MouseUpEvent, Task, Window,
};
use std::time::Duration;

/// The round "+" button and its glyph.
const ADD: f32 = 36.;
const PLUS: f32 = 21.;
/// How long a press lasts before it opens Saved files (the mock's HOLD_MS), and how long the
/// button takes to sink while held.
pub(super) const HOLD: Duration = Duration::from_millis(450);
/// How fast the button springs back when let go (.composer-add's 120ms transform).
pub(super) const RELEASE: Duration = Duration::from_millis(120);
/// How far a held button sinks (.composer-add.pressing).
pub(super) const PRESSED_SCALE: f32 = 0.86;
pub(super) const TOOLTIP: &str = "Add files (hold for Saved files)";

/// The "+" button's press.
pub(super) struct AddPress {
    /// Pressed and not let go yet: the button sinks.
    pressing: bool,
    /// The press became a hold, so the click that ends it picks no files.
    held: bool,
    timer: Option<Task<()>>,
    scale: Transition,
    mix: f32,
}

impl AddPress {
    pub(super) fn new() -> Self {
        Self {
            pressing: false,
            held: false,
            timer: None,
            scale: Transition::new(1., RELEASE).with_easing(crate::motion::css_ease_out),
            mix: 1.,
        }
    }

    /// Steps the button's scale: down over 450ms while pressed, back over 120ms.
    pub(super) fn step(&mut self, enabled: bool, window: &mut Window) {
        let (target, duration) = if self.pressing {
            (PRESSED_SCALE, HOLD)
        } else {
            (1., RELEASE)
        };
        let enabled = enabled && !crate::settings::prefs::reduces_motion();
        self.mix = self.scale.draw_timed(target, duration, enabled, window);
    }
}

/// The context-menu key (or Shift+F10) opens Saved files, as a right-click does.
fn opens_saved(keystroke: &Keystroke) -> bool {
    let modifiers = keystroke.modifiers;
    match keystroke.key.as_str() {
        "menu" => !modifiers.modified(),
        "f10" => modifiers.shift && !modifiers.control && !modifiers.alt && !modifiers.platform,
        _ => false,
    }
}

impl Composer {
    pub(super) fn attach_control(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = self.add.mix;
        let ink = theme.text;
        crate::motion::feedback(
            div()
                .id("composer-add")
                .debug_selector(|| "composer-add".into()),
            gpui::transparent_black(),
            theme.hover,
            theme.hover,
            theme.motion,
        )
        .focus_outline(theme.secondary)
        .focus_outline_style(1.5, 1., ADD / 2.)
        // The face is drawn at the press's own scale; the 36px hit area stays put.
        .face(PRESSED_SCALE, move |fill, _| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(ADD * scale))
                .rounded_full()
                .bg(fill)
                .child(icons::icon(icons::PLUS, px(PLUS * scale), ink))
                .into_any_element()
        })
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .w(px(ADD))
        .h(px(ADD))
        .rounded_full()
        .cursor_pointer()
        .tooltip(crate::tooltip::text(TOOLTIP))
        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
            if !*hovered {
                this.release_add(cx);
            }
        }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _: &MouseDownEvent, _, cx| this.press_add(cx)),
        )
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, cx| this.release_add(cx)),
        )
        .on_mouse_up_out(
            MouseButton::Left,
            cx.listener(|this, _: &MouseUpEvent, _, cx| this.release_add(cx)),
        )
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(|this, _: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.open_saved(cx);
            }),
        )
        .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
            if opens_saved(&event.keystroke) {
                cx.stop_propagation();
                this.open_saved(cx);
            }
        }))
        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.click_add(cx)))
    }

    /// A press starts the hold: after 450ms it opens Saved files.
    fn press_add(&mut self, cx: &mut Context<Self>) {
        self.add.held = false;
        self.add.pressing = true;
        self.add.timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOLD).await;
            this.update(cx, |this, cx| {
                this.add.held = true;
                this.open_saved(cx);
            })
            .ok();
        }));
        cx.notify();
    }

    /// Letting go (or leaving the button) before the hold ends it; the button springs back.
    fn release_add(&mut self, cx: &mut Context<Self>) {
        if self.add.pressing {
            self.add.pressing = false;
            self.add.timer = None;
            cx.notify();
        }
    }

    fn open_saved(&mut self, cx: &mut Context<Self>) {
        self.add.pressing = false;
        self.add.timer = None;
        cx.emit(ComposerEvent::SavedFiles);
        cx.notify();
    }

    /// A click picks files, unless it ends a hold that already opened Saved files.
    fn click_add(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.add.held) {
            return;
        }
        cx.emit(ComposerEvent::UploadFiles);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};
    use std::{cell::RefCell, rc::Rc};

    fn watch(
        composer: &gpui::Entity<Composer>,
        cx: &mut TestAppContext,
    ) -> Rc<RefCell<Vec<ComposerEvent>>> {
        let events = Rc::new(RefCell::new(Vec::new()));
        let seen = events.clone();
        cx.update(|cx| {
            cx.subscribe(composer, move |_, event: &ComposerEvent, _| {
                seen.borrow_mut().push(event.clone())
            })
            .detach()
        });
        events
    }

    #[test]
    fn the_button_matches_the_mock() {
        assert_eq!(HOLD, Duration::from_millis(450));
        assert_eq!(RELEASE, Duration::from_millis(120));
        assert_eq!(PRESSED_SCALE, 0.86);
        assert_eq!(TOOLTIP, "Add files (hold for Saved files)");
    }

    #[gpui::test]
    fn a_click_picks_files_at_once(cx: &mut TestAppContext) {
        let composer = cx.new(Composer::new);
        let events = watch(&composer, cx);
        composer.update(cx, |composer, cx| {
            composer.press_add(cx);
            assert!(composer.add.pressing);
            composer.release_add(cx);
            composer.click_add(cx);
        });
        cx.run_until_parked();
        assert_eq!(*events.borrow(), [ComposerEvent::UploadFiles]);
        // The released press opens nothing later.
        cx.executor().advance_clock(HOLD);
        cx.run_until_parked();
        assert_eq!(*events.borrow(), [ComposerEvent::UploadFiles]);
    }

    #[gpui::test]
    fn a_hold_opens_saved_files_and_its_click_picks_nothing(cx: &mut TestAppContext) {
        let composer = cx.new(Composer::new);
        let events = watch(&composer, cx);
        composer.update(cx, |composer, cx| composer.press_add(cx));
        cx.executor().advance_clock(HOLD - Duration::from_millis(1));
        cx.run_until_parked();
        assert!(events.borrow().is_empty());
        cx.executor().advance_clock(Duration::from_millis(1));
        cx.run_until_parked();
        assert_eq!(*events.borrow(), [ComposerEvent::SavedFiles]);
        composer.update(cx, |composer, cx| {
            assert!(!composer.add.pressing);
            composer.release_add(cx);
            composer.click_add(cx);
            // The next click is a plain click again.
            composer.press_add(cx);
            composer.release_add(cx);
            composer.click_add(cx);
        });
        cx.run_until_parked();
        assert_eq!(
            *events.borrow(),
            [ComposerEvent::SavedFiles, ComposerEvent::UploadFiles]
        );
    }

    #[test]
    fn the_context_menu_key_opens_saved_files() {
        let key = |text: &str| Keystroke::parse(text).unwrap();
        assert!(opens_saved(&key("menu")));
        assert!(opens_saved(&key("shift-f10")));
        assert!(!opens_saved(&key("f10")));
        assert!(!opens_saved(&key("ctrl-menu")));
    }
}
