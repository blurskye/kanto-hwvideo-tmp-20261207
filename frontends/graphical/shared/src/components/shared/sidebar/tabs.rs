//! The switchable sidebar views: a segmented tab control and the sliding track
//! both platform sidebars share. The track is one 300%-wide flex row; the tab
//! index translates it, so selecting a right-hand tab slides the content in from
//! the right and a left-hand tab from the left, automatically.
use crate::models::SidebarMode;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;

/// Fill for `SidebarTrack`: the same transition the tab indicator uses, so the
/// pill and the panels move as one gesture.
pub(crate) const TRACK_CLASS: &str = "sidebar-track flex h-full w-[300%] [transition:transform_160ms_cubic-bezier(0.22,1,0.36,1)] [will-change:transform]";

/// One panel of the track. Scrolls on its own so each view keeps its position.
pub(crate) const PANEL_CLASS: &str =
    "sidebar-panel flex h-full w-1/3 min-w-0 shrink-0 flex-col overflow-y-auto overflow-x-hidden [-webkit-overflow-scrolling:touch] [overscroll-behavior:contain]";

/// A panel the track has slid away from is inert: Tab cannot reach it, and
/// focus cannot scroll the track sideways to show it.
pub(crate) fn panel_inert(mode: SidebarMode, panel: SidebarMode) -> Option<&'static str> {
    (mode != panel).then_some("")
}

pub(crate) fn track_style(mode: SidebarMode) -> String {
    format!(
        "transform: translateX(-{:.4}%);",
        mode.index() as f64 * 100.0 / 3.0
    )
}

/// The switcher both sidebars share. The wide sidebar's tabs lead with an
/// icon (bot, folder, chat); the phone's are words only.
#[component]
pub(crate) fn SidebarTabs(
    mode: SidebarMode,
    on_select: EventHandler<SidebarMode>,
    #[props(default)] desktop: bool,
) -> Element {
    rsx! { WideTabs { mode, on_select, icons: desktop } }
}

/// The icon a wide tab leads with.
fn tab_icon(tab: SidebarMode) -> &'static str {
    match tab {
        SidebarMode::Bots => "bot",
        SidebarMode::Projects => "folder",
        SidebarMode::Chats => "chat",
    }
}

fn tab_index(index: usize, key: Key) -> Option<usize> {
    let last = SidebarMode::ALL.len() - 1;
    match key {
        Key::ArrowRight => Some((index + 1).min(last)),
        Key::ArrowLeft => Some(index.saturating_sub(1)),
        Key::Home => Some(0),
        Key::End => Some(last),
        _ => None,
    }
}

/// The switcher: a bordered track with a raised card that slides under the
/// open tab. Arrow keys, Home and End move between tabs.
#[component]
fn WideTabs(mode: SidebarMode, on_select: EventHandler<SidebarMode>, icons: bool) -> Element {
    rsx! {
        Div { class: "sidebar-segments", role: "tablist", aria_label: "Sidebar views",
            span { class: "sidebar-tab-indicator", aria_hidden: "true", style: "transform:translateX({mode.index() * 100}%)" }
            for (index, tab) in SidebarMode::ALL.into_iter().enumerate() {
                Button {
                    key: "{tab.label()}",
                    id: "sidebar-tab-{tab.label()}",
                    class: if tab == mode { "active" } else { "" },
                    r#type: "button",
                    role: "tab",
                    "data-view": tab.label(),
                    aria_controls: "sidebar-{tab.label()}",
                    aria_selected: (tab == mode).to_string(),
                    tabindex: if tab == mode { "0" } else { "-1" },
                    onclick: move |_| on_select.call(tab),
                    onkeydown: move |event: KeyboardEvent| {
                        if event.is_composing() || event.is_auto_repeating() {
                            return;
                        }
                        let Some(next) = tab_index(index, event.key()) else { return; };
                        event.prevent_default();
                        let tab = SidebarMode::ALL[next];
                        on_select.call(tab);
                        crate::primitives::focus::request(&format!("sidebar-tab-{}", tab.label()));
                    },
                    if icons {
                        crate::components::desktop::sidebar::icons::Icon { name: tab_icon(tab) }
                        span { class: "nav-label", "{tab.label()}" }
                    } else {
                        "{tab.label()}"
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[test]
fn tab_keys_stop_at_the_ends() {
    for (index, key, next) in [
        (0, Key::ArrowLeft, 0),
        (2, Key::ArrowRight, 2),
        (0, Key::ArrowRight, 1),
        (1, Key::ArrowRight, 2),
        (2, Key::ArrowLeft, 1),
        (1, Key::ArrowLeft, 0),
        (1, Key::Home, 0),
        (2, Key::Home, 0),
        (0, Key::End, 2),
        (1, Key::End, 2),
    ] {
        assert_eq!(tab_index(index, key), Some(next));
    }
    assert_eq!(tab_index(1, Key::ArrowDown), None);
}

/// The sliding viewport around three [`SidebarTabs`] panels.
#[component]
pub(crate) fn SidebarTrack(mode: SidebarMode, children: Element) -> Element {
    rsx! {
        Div { class: "sidebar-track-viewport relative min-h-0 flex-1 overflow-hidden",
            Div { class: TRACK_CLASS, style: track_style(mode),
                {children}
            }
        }
    }
}
