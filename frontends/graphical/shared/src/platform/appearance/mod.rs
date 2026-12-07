//! Platform appearance facts, never a second appearance policy.
use crate::features::appearance::SystemAppearance;
use dioxus::prelude::*;
pub(crate) mod boot;

#[cfg(target_arch = "wasm32")]
mod browser;

pub(crate) fn observe_system(system: Signal<SystemAppearance>) {
    #[cfg(target_arch = "wasm32")]
    browser::observe(system);
    let _ = system;
}
