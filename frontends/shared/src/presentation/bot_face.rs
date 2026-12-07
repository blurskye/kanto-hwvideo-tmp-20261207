//! A bot's generated face: which silhouette, eyes and colour a seed draws, the
//! artwork's numbers (silhouettes and eyes) and when it glances about. Renderers
//! own the drawing. The numbers match the design mock exactly, and
//! `bot_face/vectors.json` pins the choice for every frontend (the Flutter port
//! reads the same file).

/// The body silhouette.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Squircle,
    Diamond,
    Cloud,
    Blob,
}

impl Shape {
    pub const ALL: [Self; 4] = [Self::Squircle, Self::Diamond, Self::Cloud, Self::Blob];
    pub const fn key(self) -> &'static str {
        match self {
            Self::Squircle => "squircle",
            Self::Diamond => "diamond",
            Self::Cloud => "cloud",
            Self::Blob => "blob",
        }
    }
}

/// The eyes carry the character. Every style is open at rest; only a blink closes them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EyeStyle {
    Curious,
    Friendly,
    Focused,
    Quirky,
    Calm,
    Chill,
}

impl EyeStyle {
    pub const ALL: [Self; 6] = [
        Self::Curious,
        Self::Friendly,
        Self::Focused,
        Self::Quirky,
        Self::Calm,
        Self::Chill,
    ];
    pub const fn key(self) -> &'static str {
        match self {
            Self::Curious => "curious",
            Self::Friendly => "friendly",
            Self::Focused => "focused",
            Self::Quirky => "quirky",
            Self::Calm => "calm",
            Self::Chill => "chill",
        }
    }
}

/// One bot's face.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Face {
    pub shape: Shape,
    /// Body colour as `#rrggbb`.
    pub color: &'static str,
    /// Light bodies get dark eyes.
    pub light: bool,
    pub eyes: EyeStyle,
    /// Seconds before the first blink, so blinks across a list do not line up.
    pub blink_delay: f64,
}

/// Body and eye pairings that look wrong together; seeds never pick them.
const LEFT_OUT: [(Shape, EyeStyle); 3] = [
    (Shape::Diamond, EyeStyle::Friendly),
    (Shape::Diamond, EyeStyle::Quirky),
    (Shape::Cloud, EyeStyle::Focused),
];

/// Shape by eye style, minus the left-out pairs, in the mock's order.
pub fn looks() -> Vec<(Shape, EyeStyle)> {
    Shape::ALL
        .into_iter()
        .flat_map(|shape| EyeStyle::ALL.into_iter().map(move |eyes| (shape, eyes)))
        .filter(|look| !LEFT_OUT.contains(look))
        .collect()
}

/// Bright, saturated body colours, in the mock's order.
pub const PALETTE: [(&str, bool); 10] = [
    ("#f7891f", false), // orange
    ("#22c983", false), // emerald
    ("#2f74f0", false), // royal blue
    ("#8b5cf6", false), // violet
    ("#ef4f9a", false), // pink
    ("#12b5c4", false), // teal
    ("#f25c4a", false), // coral
    ("#f6c234", true),  // sunflower
    ("#8fd448", true),  // lime
    ("#5cc8fa", true),  // sky
];

/// Mixed into every trait hash. Part of the face format: changing it redraws every bot.
const SALT: &str = "/7pz/";

/// A stable 32-bit hash (FNV-1a over UTF-16 code units, then mixed), so a seed
/// always draws the same face on every frontend.
pub fn hash(seed: &str) -> u32 {
    let mut value: u32 = 0x811c_9dc5;
    for unit in seed.encode_utf16() {
        value ^= u32::from(unit);
        value = value.wrapping_mul(0x0100_0193);
    }
    value ^= value >> 16;
    value = value.wrapping_mul(0x85eb_ca6b);
    value ^= value >> 13;
    value = value.wrapping_mul(0xc2b2_ae35);
    value ^ (value >> 16)
}

/// The face a seed draws. Each trait hashes on its own, so look and colour never move together.
pub fn bot_face(seed: &str) -> Face {
    let seed = if seed.is_empty() { "bot" } else { seed };
    let pick = |trait_name: &str, count: usize| {
        hash(&format!("{seed}{SALT}{trait_name}")) as usize % count
    };
    let looks = looks();
    let (shape, eyes) = looks[pick("look", looks.len())];
    let (color, light) = PALETTE[pick("color", PALETTE.len())];
    Face {
        shape,
        color,
        light,
        eyes,
        blink_delay: pick("blink", 50) as f64 / 10.0,
    }
}

