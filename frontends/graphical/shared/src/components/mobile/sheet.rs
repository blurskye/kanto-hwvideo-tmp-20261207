//! The phone's bottom sheet: a grabber, no title bar and no Cancel row. Tap
//! outside, press Escape or Back, or drag it down to close; a short drag springs
//! back. Bot options and the tools panel's sheets share it. `variant` names the
//! stylesheet that sizes it (`tools` for the tools panel).
use crate::primitives::controls::Div;
use dioxus::prelude::*;
use std::time::Duration;

/// A drag past this many px closes the sheet; shorter springs back.
const CLOSE_TRAVEL: f64 = 80.0;
/// Movement before a press on the sheet counts as a drag, so taps still land.
const DRAG_SLOP: f64 = 8.0;

/// A downward drag on the sheet: where it started and how far it has gone.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Swipe {
    pointer: Option<(i32, f64)>,
    travel: f64,
    dragging: bool,
    /// The click that ends a drag must not press an option.
    swallow: bool,
}

impl Swipe {
    fn down(&mut self, pointer: i32, y: f64) {
        *self = Self {
            pointer: Some((pointer, y)),
            ..Self::default()
        };
    }
    /// Returns true when this move starts a downward drag.
    fn moved(&mut self, pointer: i32, y: f64) -> bool {
        let Some((_, start)) = self.pointer.filter(|(id, _)| *id == pointer) else {
            return false;
        };
        self.travel = (y - start).max(0.0);
        let started = !self.dragging && self.travel > DRAG_SLOP;
        self.dragging |= started;
        started
    }
    /// Cancellation returns the sheet to its resting position.
    fn cancel(&mut self, pointer: i32) {
        self.up(pointer);
    }
    /// The finger lifted: true when the drag went far enough to close.
    fn up(&mut self, pointer: i32) -> bool {
        if self.pointer.is_none_or(|(id, _)| id != pointer) {
            return false;
        }
        self.pointer = None;
        let close = self.dragging && self.travel > CLOSE_TRAVEL;
        self.swallow = self.dragging;
        self.dragging = false;
        self.travel = 0.0;
        close
    }
}

/// The sheet's drag, held by the caller so its options can ignore the click
/// that ends a drag.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct SheetGate(Signal<Swipe>);

impl SheetGate {
    /// Call first in an option's click handler; true means stop there.
    pub(crate) fn swallowed(mut self) -> bool {
        std::mem::take(&mut self.0.write().swallow)
    }
}

pub(crate) fn use_sheet_gate() -> SheetGate {
    SheetGate(use_signal(Swipe::default))
}

