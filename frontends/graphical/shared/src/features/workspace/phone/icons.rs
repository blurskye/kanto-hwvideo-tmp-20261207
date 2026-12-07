//! The phone tools frame's outline icons (Lucide, as the design mock draws
//! them). The stylesheet sizes them and sets their stroke.
use crate::components::shared::icons::OUTLINE_ICON_STYLE;
use dioxus::prelude::*;

#[component]
pub(in crate::features::workspace) fn PhoneIcon(name: &'static str) -> Element {
    let shape = match name {
        "keyboard" => rsx! {
            rect { x: "2", y: "6", width: "20", height: "12", rx: "2" }
            path { d: "M6 10h.01M10 10h.01M14 10h.01M18 10h.01M8 14h8" }
        },
        "hand" => rsx! {
            path { d: "M18 11V7a2 2 0 0 0-4 0M14 10V5a2 2 0 0 0-4 0v5M10 9V7a2 2 0 0 0-4 0v9l-1-1a2 2 0 0 0-3 3l4 4h10a6 6 0 0 0 6-6v-5a2 2 0 0 0-4 0v2" }
        },
        "globe" => rsx! {
            circle { cx: "12", cy: "12", r: "10" }
            path { d: "M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20" }
            path { d: "M2 12h20" }
        },
        "terminal" => rsx! {
            path { d: "m4 17 6-6-6-6" }
            path { d: "M12 19h8" }
        },
        "desktop" => rsx! {
            rect { x: "2", y: "3", width: "20", height: "14", rx: "2" }
            path { d: "M8 21h8" }
            path { d: "M12 17v4" }
        },
        "code" => rsx! {
            path { d: "m16 18 6-6-6-6" }
            path { d: "m8 6-6 6 6 6" }
        },
        "users" => rsx! {
            path { d: "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2" }
            circle { cx: "9", cy: "7", r: "4" }
            path { d: "M22 21v-2a4 4 0 0 0-3-3.87" }
            path { d: "M16 3.13a4 4 0 0 1 0 7.75" }
        },
        "plus" => rsx! {
            path { d: "M5 12h14" }
            path { d: "M12 5v14" }
        },
        "chat" => rsx! {
            path { d: "M21 15a2 2 0 0 1-2 2H7l-4 4V5a2 2 0 0 1 2-2h14a2 2 0 0 1 2 2z" }
        },
        "folder" => rsx! {
            path { d: "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z" }
        },
        "activity" => rsx! {
            path { d: "M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2" }
        },
        "back" => rsx! {
            path { d: "m12 19-7-7 7-7" }
            path { d: "M19 12H5" }
        },
        "forward" => rsx! {
            path { d: "M5 12h14" }
            path { d: "m12 5 7 7-7 7" }
        },
        "more" => rsx! {
            circle { cx: "12", cy: "12", r: "1" }
            circle { cx: "19", cy: "12", r: "1" }
            circle { cx: "5", cy: "12", r: "1" }
        },
        "x" => rsx! {
            path { d: "M18 6 6 18" }
            path { d: "m6 6 12 12" }
        },
        "search" => rsx! {
            path { d: "m21 21-4.34-4.34" }
            circle { cx: "11", cy: "11", r: "8" }
        },
        "reload" => rsx! {
            path { d: "M21 12a9 9 0 1 1-9-9c2.52 0 4.93 1 6.74 2.74L21 8" }
            path { d: "M21 3v5h-5" }
        },
        "copy" => rsx! {
            rect { width: "14", height: "14", x: "8", y: "8", rx: "2", ry: "2" }
            path { d: "M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2" }
        },
        "external" => rsx! {
            path { d: "M15 3h6v6" }
            path { d: "M10 14 21 3" }
            path { d: "M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" }
        },
        "shield-alert" => rsx! {
            path { d: "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" }
            path { d: "M12 8v4" }
            path { d: "M12 16h.01" }
        },
        "check" => rsx! {
            path { d: "M20 6 9 17l-5-5" }
        },
        "loader" => rsx! {
            path { d: "M21 12a9 9 0 1 1-6.219-8.56" }
        },
        "square" => rsx! {
            rect { width: "18", height: "18", x: "3", y: "3", rx: "2" }
        },
        _ => rsx! {
            rect { width: "18", height: "18", x: "3", y: "3", rx: "2" }
            path { d: "M3 9h18" }
        },
    };
    rsx! {
        svg { class: "phone-icon", "data-icon": name, style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", "aria-hidden": "true", {shape} }
    }
}
