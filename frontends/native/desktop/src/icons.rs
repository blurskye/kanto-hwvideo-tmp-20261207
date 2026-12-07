//! The web app's outline icons (`components/shared/icons.rs`). GPUI draws each
//! one from its SVG markup and tints it with the text color it is painted in.

use gpui::{prelude::*, svg, AssetSource, Hsla, Pixels, Result, SharedString};
use kanto_contracts::providers::inventory::find_provider;
use std::borrow::Cow;

// Keep each asset path with its SVG data, and use the same inventory in the loader test.
macro_rules! named_icons {
    ($($name:ident = $path:literal => $draw:ident($data:expr);)*) => {
        $(pub const $name: &str = $path;)*

        fn named_icon(path: &str) -> Option<String> {
            Some(match path {
                $($name => $draw($data),)*
                _ => return None,
            })
        }

        #[cfg(test)]
        const NAMED_ICONS: &[&str] = &[$($name,)*];
    };
}

const PENCIL: &str = r#"<path d="M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497z"/><path d="m15 5 4 4"/>"#;

named_icons! {
    // The web outline icons use a 2-unit stroke.
    PLUS = "icons/plus.svg" => outline(r#"<path d="M12 5V19M5 12H19"/>"#);
    FORWARD = "icons/forward.svg" => outline(r#"<path d="M5 12h14m-7-7 7 7-7 7"/>"#);
    RELOAD = "icons/reload.svg" => outline(r#"<path d="M20 7v5h-5M20 12a8 8 0 1 0-2.3 5.7M20 7l-2.3-2.3"/>"#);
    CODE = "icons/code.svg" => outline(r#"<path d="m8 6-6 6 6 6m8-12 6 6-6 6"/>"#);
    GITHUB = "icons/github.svg" => outline(
        r#"<path fill="black" stroke="none" d="M12 1a11 11 0 0 0-3.48 21.44c.55.1.75-.24.75-.53v-2.05c-3.06.66-3.71-1.3-3.71-1.3-.5-1.27-1.22-1.61-1.22-1.61-1-.68.08-.67.08-.67 1.1.08 1.68 1.13 1.68 1.13.98 1.68 2.57 1.2 3.2.92.1-.71.39-1.2.7-1.47-2.44-.28-5.01-1.22-5.01-5.44 0-1.2.43-2.18 1.13-2.95-.11-.28-.49-1.4.11-2.91 0 0 .92-.3 3.02 1.13A10.5 10.5 0 0 1 12 6.32c.94 0 1.88.13 2.76.37 2.1-1.43 3.02-1.13 3.02-1.13.6 1.51.22 2.63.11 2.91.7.77 1.13 1.75 1.13 2.95 0 4.23-2.57 5.16-5.02 5.44.4.34.75 1.01.75 2.04v3.01c0 .3.2.64.76.53A11 11 0 0 0 12 1"/>"#
    );
    YOUTUBE = "icons/youtube.svg" => outline(
        r#"<path fill="black" stroke="none" fill-rule="evenodd" d="M20 4H4a3 3 0 0 0-3 3v10a3 3 0 0 0 3 3h16a3 3 0 0 0 3-3V7a3 3 0 0 0-3-3ZM10 8v8l7-4Z"/>"#
    );
    STAR = "icons/star.svg" => outline(
        r#"<path d="m12 3 2.8 5.7 6.2.9-4.5 4.4 1.1 6.2-5.6-3-5.6 3 1.1-6.2L3 9.6l6.2-.9z"/>"#
    );
    LAYERS = "icons/layers.svg" => outline(r#"<path d="m12 3 10 5-10 5L2 8z M2 12l10 5 10-5 M2 16l10 5 10-5"/>"#);
    // Lucide's zap: the Model panel's Fast speed.
    ZAP = "icons/zap.svg" => outline(
        r#"<path d="M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"/>"#
    );
    // The mock's "agent" row icon: a chip, never a robot (agents have no face).
    AGENT = "icons/agent.svg" => outline(
        r#"<path d="M12 20v2M12 2v2M17 20v2M17 2v2M2 12h2M2 17h2M2 7h2M20 12h2M20 17h2M20 7h2M7 20v2M7 2v2"/><rect x="4" y="4" width="16" height="16" rx="2"/><rect x="8" y="8" width="8" height="8" rx="1"/>"#
    );
    PANEL = "icons/panel.svg" => outline(
        r#"<rect x="3" y="3" width="18" height="18" rx="2" ry="2"/><line x1="9" y1="3" x2="9" y2="21"/>"#
    );
    PANEL_RIGHT = "icons/panel-right.svg" => outline(
        r#"<rect x="3" y="3" width="18" height="18" rx="2"/><path d="M15 3v18"/>"#
    );
    BRANCH = "icons/branch.svg" => outline(
        r#"<path d="M6 3v12"/><circle cx="18" cy="6" r="3"/><circle cx="6" cy="18" r="3"/><path d="M18 9a9 9 0 0 1-9 9"/>"#
    );
    SHIELD = "icons/shield.svg" => outline(
        r#"<path d="M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1z"/>"#
    );
    EYE = "icons/eye.svg" => outline(
        r#"<path d="M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0"/><circle cx="12" cy="12" r="3"/>"#
    );
    MONITOR = "icons/monitor.svg" => outline(
        r#"<rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8m-4-4v4"/>"#
    );
    CLOCK = "icons/clock.svg" => outline(r#"<circle cx="12" cy="12" r="9"/><path d="M12 7v5l3 2"/>"#);
    MINUS = "icons/minus.svg" => outline(r#"<path d="M5 12h14"/>"#);
    CLOSE = "icons/close.svg" => outline(r#"<path d="M18 6L6 18"/><path d="M6 6l12 12"/>"#);
    MORE = "icons/more.svg" => outline(
        r#"<circle cx="5" cy="12" r="1"/><circle cx="12" cy="12" r="1"/><circle cx="19" cy="12" r="1"/>"#
    );
    TOOL_LIST = "icons/tool-list.svg" => outline(r#"<path d="M3 6h18 M3 12h18 M3 18h18"/>"#);
    TOOL_EDIT = "icons/tool-edit.svg" => outline(r#"<path d="m16 3 5 5-12 12H4v-5z M13 6l5 5"/>"#);
    TOOL_COMMAND = "icons/tool-command.svg" => outline(r#"<path d="m4 5 6 7-6 7 M13 19h7"/>"#);
    TOOL_FETCH = "icons/tool-fetch.svg" => outline(
        r#"<path d="M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0 M3 12h18 M12 3c5 5 5 13 0 18-5-5-5-13 0-18"/>"#
    );
    TOOL_MEMORY = "icons/tool-memory.svg" => outline(r#"<path d="M8 3h8v4h4v10h-4v4H8v-4H4V7h4z M9 9h6v6H9z"/>"#);
    TOOL_TODO = "icons/tool-todo.svg" => outline(r#"<path d="m3 6 2 2 4-4 M12 6h9 m-18 9 2 2 4-4 M12 15h9"/>"#);
    TOOL_OTHER = "icons/tool-other.svg" => outline(r#"<path d="m12 3 9 5v8l-9 5-9-5V8z M3 8l9 5 9-5 M12 13v8"/>"#);
    SETTINGS = "icons/settings.svg" => outline(
        r#"<circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 0 1 0 2.83 2 2 0 0 1-2.83 0l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 0 1-2 2 2 2 0 0 1-2-2v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 0 1-2.83 0 2 2 0 0 1 0-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 0 1-2-2 2 2 0 0 1 2-2h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 0 1 0-2.83 2 2 0 0 1 2.83 0l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 0 1 2-2 2 2 0 0 1 2 2v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 0 1 2.83 0 2 2 0 0 1 0 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9a1.65 1.65 0 0 0 1.51 1H21a2 2 0 0 1 2 2 2 2 0 0 1-2 2h-.09a1.65 1.65 0 0 0-1.51 1z"/>"#
    );
    ARROW_DOWN = "icons/arrow-down.svg" => outline(r#"<path d="M12 5v14m-7-7 7 7 7-7"/>"#);
    CHEVRON_DOWN = "icons/chevron-down.svg" => outline(r#"<path d="M6 9L12 15L18 9"/>"#);
    CHEVRON_UP = "icons/chevron-up.svg" => outline(r#"<path d="M6 15L12 9L18 15"/>"#);
    CHEVRON_RIGHT = "icons/chevron-right.svg" => outline(r#"<path d="M9 6L15 12L9 18"/>"#);
    CHECK = "icons/check.svg" => outline(r#"<path d="m5 12 4 4L19 6"/>"#);
    SEARCH = "icons/search.svg" => outline(r#"<circle cx="11" cy="11" r="7"/><path d="m20 20-3.4-3.4"/>"#);
    SEND = "icons/send.svg" => outline(r#"<path d="M12 4L12 20M12 4L6 10M12 4L18 10"/>"#);
    // Lucide AudioLines at its 2-unit stroke: the send button while nothing is typed (Call).
    LU_AUDIO_LINES = "icons/lucide-audio-lines.svg" => outline(
        r#"<path d="M2 10v3"/><path d="M6 6v11"/><path d="M10 3v18"/><path d="M14 8v7"/><path d="M18 5v13"/><path d="M22 10v3"/>"#
    );
    PHONE = "icons/phone.svg" => outline(
        r#"<path d="M22 16.92v3a2 2 0 0 1-2.18 2 19.79 19.79 0 0 1-8.63-3.07 19.5 19.5 0 0 1-6-6 19.79 19.79 0 0 1-3.07-8.67A2 2 0 0 1 4.11 2h3a2 2 0 0 1 2 1.72 12.84 12.84 0 0 0 .7 2.81 2 2 0 0 1-.45 2.11L8.09 9.91a16 16 0 0 0 6 6l1.27-1.27a2 2 0 0 1 2.11-.45 12.84 12.84 0 0 0 2.81.7A2 2 0 0 1 22 16.92z"/>"#
    );
    FOLDER = "icons/folder.svg" => outline(
        r#"<path d="M22 19a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h5l2 3h9a2 2 0 0 1 2 2z"/>"#
    );
    // The "No project" choice, as the mock's folder-x.
    FOLDER_X = "icons/folder-x.svg" => outline(
        r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/><path d="m9.5 10.5 5 5M14.5 10.5l-5 5"/>"#
    );
    FILE = "icons/file.svg" => outline(
        r#"<path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z"/><path d="M14 2v6h6"/>"#
    );
    FORK = "icons/fork.svg" => outline(
        r#"<circle cx="6" cy="5" r="2"/><circle cx="18" cy="5" r="2"/><circle cx="12" cy="19" r="2"/><path d="M6 7v2c0 3 2 5 6 5s6-2 6-5V7M12 14v3"/>"#
    );
    SET_BACK = "icons/settings-back.svg" => outline(r#"<path d="M19 12H5m7 7-7-7 7-7"/>"#);

    // Icons with a custom view box, fill or stroke.
    CHAT = "icons/chat.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M20 12a7.5 7.5 0 0 1-10.9 6.7L5 20l1.3-4.1A7.5 7.5 0 1 1 20 12Z"/></svg>"#
    );
    KANTO_MARK = "icons/kanto-mark.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100" fill="black"><path d="M16 14C16 10 20 8 24 11L43 23V77L24 89C20 92 16 90 16 86Z"/><path d="M46 45 80 15C85 11 89 14 89 19V38C89 42 87 44 84 46L61 59Z"/><path d="M47 56 82 84C87 88 88 92 85 96C82 99 78 97 75 95L45 68C41 64 42 60 47 56Z"/></svg>"#
    );
    // A row's marks share a 12px box: the spinner's track and its turning quarter (a 1.5px
    // stroke), and the usage-limit clock.
    MARK_TRACK = "icons/mark-track.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none" stroke="black" stroke-width="1.5"><circle cx="6" cy="6" r="5.25"/></svg>"#
    );
    MARK_ARC = "icons/mark-arc.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none" stroke="black" stroke-width="1.5"><path d="M2.288 2.288A5.25 5.25 0 0 1 9.712 2.288"/></svg>"#
    );
    MARK_LIMIT = "icons/mark-limit.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 14 14" fill="none" stroke="black" stroke-width="1.4" stroke-linecap="round" stroke-linejoin="round"><circle cx="7" cy="7" r="5.5"/><path d="M7 4v3.2l2 1.2"/></svg>"#
    );
    // The same ring closed around how work ended: a check when done, a cross when it failed,
    // a slash when stopped.
    MARK_DONE = "icons/mark-done.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none" stroke="black" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="6" r="5.25"/><path d="M3.8 6.2 5.3 7.6 8.2 4.6"/></svg>"#
    );
    MARK_FAILED = "icons/mark-failed.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none" stroke="black" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="6" r="5.25"/><path d="M4.4 4.4l3.2 3.2M7.6 4.4 4.4 7.6"/></svg>"#
    );
    MARK_STOPPED = "icons/mark-stopped.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 12 12" fill="none" stroke="black" stroke-width="1.5" stroke-linecap="round" stroke-linejoin="round"><circle cx="6" cy="6" r="5.25"/><path d="M3.2 8.8 8.8 3.2"/></svg>"#
    );
    AVATAR_CAMERA = "icons/avatar-camera.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"><path d="M8 5 9.5 3h5L16 5h4a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1H4a1 1 0 0 1-1-1V6a1 1 0 0 1 1-1h4Z"/><circle cx="12" cy="12" r="4"/></svg>"#
    );

    // The transcript's Lucide icons use a 1.65-unit stroke.
    LU_FILE_CODE = "icons/lucide-file-code.svg" => transcript(
        r#"<path d="M10 12.5 8 15l2 2.5"/><path d="m14 12.5 2 2.5-2 2.5"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7z"/>"#
    );
    LU_TERMINAL = "icons/lucide-terminal.svg" => transcript(r#"<path d="m4 17 6-6-6-6"/><path d="M12 19h8"/>"#);
    LU_PENCIL = "icons/lucide-pencil.svg" => transcript(PENCIL);
    LU_SEARCH = "icons/lucide-search.svg" => transcript(r#"<circle cx="11" cy="11" r="8"/><path d="m21 21-4.3-4.3"/>"#);
    LU_CHECKS = "icons/lucide-check-check.svg" => transcript(r#"<path d="M18 6 7 17l-5-5"/><path d="m22 10-7.5 7.5L13 16"/>"#);
    LU_ALERT = "icons/lucide-circle-alert.svg" => transcript(
        r#"<circle cx="12" cy="12" r="10"/><path d="M12 8v4"/><path d="M12 16h.01"/>"#
    );
    LU_LOADER = "icons/lucide-loader-circle.svg" => transcript(r#"<path d="M21 12a9 9 0 1 1-6.219-8.56"/>"#);
    LU_DICES = "icons/lucide-dices.svg" => transcript(
        r#"<rect width="12" height="12" x="2" y="10" rx="2" ry="2"/><path d="m17.92 14 3.5-3.5a2.24 2.24 0 0 0 0-3l-5-4.92a2.24 2.24 0 0 0-3 0L10 6"/><path d="M6 18h.01M10 14h.01M15 6h.01M18 9h.01"/>"#
    );
    LU_CHECK = "icons/lucide-check.svg" => transcript(r#"<path d="M20 6 9 17l-5-5"/>"#);
    LU_X = "icons/lucide-x.svg" => transcript(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#);
    LU_CHEVRON_DOWN = "icons/lucide-chevron-down.svg" => transcript(r#"<path d="m6 9 6 6 6-6"/>"#);
    LU_CHEVRON_RIGHT = "icons/lucide-chevron-right.svg" => transcript(r#"<path d="m9 18 6-6-6-6"/>"#);
    LU_COPY = "icons/lucide-copy.svg" => transcript(
        r#"<rect width="14" height="14" x="8" y="8" rx="2" ry="2"/><path d="M4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"/>"#
    );
    LU_PANEL_RIGHT = "icons/lucide-panel-right.svg" => transcript(
        r#"<rect width="18" height="18" x="3" y="3" rx="2"/><path d="M15 3v18"/>"#
    );
    LU_CODE = "icons/lucide-code.svg" => transcript(r#"<path d="m16 18 6-6-6-6"/><path d="m8 6-6 6 6 6"/>"#);
    LU_FILE_TEXT = "icons/lucide-file-text.svg" => transcript(
        r#"<path d="M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7Z"/><path d="M14 2v4a2 2 0 0 0 2 2h4"/><path d="M10 9H8M16 13H8M16 17H8"/>"#
    );
    LU_ARROW_UP_RIGHT = "icons/lucide-arrow-up-right.svg" => transcript(r#"<path d="M7 7h10v10M7 17 17 7"/>"#);

    // The sidebar's Lucide icons use a 1.5-unit stroke.
    SB_EDIT = "sidebar/edit.svg" => sidebar(PENCIL);
    SB_SEARCH = "sidebar/search.svg" => sidebar(r#"<path d="m21 21-4.34-4.34"/><circle cx="11" cy="11" r="8"/>"#);
    SB_CALENDAR = "sidebar/calendar.svg" => sidebar(
        r#"<path d="M8 2v4"/><path d="M16 2v4"/><rect width="18" height="18" x="3" y="4" rx="2"/><path d="M3 10h18"/>"#
    );
    SB_FOLDER = "sidebar/folder.svg" => sidebar(
        r#"<path d="M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"/>"#
    );
    SB_PLUS = "sidebar/plus.svg" => sidebar(r#"<path d="M5 12h14"/><path d="M12 5v14"/>"#);
    SB_SETTINGS = "sidebar/settings.svg" => sidebar(
        r#"<path d="M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915"/><circle cx="12" cy="12" r="3"/>"#
    );
    SB_X = "sidebar/x.svg" => sidebar(r#"<path d="M18 6 6 18"/><path d="m6 6 12 12"/>"#);
    SB_BACK = "sidebar/back.svg" => sidebar(r#"<path d="m12 19-7-7 7-7"/><path d="M19 12H5"/>"#);
    SB_LAPTOP = "sidebar/laptop.svg" => sidebar(
        r#"<path d="M18 5a2 2 0 0 1 2 2v8.526a2 2 0 0 0 .212.897l1.068 2.127a1 1 0 0 1-.9 1.45H3.62a1 1 0 0 1-.9-1.45l1.068-2.127A2 2 0 0 0 4 15.526V7a2 2 0 0 1 2-2z"/><path d="M20.054 15.987H3.946"/>"#
    );
    SB_MONITOR = "sidebar/monitor.svg" => sidebar(
        r#"<rect width="20" height="14" x="2" y="3" rx="2"/><path d="M8 21h8"/><path d="M12 17v4"/>"#
    );
    SB_UPDOWN = "sidebar/updown.svg" => sidebar(r#"<path d="m7 15 5 5 5-5"/><path d="m7 9 5-5 5 5"/>"#);
    SB_DASHBOARD = "sidebar/dashboard.svg" => sidebar(
        r#"<rect width="7" height="9" x="3" y="3" rx="1"/><rect width="7" height="5" x="14" y="3" rx="1"/><rect width="7" height="9" x="14" y="12" rx="1"/><rect width="7" height="5" x="3" y="16" rx="1"/>"#
    );
    SB_USAGE = "sidebar/usage.svg" => sidebar(r#"<path d="M18 20V10M12 20V4M6 20v-6"/>"#);
    MESSAGE_SQUARE = "sidebar/message-square.svg" => sidebar(
        r#"<path d="M21 15a2 2 0 0 1-2 2H7l-5 4V5a2 2 0 0 1 2-2h15a2 2 0 0 1 2 2Z"/>"#
    );

    // The settings kit's paths also use a 1.5-unit stroke.
    KIT_SETTINGS = "kit/settings.svg" => kit(
        "M9.671 4.136a2.34 2.34 0 0 1 4.659 0 2.34 2.34 0 0 0 3.319 1.915 2.34 2.34 0 0 1 2.33 4.033 2.34 2.34 0 0 0 0 3.831 2.34 2.34 0 0 1-2.33 4.033 2.34 2.34 0 0 0-3.319 1.915 2.34 2.34 0 0 1-4.659 0 2.34 2.34 0 0 0-3.32-1.915 2.34 2.34 0 0 1-2.33-4.033 2.34 2.34 0 0 0 0-3.831A2.34 2.34 0 0 1 6.35 6.051a2.34 2.34 0 0 0 3.319-1.915M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0"
    );
    KIT_CHAT = "kit/chat.svg" => kit(
        "M22 17a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 21.286V5a2 2 0 0 1 2-2h16a2 2 0 0 1 2 2z"
    );
    KIT_PANEL = "kit/panel.svg" => kit(
        "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2zM9 3v18"
    );
    KIT_BELL = "kit/bell.svg" => kit(
        "M10.268 21a2 2 0 0 0 3.464 0M3.262 15.326A1 1 0 0 0 4 17h16a1 1 0 0 0 .74-1.673C19.41 13.956 18 12.499 18 8A6 6 0 0 0 6 8c0 4.499-1.411 5.956-2.738 7.326"
    );
    KIT_KEYBOARD = "kit/keyboard.svg" => kit(
        "M10 8h.01M12 12h.01M14 8h.01M16 12h.01M18 8h.01M6 8h.01M7 16h10M8 12h.01M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-12a2 2 0 0 1 2 -2z"
    );
    KIT_PLUG = "kit/plug.svg" => kit(
        "M12 22v-5M15 8V2M17 8a1 1 0 0 1 1 1v4a4 4 0 0 1-4 4h-4a4 4 0 0 1-4-4V9a1 1 0 0 1 1-1zM9 8V2"
    );
    KIT_LAYERS = "kit/layers.svg" => kit(
        "M12.83 2.18a2 2 0 0 0-1.66 0L2.6 6.08a1 1 0 0 0 0 1.83l8.58 3.91a2 2 0 0 0 1.66 0l8.58-3.9a1 1 0 0 0 0-1.83zM2 12a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 12M2 17a1 1 0 0 0 .58.91l8.6 3.91a2 2 0 0 0 1.65 0l8.58-3.9A1 1 0 0 0 22 17"
    );
    KIT_BOT = "kit/bot.svg" => kit(
        "M12 8V4H8M6 8h12a2 2 0 0 1 2 2v8a2 2 0 0 1 -2 2h-12a2 2 0 0 1 -2 -2v-8a2 2 0 0 1 2 -2zM2 14h2M20 14h2M15 13v2M9 13v2"
    );
    KIT_MESSAGES = "kit/messages.svg" => kit(
        "M16 10a2 2 0 0 1-2 2H6.828a2 2 0 0 0-1.414.586l-2.202 2.202A.71.71 0 0 1 2 14.286V4a2 2 0 0 1 2-2h10a2 2 0 0 1 2 2zM20 9a2 2 0 0 1 2 2v10.286a.71.71 0 0 1-1.212.502l-2.202-2.202A2 2 0 0 0 17.172 19H10a2 2 0 0 1-2-2v-1"
    );
    KIT_BRAIN = "kit/brain.svg" => kit(
        "M12 18V5M15 13a4.17 4.17 0 0 1-3-4 4.17 4.17 0 0 1-3 4M17.598 6.5A3 3 0 1 0 12 5a3 3 0 1 0-5.598 1.5M17.997 5.125a4 4 0 0 1 2.526 5.77M18 18a4 4 0 0 0 2-7.464M19.967 17.483A4 4 0 1 1 12 18a4 4 0 1 1-7.967-.517M6 18a4 4 0 0 1-2-7.464M6.003 5.125a4 4 0 0 0-2.526 5.77"
    );
    KIT_IMAGE = "kit/image.svg" => kit(
        "M5 3h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2zM7 9a2 2 0 1 0 4 0a2 2 0 1 0 -4 0M21 15l-3.086-3.086a2 2 0 0 0-2.828 0L6 21"
    );
    KIT_CHART = "kit/chart.svg" => kit(
        "M12 16v5M16 14v7M20 10v11M22 3l-8.646 8.646a.5.5 0 0 1-.708 0L9.354 8.354a.5.5 0 0 0-.707 0L2 15M4 18v3M8 14v7"
    );
    KIT_WRENCH = "kit/wrench.svg" => kit(
        "M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.106-3.105c.32-.322.863-.22.983.218a6 6 0 0 1-8.259 7.057l-7.91 7.91a1 1 0 0 1-2.999-3l7.91-7.91a6 6 0 0 1 7.057-8.259c.438.12.54.662.219.984z"
    );
    KIT_PUZZLE = "kit/puzzle.svg" => kit(
        "M15.39 4.39a1 1 0 0 0 1.68-.474 2.5 2.5 0 1 1 3.014 3.015 1 1 0 0 0-.474 1.68l1.683 1.682a2.414 2.414 0 0 1 0 3.414L19.61 15.39a1 1 0 0 1-1.68-.474 2.5 2.5 0 1 0-3.014 3.015 1 1 0 0 1 .474 1.68l-1.683 1.682a2.414 2.414 0 0 1-3.414 0L8.61 19.61a1 1 0 0 0-1.68.474 2.5 2.5 0 1 1-3.014-3.015 1 1 0 0 0 .474-1.68l-1.683-1.682a2.414 2.414 0 0 1 0-3.414L4.39 8.61a1 1 0 0 1 1.68.474 2.5 2.5 0 1 0 3.014-3.015 1 1 0 0 1-.474-1.68l1.683-1.682a2.414 2.414 0 0 1 3.414 0z"
    );
    KIT_BOOK = "kit/book.svg" => kit(
        "M12 7v14M3 18a1 1 0 0 1-1-1V4a1 1 0 0 1 1-1h5a4 4 0 0 1 4 4 4 4 0 0 1 4-4h5a1 1 0 0 1 1 1v13a1 1 0 0 1-1 1h-6a3 3 0 0 0-3 3 3 3 0 0 0-3-3z"
    );
    KIT_BOLT = "kit/bolt.svg" => kit(
        "M4 14a1 1 0 0 1-.78-1.63l9.9-10.2a.5.5 0 0 1 .86.46l-1.92 6.02A1 1 0 0 0 13 10h7a1 1 0 0 1 .78 1.63l-9.9 10.2a.5.5 0 0 1-.86-.46l1.92-6.02A1 1 0 0 0 11 14z"
    );
    KIT_TERMINAL = "kit/terminal.svg" => kit("M12 19h8M4 17l6-6-6-6");
    KIT_MONITOR = "kit/monitor.svg" => kit(
        "M4 3h16a2 2 0 0 1 2 2v10a2 2 0 0 1 -2 2h-16a2 2 0 0 1 -2 -2v-10a2 2 0 0 1 2 -2zM8 21L16 21M12 17L12 21"
    );
    KIT_FOLDER = "kit/folder.svg" => kit(
        "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"
    );
    KIT_FOLDER_OPEN = "kit/folder-open.svg" => kit(
        "m6 14 1.5-2.9A2 2 0 0 1 9.24 10H20a2 2 0 0 1 1.94 2.5l-1.54 6a2 2 0 0 1-1.95 1.5H4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h3.9a2 2 0 0 1 1.69.9l.81 1.2a2 2 0 0 0 1.67.9H18a2 2 0 0 1 2 2v2"
    );
    KIT_KEY = "kit/key.svg" => kit(
        "M2.586 17.414A2 2 0 0 0 2 18.828V21a1 1 0 0 0 1 1h3a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h1a1 1 0 0 0 1-1v-1a1 1 0 0 1 1-1h.172a2 2 0 0 0 1.414-.586l.814-.814a6.5 6.5 0 1 0-4-4zM16 7.5a0.5 0.5 0 1 0 1 0a0.5 0.5 0 1 0 -1 0"
    );
    KIT_NETWORK = "kit/network.svg" => kit(
        "M17 16h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1zM3 16h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1zM10 2h4a1 1 0 0 1 1 1v4a1 1 0 0 1 -1 1h-4a1 1 0 0 1 -1 -1v-4a1 1 0 0 1 1 -1zM5 16v-3a1 1 0 0 1 1-1h12a1 1 0 0 1 1 1v3M12 12V8"
    );
    KIT_DATABASE = "kit/database.svg" => kit(
        "M3 5a9 3 0 1 0 18 0a9 3 0 1 0 -18 0M3 5V19A9 3 0 0 0 21 19V5M3 12A9 3 0 0 0 21 12"
    );
    KIT_CPU = "kit/cpu.svg" => kit(
        "M12 20v2M12 2v2M17 20v2M17 2v2M2 12h2M2 17h2M2 7h2M20 12h2M20 17h2M20 7h2M7 20v2M7 2v2M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM9 8h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H9a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1z"
    );
    KIT_WINDOW = "kit/window.svg" => kit(
        "M4 4h16a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2zM10 4v4M2 8h20M6 4v4"
    );
    KIT_PROMPT = "kit/prompt.svg" => kit(
        "M15 12h-5M15 8h-5M19 17V5a2 2 0 0 0-2-2H4M8 21h12a2 2 0 0 0 2-2v-1a1 1 0 0 0-1-1H11a1 1 0 0 0-1 1v1a2 2 0 1 1-4 0V5a2 2 0 1 0-4 0v2a1 1 0 0 0 1 1h3"
    );
    KIT_ACTIVITY = "kit/activity.svg" => kit(
        "M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2"
    );
    KIT_FOLDER_PLUS = "kit/folder-plus.svg" => kit(
        "M12 10v6M9 13h6M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2Z"
    );
    KIT_LINK = "kit/link.svg" => kit(
        "M10 13a5 5 0 0 0 7.54.54l3-3a5 5 0 0 0-7.07-7.07l-1.72 1.71M14 11a5 5 0 0 0-7.54-.54l-3 3a5 5 0 0 0 7.07 7.07l1.71-1.71"
    );
    KIT_DOWNLOAD = "kit/download.svg" => kit("M12 15V3M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4M7 10l5 5 5-5");
    KIT_SEARCH = "kit/search.svg" => kit("M21 21l-4.34-4.34M3 11a8 8 0 1 0 16 0a8 8 0 1 0 -16 0");
    KIT_BACK = "kit/back.svg" => kit("M12 19l-7-7 7-7M19 12H5");
    KIT_RIGHT = "kit/right.svg" => kit("M9 18l6-6-6-6");
    KIT_CHEVRON = "kit/chevron.svg" => kit("M6 9l6 6 6-6");
    KIT_PLUS = "kit/plus.svg" => kit("M5 12h14M12 5v14");
    KIT_X = "kit/x.svg" => kit("M18 6 6 18M6 6l12 12");
    KIT_REFRESH = "kit/refresh.svg" => kit("M3 12a9 9 0 1 0 9-9 9.75 9.75 0 0 0-6.74 2.74L3 8M3 3v5h5");
    KIT_CODE = "kit/code.svg" => kit("M16 18l6-6-6-6M8 6l-6 6 6 6");
    KIT_MINIMIZE = "kit/minimize.svg" => kit("M14 10l7-7M20 10h-6V4M3 21l7-7M4 14h6v6");
    KIT_LAPTOP = "kit/laptop.svg" => kit(
        "M18 5a2 2 0 0 1 2 2v8.53a1 1 0 0 0 .1.44l1.26 2.58A1 1 0 0 1 20.46 20H3.54a1 1 0 0 1-.9-1.45l1.26-2.58a1 1 0 0 0 .1-.44V7a2 2 0 0 1 2-2zM20.05 15.98H3.95"
    );
    KIT_CHECK = "kit/check.svg" => kit("M20 6 9 17l-5-5");
    KIT_EYE = "kit/eye.svg" => kit(
        "M2.062 12.348a1 1 0 0 1 0-.696 10.75 10.75 0 0 1 19.876 0 1 1 0 0 1 0 .696 10.75 10.75 0 0 1-19.876 0M9 12a3 3 0 1 0 6 0a3 3 0 1 0 -6 0"
    );
    KIT_GRIP = "kit/grip.svg" => kit(
        "M8 5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M8 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M8 19a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M14 5a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M14 12a1 1 0 1 0 2 0a1 1 0 1 0 -2 0M14 19a1 1 0 1 0 2 0a1 1 0 1 0 -2 0"
    );
    KIT_EXTERNAL = "kit/external.svg" => kit("M15 3h6v6M10 14 21 3M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6");
    KIT_MINUS = "kit/minus.svg" => kit("M5 12h14");
    KIT_PLAY = "kit/play.svg" => kit(
        "M5 5a2 2 0 0 1 3.008-1.728l11.997 6.998a2 2 0 0 1 .003 3.458l-12 7A2 2 0 0 1 5 19z"
    );
    KIT_PAUSE = "kit/pause.svg" => kit(
        "M15 4h2a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1h-2a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1zM7 4h2a1 1 0 0 1 1 1v14a1 1 0 0 1-1 1H7a1 1 0 0 1-1-1V5a1 1 0 0 1 1-1z"
    );
    // Lucide's filter: Settings › Browser › Filters.
    KIT_FILTER = "kit/filter.svg" => kit("M22 3H2l8 9.46V19l4 2v-8.54Z");
    // The ad blocker's two-tone shield, drawn as two masks: the whole shield in the accent,
    // then its right half in black at 22%.
    ADBLOCK_SHIELD = "icons/adblock-shield.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><path fill="black" d="M32 3.5 55.5 11.5V30c0 15-9.6 24.6-23.5 30.5C18.1 54.6 8.5 45 8.5 30V11.5Z"/></svg>"#
    );
    ADBLOCK_SHIELD_HALF = "icons/adblock-shield-half.svg" => raw(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 64 64"><path fill="black" d="M32 3.5 55.5 11.5V30c0 15-9.6 24.6-23.5 30.5Z"/></svg>"#
    );
    KIT_SHIELD_CHECK = "kit/shield-check.svg" => kit(
        "M20 13c0 5-3.5 7.5-7.66 8.95a1 1 0 0 1-.67-.01C7.5 20.5 4 18 4 13V6a1 1 0 0 1 1-1c2 0 4.5-1.2 6.24-2.72a1.17 1.17 0 0 1 1.52 0C14.51 3.81 17 5 19 5a1 1 0 0 1 1 1zM9 12l2 2 4-4"
    );
    KIT_TAG = "kit/tag.svg" => kit(
        "M12.586 2.586A2 2 0 0 0 11.172 2H4a2 2 0 0 0-2 2v7.172a2 2 0 0 0 .586 1.414l8.704 8.704a2.426 2.426 0 0 0 3.42 0l6.58-6.58a2.426 2.426 0 0 0 0-3.42zM7 7.5a.5.5 0 1 0 1 0a.5.5 0 1 0-1 0"
    );
    KIT_REPEAT = "kit/repeat.svg" => kit(
        "m17 2 4 4-4 4M3 11v-1a4 4 0 0 1 4-4h14M7 22l-4-4 4-4M21 13v1a4 4 0 0 1-4 4H3"
    );
    KIT_DOWN = "kit/down.svg" => kit("M12 5v14M19 12l-7 7-7-7");
    KIT_TRASH = "kit/trash.svg" => kit(
        "M10 11v6M14 11v6M19 6v14a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V6M3 6h18M8 6V4a2 2 0 0 1 2-2h4a2 2 0 0 1 2 2v2"
    );
    KIT_USER = "kit/user.svg" => kit(
        "M19 21v-2a4 4 0 0 0-4-4H9a4 4 0 0 0-4 4v2M8 7a4 4 0 1 0 8 0a4 4 0 1 0 -8 0"
    );
    KIT_USERS = "kit/users.svg" => kit(
        "M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2M5 7a4 4 0 1 0 8 0a4 4 0 1 0 -8 0M22 21v-2a4 4 0 0 0-3-3.87M16 3.13a4 4 0 0 1 0 7.75"
    );
    KIT_FILE = "kit/file.svg" => kit(
        "M15 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V7zM14 2v4a2 2 0 0 0 2 2h4M10 12.5 8 15l2 2.5M14 12.5l2 2.5-2 2.5"
    );
    KIT_EDIT = "kit/edit.svg" => kit(
        "M21.174 6.812a1 1 0 0 0-3.986-3.987L3.842 16.174a2 2 0 0 0-.5.83l-1.321 4.352a.5.5 0 0 0 .623.622l4.353-1.32a2 2 0 0 0 .83-.497zM15 5l4 4"
    );
    KIT_GLOBE = "kit/globe.svg" => kit(
        "M2 12a10 10 0 1 0 20 0a10 10 0 1 0 -20 0M12 2a14.5 14.5 0 0 0 0 20 14.5 14.5 0 0 0 0-20M2 12h20"
    );
    KIT_COPY = "kit/copy.svg" => kit(
        "M10 8h10a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H10a2 2 0 0 1-2-2V10a2 2 0 0 1 2-2zM4 16c-1.1 0-2-.9-2-2V4c0-1.1.9-2 2-2h10c1.1 0 2 .9 2 2"
    );
    KIT_GAUGE = "kit/gauge.svg" => kit("M12 14l4-4M3.34 19a10 10 0 1 1 17.32 0");
    KIT_SUN = "kit/sun.svg" => kit(
        "M8 12a4 4 0 1 0 8 0a4 4 0 1 0 -8 0M12 2v2M12 20v2M4.93 4.93l1.41 1.41M17.66 17.66l1.41 1.41M2 12h2M20 12h2M6.34 17.66l-1.41 1.41M19.07 4.93l-1.41 1.41"
    );
    KIT_MOON = "kit/moon.svg" => kit(
        "M20.985 12.486a9 9 0 1 1-9.473-9.472c.405-.022.617.46.402.803a6 6 0 0 0 8.268 8.268c.344-.215.825-.004.803.401"
    );
    KIT_HELP = "kit/help.svg" => kit(
        "M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0M9.09 9a3 3 0 0 1 5.83 1c0 2-3 3-3 3M12 17h.01"
    );
    KIT_CALENDAR = "kit/calendar.svg" => kit(
        "M8 2v4M16 2v4M5 4h14a2 2 0 0 1 2 2v14a2 2 0 0 1 -2 2h-14a2 2 0 0 1 -2 -2v-14a2 2 0 0 1 2 -2zM3 10h18"
    );
    KIT_CLOCK = "kit/clock.svg" => kit("M3 12a9 9 0 1 0 18 0a9 9 0 1 0 -18 0M12 7v5l3 2");
    KIT_HISTORY = "kit/history.svg" => kit("M3 11a9 9 0 1 1 2.8 6.5M3 4v7h7M12 7v5l3 2");
    KIT_INFO = "kit/info.svg" => kit("M12 2a10 10 0 1 0 0 20a10 10 0 1 0 0-20zM12 16v-4M12 8h.01");
    KIT_MIC = "kit/mic.svg" => kit(
        "M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3zM19 10v2a7 7 0 0 1-14 0v-2M12 19v3"
    );
    KIT_AUDIO = "kit/audio.svg" => kit("M2 10v3M6 6v11M10 3v18M14 8v7M18 5v13M22 10v3");
    KIT_VOLUME = "kit/volume.svg" => kit(
        "M11 4.7a.7.7 0 0 0-1.2-.5L6.4 7.6A1.4 1.4 0 0 1 5.4 8H3a1 1 0 0 0-1 1v6a1 1 0 0 0 1 1h2.4a1.4 1.4 0 0 1 1 .4l3.4 3.4a.7.7 0 0 0 1.2-.5ZM16 9a5 5 0 0 1 0 6M19.4 18.4a9 9 0 0 0 0-12.8"
    );

    // The settings navigation paths use a 1.7-unit stroke.
    SET_USERS = "icons/settings-users.svg" => settings(
        "M16 20v-2a4 4 0 0 0-4-4H7a4 4 0 0 0-4 4v2M9.5 10a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM17 11a3 3 0 0 0 0-6M21 20v-2a4 4 0 0 0-3-3.9"
    );
    SET_PROMPT = "icons/settings-prompt.svg" => settings("m4 5 7 7-7 7M13 19h7");
    SET_CHAT = "icons/settings-chat.svg" => settings("M5 5h14v10H9l-4 4V5Z");
    SET_POOLS = "icons/settings-pools.svg" => settings("m12 3 10 5-10 5L2 8l10-5Zm-10 9 10 5 10-5M2 16l10 5 10-5");
    SET_AGENTS = "icons/settings-agents.svg" => settings(
        "M12 20v2M12 2v2M17 20v2M17 2v2M2 12h2M2 17h2M2 7h2M20 12h2M20 17h2M20 7h2M7 20v2M7 2v2M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM9 8h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H9a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1Z"
    );
    SET_MEMORY = "icons/settings-memory.svg" => settings(
        "M12 3a4 4 0 0 0-4 4v1a4 4 0 0 0-2 7.5A4 4 0 0 0 10 21h2V3Zm0 5h3a3 3 0 0 1 1 5.8V16a3 3 0 0 1-3 3h-1"
    );
    SET_EXTENSIONS = "icons/settings-extensions.svg" => settings("M4 4h6V2h4v2h6v6h2v4h-2v6h-6v2h-4v-2H4v-6H2v-4h2V4Z");
    SET_CONNECTORS = "icons/settings-connectors.svg" => settings("M8 3v5M16 3v5M5 8h14v4a7 7 0 0 1-14 0V8ZM12 19v3");
    SET_HOOKS = "icons/settings-hooks.svg" => settings("m13 2-10 12h8l-1 8 11-12h-8l1-8Z");
    SET_SECURITY = "icons/settings-security.svg" => settings("M12 3l7 3v5c0 4.8-2.8 8-7 10-4.2-2-7-5.2-7-10V6l7-3Zm-3 9 2 2 4-4");
    SET_NETWORK = "icons/settings-network.svg" => settings(
        "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM3 12h18M12 3a18 18 0 0 1 0 18 18 18 0 0 1 0-18Z"
    );
    SET_DATA = "icons/settings-data.svg" => settings(
        "M4 6c0-2 16-2 16 0s-16 2-16 0Zm0 0v6c0 2 16 2 16 0V6M4 12v6c0 2 16 2 16 0v-6"
    );
    SET_BACKUP = "icons/settings-backup.svg" => settings("M4 4h16v16H4V4ZM8 4v6h8V4M8 20v-6h8v6");
    SET_DIAGNOSTICS = "icons/settings-diagnostics.svg" => settings("M2 12h5l3-8 4 16 3-8h5");
}

/// One icon drawn `size` square and tinted `color`, as the web draws its icons.
pub fn icon(path: &'static str, size: Pixels, color: Hsla) -> impl IntoElement {
    svg()
        .path(path)
        .w(size)
        .h(size)
        .flex_none()
        .text_color(color)
}

/// The asset source the app registers, so `svg().path(...)` finds these icons.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        if let Some(value) = path
            .strip_prefix("context/")
            .and_then(|path| path.strip_suffix(".svg"))
        {
            // The ring's two layers, so each takes its own colour: the full track, and the arc
            // for a whole percent.
            let arc = if value == "track" {
                r#"<circle cx="10" cy="10" r="8" fill="none" stroke="black" stroke-width="2"/>"#
                    .to_owned()
            } else if let Ok(percent) = value.parse::<u8>() {
                let circumference = std::f64::consts::TAU * 8.;
                let offset = circumference * (1. - f64::from(percent.min(100)) / 100.);
                format!(
                    r#"<circle cx="10" cy="10" r="8" fill="none" stroke="black" stroke-width="2" stroke-linecap="round" stroke-dasharray="{circumference}" stroke-dashoffset="{offset}" transform="rotate(-90 10 10)"/>"#
                )
            } else {
                return Ok(None);
            };
            return Ok(Some(Cow::Owned(
                format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20">{arc}</svg>"#
                )
                .into_bytes(),
            )));
        }
        if let Some(logo) = provider_logo(path) {
            return Ok(Some(Cow::Borrowed(logo.as_bytes())));
        }
        Ok(named_icon(path).map(|svg| Cow::Owned(svg.into_bytes())))
    }

    fn list(&self, _path: &str) -> Result<Vec<SharedString>> {
        Ok(Vec::new())
    }
}

/// A provider's logo, served under `providers/<id>.svg` from the provider's own adapter.
fn provider_logo(path: &str) -> Option<&'static str> {
    let id = path.strip_prefix("providers/")?.strip_suffix(".svg")?;
    find_provider(id).map(|provider| provider.logo_svg)
}

fn outline(shapes: &str) -> String {
    svg_markup(shapes, "2")
}
fn raw(markup: &str) -> String {
    markup.to_owned()
}

fn transcript(shapes: &str) -> String {
    svg_markup(shapes, "1.65")
}

fn sidebar(shapes: &str) -> String {
    svg_markup(shapes, "1.5")
}

fn kit(path: &str) -> String {
    sidebar(&format!(r#"<path d="{path}"/>"#))
}

fn settings(path: &str) -> String {
    svg_markup(&format!(r#"<path d="{path}"/>"#), "1.7")
}

/// GPUI paints the icon's alpha with the element's text color.
fn svg_markup(shapes: &str, stroke: &str) -> String {
    format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="black" stroke-width="{stroke}" stroke-linecap="round" stroke-linejoin="round">{shapes}</svg>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_named_icon_loads() {
        for &path in NAMED_ICONS {
            let svg = Assets.load(path).unwrap().expect("the icon is defined");
            let svg = std::str::from_utf8(&svg).unwrap();
            assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"), "{path}");
            if path.starts_with("sidebar/") || path.starts_with("kit/") {
                assert!(svg.contains(r#"stroke-width="1.5""#), "{path}");
            }
        }
        for path in [
            "icons/missing.svg",
            "sidebar/missing.svg",
            "kit/missing.svg",
        ] {
            assert!(Assets.load(path).unwrap().is_none(), "{path}");
        }
    }
}
