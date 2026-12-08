//! Live input for an engine that takes it on its picture socket (Windows and macOS). Each
//! device action becomes one short message, one opcode byte and a fixed little-endian
//! body, with a sequence number the engine answers with the time it dispatched it:
//!
//! | message | byte | body |
//! |---|---|---|
//! | move | `m` | f32 x, f32 y, u32 seq |
//! | button | `b` | f32 x, f32 y, u8 DOM button, u8 down, u32 seq |
//! | wheel | `w` | f32 x, f32 y, f32 dx, f32 dy (CSS px), u8 kind, u32 seq |
//! | key | `k` | u8 down, u8 modifiers, u32 seq, u8 n, code (n bytes), u8 m, key (m bytes) |
//! | leave | `l` | u32 seq |
//!
//! Points are window device pixels, the space the engine's pictures are cut from. A wheel
//! is a whole mouse notch (kind 0) or a finger scroll that begins (1), moves (2) and ends
//! (3); the scroll ends here, when the fingers rest, as on the display's own touchpad.

use crate::translate::{dom_button, Op, MAX_DOM_TEXT, NOTCH_PIXELS};
use std::collections::VecDeque;
use std::sync::mpsc;

pub(crate) const WHEEL_NOTCH: u8 = 0;
pub(crate) const PAN_BEGIN: u8 = 1;
pub(crate) const PAN_UPDATE: u8 = 2;
pub(crate) const PAN_END: u8 = 3;
/// Traced events waiting for the engine's answer, at most. A stuck engine never answers,
/// and the oldest are dropped.
const MAX_WAITING: usize = 4096;

pub(crate) fn encode_move(x: f32, y: f32, seq: u32) -> Vec<u8> {
    let mut message = Vec::with_capacity(13);
    message.push(b'm');
    message.extend_from_slice(&x.to_le_bytes());
    message.extend_from_slice(&y.to_le_bytes());
    message.extend_from_slice(&seq.to_le_bytes());
    message
}

pub(crate) fn encode_button(x: f32, y: f32, button: u8, down: bool, seq: u32) -> Vec<u8> {
    let mut message = Vec::with_capacity(15);
    message.push(b'b');
    message.extend_from_slice(&x.to_le_bytes());
    message.extend_from_slice(&y.to_le_bytes());
    message.push(button);
    message.push(u8::from(down));
    message.extend_from_slice(&seq.to_le_bytes());
    message
}

pub(crate) fn encode_wheel(x: f32, y: f32, dx: f32, dy: f32, kind: u8, seq: u32) -> Vec<u8> {
    let mut message = Vec::with_capacity(22);
    message.push(b'w');
    for value in [x, y, dx, dy] {
        message.extend_from_slice(&value.to_le_bytes());
    }
    message.push(kind);
    message.extend_from_slice(&seq.to_le_bytes());
    message
}

/// None when the code or key is longer than the message carries; the translation keeps
/// them short enough.
pub(crate) fn encode_key(
    down: bool,
    modifiers: u8,
    code: &str,
    key: &str,
    seq: u32,
) -> Option<Vec<u8>> {
    if code.len() > MAX_DOM_TEXT || key.len() > MAX_DOM_TEXT {
        return None;
    }
    let mut message = Vec::with_capacity(9 + code.len() + key.len());
    message.push(b'k');
    message.push(u8::from(down));
    message.push(modifiers);
    message.extend_from_slice(&seq.to_le_bytes());
    message.push(code.len() as u8);
    message.extend_from_slice(code.as_bytes());
    message.push(key.len() as u8);
    message.extend_from_slice(key.as_bytes());
    Some(message)
}

pub(crate) fn encode_leave(seq: u32) -> Vec<u8> {
    let mut message = Vec::with_capacity(5);
    message.push(b'l');
    message.extend_from_slice(&seq.to_le_bytes());
    message
}

/// True when `seq` was sent no later than `answered`, counting across the wrap.
fn answered_by(seq: u32, answered: u32) -> bool {
    (answered.wrapping_sub(seq) as i32) >= 0
}

pub(crate) struct Engine {
    out: mpsc::Sender<Vec<u8>>,
    /// The pointer's last point; buttons and wheels happen there.
    pointer: (f32, f32),
    panning: bool,
    seq: u32,
    /// Traced events by the sequence number of their last message, oldest first.
    waiting: VecDeque<(u32, u64)>,
    closed: bool,
}

impl Engine {
    pub(crate) fn new(out: mpsc::Sender<Vec<u8>>) -> Self {
        Self {
            out,
            pointer: (0.0, 0.0),
            panning: false,
            seq: 0,
            waiting: VecDeque::new(),
            closed: false,
        }
    }

