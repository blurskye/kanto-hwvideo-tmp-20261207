//! Appearance choices apply to this app immediately, not to the selected machine.

pub(crate) mod background;
use super::layout::{card, group, page, row, row_text, seg, select, CONTROL_NARROW};
use super::prefs::{self, DiffColors, MotionChoice, Palette, Prefs, ThemeChoice};
use super::{Menu, Settings};
use crate::theme::{px, Theme, TEXT_SMALL};
use gpui::{div, prelude::*, rgb, ClickEvent, Context, Div, FontWeight, Hsla, SharedString};
use kanto_frontend_shared::presentation::appearance::{CODE_SIZES, SCALES};

const SAVE_ERROR: &str = "Couldn't save the appearance.";

pub fn render(settings: &Settings, theme: Theme, cx: &mut Context<Settings>) -> impl IntoElement {
    let current = prefs::current();
    let scales: Vec<SharedString> = SCALES.iter().map(|s| format!("{s}%").into()).collect();
    let sizes: Vec<u16> = CODE_SIZES.collect();
    let size_labels: Vec<SharedString> = sizes.iter().map(|s| format!("{s} px").into()).collect();
    let motions = [MotionChoice::System, MotionChoice::On, MotionChoice::Off];
    let interface = card(theme)
        .child(
            row(theme, false)
                .child(row_text("Size", "", theme))
                .child(select(
                    "interface-size",
                    CONTROL_NARROW,
                    &scales,
                    SCALES.iter().position(|s| *s == current.interface_scale),
                    settings.menu == Some(Menu::Scale),
                    false,
                    theme,
                    cx,
                    |this, open, cx| this.toggle_menu(Menu::Scale, open, cx),
                    |this, index, cx| {
                        this.save_preference(
                            SAVE_ERROR,
                            move |prefs| prefs.interface_scale = SCALES[index],
                            cx,
                        )
                    },
                )),
        )
        .child(
            row(theme, false)
                .child(row_text("Density", "", theme))
                .child(seg(
                    "density",
                    &["Comfortable", "Compact"],
                    Some(usize::from(current.compact_density)),
                    theme,
                    cx,
                    |this, index, cx| {
                        this.save_preference(
                            SAVE_ERROR,
                            move |prefs| prefs.compact_density = index == 1,
                            cx,
                        )
                    },
                )),
        )
        .child(
            row(theme, false)
                .child(row_text("Chat width", "", theme))
                .child(seg(
                    "chat-width",
                    &["Reading", "Wide"],
                    Some(usize::from(current.wide_chat)),
                    theme,
                    cx,
                    |this, index, cx| {
                        this.save_preference(
                            SAVE_ERROR,
                            move |prefs| prefs.wide_chat = index == 1,
                            cx,
                        )
                    },
                )),
        )
        .child(
            row(theme, true)
                .child(row_text("Reduce motion", "", theme))
                .child(seg(
                    "motion",
                    &["System", "On", "Off"],
                    motions.iter().position(|m| *m == current.reduced_motion),
                    theme,
                    cx,
                    move |this, index, cx| {
                        this.save_preference(
                            SAVE_ERROR,
                            move |prefs| prefs.reduced_motion = motions[index],
                            cx,
                        )
                    },
                )),
        );
    let typography = card(theme).child(
        row(theme, true)
            .child(row_text(
                "Code size",
                "Code, command output and diffs",
                theme,
            ))
            .child(select(
                "code-size",
                CONTROL_NARROW,
                &size_labels,
                sizes.iter().position(|s| *s == current.code_size),
                settings.menu == Some(Menu::CodeSize),
                false,
                theme,
                cx,
                |this, open, cx| this.toggle_menu(Menu::CodeSize, open, cx),
                move |this, index, cx| {
                    let size = sizes[index];
                    this.save_preference(SAVE_ERROR, move |prefs| prefs.code_size = size, cx)
                },
            )),
    );
    page()
        .child(group(
            "Color scheme",
            scheme_cards(current.theme, theme, cx),
        ))
        .child(group("Themes", palette_cards(current, theme, cx)))
        .child(group("Interface", interface))
        .child(group("Typography", typography))
        .child(group("Colors", color_controls(current, theme, cx)))
        .child(group("Chat background", background::render(theme, cx)))
}

