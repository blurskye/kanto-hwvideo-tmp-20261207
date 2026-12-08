//! The appearance preference format and policy shared by every graphical client.
use serde::{Deserialize, Serialize};

pub(crate) use kanto_frontend_shared::presentation::appearance::{
    CODE_SIZES, DEFAULT_CODE_SIZE, DEFAULT_SCALE, SCALES,
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Theme {
    #[default]
    System,
    Light,
    Dark,
}
impl Theme {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Motion {
    #[default]
    System,
    // These are the existing "Reduce motion" values, not "enable animations".
    On,
    Off,
}
impl Motion {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Density {
    #[default]
    Comfortable,
    Compact,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum ChatWidth {
    #[default]
    Reading,
    Wide,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Palette {
    #[default]
    Kanto,
    Ocean,
    Grove,
    Ember,
    Iris,
    Rose,
}
impl Palette {
    pub(crate) const ALL: [Self; 6] = [
        Self::Kanto,
        Self::Ocean,
        Self::Grove,
        Self::Ember,
        Self::Iris,
        Self::Rose,
    ];
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Kanto => "Kanto",
            Self::Ocean => "Ocean",
            Self::Grove => "Grove",
            Self::Ember => "Ember",
            Self::Iris => "Iris",
            Self::Rose => "Rose",
        }
    }
    /// The hue and chroma a tinted palette shades surfaces with; Kanto is neutral.
    pub(crate) fn tint(self) -> (u16, f64) {
        match self {
            Self::Kanto => (0, 0.0),
            Self::Ocean => (235, 0.025),
            Self::Grove => (160, 0.02),
            Self::Ember => (45, 0.02),
            Self::Iris => (295, 0.025),
            Self::Rose => (355, 0.025),
        }
    }
    /// The colours of this palette's mini window in one mode, for the scheme
    /// and theme cards: its tinted surfaces and its accent.
    pub(crate) fn look(self, dark: bool) -> String {
        let (hue, tint) = self.tint();
        let (content, side, line) = if dark {
            (0.25, 0.185, 0.345)
        } else {
            (0.995, 0.95, 0.87)
        };
        let bar: f64 = if dark { line + 0.07 } else { line - 0.07 };
        let tone = |lightness: f64| format!("oklch({lightness:.3} {tint} {hue})");
        format!(
            "--t-bg:{};--t-side:{};--t-line:{};--t-bar:{};--t-accent:{}",
            tone(content),
            tone(side),
            tone(line),
            tone(bar),
            self.accent(dark)
        )
    }
    pub(crate) fn accent(self, dark: bool) -> &'static str {
        match (self, dark) {
            (Self::Kanto, _) => "#2f80ed",
            (Self::Ocean, false) => "#0a84c6",
            (Self::Ocean, true) => "#4db7e8",
            (Self::Grove, false) => "#1f8a5b",
            (Self::Grove, true) => "#4cc38a",
            (Self::Ember, false) => "#c8571f",
            (Self::Ember, true) => "#f08a4b",
            (Self::Iris, false) => "#7a4fd6",
            (Self::Iris, true) => "#a98bf0",
            (Self::Rose, false) => "#c9356f",
            (Self::Rose, true) => "#ef6fa0",
        }
    }
}
/// Only faces that are bundled or supplied by the platform.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum CodeFont {
    System,
    #[serde(rename = "JetBrains Mono")]
    JetBrainsMono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DeviceAppearance {
    pub(crate) theme_light: Palette,
    pub(crate) theme_dark: Palette,
    pub(crate) theme: Theme,
    pub(crate) scale: u16,
    pub(crate) code_size: u16,
    pub(crate) code_font: Option<CodeFont>,
    pub(crate) word_wrap: bool,
    pub(crate) motion: Motion,
    // Missing fields preserve older installations' machine defaults until the
    // user chooses a device-local override. No daemon record is rewritten.
    pub(crate) composer_motion: Option<bool>,
    pub(crate) composer_bottom: Option<bool>,
    pub(crate) density: Density,
    pub(crate) chat_width: ChatWidth,
}

impl Default for DeviceAppearance {
    fn default() -> Self {
        Self {
            theme_light: Palette::Kanto,
            theme_dark: Palette::Kanto,
            theme: Theme::System,
            scale: DEFAULT_SCALE,
            code_size: DEFAULT_CODE_SIZE,
            code_font: None,
            word_wrap: false,
            motion: Motion::System,
            composer_motion: None,
            composer_bottom: None,
            density: Density::Comfortable,
            chat_width: ChatWidth::Reading,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct SystemAppearance {
    pub(crate) dark: Option<bool>,
    pub(crate) reduced_motion: Option<bool>,
}

impl DeviceAppearance {
    pub(crate) fn compact_density(self) -> bool {
        self.density == Density::Compact
    }
    pub(crate) fn wide_chat(self) -> bool {
        self.chat_width == ChatWidth::Wide
    }
    pub(crate) fn with_density(mut self, compact: bool) -> Self {
        self.density = if compact {
            Density::Compact
        } else {
            Density::Comfortable
        };
        self
    }
    pub(crate) fn with_chat_width(mut self, wide: bool) -> Self {
        self.chat_width = if wide {
            ChatWidth::Wide
        } else {
            ChatWidth::Reading
        };
        self
    }
    /// Read the existing device format without allowing one malformed field to
    /// erase the other valid preferences. No platform-specific default policy.
    pub(crate) fn parse(raw: &str) -> Result<Self, String> {
        if raw.len() > 4096 {
            return Err("Saved appearance preferences exceed 4 KiB.".into());
        }
        let value: serde_json::Value = serde_json::from_str(raw)
            .map_err(|_| "Saved appearance preferences are not valid JSON.".to_owned())?;
        if !value.is_object() {
            return Err("Saved appearance preferences must be a JSON object.".into());
        }
        let mut result = Self::default();
        result.theme = match value["theme"].as_str() {
            Some("dark") => Theme::Dark,
            Some("light") => Theme::Light,
            _ => Theme::System,
        };
        result.theme_light =
            serde_json::from_value(value["themeLight"].clone()).unwrap_or_default();
        result.theme_dark = serde_json::from_value(value["themeDark"].clone()).unwrap_or_default();
        result.motion = match value["motion"].as_str() {
            Some("on") => Motion::On,
            Some("off") => Motion::Off,
            _ => Motion::System,
        };
        if let Some(scale) = value["scale"].as_f64() {
            if let Some(valid) = SCALES
                .into_iter()
                .find(|candidate| f64::from(*candidate) == scale)
            {
                result.scale = valid;
            }
        }
        if let Some(size) = value["codeSize"]
            .as_f64()
            .filter(|v| v.is_finite() && v.fract() == 0.0)
        {
            result.code_size =
                size.clamp(f64::from(*CODE_SIZES.start()), f64::from(*CODE_SIZES.end())) as u16;
        }
        result.code_font = serde_json::from_value(value["codeFont"].clone()).ok();
        result.word_wrap = value["wordWrap"].as_bool().unwrap_or(false);
        result.composer_motion = value["composerMotion"].as_bool();
        result.composer_bottom = value["composerBottom"].as_bool();
        result.density = if value["density"].as_str() == Some("compact") {
            Density::Compact
        } else {
            Density::Comfortable
        };
        result.chat_width = if value["chatWidth"].as_str() == Some("wide") {
            ChatWidth::Wide
        } else {
            ChatWidth::Reading
        };
        Ok(result)
    }

    pub(crate) fn validate(self) -> Result<Self, String> {
        if !SCALES.contains(&self.scale) || !CODE_SIZES.contains(&self.code_size) {
            return Err("Choose a supported display scale and a code size from 10 to 18.".into());
        }
        Ok(self)
    }

    pub(crate) fn dark(self, system: SystemAppearance) -> bool {
        match self.theme {
            Theme::System => system.dark.unwrap_or(false),
            Theme::Light => false,
            Theme::Dark => true,
        }
    }

    pub(crate) fn reduce_motion(self, system: SystemAppearance) -> bool {
        match self.motion {
            Motion::System => system.reduced_motion.unwrap_or(false),
            Motion::On => true,
            Motion::Off => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_pairs_round_trip_independently() {
        let value = DeviceAppearance {
            theme_light: Palette::Ocean,
            theme_dark: Palette::Rose,
            ..Default::default()
        };
        assert_eq!(
            DeviceAppearance::parse(&serde_json::to_string(&value).unwrap()).unwrap(),
            value
        );
        let repaired = DeviceAppearance::parse(r#"{"themeLight":"unknown"}"#).unwrap();
        assert_eq!(repaired.theme_light, Palette::Kanto);
    }

    /// Upgrade: a device saved before the accent and diff colours were removed
    /// keeps every other choice, and the next save drops the old fields.
    #[test]
    fn saved_accent_and_diff_colors_are_dropped_on_upgrade() {
        let old = r#"{"theme":"dark","themeLight":"Ocean","themeDark":"Rose","accent":9133302,"diffColors":"Colorblind","scale":110,"codeSize":14,"wordWrap":true}"#;
        let upgraded = DeviceAppearance::parse(old).unwrap();
        assert_eq!(
            upgraded,
            DeviceAppearance {
                theme: Theme::Dark,
                theme_light: Palette::Ocean,
                theme_dark: Palette::Rose,
                scale: 110,
                code_size: 14,
                word_wrap: true,
                ..Default::default()
            }
        );
        let saved = serde_json::to_string(&upgraded).unwrap();
        assert!(
            !saved.contains("accent") && !saved.contains("diffColors"),
            "{saved}"
        );
        assert_eq!(DeviceAppearance::parse(&saved).unwrap(), upgraded);
    }

    #[test]
    fn each_palette_look_carries_its_own_tint_and_accent() {
        let kanto = Palette::Kanto.look(true);
        assert!(kanto.contains("--t-bg:oklch(0.250 0 0)"), "{kanto}");
        assert!(kanto.contains("--t-accent:#2f80ed"), "{kanto}");
        let ocean = Palette::Ocean.look(false);
        assert!(
            ocean.contains("oklch(0.995 0.025 235)")
                && ocean.contains("--t-bar:oklch(0.800 0.025 235)"),
            "{ocean}"
        );
        assert!(ocean.contains(&format!("--t-accent:{}", Palette::Ocean.accent(false))));
    }

    #[test]
    fn existing_device_values_share_one_normalization_and_round_trip() {
        let input =
            DeviceAppearance::parse(r#"{"theme":"dark","scale":125,"codeSize":18,"motion":"off"}"#)
                .unwrap();
        assert_eq!(
            input,
            DeviceAppearance {
                theme: Theme::Dark,
                scale: 125,
                code_size: 18,
                motion: Motion::Off,
                ..Default::default()
            }
        );
        assert_eq!(
            DeviceAppearance::parse(&serde_json::to_string(&input).unwrap()).unwrap(),
            input
        );
        let repaired = DeviceAppearance::parse(
            r#"{"theme":"invalid","scale":999,"codeSize":-2,"motion":"on"}"#,
        )
        .unwrap();
        assert_eq!(
            repaired,
            DeviceAppearance {
                code_size: 10,
                motion: Motion::On,
                ..Default::default()
            }
        );
        assert_eq!(
            DeviceAppearance::parse(r#"{"codeSize":11.0,"scale":80.0}"#)
                .unwrap()
                .code_size,
            11
        );
        assert_eq!(
            DeviceAppearance::parse(r#"{"codeSize":11.5}"#)
                .unwrap()
                .code_size,
            12
        );
        assert!(DeviceAppearance::parse("{broken").is_err());
        for non_object in ["null", "[]", "42", "true", r#""dark""#] {
            assert!(DeviceAppearance::parse(non_object).is_err());
        }
        assert!(DeviceAppearance::parse(&" ".repeat(4097)).is_err());
    }

    #[test]
    fn density_and_chat_width_are_additive_and_preserve_motion_off() {
        let old = DeviceAppearance::parse(r#"{"motion":"off","composerBottom":true}"#).unwrap();
        assert!(!old.compact_density());
        assert!(!old.wide_chat());
        let chosen = old.with_density(true).with_chat_width(true);
        let roundtrip = DeviceAppearance::parse(&serde_json::to_string(&chosen).unwrap()).unwrap();
        assert_eq!(roundtrip, chosen);
        assert_eq!(roundtrip.motion, Motion::Off);
        assert_eq!(roundtrip.composer_bottom, Some(true));
    }

    #[test]
    fn composer_overrides_are_additive_device_preferences() {
        let old = DeviceAppearance::parse(r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(old.composer_motion, None);
        assert_eq!(old.composer_bottom, None);
        let chosen = DeviceAppearance {
            composer_motion: Some(false),
            composer_bottom: Some(true),
            ..old
        };
        assert_eq!(
            DeviceAppearance::parse(&serde_json::to_string(&chosen).unwrap()).unwrap(),
            chosen
        );
        assert_eq!(
            DeviceAppearance::parse(r#"{"composerBottom":"invalid"}"#)
                .unwrap()
                .composer_bottom,
            None
        );
    }

    #[test]
    fn explicit_preferences_override_system_facts_identically_on_every_client() {
        for dark in [false, true] {
            for reduced_motion in [false, true] {
                let system = SystemAppearance {
                    dark: Some(dark),
                    reduced_motion: Some(reduced_motion),
                };
                let mut value = DeviceAppearance::default();
                assert_eq!(value.dark(system), dark);
                assert_eq!(value.reduce_motion(system), reduced_motion);
                value.theme = Theme::Dark;
                value.motion = Motion::On;
                assert!(value.dark(system));
                assert!(value.reduce_motion(system));
                value.theme = Theme::Light;
                value.motion = Motion::Off;
                assert!(!value.dark(system));
                assert!(!value.reduce_motion(system));
            }
        }
    }
}
