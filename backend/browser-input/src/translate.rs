//! The viewer's events as input device actions, with what is held between them.

use crate::keys::{self, CAPS_LOCK, NUM_LOCK};
use kanto_contracts::browser::{BrowserInputEvent, WHEEL_LINE_PIXELS};
use std::time::{Duration, Instant};

/// One mouse wheel notch: the three lines a browser scrolls for it.
pub(crate) const NOTCH_PIXELS: f64 = 3.0 * WHEEL_LINE_PIXELS;
/// A touchpad scroll ends when no movement comes for this long. The browser then runs
/// its own fling from the finger's last speed.
pub(crate) const PAN_IDLE: Duration = Duration::from_millis(150);

// Linux input event codes for the mouse buttons.
const BUTTON_LEFT: u32 = 0x110;
const BUTTON_RIGHT: u32 = 0x111;
const BUTTON_MIDDLE: u32 = 0x112;
const BUTTON_SIDE: u32 = 0x113;
const BUTTON_EXTRA: u32 = 0x114;

/// Where the page sits in the browser window, in device pixels.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub window_width: u32,
    pub window_height: u32,
}

impl Area {
    fn plausible(&self) -> bool {
        self.window_width > 0
            && self.window_height > 0
            && self.width > 0
            && self.height > 0
            && self.x >= 0
            && self.y >= 0
    }

    /// A point given as fractions of the page, in window pixels.
    fn point(&self, x: f64, y: f64) -> (u32, u32) {
        let place = |offset: i32, side: u32, window: u32, fraction: f64| {
            let fraction = if fraction.is_finite() {
                fraction.clamp(0.0, 1.0)
            } else {
                0.0
            };
            let at = f64::from(offset) + fraction * f64::from(side.saturating_sub(1));
            (at.round() as u32).min(window.saturating_sub(1))
        };
        (
            place(self.x, self.width, self.window_width, x),
            place(self.y, self.height, self.window_height, y),
        )
    }
}

/// One action of the input devices. Pointer actions are grouped into frames by the
/// device: one frame per viewer event.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Op {
    Motion {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    Button {
        code: u32,
        down: bool,
    },
    /// Whole mouse wheel notches, as a wheel's own clicks.
    Notches {
        x: i32,
        y: i32,
    },
    /// A touchpad's finger scroll, in pixels.
    Pan {
        x: f64,
        y: f64,
    },
    /// The fingers left the touchpad.
    PanStop,
    /// The end of one pointer event.
    Frame,
    Key {
        code: u32,
        down: bool,
    },
    Modifiers {
        depressed: u32,
        locked: u32,
    },
    /// A key as the engine takes it on its picture socket: the DOM code and key, and the
    /// modifiers held after it (bit 0 Shift, 1 Control, 2 Alt, 3 Meta).
    DomKey {
        down: bool,
        modifiers: u8,
        code: String,
        key: String,
    },
    /// Committed text for the display's keyboard to type by key symbol, with no modifier.
    /// `depressed` and `locked` are the modifiers to put back after it.
    Text {
        text: String,
        depressed: u32,
        locked: u32,
    },
    /// The viewer let go of the page; the engine lets go of anything still held.
    Leave,
}

/// The longest DOM code or key the engine's key message carries, in bytes.
pub(crate) const MAX_DOM_TEXT: usize = 32;

pub(crate) struct Translator {
    area: Option<Area>,
    viewer: Option<String>,
    pointer: Option<(u32, u32)>,
    buttons: Vec<u32>,
    keys: Vec<u32>,
    locked: u32,
    /// Wheel distance not yet a whole notch, in 120ths of a notch.
    notches: (i64, i64),
    /// When the touchpad last moved, while a finger scroll is under way.
    pan: Option<Instant>,
    /// Held keys by DOM code and key, when the engine takes keys itself; `None` for the
    /// display's keyboard device.
    dom_keys: Option<Vec<(String, String)>>,
}

