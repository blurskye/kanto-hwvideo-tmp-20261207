//! Shared settings controls: dialogs, switches, actions and select rows.
#[cfg(test)]
#[path = "settings/modal_tests.rs"]
mod modal_tests;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;

/// Settings editors share the existing focus trap and restore their opener.
/// Keep this mounted when closed so inputs retain their native Undo history.
#[component]
pub(crate) fn SettingsModal(
    title: String,
    open: bool,
    #[props(default)] compact: bool,
    #[props(default)] large: bool,
    /// Keeps one height whatever the content, so switching choices inside doesn't resize it.
    #[props(default)]
    fixed: bool,
    #[props(default)] subtitle: String,
    #[props(default)] hide_close: bool,
    #[props(default)] close_disabled: bool,
    #[props(default)] footer: Option<Element>,
    #[props(default)] tabs: Option<Element>,
    /// Controls in the header, before the close button: a version, an On switch, a menu.
    #[props(default)]
    head_end: Option<Element>,
    #[props(default)] head_start: Option<Element>,
    #[props(default)] fullscreen: bool,
    on_close: EventHandler<()>,
    children: Element,
) -> Element {
    crate::features::back::use_back_handler(move || {
        if !open {
            return false;
        }
        if !close_disabled {
            on_close.call(());
        }
        true
    });
    rsx! {
        Div {
            class: "settings-modal-backdrop",
            "data-compact": compact,
            hidden: !open,
            inert: (!open).then_some(""),
            onclick: move |_| on_close.call(()),
            onkeydown: move |event: KeyboardEvent| {
                if event.key() == Key::Escape && !event.is_composing() {
                    event.prevent_default();
                    event.stop_propagation();
                    on_close.call(());
                }
            },
            Div {
                class: "settings-modal",
                "data-large": large,
                "data-fixed": fixed,
                "data-fullscreen": fullscreen,
                role: "dialog",
                aria_modal: if open { "true" } else { "false" },
                aria_label: title.clone(),
                tabindex: "-1",
                onclick: move |event: MouseEvent| event.stop_propagation(),
                header { class: "settings-modal-head",
                    if let Some(head_start) = head_start { {head_start} }
                    div { h2 { "{title}" } if !subtitle.is_empty() { p { "{subtitle}" } } }
                    if let Some(head_end) = head_end { {head_end} }
                    if !hide_close { Button { class: "settings-modal-close", aria_label: "Close", disabled: close_disabled, onclick: move |_| on_close.call(()),
                        svg { view_box: "0 0 24 24", style: crate::components::shared::icons::OUTLINE_ICON_STYLE, path { d: "m6 6 12 12M18 6 6 18" } }
                    }
                    }
                }
                if let Some(tabs) = tabs { {tabs} }
                Div { class: "settings-modal-body", {children} }
                if let Some(footer) = footer { Div { class: "settings-modal-foot", {footer} } }
            }
        }
    }
}

/// Arrow keys move between editor tabs; Tab continues into the selected panel.
#[component]
pub(crate) fn SettingsEditorTabs(
    labels: Vec<String>,
    selected: String,
    onchange: EventHandler<String>,
) -> Element {
    let count = labels.len();
    let mut nodes = use_signal(|| vec![None::<std::rc::Rc<MountedData>>; count]);
    rsx! {
        div { class: "settings-modal-tabs", role: "tablist", aria_label: "Editor sections",
            for (index, label) in labels.iter().enumerate() {
                button {
                    key: "{label}", r#type: "button", role: "tab",
                    aria_selected: (selected == *label).to_string(),
                    tabindex: if selected == *label { "0" } else { "-1" },
                    onmounted: move |event| nodes.write()[index] = Some(event.data()),
                    onclick: { let label = label.clone(); move |_| onchange.call(label.clone()) },
                    onkeydown: { let labels = labels.clone(); move |event: KeyboardEvent| {
                        let Some(next) = editor_tab_index(index, count, &event.key()) else { return; };
                        event.prevent_default();
                        event.stop_propagation();
                        onchange.call(labels[next].clone());
                        let node = nodes.peek()[next].clone();
                        if let Some(node) = node { spawn(async move { let _ = node.set_focus(true).await; }); }
                    } },
                    "{label}"
                }
            }
        }
    }
}

fn editor_tab_index(index: usize, count: usize, key: &Key) -> Option<usize> {
    if count == 0 {
        return None;
    }
    match key {
        Key::ArrowRight => Some((index + 1) % count),
        Key::ArrowLeft => Some((index + count - 1) % count),
        Key::Home => Some(0),
        Key::End => Some(count - 1),
        _ => None,
    }
}