/// Where an idle bot looks, as a fraction of full eye travel: reading down,
/// thinking up, a look aside.
pub const GLANCES: [(f64, f64); 6] = [
    (-0.7, 0.6),
    (0.65, 0.6),
    (0.7, -0.6),
    (-0.6, -0.6),
    (-0.9, 0.05),
    (0.9, 0.0),
];

/// A working bot's one glance: up and aside, thinking it over.
pub const BUSY_GLANCE: (f64, f64) = (0.45, -0.55);

/// A fresh seed of eight base36 characters whose face differs from `current`'s in
/// body, eyes and colour. Callers supply the randomness (any `u64` source), so
/// this crate needs no random generator on any platform.
pub fn new_seed(current: &str, mut random: impl FnMut() -> u64) -> String {
    let was = bot_face(current);
    loop {
        let seed = base36(random());
        let face = bot_face(&seed);
        if current.is_empty()
            || (face.color != was.color && (face.shape != was.shape || face.eyes != was.eyes))
        {
            return seed;
        }
    }
}

fn base36(mut value: u64) -> String {
    const DIGITS: &[u8; 36] = b"0123456789abcdefghijklmnopqrstuvwxyz";
    (0..8)
        .map(|_| {
            let digit = DIGITS[(value % 36) as usize] as char;
            value /= 36;
            digit
        })
        .collect()
}

/// A silhouette in the 100-unit box, each filling it edge to edge, and where
/// its eyes sit: centre height, half the gap between them and their scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    /// SVG path data in the 100-unit box.
    pub path: &'static str,
    pub eye_y: f64,
    pub apart: f64,
    pub scale: f64,
}

pub const fn body(shape: Shape) -> Body {
    match shape {
        Shape::Squircle => Body {
            path: "M29 6H71C87 6 94 13 94 29V71C94 87 87 94 71 94H29C13 94 6 87 6 71V29C6 13 13 6 29 6Z",
            eye_y: 46.0,
            apart: 17.0,
            scale: 1.45,
        },
        Shape::Diamond => Body {
            path: "M41.5 8.5Q50 0 58.5 8.5L91.5 41.5Q100 50 91.5 58.5L58.5 91.5Q50 100 41.5 91.5L8.5 58.5Q0 50 8.5 41.5Z",
            eye_y: 48.0,
            apart: 14.5,
            scale: 1.28,
        },
        Shape::Cloud => Body {
            path: "M24 86C11 86 3 77 4 65 5 55 12 49 20 48 19 34 29 24 42 25 48 14 62 10 73 17 83 23 86 34 84 43 93 46 97 55 96 65 95 77 86 86 75 86Z",
            eye_y: 58.0,
            apart: 15.5,
            scale: 1.3,
        },
        Shape::Blob => Body {
            path: "M50 5C77 5 95 23 95 51 95 77 76 95 50 95S5 78 5 51C5 23 23 5 50 5Z",
            eye_y: 47.0,
            apart: 17.0,
            scale: 1.45,
        },
    }
}

/// One eye, centred on 0,0, in body units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Eye {
    Rect {
        x: f64,
        y: f64,
        width: f64,
        height: f64,
        rx: f64,
    },
    Circle {
        r: f64,
    },
    Ellipse {
        rx: f64,
        ry: f64,
    },
}

impl Eye {
    /// Width and height.
    pub fn size(self) -> (f64, f64) {
        match self {
            Self::Rect { width, height, .. } => (width, height),
            Self::Circle { r } => (2.0 * r, 2.0 * r),
            Self::Ellipse { rx, ry } => (2.0 * rx, 2.0 * ry),
        }
    }
}

/// Tall pills: alert and curious.
const PILL: Eye = Eye::Rect {
    x: -4.6,
    y: -8.4,
    width: 9.2,
    height: 16.8,
    rx: 4.6,
};
/// Soft rounded squares: calm.
const SOFT: Eye = Eye::Rect {
    x: -5.4,
    y: -6.2,
    width: 10.8,
    height: 12.4,
    rx: 4.2,
};

