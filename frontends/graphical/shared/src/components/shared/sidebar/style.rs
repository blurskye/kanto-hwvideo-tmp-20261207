//! Small source stylesheet; no Tailwind/CSS compilation required to include it.
use dioxus::prelude::*;

#[component]
pub(crate) fn ShellParityStyle() -> Element {
    rsx! { document::Stylesheet { href: asset!("/assets/shell-parity.css") } }
}