#[component]
pub(crate) fn SettingsSwitch(enabled: bool) -> Element {
    rsx! {
        span { class: if enabled { "relative h-[18px] w-8 shrink-0 rounded-full bg-kanto-accent after:absolute after:right-0.5 after:top-0.5 after:size-3.5 after:rounded-full after:bg-kanto-knob after:content-['']" } else { "relative h-[18px] w-8 shrink-0 rounded-full bg-kanto-switch after:absolute after:left-0.5 after:top-0.5 after:size-3.5 after:rounded-full after:bg-kanto-knob after:content-['']" }, aria_hidden: "true" }
    }
}
#[component]
pub(crate) fn SettingsSelectRow(
    label: String,
    hint: String,
    #[props(default = "")] icon: &'static str,
    value: String,
    options: Vec<(String, String)>,
    #[props(default)] disabled: bool,
    #[props(default)] busy: bool,
    #[props(default)] on_mounted: Option<EventHandler<MountedEvent>>,
    onchange: EventHandler<String>,
) -> Element {
    let disabled = busy || disabled || options.is_empty();
    let current_label = options
        .iter()
        .find(|(key, _)| key == &value)
        .map(|(_, label)| label.clone())
        .unwrap_or_else(|| value.clone());
    let searchable = label == "Agent" || label == "Model";
    rsx! {
        label { class: "kanto-setting-row kanto-setting-stack border-b border-kanto-border",
            if !icon.is_empty() { span { class: "settings-row-icon", SettingsMenuIcon { name: icon } } }
            Div { class: "min-w-0 flex-1",
                Div { class: "text-[13px] font-medium text-kanto-primary", "{label}" }
                Div { class: "mt-0.5 max-w-[52ch] text-[11px] leading-[1.45] text-kanto-muted", "{hint}" }
            }
            Div { class: "w-[290px] max-w-[44%] shrink-0 max-[620px]:w-full max-[620px]:max-w-none",
                if disabled {
                    span { class: "flex min-h-[42px] items-center rounded-lg border border-kanto-border bg-kanto-input px-3.5 text-xs text-kanto-muted max-[760px]:min-h-11", if current_label.is_empty() { "Not configured" } else { "{current_label}" } }
                } else {
                    Dropdown {
                        value,
                        options: options.into_iter().map(|(value, label)| DropdownOption { value, label }).collect(),
                        aria_label: label,
                        class: "inline-dropdown".to_owned(),
                        searchable,
                        on_mounted,
                        on_change: move |value| onchange.call(value),
                    }
                }
            }
        }
    }
}
pub(crate) fn settings_match(query: &str, haystack: &str) -> bool {
    let haystack = haystack.to_lowercase();
    query
        .split_whitespace()
        .all(|word| haystack.contains(&word.to_lowercase()))
}
#[cfg(test)]
pub(crate) fn settings_group_matches(query: &str, items: &[&str]) -> bool {
    items.iter().any(|item| settings_match(query, item))
}

#[component]
pub(crate) fn SettingsInfoRow(label: String, hint: String, value: String) -> Element {
    rsx! {
        Div { class: "settings-info-row kanto-setting-row border-b border-kanto-border max-[620px]:items-start",
            Div { class: "min-w-0 flex-1",
                Div { class: "text-[13px] font-medium text-kanto-primary", "{label}" }
                Div { class: "mt-0.5 max-w-[58ch] text-[11px] leading-[1.45] text-kanto-muted", "{hint}" }
            }
            span { class: "max-w-[50%] shrink-0 break-all pt-0.5 text-right text-xs text-kanto-secondary max-[620px]:max-w-[38%]", "{value}" }
        }
    }
}

pub(crate) fn restore_settings_focus(element: Option<MountedEvent>) {
    let Some(element) = element else {
        return;
    };
    crate::primitives::focus::current().restore_element(element);
}

#[component]
pub(crate) fn SettingsBackButton(
    label: &'static str,
    on_back: EventHandler<()>,
    #[props(default)] id: Option<&'static str>,
    #[props(default)] title: Option<&'static str>,
) -> Element {
    let back = rsx! { Button { id, class: "settings-back-button native-settings-back", aria_label: label,
    onclick: move |_| on_back.call(()), SettingsBackIcon {} } };
    if let Some(title) = title {
        rsx! { header { class: "native-settings-topbar", {back} h1 { "{title}" } } }
    } else {
        back
    }
}