/// Each style's left and right eye and its lean in degrees (positive tips the
/// tops toward each other).
pub const fn eyes(style: EyeStyle) -> (Eye, Eye, f64) {
    match style {
        EyeStyle::Curious => (PILL, PILL, 0.0),
        EyeStyle::Friendly => (Eye::Circle { r: 5.6 }, Eye::Circle { r: 5.6 }, 0.0),
        EyeStyle::Focused => (
            Eye::Ellipse { rx: 5.0, ry: 7.4 },
            Eye::Ellipse { rx: 5.0, ry: 7.4 },
            18.0,
        ),
        EyeStyle::Quirky => (
            Eye::Ellipse { rx: 6.2, ry: 7.4 },
            Eye::Ellipse { rx: 4.2, ry: 5.0 },
            0.0,
        ),
        EyeStyle::Calm => (SOFT, SOFT, 0.0),
        EyeStyle::Chill => (
            Eye::Ellipse { rx: 5.4, ry: 7.0 },
            Eye::Ellipse { rx: 5.4, ry: 7.0 },
            -18.0,
        ),
    }
}

/// The eyes' colour: dark on light bodies, cream on the rest.
pub const fn ink(light: bool) -> &'static str {
    if light {
        "#2a2238"
    } else {
        "#fbefdc"
    }
}

/// Mix a `#rrggbb` colour toward white (255) or black (0).
pub fn mix(hex: &str, toward: f64, amount: f64) -> String {
    let channel = |at: usize| {
        let value = hex
            .get(at..at + 2)
            .and_then(|pair| u8::from_str_radix(pair, 16).ok())
            .unwrap_or(0);
        (f64::from(value) * (1.0 - amount) + toward * amount).round() as u8
    };
    format!("#{:02x}{:02x}{:02x}", channel(1), channel(3), channel(5))
}

/// Where the eyes turn for a pointer at `at`, given the avatar's box (left,
/// top, width, height) in the same pixels, as a fraction of full travel.
/// Inside a short reach (about the avatar's own size) the look scales with
/// distance; past it, full travel, so the edges of its row already read as a
/// clear look.
pub fn aim(rect: (f64, f64, f64, f64), at: (f64, f64)) -> (f64, f64) {
    let (left, top, width, height) = rect;
    let dx = at.0 - (left + width / 2.0);
    let dy = at.1 - (top + height / 2.0);
    let reach = dx.hypot(dy).max(20f64.max(width * 0.8));
    (dx / reach, dy / reach)
}

/// Where a bot looks on its own: one busy glance while it works, else one of
/// the six glances, picked from its seed and moved on by `wander`.
pub fn idle_glance(look: &str, wander: u64, working: bool) -> (f64, f64) {
    if working {
        return BUSY_GLANCE;
    }
    let index = (u64::from(hash(&format!("{look}/glance"))) + wander) % GLANCES.len() as u64;
    GLANCES[index as usize]
}

/// How long one bot waits before glance `step`, in milliseconds: its own 3 to
/// 7 seconds, so neighbours drift out of step.
pub fn glance_wait_ms(look: &str, step: u64) -> u64 {
    let start = u64::from(hash(&format!("{look}/wander")));
    3000 + (start + step * 7919) % 4000
}

