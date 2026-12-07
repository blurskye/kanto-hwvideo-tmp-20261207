//! The lower drawer uses the same Rust gesture policy and CSS timeline as the
//! sidebar. Only a fresh pull/scroll begun at the actual history edge may open it.
use super::drag::{now, Motion};
use dioxus::prelude::*;
use std::{cell::RefCell, rc::Rc};

#[derive(Clone)]
pub(crate) struct ComposerGesture {
    pub start: EventHandler<PointerEvent>,
    allowed: Rc<dyn Fn() -> bool>,
}
impl ComposerGesture {
    pub fn click_allowed(&self) -> bool {
        (self.allowed)()
    }
}

#[derive(Default)]
struct WheelPull {
    last: Option<f64>,
    armed: bool,
    distance: f64,
}
impl WheelPull {
    fn update(&mut self, at_bottom: bool, delta: f64, time: f64) -> bool {
        if self.last.is_none_or(|last| time - last > 180.0) {
            self.armed = at_bottom;
            self.distance = 0.0;
        }
        self.last = Some(time);
        if !at_bottom || delta <= 0.0 {
            self.armed = false;
            self.distance = 0.0;
        }
        if !self.armed {
            return false;
        }
        self.distance += delta;
        if self.distance < 64.0 {
            return false;
        }
        self.armed = false;
        true
    }
}

#[component]
pub(super) fn ComposerMotion(
    open: bool,
    height: f64,
    at_bottom: bool,
    blocked: bool,
    reduced: bool,
    on_change: EventHandler<bool>,
    children: Element,
) -> Element {
    let motion = use_hook(|| Rc::new(RefCell::new(Motion::sheet(open, height))));
    let wheel = use_hook(|| Rc::new(RefCell::new(WheelPull::default())));
    let mut revision = use_signal(|| 0_u64);
    let _ = revision();
    let scale = try_consume_context::<crate::features::appearance::Appearance>()
        .map(|appearance| (appearance.scale)())
        .unwrap_or(1.0);
    let (progress, size, tracking) = {
        let mut m = motion.borrow_mut();
        m.sync(open, height, now(), reduced);
        if blocked {
            m.cancel(now(), reduced);
        }
        m.values()
    };
    let handle_motion = motion.clone();
    let start = use_callback(move |event: PointerEvent| {
        if blocked
            || !event.is_primary()
            || event.trigger_button() != Some(dioxus::html::input_data::MouseButton::Primary)
        {
            return;
        }
        let p = event.client_coordinates();
        // The shared policy sees upward motion as opening (positive x).
        handle_motion
            .borrow_mut()
            .down(event.pointer_id(), -p.y / scale, p.x / scale, now());
        revision += 1;
    });
    let gate = motion.clone();
    use_context_provider(|| ComposerGesture {
        start,
        allowed: Rc::new(move || gate.borrow().click_allowed()),
    });
    let down = motion.clone();
    let moving = motion.clone();
    let up = motion.clone();
    let cancel = motion.clone();
    let leave = motion.clone();
    let style = format!("--composer-progress:{progress}; --composer-height:{size};");
    let class = format!(
        "mobile-composer-stage relative flex h-full min-h-0 w-full flex-col{}{}",
        if tracking { " composer-tracking" } else { "" },
        if reduced { " composer-reduced" } else { "" }
    );
    rsx! {
        div {
            class, style,
            "data-composer-open": open.to_string(),
            "data-composer-active": (open || tracking).to_string(),
            "data-composer-edge": (at_bottom && !blocked && !open).to_string(),
            onpointerdown: move |event: PointerEvent| {
                if !event.is_primary() { down.borrow_mut().cancel(now(), reduced); revision += 1; }
                else if !open && at_bottom && !blocked
                    && event.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary) {
                    start.call(event);
                }
            },
            onpointermove: move |event: PointerEvent| {
                let p = event.client_coordinates();
                if moving.borrow_mut().moved(event.pointer_id(), -p.y / scale, p.x / scale, now()) {
                    event.prevent_default(); event.stop_propagation(); revision += 1;
                }
            },
            onpointerup: move |event: PointerEvent| {
                let p = event.client_coordinates();
                let result = up.borrow_mut().up(event.pointer_id(), -p.y / scale, p.x / scale, now(), reduced);
                if let Some(open) = result {
                    event.prevent_default(); event.stop_propagation(); on_change.call(open);
                }
                revision += 1;
            },
            onpointercancel: move |event: PointerEvent| {
                if cancel.borrow().owns(event.pointer_id()) {
                    cancel.borrow_mut().cancel(now(), reduced); revision += 1;
                }
            },
            onpointerleave: move |event: PointerEvent| {
                if event.pointer_type() == "mouse" { leave.borrow_mut().cancel(now(), reduced); revision += 1; }
            },
            onwheel: move |event: WheelEvent| {
                if open || blocked || event.modifiers().contains(Modifiers::CONTROL) { return; }
                use dioxus::html::geometry::WheelDelta;
                let raw = event.delta();
                let units = raw.strip_units();
                if units.x.abs() > units.y.abs() { return; }
                let dy = match raw {
                    WheelDelta::Pixels(v) => v.y / scale,
                    WheelDelta::Lines(v) => v.y * 16.0,
                    WheelDelta::Pages(v) => v.y * height,
                };
                if wheel.borrow_mut().update(at_bottom, dy, now()) {
                    event.prevent_default(); event.stop_propagation(); on_change.call(true);
                }
            },
            {children}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn history_scroll_cannot_turn_into_an_inertial_open() {
        let mut pull = WheelPull::default();
        assert!(!pull.update(false, 300.0, 1000.0));
        assert!(!pull.update(true, 300.0, 1100.0));
        assert!(!pull.update(true, 40.0, 1400.0));
        assert!(!pull.update(true, 23.0, 1420.0));
        assert!(pull.update(true, 1.0, 1440.0));
        assert!(!pull.update(true, 100.0, 1460.0));
    }
    #[test]
    fn a_fast_tiny_pull_does_not_open_but_64_pixels_does() {
        for (distance, expected) in [(20.0, false), (63.0, false), (64.0, true), (100.0, true)] {
            let mut m = Motion::sheet(false, 378.0);
            m.down(1, 0.0, 0.0, 1000.0);
            m.moved(1, distance, 0.0, 1010.0);
            assert_eq!(m.up(1, distance, 0.0, 1020.0, false), Some(expected));
        }
    }
}
