//! Settings parts for cards and detail pages: sections of rows in a card, the one
//! switch, segmented choices, the one form field, an action menu, the quiet
//! Saved tick, and a list item opened as its own page with a breadcrumb back to
//! its list (`Bots / Kanto`). Instant saves use `super::autosave`.
//!
//! The wide layout uses the full kit. Compact settings share the card and control styles.
use super::catalog::DesktopPage;
use super::navigation::Navigation;
use crate::primitives::controls::{Button, Div, Header, Input};
use dioxus::prelude::*;
use std::rc::Rc;

/// What the desktop shell shares with the pages it holds.
#[derive(Clone, Copy)]
pub(crate) struct DesktopSettingsState {
    pub(crate) navigation: Signal<Navigation>,
    /// The open detail page's title, for the header's breadcrumb.
    pub(crate) crumb: Signal<Option<(DesktopPage, String)>>,
    /// The row search last opened, so it can scroll into view and flash.
    pub(crate) target: Signal<Option<SearchTarget>>,
    /// A page opened from the detail page, as the crumb after it.
    pub(crate) sub: Signal<Option<SubCrumb>>,
    /// The active detail editor can delay navigation until its draft is resolved.
    pub(crate) detail_back: Signal<Option<(ScopeId, Callback<EventHandler<()>>)>>,
}

