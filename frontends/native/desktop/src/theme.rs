//! The desktop's design tokens. Colours come from the web app's desktop stylesheets, so the
//! native window matches it in light and dark mode; sizes are the same tokens' values.

use crate::settings::prefs::{self, Palette, ThemeChoice};
use gpui::{
    hsla, point, rgb, BoxShadow, FontFeatures, Hsla, Pixels, Rgba, TextSystem, WindowAppearance,
};
use std::{borrow::Cow, collections::HashMap, sync::Arc, sync::OnceLock};

const DESKTOP_DARK: &str =
    include_str!("../../../graphical/shared/src/features/appearance/desktop-dark.css");
const DESKTOP_LIGHT: &str =
    include_str!("../../../graphical/shared/src/features/appearance/desktop-light.css");
/// The app-wide palette the desktop tokens build on: accent, danger, success and warning.
const KANTO_DARK: &str = include_str!("../../../graphical/shared/src/features/appearance/dark.css");
const KANTO_LIGHT: &str =
    include_str!("../../../graphical/shared/src/features/appearance/light.css");

/// The bundled faces have their own family names, so an installed Inter or JetBrains Mono never
/// stands in for them. GPUI 0.2.1 on Linux ignores variable-font weights, so each weight is its
/// own static face (`scripts/gpui-fonts.py` makes them from the web's files).
pub const SANS: &str = "Kanto Inter";
pub const MONO: &str = "Kanto JetBrains Mono";
const FONTS: [&[u8]; 7] = [
    include_bytes!("../assets/fonts/KantoInter-Regular.ttf"),
    include_bytes!("../assets/fonts/KantoInter-Book.ttf"),
    include_bytes!("../assets/fonts/KantoInter-Medium.ttf"),
    include_bytes!("../assets/fonts/KantoInter-SemiBold.ttf"),
    include_bytes!("../assets/fonts/KantoInter-Italic.ttf"),
    include_bytes!("../assets/fonts/KantoJetBrainsMono-Regular.ttf"),
    include_bytes!("../assets/fonts/KantoJetBrainsMono-Medium.ttf"),
];

/// The web's `--row`: the height of a row, tab, menu item or icon button.
pub const ROW: f32 = 28.;
/// `--radius`: rows, tabs and buttons.
pub const RADIUS: f32 = 6.;
/// `--radius-panel`: the inset content panel.
pub const RADIUS_PANEL: f32 = 10.;
/// `--menu-radius`: popovers, menus and pickers.
pub const MENU_RADIUS: f32 = 8.;
/// `--rail`: the sidebar's width.
pub const RAIL: f32 = 320.;
/// `--text-base`, `--text-small` and `--text-caption`.
pub const TEXT_BASE: f32 = 13.;
pub const TEXT_SMALL: f32 = 12.;
pub const TEXT_CAPTION: f32 = 11.;
/// The body's line height, relative to the text size.
pub const LINE_HEIGHT: f32 = 1.5;

/// Load the bundled faces before drawing a window.
pub fn install_fonts(text: &TextSystem) {
    text.add_fonts(FONTS.into_iter().map(Cow::Borrowed).collect())
        .expect("the bundled Inter and JetBrains Mono faces load");
}

/// The body's `font-feature-settings: "cv11", "ss01"`: single-storey a and open digits.
pub fn font_features() -> FontFeatures {
    FontFeatures(Arc::new(vec![("cv11".into(), 1), ("ss01".into(), 1)]))
}

