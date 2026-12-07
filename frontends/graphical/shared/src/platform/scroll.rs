//! Renderer measurements and lifecycle; transcript follow policy lives in its feature.
#[cfg(target_arch = "wasm32")]
use dioxus::prelude::*;

#[derive(Clone, Debug)]
pub(crate) struct ScrollSnapshot {
    pub top: f64,
    pub maximum: f64,
    pub width: f64,
    pub height: f64,
    pub anchors: Vec<(String, f64, f64)>,
}

#[derive(Clone, Copy)]
// `top`/`smooth` are read wherever a renderer applies them.
#[allow(dead_code)]
pub(crate) struct ScrollTarget {
    pub top: f64,
    pub smooth: bool,
    /// Written for every decision; renderers derive follow state from `top`.
    pub following: bool,
}

pub(crate) fn observe(
    id: String,
    decide: impl FnMut(ScrollSnapshot, bool) -> ScrollTarget + 'static,
) {
    #[cfg(target_arch = "wasm32")]
    browser::observe(id, decide);
    // SSR has no scrollable document; hydration installs the browser observer.
    #[cfg(not(target_arch = "wasm32"))]
    let _ = (id, decide);
}

#[cfg(target_arch = "wasm32")]
mod browser;
