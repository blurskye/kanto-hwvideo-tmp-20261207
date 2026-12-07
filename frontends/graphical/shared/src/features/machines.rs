//! A web app belongs to its serving daemon: one machine, nothing to switch.
use crate::primitives::controls::Div;
use dioxus::prelude::*;

pub(crate) fn switch_blocked(state: &crate::models::AppState) -> bool {
    switch_blocker(state).is_some()
}

/// Why switching account or machine must wait, in a few words.
pub(crate) fn switch_blocker(state: &crate::models::AppState) -> Option<&'static str> {
    if crate::features::chat_sessions::state::blocks_owner_retirement(state)
        || state.chat.conversation_pending
        || state.chat.goal_pending.is_some()
    {
        Some("Send or clear your chat drafts first.")
    } else if state.projects.pending.is_some() {
        Some("A project change is still saving.")
    } else if crate::features::attachments::blocks_retirement(state) {
        Some("Finish or remove attachment uploads first.")
    } else if crate::features::configuration::operations::blocks_retirement(state)
        || state.configuration_pending
        || state.configuration_edit.composing
        || crate::features::configuration::draft_changed(state)
    {
        Some("Save or discard your settings changes first.")
    } else {
        None
    }
}

#[component]
pub(crate) fn MachinesPanel(
    #[props(default)] compact: bool,
    /// The wide layout's machine popup: one row per machine, then its actions.
    #[props(default)]
    menu: bool,
    /// Wide settings header: one segment per machine, shown when there are two or more.
    #[props(default)]
    header: bool,
    #[props(default)] on_close: EventHandler<()>,
) -> Element {
    rsx! { ServingMachine { compact, menu, header, on_close } }
}

/// No connection roster or browser-stored credentials: the origin is the daemon.
#[component]
fn ServingMachine(
    #[props(default)] compact: bool,
    #[props(default)] menu: bool,
    #[props(default)] header: bool,
    #[props(default)] on_close: EventHandler<()>,
) -> Element {
    if header {
        // A browser reaches only the machine serving it: nothing to switch.
        return rsx! {};
    }
    let app = try_consume_context::<Signal<crate::models::AppState>>();
    let name = app
        .and_then(|app| {
            app.read()
                .configuration
                .as_ref()
                .and_then(|c| c.machine_name.clone())
        })
        .unwrap_or_else(|| "This machine".into());
    let mut origin = use_signal(String::new);
    // Keep SSR and the initial hydration tree identical.
    use_effect(move || {
        #[cfg(target_arch = "wasm32")]
        origin.set(
            web_sys::window()
                .and_then(|w| w.location().origin().ok())
                .unwrap_or_default(),
        );
        #[cfg(not(target_arch = "wasm32"))]
        let _ = &mut origin;
    });
    if menu {
        // The daemon serving this page is the only machine a browser can use.
        return rsx! {
            crate::primitives::controls::Button { r#type: "button", role: "menuitemradio", aria_checked: "true", onclick: move |_| on_close.call(()),
                MenuIcon { d: LAPTOP }
                span { class: "menu-label", span { "{name}" } }
                MenuIcon { d: CHECK }
            }
            Div { class: "popup-separator", role: "separator" }
            UsageRow { on_close }
        };
    }
    if compact {
        return rsx! {
            Div { class: "phone-machine-summary",
                span { class: "settings-row-icon", crate::features::settings_controls::SettingsMenuIcon { name: "server" } }
                span { class: "settings-row-copy", strong { "{name}" } small { "Local runtime" } }
                span { class: "settings-machine-current", "In use" }
            }
        };
    }
    rsx! {
        Div { class: "machine-list",
            h2 { class: "text-xs font-medium text-kanto-muted", "Connected machines" }
            Div { class: "machine-choice rounded-xl border border-kanto-border bg-kanto-panel px-3",
                span { strong { "{name}" } small { "Kanto is running on this computer" } }
                crate::components::shared::icons::LineIcon { size: 16, path { d: "M20 6 9 17l-5-5" } }
            }
            if !origin().is_empty() { details { summary { "Address" } p { class: "machine-hint", "{origin}" } } }
        }
    }
}

/// Lucide laptop, monitor, check, plus and chart-no-axes-column.
const LAPTOP: &str = "M18 5a2 2 0 0 1 2 2v8.526a2 2 0 0 0 .212.897l1.068 2.127a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45l1.068-2.127A2 2 0 0 0 4 15.526V7a2 2 0 0 1 2-2zM20.054 15.987H3.946";
const CHECK: &str = "M20 6 9 17l-5-5";
const USAGE: &str = "M18 20V10M12 20V4M6 20v-6";

#[component]
fn MenuIcon(d: &'static str) -> Element {
    rsx! {
        svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, width: "14", height: "14",
            view_box: "0 0 24 24", "aria-hidden": "true", path { d } }
    }
}

/// The popup's last row: usage and quota live in Settings.
#[component]
fn UsageRow(on_close: EventHandler<()>) -> Element {
    let router = use_hook(|| try_consume_context::<dioxus_router::RouterContext>());
    let navigator = router.map(|_| use_navigator());
    rsx! {
        crate::primitives::controls::Button { r#type: "button", role: "menuitem", disabled: navigator.is_none(),
            onclick: move |_| {
                if let Some(navigator) = navigator {
                    navigator.push(crate::routes::AppRoute::SettingsSection { section: "quota-usage".into() });
                    on_close.call(());
                }
            },
            MenuIcon { d: USAGE } "Usage & quota"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn switching_rechecks_draft_upload_ime_and_selection_work() {
        let mut state = crate::models::AppState::default();
        assert!(!switch_blocked(&state));
        state.chat.input = " ".into();
        assert!(switch_blocked(&state), "whitespace is still an unsent edit");
        state.chat.input.clear();
        state.chat.attachment_uploads = 1;
        assert!(switch_blocked(&state));
        state.chat.attachment_uploads = 0;
        state.chat.draft_activity.composing = true;
        assert!(switch_blocked(&state));
        state.chat.draft_activity.composing = false;
        state.chat.conversation_pending = true;
        assert!(switch_blocked(&state));
        state.chat.conversation_pending = false;
        assert!(!switch_blocked(&state));
    }
    #[test]
    fn a_fresh_session_with_no_saved_default_can_log_out() {
        let mut state = crate::models::AppState::default();
        state.configuration = Some(kanto_contracts::configuration::Configuration {
            revision: 1,
            preferences: state.preferences.clone(),
            ..Default::default()
        });
        // Startup derives the new-chat model even when none is saved.
        state.remember_empty_runtime();
        assert!(state.empty_runtime.is_some());
        assert_eq!(switch_blocker(&state), None);
        state.machine_name = "Edited".into();
        assert_eq!(
            switch_blocker(&state),
            Some("Save or discard your settings changes first.")
        );
    }

    #[test]
    fn phone_machine_summary_has_compact_metadata_without_native_pairing_controls() {
        let mut dom = VirtualDom::new(|| rsx! { ServingMachine { compact: true } });
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("settings-row-icon") && html.contains("Local runtime"));
        assert!(html.contains("In use"));
        assert!(!html.contains("Address") && !html.contains("<button"));
    }

    #[test]
    fn web_machine_is_bound_to_daemon_not_a_native_pairing_roster() {
        let mut dom = VirtualDom::new(|| rsx! { ServingMachine {} });
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Kanto is running on this computer"));
        assert!(!html.contains("<button"));
        assert!(!html.contains("<input"));
    }
}