#[component]
pub(crate) fn SettingsBackIcon() -> Element {
    rsx! { svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, view_box: "0 0 24 24", path { d: "M19 12H5m7 7-7-7 7-7" } } }
}
#[component]
pub(crate) fn SettingsMenuIcon(name: &'static str) -> Element {
    let path = match name {
        "add" => "M12 5v14M5 12h14",
        "sun" => "M12 2v2M12 20v2M2 12h2M20 12h2M5 5l1.5 1.5M17.5 17.5 19 19M5 19l1.5-1.5M17.5 6.5 19 5M16 12a4 4 0 1 1-8 0 4 4 0 0 1 8 0Z",
        "moon" => "M20 15.5A9 9 0 0 1 8.5 4 9 9 0 1 0 20 15.5Z",
        "general" => "M4 6h16M8 12h12M4 18h16M8 4v4M16 10v4M8 16v4",
        "chat" => "M5 5h14v10H9l-4 4V5Z",
        "search" => "M21 21l-5-5M18 10a8 8 0 1 1-16 0 8 8 0 0 1 16 0Z",
        "keyboard" => "M3 6h18v12H3V6Zm4 4h.01M11 10h.01M15 10h.01M19 10h.01M7 14h10",
        "notifications" => "M18 8a6 6 0 0 0-12 0c0 7-3 7-3 9h18c0-2-3-2-3-9ZM10 21h4",
        "usage" => "M4 20V4M4 20h16M8 16v-4M12 16V8M16 16V5M20 16v-6",
        "pools" => "m12 3 10 5-10 5L2 8l10-5Zm-10 9 10 5 10-5M2 16l10 5 10-5", 
        "settings" => "m9 3-.7 2.4-2 .9L4 5.7 2 9l1.8 1.7v2.6L2 15l2 3.3 2.3-.6 2 .9L9 21h4l.7-2.4 2-.9 2.3.6 2-3.3-1.8-1.7v-2.6L20 9l-2-3.3-2.3.6-2-.9L13 3H9Zm2 6a3 3 0 1 0 0 6 3 3 0 0 0 0-6", 
        "code" => "m8 5-7 7 7 7m8-14 7 7-7 7", 
        "prompt" => "m4 5 7 7-7 7M13 19h7",
        "monitor" => "M3 4h18v14H3V4ZM12 18v4M8 22h8",
        "globe" => "M21 12a9 9 0 1 1-18 0 9 9 0 0 1 18 0ZM3 12h18M12 3a18 18 0 0 1 0 18 18 18 0 0 1 0-18Z",
        "bolt" => "m13 2-10 12h8l-1 8 11-12h-8l1-8Z",
        "download" => "M12 3v12m-5-5 5 5 5-5M3 15v6h18v-6",
        "folder" => "M3 7V4h6l2 3h10v13H3V7Z",
        "edit" => "m16 3 5 5-13 13-6 1 1-6L16 3Zm-3 3 5 5",
        "checks" => "m2 12 4 4 9-9m-4 9 9-9m-5 13 7-7",
        "check" => "m5 12 4 4L19 6",
        "plus" => "M12 5v14M5 12h14",
        "file-code" => "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Zm0 0v6h6m-10 4-2 3 2 3m4-6 2 3-2 3",
        "puzzle" => "M4 4h5a3 3 0 1 1 6 0h5v5a3 3 0 1 0 0 6v5h-5a3 3 0 1 0-6 0H4v-5a3 3 0 1 1 0-6V4Z",
        "terminal" => "M3 5h18v14H3V5Zm4 4 3 3-3 3M13 15h4",
        "extensions" => "M4 4h6V2h4v2h6v6h2v4h-2v6h-6v2h-4v-2H4v-6H2v-4h2V4Z",
        "skills" => "M5 4h10a4 4 0 0 1 4 4v12H9a4 4 0 0 1-4-4V4Zm0 12a4 4 0 0 1 4-4h10",
        "connectors" => "M8 3v5M16 3v5M5 8h14v4a7 7 0 0 1-14 0V8ZM12 19v3",
        "hooks" => "M6 3v10a6 6 0 0 0 12 0V9l-4 4M18 9l4 4M3 3h6",
        "schedule" => "M8 2v4M16 2v4M3 10h18M3 5h18v16H3V5ZM8 14h3v3H8v-3",
        "secrets" => "M14 4a5 5 0 1 1-4 8L3 19v3h3v-3h3v-3l3-3M17 7h.01",
        "network" => "M8 4h8v5H8V4ZM2 16h6v5H2v-5Zm14 0h6v5h-6v-5ZM12 9v4M5 16v-3h14v3",
        "backup" => "M4 4h16v16H4V4ZM8 4v6h8V4M8 20v-6h8v6",
        "diagnostics" => "M2 12h5l3-8 4 16 3-8h5",
        "panel" => "M3 3h18v18H3V3Zm6 0v18",
        "personalize" => {
            "M12 3l1.4 4.1L17.5 8.5l-4.1 1.4L12 14l-1.4-4.1-4.1-1.4 4.1-1.4L12 3ZM18 15l.8 2.2L21 18l-2.2.8L18 21l-.8-2.2L15 18l2.2-.8L18 15Z"
        }
        "providers" => "M8 2v6m8-6v6M5 8h14v4a7 7 0 0 1-14 0V8Zm7 11v3",
        "agents" => "M12 20v2M12 2v2M17 20v2M17 2v2M2 12h2M2 17h2M2 7h2M20 12h2M20 17h2M20 7h2M7 20v2M7 2v2M6 4h12a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V6a2 2 0 0 1 2-2ZM9 8h6a1 1 0 0 1 1 1v6a1 1 0 0 1-1 1H9a1 1 0 0 1-1-1V9a1 1 0 0 1 1-1Z",
        "memory" => {
            "M12 3a4 4 0 0 0-4 4v1a4 4 0 0 0-2 7.5A4 4 0 0 0 10 21h2V3Zm0 5h3a3 3 0 0 1 1 5.8V16a3 3 0 0 1-3 3h-1"
        }
        "tools" => "M14.7 6.3a4 4 0 0 0-5 5L4 17l3 3 5.7-5.7a4 4 0 0 0 5-5l-2.4 2.4-3-3 2.4-2.4Z",
        "media" => "M3 3h18v18H3V3Zm0 14 6-6 4 4 3-3 5 5M8 7h.01",
        "file" => "M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8Zm0 0v6h6M8 13h8M8 17h6",
        "play" => "m8 4 12 8-12 8V4Z",
        "send" => "m22 2-7 20-4-9L2 9l20-7Zm0 0L11 13",
        "mic" => "M12 2a3 3 0 0 0-3 3v7a3 3 0 0 0 6 0V5a3 3 0 0 0-3-3ZM5 10v2a7 7 0 0 0 14 0v-2M12 19v3M8 22h8",
        "server" => "M4 5h16v6H4V5Zm0 10h16v4H4v-4ZM7 8h.01M7 17h.01",
        "users" => {
            "M16 20v-2a4 4 0 0 0-4-4H7a4 4 0 0 0-4 4v2M9.5 10a4 4 0 1 0 0-8 4 4 0 0 0 0 8ZM17 11a3 3 0 0 0 0-6M21 20v-2a4 4 0 0 0-3-3.9"
        }
        "storage" | "data" => "M4 6c0-2 16-2 16 0s-16 2-16 0Zm0 0v6c0 2 16 2 16 0V6M4 12v6c0 2 16 2 16 0v-6",
        "files" => "M3 7V4h6l2 3h10v13H3V7Z",
        "security" => "M12 3l7 3v5c0 4.8-2.8 8-7 10-4.2-2-7-5.2-7-10V6l7-3Zm-3 9 2 2 4-4",
        _ => "M12 22a10 10 0 1 0 0-20 10 10 0 0 0 0 20Zm0-11v6M12 7h.01",
    };
    rsx! { svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, view_box: "0 0 24 24", "data-settings-icon": name, path { d: path } } }
}
#[component]
pub(crate) fn SettingsChevronIcon() -> Element {
    rsx! { svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, view_box: "0 0 24 24", path { d: "m9 18 6-6-6-6" } } }
}
pub(crate) use crate::features::settings::defaults::{
    empty_runtime_selection, persist_settings_runtime,
};
pub(crate) fn model_picker_value(provider_id: &str, model_id: &str) -> String {
    serde_json::to_string(&(provider_id, model_id)).unwrap_or_default()
}

pub(crate) fn parse_model_picker_value(value: &str) -> Option<(String, String)> {
    let (provider, model): (String, String) = serde_json::from_str(value).ok()?;
    (!provider.is_empty() && !model.is_empty()).then_some((provider, model))
}

/// The catalog models of the signed-in accounts as picker rows, "Model · Provider".
pub(crate) fn catalog_model_options(app: &crate::models::AppState) -> Vec<DropdownOption> {
    app.model_catalogs()
        .into_iter()
        .flat_map(|(provider, models)| {
            let label = kanto_contracts::providers::inventory::find_provider(&provider)
                .map(|p| p.label)
                .unwrap_or(&provider)
                .to_owned();
            models.into_iter().map(move |model| DropdownOption {
                value: model_picker_value(&provider, &model.id),
                label: format!("{} · {}", model.label, label),
            })
        })
        .collect()
}
pub(crate) use crate::features::settings::catalog::SettingsTab;
