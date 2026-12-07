//! Holding a phone row or bubble that has no options button (bots, group chats,
//! a bot's reply) opens its sheet, as the design mock's `sidebar/hold.ts` does.
//! After 500 ms without moving, the sheet opens while the finger is still down (`held`: it ignores
//! taps); lifting the finger releases it, and the click that ends a hold never
//! reaches the row. Moving more than 8 px first is a scroll, not a hold. A right
//! click or the menu key opens the sheet settled.
use dioxus::html::input_data::MouseButton;
use dioxus::prelude::*;
use std::time::Duration;

const DELAY: Duration = Duration::from_millis(500);
const SLOP: f64 = 8.0;

/// Where the sheet opened, and whether the finger is still down.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct HoldPoint {
    pub x: f64,
    pub y: f64,
    pub held: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Gesture {
    /// The initiating pointer until it moves before the hold or is released.
    pointer: Option<(i32, f64, f64)>,
    /// Bumped on every press so a stale timer cannot fire for a newer one.
    epoch: u32,
    holding: bool,
    swallow: bool,
}

impl Gesture {
    fn down(&mut self, pointer: i32, x: f64, y: f64) -> u32 {
        self.swallow = false;
        self.epoch = self.epoch.wrapping_add(1);
        self.pointer = Some((pointer, x, y));
        self.epoch
    }
    fn moved(&mut self, pointer: i32, x: f64, y: f64) {
        if !self.holding {
            if let Some((id, sx, sy)) = self.pointer {
                if id == pointer && (x - sx).hypot(y - sy) > SLOP {
                    self.pointer = None;
                }
            }
        }
    }
    /// The timer for press `epoch` ran out: open held if that press is still down.
    fn elapsed(&mut self, epoch: u32) -> Option<HoldPoint> {
        let (_, x, y) = self
            .pointer
            .filter(|_| !self.holding && self.epoch == epoch)?;
        Some(self.fire(x, y, true))
    }
    fn fire(&mut self, x: f64, y: f64, held: bool) -> HoldPoint {
        self.holding = held;
        self.swallow = held;
        HoldPoint { x, y, held }
    }
    /// The finger lifted (or the browser took it). True when that ends a hold.
    fn up(&mut self, pointer: i32) -> bool {
        if !self.pointer.is_some_and(|(id, _, _)| id == pointer) {
            return false;
        }
        self.pointer = None;
        std::mem::take(&mut self.holding)
    }
    /// A context menu request: a touch hold raises one too, which counts as the
    /// hold; a mouse or the keyboard opens the sheet settled.
    fn menu(&mut self, x: f64, y: f64) -> Option<HoldPoint> {
        if self.holding {
            return None;
        }
        Some(match self.pointer {
            Some((_, sx, sy)) => self.fire(sx, sy, true),
            None => self.fire(x, y, false),
        })
    }
    /// True when this click ends a hold and must not reach the row.
    fn click(&mut self) -> bool {
        std::mem::take(&mut self.swallow)
    }
}

/// The handlers a held row wires to its button.
#[derive(Clone, Copy)]
pub(crate) struct Hold {
    gesture: Signal<Gesture>,
    open: Callback<HoldPoint>,
    release: Callback<()>,
}

pub(crate) fn use_hold(open: Callback<HoldPoint>, release: Callback<()>) -> Hold {
    let gesture = use_signal(Gesture::default);
    Hold {
        gesture,
        open,
        release,
    }
}

impl Hold {
    pub fn down(mut self, event: PointerEvent) {
        if !event.is_primary()
            || event.trigger_button() != Some(MouseButton::Primary)
            || self.gesture.peek().pointer.is_some()
        {
            return;
        }
        let point = event.client_coordinates();
        let epoch = self
            .gesture
            .write()
            .down(event.pointer_id(), point.x, point.y);
        spawn(async move {
            futures_timer::Delay::new(DELAY).await;
            let fired = self
                .gesture
                .try_write()
                .ok()
                .and_then(|mut gesture| gesture.elapsed(epoch));
            if let Some(point) = fired {
                self.open.call(point);
            }
        });
    }
    pub fn moved(mut self, event: PointerEvent) {
        let point = event.client_coordinates();
        self.gesture
            .write()
            .moved(event.pointer_id(), point.x, point.y);
    }
    pub fn up(mut self, event: PointerEvent) {
        if self.gesture.write().up(event.pointer_id()) {
            self.release.call(());
        }
    }
    pub fn menu(mut self, event: MouseEvent) {
        event.prevent_default();
        let point = event.client_coordinates();
        if let Some(point) = self.gesture.write().menu(point.x, point.y) {
            self.open.call(point);
        }
    }
    /// Call first in the row's click handler; true means stop there.
    pub fn swallowed(mut self, event: &MouseEvent) -> bool {
        let swallow = self.gesture.write().click();
        if swallow {
            event.prevent_default();
            event.stop_propagation();
        }
        swallow
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hold_opens_held_lifting_releases_it_and_its_click_never_reaches_the_row() {
        let mut gesture = Gesture::default();
        let epoch = gesture.down(1, 10.0, 10.0);
        assert_eq!(
            gesture.elapsed(epoch),
            Some(HoldPoint {
                x: 10.0,
                y: 10.0,
                held: true
            })
        );
        assert!(!gesture.up(2), "a different pointer cannot end the hold");
        assert!(gesture.up(1), "lifting ends the hold");
        assert!(gesture.click(), "the lifting click is swallowed");
        assert!(!gesture.click(), "only that one");
    }

    #[test]
    fn moving_first_is_a_scroll_and_a_quick_tap_is_a_tap() {
        let mut gesture = Gesture::default();
        let epoch = gesture.down(1, 10.0, 10.0);
        gesture.moved(1, 10.0, 40.0);
        assert_eq!(gesture.elapsed(epoch), None);
        let epoch = gesture.down(1, 10.0, 10.0);
        gesture.moved(1, 12.0, 14.0);
        assert!(!gesture.up(1), "a tap is not a hold");
        assert_eq!(gesture.elapsed(epoch), None);
        assert!(!gesture.click(), "a tap reaches the row");
    }

    #[test]
    fn a_stale_timer_cannot_open_for_a_newer_press() {
        let mut gesture = Gesture::default();
        let first = gesture.down(1, 0.0, 0.0);
        gesture.up(1);
        let second = gesture.down(2, 5.0, 5.0);
        assert_eq!(gesture.elapsed(first), None);
        assert!(gesture.elapsed(second).is_some());
    }

    #[test]
    fn a_right_click_opens_settled_and_a_touch_menu_counts_as_the_hold() {
        let mut gesture = Gesture::default();
        assert_eq!(
            gesture.menu(150.0, 30.0),
            Some(HoldPoint {
                x: 150.0,
                y: 30.0,
                held: false
            })
        );
        assert!(!gesture.click());
        gesture.down(1, 10.0, 10.0);
        assert_eq!(
            gesture.menu(0.0, 0.0),
            Some(HoldPoint {
                x: 10.0,
                y: 10.0,
                held: true
            })
        );
        assert_eq!(gesture.menu(0.0, 0.0), None, "already holding");
        assert!(gesture.up(1));
    }
}
