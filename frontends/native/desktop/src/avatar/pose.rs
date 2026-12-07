//! How a face moves over time, as the mock's CSS does it: transitions that restart from where
//! they are, the blink keyframes, the typing dots and the glance timer. Everything here is a
//! pure function of time, so the avatar only has to ask for a frame or a wake-up.

use kanto_frontend_shared::presentation::bot_face::{glance_jump, glance_wait_ms};
use std::time::{Duration, Instant};

/// A CSS `cubic-bezier(x1, y1, x2, y2)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Curve(f32, f32, f32, f32);

impl Curve {
    pub(super) fn at(self, progress: f32) -> f32 {
        crate::motion::bezier(progress, self.0, self.2, self.1, self.3)
    }
}

/// Drifting between its own glances: `.9s cubic-bezier(.45, 0, .3, 1)`.
pub(super) const DRIFT: (Duration, Curve) = (Duration::from_millis(900), Curve(0.45, 0., 0.3, 1.));
/// Turning to you: `.14s cubic-bezier(.2, .7, .3, 1)`.
pub(super) const TURN: (Duration, Curve) = (Duration::from_millis(140), Curve(0.2, 0.7, 0.3, 1.));
/// The eyes opening a touch wider: `.14s ease-out`.
pub(super) const WIDEN: (Duration, Curve) = (Duration::from_millis(140), Curve(0., 0., 0.58, 1.));
const EASE: Curve = Curve(0.25, 0.1, 0.25, 1.);
const EASE_IN_OUT: Curve = Curve(0.42, 0., 0.58, 1.);

/// A CSS transition over a few numbers. A new target starts from the current value.
#[derive(Clone, Copy, Debug)]
pub(super) struct Tween<const N: usize> {
    from: [f32; N],
    to: [f32; N],
    start: Instant,
    duration: Duration,
    curve: Curve,
}

impl<const N: usize> Tween<N> {
    pub(super) fn new(value: [f32; N], now: Instant) -> Self {
        Self {
            from: value,
            to: value,
            start: now,
            duration: Duration::ZERO,
            curve: EASE,
        }
    }

    pub(super) fn value(&self, now: Instant) -> [f32; N] {
        let elapsed = now.saturating_duration_since(self.start);
        if elapsed >= self.duration {
            return self.to;
        }
        let eased = self
            .curve
            .at(elapsed.as_secs_f32() / self.duration.as_secs_f32());
        std::array::from_fn(|index| self.from[index] + (self.to[index] - self.from[index]) * eased)
    }

    pub(super) fn moving(&self, now: Instant) -> bool {
        self.from != self.to && now.saturating_duration_since(self.start) < self.duration
    }

    /// Head for `to` with the transition in effect now; still faces jump there.
    pub(super) fn aim(
        &mut self,
        to: [f32; N],
        (duration, curve): (Duration, Curve),
        still: bool,
        now: Instant,
    ) {
        if still {
            *self = Self::new(to, now);
        } else if to != self.to {
            self.from = self.value(now);
            self.to = to;
            self.start = now;
            self.duration = duration;
            self.curve = curve;
        }
    }
}

/// `blink 5.2s infinite`: open until 93%, shut to .12 by 95.5%, open again by 100%, each step
/// eased (CSS's default `ease`).
pub(super) const BLINK: f64 = 5.2;

/// The eyes' height `t` seconds into the blink animation (negative: its delay has not passed).
pub(super) fn blink(t: f64) -> f32 {
    if t < 0. {
        return 1.;
    }
    let progress = ((t % BLINK) / BLINK) as f32;
    if progress < 0.93 {
        1.
    } else if progress < 0.955 {
        1. - 0.88 * EASE.at((progress - 0.93) / 0.025)
    } else {
        0.12 + 0.88 * EASE.at((progress - 0.955) / 0.045)
    }
}

/// Seconds until the next blink starts; zero while one is under way.
pub(super) fn until_blink(t: f64) -> f64 {
    if t < 0. {
        return -t + 0.93 * BLINK;
    }
    let into = t % BLINK;
    (0.93 * BLINK - into).max(0.)
}

/// One typing dot `t` seconds after the badge showed: how far it lifts (in dots, up is
/// negative) and its opacity. `bot-dot 1.1s ease-in-out infinite`, each dot .15s after the one
/// before; before its delay a dot rests at full opacity, as CSS leaves it.
pub(super) fn dot(t: f64, index: usize) -> (f32, f32) {
    let t = t - 0.15 * index as f64;
    if t < 0. {
        return (0., 1.);
    }
    let progress = ((t % 1.1) / 1.1) as f32;
    if progress < 0.3 {
        let eased = EASE_IN_OUT.at(progress / 0.3);
        (-0.7 * eased, 0.55 + 0.45 * eased)
    } else if progress < 0.6 {
        let eased = EASE_IN_OUT.at((progress - 0.3) / 0.3);
        (-0.7 * (1. - eased), 1. - 0.45 * eased)
    } else {
        (0., 0.55)
    }
}

/// Left alone, a bot glances off somewhere and every 3 to 7 seconds of its own drifts to
/// another glance. While it works, has a picture or keeps still, the timer stops and starts
/// over from its first step when it runs again.
#[derive(Clone, Debug, Default)]
pub(super) struct Wander {
    /// Steps along the six glances so far.
    pub(super) wander: u64,
    step: u64,
    next: Option<Instant>,
}

impl Wander {
    /// A new look starts its timer over, as the mock's effect does.
    pub(super) fn restart(&mut self) {
        self.step = 0;
        self.next = None;
    }

    /// Moves on every glance that is due, and says when the next one is.
    pub(super) fn tick(&mut self, look: &str, drifting: bool, now: Instant) -> Option<Instant> {
        if !drifting {
            self.step = 0;
            self.next = None;
            return None;
        }
        let mut next = self
            .next
            .unwrap_or_else(|| now + Duration::from_millis(glance_wait_ms(look, self.step)));
        while next <= now {
            self.wander += glance_jump(look, self.step);
            self.step += 1;
            next += Duration::from_millis(glance_wait_ms(look, self.step));
        }
        self.next = Some(next);
        self.next
    }
}

/// The Svelte transitions a New look uses: the new face scales in from .82 and fades in over
/// 220ms (`cubicOut`); the old one fades out over 140ms.
pub(super) const ENTER: Duration = Duration::from_millis(220);
pub(super) const LEAVE: Duration = Duration::from_millis(140);

/// The entering face's scale and opacity `elapsed` after the look changed.
pub(super) fn entering(elapsed: Duration) -> (f32, f32) {
    let progress = (elapsed.as_secs_f32() / ENTER.as_secs_f32()).min(1.);
    let eased = 1. - (1. - progress).powi(3);
    (0.82 + 0.18 * eased, eased)
}

/// The leaving face's opacity.
pub(super) fn leaving(elapsed: Duration) -> f32 {
    (1. - elapsed.as_secs_f32() / LEAVE.as_secs_f32()).max(0.)
}
