//! Bundled interface fonts: Inter for text and JetBrains Mono for code, both
//! under the SIL Open Font License (licences beside the files in assets/fonts).
//!
//! The faces are declared from Rust so each `src` is the URL the bundler gives
//! the file. A path written into input.css would point at an unhashed file the
//! bundle never contains. The wide layout names both families (`--ui-font`,
//! `--mono-font`); the phone names Inter only (mobile/shell/phone.css), so it
//! never downloads the mono.
use dioxus::prelude::*;

const INTER: Asset = asset!("/assets/fonts/InterVariable.woff2");
const INTER_ITALIC: Asset = asset!("/assets/fonts/InterVariable-Italic.woff2");
const MONO: Asset = asset!("/assets/fonts/JetBrainsMono-Regular.woff2");
const MONO_MEDIUM: Asset = asset!("/assets/fonts/JetBrainsMono-Medium.woff2");
const MONO_ITALIC: Asset = asset!("/assets/fonts/JetBrainsMono-Italic.woff2");

/// The `@font-face` rules for every bundled face.
pub(crate) fn font_faces() -> String {
    [
        ("Inter Variable", INTER, "100 900", "normal"),
        ("Inter Variable", INTER_ITALIC, "100 900", "italic"),
        ("JetBrains Mono", MONO, "400", "normal"),
        ("JetBrains Mono", MONO_MEDIUM, "500 700", "normal"),
        ("JetBrains Mono", MONO_ITALIC, "400", "italic"),
    ]
    .into_iter()
    .map(|(family, file, weight, style)| {
        format!("@font-face{{font-family:\"{family}\";src:url(\"{file}\") format(\"woff2\");font-weight:{weight};font-style:{style};font-display:swap}}")
    })
    .collect()
}

/// A plain style node, like the appearance policy, so SSR and hydration agree.
#[component]
pub(crate) fn FontFaces() -> Element {
    rsx! { style { id: "kanto-fonts", dangerous_inner_html: font_faces() } }
}
