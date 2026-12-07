use dioxus::prelude::*;
use kanto_contracts::tools::ToolPresentationKind;

// Inline SVG paint stays on the SVG itself so the outline survives independent
// paint paths; document-level CSS alone is not relied on. The wide layout
// draws them lighter through `--icon-stroke`.
pub(crate) const OUTLINE_ICON_STYLE: &str =
    "fill:none;stroke:currentColor;stroke-width:var(--icon-stroke,2);stroke-linecap:round;stroke-linejoin:round";

#[component]
pub(crate) fn KantoMark() -> Element {
    rsx! {
        svg { view_box: "0 0 100 100",
            g { fill: "currentColor", stroke: "none",
                path { d: "M16 14C16 10 20 8 24 11L43 23V77L24 89C20 92 16 90 16 86Z" }
                path { d: "M46 45 80 15C85 11 89 14 89 19V38C89 42 87 44 84 46L61 59Z" }
                path { d: "M47 56 82 84C87 88 88 92 85 96C82 99 78 97 75 95L45 68C41 64 42 60 47 56Z" }
            }
        }
    }
}

#[component]
pub(crate) fn MatchIcon(name: String) -> Element {
    if is_custom_icon(&name) {
        return rsx! {
            img {
                class: "size-5 custom-agent-icon",
                src: name,
                alt: "",
            }
        };
    }

    match name.as_str() {
        "pencil" => rsx! {
            svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
                path { d: "m16 3 5 5M3 21l5-1L21 7a2.1 2.1 0 0 0-5-5L3 15l-1 6Z" }
            }
        },
        "calendar-days" => rsx! {
            svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
                rect { x: "3", y: "5", width: "18", height: "16", rx: "2" }
                path { d: "M16 3v4M8 3v4M3 11h18" }
            }
        },
        "message-square" => rsx! {
            svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
                path { d: "M21 15a2 2 0 0 1-2 2H7l-5 4V5a2 2 0 0 1 2-2h15a2 2 0 0 1 2 2Z" }
            }
        },
        "new" => rsx! { IconNewChat {} },
        "search" => rsx! { IconSearch {} },
        "folder" => rsx! { IconFolder {} },
        "task" => rsx! { IconTask {} },
        "scheduled" | "calendar" => rsx! { IconScheduled {} },
        "dashboard" => rsx! {
            svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
                path { d: "M3 3h7v7H3zM14 3h7v7h-7zM3 14h7v7H3zM14 14h7v7h-7z" }
            }
        },
        "monitor" => rsx! {
            svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
                rect { x: "3", y: "3", width: "18", height: "14", rx: "2" }
                path { d: "M8 21h8M12 17v4" }
            }
        },
        "security" => rsx! {
            svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
                path { d: "m12 3 8 4v5c0 5-8 9-8 9s-8-4-8-9V7l8-4Z" }
                path { d: "M12 8v5m0 3h.01" }
            }
        },
        "workflow" => rsx! { IconWorkflow {} },
        "agent" => rsx! { IconAgent {} },
        "laptop" => rsx! {
            svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
                path { d: "M18 5a2 2 0 0 1 2 2v8.526a2 2 0 0 0 .212.897l1.068 2.127a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45l1.068-2.127A2 2 0 0 0 4 15.526V7a2 2 0 0 1 2-2z" }
                path { d: "M20.054 15.987H3.946" }
            }
        },
        "settings" => rsx! { IconSettings {} },
        "chat" => rsx! { IconChat {} },
        "code" => rsx! { IconCode {} },
        "alert" => rsx! { IconAlert {} },
        "file" => rsx! { IconFile {} },
        _ => rsx! { IconPanel {} },
    }
}

/// Angle brackets: an editor tab.
#[component]
fn IconCode() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M16 18l6-6-6-6" }
            path { d: "M8 6l-6 6 6 6" }
        }
    }
}