impl Translator {
    pub(crate) fn new() -> Self {
        Self {
            area: None,
            viewer: None,
            pointer: None,
            buttons: Vec::new(),
            keys: Vec::new(),
            locked: 0,
            notches: (0, 0),
            pan: None,
            dom_keys: None,
        }
    }

    /// For an engine that takes DOM keys on its picture socket rather than a keyboard
    /// device: keys keep their DOM code and key, and repeats go on to the engine, which
    /// has no key repeat of its own.
    pub(crate) fn engine() -> Self {
        Self {
            dom_keys: Some(Vec::new()),
            ..Self::new()
        }
    }

    pub(crate) fn set_area(&mut self, area: Area) {
        if area.plausible() {
            if self.area.is_some_and(|old| old != area) {
                // The page moved in the window: the next event places the pointer again.
                self.pointer = None;
            }
            self.area = Some(area);
        }
    }

    /// When a finger scroll ends if nothing else comes.
    pub(crate) fn deadline(&self) -> Option<Instant> {
        self.pan.map(|last| last + PAN_IDLE)
    }

    pub(crate) fn idle(&mut self, now: Instant) -> Vec<Op> {
        let mut ops = Vec::new();
        if self.pan.is_some_and(|last| now >= last + PAN_IDLE) {
            self.end_pan(&mut ops);
        }
        ops
    }

    pub(crate) fn event(
        &mut self,
        viewer: &str,
        event: &BrowserInputEvent,
        now: Instant,
    ) -> Vec<Op> {
        let mut ops = Vec::new();
        if self
            .viewer
            .as_deref()
            .is_some_and(|current| current != viewer)
        {
            ops.extend(self.release(now));
        }
        self.viewer = Some(viewer.to_owned());
        match event {
            BrowserInputEvent::Move { x, y } => {
                if self.move_to(*x, *y, &mut ops) {
                    ops.push(Op::Frame);
                }
            }
            BrowserInputEvent::Button { x, y, button, down } => {
                let Some(code) = button_code(*button) else {
                    return ops;
                };
                let held = self.buttons.contains(&code);
                if held == *down || (*down && self.area.is_none()) {
                    return ops;
                }
                self.end_pan(&mut ops);
                self.move_to(*x, *y, &mut ops);
                if *down {
                    self.buttons.push(code);
                } else {
                    self.buttons.retain(|held| *held != code);
                }
                ops.push(Op::Button { code, down: *down });
                ops.push(Op::Frame);
            }
            BrowserInputEvent::Wheel {
                x,
                y,
                dx,
                dy,
                notch,
            } => {
                if self.area.is_none() {
                    return ops;
                }
                let moved = self.move_to(*x, *y, &mut ops);
                if *notch {
                    self.end_pan(&mut ops);
                    // Counted in 120ths of a notch, as high-resolution wheels report.
                    let whole = |rest: &mut i64, delta: f64| {
                        let total = *rest + (delta * 120.0 / NOTCH_PIXELS).round() as i64;
                        *rest = total % 120;
                        (total / 120) as i32
                    };
                    let x = whole(&mut self.notches.0, *dx);
                    let y = whole(&mut self.notches.1, *dy);
                    if x != 0 || y != 0 {
                        ops.push(Op::Notches { x, y });
                        ops.push(Op::Frame);
                    } else if moved {
                        ops.push(Op::Frame);
                    }
                } else {
                    self.notches = (0, 0);
                    if *dx != 0.0 || *dy != 0.0 {
                        self.pan = Some(now);
                        ops.push(Op::Pan { x: *dx, y: *dy });
                        ops.push(Op::Frame);
                    } else if moved {
                        ops.push(Op::Frame);
                    }
                }
            }
            BrowserInputEvent::Key { code, key, down } => {
                if self.dom_keys.is_some() {
                    self.dom_key(code, key, *down, &mut ops);
                } else {
                    self.key(code, key, *down, &mut ops);
                }
            }
            BrowserInputEvent::Text { text } => self.text(text, &mut ops),
        }
        ops
    }

