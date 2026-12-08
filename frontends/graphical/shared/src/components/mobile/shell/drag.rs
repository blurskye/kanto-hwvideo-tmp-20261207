//! Rust owns gestures; CSS transitions animate the consuming drawer surfaces.
//! No JS gesture driver, timers or per-frame AppState writes.
use dioxus::prelude::*;
use std::{cell::RefCell, rc::Rc};

pub(super) fn now() -> f64 {
    crate::platform::clock::now_nanos() as f64 / 1_000_000.0
}

#[derive(Clone, Copy)]
struct Tween {
    from: f64,
    to: f64,
    began: f64,
    duration: f64,
    reversing_from: f64,
    shortening: f64,
}
impl Tween {
    fn still(value: f64, duration: f64) -> Self {
        Self {
            from: value,
            to: value,
            began: 0.0,
            duration,
            reversing_from: value,
            shortening: 1.0,
        }
    }
    fn eased(self, time: f64) -> f64 {
        // Matches CSS cubic-bezier(1/3, 1, 2/3, 1): x(t)=t, y(t)=1-(1-t)^3.
        let duration = self.duration * self.shortening;
        if self.from == self.to || duration <= 0.0 {
            return 1.0;
        }
        let t = ((time - self.began) / duration).clamp(0.0, 1.0);
        1.0 - (1.0 - t).powi(3)
    }
    fn at(self, time: f64) -> f64 {
        self.from + (self.to - self.from) * self.eased(time)
    }
    fn retarget(&mut self, to: f64, time: f64, reduced: bool) {
        // A live reduced-motion change cancels the native CSS transition even
        // if its destination did not change. The next gesture must see that
        // snapped surface, not an invisible, still-running Rust interpolation.
        if reduced {
            *self = Self::still(to, self.duration);
            return;
        }
        if self.to == to {
            return;
        }
        let from = self.at(time);
        if from == to {
            *self = Self::still(to, self.duration);
            return;
        }
        // CSS Transitions §3: mirror native reversing-adjusted start value and
        // shortening factor. This is only a gesture-time sample; CSS still owns
        // every frame and retains its original 150ms/280ms declared duration.
        // https://www.w3.org/TR/css-transitions-1/#reversing
        let reversing =
            time < self.began + self.duration * self.shortening && to == self.reversing_from;
        let shortening = if reversing {
            (self.eased(time) * self.shortening + 1.0 - self.shortening)
                .abs()
                .clamp(0.0, 1.0)
        } else {
            1.0
        };
        *self = Self {
            from,
            to,
            began: time,
            duration: self.duration,
            reversing_from: if reversing { self.to } else { from },
            shortening,
        };
    }
}

