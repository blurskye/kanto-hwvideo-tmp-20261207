//! App › Appearance on both layouts, through the device's appearance owner.
use crate::{
    components::shared::dropdown::{Dropdown, DropdownOption},
    features::appearance::{
        model::{CodeFont, Palette},
        Appearance, DeviceAppearance, Motion, Setting, Theme, SCALES,
    },
    primitives::controls::{Button, Section},
};
use dioxus::prelude::*;
use kanto_frontend_shared::presentation::appearance::CODE_SIZES;

const SCHEMES: [(Theme, &str); 3] = [
    (Theme::System, "System"),
    (Theme::Light, "Light"),
    (Theme::Dark, "Dark"),
];
const MOTIONS: [Motion; 3] = [Motion::System, Motion::On, Motion::Off];
/// The bundled or platform faces, as (choice, label, stack).
const FONTS: [(CodeFont, &str, &str); 2] = [
    (
        CodeFont::System,
        "Default",
        "ui-monospace,SFMono-Regular,Consolas,\"Liberation Mono\",monospace",
    ),
    (
        CodeFont::JetBrainsMono,
        "JetBrains Mono",
        "\"JetBrains Mono\",ui-monospace,monospace",
    ),
];

#[component]
fn AppearanceReadError(#[props(default)] compact: bool) -> Element {
    let owner = use_context::<Appearance>();
    let feedback = crate::features::notice::use_notices();
    let saving = (owner.saving)();
    rsx! {
        if (owner.read_failed)() {
            p { role: "alert", class: if compact { "settings-release-error" } else { "sk-alert" },
                "Couldn't read appearance settings."
            }
            Button { r#type: "button", class: "kanto-button", disabled: saving,
                onclick: move |_| owner.retry_read(), "Retry"
            }
            Button { r#type: "button", class: "kanto-button", disabled: saving,
                onclick: move |_| owner.reset(feedback), "Restore defaults"
            }
        }
    }
}

#[component]
pub(super) fn DeviceAppearancePanel(#[props(default)] compact: bool) -> Element {
    if try_consume_context::<Appearance>().is_none() {
        return rsx! {};
    }
    if compact {
        rsx! { PhoneAppearancePanel {} }
    } else {
        rsx! { DesktopAppearancePanel {} }
    }
}

/// Edits the device appearance and reports a failed save against `setting`.
fn set(
    owner: Appearance,
    feedback: crate::features::notice::Notices,
    setting: Setting,
    edit: &dyn Fn(&mut DeviceAppearance),
) {
    let mut next = owner.value();
    edit(&mut next);
    owner.change(next, feedback, setting);
}

fn scale_options() -> Vec<DropdownOption> {
    SCALES
        .iter()
        .map(|size| DropdownOption {
            value: size.to_string(),
            label: format!("{size}%"),
        })
        .collect()
}

/// App › Appearance on the wide layout: scheme, themes, the chat background,
/// interface, then typography.
#[component]
fn DesktopAppearancePanel() -> Element {
    use super::kit::{SkCard, SkPage, SkRow, SkSection, SkSeg};
    let owner = use_context::<Appearance>();
    let value = owner.value();
    let busy = !(owner.ready)() || (owner.saving)();
    let feedback = crate::features::notice::use_notices();
    rsx! {
        SkPage { label: "Appearance",
            AppearanceReadError {}
            SkSection { title: "Color scheme",
                Schemes { busy, feedback }
            }
            SkSection { title: "Themes",
                Themes { busy, feedback }
            }
            crate::features::appearance::background::DesktopBackgroundSettings {}
            SkSection { title: "Interface",
                SkCard {
                    SkRow { title: "Size",
                        end: rsx! { div { class: "sk-control-narrow",
                            Dropdown { value: value.scale.to_string(), options: scale_options(), aria_label: "Interface scale", disabled: busy,
                                on_change: move |size: String| if let Ok(size) = size.parse::<u16>() { set(owner, feedback, Setting::Size, &|next| next.scale = size) } }
                        } }
                    }
                    SkRow { title: "Density",
                        end: rsx! { SkSeg { label: "Desktop form density", labels: vec!["Comfortable", "Compact"], disabled: busy,
                            selected: Some(usize::from(value.compact_density())),
                            on_change: move |index: usize| owner.change(owner.value().with_density(index == 1), feedback, Setting::Density) } }
                    }
                    SkRow { title: "Chat width",
                        end: rsx! { SkSeg { label: "Conversation width", labels: vec!["Reading", "Wide"], disabled: busy,
                            selected: Some(usize::from(value.wide_chat())),
                            on_change: move |index: usize| owner.change(owner.value().with_chat_width(index == 1), feedback, Setting::Width) } }
                    }
                    SkRow { title: "Reduce motion",
                        end: rsx! { SkSeg { label: "Reduced motion", labels: vec!["System", "On", "Off"], disabled: busy,
                            selected: MOTIONS.iter().position(|motion| *motion == value.motion),
                            on_change: move |index: usize| set(owner, feedback, Setting::Motion, &|next| next.motion = MOTIONS[index]) } }
                    }
                }
            }
            SkSection { title: "Typography",
                SkCard { Typography { busy, feedback, phone: false } }
            }
        }
    }
}

