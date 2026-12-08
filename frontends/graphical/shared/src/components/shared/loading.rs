//! The one loading mark: the mock's turning ring in place of words like "Loading…" while content
//! is on its way. The words stay as its spoken label.
use dioxus::prelude::*;

pub(crate) const LOADING_STYLE: &str = include_str!("loading.css");

/// Content on its way: the ring centred in the space its words used to fill.
#[component]
pub(crate) fn Loading(label: String, #[props(default)] class: String) -> Element {
    let still = crate::features::appearance::motion_reduced().then_some("");
    rsx! {
        div { class: "k-loading {class}", role: "status", aria_label: "{label}",
            i { class: "k-spinner", "data-still": still, aria_hidden: "true" }
        }
    }
}

/// The ring alone where a value or one line's text goes.
#[component]
pub(crate) fn LoadingMark(label: String) -> Element {
    let still = crate::features::appearance::motion_reduced().then_some("");
    rsx! {
        span { class: "k-loading-inline", role: "status", aria_label: "{label}",
            i { class: "k-spinner", "data-still": still, aria_hidden: "true" }
        }
    }
}