/// The last crumb (`Bots / Kanto / Research channel`); its parent's crumb closes it.
#[derive(Clone)]
pub(crate) struct SubCrumb {
    pub(crate) title: String,
    pub(crate) close: EventHandler<()>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct SearchTarget {
    pub(crate) page: DesktopPage,
    pub(crate) title: &'static str,
    pub(crate) nonce: u64,
}

/// The page a part is mounted on. Each retained desktop page provides it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) struct PageScope(pub(crate) DesktopPage);

/// A list item opened as its own page: `settings/<page>/<id>`.
#[derive(Clone, Copy)]
pub(crate) struct Detail {
    page: Option<DesktopPage>,
    state: Option<DesktopSettingsState>,
    navigator: dioxus::router::Navigator,
}
impl Detail {
    /// The id of the item open on this page, if any.
    pub(crate) fn item(&self) -> Option<String> {
        let (page, state) = (self.page?, self.state?);
        let navigation = state.navigation.read();
        (navigation.page == page)
            .then(|| navigation.item.clone())
            .flatten()
    }
    pub(crate) fn open(&self, id: impl Into<String>) {
        if let Some(page) = self.page {
            self.navigator
                .push(crate::routes::AppRoute::SettingsDetail {
                    section: page.slug().into(),
                    item: id.into(),
                });
        }
    }
    /// Back to the list.
    pub(crate) fn close(&self) {
        if let Some(page) = self.page {
            self.navigator
                .push(crate::routes::AppRoute::SettingsSection {
                    section: page.slug().into(),
                });
        }
    }
}

pub(crate) fn use_detail() -> Detail {
    Detail {
        page: try_consume_context::<PageScope>().map(|scope| scope.0),
        state: try_consume_context::<DesktopSettingsState>(),
        navigator: use_navigator(),
    }
}

/// Lucide glyphs the settings pages draw, as single paths.
pub(crate) fn icon_path(name: &str) -> Option<&'static str> {
    Some(match name {
        "settings" => "M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0",
        "shield" => "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z",
        "shield-check" => "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1zM9 12l2 2 4-4",
        "loader" => "M21 12a9 9 0 1 1-6.219-8.56",
        "help" => "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3M12 17h.01",
        "gauge" => "m12 14 4-4M3.34 19a10 10 0 1 1 17.32 0",
        "clock" => "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0M12 6v6l4 2",
        "volume" => "M11 4.702a.705.705 0 0 0-1.203-.498L6.413 7.587A1.4 1.4 0 0 1 5.416 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.416a1.4 1.4 0 0 1 .997.413l3.383 3.384A.705.705 0 0 0 11 19.298zM16 9a5 5 0 0 1 0 6M19.364 18.364a9 9 0 0 0 0-12.728",
        "sun" => "M8 12a4 4 0 1 0 8 0a4 4 0 1 0 -8 0M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41",
        "moon" => "M20.985 12.486a9 9 0 1 1-9.473-9.472c.405-.022.617.46.402.803a6 6 0 0 0 8.268 8.268c.344-.215.825-.004.803.401",
        "attach" => "m16 6-8.414 8.586a2 2 0 0 0 2.829 2.829l8.414-8.586a4 4 0 1 0-5.657-5.657l-8.379 8.551a6 6 0 1 0 8.485 8.485l8.379-8.551",
        "laptop" => "M18 5a2 2 0 0 1 2 2v8.526a2 2 0 0 0 .212.897l1.068 2.127a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45l1.068-2.127A2 2 0 0 0 4 15.526V7a2 2 0 0 1 2-2zM20.054 15.987H3.946",
        "chat" => "M22 17a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 21.286V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2z",
        "panel" => "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2zM9 3v18",
        "bell" => "M10.268 21a2 2 0 0 0 3.464 0M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326",
        "keyboard" => "M10 8h.01M12 12h.01M14 8h.01M16 12h.01M18 8h.01M6 8h.01M7 16h10M8 12h.01M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2z",
        "plug" => "M12 22v-5M15 8V2M17 8a1 1 0 0 1 1 1v4a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V9a1 1 0 0 1 1-1zM9 8V2",
        "layers" => "M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83zM2 12a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 12M2 17a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 17",
        "agent" => "M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM9 8h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H9a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1ZM12 20v2M12 2v2M17 20v2M17 2v2M2 12h2M2 17h2M2 7h2M20 12h2M20 17h2M20 7h2M7 20v2M7 2v2",
        "bot" => "M12 8V4H8M6 8h12a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-12a2 2 0 0 1 -2 -2v-8a2 2 0 0 1 2 -2zM2 14h2M20 14h2M15 13v2M9 13v2",
        "messages" => "M16 10a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 14.286V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2zM20 9a2 2 0 0 1 2 2v10.286a.71.71 0 0 1-1.212.502l-2.202-2.202A2 2 0 0 0 17.172 19H10a2 2 0 0 1-2-2v-1",
        "brain" => "M12 18V5M15 13a4.17 4.17 0 0 1-3-4 4.17 4.17 0 0 1-3 4M17.598 6.5A3 3 0 1 0 12 5a3 3 0 1 0-5.598 1.5M17.997 5.125a4 4 0 0 1 2.526 5.77M18 18a4 4 0 0 0 2-7.464M19.967 17.483A4 4 0 1 1 12 18a4 4 0 1 1-7.967-.517M6 18a4 4 0 0 1-2-7.464M6.003 5.125a4 4 0 0 0-2.526 5.77",
        "image" => "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2zM7 9a2 2 0 1 0 4 0a2 2 0 1 0 -4 0M21 15l-3.086-3.086a2 2 0 0 0-2.828 0L6 21",
        "chart" => "M12 16v5M16 14v7M20 10v11M22 3l-8.646 8.646a.5.5 0 0 1-.708 0L9.354 8.354a.5.5 0 0 0-.707 0L2 15M4 18v3M8 14v7",
        "wrench" => "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.106-3.105c.32-.322.863-.22.983.218a6 6 0 0 1-8.259 7.057l-7.91 7.91a1 1 0 0 1-2.999-3l7.91-7.91a6 6 0 0 1 7.057-8.259c.438.12.54.662.219.984z",
        "puzzle" => "M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z",
        "user" => "M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2M12 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8",
        "branch" => "M6 3v12M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6M6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6M18 9a9 9 0 0 1-9 9",
        "book" => "M12 7v14M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z",
        "bolt" => "M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z",
        "terminal" => "M12 19h8M4 17l6-6-6-6",
        "window" => "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2zM10 4v4M2 8h20M6 4v4",
        "activity" => "M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2",
        "monitor" => "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2zM8 21L16 21M12 17L12 21",
        "folder" => "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
        "folder-plus" => "M12 10v6M9 13h6M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z",
        "link" => "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71",
        "folder-open" => "m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2",
        "key" => "M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4zM16 7.5a0.5 0.5 0 1 0 1 0a0.5 0.5 0 1 0 -1 0",
        "network" => "M17 16h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1zM3 16h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1zM10 2h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1zM5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3M12 12V8",
        "database" => "M3 5a9 3 0 1 0 18 0a9 3 0 1 0 -18 0M3 5V19A9 3 0 0 0 21 19V5M3 12A9 3 0 0 0 21 12",
        "search" => "M21 21l-4.34-4.34M3 11a8 8 0 1 0 16 0a8 8 0 1 0 -16 0",
        "back" => "M12 19l-7-7 7-7M19 12H5",
        "right" => "M9 18l6-6-6-6",
        "chevron" => "M6 9l6 6 6-6",
        "plus" => "M5 12h14M12 5v14",
        "filter" => "M22 3H2l8 9.46V19l4 2v-8.54Z",
        "minus" => "M5 12h14",
        "down" => "M12 5v14M19 12l-7 7-7-7",
        "minimize" => "m14 10 7-7M20 10h-6V4M3 21l7-7M4 14h6v6",
        "tag" => "M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42zM7.5 7.5h.01",
        "x" => "M18 6 6 18M6 6l12 12",
        "download" => "M12 15V3M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5",
        "refresh" => "M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5",
        "repeat" => "m17 2 4 4-4 4M3 11v-1a4 4 0 0 1 4-4h14M7 22l-4-4 4-4M21 13v1a4 4 0 0 1-4 4H3",
        "check" => "M20 6 9 17l-5-5",
        "calendar" => "M8 2v4M16 2v4M5 4h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2zM3 10h18",
        "external" => "M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6",
        "users" => "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M16 3.128a4 4 0 0 1 0 7.744M22 21v-2a4 4 0 0 0-3-3.87M5 7a4 4 0 1 0 8 0a4 4 0 1 0 -8 0",
        "send" => "M14.536 21.686a.5.5 0 0 0 .937-.024l6.5-19a.496.496 0 0 0-.635-.635l-19 6.5a.5.5 0 0 0-.024.937l7.93 3.18a2 2 0 0 1 1.112 1.11zM21.854 2.147l-10.94 10.939",
        "eye" => "M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0",
        "eye-off" => "M10.733 5.076a10.744 10.744 0 0 1 11.205 6.575 1 1 0 0 1 0 .696 10.747 10.747 0 0 1-1.444 2.49M14.084 14.158a3 3 0 0 1-4.242-4.242M17.479 17.499a10.75 10.75 0 0 1-15.417-5.151 1 1 0 0 1 0-.696 10.75 10.75 0 0 1 4.446-5.143M2 2l20 20",
        "copy" => "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2zM4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2",
        "trash" => "M3 6h18M19 6v14c0 1-1 2-2 2H7c-1 0-2-1-2-2V6M8 6V4c0-1 1-2 2-2h4c1 0 2 1 2 2v2",
        "edit" => "M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497zM15 5l4 4",
        "globe" => "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20M2 12h20",
        "checks" => "M18 6 7 17l-5-5M22 10l-7.5 7.5L13 16",
        "error" => "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0M12 8v4M12 16h.01",
        "info" => "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0M12 16v-4M12 8h.01",
        "code" => "M16 18l6-6-6-6M8 6l-6 6 6 6",
        "play" => "M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z",
        "pause" => "M15 4h3a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1M6 4h3a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H6a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1",
        "grip" => "M8 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M8 5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M8 19a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M14 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M14 5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M14 19a1 1 0 1 0 2 0a1 1 0 1 0 -2 0",
        "more" => "M11 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M18 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M4 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0",
        "git" => "M6 3v12M15 6a3 3 0 1 0 6 0a3 3 0 1 0 -6 0M3 18a3 3 0 1 0 6 0a3 3 0 1 0 -6 0M18 9a9 9 0 0 1-9 9",
        "file" => "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7ZM14 2v4a2 2 0 0 0 2 2h4",
        "prompt" => "M15 12h-5M15 8h-5M19 17V5a2 2 0 0 0-2-2H4M8 21h12a2 2 0 0 0 2-2v-1a1 1 0 0 0-1-1H11a1 1 0 0 0-1 1v1a2 2 0 1 1-4 0V5a2 2 0 1 0-4 0v2a1 1 0 0 0 1 1h3",
        _ => return None,
    })
}