/// How far glance `step` moves along the six, never back to the same one.
pub fn glance_jump(look: &str, step: u64) -> u64 {
    1 + u64::from(hash(&format!("{look}/{step}"))) % (GLANCES.len() as u64 - 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(key: &str) -> Shape {
        *Shape::ALL.iter().find(|shape| shape.key() == key).unwrap()
    }
    fn eyes(key: &str) -> EyeStyle {
        *EyeStyle::ALL.iter().find(|eyes| eyes.key() == key).unwrap()
    }

    #[test]
    fn the_rust_port_reproduces_every_vector_from_the_mock() {
        let file: serde_json::Value =
            serde_json::from_str(include_str!("bot_face/vectors.json")).unwrap();
        let vectors = file["vectors"].as_array().unwrap();
        assert!(vectors.len() >= 20);
        for want in vectors {
            let seed = want["seed"].as_str().unwrap();
            let face = bot_face(seed);
            assert_eq!(face.shape, shape(want["shape"].as_str().unwrap()), "{seed}");
            assert_eq!(face.color, want["color"].as_str().unwrap(), "{seed}");
            assert_eq!(face.light, want["light"].as_bool().unwrap(), "{seed}");
            assert_eq!(face.eyes, eyes(want["eyes"].as_str().unwrap()), "{seed}");
            assert_eq!(
                face.blink_delay,
                want["blinkDelay"].as_f64().unwrap(),
                "{seed}"
            );
        }
        for seed in [
            "kanto",
            "research-companion",
            "juno",
            "tinker",
            "quill",
            "beacon",
            "forge",
        ] {
            assert!(
                vectors.iter().any(|v| v["seed"] == seed),
                "{seed} is pinned"
            );
        }
    }

    #[test]
    fn the_hash_matches_the_mock() {
        assert_eq!(hash("kanto"), 1_253_227_888);
        assert_eq!(hash(""), 2_872_998_923);
    }

    #[test]
    fn looks_leave_out_the_three_pairs_and_keep_the_rest() {
        let looks = looks();
        assert_eq!(looks.len(), 21);
        for (shape, eyes) in LEFT_OUT {
            assert!(!looks.contains(&(shape, eyes)));
        }
        assert_eq!(looks[0], (Shape::Squircle, EyeStyle::Curious));
    }

    #[test]
    fn a_seed_always_draws_the_same_face_and_the_default_bots_differ() {
        assert_eq!(bot_face("kanto"), bot_face("kanto"));
        let (kanto, research) = (bot_face("kanto"), bot_face("research-companion"));
        assert_ne!(kanto.color, research.color);
        assert_ne!(kanto.shape, research.shape);
        assert_ne!(kanto.eyes, research.eyes);
        assert_eq!(bot_face(""), bot_face("bot"));
    }

    #[test]
    fn a_new_seed_changes_body_eyes_and_colour() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut random = || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            state >> 8
        };
        let seed = new_seed("kanto", &mut random);
        assert_eq!(seed.len(), 8);
        assert!(seed
            .chars()
            .all(|c| c.is_ascii_digit() || c.is_ascii_lowercase()));
        let (before, after) = (bot_face("kanto"), bot_face(&seed));
        assert_ne!(before.color, after.color);
        assert!(before.shape != after.shape || before.eyes != after.eyes);
        assert_eq!(new_seed("", &mut random).len(), 8);
    }

    #[test]
    fn every_eye_style_is_open_at_rest_and_bodies_keep_the_mock_numbers() {
        for style in EyeStyle::ALL {
            let (left, right, _) = super::eyes(style);
            for eye in [left, right] {
                let (width, height) = eye.size();
                assert!(height >= width, "{style:?}");
            }
        }
        assert_eq!(body(Shape::Cloud).eye_y, 58.0);
        assert_eq!(body(Shape::Diamond).scale, 1.28);
        assert_eq!(mix("#f7891f", 255.0, 0.16), "#f89c43");
        assert_eq!(mix("#f7891f", 0.0, 0.16), "#cf731a");
        assert_eq!((ink(true), ink(false)), ("#2a2238", "#fbefdc"));
    }

    #[test]
    fn the_gaze_reaches_full_travel_about_one_avatar_away() {
        let rect = (100.0, 100.0, 44.0, 44.0);
        assert_eq!(aim(rect, (400.0, 122.0)), (1.0, 0.0));
        let near = aim(rect, (132.0, 122.0));
        assert!((near.0 - 10.0 / 35.2).abs() < 1e-9 && near.1 == 0.0);
        // A tiny avatar still has a 20px reach.
        let tiny = aim((0.0, 0.0, 16.0, 16.0), (8.0, 18.0));
        assert!((tiny.1 - 0.5).abs() < 1e-9);
    }

    #[test]
    fn glances_wait_three_to_seven_seconds_and_never_repeat() {
        assert_eq!(idle_glance("kanto", 3, true), BUSY_GLANCE);
        assert!(GLANCES.contains(&idle_glance("kanto", 0, false)));
        for step in 0..50 {
            assert!((3000..7000).contains(&glance_wait_ms("kanto", step)));
            assert!((1..GLANCES.len() as u64).contains(&glance_jump("kanto", step)));
            assert_ne!(
                idle_glance("kanto", step, false),
                idle_glance("kanto", step + glance_jump("kanto", step), false)
            );
        }
        assert_ne!(
            glance_wait_ms("kanto", 0),
            glance_wait_ms("research-companion", 0)
        );
    }
}