/// A sheet of paper: a file in the Explorer.
#[component]
fn IconFile() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" }
            path { d: "M14 2v6h6" }
        }
    }
}

/// A warning triangle: the problems view.
#[component]
fn IconAlert() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M10.29 3.86L1.82 18a2 2 0 0 0 1.71 3h16.94a2 2 0 0 0 1.71-3L13.71 3.86a2 2 0 0 0-3.42 0z" }
            line { x1: "12", y1: "9", x2: "12", y2: "13" }
            line { x1: "12", y1: "17", x2: "12.01", y2: "17" }
        }
    }
}

pub(crate) fn is_custom_icon(icon: &str) -> bool {
    kanto_contracts::avatars::raster(icon)
}

#[component]
pub(crate) fn IconSpeaker(muted: bool) -> Element {
    rsx! {
        svg { width: "14", height: "14", style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", "aria-hidden": "true",
            path { d: "m11 5-6 4H2v6h3l6 4Z" }
            if muted {
                path { d: "m17 9 5 6m0-6-5 6" }
            } else {
                path { d: "M15 8a5 5 0 0 1 0 8m3-11a9 9 0 0 1 0 14" }
            }
        }
    }
}

#[component]
pub(crate) fn IconPanel() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-6",
            rect { x: "3", y: "3", width: "18", height: "18", rx: "2", ry: "2" }
            line { x1: "9", y1: "3", x2: "9", y2: "21" }
        }
    }
}

#[component]
pub(crate) fn IconMenu() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-6",
            path { d: "M5 7h14" }
            path { d: "M5 12h14" }
            path { d: "M5 17h14" }
        }
    }
}

#[component]
pub(crate) fn IconNewChat() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M11 4H4a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h14a2 2 0 0 0 2-2v-7" }
            path { d: "M18.5 2.5a2.121 2.121 0 0 1 3 3L12 15l-4 1 1-4 9.5-9.5z" }
        }
    }
}

#[component]
fn IconSearch() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            circle { cx: "11", cy: "11", r: "8" }
            line { x1: "21", y1: "21", x2: "16.65", y2: "16.65" }
        }
    }
}

#[component]
fn IconFolder() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z" }
        }
    }
}

#[component]
fn IconTask() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M9 11l3 3L22 4" }
            path { d: "M21 12v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11" }
        }
    }
}

#[component]
fn IconScheduled() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            circle { cx: "12", cy: "12", r: "9" }
            path { d: "M12 7v5l3 2" }
        }
    }
}

#[component]
fn IconWorkflow() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            circle { cx: "6", cy: "6", r: "3" }
            circle { cx: "18", cy: "6", r: "3" }
            circle { cx: "12", cy: "18", r: "3" }
            path { d: "M8.7 7.5l2.1 7" }
            path { d: "M15.3 7.5l-2.1 7" }
        }
    }
}

#[component]
fn IconAgent() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M12 20v2M12 2v2M17 20v2M17 2v2M2 12h2M2 17h2M2 7h2M20 12h2M20 17h2M20 7h2M7 20v2M7 2v2" }
            rect { x: "4", y: "4", width: "16", height: "16", rx: "2" }
            rect { x: "8", y: "8", width: "8", height: "8", rx: "1" }
        }
    }
}

#[component]
pub(crate) fn IconLogOut() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-4", "aria-hidden": "true",
            path { d: "M9 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h4M16 17l5-5-5-5M21 12H9" }
        }
    }
}

#[component]
pub(crate) fn IconChevronDown() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-4 subtle-icon",
            polyline { points: "6 9 12 15 18 9" }
        }
    }
}

#[component]
pub(crate) fn IconPlus() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M12 5V19M5 12H19" }
        }
    }
}

/// A shield: run access.
#[component]
pub(crate) fn IconShield() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-4",
            path { d: "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z" }
        }
    }
}