/// Phone › Appearance: the same choices in phone sections, then Tool calls.
#[component]
fn PhoneAppearancePanel() -> Element {
    use super::kit::{SkRow, SkSeg};
    let owner = use_context::<Appearance>();
    let app = use_context::<Signal<crate::models::AppState>>();
    let value = owner.value();
    let busy = !(owner.ready)() || (owner.saving)();
    let feedback = crate::features::notice::use_notices();
    rsx! {
        AppearanceReadError { compact: true }
        Section { class: "phone-settings-section phone-general-controls phone-appearance", aria_label: "Color scheme",
            h2 { "Color scheme" }
            Schemes { busy, feedback }
        }
        Section { class: "phone-settings-section phone-general-controls phone-appearance", aria_label: "Themes",
            h2 { "Themes" }
            Themes { busy, feedback }
        }
        Section { class: "phone-settings-section phone-general-controls", aria_label: "Interface",
            h2 { "Interface" }
            div { class: "phone-settings-card",
                Dropdown { value: value.scale.to_string(), options: scale_options(), aria_label: "Interface scale", disabled: busy, row: "Size".to_owned(),
                    on_change: move |size: String| if let Ok(size) = size.parse::<u16>() { set(owner, feedback, Setting::Size, &|next| next.scale = size) } }
                SkRow { title: "Density",
                    end: rsx! { SkSeg { label: "Desktop form density", labels: vec!["Comfortable", "Compact"], disabled: busy,
                        selected: Some(usize::from(value.compact_density())),
                        on_change: move |index: usize| owner.change(owner.value().with_density(index == 1), feedback, Setting::Density) } }
                }
                SkRow { title: "Chat width",
                    end: rsx! { SkSeg { label: "Conversation width", labels: vec!["Reading", "Wide"], disabled: busy,
                        selected: Some(usize::from(value.wide_chat())),
                        on_change: move |index: usize| owner.change(owner.value().with_chat_width(index == 1), feedback, Setting::Width) } }
                }
                SkRow { title: "Reduce motion",
                    end: rsx! { SkSeg { label: "Reduced motion", labels: vec!["System", "On", "Off"], disabled: busy,
                        selected: MOTIONS.iter().position(|motion| *motion == value.motion),
                        on_change: move |index: usize| set(owner, feedback, Setting::Motion, &|next| next.motion = MOTIONS[index]) } }
                }
            }
        }
        Section { class: "phone-settings-section phone-general-controls phone-appearance", aria_label: "Typography",
            h2 { "Typography" }
            div { class: "phone-settings-card", Typography { busy, feedback, phone: true } }
        }
        super::chat_input::PhoneToolViews { app }
    }
}

/// A tiny window in light or dark: sidebar, a few lines and the composer.
#[component]
fn Mini(dark: bool) -> Element {
    rsx! {
        span { class: if dark { "sk-mini dark" } else { "sk-mini light" }, aria_hidden: "true",
            span { class: "side", i {} i {} i {} }
            span { class: "main", i { class: "bubble" } i {} i { class: "short" } span { class: "box", i {} b {} } }
        }
    }
}

/// The selected mark on picker cards.
#[component]
fn Picked() -> Element {
    rsx! { span { class: "sk-picked", aria_hidden: "true", super::kit::SkIcon { name: "check", size: 12 } } }
}

/// System, Light and Dark as window cards; System shows both halves.
#[component]
fn Schemes(busy: bool, feedback: crate::features::notice::Notices) -> Element {
    let owner = use_context::<Appearance>();
    let value = owner.value();
    rsx! {
        div { class: "sk-schemes", role: "group", aria_label: "Color scheme",
            for (theme, label) in SCHEMES {
                Button { key: "{label}", r#type: "button", class: if value.theme == theme { "sk-scheme on" } else { "sk-scheme" },
                    aria_pressed: (value.theme == theme).to_string(), disabled: busy,
                    onclick: move |_| set(owner, feedback, Setting::Scheme, &|next| next.theme = theme),
                    if theme == Theme::System {
                        span { class: "sk-mini-split", Mini { dark: false } Mini { dark: true } }
                    } else {
                        Mini { dark: theme == Theme::Dark }
                    }
                    span { class: "name", "{label}" }
                    if value.theme == theme { Picked {} }
                }
            }
        }
    }
}