    /// Lets go of what `viewer` holds; another viewer's input is left alone.
    pub(crate) fn release_viewer(&mut self, viewer: &str, now: Instant) -> Vec<Op> {
        if self.viewer.as_deref() == Some(viewer) {
            self.release(now)
        } else {
            Vec::new()
        }
    }

    /// Lets go of every button and key and ends a finger scroll.
    pub(crate) fn release(&mut self, _now: Instant) -> Vec<Op> {
        let mut ops = Vec::new();
        self.end_pan(&mut ops);
        if !self.buttons.is_empty() {
            for code in self.buttons.drain(..) {
                ops.push(Op::Button { code, down: false });
            }
            ops.push(Op::Frame);
        }
        let modifiers = keys::modifiers(&self.keys);
        for code in self.keys.drain(..) {
            ops.push(Op::Key { code, down: false });
        }
        if modifiers != 0 {
            ops.push(Op::Modifiers {
                depressed: 0,
                locked: self.locked,
            });
        }
        if let Some(held) = &mut self.dom_keys {
            // Last pressed first, so modifiers still apply to the keys pressed with them.
            while let Some((code, key)) = held.pop() {
                ops.push(Op::DomKey {
                    down: false,
                    modifiers: dom_modifiers(held),
                    code,
                    key,
                });
            }
            ops.push(Op::Leave);
        }
        self.notches = (0, 0);
        self.viewer = None;
        ops
    }

    fn end_pan(&mut self, ops: &mut Vec<Op>) {
        if self.pan.take().is_some() {
            ops.push(Op::PanStop);
            ops.push(Op::Frame);
        }
    }

    /// Moves the pointer to a point given as fractions of the page. False when it was
    /// already there or the page's place is not known yet.
    fn move_to(&mut self, x: f64, y: f64, ops: &mut Vec<Op>) -> bool {
        let Some(area) = self.area else {
            return false;
        };
        let point = area.point(x, y);
        if self.pointer == Some(point) {
            return false;
        }
        self.pointer = Some(point);
        ops.push(Op::Motion {
            x: point.0,
            y: point.1,
            width: area.window_width,
            height: area.window_height,
        });
        true
    }

    fn key(&mut self, code: &str, key: &str, down: bool, ops: &mut Vec<Op>) {
        let Some(evdev) = keys::evdev(code) else {
            return;
        };
        let held = self.keys.contains(&evdev);
        if held == down {
            // The browser repeats a held key itself, as with a local keyboard.
            return;
        }
        let before = keys::modifiers(&self.keys);
        if down {
            // The viewer's Caps Lock and Num Lock, as the key it typed shows them.
            let locked = keys::locks_for(code, key, before, self.locked);
            if locked != self.locked {
                self.locked = locked;
                ops.push(Op::Modifiers {
                    depressed: before,
                    locked,
                });
            }
            self.keys.push(evdev);
        } else {
            self.keys.retain(|held| *held != evdev);
        }
        ops.push(Op::Key { code: evdev, down });
        if down && code == "CapsLock" {
            self.locked ^= CAPS_LOCK;
        } else if down && code == "NumLock" {
            self.locked ^= NUM_LOCK;
        }
        let after = keys::modifiers(&self.keys);
        if after != before || (down && matches!(code, "CapsLock" | "NumLock")) {
            ops.push(Op::Modifiers {
                depressed: after,
                locked: self.locked,
            });
        }
    }

