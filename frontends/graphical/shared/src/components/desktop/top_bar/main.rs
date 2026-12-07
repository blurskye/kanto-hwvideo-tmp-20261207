use crate::primitives::controls::{Button, Div, Header};
use dioxus::prelude::*;

use crate::models::AppState;

/// The window's one title row on the wide layout: the mark and "Kanto" with
/// the sidebar toggle at the end of the sidebar column, then the tabs and +.
/// Titles live in the tabs only. A Remote chip after the name says the app is
/// on another machine; on this machine there is no chip.
#[component]
pub(crate) fn TitleRow(mut app: Signal<AppState>) -> Element {
    let collapsed = app.read().ui.desktop_sidebar_collapsed;
    let label = if collapsed {
        "Show sidebar"
    } else {
        "Hide sidebar"
    };
    let shortcut = crate::features::shortcuts::hint(
        kanto_frontend_shared::commands::shortcuts::ShortcutAction::ToggleSidebar,
        label,
    );
    rsx! {
        style { dangerous_inner_html: include_str!("title_row.css") }
        Header { class: "desktop-title-row", "data-collapsed": collapsed.to_string(),
            Div { class: "desktop-title-brand",
                span { class: "desktop-title-mark", aria_hidden: "true",
                    crate::components::shared::icons::KantoMark {}
                }
                span { class: "desktop-title-label", "Kanto" }
                Div { class: "desktop-title-nav",
                    Button { class: "chrome-button", r#type: "button",
                        aria_label: label, title: shortcut, aria_expanded: (!collapsed).to_string(),
                        onclick: move |_| app.write().ui.desktop_sidebar_collapsed = !collapsed,
                        SidebarIcon {}
                    }
                }
            }
            crate::features::chat_sessions::ChatTabs { app }
        }
    }
}

/// The narrow native window's bar: toggle, the chat or editor name, the side
/// panel and a new chat. The wide layout uses [`TitleRow`] instead.
#[component]
pub(crate) fn TopBar(
    mut app: Signal<AppState>,
    #[props(default)] on_new_chat: Option<EventHandler<()>>,
    /// The project name of an Editor tab. It shows where the chat title usually is.
    #[props(default)]
    editor_title: Option<String>,
) -> Element {
    let collapsed = !app.read().ui.sidebar_open;
    let sidebar_shortcut = crate::features::shortcuts::hint(
        kanto_frontend_shared::commands::shortcuts::ShortcutAction::ToggleSidebar,
        if collapsed {
            "Show sidebar"
        } else {
            "Hide sidebar"
        },
    );

    rsx! {
        Header { class: "kanto-top-bar relative flex h-[52px] shrink-0 items-center gap-2 border-b border-kanto-border px-3",
            Button {
                class: "grid size-8 shrink-0 cursor-pointer place-items-center rounded-lg border-0 bg-transparent text-kanto-secondary outline-none hover:bg-kanto-hover hover:text-kanto-primary focus-visible:outline-2 focus-visible:outline-kanto-accent",
                r#type: "button",
                aria_label: if collapsed { "Show sidebar" } else { "Hide sidebar" },
                title: sidebar_shortcut,
                onclick: move |_| app.write().ui.sidebar_open = collapsed,
                svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, class: "size-4 fill-none stroke-current [stroke-width:1.8]", view_box: "0 0 24 24",
                    rect { x: "3", y: "4", width: "18", height: "16", rx: "2" }
                    path { d: "M9 4v16" }
                }
            }
            if let Some(title) = editor_title {
                span { class: "flex min-w-0 items-center gap-2 text-sm font-medium text-kanto-primary",
                    crate::components::shared::icons::MatchIcon { name: "folder" }
                    span { class: "truncate", "{title}" }
                }
            } else {
                crate::features::conversations::navigation::ChatHeading {app}
            }
            Div { class: "ml-auto flex shrink-0 items-center gap-1",
                crate::features::workspace::Toggle { app }
                if let Some(on_new_chat) = on_new_chat {
                    Button { class: "kanto-workspace-toggle", aria_label: "New chat", onclick: move |_| on_new_chat.call(()),
                        crate::components::shared::icons::IconNewChat {} }
                }
            }
        }
    }
}

/// Lucide `panel-left`, the sidebar icon.
#[component]
fn SidebarIcon() -> Element {
    rsx! {
        svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, width: "16", height: "16",
            view_box: "0 0 24 24", "aria-hidden": "true",
            rect { x: "3", y: "3", width: "18", height: "18", rx: "2" }
            path { d: "M9 3v18" }
        }
    }
}
