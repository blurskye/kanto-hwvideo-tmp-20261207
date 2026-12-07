//! Shared CSS output; no browser/native theme or motion branches.
use super::*;

const DARK: &str = include_str!("dark.css");
const LIGHT: &str = include_str!("light.css");
/// The wide layout's surfaces, text and type scale. Declared on the app root
/// while it is not in its phone layout, so the phone keeps the palettes above.
const DESKTOP_DARK: &str = include_str!("desktop-dark.css");
const DESKTOP_LIGHT: &str = include_str!("desktop-light.css");
const DESKTOP_RULES: &str = include_str!("desktop.css");
/// The selector that scopes every wide-layout rule.
const DESKTOP: &str = ".kanto-app[data-phone=false]";
/// Durations and easings every transition uses; one owner beside the palettes.
pub(super) const MOTION: &str = include_str!("motion.css");
const REDUCED: &str = "*,*::before,*::after{scroll-behavior:auto!important;animation:none!important;transition:none!important}.composer-stage-motion{will-change:auto!important}.thinking-shimmer{color:var(--kanto-text-secondary)!important;background:none!important}.phone-address-progress::after{width:100%!important;opacity:.5}";

fn policy_css(value: DeviceAppearance, system: SystemAppearance) -> String {
    let light = if value.dark(system) { "" } else { LIGHT };
    let scheme = if value.dark(system) { "dark" } else { "light" };
    let tuning = palette_css(value, value.dark(system));
    let mut css = format!(
        ":root{{{DARK}{light}{MOTION}{tuning}color-scheme:{scheme}}}html,body{{background:var(--kanto-canvas)}}"
    );
    // Until platform facts arrive, SSR can still honor standard system media
    // queries. A native portal result subsequently uses exactly the same policy.
    if value.theme == Theme::System && system.dark.is_none() {
        css.push_str(&format!(
            "@media(prefers-color-scheme:dark){{:root{{{DARK}{}color-scheme:dark}}}}",
            palette_css(value, true)
        ));
    }
    css.push_str(&desktop_css(value, system));
    if value.reduce_motion(system) {
        css.push_str(REDUCED);
    } else if value.motion == Motion::System && system.reduced_motion.is_none() {
        css.push_str(&format!(
            "@media(prefers-reduced-motion:reduce){{{REDUCED}}}"
        ));
    }
    css.push_str(".bg-kanto-diff-add.text-kanto-success{color:var(--kanto-diff-add-fg,var(--kanto-success))}.bg-kanto-diff-remove.text-kanto-danger{color:var(--kanto-diff-remove-fg,var(--kanto-danger))}");
    css.push_str(&layout_css(value));
    css.push_str(&code_css(value));
    css.push_str(".settings-chat-backdrop{position:absolute;inset:0;width:100%;height:100%;object-fit:cover;pointer-events:none}");
    css
}

/// Apply the shared code appearance to the mounted components. The virtual
/// editor and PTY grid keep their fixed-height and fixed-cell layouts.
fn code_css(value: DeviceAppearance) -> String {
    use super::model::CodeFont;
    const TEXT: &str =
        ".kanto-app :is(pre,code,.tool-code,.kanto-editor-viewport,.kanto-terminal-grid)";
    const LINES: &str = ".kanto-app :is(pre,pre code,.transcript-file-evidence code,.tool-code)";
    let mut css = String::new();
    if let Some(face) = value.code_font {
        let family = match face {
            CodeFont::System => "ui-monospace,SFMono-Regular,Consolas,monospace",
            CodeFont::JetBrainsMono => "\"JetBrains Mono\",ui-monospace,monospace",
        };
        css.push_str(&format!("{TEXT}{{font-family:{family}!important}}"));
    }
    if value.word_wrap {
        css.push_str(&format!("{LINES}{{white-space:pre-wrap!important;overflow-wrap:anywhere!important;min-width:0}}"));
    }
    css
}

/// The wide layout's tokens and base rules, with the same theme choice and
/// palette tint as the policy above.
fn desktop_css(value: DeviceAppearance, system: SystemAppearance) -> String {
    let light = if value.dark(system) {
        ""
    } else {
        DESKTOP_LIGHT
    };
    let tint = desktop_tint(value, value.dark(system));
    let mut css = format!("{DESKTOP}{{{DESKTOP_DARK}{light}{tint}}}");
    if value.theme == Theme::System && system.dark.is_none() {
        let tint = desktop_tint(value, true);
        css.push_str(&format!(
            "@media(prefers-color-scheme:dark){{{DESKTOP}{{{DESKTOP_DARK}{tint}}}}}"
        ));
    }
    css.push_str(DESKTOP_RULES);
    css
}