    /// A key for the engine. A key held already is a repeat and goes on; letting go of a
    /// key that is not held sends nothing.
    fn dom_key(&mut self, code: &str, key: &str, down: bool, ops: &mut Vec<Op>) {
        let Some(held) = &mut self.dom_keys else {
            return;
        };
        if code.is_empty() || code.len() > MAX_DOM_TEXT || !code.is_ascii() {
            return;
        }
        // A longer key value is no key the engine knows.
        let key = if key.is_empty() || key.len() > MAX_DOM_TEXT {
            "Unidentified"
        } else {
            key
        };
        let at = held.iter().position(|(name, _)| name == code);
        if down {
            if at.is_none() {
                held.push((code.to_owned(), key.to_owned()));
            }
        } else {
            let Some(at) = at else {
                return;
            };
            held.remove(at);
        }
        ops.push(Op::DomKey {
            down,
            modifiers: dom_modifiers(held),
            code: code.to_owned(),
            key: key.to_owned(),
        });
    }

    /// Committed text. The display's keyboard types it by key symbol with no modifier and
    /// then puts back the ones held, so Ctrl, Alt or Caps Lock never change it. The engine
    /// takes each character as a key with no code, pressed and let go with no modifier.
    /// Nothing of the text stays held.
    fn text(&mut self, text: &str, ops: &mut Vec<Op>) {
        if text.is_empty() {
            return;
        }
        if self.dom_keys.is_none() {
            ops.push(Op::Text {
                text: text.to_owned(),
                depressed: keys::modifiers(&self.keys),
                locked: self.locked,
            });
            return;
        }
        for character in text.chars() {
            let key = character.to_string();
            for down in [true, false] {
                ops.push(Op::DomKey {
                    down,
                    modifiers: 0,
                    code: String::new(),
                    key: key.clone(),
                });
            }
        }
    }
}

/// The engine key message's modifier bits for the held keys: bit 0 Shift, 1 Control,
/// 2 Alt, 3 Meta.
pub(crate) fn dom_modifiers(held: &[(String, String)]) -> u8 {
    held.iter().fold(0, |bits, (code, _)| {
        bits | match code.as_str() {
            "ShiftLeft" | "ShiftRight" => 1,
            "ControlLeft" | "ControlRight" => 2,
            "AltLeft" | "AltRight" => 4,
            "MetaLeft" | "MetaRight" => 8,
            _ => 0,
        }
    })
}

/// The DOM button number of a Linux button code.
pub(crate) fn dom_button(code: u32) -> Option<u8> {
    Some(match code {
        BUTTON_LEFT => 0,
        BUTTON_MIDDLE => 1,
        BUTTON_RIGHT => 2,
        BUTTON_SIDE => 3,
        BUTTON_EXTRA => 4,
        _ => return None,
    })
}