    /// Sends the messages for `ops`. A traced event waits for the engine's answer to its
    /// last message.
    pub(crate) fn apply(&mut self, ops: &[Op], traced: Option<u64>) {
        let mut last = None;
        for op in ops {
            let Some(message) = self.message(op) else {
                continue;
            };
            last = Some(self.seq);
            if !self.closed && self.out.send(message).is_err() {
                // The runtime stopped reading: the browser is closing.
                tracing::debug!("browser input has no engine to send to");
                self.closed = true;
            }
        }
        if let (Some(stamp), Some(seq)) = (traced, last) {
            if self.waiting.len() == MAX_WAITING {
                self.waiting.pop_front();
            }
            self.waiting.push_back((seq, stamp));
        }
    }

    /// The engine dispatched message `seq` at `at`. It answers every message it
    /// dispatches, in order, but never the ones its queue dropped on an overflow or a
    /// reconnect: a traced event still waiting on an earlier message was lost, so it is
    /// let go untimed rather than waited for. Returns the traced event's stamp when
    /// `seq` was the last message of one.
    pub(crate) fn ack(&mut self, seq: u32, at: u64) -> Option<u64> {
        while let Some(&(sent, stamp)) = self.waiting.front() {
            if !answered_by(sent, seq) {
                break;
            }
            self.waiting.pop_front();
            if sent == seq {
                crate::trace_at(stamp, "dispatched", at);
                return Some(stamp);
            }
        }
        None
    }

    fn next_seq(&mut self) -> u32 {
        self.seq = self.seq.wrapping_add(1);
        self.seq
    }