/// Tinted palettes shade the wide layout's surfaces with their hue; hover,
/// selection and lines stay neutral overlays.
fn desktop_tint(value: DeviceAppearance, dark: bool) -> String {
    let (hue, tint) = palette_tint(value, dark);
    if tint == 0.0 {
        return String::new();
    }
    let surfaces = if dark {
        [
            ("chrome", 0.169),
            ("bg", 0.201),
            ("content", 0.227),
            ("panel", 0.219),
            ("raised", 0.257),
            ("input", 0.183),
        ]
    } else {
        [
            ("chrome", 0.961),
            ("bg", 0.995),
            ("content", 0.995),
            ("panel", 0.995),
            ("raised", 0.967),
            ("input", 0.995),
        ]
    };
    surfaces
        .into_iter()
        .map(|(name, lightness)| format!("--{name}:oklch({lightness} {tint} {hue});"))
        .collect()
}

fn palette_tint(value: DeviceAppearance, dark: bool) -> (u16, f64) {
    if dark {
        value.theme_dark
    } else {
        value.theme_light
    }
    .tint()
}

fn palette_css(value: DeviceAppearance, dark: bool) -> String {
    use super::model::Palette;
    let palette = if dark {
        value.theme_dark
    } else {
        value.theme_light
    };
    let mut css = String::new();
    let (hue, tint) = palette_tint(value, dark);
    if palette == Palette::Kanto {
        css.push_str(if dark {
            "--settings-page-bg:#181818;--settings-sidebar-bg:#141414;--settings-card-bg:#1e1e1e;"
        } else {
            "--settings-page-bg:#f7f7f5;--settings-sidebar-bg:#efefec;--settings-card-bg:#fff;"
        });
    } else {
        css.push_str(
            "--settings-page-bg:initial;--settings-sidebar-bg:initial;--settings-card-bg:initial;",
        );
    }
    if tint > 0.0 {
        for (name, lightness) in if dark {
            [
                ("canvas", 0.215),
                ("sidebar", 0.185),
                ("panel", 0.23),
                ("content", 0.25),
                ("raised", 0.275),
                ("input", 0.23),
                ("hover", 0.275),
                ("selected", 0.31),
                ("border", 0.345),
            ]
        } else {
            [
                ("canvas", 0.975),
                ("sidebar", 0.95),
                ("panel", 0.96),
                ("content", 0.995),
                ("raised", 0.935),
                ("input", 0.995),
                ("hover", 0.935),
                ("selected", 0.905),
                ("border", 0.87),
            ]
        } {
            css.push_str(&format!("--kanto-{name}:oklch({lightness} {tint} {hue});"));
        }
    }
    if palette != Palette::Kanto {
        let accent = palette.accent(dark);
        css.push_str(&format!("--kanto-accent:{accent};--kanto-link:{accent};--kanto-accent-soft:color-mix(in srgb,{accent} 15%,transparent);"));
    }
    css
}

fn layout_css(value: DeviceAppearance) -> String {
    // The mock's reading column: 840px, or 1100px when the chat is set to wide.
    let width = if value.wide_chat() { 1100 } else { 840 };
    let density = if value.compact_density() {
        // Desktop spacing only: never shrink scaled touch targets or change
        // input/editor ownership. DOM nodes and focus stay mounted.
        "@media(min-width:761px){.settings-release-switch-row,.settings-release-fact,.kanto-setting-row{min-height:36px;padding-top:6px;padding-bottom:6px}.settings-release-section{margin-top:20px}}"
    } else {
        ""
    };
    format!(".chat-message-column{{max-width:{width}px!important}}.composer-stage{{width:min({width}px,calc(100% - 40px))}}.kanto-main-pane{{--desktop-chat-width:{width}px}}.kanto-main-pane .chat-message-column{{max-width:{width}px!important}}{density}")
}

fn viewport_css(measured: Option<(f64, f64)>) -> String {
    let dimension = |value: Option<f64>, fallback: &str| {
        value
            .filter(|value| value.is_finite() && *value > 0.0)
            .map(|value| format!("{value}px"))
            .unwrap_or_else(|| format!("calc({fallback} / var(--ui-scale))"))
    };
    let width = dimension(measured.map(|size| size.0), "100vw");
    let height = dimension(measured.map(|size| size.1), "100dvh");
    format!("--kanto-viewport-width:{width}!important;--kanto-viewport-height:{height}!important")
}