#[derive(Clone, Copy)]
pub struct Theme {
    /// The title row and sidebar around the content panel.
    pub chrome: Hsla,
    /// The inset content panel.
    pub bg: Hsla,
    /// Composer and question surfaces.
    pub content: Hsla,
    /// Popovers, menus and pickers.
    pub panel: Hsla,
    /// Sent messages and neutral controls.
    pub raised: Hsla,
    /// Text fields.
    pub input: Hsla,
    /// Translucent overlays: a hovered and a selected row.
    pub hover: Hsla,
    pub selected: Hsla,
    /// Hairlines, and the stronger line around cards and fields.
    pub line: Hsla,
    pub line_strong: Hsla,
    /// The inset panel's edge, which the active tab shares: the web's `--panel-edge`, 13% text
    /// over the panel.
    pub panel_edge: Hsla,
    /// Text, three levels.
    pub text: Hsla,
    pub secondary: Hsla,
    pub muted: Hsla,
    pub accent: Hsla,
    pub danger: Hsla,
    /// The web's `--green` and `--orange`: meters that fill up, settled calls, script strings.
    pub success: Hsla,
    pub warning: Hsla,
    /// The mock's `--purple`: script and editor keywords.
    pub purple: Hsla,
    /// Monochrome primary buttons: the fill and the label on it.
    pub primary: Hsla,
    pub on_primary: Hsla,
    /// Code blocks and tool details.
    pub code: Hsla,
    /// The account avatar's fill, the web's switch colour.
    pub avatar: Hsla,
    /// The sidebar's current row, its tab card and its footer page (`--row-card`).
    pub row_card: Hsla,
    /// Interface and code font families.
    pub sans: &'static str,
    pub mono: &'static str,
    /// Code blocks and tool output, in pixels. The Appearance settings choose it.
    pub code_size: f32,
    /// Whether motion plays. The Reduced motion setting, or the desktop's, can turn it off.
    pub motion: bool,
}

static DARK: OnceLock<Theme> = OnceLock::new();
static LIGHT: OnceLock<Theme> = OnceLock::new();