struct Gesture {
    id: i32,
    x: f64,
    y: f64,
    base: f64,
    width: f64,
    active: bool,
    samples: Vec<(f64, f64)>,
}
pub(super) struct Motion {
    observed_open: bool,
    target: bool,
    progress: Tween,
    width: Tween,
    gesture: Option<Gesture>,
    epoch: u32,
    suppress_until: f64,
    open_distance: Option<f64>,
}
impl Motion {
    fn new(open: bool, width: f64) -> Self {
        Self {
            observed_open: open,
            target: open,
            // The recorded reference's button-open settles in ~150ms.
            progress: Tween::still(f64::from(open), 150.0),
            width: Tween::still(width, 150.0),
            gesture: None,
            epoch: 0,
            suppress_until: 0.0,
            open_distance: None,
        }
    }
    pub(super) fn sheet(open: bool, height: f64) -> Self {
        let mut motion = Self::new(open, height);
        motion.open_distance = Some(64.0);
        // Composer retains its existing foreground-sheet timing.
        motion.progress.duration = 280.0;
        motion.width.duration = 280.0;
        motion
    }
    pub(super) fn values(&self) -> (f64, f64, bool) {
        (self.progress.to, self.width.to, self.tracking())
    }
    pub(super) fn owns(&self, id: i32) -> bool {
        self.gesture.as_ref().is_some_and(|g| g.id == id)
    }
    pub(super) fn click_allowed(&self) -> bool {
        !self.tracking() && now() >= self.suppress_until
    }
    fn tracking(&self) -> bool {
        self.gesture.as_ref().is_some_and(|g| g.active)
    }
    pub(super) fn sync(&mut self, open: bool, width: f64, time: f64, reduced: bool) {
        // Ignore unchanged props, including an old render queued before release.
        if open != self.observed_open {
            self.observed_open = open;
            self.target = open;
            self.cancel(time, reduced);
            self.progress.retarget(f64::from(open), time, reduced);
        }
        if width != self.width.to {
            self.cancel(time, reduced);
            self.width.retarget(
                width,
                time,
                reduced || self.width.to == 0.0 || self.open_distance.is_some(),
            );
        }
        if reduced {
            self.progress.retarget(self.progress.to, time, true);
            self.width.retarget(self.width.to, time, true);
        }
    }
    pub(super) fn down(&mut self, id: i32, x: f64, y: f64, time: f64) {
        self.epoch = self.epoch.wrapping_add(1);
        self.suppress_until = 0.0;
        self.gesture = Some(Gesture {
            id,
            x,
            y,
            base: self.progress.at(time),
            width: self.width.at(time),
            active: false,
            samples: vec![(time, x)],
        });
    }
    pub(super) fn moved(&mut self, id: i32, x: f64, y: f64, time: f64) -> bool {
        let Some(g) = &mut self.gesture else {
            return false;
        };
        if id != g.id {
            return false;
        }
        let dx = x - g.x;
        let dy = y - g.y;
        if !g.active {
            if dx.abs().max(dy.abs()) < 8.0 {
                return false;
            }
            let p = self.progress.at(time);
            if dy.abs() >= dx.abs() || (p == 0.0 && dx < 0.0) || (p == 1.0 && dx > 0.0) {
                self.gesture = None;
                return false;
            }
            g.base = p;
            g.width = self.width.at(time);
            if g.width <= 0.0 {
                self.gesture = None;
                return false;
            }
            self.width = Tween::still(g.width, self.width.duration);
            g.active = true;
        }
        g.samples.push((time, x));
        while g.samples.len() > 2 && time - g.samples[0].0 > 100.0 {
            g.samples.remove(0);
        }
        let raw = g.base + dx / g.width;
        let p = raw.clamp(0.0, 1.0);
        self.progress = Tween::still(p, self.progress.duration);
        if !(0.0..=1.0).contains(&raw) {
            g.base = p;
            g.x = x;
        }
        true
    }
    pub(super) fn up(&mut self, id: i32, x: f64, y: f64, time: f64, reduced: bool) -> Option<bool> {
        if self.gesture.as_ref()?.id != id {
            return None;
        }
        self.moved(id, x, y, time);
        let g = self.gesture.take()?;
        if !g.active {
            return None;
        }
        let (t, last_x) = g.samples[0];
        let velocity = (x - last_x) / (time - t).max(1.0);
        let open = if let Some(distance) = self.open_distance.filter(|_| !self.target) {
            // A deliberate pull past the history edge, never a tiny fast flick.
            self.progress.to * self.width.to >= distance
        } else if velocity.abs() > 0.45 {
            velocity > 0.0
        } else {
            self.progress.to >= 0.5
        };
        self.target = open;
        self.progress.retarget(f64::from(open), time, reduced);
        self.suppress_until = time + 400.0;
        Some(open)
    }
    pub(super) fn cancel(&mut self, time: f64, reduced: bool) {
        self.gesture = None;
        self.progress
            .retarget(f64::from(self.target), time, reduced);
    }
}

/// Shared by the navigation controls so a drag's compatibility click isn't an
/// action. A fresh pointerdown (or keyboard action) immediately clears the gate.
#[derive(Clone)]
pub(crate) struct ClickGate(Rc<RefCell<Motion>>);
impl ClickGate {
    pub(crate) fn allowed(&self) -> bool {
        self.0.borrow().click_allowed()
    }
}

#[component]
pub(super) fn DrawerMotion(
    open: bool,
    width: f64,
    blocked: bool,
    reduced: bool,
    on_change: EventHandler<bool>,
    children: Element,
) -> Element {
    // This component owns only the shell's attributes. Pointer moves do not
    // rebuild the transcript, sidebar rows or composer passed as children.
    let motion = use_hook(|| Rc::new(RefCell::new(Motion::new(open, width))));
    let gate = motion.clone();
    use_context_provider(|| ClickGate(gate));
    let mut revision = use_signal(|| 0_u64);
    let _ = revision();
    let scale = try_consume_context::<crate::features::appearance::Appearance>()
        .map(|appearance| (appearance.scale)())
        .unwrap_or(1.0);
    let (progress, current_width, tracking) = {
        let mut m = motion.borrow_mut();
        m.sync(open, width, now(), reduced);
        if blocked {
            m.cancel(now(), reduced);
        }
        (m.progress.to, m.width.to, m.tracking())
    };
    let epoch = motion.borrow().epoch;
    let style = format!("--drawer-progress:{progress}; --drawer-width:{current_width};");
    let class = format!(
        "mobile-shell relative flex h-full min-h-0 w-full flex-col overflow-clip{}{}",
        if tracking { " drawer-tracking" } else { "" },
        if reduced { " drawer-reduced" } else { "" }
    );
    let down = motion.clone();
    let moving = motion.clone();
    let up = motion.clone();
    let cancel = motion.clone();
    let leave = motion.clone();
    rsx! {
        div {
            id: "mobile-drawer-motion",
            class, style,
            "data-drawer-gesture": epoch.to_string(),
            "data-drawer-open": open.to_string(),
            "data-drawer-active": (open || tracking).to_string(),
            onpointerdown: move |event: PointerEvent| {
                let mut m = down.borrow_mut();
                if !event.is_primary() { m.cancel(now(), reduced); }
                else if !blocked && event.trigger_button() == Some(dioxus::html::input_data::MouseButton::Primary) {
                    let p = event.client_coordinates();
                    m.down(event.pointer_id(), p.x / scale, p.y / scale, now());
                }
                revision += 1;
            },
            onpointermove: move |event: PointerEvent| {
                let p = event.client_coordinates();
                if moving.borrow_mut().moved(event.pointer_id(), p.x / scale, p.y / scale, now()) {
                    event.prevent_default();
                    event.stop_propagation();
                    revision += 1;
                }
            },
            onpointerup: move |event: PointerEvent| {
                let p = event.client_coordinates();
                let next = up.borrow_mut().up(event.pointer_id(), p.x / scale, p.y / scale, now(), reduced);
                if let Some(open) = next {
                    event.prevent_default();
                    event.stop_propagation();
                    on_change.call(open);
                }
                revision += 1;
            },
            onpointercancel: move |event: PointerEvent| {
                let owned = cancel.borrow().gesture.as_ref().is_some_and(|g| g.id == event.pointer_id());
                if owned { cancel.borrow_mut().cancel(now(), reduced); revision += 1; }
            },
            onpointerleave: move |event: PointerEvent| {
                if event.pointer_type() == "mouse" { leave.borrow_mut().cancel(now(), reduced); revision += 1; }
            },
            onkeydown: move |_| { motion.borrow_mut().suppress_until = 0.0; },
            {children}
        }
    }
}