fn button_code(button: u8) -> Option<u32> {
    Some(match button {
        0 => BUTTON_LEFT,
        1 => BUTTON_MIDDLE,
        2 => BUTTON_RIGHT,
        3 => BUTTON_SIDE,
        4 => BUTTON_EXTRA,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::keys::{CONTROL, SHIFT};

    const AREA: Area = Area {
        x: 0,
        y: 80,
        width: 1281,
        height: 801,
        window_width: 1281,
        window_height: 881,
    };

    fn translator() -> (Translator, Instant) {
        let now = Instant::now();
        let mut translator = Translator::new();
        translator.set_area(AREA);
        (translator, now)
    }

    fn wheel(dy: f64, notch: bool) -> BrowserInputEvent {
        BrowserInputEvent::Wheel {
            x: 0.5,
            y: 0.5,
            dx: 0.0,
            dy,
            notch,
        }
    }

    fn key(code: &str, key: &str, down: bool) -> BrowserInputEvent {
        BrowserInputEvent::Key {
            code: code.into(),
            key: key.into(),
            down,
        }
    }

    #[test]
    fn page_points_land_in_the_window_below_its_toolbars() {
        let (mut t, now) = translator();
        assert_eq!(
            t.event("v", &BrowserInputEvent::Move { x: 0.5, y: 0.0 }, now),
            [
                Op::Motion {
                    x: 640,
                    y: 80,
                    width: 1281,
                    height: 881
                },
                Op::Frame
            ]
        );
        // The same spot again is no new motion.
        assert!(t
            .event("v", &BrowserInputEvent::Move { x: 0.5, y: 0.0 }, now)
            .is_empty());
        let corner = t.event("v", &BrowserInputEvent::Move { x: 1.0, y: 1.0 }, now);
        assert_eq!(
            corner[0],
            Op::Motion {
                x: 1280,
                y: 880,
                width: 1281,
                height: 881
            }
        );
    }

    #[test]
    fn nothing_points_before_the_page_has_a_place() {
        let now = Instant::now();
        let mut t = Translator::new();
        assert!(t.event("v", &wheel(57.0, true), now).is_empty());
        let click = BrowserInputEvent::Button {
            x: 0.5,
            y: 0.5,
            button: 0,
            down: true,
        };
        assert!(t.event("v", &click, now).is_empty());
    }

    #[test]
    fn wheel_steps_become_whole_notches_and_keep_the_rest() {
        let (mut t, now) = translator();
        let ops = t.event("v", &wheel(57.0, true), now);
        assert_eq!(&ops[1..], [Op::Notches { x: 0, y: 1 }, Op::Frame]);
        // A third of a notch waits for more.
        assert!(t.event("v", &wheel(19.0, true), now).is_empty());
        assert!(t.event("v", &wheel(19.0, true), now).is_empty());
        assert_eq!(
            t.event("v", &wheel(19.0, true), now),
            [Op::Notches { x: 0, y: 1 }, Op::Frame]
        );
        assert_eq!(
            t.event("v", &wheel(-171.0, true), now),
            [Op::Notches { x: 0, y: -3 }, Op::Frame]
        );
    }

    #[test]
    fn touchpad_pixels_pan_and_stop_when_the_fingers_rest() {
        let (mut t, now) = translator();
        let ops = t.event("v", &wheel(24.0, false), now);
        assert_eq!(&ops[1..], [Op::Pan { x: 0.0, y: 24.0 }, Op::Frame]);
        assert_eq!(t.deadline(), Some(now + PAN_IDLE));
        assert!(t.idle(now + PAN_IDLE / 2).is_empty());
        assert_eq!(t.idle(now + PAN_IDLE), [Op::PanStop, Op::Frame]);
        assert_eq!(t.deadline(), None);
        // A wheel notch ends a pan at once.
        t.event("v", &wheel(10.0, false), now);
        let ops = t.event("v", &wheel(57.0, true), now);
        assert_eq!(
            ops,
            [
                Op::PanStop,
                Op::Frame,
                Op::Notches { x: 0, y: 1 },
                Op::Frame
            ]
        );
    }

    #[test]
    fn buttons_press_once_and_another_viewer_lets_go_first() {
        let (mut t, now) = translator();
        let down = BrowserInputEvent::Button {
            x: 0.0,
            y: 0.0,
            button: 0,
            down: true,
        };
        let ops = t.event("a", &down, now);
        assert_eq!(
            &ops[1..],
            [
                Op::Button {
                    code: BUTTON_LEFT,
                    down: true
                },
                Op::Frame
            ]
        );
        assert!(t.event("a", &down, now).is_empty());
        let ops = t.event("b", &key("KeyA", "a", true), now);
        assert_eq!(
            ops,
            [
                Op::Button {
                    code: BUTTON_LEFT,
                    down: false
                },
                Op::Frame,
                Op::Key {
                    code: 30,
                    down: true
                },
            ]
        );
        // Releasing a viewer that holds nothing now sends nothing for it.
        assert!(t.release_viewer("a", now).is_empty());
        assert_eq!(
            t.release_viewer("b", now),
            [Op::Key {
                code: 30,
                down: false
            }]
        );
    }

    #[test]
    fn modifiers_follow_held_keys_and_repeats_are_the_browsers() {
        let (mut t, now) = translator();
        assert_eq!(
            t.event("v", &key("ControlLeft", "Control", true), now),
            [
                Op::Key {
                    code: 29,
                    down: true
                },
                Op::Modifiers {
                    depressed: CONTROL,
                    locked: 0
                }
            ]
        );
        assert_eq!(
            t.event("v", &key("KeyC", "c", true), now),
            [Op::Key {
                code: 46,
                down: true
            }]
        );
        assert!(t.event("v", &key("KeyC", "c", true), now).is_empty());
        t.event("v", &key("KeyC", "c", false), now);
        assert_eq!(
            t.release(now),
            [
                Op::Key {
                    code: 29,
                    down: false
                },
                Op::Modifiers {
                    depressed: 0,
                    locked: 0
                }
            ]
        );
    }

    #[test]
    fn caps_lock_follows_the_letters_the_viewer_typed() {
        let (mut t, now) = translator();
        // An upper-case letter without Shift: the viewer's Caps Lock is on.
        assert_eq!(
            t.event("v", &key("KeyA", "A", true), now),
            [
                Op::Modifiers {
                    depressed: 0,
                    locked: CAPS_LOCK
                },
                Op::Key {
                    code: 30,
                    down: true
                }
            ]
        );
        t.event("v", &key("KeyA", "A", false), now);
        // Shift with Caps Lock gives lower case; the lock stays.
        t.event("v", &key("ShiftLeft", "Shift", true), now);
        assert_eq!(
            t.event("v", &key("KeyB", "b", true), now),
            [Op::Key {
                code: 48,
                down: true
            }]
        );
        t.event("v", &key("KeyB", "b", false), now);
        let ops = t.event("v", &key("ShiftLeft", "Shift", false), now);
        assert_eq!(
            ops.last(),
            Some(&Op::Modifiers {
                depressed: 0,
                locked: CAPS_LOCK
            })
        );
        assert_ne!(SHIFT, 0);
    }

    #[test]
    fn unknown_keys_and_buttons_are_skipped() {
        let (mut t, now) = translator();
        assert!(t.event("v", &key("Fn", "Fn", true), now).is_empty());
        let odd = BrowserInputEvent::Button {
            x: 0.0,
            y: 0.0,
            button: 9,
            down: true,
        };
        assert!(t.event("v", &odd, now).is_empty());
    }

    fn dom(down: bool, modifiers: u8, code: &str, key: &str) -> Op {
        Op::DomKey {
            down,
            modifiers,
            code: code.into(),
            key: key.into(),
        }
    }

    #[test]
    fn engine_keys_keep_their_dom_names_modifiers_and_repeats() {
        let now = Instant::now();
        let mut t = Translator::engine();
        t.set_area(AREA);
        assert_eq!(
            t.event("v", &key("ShiftLeft", "Shift", true), now),
            [dom(true, 1, "ShiftLeft", "Shift")]
        );
        assert_eq!(
            t.event("v", &key("KeyA", "A", true), now),
            [dom(true, 1, "KeyA", "A")]
        );
        // The engine has no key repeat: a held key's repeats go on.
        assert_eq!(
            t.event("v", &key("KeyA", "A", true), now),
            [dom(true, 1, "KeyA", "A")]
        );
        assert_eq!(
            t.event("v", &key("ControlRight", "Control", true), now),
            [dom(true, 3, "ControlRight", "Control")]
        );
        assert_eq!(
            t.event("v", &key("AltLeft", "Alt", true), now),
            [dom(true, 7, "AltLeft", "Alt")]
        );
        assert_eq!(
            t.event("v", &key("MetaRight", "Meta", true), now),
            [dom(true, 15, "MetaRight", "Meta")]
        );
        // A key the display's keyboard has no code for still reaches the engine.
        assert_eq!(
            t.event("v", &key("Fn", "Fn", true), now),
            [dom(true, 15, "Fn", "Fn")]
        );
        // Letting go of a key that is not held sends nothing.
        assert!(t.event("v", &key("KeyZ", "z", false), now).is_empty());
        // Release lets go of the last pressed first, then leaves the page.
        assert_eq!(
            t.release(now),
            [
                dom(false, 15, "Fn", "Fn"),
                dom(false, 7, "MetaRight", "Meta"),
                dom(false, 3, "AltLeft", "Alt"),
                dom(false, 1, "ControlRight", "Control"),
                dom(false, 1, "KeyA", "A"),
                dom(false, 0, "ShiftLeft", "Shift"),
                Op::Leave,
            ]
        );
    }

    #[test]
    fn engine_keys_too_long_for_the_message_are_cut_or_skipped() {
        let now = Instant::now();
        let mut t = Translator::engine();
        let long = "x".repeat(MAX_DOM_TEXT + 1);
        assert!(t.event("v", &key(&long, "a", true), now).is_empty());
        assert!(t.event("v", &key("Ключ", "a", true), now).is_empty());
        assert_eq!(
            t.event("v", &key("KeyQ", &long, true), now),
            [dom(true, 0, "KeyQ", "Unidentified")]
        );
        // Exactly the longest the message carries goes as it is.
        let longest = "é".repeat(MAX_DOM_TEXT / 2);
        assert_eq!(
            t.event("v", &key("KeyW", &longest, true), now),
            [dom(true, 0, "KeyW", &longest)]
        );
    }

    #[test]
    fn engine_pointer_uses_the_same_page_mapping_and_ends_with_leave() {
        let now = Instant::now();
        let mut t = Translator::engine();
        t.set_area(AREA);
        let down = BrowserInputEvent::Button {
            x: 0.5,
            y: 0.0,
            button: 2,
            down: true,
        };
        assert_eq!(
            t.event("a", &down, now),
            [
                Op::Motion {
                    x: 640,
                    y: 80,
                    width: 1281,
                    height: 881
                },
                Op::Button {
                    code: BUTTON_RIGHT,
                    down: true
                },
                Op::Frame
            ]
        );
        // Another viewer takes over: the first lets go and leaves first.
        let ops = t.event("b", &BrowserInputEvent::Move { x: 0.5, y: 0.0 }, now);
        assert_eq!(
            ops,
            [
                Op::Button {
                    code: BUTTON_RIGHT,
                    down: false
                },
                Op::Frame,
                Op::Leave,
            ]
        );
        assert_eq!(dom_button(BUTTON_RIGHT), Some(2));
        assert_eq!(dom_button(0x115), None);
    }
    #[test]
    fn text_types_with_no_modifier_and_puts_back_the_held_ones() {
        let (mut t, now) = translator();
        t.event("v", &key("ShiftLeft", "Shift", true), now);
        let text = BrowserInputEvent::Text {
            text: "日本".into(),
        };
        assert_eq!(
            t.event("v", &text, now),
            [Op::Text {
                text: "日本".into(),
                depressed: SHIFT,
                locked: 0
            }]
        );
        // Nothing of the text stays held: letting go lets go of Shift alone.
        assert_eq!(
            t.release(now),
            [
                Op::Key {
                    code: 42,
                    down: false
                },
                Op::Modifiers {
                    depressed: 0,
                    locked: 0
                }
            ]
        );
        let empty = BrowserInputEvent::Text {
            text: String::new(),
        };
        assert!(t.event("v", &empty, now).is_empty());
    }

    #[test]
    fn engine_text_goes_as_keys_without_a_code_and_nothing_stays_held() {
        let now = Instant::now();
        let mut t = Translator::engine();
        t.set_area(AREA);
        t.event("v", &key("ShiftLeft", "Shift", true), now);
        let text = BrowserInputEvent::Text {
            text: "é日".into()
        };
        assert_eq!(
            t.event("v", &text, now),
            [
                dom(true, 0, "", "é"),
                dom(false, 0, "", "é"),
                dom(true, 0, "", "日"),
                dom(false, 0, "", "日"),
            ]
        );
        assert_eq!(
            t.release(now),
            [dom(false, 0, "ShiftLeft", "Shift"), Op::Leave]
        );
    }
}