impl Theme {
    /// The theme for a window: the Appearance setting's choice, or the desktop's when the setting
    /// follows it. The code size comes from the same setting.
    pub fn for_appearance(appearance: WindowAppearance) -> Self {
        let choice = prefs::current();
        let dark = match choice.theme {
            ThemeChoice::Light => false,
            ThemeChoice::Dark => true,
            ThemeChoice::System => matches!(
                appearance,
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        let mut theme = if dark { Self::dark() } else { Self::light() };
        theme.apply_palette(
            if dark {
                choice.theme_dark
            } else {
                choice.theme_light
            },
            dark,
        );
        theme.code_size = f32::from(choice.code_size);
        theme.motion = !prefs::reduces_motion();
        theme
    }

    /// Tinted palettes shade the surfaces with their hue; hover, selection and lines stay
    /// neutral overlays. The levels are the web's `desktop_tint`.
    fn apply_palette(&mut self, palette: Palette, dark: bool) {
        let (hue, chroma) = match palette {
            Palette::Kanto => return,
            Palette::Ocean => (235., 0.025),
            Palette::Grove => (160., 0.02),
            Palette::Ember => (45., 0.02),
            Palette::Iris => (295., 0.025),
            Palette::Rose => (355., 0.025),
        };
        let levels = if dark {
            [0.169, 0.201, 0.227, 0.219, 0.257, 0.183]
        } else {
            [0.961, 0.995, 0.995, 0.995, 0.967, 0.995]
        };
        for (target, level) in [
            &mut self.chrome,
            &mut self.bg,
            &mut self.content,
            &mut self.panel,
            &mut self.raised,
            &mut self.input,
        ]
        .into_iter()
        .zip(levels)
        {
            *target = oklch(level, chroma, hue);
        }
        self.accent = rgb(palette.accent(dark)).into();
        self.resolve_aliases(dark);
    }

    fn resolve_aliases(&mut self, dark: bool) {
        self.on_primary = self.chrome;
        self.code = self.panel;
        // `color-mix(in srgb, var(--text) 13%, var(--bg))`, after the palette sets the panel.
        let (text, bg) = (Rgba::from(self.text), Rgba::from(self.bg));
        let mix = |a: f32, b: f32| a * 0.13 + b * 0.87;
        self.panel_edge = Rgba {
            r: mix(text.r, bg.r),
            g: mix(text.g, bg.g),
            b: mix(text.b, bg.b),
            a: 1.,
        }
        .into();
        self.row_card = if dark {
            gpui::rgb(0x232327).into()
        } else {
            gpui::white()
        };
    }

    pub fn light() -> Self {
        *LIGHT.get_or_init(|| Self::from_css(&[DESKTOP_DARK, DESKTOP_LIGHT], KANTO_LIGHT, false))
    }

    pub fn dark() -> Self {
        *DARK.get_or_init(|| Self::from_css(&[DESKTOP_DARK], KANTO_DARK, true))
    }

    /// The desktop sheets apply in order, light over dark, as the web layers them.
    fn from_css(desktop: &[&str], kanto: &str, dark: bool) -> Self {
        let desktop = desktop
            .iter()
            .flat_map(|css| colors(css, ""))
            .collect::<HashMap<_, _>>();
        let kanto = colors(kanto, "kanto-");
        let pick = |tokens: &HashMap<&str, Hsla>, name: &str| -> Hsla {
            *tokens
                .get(name)
                .unwrap_or_else(|| panic!("the web stylesheet defines a colour for {name}"))
        };
        let token = |name: &str| pick(&desktop, name);
        let palette = |name: &str| pick(&kanto, name);
        let mut theme = Self {
            chrome: token("chrome"),
            bg: token("bg"),
            content: token("content"),
            panel: token("panel"),
            raised: token("raised"),
            input: token("input"),
            hover: token("hover"),
            selected: token("selected"),
            line: token("line"),
            line_strong: token("line-strong"),
            // Mixed from the text and panel colours in `resolve_aliases`.
            panel_edge: token("bg"),
            text: token("text"),
            secondary: token("secondary"),
            muted: token("muted"),
            // The desktop sheet takes these from the app palette (`var(--kanto-accent)`).
            accent: palette("accent"),
            danger: palette("danger"),
            success: palette("success"),
            warning: palette("warning"),
            purple: token("purple"),
            // `--btn-primary-bg: var(--text)` and `--btn-primary-text: var(--chrome)`.
            primary: token("text"),
            on_primary: token("chrome"),
            code: token("panel"),
            avatar: palette("switch"),
            row_card: token("bg"),
            sans: SANS,
            mono: MONO,
            code_size: 12.,
            motion: true,
        };
        theme.resolve_aliases(dark);
        theme
    }
}

/// Convert the web palette's OKLCH surface tokens to sRGB for GPUI.
fn oklch(lightness: f32, chroma: f32, hue: f32) -> Hsla {
    let a = chroma * hue.to_radians().cos();
    let b = chroma * hue.to_radians().sin();
    let l = (lightness + 0.39633778 * a + 0.21580376 * b).powi(3);
    let m = (lightness - 0.105561346 * a - 0.06385417 * b).powi(3);
    let s = (lightness - 0.08948418 * a - 1.2914855 * b).powi(3);
    let channel = |v: f32| {
        let v = if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        };
        (v.clamp(0., 1.) * 255.).round() as u32
    };
    rgb(
        (channel(4.0767417 * l - 3.3077116 * m + 0.23096994 * s) << 16)
            | (channel(-1.268438 * l + 2.6097574 * m - 0.3413194 * s) << 8)
            | channel(-0.0041960863 * l - 0.7034186 * m + 1.7076147 * s),
    )
    .into()
}

/// A length in the interface's pixels. Every size in the app goes through here, so the Interface
/// scale setting resizes the whole interface. Code sizes do not: they follow the code size.
pub fn px(value: f32) -> Pixels {
    gpui::px(value * prefs::scale_factor())
}

/// The web's `--shadow`: a hairline ring and a soft drop, lighter on the light theme.
pub fn shadow(theme: Theme) -> Vec<BoxShadow> {
    let dark = theme.bg.l < 0.5;
    let (ring, drop) = if dark { (0.4, 0.45) } else { (0.06, 0.1) };
    vec![
        BoxShadow {
            color: hsla(0., 0., 0., ring),
            offset: point(px(0.), px(0.)),
            blur_radius: px(0.),
            spread_radius: px(1.),
        },
        BoxShadow {
            color: hsla(0., 0., 0., drop),
            offset: point(px(0.), px(12.)),
            blur_radius: px(32.),
            spread_radius: px(0.),
        },
    ]
}

/// The colour declarations `--<prefix>name: #rrggbb;` and `--<prefix>name: rgb(r g b / a);` of a
/// stylesheet, keyed by name. Other declarations, such as `var(...)` references, are skipped.
fn colors<'a>(css: &'a str, prefix: &str) -> HashMap<&'a str, Hsla> {
    css.lines()
        .filter_map(|line| {
            let (name, value) = line
                .trim()
                .strip_prefix("--")?
                .strip_prefix(prefix)?
                .split_once(':')?;
            Some((name, color(value.trim().strip_suffix(';')?)?))
        })
        .collect()
}