#[component]
pub(crate) fn AppearanceStyle() -> Element {
    let appearance = use_context::<Appearance>();
    let viewport = use_context::<crate::platform::viewport::MeasuredViewport>();
    let value = appearance.value();
    let colors = policy_css(value, (appearance.system)());
    // Mirror only after authoritative device storage loads. SSR and hydration
    // share the cookie projection; native startup reads its bounded local record.
    use_effect(move || {
        if (appearance.ready)() {
            let value = (appearance.value)();
            crate::platform::appearance::boot::remember(value.theme);
        }
    });
    let viewport = viewport_css(viewport.0());
    let scale = (appearance.scale)();
    let metrics = format!(":root{{--ui-scale:{scale}!important;--code-font-size:{}px!important;{viewport}}}#main{{zoom:var(--ui-scale)}}", value.code_size);
    rsx! {
        // Real style nodes update in both renderers. Only closed-model CSS is
        // inserted: ordinary dynamic children get SSR hydration comments, which
        // are literal text inside HTML raw-text elements and break hydration.
        style { id: "kanto-appearance-policy", "data-theme-preference": value.theme.as_str(), "data-motion-preference": value.motion.as_str(), dangerous_inner_html: colors }
        style { id: "kanto-appearance-metrics", dangerous_inner_html: metrics }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reloaded_code_policy_targets_real_surfaces_and_keeps_terminal_cells() {
        let saved = DeviceAppearance::parse(
            r#"{"codeFont":"JetBrains Mono","wordWrap":true,"codeSize":15}"#,
        )
        .unwrap();
        let css = code_css(saved);
        assert!(css.contains("JetBrains Mono"));
        assert!(css.contains(".kanto-terminal-grid"));
        assert!(css.contains(".kanto-editor-viewport"));
        let wrap = css
            .split('}')
            .find(|rule| rule.contains("pre-wrap"))
            .unwrap();
        assert!(wrap.contains(".transcript-file-evidence code"));
        assert!(!wrap.contains("terminal"));
        assert_eq!(saved.code_size, 15);
    }

    #[test]
    fn absent_faces_do_not_replace_the_actual_family() {
        let saved = DeviceAppearance::parse(r#"{"codeFont":"Fira Code","wordWrap":true}"#).unwrap();
        assert!(saved.code_font.is_none());
        assert!(!code_css(saved).contains("font-family"));
    }

    #[test]
    fn initial_palette_and_canvas_are_css_without_a_boot_script() {
        let css = policy_css(
            DeviceAppearance {
                theme: Theme::Dark,
                ..Default::default()
            },
            SystemAppearance::default(),
        );
        assert!(css.contains("color-scheme:dark"));
        assert!(css.contains("html,body{background:var(--kanto-canvas)}"));
        assert!(css.contains(DARK));
        assert!(!css.contains(LIGHT));
        assert!(
            policy_css(DeviceAppearance::default(), SystemAppearance::default())
                .contains("@media(prefers-color-scheme:dark)")
        );
    }

    #[test]
    fn viewport_css_respects_platform_height_owner_and_normalized_width() {
        assert_eq!(viewport_css(None), "--kanto-viewport-width:calc(100vw / var(--ui-scale))!important;--kanto-viewport-height:calc(100dvh / var(--ui-scale))!important");
        assert_eq!(
            viewport_css(Some((960.0, 640.0))),
            "--kanto-viewport-width:960px!important;--kanto-viewport-height:640px!important"
        );
        assert_eq!(viewport_css(Some((f64::NAN, 0.0))), viewport_css(None));
    }

    #[test]
    fn semantic_palette_and_scaled_touch_sizes_keep_their_shared_source() {
        assert!(DARK.contains("--kanto-text-muted: #989898"));
        assert!(LIGHT.contains("--kanto-text-muted: #646460"));
        assert!(
            include_str!("../../../input.css").contains("max(44px, calc(44px / var(--ui-scale)))")
        );
    }

    #[test]
    fn layout_consumers_change_geometry_without_overriding_touch_or_motion() {
        let value = DeviceAppearance::default()
            .with_density(true)
            .with_chat_width(true);
        let css = layout_css(value);
        assert!(css.contains(".chat-message-column{max-width:1100px!important}"));
        assert!(css.contains(".composer-stage{width:min(1100px"));
        assert!(css.contains("@media(min-width:761px)"));
        assert!(!css.contains("textarea") && !css.contains("animation") && !css.contains("44px"));
        assert!(layout_css(DeviceAppearance::default()).contains("max-width:840px"));
    }

    #[test]
    fn motion_tokens_ship_with_every_policy_and_match_the_rust_exit() {
        for theme in [Theme::Dark, Theme::Light, Theme::System] {
            let css = policy_css(
                DeviceAppearance {
                    theme,
                    ..Default::default()
                },
                SystemAppearance::default(),
            );
            assert!(css.contains("--kanto-motion-fast:") && css.contains("--kanto-ease-in:"));
        }
        let base = MOTION
            .split("--kanto-motion-base:")
            .nth(1)
            .and_then(|rest| rest.split(';').next())
            .map(str::trim);
        assert_eq!(
            base,
            Some(format!("{}ms", super::super::MOTION_EXIT.as_millis()).as_str())
        );
    }

    /// The appearance policy is the only reduced-motion switch, so its
    /// `!important` reset must reach every stylesheet: none may declare motion
    /// with `!important` or follow the system query behind the user's back.
    #[test]
    fn reduced_motion_policy_reaches_every_shipped_stylesheet() {
        fn sheets(dir: &std::path::Path, found: &mut Vec<std::path::PathBuf>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    sheets(&path, found);
                } else if path.extension().is_some_and(|ext| ext == "css")
                    && !path.ends_with("assets/tailwind.css")
                {
                    found.push(path);
                }
            }
        }
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut found = vec![root.join("input.css")];
        sheets(&root.join("assets"), &mut found);
        sheets(&root.join("src"), &mut found);
        assert!(found.len() > 5, "{found:?}");
        for path in found {
            let css = std::fs::read_to_string(&path).unwrap();
            assert!(
                !css.contains("prefers-reduced-motion"),
                "{}",
                path.display()
            );
            for declaration in css.split([';', '{', '}']) {
                let declaration = declaration.trim();
                let motion =
                    declaration.starts_with("animation") || declaration.starts_with("transition");
                assert!(
                    !(motion
                        && declaration.contains("!important")
                        && !declaration.contains("none")),
                    "{}: {declaration}",
                    path.display()
                );
            }
        }
        let reduced = policy_css(
            DeviceAppearance {
                motion: Motion::On,
                ..Default::default()
            },
            SystemAppearance::default(),
        );
        assert!(reduced.contains("animation:none!important;transition:none!important"));
        let system = policy_css(DeviceAppearance::default(), SystemAppearance::default());
        assert!(system.contains("@media(prefers-reduced-motion:reduce){*,*::before"));
    }

    #[test]
    fn wide_layout_declares_inter_and_its_tokens_without_touching_the_phone() {
        let faces = super::super::fonts::font_faces();
        assert_eq!(faces.matches("@font-face{").count(), 5);
        assert_eq!(faces.matches("font-family:\"Inter Variable\"").count(), 2);
        assert_eq!(faces.matches("font-family:\"JetBrains Mono\"").count(), 3);
        assert_eq!(faces.matches("format(\"woff2\")").count(), 5);
        let dark = policy_css(
            DeviceAppearance {
                theme: Theme::Dark,
                ..Default::default()
            },
            SystemAppearance::default(),
        );
        let wide = dark.split(".kanto-app[data-phone=false]{").nth(1).unwrap();
        for token in [
            "--ui-font: \"Inter Variable\"",
            "font-family: var(--ui-font)",
            "font-size: var(--text-base)",
            "--text-base: 13px",
            "--row: 28px",
            "--radius-panel: 10px",
            "--chrome: #0f0f10",
            "font-feature-settings: \"cv11\", \"ss01\"",
        ] {
            assert!(wide.contains(token), "{token}");
        }
        // The phone keeps the shared palettes: nothing wide-only on :root.
        let root = dark.split(".kanto-app").next().unwrap();
        assert!(!root.contains("--ui-font") && !root.contains("--chrome"));
        assert!(!dark.contains(DESKTOP_LIGHT));
        let light = policy_css(
            DeviceAppearance {
                theme: Theme::Light,
                ..Default::default()
            },
            SystemAppearance::default(),
        );
        assert!(light.contains(DESKTOP_LIGHT));
        let tinted = policy_css(
            DeviceAppearance {
                theme: Theme::Dark,
                theme_dark: crate::features::appearance::model::Palette::Ocean,
                ..Default::default()
            },
            SystemAppearance::default(),
        );
        assert!(tinted.contains("--chrome:oklch(0.169 0.025 235);"));
        assert!(
            policy_css(DeviceAppearance::default(), SystemAppearance::default())
                .contains("@media(prefers-color-scheme:dark){.kanto-app[data-phone=false]{")
        );
    }

    #[test]
    fn explicit_motion_off_does_not_retain_a_system_reduction_rule() {
        let system = SystemAppearance {
            dark: Some(true),
            reduced_motion: Some(true),
        };
        let mut value = DeviceAppearance::default();
        assert!(policy_css(value, system).contains("animation:none!important"));
        value.motion = Motion::Off;
        assert!(!policy_css(value, system).contains("animation:none!important"));
        assert!(!policy_css(value, system).contains("prefers-reduced-motion"));
        value.theme = Theme::Light;
        assert!(policy_css(value, system).contains(LIGHT));
    }
}