#[component]
pub(crate) fn Sheet(
    #[props(into)] label: String,
    gate: SheetGate,
    on_close: EventHandler<()>,
    #[props(default)] id: Option<String>,
    #[props(default)] variant: Option<&'static str>,
    /// The finger that opened it is still down: drags and taps wait until it lifts.
    #[props(default)]
    held: bool,
    /// The finger that opened the sheet lifted.
    #[props(default)]
    on_release: EventHandler<()>,
    children: Element,
) -> Element {
    crate::features::back::use_back_handler(move || {
        on_close.call(());
        true
    });
    // One painted frame at the start position, then slide up.
    let mut ready = use_signal(|| false);
    use_hook(move || {
        spawn(async move {
            futures_timer::Delay::new(Duration::from_millis(16)).await;
            ready.set(true);
        })
    });
    let mut swipe = gate.0;
    #[cfg(target_arch = "wasm32")]
    let mut listener = use_signal(|| None::<LostCapture>);
    let capture_listener = {
        #[cfg(target_arch = "wasm32")]
        {
            let cancel = use_callback(move |pointer| swipe.write().cancel(pointer));
            Some(EventHandler::new(move |event| {
                listener.set(LostCapture::attach(event, cancel));
            }))
        }
        #[cfg(not(target_arch = "wasm32"))]
        None::<EventHandler<MountedEvent>>
    };
    let travel = swipe.read().dragging.then(|| swipe.read().travel);
    rsx! {
        style { dangerous_inner_html: include_str!("sheet.css") }
        Div { class: "chat-actions-overlay", "data-popup": "true", "data-sheet": "true", "data-variant": variant,
            onclick: move |_| if !held { on_close.call(()) },
            onpointerup: move |_| if held { on_release.call(()) },
            onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape {
                event.prevent_default();
                event.stop_propagation();
                on_close.call(());
            },
            Div { id, class: "chat-actions-panel chat-actions-popup", role: "dialog", aria_modal: "true", aria_label: label,
                "data-ready": ready().to_string(),
                onclick: move |event: MouseEvent| {
                    // A captured drag can click the surface instead of an option.
                    if swipe.peek().swallow { let _ = gate.swallowed(); }
                    event.stop_propagation();
                },
                Div { class: "chat-actions-surface", "data-swipe": (!held).then_some("all"),
                    "data-swiping": travel.is_some().to_string(),
                    style: travel.map(|travel| format!("transform:translateY({travel}px)")),
                    onmounted: capture_listener,
                    onpointerdown: move |event: PointerEvent| {
                        event.stop_propagation();
                        if !held && event.is_primary()
                            && event.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary)
                            && swipe.peek().pointer.is_none()
                        {
                            #[cfg(target_arch = "wasm32")]
                            release_implicit_capture(&event);
                            swipe.write().down(event.pointer_id(), event.client_coordinates().y);
                        }
                    },
                    onpointermove: move |event: PointerEvent| {
                        let _started = swipe.write().moved(event.pointer_id(), event.client_coordinates().y);
                        #[cfg(target_arch = "wasm32")]
                        if _started {
                            if let Some(listener) = listener.peek().as_ref() {
                                let _ = listener.surface.set_pointer_capture(event.pointer_id());
                            }
                        }
                    },
                    onpointerup: move |event: PointerEvent| if swipe.write().up(event.pointer_id()) { on_close.call(()) },
                    onpointercancel: move |event: PointerEvent| swipe.write().cancel(event.pointer_id()),
                    onpointerleave: move |event: PointerEvent| swipe.write().cancel(event.pointer_id()),
                    span { class: "sheet-grabber", aria_hidden: "true" }
                    {children}
                }
            }
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn release_implicit_capture(event: &PointerEvent) {
    use dioxus::web::WebEventExt;
    use wasm_bindgen::JsCast;

    // Touch can implicitly capture on the pressed option. Use normal hit testing
    // until a downward drag actually starts.
    if let Some(target) = event
        .try_as_web_event()
        .and_then(|event| event.target())
        .and_then(|target| target.dyn_into::<web_sys::Element>().ok())
    {
        if target.has_pointer_capture(event.pointer_id()) {
            let _ = target.release_pointer_capture(event.pointer_id());
        }
    }
}

#[cfg(target_arch = "wasm32")]
struct LostCapture {
    surface: web_sys::Element,
    callback: wasm_bindgen::closure::Closure<dyn FnMut(web_sys::PointerEvent)>,
}

#[cfg(target_arch = "wasm32")]
impl LostCapture {
    fn attach(event: MountedEvent, cancel: Callback<i32>) -> Option<Self> {
        use wasm_bindgen::{closure::Closure, JsCast};
        let surface = event.downcast::<web_sys::Element>()?.clone();
        let callback: Closure<dyn FnMut(web_sys::PointerEvent)> =
            Closure::new(move |event: web_sys::PointerEvent| {
                if event.target() == event.current_target() {
                    cancel.call(event.pointer_id());
                }
            });
        surface
            .add_event_listener_with_callback(
                "lostpointercapture",
                callback.as_ref().unchecked_ref(),
            )
            .ok()?;
        Some(Self { surface, callback })
    }
}

#[cfg(target_arch = "wasm32")]
impl Drop for LostCapture {
    fn drop(&mut self) {
        use wasm_bindgen::JsCast;
        let _ = self.surface.remove_event_listener_with_callback(
            "lostpointercapture",
            self.callback.as_ref().unchecked_ref(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_drag_closes_a_short_one_springs_back_and_taps_still_land() {
        let mut swipe = Swipe::default();
        swipe.down(1, 100.0);
        assert!(swipe.moved(1, 190.0), "a downward drag starts");
        assert!(swipe.up(1), "past 80px closes");
        assert!(swipe.swallow, "the click that ends a drag is swallowed");

        swipe.down(1, 100.0);
        assert!(swipe.moved(1, 140.0), "a short downward drag still starts");
        assert!(!swipe.up(1), "a short drag springs back");

        swipe.down(1, 100.0);
        assert!(!swipe.moved(1, 104.0), "a tap never starts a drag");
        assert!(!swipe.up(1));
        assert!(!swipe.swallow, "a tap presses the option under it");

        swipe.down(1, 100.0);
        assert!(!swipe.moved(1, 20.0), "upward motion never starts a drag");
        assert_eq!(swipe.travel, 0.0, "it never drags up");
        assert!(!swipe.up(2), "another finger does not end it");
    }
}