#[cfg(test)]
mod interruption_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn latest_move_tracks_and_release_settles_once() {
        let mut m = Motion::new(false, 320.0);
        m.down(1, 40.0, 300.0, 1000.0);
        for x in [80.0, 130.0, 200.0] {
            m.moved(1, x, 300.0, 1010.0);
        }
        assert_eq!(m.progress.to, 0.5);
        assert_eq!(m.up(1, 260.0, 300.0, 1100.0, false), Some(true));
        let halfway = m.progress.at(1175.0);
        assert!(halfway > 0.9 && halfway < 1.0);
        assert_eq!(m.progress.at(1380.0), 1.0);
        m.sync(true, 320.0, 1400.0, false);
        assert_eq!(m.progress.at(1500.0), 1.0);
    }
    #[test]
    fn cancel_vertical_and_other_pointer_never_commit() {
        let mut m = Motion::new(false, 320.0);
        m.down(1, 40.0, 300.0, 1000.0);
        assert!(!m.moved(2, 250.0, 300.0, 1010.0));
        assert!(!m.moved(1, 42.0, 400.0, 1020.0));
        assert_eq!(m.up(1, 250.0, 400.0, 1030.0, false), None);
        m.down(1, 40.0, 300.0, 1100.0);
        m.moved(1, 250.0, 300.0, 1150.0);
        m.cancel(1160.0, false);
        assert_eq!(m.progress.at(1500.0), 0.0);
        assert!(!m.target);
    }
    #[test]
    fn reversal_pause_and_edge_have_no_dead_zone() {
        let mut m = Motion::new(false, 320.0);
        m.down(1, 0.0, 300.0, 1000.0);
        m.moved(1, 390.0, 300.0, 1010.0);
        m.moved(1, 370.0, 300.0, 1020.0);
        assert_eq!(m.progress.to * 320.0, 300.0);
        m.moved(1, 100.0, 300.0, 1030.0);
        assert_eq!(m.up(1, 100.0, 300.0, 1300.0, false), Some(false));
        assert_eq!(m.progress.at(1600.0), 0.0);
    }
    #[test]
    fn sidebar_matches_reference_timing_without_changing_composer() {
        let mut drawer = Motion::new(false, 320.0);
        drawer.sync(true, 320.0, 1000.0, false);
        assert_eq!(drawer.progress.at(1075.0), 0.875);
        assert_eq!(drawer.progress.at(1150.0), 1.0);

        let mut sheet = Motion::sheet(false, 378.0);
        sheet.sync(true, 378.0, 1000.0, false);
        assert!(sheet.progress.at(1150.0) < 1.0);
        assert_eq!(sheet.progress.at(1280.0), 1.0);
        sheet.sync(false, 378.0, 1300.0, true);
        assert_eq!(sheet.progress.at(1300.0), 0.0);
        sheet.sync(true, 378.0, 1400.0, false);
        assert_eq!(sheet.progress.at(1540.0), 0.875);
        assert_eq!(sheet.progress.at(1680.0), 1.0);
    }

    #[test]
    fn no_startup_reset_and_reduced_motion_is_instant() {
        let mut m = Motion::new(false, 320.0);
        m.sync(true, 320.0, 1000.0, true);
        assert_eq!(m.progress.at(1000.0), 1.0);
        m.sync(true, 320.0, 1100.0, true);
        assert_eq!(m.progress.to, 1.0);
        m.down(1, 300.0, 300.0, 1200.0);
        m.moved(1, 20.0, 300.0, 1250.0);
        assert_eq!(m.up(1, 20.0, 300.0, 1280.0, true), Some(false));
        assert_eq!(m.progress.at(1280.0), 0.0);
        m.down(1, 30.0, 300.0, 1285.0);
        assert_eq!(m.suppress_until, 0.0);
    }
}