#[component]
pub(crate) fn IconMic() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M9 5a3 3 0 0 1 3-3h0a3 3 0 0 1 3 3v5a3 3 0 0 1-3 3h0a3 3 0 0 1-3-3z" }
            path { d: "M5 10a7 7 0 0 0 14 0M8 21h8m-4-4v4" }
        }
    }
}

#[component]
pub(crate) fn IconSend() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M12 4L12 20M12 4L6 10M12 4L18 10" }
        }
    }
}

/// A speech bubble: the chats tab.
#[component]
fn IconChat() -> Element {
    rsx! {
        svg {
            class: "size-[18px]",
            view_box: "0 0 24 24",
            fill: "none",
            stroke: "currentColor",
            stroke_width: "1.7",
            stroke_linecap: "round",
            stroke_linejoin: "round",
            path { d: "M20 12a7.5 7.5 0 0 1-10.9 6.7L5 20l1.3-4.1A7.5 7.5 0 1 1 20 12Z" }
        }
    }
}

pub(crate) fn IconSettings() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            circle { cx: "12", cy: "12", r: "3" }
            // Feather settings: keep the full arc pairs and centred 1..23 bounds.
            // Source: feathericons/feather/icons/settings.svg (licenses/feather.txt).
            path { d: "M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-2 2 2 2 0 0 1-2-2v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1-2-2 2 2 0 0 1 2-2h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 2-2 2 2 0 0 1 2 2v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 2 2 2 2 0 0 1-2 2h-.09a1.65 1.65 0 0 0-1.51 1z" }
        }
    }
}

/// A Lucide-style line icon of `size` px; the paths are its children.
#[component]
pub(crate) fn LineIcon(
    size: u32,
    #[props(default = 1.65)] stroke: f64,
    children: Element,
) -> Element {
    rsx! {
        svg { width: "{size}", height: "{size}", view_box: "0 0 24 24", fill: "none", stroke: "currentColor",
            stroke_width: "{stroke}", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true",
            {children}
        }
    }
}

#[component]
pub(crate) fn IconClose() -> Element {
    rsx! {
        svg { style: OUTLINE_ICON_STYLE, view_box: "0 0 24 24", class: "size-5",
            path { d: "M18 6L6 18" }
            path { d: "M6 6l12 12" }
        }
    }
}

#[component]
pub(crate) fn ToolIcon(kind: ToolPresentationKind) -> Element {
    let path = match kind {
        ToolPresentationKind::Read => "M14 2H6a2 2 0 0 0-2 2v16h16V8z M14 2v6h6 M8 12h8 M8 16h5",
        ToolPresentationKind::List => "M3 6h18 M3 12h18 M3 18h18",
        ToolPresentationKind::Edit => "m16 3 5 5-12 12H4v-5z M13 6l5 5",
        ToolPresentationKind::Write => "M14 2H6a2 2 0 0 0-2 2v16h16V8z M14 2v6h6 M8 14h8 M12 10v8",
        ToolPresentationKind::Command => "m4 5 6 7-6 7 M13 19h7",
        ToolPresentationKind::Search => "M21 21l-5-5 M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0",
        ToolPresentationKind::Fetch => {
            "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0 M3 12h18 M12 3c5 5 5 13 0 18-5-5-5-13 0-18"
        }
        ToolPresentationKind::Delegate => "M4 20V4h7 M4 13h12 M13 10l3 3-3 3 M8 1l3 3-3 3",
        ToolPresentationKind::Memory => "M8 3h8v4h4v10h-4v4H8v-4H4V7h4z M9 9h6v6H9z",
        ToolPresentationKind::Todo => "m3 6 2 2 4-4 M12 6h9 m-18 9 2 2 4-4 M12 15h9",
        ToolPresentationKind::Other => "m12 3 9 5v8l-9 5-9-5V8z M3 8l9 5 9-5 M12 13v8",
    };
    rsx! { svg { width: "18", height: "18", view_box: "0 0 24 24", style: OUTLINE_ICON_STYLE, "aria-hidden": "true", path { d: path } } }
}
