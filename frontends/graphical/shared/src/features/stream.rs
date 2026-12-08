//! Received output is visible immediately. Presentation never queues provider text
//! behind a typewriter animation or couples its reveal rate to scroll lag.
/// Retained renderer primitive for callers that explicitly request motion.
/// Adapted from dsh-smooth-stream 139eb1b5fc143428633ef22209cb08540343e2eb
/// (MIT); attribution remains in assets/smooth-stream-license.txt.
/// The transcript's live follow always returns `smooth: false`.
#[cfg(any(target_arch = "wasm32", test))]
#[derive(Default, Debug)]
pub(crate) struct Spring {
    pub position: f64,
    physics: f64,
    velocity: f64,
}
#[cfg(any(target_arch = "wasm32", test))]
impl Spring {
    pub fn reset(&mut self, position: f64) {
        self.position = position;
        self.physics = position;
        self.velocity = 0.0;
    }
    pub fn advance(&mut self, target: f64, dt_ms: f64) -> f64 {
        let lag = target - self.position;
        if !target.is_finite() || !dt_ms.is_finite() {
            return self.position;
        }
        if lag <= 0.25 {
            self.reset(target);
            return target;
        }
        if dt_ms <= 0.0 {
            return self.position;
        }
        if self.physics > target {
            self.physics = target;
            self.velocity = 0.0;
        }
        let elapsed = dt_ms.min(32.0);
        let dt = elapsed / 4000.0;
        for _ in 0..4 {
            let remaining = target - self.physics;
            self.velocity =
                (self.velocity + (130.0 * remaining - 24.0 * self.velocity) * dt).max(0.0);
            self.physics += (self.velocity * dt).min(remaining);
        }
        self.position = self
            .physics
            .min(self.position + (8.0 * elapsed / 16.67).max(1.0));
        self.position
    }
}

/// Local to the changing row; no timers, app writes, queue or completion drain.
pub(crate) fn use_reveal(content: String, _streaming: bool, _enabled: bool) -> String {
    content
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn streaming_completion_replacement_and_unicode_are_immediate() {
        let text = format!(
            "{}TAIL-MARKER",
            "思考🙂 e\u{301} **Markdown**\n".repeat(2500)
        );
        for streaming in [false, true] {
            for enabled in [false, true] {
                assert_eq!(use_reveal(text.clone(), streaming, enabled), text);
                assert_eq!(
                    use_reveal("replacement".into(), streaming, enabled),
                    "replacement"
                );
            }
        }
    }
    #[test]
    fn retained_explicit_motion_stays_monotone_and_stall_bounded() {
        let mut spring = Spring::default();
        let mut previous = 0.0;
        for _ in 0..60 {
            let next = spring.advance(120.0, 1000.0 / 60.0);
            assert!(next >= previous && next <= 120.0);
            previous = next;
        }
        let mut stalled = Spring::default();
        let mut regular = Spring::default();
        assert_eq!(stalled.advance(120.0, 2000.0), regular.advance(120.0, 32.0));
        spring.reset(500.0);
        assert_eq!(spring.advance(100.0, 16.0), 100.0);
    }
}