fn scheme_cards(selected: ThemeChoice, theme: Theme, cx: &mut Context<Settings>) -> Div {
    let mut cards = div().flex().flex_row().gap(px(12.));
    for (choice, label) in [
        (ThemeChoice::System, "System"),
        (ThemeChoice::Light, "Light"),
        (ThemeChoice::Dark, "Dark"),
    ] {
        let selected = choice == selected;
        let mut preview = div()
            .relative()
            .h(px(96.))
            .flex_none()
            .flex()
            .rounded(px(7.))
            .overflow_hidden()
            .child(preview_plane(
                choice == ThemeChoice::Dark,
                theme.accent,
                None,
            ));
        if choice == ThemeChoice::System {
            // Overlay the right half of one full-size dark preview, as the web clips it.
            preview = preview.child(
                div()
                    .absolute()
                    .top_0()
                    .right_0()
                    .w(gpui::relative(0.5))
                    .h_full()
                    .overflow_hidden()
                    .child(
                        div()
                            .absolute()
                            .right_0()
                            .w(gpui::relative(2.))
                            .h_full()
                            .child(preview_plane(true, theme.accent, None)),
                    ),
            );
        }
        cards = cards.child(
            div()
                .id(("color-scheme", choice as usize))
                .relative()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(8.))
                .rounded(px(10.))
                .border_1()
                .border_color(if selected { theme.accent } else { theme.line })
                .bg(theme.panel)
                .cursor_pointer()
                .hover(move |s| s.bg(theme.hover))
                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                    this.save_preference(SAVE_ERROR, move |prefs| prefs.theme = choice, cx);
                }))
                .child(preview)
                .child(
                    div()
                        .text_size(px(TEXT_SMALL))
                        .line_height(px(16.))
                        .text_color(if selected { theme.text } else { theme.muted })
                        .child(label),
                )
                .when(selected, |card| card.child(picked(8., 8., theme))),
        );
    }
    cards
}

/// The accent check on a picked card's corner.
fn picked(bottom: f32, right: f32, theme: Theme) -> Div {
    div()
        .absolute()
        .bottom(px(bottom))
        .right(px(right))
        .size(px(18.))
        .rounded_full()
        .bg(theme.accent)
        .flex()
        .items_center()
        .justify_center()
        .child(crate::icons::icon(
            crate::icons::KIT_CHECK,
            px(12.),
            gpui::white(),
        ))
}

/// A small window in light or dark. A theme's window takes a faint wash of its colour.
fn preview_plane(dark: bool, accent: Hsla, tint: Option<u32>) -> Div {
    let base: [u32; 4] = if dark {
        [0x17181b, 0x101114, 0x2c2e33, 0x3a3d44]
    } else {
        [0xffffff, 0xe9ecf1, 0xd3d7de, 0xc6cbd3]
    };
    let [background, side, line, bar]: [Hsla; 4] = base.map(|color| {
        let color = match tint {
            Some(tint) => mix(color, tint, if dark { 0.1 } else { 0.06 }),
            None => color,
        };
        rgb(color).into()
    });
    div()
        .flex_1()
        .min_w_0()
        .h_full()
        .flex()
        .bg(background)
        .child(
            div()
                .w(gpui::relative(0.26))
                .h_full()
                .flex()
                .flex_col()
                .gap(px(5.))
                .px(px(6.))
                .py(px(8.))
                .bg(side)
                .child(preview_bar(1., bar))
                .child(preview_bar(1., bar))
                .child(preview_bar(1., bar)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_col()
                .justify_between()
                .pt(px(10.))
                .px(px(8.))
                .pb(px(8.))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.))
                        .child(div().flex().justify_end().child(preview_bar(0.34, accent)))
                        .child(preview_bar(0.7, bar))
                        .child(preview_bar(0.45, bar)),
                )
                .child(
                    div()
                        .h(px(18.))
                        .flex_none()
                        .px(px(5.))
                        .flex()
                        .items_center()
                        .justify_between()
                        .rounded(px(5.))
                        .border_1()
                        .border_color(line)
                        .child(preview_bar(0.4, bar))
                        .child(div().size(px(8.)).rounded_full().bg(accent)),
                ),
        )
}

