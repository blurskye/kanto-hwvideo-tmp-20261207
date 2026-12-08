//! The one place a failed action speaks. A wide window shows a toast at the
//! top of the content, clear of the composer; a phone shows a banner that
//! slides down from the top, can be swiped away and hides itself. A new
//! message replaces the one on screen.
//! Background problems (loads, reconnects, retries) never come here.
//! Code that already holds `&mut AppState` calls `state.ui.notice.show`; the
//! host starts the hide timer either way.
use crate::models::AppState;
use dioxus::prelude::*;

/// How long a message stays up while nobody holds it.
pub(crate) const SHOWN_FOR: std::time::Duration = std::time::Duration::from_secs(4);
/// A drag must travel this far before the banner follows it.
const SLOP: f64 = 6.0;
/// Past this sideways travel the banner flies out instead of springing back.
const FLING_SIDEWAYS: f64 = 80.0;
/// Past this upward travel the banner flies out instead of springing back.
const FLING_UP: f64 = 28.0;

/// The message on screen. Each show or hold starts a new generation, so a
/// timer from an earlier message can never hide a later one.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Notice {
    text: Option<String>,
    generation: u64,
    held: bool,
}

impl Notice {
    pub(crate) fn text(&self) -> Option<&str> {
        self.text.as_deref()
    }

    /// Puts `text` up in place of whatever is shown. Returns the generation
    /// its hide timer owns.
    pub(crate) fn show(&mut self, text: String) -> u64 {
        self.text = Some(text);
        self.held = false;
        self.bump()
    }

    /// The hide timer of `generation` ran out.
    pub(crate) fn expire(&mut self, generation: u64) {
        if self.generation == generation && !self.held {
            self.text = None;
        }
    }

    /// A pointer is down on the message: its timer stops.
    pub(crate) fn hold(&mut self) {
        if self.text.is_some() {
            self.held = true;
            self.bump();
        }
    }

    /// The pointer let go without dismissing: returns the generation of the
    /// fresh hide timer, or `None` when nothing was held.
    pub(crate) fn release(&mut self) -> Option<u64> {
        if !std::mem::take(&mut self.held) || self.text.is_none() {
            return None;
        }
        Some(self.bump())
    }

    pub(crate) fn dismiss(&mut self) {
        self.text = None;
        self.held = false;
        self.bump();
    }

    fn bump(&mut self) -> u64 {
        self.generation = self.generation.wrapping_add(1);
        self.generation
    }
}

/// Shows `text` as the one notice, replacing any message on screen.
pub(crate) fn show(mut app: Signal<AppState>, text: impl Into<String>) {
    app.write().ui.notice.show(text.into());
}

/// Takes `text` down if it is still the message on screen; a later message
/// stays.
pub(crate) fn withdraw(mut app: Signal<AppState>, text: &str) {
    if app.peek().ui.notice.text() == Some(text) {
        app.write().ui.notice.dismiss();
    }
}

/// Shows `text` from a component that has no `AppState` handle of its own.
/// Read once while rendering; the handle is `Copy` for event handlers and tasks.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct Notices(Option<Signal<AppState>>);

impl Notices {
    pub(crate) fn show(self, text: impl Into<String>) {
        if let Some(app) = self.0 {
            show(app, text);
        }
    }

    pub(crate) fn withdraw(self, text: &str) {
        if let Some(app) = self.0 {
            withdraw(app, text);
        }
    }
}

impl From<Signal<AppState>> for Notices {
    fn from(app: Signal<AppState>) -> Self {
        Self(Some(app))
    }
}

pub(crate) fn use_notices() -> Notices {
    let app = try_use_context::<Signal<AppState>>();
    Notices(app)
}

/// The same handle, read from an event handler rather than while rendering.
pub(crate) fn current_notices() -> Notices {
    Notices(try_consume_context::<Signal<AppState>>())
}

/// Where a finger has dragged the banner from rest.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Drag {
    pointer: Option<(i32, f64, f64)>,
    dx: f64,
    dy: f64,
    dragging: bool,
}

/// How a drag ended.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Release {
    /// Not this pointer.
    Ignored,
    /// It goes back to rest.
    Spring,
    /// It flies out this way, as a unit vector.
    Fling(f64, f64),
}

impl Drag {
    fn down(&mut self, pointer: i32, x: f64, y: f64) {
        *self = Self {
            pointer: Some((pointer, x, y)),
            ..Self::default()
        };
    }

    /// Follows the pointer sideways and upwards; it never pulls the banner
    /// further down than its rest. Returns true once the drag has started.
    fn moved(&mut self, pointer: i32, x: f64, y: f64) -> bool {
        let Some((_, sx, sy)) = self.pointer.filter(|(id, ..)| *id == pointer) else {
            return false;
        };
        let dx = x - sx;
        let dy = (y - sy).min(0.0);
        if !self.dragging && dx.abs() < SLOP && dy.abs() < SLOP {
            return false;
        }
        self.dragging = true;
        self.dx = dx;
        self.dy = dy;
        true
    }