/// Each theme's window in light and dark. The card picks both modes; each half
/// picks that mode only.
#[component]
fn Themes(busy: bool, feedback: crate::features::notice::Notices) -> Element {
    let owner = use_context::<Appearance>();
    let value = owner.value();
    rsx! {
        div { class: "sk-themes", role: "group", aria_label: "Themes",
            for palette in Palette::ALL {
                {
                    let light = value.theme_light == palette;
                    let dark = value.theme_dark == palette;
                    let (both, any) = (light && dark, light || dark);
                    let name = palette.name();
                    rsx! {
                        div { key: "{name}", class: if any { "sk-theme on" } else { "sk-theme" },
                            Button { r#type: "button", class: "sk-theme-pick sk-tip", "data-tip": "Use for both light and dark", disabled: busy,
                                aria_pressed: both.to_string(), aria_label: "Use {name} for light and dark",
                                onclick: move |_| set(owner, feedback, Setting::Themes, &|next| { next.theme_light = palette; next.theme_dark = palette; }) }
                            span { class: "sk-theme-look",
                                for mode in [false, true] {
                                    {
                                        let on = if mode { dark } else { light };
                                        let word = if mode { "dark" } else { "light" };
                                        let class = match (mode, on) {
                                            (false, false) => "sk-theme-half light sk-tip",
                                            (false, true) => "sk-theme-half light sk-tip on",
                                            (true, false) => "sk-theme-half dark sk-tip",
                                            (true, true) => "sk-theme-half dark sk-tip on",
                                        };
                                        rsx! {
                                            Button { key: "{word}", r#type: "button", class, "data-tip": "Use for {word} mode only", disabled: busy,
                                                aria_pressed: on.to_string(), aria_label: "Use {name} in {word} mode", style: palette.look(mode),
                                                onclick: move |_| set(owner, feedback, Setting::Themes, &|next| if mode { next.theme_dark = palette } else { next.theme_light = palette }),
                                                Mini { dark: mode }
                                                if on && !both {
                                                    span { class: "sk-theme-mode", aria_hidden: "true",
                                                        super::kit::SkIcon { name: if mode { "moon" } else { "sun" }, size: 11 }
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                            span { class: "name", "{name}"
                                if any && !both { small { if light { "Light mode" } else { "Dark mode" } } }
                            }
                            if any { Picked {} }
                        }
                    }
                }
            }
        }
    }
}

/// Code font and size over a code and terminal sample, then line wrapping.
#[component]
fn Typography(busy: bool, feedback: crate::features::notice::Notices, phone: bool) -> Element {
    use super::kit::{SkRow, SkSwitch};
    let owner = use_context::<Appearance>();
    let value = owner.value();
    // With nothing chosen the wide layout uses its bundled face; the phone, the platform's.
    let face = value.code_font.unwrap_or(if phone {
        CodeFont::System
    } else {
        CodeFont::JetBrainsMono
    });
    let stack = match value.code_font {
        Some(font) => FONTS
            .iter()
            .find(|(choice, ..)| *choice == font)
            .map_or(FONTS[0].2, |(.., stack)| *stack)
            .to_owned(),
        None => format!("var(--mono-font, {})", FONTS[0].2),
    };
    let sample = format!("font-family:{stack};font-size:{}px", value.code_size);
    let fonts: Vec<DropdownOption> = FONTS
        .iter()
        .map(|(font, label, _)| DropdownOption {
            value: font_key(*font).into(),
            label: (*label).into(),
        })
        .collect();
    let sizes: Vec<DropdownOption> = CODE_SIZES
        .map(|size| DropdownOption {
            value: size.to_string(),
            label: format!("{size} px"),
        })
        .collect();
    rsx! {
        div { class: "sk-type",
            div { class: "sk-type-head",
                div { class: "sk-row-text",
                    span { class: "sk-row-title", "Code font" }
                    if phone { span { class: "sk-row-meta", "Code, diffs and the terminal" } }
                }
                div { class: "sk-type-controls",
                    div { class: "sk-type-font",
                        Dropdown { value: font_key(face), options: fonts, aria_label: "Code font", disabled: busy,
                            on_change: move |key: String| if let Some((font, ..)) = FONTS.iter().find(|(font, ..)| font_key(*font) == key) {
                                let font = *font;
                                set(owner, feedback, Setting::CodeFont, &|next| next.code_font = Some(font));
                            } }
                    }
                    div { class: "sk-type-size",
                        Dropdown { value: value.code_size.to_string(), options: sizes, aria_label: "Code size", disabled: busy,
                            on_change: move |size: String| if let Ok(size) = size.parse::<u16>() { set(owner, feedback, Setting::CodeSize, &|next| next.code_size = size) } }
                    }
                }
            }
            div { class: if value.word_wrap { "sk-sample-code wrap" } else { "sk-sample-code" }, style: sample.clone(), aria_hidden: "true",
                div { class: "file", span { "src/formatUser.ts" } span { b { class: "del", "-1" } " " b { class: "add", "+1" } } }
                div { class: "ln", i { "1" } span { b { class: "kw", "export function" } " " b { class: "fn", "formatUser" } "(user: " b { class: "ty", "User" } ") {{" } }
                div { class: "ln del", i { "2" } span { "  " b { class: "kw", "return" } " user.name." b { class: "fn", "toUpperCase" } "();" } }
                div { class: "ln add", i { "2" } span { "  " b { class: "kw", "return" } " " b { class: "st", "`${{user.name}} <${{user.email}}>`" } "; " em { "// 0O 1lI" } } }
                div { class: "ln", i { "3" } span { "}}" } }
            }
            div { class: "sk-sample-term", style: sample, aria_hidden: "true",
                div { b { class: "add", "→" } " " b { class: "fn", "kanto" } " " b { class: "ty", "git:(" b { class: "del", "main" } ")" } " bun run dev" }
                div { " " }
                div { "  " b { class: "add", "VITE" } " v8.0.2  ready in " strong { "1.24s" } }
                div { "  → Local:  " u { class: "fn", "http://127.0.0.1:5173/" } }
                div { " " }
                div { "  " b { class: "add", "✓ 85 passed" } "  " b { class: "st", "△ 2 warnings" } "  " b { class: "del", "× 0 failed" } }
                div { b { class: "add", "→" } " " b { class: "fn", "kanto" } " " b { class: "ty", "git:(" b { class: "del", "main" } ")" } " " span { class: "caret" } }
            }
        }
        SkRow { title: "Wrap long lines", meta: if phone { "In code, diffs and file previews" } else { "" },
            end: rsx! { SkSwitch { label: "Wrap long lines", value: value.word_wrap, disabled: busy,
                on_change: move |wrap: bool| set(owner, feedback, Setting::Wrap, &|next| next.word_wrap = wrap) } }
        }
    }
}

fn font_key(font: CodeFont) -> &'static str {
    match font {
        CodeFont::System => "System",
        CodeFont::JetBrainsMono => "JetBrains Mono",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn render(compact: bool, value: DeviceAppearance) -> String {
        fn scene(props: (bool, DeviceAppearance)) -> Element {
            let app = use_signal(crate::models::AppState::default);
            use_context_provider(|| app);
            crate::features::device_preferences::provide(app);
            crate::features::appearance::provide_fixed(props.1);
            rsx! { DeviceAppearancePanel { compact: props.0 } }
        }
        let mut dom = VirtualDom::new_with_props(scene, (compact, value));
        dom.rebuild_in_place();
        dioxus::ssr::render(&dom)
    }

    #[test]
    fn both_layouts_follow_the_mock_and_have_no_accent_color() {
        for compact in [false, true] {
            let html = render(compact, DeviceAppearance::default());
            let order = [
                "Color scheme",
                "Themes",
                "Interface",
                "Typography",
                "Code font",
                "Wrap long lines",
            ];
            let at: Vec<_> = order
                .iter()
                .map(|label| {
                    html.find(label)
                        .unwrap_or_else(|| panic!("{label}: {html}"))
                })
                .collect();
            assert!(at.windows(2).all(|pair| pair[0] < pair[1]), "{html}");
            // The group is "sk-schemes"; count the three scheme buttons only.
            let schemes = html.matches("class=\"sk-scheme").count();
            assert_eq!(
                schemes - html.matches("class=\"sk-schemes\"").count(),
                3,
                "{html}"
            );
            assert_eq!(html.matches("sk-theme-half").count(), 12, "{html}");
            assert!(
                html.contains("sk-mini-split") && html.contains("formatUser"),
                "{html}"
            );
            for gone in ["Accent", "accent color", "Diff colors", "sk-orb", "›"] {
                assert!(!html.contains(gone), "{gone}: {html}");
            }
            assert_eq!(
                html.contains("Code, diffs and the terminal"),
                compact,
                "{html}"
            );
        }
    }

    #[test]
    fn a_theme_used_for_one_mode_says_which() {
        let value = DeviceAppearance {
            theme_light: Palette::Ocean,
            ..DeviceAppearance::default()
        };
        let html = render(false, value);
        assert!(html.contains("Light mode"), "{html}");
        assert!(
            html.contains("--t-accent:"),
            "each half carries its theme's look: {html}"
        );
    }
}