#[component]
pub(crate) fn SkIcon(name: String, #[props(default = 14)] size: u32) -> Element {
    let Some(d) = icon_path(&name) else {
        return rsx! {};
    };
    rsx! {
        svg { class: "lucide-icon", width: "{size}", height: "{size}", view_box: "0 0 24 24", fill: "none",
            stroke: "currentColor", stroke_width: "1.5", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true",
            path { d }
        }
    }
}

#[component]
pub(crate) fn SkPage(label: String, children: Element) -> Element {
    rsx! { section { class: "sk-page", aria_label: label, {children} } }
}

/// A titled group: a small label over its card. `count` follows the label
/// (Integrations 3); `note` sits on the right of it, `actions` after it.
#[component]
pub(crate) fn SkSection(
    title: String,
    #[props(default)] count: Option<usize>,
    #[props(default)] note: Option<String>,
    #[props(default)] actions: Option<Element>,
    children: Element,
) -> Element {
    let (flash, onmounted) = use_flash(title.clone());
    rsx! {
        section { aria_label: title.clone(),
            Div { class: if flash { "sk-section-head sk-flash" } else { "sk-section-head" }, onmounted,
                h2 { "{title}" if let Some(count) = count { span { class: "sk-count", "{count}" } } }
                if let Some(note) = note { span { class: "sk-note", "{note}" } }
                {actions}
            }
            {children}
        }
    }
}

/// A quiet placeholder for a settings card while its first read is pending.
#[component]
pub(crate) fn SettingsSkeleton() -> Element {
    rsx! { div { class: "sk-card sk-skeleton", role: "status", aria_label: "Loading",
        for row in 0..3 {
            div { class: "sk-row", key: "{row}", aria_hidden: "true",
                span { class: "sk-skeleton-label" }
                span { class: "sk-skeleton-control" }
            }
        }
    } }
}

#[component]
pub(crate) fn SkCard(children: Element) -> Element {
    rsx! { div { class: "sk-card", {children} } }
}

/// The one list row: an optional icon or face, a title and a muted line, an
/// end slot, and a chevron when it opens something (after any switch or
/// value). `value` makes it the value-picking row: the label on the left, the
/// value and the chevron on the right, the whole row opening its picker.
#[component]
pub(crate) fn SkRow(
    title: String,
    #[props(default)] meta: String,
    #[props(default)] icon: Option<String>,
    #[props(default)] leading: Option<Element>,
    #[props(default)] value: String,
    #[props(default)] disabled: bool,
    #[props(default)] onclick: Option<EventHandler<()>>,
    #[props(default)] end: Option<Element>,
    /// The pointer moves over the row: a list being reordered by dragging.
    #[props(default)]
    on_pointer_over: Option<EventHandler<()>>,
) -> Element {
    let (flash, onmounted) = use_flash(title.clone());
    let mut class = String::from("sk-row");
    if onclick.is_some() && !disabled {
        class.push_str(" clickable");
    }
    if !value.is_empty() {
        class.push_str(" valued");
    }
    if flash {
        class.push_str(" sk-flash");
    }
    let opens = onclick.is_some();
    let body = rsx! {
        if let Some(leading) = leading { {leading} }
        else if let Some(icon) = icon { span { class: "sk-row-icon", SkIcon { name: icon, size: 16 } } }
        span { class: "sk-row-text",
            span { class: "sk-row-title", "{title}" }
            if !meta.is_empty() { span { class: "sk-row-meta", "{meta}" } }
        }
        if !value.is_empty() { span { class: "sk-row-value", title: value.clone(), "{value}" } }
    };
    rsx! {
        Div { class, onmounted, onpointermove: move |_| if let Some(over) = on_pointer_over { over.call(()) },
            if let Some(onclick) = onclick {
                Button { r#type: "button", class: "sk-row-main", disabled, onclick: move |_| onclick.call(()), {body} }
            } else {
                div { class: "sk-row-main", {body} }
            }
            if let Some(end) = end { div { class: "sk-row-end", {end} } }
            if opens { span { class: "sk-chevron", aria_hidden: "true", SkIcon { name: "right", size: 15 } } }
        }
    }
}

/// Keep the accessible label and its layout footprint while the action runs.
#[component]
pub(crate) fn BusyLabel(label: String, busy: bool) -> Element {
    rsx! {
        span { class: "sk-busy-label", "{label}" }
        if busy { span { class: "sk-busy-spinner", aria_hidden: "true" } }
    }
}

/// The one switch: a native checkbox, so labels and keys behave as usual.
#[component]
pub(crate) fn SkSwitch(
    label: String,
    value: bool,
    #[props(default)] disabled: bool,
    on_change: EventHandler<bool>,
) -> Element {
    rsx! {
        Input { r#type: "checkbox", class: "sk-switch", role: "switch", aria_label: label, checked: value, aria_checked: value.to_string(), disabled,
            onchange: move |event: FormEvent| on_change.call(event.checked()) }
    }
}

/// The one search field for a list: the magnifier inside, the text past it,
/// and a quiet clear button once there is text.
#[component]
pub(crate) fn SkSearch(
    label: String,
    placeholder: String,
    value: String,
    on_input: EventHandler<String>,
) -> Element {
    let filled = !value.is_empty();
    rsx! {
        div { class: "sk-search",
            SkIcon { name: "search", size: 14 }
            Input { class: "sk-input sk-search-input", r#type: "search", aria_label: label, placeholder, value, autocomplete: "off", spellcheck: "false",
                oninput: move |event: FormEvent| on_input.call(event.value()) }
            if filled {
                Button { r#type: "button", class: "sk-search-clear", aria_label: "Clear search", tabindex: "-1",
                    onclick: move |_| on_input.call(String::new()),
                    SkIcon { name: "x", size: 13 } }
            }
        }
    }
}

/// A list's add action as its last row, on the same columns as the rows above.
#[component]
pub(crate) fn SkAddRow(
    label: String,
    #[props(default)] disabled: bool,
    on_click: EventHandler<()>,
) -> Element {
    rsx! {
        Button { r#type: "button", class: "sk-add-row", disabled, onclick: move |_| on_click.call(()),
            span { class: "sk-add-icon", SkIcon { name: "plus", size: 15 } }
            span { "{label}" }
        }
    }
}

/// Segmented choice. `selected` indexes `labels`; `on_change` gets the index.
#[component]
pub(crate) fn SkSeg(
    label: String,
    labels: Vec<&'static str>,
    selected: Option<usize>,
    #[props(default)] disabled: bool,
    on_change: EventHandler<usize>,
) -> Element {
    rsx! {
        div { class: "sk-seg", role: "group", aria_label: label,
            for (index, text) in labels.into_iter().enumerate() {
                Button { key: "{text}", r#type: "button", class: if selected == Some(index) { "on" } else { "" },
                    aria_pressed: (selected == Some(index)).to_string(), disabled,
                    onclick: move |_| if selected != Some(index) { on_change.call(index) }, "{text}" }
            }
        }
    }
}

#[derive(Clone, PartialEq)]
pub(crate) struct MenuItem {
    pub(crate) value: String,
    pub(crate) label: String,
    pub(crate) icon: Option<String>,
    /// A muted word after the label (the provider of an account).
    pub(crate) hint: Option<String>,
    /// Drawn in red: a destructive action.
    pub(crate) danger: bool,
}
impl MenuItem {
    pub(crate) fn new(value: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            value: value.into(),
            label: label.into(),
            icon: None,
            hint: None,
            danger: false,
        }
    }
    pub(crate) fn hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }
    pub(crate) fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }
    pub(crate) fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
}