    fn up(&mut self, pointer: i32, cancelled: bool) -> Release {
        if self.pointer.is_none_or(|(id, ..)| id != pointer) {
            return Release::Ignored;
        }
        let Self {
            dx, dy, dragging, ..
        } = std::mem::take(self);
        if cancelled || !dragging {
            return Release::Spring;
        }
        if -dy > FLING_UP && -dy >= dx.abs() {
            Release::Fling(0.0, -1.0)
        } else if dx.abs() > FLING_SIDEWAYS {
            Release::Fling(dx.signum(), 0.0)
        } else {
            Release::Spring
        }
    }

    fn style(&self) -> Option<String> {
        self.dragging.then(|| {
            let faded = (1.0 - self.dx.abs().max(-self.dy * 2.0) / 320.0).clamp(0.35, 1.0);
            format!(
                "transform:translate({}px,{}px);opacity:{faded};transition:none",
                self.dx, self.dy
            )
        })
    }
}

/// The app's single notice: the toast on a wide window, the top banner on a phone.
#[component]
pub(crate) fn NoticeHost(app: Signal<AppState>, #[props(default)] phone: bool) -> Element {
    let (text, timer) = {
        let notice = &app.read().ui.notice;
        let timer = (notice.text.is_some() && !notice.held).then_some(notice.generation);
        (notice.text.clone(), timer)
    };
    // The host sits at the app root and owns the hide timer, so closing the
    // sheet that failed cannot leave its message up for good. Each show or
    // release is a new generation; an older timer then does nothing.
    use_effect(use_reactive!(|timer| {
        if let Some(generation) = timer {
            spawn(async move {
                futures_timer::Delay::new(SHOWN_FOR).await;
                let mut app = app;
                app.with_mut(|state| state.ui.notice.expire(generation));
            });
        }
    }));
    // The message keeps its last words on screen while it leaves.
    let last = use_hook(|| std::rc::Rc::new(std::cell::RefCell::new(String::new())));
    if let Some(text) = &text {
        last.borrow_mut().clone_from(text);
    }
    let presence = crate::primitives::motion::use_presence(text.is_some());
    let shown = last.borrow().clone();
    rsx! {
        style { {include_str!("notice.css")} }
        div { class: "kanto-notice-region", role: "status", aria_live: "polite",
            if presence.mounted() {
                if phone {
                    Banner { app, phase: presence.as_str(), text: shown }
                } else {
                    div { class: "kanto-toast", "data-phase": presence.as_str(),
                        span { "{shown}" }
                    }
                }
            }
        }
    }
}

#[component]
fn Banner(mut app: Signal<AppState>, phase: &'static str, text: String) -> Element {
    let mut drag = use_signal(Drag::default);
    // The message a fling is carrying out, and which way it goes. A newer
    // message is not part of that fling.
    let mut fling = use_signal(|| None::<(u64, f64, f64)>);
    let generation = app.read().ui.notice.generation;
    let flying = fling().filter(|(flung, ..)| *flung == generation);
    let style = match flying {
        Some((_, x, y)) => Some(format!(
            "transform:translate({}%,{}%);opacity:0",
            x * 120.0,
            y * 160.0
        )),
        None => drag.read().style(),
    };
    let mut lift = move |event: PointerEvent, cancelled: bool| {
        let release = drag.write().up(event.pointer_id(), cancelled);
        match release {
            Release::Ignored => {}
            Release::Spring => {
                app.write().ui.notice.release();
            }
            Release::Fling(x, y) => {
                let flung = app.peek().ui.notice.generation;
                fling.set(Some((flung, x, y)));
                dioxus::core::spawn_forever(async move {
                    futures_timer::Delay::new(crate::features::appearance::MOTION_EXIT).await;
                    // Only the message that was flung goes; a newer one stays.
                    if app.peek().ui.notice.generation == flung {
                        app.write().ui.notice.dismiss();
                    }
                });
            }
        }
    };
    rsx! {
        div { class: "kanto-notice-banner", "data-phase": phase, style,
            onpointerdown: move |event: PointerEvent| {
                if !event.is_primary() || flying.is_some() {
                    return;
                }
                #[cfg(target_arch = "wasm32")]
                capture(&event);
                let point = event.client_coordinates();
                drag.write().down(event.pointer_id(), point.x, point.y);
                app.write().ui.notice.hold();
            },
            onpointermove: move |event: PointerEvent| {
                if drag.peek().pointer.is_some() {
                    let point = event.client_coordinates();
                    drag.write().moved(event.pointer_id(), point.x, point.y);
                }
            },
            onpointerup: move |event: PointerEvent| lift(event, false),
            onpointercancel: move |event: PointerEvent| lift(event, true),
            p { "{text}" }
        }
    }
}