fn preview_bar(width: f32, color: Hsla) -> Div {
    div()
        .h(px(5.))
        .w(gpui::relative(width))
        .rounded_full()
        .bg(color)
}

/// Each theme is its window in light and dark: the card uses it for both, each half for that
/// mode only, as the mock's.
fn palette_cards(current: Prefs, theme: Theme, cx: &mut Context<Settings>) -> Div {
    let mut grid = div().flex().flex_col().gap(px(12.));
    for palettes in Palette::ALL.chunks(3) {
        let mut line = div().flex().gap(px(12.));
        for &palette in palettes {
            let light_on = current.theme_light == palette;
            let dark_on = current.theme_dark == palette;
            let (both, any) = (light_on && dark_on, light_on || dark_on);
            let tint = (palette != Palette::Kanto).then(|| palette.accent(false));
            let mut look = div().h(px(72.)).flex().rounded(px(7.)).overflow_hidden();
            for dark in [false, true] {
                let on = if dark { dark_on } else { light_on };
                let accent: Hsla = rgb(palette.accent(dark)).into();
                look = look.child(
                    div()
                        .id(("palette-half", palette as usize * 2 + usize::from(dark)))
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            cx.stop_propagation();
                            this.save_preference(
                                SAVE_ERROR,
                                move |prefs| {
                                    if dark {
                                        prefs.theme_dark = palette;
                                    } else {
                                        prefs.theme_light = palette;
                                    }
                                },
                                cx,
                            );
                        }))
                        .child(preview_plane(
                            dark,
                            accent,
                            tint.map(|_| palette.accent(dark)),
                        ))
                        .when(on && !both, |half| {
                            half.child(
                                div()
                                    .absolute()
                                    .top(px(5.))
                                    .left(px(5.))
                                    .size(px(18.))
                                    .rounded_full()
                                    .bg(accent)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(crate::icons::icon(
                                        if dark {
                                            crate::icons::KIT_MOON
                                        } else {
                                            crate::icons::KIT_SUN
                                        },
                                        px(11.),
                                        gpui::white(),
                                    )),
                            )
                        }),
                );
            }
            let mut name = div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(TEXT_SMALL))
                .line_height(px(18.))
                .font_weight(FontWeight::MEDIUM)
                .child(palette.name());
            if any && !both {
                name = name.child(
                    div()
                        .text_color(theme.muted)
                        .font_weight(FontWeight::NORMAL)
                        .child(if light_on { "Light mode" } else { "Dark mode" }),
                );
            }
            line = line.child(
                div()
                    .id(("palette", palette as usize))
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .py(px(10.))
                    .px(px(12.))
                    .border_1()
                    .border_color(if any { theme.accent } else { theme.line })
                    .rounded(px(12.))
                    .bg(theme.panel)
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.save_preference(
                            SAVE_ERROR,
                            move |prefs| {
                                prefs.theme_light = palette;
                                prefs.theme_dark = palette;
                            },
                            cx,
                        )
                    }))
                    .child(look)
                    .child(name)
                    .when(any, |card| card.child(picked(10., 12., theme))),
            );
        }
        grid = grid.child(line);
    }
    grid
}

fn mix(a: u32, b: u32, amount: f32) -> u32 {
    let mut result = 0;
    for shift in [0, 8, 16] {
        let a = ((a >> shift) & 255) as f32;
        let b = ((b >> shift) & 255) as f32;
        result |= ((a + (b - a) * amount).round() as u32) << shift;
    }
    result
}

fn color_controls(current: Prefs, theme: Theme, cx: &mut Context<Settings>) -> Div {
    let diffs = [
        DiffColors::Default,
        DiffColors::Colorblind,
        DiffColors::HighContrast,
    ];
    card(theme).child(
        row(theme, true)
            .child(row_text("Diff colors", "", theme))
            .child(seg(
                "diff-colors",
                &["Default", "Colorblind", "High contrast"],
                diffs.iter().position(|d| *d == current.diff_colors),
                theme,
                cx,
                move |this, index, cx| {
                    this.save_preference(
                        SAVE_ERROR,
                        move |prefs| prefs.diff_colors = diffs[index],
                        cx,
                    )
                },
            )),
    )
}