/// The one action menu: "Add ▾" → Telegram, Discord… `bare` shows only the
/// icon (the label names it for screen readers and as its tooltip).
#[component]
pub(crate) fn MenuButton(
    label: String,
    #[props(default = Some("plus".to_owned()))] icon: Option<String>,
    items: Vec<MenuItem>,
    #[props(default)] disabled: bool,
    #[props(default)] bare: bool,
    /// The trigger is a list's last row: a plus and the label (Add project).
    #[props(default)]
    row: bool,
    #[props(default)] pick_moves_focus: bool,
    /// Shown in the open menu when there is nothing to pick.
    #[props(default)]
    empty: String,
    on_pick: EventHandler<String>,
) -> Element {
    let disabled = disabled || items.is_empty() && empty.is_empty();
    if row {
        return rsx! {
            ActionMenu { label: label.clone(), items, row: true, trigger_disabled: disabled, pick_moves_focus, empty, on_pick,
                span { class: "sk-add-icon", SkIcon { name: "plus", size: 15 } }
                span { "{label}" }
            }
        };
    }
    if bare {
        return rsx! {
            ActionMenu { label: label.clone(), items, more: true, trigger_disabled: disabled, pick_moves_focus, empty, on_pick,
                SkIcon { name: icon.unwrap_or_else(|| "more".to_owned()), size: 16 }
            }
        };
    }
    rsx! {
        ActionMenu { label: label.clone(), items, trigger_disabled: disabled, pick_moves_focus, empty, on_pick,
            if let Some(icon) = icon { SkIcon { name: icon, size: 14 } }
            "{label}"
            SkIcon { name: "chevron", size: 12 }
        }
    }
}

/// The "⋯" button on a page's title row, a dialog's header or a row, opening a
/// short list of actions. `off` lists items that can't run now.
#[component]
pub(crate) fn MoreMenu(
    items: Vec<MenuItem>,
    disabled: bool,
    #[props(default)] trigger_id: Option<String>,
    #[props(default = "More actions".to_owned())] label: String,
    #[props(default)] off: Vec<String>,
    #[props(default)] pick_moves_focus: bool,
    on_pick: EventHandler<String>,
) -> Element {
    rsx! {
        ActionMenu { label, items, more: true, trigger_id, items_disabled: disabled, off, pick_moves_focus, on_pick,
            SkIcon { name: "more", size: 16 }
        }
    }
}

fn focus_menu_button(node: Option<Rc<MountedData>>) {
    if let Some(node) = node {
        spawn(async move {
            let _ = node.set_focus(true).await;
        });
    }
}

