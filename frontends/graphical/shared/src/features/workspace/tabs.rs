//! Workspace tabs that do not own a chat session: Dashboard and Scheduled.

use crate::models::AppState;
use dioxus::prelude::*;

/// The dashboard has no session or editor ID. Its slot is retained with the
/// workspace across shell/layout changes, just like the other open tabs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DashboardTab {
    pub(crate) position: usize,
    focused: bool,
}

pub(crate) fn showing(state: &AppState) -> bool {
    !state.ui.desktop_scheduled
        && state
            .ui
            .dashboard_tab
            .as_ref()
            .is_some_and(|tab| tab.focused)
}

/// Scheduled is the tab in front (its tab exists while this is true).
pub(crate) fn showing_scheduled(state: &AppState) -> bool {
    state.ui.desktop_scheduled && state.ui.scheduled_tab.is_some()
}

/// Scheduled, as the mock's `showPage`: focus its tab if it is open, or open
/// one at the end of the strip.
pub(crate) fn show_scheduled(state: &mut AppState) {
    if crate::features::chat_sessions::state::blocker(state).is_some() {
        return;
    }
    if state.ui.scheduled_tab.is_none() {
        state.ui.scheduled_tab = Some(crate::features::chat_sessions::strip_len(state));
    }
    show_chat(state);
    state.ui.desktop_scheduled = true;
}

pub(crate) fn show_chat(state: &mut AppState) {
    if let Some(tab) = &mut state.ui.dashboard_tab {
        tab.focused = false;
    }
}

pub(crate) fn open_dashboard(mut app: Signal<AppState>) {
    if crate::features::chat_sessions::state::blocker(&app.peek()).is_some() {
        return;
    }
    app.with_mut(|state| {
        let position = crate::features::chat_sessions::strip_len(state);
        state
            .ui
            .dashboard_tab
            .get_or_insert(DashboardTab {
                position,
                focused: false,
            })
            .focused = true;
        state.ui.desktop_scheduled = false;
    });
}