    fn message(&mut self, op: &Op) -> Option<Vec<u8>> {
        let (x, y) = self.pointer;
        Some(match op {
            Op::Motion { x, y, .. } => {
                self.pointer = (*x as f32, *y as f32);
                encode_move(self.pointer.0, self.pointer.1, self.next_seq())
            }
            Op::Button { code, down } => {
                let button = dom_button(*code)?;
                encode_button(x, y, button, *down, self.next_seq())
            }
            Op::Notches { x: across, y: down } => {
                let pixels = |count: i32| (f64::from(count) * NOTCH_PIXELS) as f32;
                let seq = self.next_seq();
                encode_wheel(x, y, pixels(*across), pixels(*down), WHEEL_NOTCH, seq)
            }
            Op::Pan { x: dx, y: dy } => {
                let kind = if self.panning { PAN_UPDATE } else { PAN_BEGIN };
                self.panning = true;
                let seq = self.next_seq();
                encode_wheel(x, y, *dx as f32, *dy as f32, kind, seq)
            }
            Op::PanStop => {
                if !self.panning {
                    return None;
                }
                self.panning = false;
                encode_wheel(x, y, 0.0, 0.0, PAN_END, self.next_seq())
            }
            Op::DomKey {
                down,
                modifiers,
                code,
                key,
            } => {
                // Checked before the number is taken, so a skipped key leaves no gap.
                if code.len() > MAX_DOM_TEXT || key.len() > MAX_DOM_TEXT {
                    return None;
                }
                let seq = self.next_seq();
                encode_key(*down, *modifiers, code, key, seq)?
            }
            Op::Leave => {
                self.panning = false;
                encode_leave(self.next_seq())
            }
            // Frames group a display's pointer events; keys and text for the display's
            // own keyboard. The engine's text comes as keys.
            Op::Frame | Op::Key { .. } | Op::Modifiers { .. } | Op::Text { .. } => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::translate::{Area, Translator};
    use kanto_contracts::browser::BrowserInputEvent;
    use std::time::Instant;

    #[test]
    fn messages_are_byte_exact() {
        assert_eq!(
            encode_move(1.5, -2.0, 0x0403_0201),
            [b'm', 0, 0, 0xc0, 0x3f, 0, 0, 0, 0xc0, 1, 2, 3, 4]
        );
        assert_eq!(
            encode_button(1.0, 2.0, 2, true, 7),
            [b'b', 0, 0, 0x80, 0x3f, 0, 0, 0, 0x40, 2, 1, 7, 0, 0, 0]
        );
        assert_eq!(
            encode_wheel(0.0, 1.0, -57.0, 0.5, PAN_END, 0xffff_fffe),
            [
                b'w', 0, 0, 0, 0, 0, 0, 0x80, 0x3f, 0, 0, 0x64, 0xc2, 0, 0, 0, 0x3f, 3, 0xfe, 0xff,
                0xff, 0xff
            ]
        );
        assert_eq!(
            encode_key(true, 0b0101, "KeyA", "Å", 9).unwrap(),
            [b'k', 1, 5, 9, 0, 0, 0, 4, b'K', b'e', b'y', b'A', 2, 0xc3, 0x85]
        );
        assert_eq!(encode_leave(258), [b'l', 2, 1, 0, 0]);
        assert_eq!(encode_move(0.0, 0.0, 0).len(), 13);
        assert_eq!(encode_button(0.0, 0.0, 0, false, 0).len(), 15);
        assert_eq!(encode_wheel(0.0, 0.0, 0.0, 0.0, 0, 0).len(), 22);
        assert_eq!(
            encode_key(false, 0, "Tab", "Tab", 0).unwrap().len(),
            9 + 3 + 3
        );
        assert!(encode_key(true, 0, &"x".repeat(33), "a", 0).is_none());
    }

    const AREA: Area = Area {
        x: 0,
        y: 80,
        width: 1281,
        height: 801,
        window_width: 1281,
        window_height: 881,
    };

    fn engine() -> (Engine, Translator, mpsc::Receiver<Vec<u8>>) {
        let (out, sent) = mpsc::channel();
        let mut translator = Translator::engine();
        translator.set_area(AREA);
        (Engine::new(out), translator, sent)
    }

    fn drain(sent: &mpsc::Receiver<Vec<u8>>) -> Vec<Vec<u8>> {
        sent.try_iter().collect()
    }

    fn wheel(dy: f64, notch: bool) -> BrowserInputEvent {
        BrowserInputEvent::Wheel {
            x: 0.5,
            y: 0.0,
            dx: 0.0,
            dy,
            notch,
        }
    }

    #[test]
    fn viewer_events_become_messages_in_order() {
        let (mut engine, mut t, sent) = engine();
        let now = Instant::now();
        let click = BrowserInputEvent::Button {
            x: 0.5,
            y: 0.0,
            button: 0,
            down: true,
        };
        engine.apply(&t.event("v", &click, now), None);
        assert_eq!(
            drain(&sent),
            [
                encode_move(640.0, 80.0, 1),
                encode_button(640.0, 80.0, 0, true, 2)
            ]
        );
        // A move to the same spot sends nothing.
        engine.apply(
            &t.event("v", &BrowserInputEvent::Move { x: 0.5, y: 0.0 }, now),
            None,
        );
        assert!(drain(&sent).is_empty());
        // Two notches' worth of wheel is two notches of pixels.
        engine.apply(&t.event("v", &wheel(114.0, true), now), None);
        assert_eq!(
            drain(&sent),
            [encode_wheel(640.0, 80.0, 0.0, 114.0, WHEEL_NOTCH, 3)]
        );
        let key = BrowserInputEvent::Key {
            code: "KeyA".into(),
            key: "a".into(),
            down: true,
        };
        engine.apply(&t.event("v", &key, now), None);
        assert_eq!(drain(&sent), [encode_key(true, 0, "KeyA", "a", 4).unwrap()]);
    }

    #[test]
    fn text_goes_as_keys_without_a_code() {
        let (mut engine, mut t, sent) = engine();
        let now = Instant::now();
        let text = BrowserInputEvent::Text { text: "ж".into() };
        engine.apply(&t.event("v", &text, now), None);
        assert_eq!(
            drain(&sent),
            [
                encode_key(true, 0, "", "ж", 1).unwrap(),
                encode_key(false, 0, "", "ж", 2).unwrap()
            ]
        );
        assert_eq!(
            encode_key(true, 0, "", "ж", 1).unwrap(),
            [b'k', 1, 0, 1, 0, 0, 0, 0, 2, 0xd0, 0xb6]
        );
    }

    #[test]
    fn a_finger_scroll_begins_moves_and_ends_when_the_fingers_rest() {
        let (mut engine, mut t, sent) = engine();
        let now = Instant::now();
        engine.apply(&t.event("v", &wheel(24.0, false), now), None);
        engine.apply(&t.event("v", &wheel(10.0, false), now), None);
        assert!(engine.panning);
        let rest = t.deadline().expect("a finger scroll waits to end");
        engine.apply(&t.idle(rest), None);
        assert_eq!(
            drain(&sent),
            [
                encode_move(640.0, 80.0, 1),
                encode_wheel(640.0, 80.0, 0.0, 24.0, PAN_BEGIN, 2),
                encode_wheel(640.0, 80.0, 0.0, 10.0, PAN_UPDATE, 3),
                encode_wheel(640.0, 80.0, 0.0, 0.0, PAN_END, 4),
            ]
        );
        // The next scroll begins again.
        engine.apply(&t.event("v", &wheel(5.0, false), now), None);
        assert_eq!(
            drain(&sent),
            [encode_wheel(640.0, 80.0, 0.0, 5.0, PAN_BEGIN, 5)]
        );
    }

    #[test]
    fn letting_go_releases_what_is_held_and_leaves() {
        let (mut engine, mut t, sent) = engine();
        let now = Instant::now();
        let shift = BrowserInputEvent::Key {
            code: "ShiftLeft".into(),
            key: "Shift".into(),
            down: true,
        };
        engine.apply(&t.event("v", &shift, now), None);
        engine.apply(&t.event("v", &wheel(3.0, false), now), None);
        drain(&sent);
        engine.apply(&t.release_viewer("v", now), None);
        assert_eq!(
            drain(&sent),
            [
                encode_wheel(640.0, 80.0, 0.0, 0.0, PAN_END, 4),
                encode_key(false, 0, "ShiftLeft", "Shift", 5).unwrap(),
                encode_leave(6),
            ]
        );
    }

    #[test]
    fn answers_mark_traced_events_dispatched_in_order() {
        let (mut engine, mut t, _sent) = engine();
        let now = Instant::now();
        let at = |x: f64| BrowserInputEvent::Move { x, y: 0.5 };
        engine.apply(&t.event("v", &at(0.1), now), Some(100));
        engine.apply(&t.event("v", &at(0.2), now), Some(200));
        engine.apply(&t.event("v", &at(0.3), now), Some(300));
        // Nothing sent for this one: it waits for nothing.
        engine.apply(&t.event("v", &at(0.3), now), Some(400));
        assert_eq!(engine.waiting, [(1, 100), (2, 200), (3, 300)]);
        // The engine merged the first two moves and answers each of them.
        assert_eq!(engine.ack(1, 5_000), Some(100));
        assert_eq!(engine.waiting, [(2, 200), (3, 300)]);
        assert_eq!(engine.ack(2, 5_000), Some(200));
        assert_eq!(engine.waiting, [(3, 300)]);
        assert_eq!(engine.ack(3, 6_000), Some(300));
        assert!(engine.waiting.is_empty());
        // A late or repeated answer finds nothing to mark.
        assert_eq!(engine.ack(2, 7_000), None);
        assert!(engine.waiting.is_empty());
    }

    #[test]
    fn a_message_the_engine_dropped_is_never_waited_for() {
        let (mut engine, mut t, _sent) = engine();
        let now = Instant::now();
        let at = |x: f64| BrowserInputEvent::Move { x, y: 0.5 };
        engine.apply(&t.event("v", &at(0.1), now), Some(100));
        engine.apply(&t.event("v", &at(0.2), now), Some(200));
        engine.apply(&t.event("v", &at(0.3), now), Some(300));
        engine.apply(&t.event("v", &at(0.4), now), Some(400));
        // The engine's queue reset after 1, so 2 never comes back.
        assert_eq!(engine.ack(1, 1_000), Some(100));
        assert_eq!(engine.ack(3, 3_000), Some(300));
        assert_eq!(engine.waiting, [(4, 400)]);
        assert_eq!(engine.ack(4, 4_000), Some(400));
        assert!(engine.waiting.is_empty());
    }

    #[test]
    fn answers_count_across_the_wrap() {
        assert!(answered_by(u32::MAX, 1));
        assert!(answered_by(5, 5));
        assert!(!answered_by(6, 5));
        assert!(!answered_by(1, u32::MAX));
        let (mut engine, _t, _sent) = engine();
        engine.seq = u32::MAX - 1;
        engine.apply(&[Op::Leave], Some(1));
        engine.apply(&[Op::Leave], Some(2));
        engine.apply(&[Op::Leave], Some(3));
        assert_eq!(engine.waiting, [(u32::MAX, 1), (0, 2), (1, 3)]);
        // u32::MAX was lost; 0 comes after it across the wrap.
        assert_eq!(engine.ack(0, 10), Some(2));
        assert_eq!(engine.waiting, [(1, 3)]);
    }

    #[test]
    fn a_closed_engine_takes_nothing_more_without_failing() {
        let (out, sent) = mpsc::channel();
        drop(sent);
        let mut engine = Engine::new(out);
        engine.apply(&[Op::Leave, Op::Leave], None);
        assert!(engine.closed);
        assert_eq!(engine.seq, 2);
    }
}