#[component]
fn ActionMenu(
    label: String,
    items: Vec<MenuItem>,
    #[props(default)] more: bool,
    #[props(default)] row: bool,
    #[props(default)] trigger_id: Option<String>,
    #[props(default)] trigger_disabled: bool,
    #[props(default)] items_disabled: bool,
    #[props(default)] off: Vec<String>,
    #[props(default)] pick_moves_focus: bool,
    #[props(default)] empty: String,
    on_pick: EventHandler<String>,
    children: Element,
) -> Element {
    let mut open = use_signal(|| false);
    let mut focused = use_signal(|| None::<usize>);
    let mut trigger = use_signal(|| None::<MountedEvent>);
    let mut nodes = use_signal(Vec::<Option<Rc<MountedData>>>::new);
    let enabled: Vec<_> = items
        .iter()
        .enumerate()
        .filter(|(_, item)| !items_disabled && !off.contains(&item.value))
        .map(|(index, _)| index)
        .collect();
    let mut close = move |restore_focus: bool| {
        open.set(false);
        if let Some(trigger) = trigger.peek().clone().filter(|_| restore_focus) {
            crate::primitives::focus::current().restore_element(trigger);
        }
    };
    let keys = move |event: KeyboardEvent| {
        if !open() || event.is_composing() {
            return;
        }
        match event.key() {
            Key::Escape => {
                event.prevent_default();
                event.stop_propagation();
                close(true);
            }
            Key::ArrowDown | Key::ArrowUp if !enabled.is_empty() => {
                event.prevent_default();
                event.stop_propagation();
                let down = event.key() == Key::ArrowDown;
                let count = enabled.len();
                let current = focused().and_then(|index| enabled.iter().position(|&i| i == index));
                let next = match current {
                    Some(index) if down => (index + 1) % count,
                    Some(index) => (index + count - 1) % count,
                    None if down => 0,
                    None => count - 1,
                };
                focus_menu_button(nodes.peek().get(enabled[next]).cloned().flatten());
            }
            _ => {}
        }
    };
    // An in-place pick can use the last item and disable its own trigger.
    // Keep that trigger programmatically focusable without adding a tab stop.
    let focusable_disabled = trigger_disabled && !pick_moves_focus;
    rsx! {
        span { class: "sk-menu-wrap", onkeydown: keys,
            if open() { Button { r#type: "button", class: "sk-menu-veil", tabindex: "-1", aria_label: "Close menu", onclick: move |_| close(true) } }
            Button { r#type: "button", class: if more { "sk-icon-btn" } else if row { "sk-add-row" } else { "sk-btn" },
                id: trigger_id, aria_label: label.clone(), title: more.then(|| label.clone()), disabled: trigger_disabled && !focusable_disabled,
                aria_disabled: focusable_disabled.then_some("true"), tabindex: focusable_disabled.then_some("-1"),
                aria_haspopup: "menu", aria_expanded: open().to_string(),
                onmounted: move |event: MountedEvent| trigger.set(Some(event)),
                onfocus: move |_| focused.set(None),
                onclick: move |_| {
                    if trigger_disabled { return; }
                    if open() {
                        close(true);
                    } else {
                        focused.set(None);
                        nodes.write().clear();
                        open.set(true);
                    }
                },
                {children}
            }
            if open() {
                div { class: "kanto-dropdown sk-menu", role: "menu", aria_label: label,
                    if items.is_empty() && !empty.is_empty() { p { class: "sk-menu-empty", role: "status", "{empty}" } }
                    for (index, item) in items.into_iter().enumerate() {
                        Button { key: "{item.value}", r#type: "button", role: "menuitem",
                            class: if item.danger { "kanto-dropdown-row sk-danger" } else { "kanto-dropdown-row" },
                            disabled: items_disabled || off.contains(&item.value),
                            "data-highlighted": (focused() == Some(index)).to_string(),
                            onmounted: move |event: MountedEvent| {
                                let mut nodes = nodes.write();
                                if nodes.len() <= index { nodes.resize(index + 1, None); }
                                nodes[index] = Some(event.data());
                            },
                            onfocus: move |_| focused.set(Some(index)),
                            onclick: { let value = item.value.clone(); move |_| {
                                close(!pick_moves_focus);
                                on_pick.call(value.clone());
                            } },
                            if let Some(icon) = item.icon { SkIcon { name: icon, size: 14 } }
                            span { class: "sk-menu-label", "{item.label}" }
                            if let Some(hint) = item.hint { small { class: "sk-menu-hint", "{hint}" } }
                        }
                    }
                }
            }
        }
    }
}

/// One row of filter chips (All, each project): the one filter control in
/// Settings. A pick applies at once; the picked chip is filled.
#[component]
pub(crate) fn FilterChips(
    label: String,
    options: Vec<(String, String)>,
    value: String,
    #[props(default)] disabled: bool,
    on_change: EventHandler<String>,
) -> Element {
    rsx! {
        div { class: "sk-filter-chips", role: "group", aria_label: label,
            for (option, text) in options {
                Button { key: "{option}", r#type: "button",
                    class: if option == value { "sk-chip sk-filter-chip on" } else { "sk-chip sk-filter-chip" },
                    aria_pressed: option == value, disabled,
                    onclick: { let option = option.clone(); move |_| on_change.call(option.clone()) },
                    "{text}"
                }
            }
        }
    }
}

/// A quiet "Saved" tick, shown for a moment after an instant save
/// (`autosave::Autosave::saved`).
#[component]
pub(crate) fn SkSaved(on: bool, #[props(default)] class: Option<&'static str>) -> Element {
    let class = match (class, on) {
        (Some(extra), true) => format!("sk-saved on {extra}"),
        (Some(extra), false) => format!("sk-saved {extra}"),
        (None, true) => "sk-saved on".to_owned(),
        (None, false) => "sk-saved".to_owned(),
    };
    rsx! {
        span { class, role: "status", aria_live: "polite",
            if on { SkIcon { name: "check", size: 13 } "Saved" }
        }
    }
}

/// The one form field: a small muted label above a full-width control, an
/// optional hint under the label and the field's one-line problem under the
/// control. Rows hold switches and picked values; anything typed is a Field.
/// `group` is for a control that isn't one input (a picker, a segment).
#[component]
pub(crate) fn SkField(
    label: String,
    #[props(default)] hint: String,
    #[props(default)] error: Option<String>,
    #[props(default)] error_id: Option<String>,
    #[props(default)] group: bool,
    children: Element,
) -> Element {
    let invalid = error.as_deref().is_some_and(|error| !error.is_empty());
    let class = if invalid {
        "sk-field invalid"
    } else {
        "sk-field"
    };
    let body = rsx! {
        span { class: "sk-field-label", "{label}" }
        if !hint.is_empty() { small { class: "sk-field-hint", "{hint}" } }
        {children}
        if let Some(error) = error.filter(|error| !error.is_empty()) {
            small { class: "sk-field-error", id: error_id, role: "alert", "{error}" }
        }
    };
    if group {
        rsx! { div { class, role: "group", aria_label: label.clone(), {body} } }
    } else {
        rsx! { label { class, {body} } }
    }
}

/// What a destructive action asks before it runs.
#[derive(Clone, PartialEq)]
pub(crate) struct Confirm {
    pub(crate) title: String,
    pub(crate) description: String,
    pub(crate) action: String,
}

/// One entry of a detail page's ⋯ menu. A danger entry is red and runs only
/// after its confirm; a red one asks its own way (`run` opens the choice).
#[derive(Clone, PartialEq)]
pub(crate) struct DetailAction {
    pub(crate) label: String,
    pub(crate) icon: Option<String>,
    pub(crate) red: bool,
    pub(crate) confirm: Option<Confirm>,
    pub(crate) run: EventHandler<()>,
}
impl DetailAction {
    pub(crate) fn new(label: impl Into<String>, run: EventHandler<()>) -> Self {
        Self {
            label: label.into(),
            icon: None,
            red: false,
            confirm: None,
            run,
        }
    }
    pub(crate) fn icon(mut self, icon: impl Into<String>) -> Self {
        self.icon = Some(icon.into());
        self
    }
    /// Red, and asks first: `Delete Kanto?` / what happens / `Delete`.
    pub(crate) fn danger(
        mut self,
        title: impl Into<String>,
        description: impl Into<String>,
        action: impl Into<String>,
    ) -> Self {
        self.red = true;
        self.confirm = Some(Confirm {
            title: title.into(),
            description: description.into(),
            action: action.into(),
        });
        self
    }
    /// Red, with no confirm of its own: `run` opens what it asks.
    pub(crate) fn red(mut self) -> Self {
        self.red = true;
        self
    }
}

/// A ⋯ menu whose danger entries confirm before they run.
#[component]
pub(crate) fn ActionsMenu(
    actions: Vec<DetailAction>,
    #[props(default = "More actions".to_owned())] label: String,
    #[props(default)] disabled: bool,
) -> Element {
    let mut asking = use_signal(|| None::<usize>);
    let items = actions
        .iter()
        .enumerate()
        .map(|(index, action)| {
            let item = MenuItem::new(index.to_string(), action.label.clone());
            let item = match &action.icon {
                Some(icon) => item.icon(icon.clone()),
                None => item,
            };
            if action.red {
                item.danger()
            } else {
                item
            }
        })
        .collect::<Vec<_>>();
    let pick = {
        let actions = actions.clone();
        move |value: String| {
            let Some((index, action)) = value
                .parse::<usize>()
                .ok()
                .and_then(|index| actions.get(index).map(|action| (index, action)))
            else {
                return;
            };
            if action.confirm.is_some() {
                asking.set(Some(index));
            } else {
                action.run.call(());
            }
        }
    };
    let confirm = asking().and_then(|index| {
        let action = actions.get(index)?;
        Some((action.confirm.clone()?, action.run))
    });
    rsx! {
        MoreMenu { items, disabled, label, on_pick: pick }
        if let Some((confirm, run)) = confirm {
            crate::features::dialogs::ConfirmSettingsActionDialog {
                title: confirm.title, description: confirm.description, action: confirm.action,
                on_cancel: move |_| asking.set(None),
                on_confirm: move |_| {
                    asking.set(None);
                    run.call(());
                },
            }
        }
    }
}

/// A list item opened as its own page over the list, in the mock's anatomy:
/// the hero (an icon or face, the name, edited in place when `on_name` is set,
/// a muted line, the quiet Saved tick, chips and the ⋯ menu), optional tabs,
/// the sections, and an optional footer for create flows. The header shows
/// `List / title`; the list's crumb or Escape closes it. A page outside
/// Settings passes `crumb` and `on_close` for its own breadcrumb back.
/// Render it at the top level of a page's panel, not inside a card.
#[component]
pub(crate) fn DetailPage(
    title: String,
    children: Element,
    #[props(default)] footer: Option<Element>,
    /// False for pages that draw their own top.
    #[props(default = true)]
    hero: bool,
    #[props(default)] lead: Option<Element>,
    /// The name, edited in place in the hero.
    #[props(default)]
    name: Option<String>,
    #[props(default = "Name".to_owned())] name_placeholder: String,
    #[props(default)] on_name: Option<EventHandler<String>>,
    /// A second editable line (a bot's tag).
    #[props(default)]
    sub: Option<String>,
    #[props(default)] sub_placeholder: String,
    #[props(default)] on_sub: Option<EventHandler<String>>,
    /// A read-only muted line under the name.
    #[props(default)]
    subtitle: String,
    #[props(default)] chips: Option<Element>,
    #[props(default)] menu: Vec<DetailAction>,
    /// True for a moment after an instant save.
    #[props(default)]
    saved: bool,
    /// Typing in the hero ended (blur, Enter): save it now.
    #[props(default)]
    on_flush: Option<EventHandler<()>>,
    #[props(default)] tabs: Vec<&'static str>,
    #[props(default)] tab: usize,
    #[props(default)] on_tab: Option<EventHandler<usize>>,
    #[props(default)] crumb: Option<String>,
    #[props(default)] on_close: Option<EventHandler<()>>,
) -> Element {
    let state = try_consume_context::<DesktopSettingsState>();
    let page = try_consume_context::<PageScope>().map(|scope| scope.0);
    let label = if title.trim().is_empty() {
        "Untitled".to_owned()
    } else {
        title.clone()
    };
    use_effect(use_reactive!(|label| {
        if let (Some(mut state), Some(page)) = (state, page) {
            let next = Some((page, label));
            if *state.crumb.peek() != next {
                state.crumb.set(next);
            }
        }
    }));
    use_drop(move || {
        if let (Some(mut state), Some(page)) = (state, page) {
            let owned = state
                .crumb
                .try_peek()
                .is_ok_and(|crumb| matches!(&*crumb, Some((at, _)) if *at == page));
            if owned {
                state.crumb.set(None);
            }
        }
    });
    let shown = label.clone();
    // Back plays the drill-in reversed: a 160 ms fade and an 8px slide to the right, then the page closes.
    let mut leaving = use_signal(|| false);
    let reduced = try_consume_context::<crate::features::appearance::Appearance>()
        .is_some_and(|a| a.value().reduce_motion((a.system)()));
    rsx! {
        div { class: "sk-detail", role: "region", aria_label: title,
            "data-leaving": leaving().to_string(), inert: if leaving() { Some("") } else { None },
            div { class: "sk-detail-scroll", div { class: "sk-detail-body",
                if let (Some(crumb), Some(close)) = (crumb, on_close) {
                    nav { class: "sk-detail-crumb", aria_label: "Breadcrumb",
                        Button { r#type: "button",
                            onclick: move |_| {
                                if reduced {
                                    close.call(());
                                } else if !*leaving.peek() {
                                    leaving.set(true);
                                    spawn(async move {
                                        futures_timer::Delay::new(std::time::Duration::from_millis(160)).await;
                                        close.call(());
                                    });
                                }
                            },
                            "{crumb}" }
                        span { aria_hidden: "true", "/" }
                        span { aria_current: "page", "{shown}" }
                    }
                }
                if hero {
                    DetailHero { title: label, lead, name, name_placeholder, on_name, sub, sub_placeholder, on_sub, subtitle, chips, menu, saved, on_flush }
                }
                DetailTabs { tabs, tab, on_tab, {children} }
            } }
            if let Some(actions) = footer {
                footer { class: "sk-detail-foot", div { class: "sk-detail-foot-inner", {actions} } }
            }
        }
    }
}

/// The phone's detail page: it covers the settings page with its own back bar
/// (the Saved tick at its end), then the same hero, tabs and sections.
#[component]
pub(crate) fn PhoneDetailPage(
    title: String,
    on_back: EventHandler<()>,
    children: Element,
    #[props(default)] footer: Option<Element>,
    #[props(default = true)] hero: bool,
    #[props(default)] lead: Option<Element>,
    #[props(default)] name: Option<String>,
    #[props(default = "Name".to_owned())] name_placeholder: String,
    #[props(default)] on_name: Option<EventHandler<String>>,
    #[props(default)] sub: Option<String>,
    #[props(default)] sub_placeholder: String,
    #[props(default)] on_sub: Option<EventHandler<String>>,
    #[props(default)] subtitle: String,
    #[props(default)] chips: Option<Element>,
    #[props(default)] menu: Vec<DetailAction>,
    #[props(default)] saved: bool,
    #[props(default)] on_flush: Option<EventHandler<()>>,
    #[props(default)] tabs: Vec<&'static str>,
    #[props(default)] tab: usize,
    #[props(default)] on_tab: Option<EventHandler<usize>>,
    /// A page shown as its own modal layer starts on Back, inside its key handlers.
    #[props(default)]
    focus_back: bool,
) -> Element {
    let label = if title.trim().is_empty() {
        "Untitled".to_owned()
    } else {
        title.clone()
    };
    rsx! {
        div { class: "sk-detail", role: "region", aria_label: title,
            Header { class: "phone-settings-bar phone-settings-page-bar",
                Button { class: "phone-settings-back", aria_label: "Back", autofocus: focus_back, onclick: move |_| on_back.call(()),
                    SkIcon { name: "back", size: 20 }
                }
                h1 { "{label}" }
                SkSaved { on: saved, class: "phone-bar-end" }
            }
            div { class: "sk-detail-scroll", div { class: "sk-detail-body",
                if hero {
                    DetailHero { title: label.clone(), lead, name, name_placeholder, on_name, sub, sub_placeholder, on_sub, subtitle, chips, menu, saved, on_flush }
                }
                DetailTabs { tabs, tab, on_tab, {children} }
            } }
            if let Some(actions) = footer {
                footer { class: "sk-detail-foot", div { class: "sk-detail-foot-inner", {actions} } }
            }
        }
    }
}

/// The top of a detail page: an icon or face, the name (edited in place when
/// `on_name` is set), a muted line, the quiet Saved tick, chips and the ⋯ menu.
#[component]
fn DetailHero(
    title: String,
    lead: Option<Element>,
    name: Option<String>,
    name_placeholder: String,
    on_name: Option<EventHandler<String>>,
    sub: Option<String>,
    sub_placeholder: String,
    on_sub: Option<EventHandler<String>>,
    subtitle: String,
    chips: Option<Element>,
    menu: Vec<DetailAction>,
    saved: bool,
    on_flush: Option<EventHandler<()>>,
) -> Element {
    let flush = move || {
        if let Some(flush) = on_flush {
            flush.call(());
        }
    };
    let enter = move |event: KeyboardEvent| {
        if event.key() == Key::Enter && !event.is_composing() {
            event.prevent_default();
            flush();
        }
    };
    let hero = if lead.is_some() {
        "sk-hero with-lead"
    } else {
        "sk-hero"
    };
    rsx! {
        header { class: hero,
            if let Some(lead) = lead { div { class: "sk-hero-lead", {lead} } }
            div { class: "sk-hero-text",
                if let (Some(name), Some(on_name)) = (name, on_name) {
                    Input { class: "sk-hero-name", aria_label: "Name", placeholder: name_placeholder, value: name,
                        oninput: move |event: FormEvent| on_name.call(event.value()),
                        onblur: move |_| flush(), onkeydown: enter }
                } else {
                    h1 { class: "sk-hero-name", "{title}" }
                }
                if let (Some(sub), Some(on_sub)) = (sub, on_sub) {
                    Input { class: "sk-hero-sub",
                        aria_label: if sub_placeholder.is_empty() { "Subtitle".to_owned() } else { sub_placeholder.clone() },
                        placeholder: sub_placeholder, value: sub,
                        oninput: move |event: FormEvent| on_sub.call(event.value()),
                        onblur: move |_| flush(), onkeydown: enter }
                } else if !subtitle.is_empty() {
                    p { class: "sk-hero-sub", "{subtitle}" }
                }
            }
            div { class: "sk-hero-end",
                SkSaved { on: saved }
                {chips}
                if !menu.is_empty() { ActionsMenu { actions: menu } }
            }
        }
    }
}

/// A detail page's tabs. A tab change cross-fades the new pane in (120 ms);
/// the hero and the tab row stay put, and the first pane just shows.
#[component]
fn DetailTabs(
    tabs: Vec<&'static str>,
    tab: usize,
    on_tab: Option<EventHandler<usize>>,
    children: Element,
) -> Element {
    let mut switched = use_signal(|| false);
    if tabs.len() < 2 {
        return children;
    }
    rsx! {
        div { class: "sk-tabs", role: "tablist",
            for (index, name) in tabs.into_iter().enumerate() {
                Button { key: "{name}", r#type: "button", role: "tab", class: if index == tab { "on" } else { "" },
                    aria_selected: (index == tab).to_string(),
                    onclick: move |_| if index != tab {
                        switched.set(true);
                        if let Some(on_tab) = on_tab { on_tab.call(index); }
                    },
                    "{name}" }
            }
        }
        // A keyed one-item list remounts the pane when the tab changes.
        {std::iter::once(rsx! { div { key: "{tab}", class: if switched() { "sk-tab-pane sk-tab-in" } else { "sk-tab-pane" }, {children} } })}
    }
}

/// A page opened from a detail page: `Bots / Kanto / Research channel`. Render
/// it next to its parent's DetailPage, not inside it; it draws over the parent.
/// The parent's crumb or Escape closes it.
#[component]
pub(crate) fn SubDetailPage(
    title: String,
    on_close: EventHandler<()>,
    children: Element,
    #[props(default)] footer: Option<Element>,
    /// A hero with its title, this lead and line, as on a detail page.
    #[props(default)]
    lead: Option<Element>,
    #[props(default)] subtitle: String,
    #[props(default)] tabs: Vec<&'static str>,
    #[props(default)] tab: usize,
    #[props(default)] on_tab: Option<EventHandler<usize>>,
) -> Element {
    let state = try_consume_context::<DesktopSettingsState>();
    let hero = lead.is_some() || !subtitle.is_empty();
    let label = if title.trim().is_empty() {
        "Untitled".to_owned()
    } else {
        title.clone()
    };
    use_effect(use_reactive!(|label| {
        if let Some(mut state) = state {
            if state.sub.peek().as_ref().map(|sub| &sub.title) != Some(&label) {
                state.sub.set(Some(SubCrumb {
                    title: label,
                    close: on_close,
                }));
            }
        }
    }));
    use_drop(move || {
        if let Some(mut state) = state {
            state.sub.set(None);
        }
    });
    rsx! {
        div { class: "sk-detail", role: "region", aria_label: title.clone(),
            onkeydown: move |event: KeyboardEvent| {
                if event.key() == Key::Escape && !event.is_composing() && event.default_action_enabled() {
                    event.prevent_default();
                    event.stop_propagation();
                    on_close.call(());
                }
            },
            div { class: "sk-detail-scroll", div { class: "sk-detail-body",
                if hero {
                    DetailHero { title: title.clone(), lead, name: None, name_placeholder: String::new(), on_name: None,
                        sub: None, sub_placeholder: String::new(), on_sub: None, subtitle, chips: None, menu: Vec::new(),
                        saved: false, on_flush: None }
                }
                DetailTabs { tabs, tab, on_tab, {children} }
            } }
            if let Some(actions) = footer {
                footer { class: "sk-detail-foot", div { class: "sk-detail-foot-inner", {actions} } }
            }
        }
    }
}

/// Search opened this title's row: scroll it into the middle and flash it once.
fn use_flash(title: String) -> (bool, EventHandler<MountedEvent>) {
    let state = try_consume_context::<DesktopSettingsState>();
    let scope = try_consume_context::<PageScope>();
    let mut node = use_signal(|| None::<Rc<MountedData>>);
    let mut seen = use_signal(|| 0u64);
    let mut flashing = use_signal(|| false);
    use_effect(move || {
        let (Some(state), Some(PageScope(page))) = (state, scope) else {
            return;
        };
        let Some(target) = (state.target)() else {
            return;
        };
        let Some(mounted) = node() else {
            return;
        };
        if target.page != page || target.title != title || *seen.peek() == target.nonce {
            return;
        }
        seen.set(target.nonce);
        flashing.set(true);
        spawn(async move {
            let _ = mounted
                .scroll_to_with_options(ScrollToOptions {
                    behavior: ScrollBehavior::Instant,
                    vertical: ScrollLogicalPosition::Center,
                    horizontal: ScrollLogicalPosition::Nearest,
                })
                .await;
            futures_timer::Delay::new(std::time::Duration::from_millis(1200)).await;
            if *seen.peek() == target.nonce {
                flashing.set(false);
            }
        });
    });
    (
        flashing(),
        EventHandler::new(move |event: MountedEvent| node.set(Some(event.data()))),
    )
}