/// Keeps the drag on the banner when the finger leaves it.
#[cfg(target_arch = "wasm32")]
fn capture(event: &PointerEvent) {
    use dioxus::web::WebEventExt;
    use wasm_bindgen::JsCast;
    if let Some(target) = event
        .try_as_web_event()
        .and_then(|event| event.current_target())
        .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
    {
        let _ = target.set_pointer_capture(event.pointer_id());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_message_replaces_the_shown_one_and_its_timer() {
        let mut notice = Notice::default();
        let first = notice.show("Couldn't save the prompt.".into());
        let second = notice.show("Couldn't delete the prompt.".into());
        assert_eq!(notice.text(), Some("Couldn't delete the prompt."));
        // The first message's timer cannot hide the second.
        notice.expire(first);
        assert_eq!(notice.text(), Some("Couldn't delete the prompt."));
        notice.expire(second);
        assert_eq!(notice.text(), None);
        // The same words shown twice still get the later timer.
        let first = notice.show("Couldn't retry".into());
        let second = notice.show("Couldn't retry".into());
        notice.expire(first);
        assert_eq!(notice.text(), Some("Couldn't retry"));
        notice.expire(second);
        assert_eq!(notice.text(), None);
    }

    #[test]
    fn a_held_message_waits_for_release_before_hiding() {
        let mut notice = Notice::default();
        let shown = notice.show("Couldn't stop the agent.".into());
        notice.hold();
        notice.expire(shown);
        assert_eq!(notice.text(), Some("Couldn't stop the agent."));
        let resumed = notice.release().expect("a held message restarts its timer");
        notice.expire(shown);
        assert_eq!(notice.text(), Some("Couldn't stop the agent."));
        notice.expire(resumed);
        assert_eq!(notice.text(), None);
        assert_eq!(notice.release(), None);
    }

    #[test]
    fn withdraw_only_takes_down_its_own_message() {
        fn root() -> Element {
            let app = use_signal(AppState::default);
            show(app, "Couldn't move the chat.");
            show(app, "Couldn't rename the chat.");
            withdraw(app, "Couldn't move the chat.");
            assert_eq!(
                app.peek().ui.notice.text(),
                Some("Couldn't rename the chat.")
            );
            withdraw(app, "Couldn't rename the chat.");
            assert_eq!(app.peek().ui.notice.text(), None);
            rsx! {}
        }
        VirtualDom::new(root).rebuild_in_place();
    }

    #[test]
    fn one_notice_renders_at_a_time_on_either_layout() {
        for phone in [false, true] {
            let mut dom = VirtualDom::new_with_props(
                |props: Layout| {
                    let app = use_signal(AppState::default);
                    use_hook(|| {
                        show(app, "Couldn't save the prompt.");
                        show(app, "Couldn't delete the prompt.");
                    });
                    rsx! { NoticeHost { app, phone: props.phone } }
                },
                Layout { phone },
            );
            dom.rebuild_in_place();
            let html = dioxus::ssr::render(&dom);
            let (shown, other) = if phone {
                ("class=\"kanto-notice-banner\"", "class=\"kanto-toast\"")
            } else {
                ("class=\"kanto-toast\"", "class=\"kanto-notice-banner\"")
            };
            assert_eq!(html.matches(shown).count(), 1, "{html}");
            assert!(!html.contains(other), "{html}");
            assert_eq!(html.matches("role=\"status\"").count(), 1, "{html}");
            assert!(html.contains("aria-live=\"polite\""), "{html}");
            // SSR escapes the apostrophe.
            assert!(html.contains("Couldn&#39;t delete the prompt."), "{html}");
            assert!(!html.contains("Couldn&#39;t save the prompt."), "{html}");
        }
    }

    #[derive(Clone, PartialEq, Props)]
    struct Layout {
        phone: bool,
    }

    #[test]
    fn the_banner_follows_a_swipe_and_flings_or_springs_back() {
        let mut drag = Drag::default();
        drag.down(1, 100.0, 40.0);
        assert!(!drag.moved(1, 103.0, 42.0));
        assert!(drag.moved(1, 60.0, 60.0));
        // It never goes below its rest.
        assert_eq!((drag.dx, drag.dy), (-40.0, 0.0));
        assert_eq!(drag.up(1, false), Release::Spring);

        drag.down(2, 100.0, 40.0);
        drag.moved(2, 220.0, 30.0);
        assert_eq!(drag.up(2, false), Release::Fling(1.0, 0.0));

        drag.down(3, 100.0, 40.0);
        drag.moved(3, 110.0, 0.0);
        assert_eq!(drag.up(3, false), Release::Fling(0.0, -1.0));
        assert_eq!(drag.up(3, false), Release::Ignored);

        drag.down(4, 100.0, 40.0);
        drag.moved(4, 300.0, 40.0);
        assert_eq!(drag.up(4, true), Release::Spring);
    }
}
