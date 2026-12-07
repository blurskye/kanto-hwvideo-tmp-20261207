//! How a bot's face reacts in a list row, as the mock's `bots/face.ts` does.
//! A row face sits still, looking away. Hovering its row (or focusing it from
//! the keyboard) turns it to you with one of five looks and a blink; while it
//! stays hovered it blinks now and then and its eyes drift a hair. A working
//! face changes look by itself. Every choice hashes on the seed, so the same
//! bot reacts the same way on every frontend.
use kanto_frontend_shared::presentation::bot_face::{hash, BUSY_GLANCE, GLANCES};

/// How one eye changes for a look, in its own box: stretch, turn in degrees
/// and lift in body units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct EyePose {
    pub sx: f64,
    pub sy: f64,
    pub rot: f64,
    pub dy: f64,
}

const fn pose(sx: f64, sy: f64, rot: f64, dy: f64) -> EyePose {
    EyePose { sx, sy, rot, dy }
}

pub(crate) const REST_POSE: EyePose = pose(1.0, 1.0, 0.0, 0.0);
/// A list face at rest: eyes a little smaller, so they perk up when it turns to you.
pub(crate) const RESTING_EYES: EyePose = pose(0.88, 0.88, 0.0, 0.0);
/// The turn to a new look and back.
pub(crate) const GLIDE_MS: u64 = 440;
/// A blink: how long it takes.
pub(crate) const BLINK_MS: u64 = 170;
/// The gap between the two blinks of a double blink.
pub(crate) const DOUBLE_BLINK_MS: u64 = 290;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Look {
    Attentive,
    Curious,
    Surprised,
    Excited,
    Wink,
    Busy,
}

impl Look {
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Attentive => "attentive",
            Self::Curious => "curious",
            Self::Surprised => "surprised",
            Self::Excited => "excited",
            Self::Wink => "wink",
            Self::Busy => "busy",
        }
    }
}

/// The looks a hover picks from, in the mock's order.
const HOVER_LOOKS: [Look; 5] = [
    Look::Attentive,
    Look::Curious,
    Look::Surprised,
    Look::Excited,
    Look::Wink,
];

/// A look: where the eyes turn (a fraction of full travel), each eye's pose,
/// and how long the turn takes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Expression {
    pub look: Look,
    pub gaze: (f64, f64),
    pub left: EyePose,
    pub right: EyePose,
    pub glide_ms: u64,
}

/// The eye a seed closes when it winks.
fn winks_left(seed: &str) -> bool {
    hash(&format!("{seed}/wink")) % 2 == 0
}

/// One look, drawn on this seed's eyes.
pub(crate) fn expression(look: Look, seed: &str) -> Expression {
    let made = |gaze: (f64, f64), left: EyePose, right: EyePose, glide_ms: u64| Expression {
        look,
        gaze,
        left,
        right,
        glide_ms,
    };
    match look {
        Look::Attentive => {
            let eye = pose(1.08, 1.08, 0.0, 0.0);
            made((0.0, 0.0), eye, eye, GLIDE_MS)
        }
        Look::Curious => made(
            (0.32, -0.18),
            pose(0.92, 0.92, 12.0, 0.0),
            pose(1.1, 1.1, 12.0, 0.0),
            GLIDE_MS,
        ),
        Look::Surprised => {
            let eye = pose(1.26, 1.26, 0.0, -2.0);
            made((0.0, -0.12), eye, eye, GLIDE_MS)
        }
        // A happy squint: wide and short, lifted a little.
        Look::Excited => {
            let eye = pose(1.12, 0.55, 0.0, -1.2);
            made((0.0, -0.1), eye, eye, GLIDE_MS)
        }
        Look::Wink => {
            let (shut, open) = (pose(1.08, 0.12, 0.0, 0.0), pose(1.05, 1.05, 0.0, 0.0));
            if winks_left(seed) {
                made((0.0, 0.0), shut, open, 300)
            } else {
                made((0.0, 0.0), open, shut, 300)
            }
        }
        Look::Busy => made(BUSY_GLANCE, REST_POSE, REST_POSE, GLIDE_MS),
    }
}

/// Where a list face rests: one of the glances that look away (up or aside), its own.
pub(crate) fn rest_gaze(seed: &str) -> (f64, f64) {
    let rest = &GLANCES[2..];
    rest[hash(&format!("{seed}/rest")) as usize % rest.len()]
}

/// The look for hover `k` of this face, never the one it showed last.
pub(crate) fn hover_look(seed: &str, k: u64, previous: Option<Look>) -> Look {
    let pool: Vec<Look> = HOVER_LOOKS
        .into_iter()
        .filter(|look| Some(*look) != previous)
        .collect();
    pool[hash(&format!("{seed}/hover/{k}")) as usize % pool.len()]
}

/// When the blink that comes with a new look starts, in ms after the look begins.
pub(crate) fn first_blink_ms(seed: &str, k: u64) -> u64 {
    190 + u64::from(hash(&format!("{seed}/first/{k}"))) % 50
}

/// The wait before blink `n` while a face stays hovered, and whether it blinks twice.
pub(crate) fn blink_step(seed: &str, n: u64) -> (u64, bool) {
    (
        2600 + u64::from(hash(&format!("{seed}/blink/{n}"))) % 3100,
        hash(&format!("{seed}/twice/{n}")) % 100 < 14,
    )
}

/// A working face's step `n`: how long it holds the last look, and the next
/// one (never the same twice).
pub(crate) fn working_step(seed: &str, n: u64, previous: Option<Look>) -> (u64, Look) {
    let pool: Vec<Look> = HOVER_LOOKS
        .into_iter()
        .chain([Look::Busy])
        .filter(|look| Some(*look) != previous)
        .collect();
    (
        1000 + u64::from(hash(&format!("{seed}/work/{n}"))) % 1700,
        pool[hash(&format!("{seed}/working/{n}")) as usize % pool.len()],
    )
}

/// The transform one eye takes for a pose, inside a body drawn at `scale`.
pub(crate) fn posed(eye: EyePose, scale: f64) -> String {
    format!(
        "translateY({:.2}px) rotate({}deg) scale({}, {})",
        eye.dy / scale,
        eye.rot,
        eye.sx,
        eye.sy
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hover_never_repeats_the_last_look_and_a_rest_looks_away() {
        let mut previous = None;
        for k in 0..20 {
            let look = hover_look("orion", k, previous);
            assert_ne!(Some(look), previous);
            assert_ne!(look, Look::Busy);
            previous = Some(look);
        }
        assert!(GLANCES[2..].contains(&rest_gaze("orion")));
        let (wait, look) = working_step("orion", 0, None);
        assert!((1000..2700).contains(&wait));
        assert_ne!(working_step("orion", 1, Some(look)).1, look);
    }

    #[test]
    fn a_wink_shuts_one_eye_and_blinks_wait_their_own_time() {
        let wink = expression(Look::Wink, "orion");
        assert!(wink.left.sy < 0.2 || wink.right.sy < 0.2);
        assert!(wink.left.sy > 0.2 || wink.right.sy > 0.2);
        assert_eq!(wink.glide_ms, 300);
        let (wait, _) = blink_step("orion", 3);
        assert!((2600..5700).contains(&wait));
        assert!((190..240).contains(&first_blink_ms("orion", 0)));
        assert_eq!(
            posed(RESTING_EYES, 1.45),
            "translateY(0.00px) rotate(0deg) scale(0.88, 0.88)"
        );
    }
}