/// `#rrggbb`, or `rgb(r g b / a)` with an optional alpha.
fn color(value: &str) -> Option<Hsla> {
    if let Some(hex) = value.strip_prefix('#') {
        return (hex.len() == 6)
            .then(|| u32::from_str_radix(hex, 16).ok())
            .flatten()
            .map(|hex| rgb(hex).into());
    }
    let inner = value.strip_prefix("rgb(")?.strip_suffix(')')?;
    let (channels, alpha) = match inner.split_once('/') {
        Some((channels, alpha)) => (channels, alpha.trim().parse::<f32>().ok()?),
        None => (inner, 1.),
    };
    let channels = channels
        .split_whitespace()
        .map(|channel| channel.parse::<f32>().ok().map(|value| value / 255.))
        .collect::<Option<Vec<_>>>()?;
    let [r, g, b] = channels[..] else {
        return None;
    };
    Some(Rgba { r, g, b, a: alpha }.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The colour as `0xrrggbb` and its alpha in thousandths.
    fn hex(value: Hsla) -> (u32, u16) {
        let rgba = Rgba::from(value);
        let channel = |v: f32| (v * 255.).round() as u32;
        (
            channel(rgba.r) << 16 | channel(rgba.g) << 8 | channel(rgba.b),
            (rgba.a * 1000.).round() as u16,
        )
    }

    #[test]
    fn both_themes_define_every_token_the_window_uses() {
        // Building a theme panics on a missing token, so this checks every one.
        Theme::dark();
        Theme::light();
    }

    #[test]
    fn theme_tokens_are_the_web_desktop_values() {
        let dark = Theme::dark();
        assert_eq!(hex(dark.chrome), (0x0f0f10, 1000));
        assert_eq!(hex(dark.bg), (0x161617, 1000));
        assert_eq!(hex(dark.content), (0x1c1c1e, 1000));
        assert_eq!(hex(dark.panel), (0x1a1a1c, 1000));
        assert_eq!(hex(dark.raised), (0x232325, 1000));
        assert_eq!(hex(dark.input), (0x121213, 1000));
        assert_eq!(hex(dark.hover), (0xffffff, 50));
        assert_eq!(hex(dark.selected), (0xffffff, 85));
        assert_eq!(hex(dark.line), (0xffffff, 75));
        assert_eq!(hex(dark.line_strong), (0xffffff, 130));
        assert_eq!(hex(dark.panel_edge), (0x323233, 1000));
        assert_eq!(hex(dark.text), (0xededed, 1000));
        assert_eq!(hex(dark.secondary), (0xa1a1a1, 1000));
        assert_eq!(hex(dark.muted), (0x9b9b9b, 1000));
        assert_eq!(hex(dark.on_primary), hex(dark.chrome));
    }

    #[test]
    fn light_theme_overrides_the_same_token_names() {
        let light = Theme::light();
        assert_eq!(hex(light.chrome), (0xf2f2f1, 1000));
        assert_eq!(hex(light.bg), (0xffffff, 1000));
        assert_eq!(hex(light.raised), (0xf4f4f3, 1000));
        assert_eq!(hex(light.hover), (0x000000, 40));
        assert_eq!(hex(light.selected), (0x000000, 70));
        assert_eq!(hex(light.line), (0x000000, 85));
        assert_eq!(hex(light.line_strong), (0x000000, 140));
        assert_eq!(hex(light.panel_edge), (0xe1e1e1, 1000));
        assert_eq!(hex(light.text), (0x171717, 1000));
        assert_eq!(hex(light.secondary), (0x5c5c5c, 1000));
        assert_eq!(hex(light.muted), (0x606060, 1000));
    }

    #[test]
    fn theme_sizes_are_the_web_desktop_tokens() {
        let size = |name: &str| -> f32 {
            DESKTOP_DARK
                .lines()
                .find_map(|line| {
                    let value = line.trim().strip_prefix(&format!("--{name}:"))?;
                    value.trim().strip_suffix("px;")?.parse().ok()
                })
                .unwrap_or_else(|| panic!("the desktop sheet sets --{name} in px"))
        };
        assert_eq!(ROW, size("row"));
        assert_eq!(RADIUS, size("radius"));
        assert_eq!(RADIUS_PANEL, size("radius-panel"));
        assert_eq!(MENU_RADIUS, size("menu-radius"));
        assert_eq!(RAIL, size("rail"));
        assert_eq!(TEXT_BASE, size("text-base"));
        assert_eq!(TEXT_SMALL, size("text-small"));
        assert_eq!(TEXT_CAPTION, size("text-caption"));
        assert!(DESKTOP_DARK.contains(&format!("line-height: {LINE_HEIGHT};")));
        assert!(DESKTOP_DARK.contains("font-feature-settings: \"cv11\", \"ss01\";"));
    }

    #[test]
    fn colours_are_read_and_references_skipped() {
        let parsed = colors(
            "--chrome: #0f0f10;\n--hover: rgb(255 255 255 / .05);\n--accent: var(--kanto-accent);\n--kanto-panel: #1d1d1d;\n",
            "",
        );
        assert_eq!(parsed.len(), 3);
        assert_eq!(hex(parsed["chrome"]), (0x0f0f10, 1000));
        assert_eq!(hex(parsed["hover"]), (0xffffff, 50));
        let kanto = colors("--kanto-panel: #1d1d1d;\n--chrome: #000000;\n", "kanto-");
        assert_eq!(kanto.keys().copied().collect::<Vec<_>>(), ["panel"]);
    }

    /// The family name (name ID 1), weight class and italic bit of a TrueType face.
    fn face(bytes: &[u8]) -> (String, u16, bool) {
        let u16_at = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
        let u32_at = |at: usize| u32::from_be_bytes(bytes[at..at + 4].try_into().unwrap());
        let table = |tag: &[u8; 4]| -> usize {
            (0..usize::from(u16_at(4)))
                .map(|index| 12 + 16 * index)
                .find(|&record| &bytes[record..record + 4] == tag)
                .map(|record| u32_at(record + 8) as usize)
                .expect("the face has the table")
        };
        let name = table(b"name");
        let strings = name + usize::from(u16_at(name + 4));
        let family = (0..usize::from(u16_at(name + 2)))
            .map(|index| name + 6 + 12 * index)
            .find(|&record| u16_at(record) == 3 && u16_at(record + 6) == 1)
            .map(|record| {
                let start = strings + usize::from(u16_at(record + 10));
                let units = (0..usize::from(u16_at(record + 8)) / 2)
                    .map(|unit| u16_at(start + 2 * unit))
                    .collect::<Vec<_>>();
                String::from_utf16(&units).unwrap()
            })
            .expect("the face names its family for Windows Unicode");
        let os2 = table(b"OS/2");
        (family, u16_at(os2 + 4), u16_at(os2 + 62) & 1 == 1)
    }

    #[test]
    fn fonts_resolve_to_the_bundled_families() {
        let faces = FONTS.map(face);
        let sans = |weight, italic| (SANS.to_owned(), weight, italic);
        let mono = |weight| (MONO.to_owned(), weight, false);
        assert_eq!(
            faces,
            [
                sans(400, false),
                sans(450, false),
                sans(500, false),
                sans(600, false),
                sans(400, true),
                mono(400),
                mono(500),
            ]
        );
        assert_eq!((Theme::dark().sans, Theme::dark().mono), (SANS, MONO));
    }
}
