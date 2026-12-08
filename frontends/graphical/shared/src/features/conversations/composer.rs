use crate::primitives::controls::{Button, Div, Input};
use dioxus::prelude::*;

use crate::features::provider_catalog::state::RuntimePickerView as RuntimePickerKind;

pub(crate) mod access;
pub(crate) mod context;
pub(crate) mod dictation;
pub(crate) mod layout;
pub(crate) mod place;
pub(crate) mod runtime;
pub(crate) mod slash;

#[derive(Clone, PartialEq)]
pub(crate) struct RuntimePickerOption {
    pub value: String,
    pub provider_id: Option<String>,
    pub label: String,
    pub detail: String,
    pub notice: Option<String>,
    /// The heading for lists not grouped by provider, such as Worktrees and Branches.
    pub group: Option<&'static str>,
}

struct VisibleRuntimeOption {
    value: String,
    label: String,
    detail: String,
    group: String,
    shortcut: String,
    starts_group: bool,
    notice: Option<String>,
}

#[component]
pub(crate) fn RuntimePicker(
    kind: RuntimePickerKind,
    label: String,
    aria_label: String,
    open: bool,
    disabled: bool,
    options: Vec<RuntimePickerOption>,
    selected_value: String,
    on_toggle: EventHandler<()>,
    on_close: EventHandler<()>,
    on_select: EventHandler<String>,
    #[props(default)] selection_disabled: bool,
    /// Hide the trigger (mobile shows the value in its own sheet) while keeping
    /// the menu; the hidden-trigger menu becomes a centered mobile sheet.
    #[props(default = true)]
    trigger: bool,
    #[props(default = VNode::empty())] footer: Element,
    /// A muted note after the trigger label; the worktree trigger uses it to
    /// say the chat writes in its own worktree.
    #[props(default)]
    trigger_note: Option<String>,
    /// A settings row's picker (a pool account's model, a summary model):
    /// the same trigger and search menu, opening downward with every choice.
    #[props(default)]
    field: bool,
) -> Element {
    let wide = crate::routes::use_wide_layout();
    let mut query = use_signal(String::new);
    let mut highlighted_index = use_signal(|| 0_usize);
    let mut composing = use_signal(|| false);
    let mut trigger_element = use_signal(|| None::<MountedEvent>);
    use_effect(use_reactive!(|open| {
        if !open {
            composing.set(false);
        }
    }));
    let searchable = matches!(
        kind,
        RuntimePickerKind::Project
            | RuntimePickerKind::Agent
            | RuntimePickerKind::Model
            | RuntimePickerKind::Worktree
    );
    let trigger_label = if kind == RuntimePickerKind::Project && !wide {
        format!("Project: {label}")
    } else {
        label.clone()
    };
    let needle = if open {
        query().trim().to_lowercase()
    } else {
        String::new()
    };
    let mut previous_group = String::new();
    let initial_last = options.len().min(10).saturating_sub(1);
    let visible_options = options
        .into_iter()
        .take_while(|_| open)
        .filter(|option| {
            needle.is_empty()
                || option.label.to_lowercase().contains(&needle)
                || option.detail.to_lowercase().contains(&needle)
        })
        .take(if field || kind == RuntimePickerKind::Worktree {
            usize::MAX
        } else {
            10
        })
        .map(|option| {
            let (group, shortcut) = runtime_option_metadata(kind, &option.detail);
            let group = option.group.map_or(group, str::to_owned);
            let starts_group = group != previous_group;
            previous_group.clone_from(&group);
            VisibleRuntimeOption {
                value: option.value,
                label: option.label,
                detail: option.detail,
                group,
                shortcut,
                starts_group,
                notice: option.notice,
            }
        })
        .collect::<Vec<_>>();
    let has_visible_options = !visible_options.is_empty();
    let highlighted = highlighted_index().min(visible_options.len().saturating_sub(1));
    let visible_options = std::rc::Rc::new(visible_options);
    let keyboard_options = visible_options.clone();
    let trigger_options = visible_options.clone();
    let (root_class, menu_class, heading) = match kind {
        RuntimePickerKind::Project => (
            "composer-picker composer-picker-project",
            "dropdown-menu-up absolute bottom-[calc(100%+5px)] left-0 z-30 w-[360px] max-w-[calc(100vw-48px)] origin-bottom-left overflow-hidden rounded-xl border border-kanto-border bg-kanto-panel p-1.5 text-kanto-primary shadow-[0_18px_50px_rgb(0_0_0/.22)]",
            "Project",
        ),
        RuntimePickerKind::Agent => (
            "composer-picker",
            "dropdown-menu-up absolute bottom-[calc(100%+5px)] right-0 z-30 w-[360px] max-w-[calc(100vw-24px)] max-[1000px]:w-[210px] origin-bottom-right overflow-hidden rounded-xl border border-kanto-border bg-kanto-panel p-1.5 text-kanto-primary shadow-[0_18px_50px_rgb(0_0_0/.22)]",
            "Agent",
        ),
        RuntimePickerKind::Model => (
            "composer-picker composer-picker-model",
            "dropdown-menu-up absolute bottom-[calc(100%+5px)] right-0 z-30 w-[400px] max-w-[calc(100vw-24px)] max-[1000px]:w-[210px] origin-bottom-right overflow-hidden rounded-xl border border-kanto-border bg-kanto-panel p-1.5 text-kanto-primary shadow-[0_18px_50px_rgb(0_0_0/.22)]",
            "Model",
        ),
        RuntimePickerKind::Variant => (
            "composer-picker",
            "dropdown-menu-up absolute bottom-[calc(100%+4px)] right-0 z-30 max-h-[min(280px,calc(var(--kanto-viewport-height,_100dvh)_-_160px))] w-[220px] max-[1000px]:w-[210px] origin-bottom-right overflow-y-auto rounded-md border border-kanto-border bg-kanto-panel p-1 text-kanto-primary shadow-[0_12px_38px_rgb(0_0_0/.20)]",
            "Thinking variant",
        ),
        RuntimePickerKind::Speed => (
            "composer-picker",
            "dropdown-menu-up absolute bottom-[calc(100%+4px)] right-0 z-30 max-h-[min(280px,calc(var(--kanto-viewport-height,_100dvh)_-_160px))] w-[220px] max-[1000px]:w-[210px] origin-bottom-right overflow-y-auto rounded-md border border-kanto-border bg-kanto-panel p-1 text-kanto-primary shadow-[0_12px_38px_rgb(0_0_0/.20)]",
            "Speed",
        ),
        RuntimePickerKind::Worktree => (
            "composer-picker composer-picker-worktree",
            "dropdown-menu-up absolute bottom-[calc(100%+5px)] right-0 z-30 w-[360px] max-w-[calc(100vw-48px)] origin-bottom-right overflow-hidden rounded-xl border border-kanto-border bg-kanto-panel p-1.5 text-kanto-primary shadow-[0_18px_50px_rgb(0_0_0/.22)]",
            "Worktree",
        ),
    };
    let (root_class, menu_class) = if field {
        ("runtime-field", "runtime-field-menu")
    } else if !trigger {
        (
            "contents",
            "mobile-project-sheet fixed inset-x-2 bottom-[calc(env(safe-area-inset-bottom,0px)+10px)] z-[3300] max-h-[70vh] overflow-y-auto rounded-2xl border border-kanto-border bg-kanto-panel p-1.5 text-kanto-primary shadow-[0_18px_50px_rgb(0_0_0/.35)]",
        )
    } else {
        (root_class, menu_class)
    };
    let search_heading = match kind {
        RuntimePickerKind::Project => "projects",
        RuntimePickerKind::Worktree => "worktrees",
        _ => heading,
    };

    rsx! {
        if field { style { dangerous_inner_html: FIELD_STYLE } }
        Div { class: root_class,
            onkeydown: move |event: KeyboardEvent| {
                if event.is_composing() || composing() { return; }
                if open && event.key() == Key::Escape && event.default_action_enabled() {
                    event.prevent_default();
                    event.stop_propagation();
                    on_close.call(());
                    restore_mounted_focus(trigger_element());
                }
            },
            if open {
                Button {
                    class: "fixed inset-0 z-20 cursor-default border-0 bg-transparent",
                    aria_label: "Close {heading} picker",
                    onclick: move |_| {
                        on_close.call(());
                        restore_mounted_focus(trigger_element());
                    },
                }
            }
            Button {
                class: if !trigger { "hidden" } else if field {
                    "composer-picker-trigger runtime-field-trigger"
                } else if open {
                    "composer-picker-trigger relative z-30 inline-flex h-8 w-full cursor-pointer items-center gap-1.5 rounded-md border border-kanto-border bg-kanto-raised px-2 text-[13px] text-kanto-primary outline-none shadow-[0_0_0_2px_rgb(47_128_237/.10)] focus-visible:border-kanto-accent disabled:cursor-default disabled:opacity-50"
                } else {
                    "composer-picker-trigger relative z-30 inline-flex h-8 w-full cursor-pointer items-center gap-1.5 rounded-md border border-transparent bg-transparent px-2 text-[13px] text-kanto-secondary outline-none transition-[background-color,border-color] duration-150 hover:border-kanto-border hover:bg-kanto-hover hover:text-kanto-primary focus-visible:border-kanto-accent disabled:cursor-default disabled:opacity-50 disabled:hover:bg-transparent"
                },
                r#type: "button",
                title: format!("{aria_label}: {label}"),
                aria_label: aria_label,
                aria_haspopup: if kind == RuntimePickerKind::Project { "dialog" } else { "menu" },
                aria_expanded: open,
                disabled,
                onmounted: move |event: MountedEvent| trigger_element.set(Some(event)),
                onclick: move |event: MouseEvent| {
                    event.stop_propagation();
                    if !open {
                        query.set(String::new());
                        highlighted_index.set(0);
                    }
                    on_toggle.call(());
                },
                onkeydown: move |event: KeyboardEvent| {
                    if event.is_composing() { return; }
                    match event.key() {
                    Key::ArrowDown => {
                        event.prevent_default();
                        if open && !trigger_options.is_empty() {
                            highlighted_index.set(
                                (highlighted_index() + 1).min(trigger_options.len() - 1),
                            );
                        } else if !open {
                            query.set(String::new());
                            highlighted_index.set(0);
                            on_toggle.call(());
                        }
                    }
                    Key::ArrowUp => {
                        event.prevent_default();
                        if open {
                            highlighted_index.set(highlighted_index().saturating_sub(1));
                        } else {
                            query.set(String::new());
                            highlighted_index.set(initial_last);
                            on_toggle.call(());
                        }
                    }
                    Key::Enter if open && !searchable && !selection_disabled => {
                        event.prevent_default();
                        if let Some(option) = trigger_options.get(highlighted_index()) {
                            on_select.call(option.value.clone());
                            restore_mounted_focus(trigger_element());
                        }
                    }
                    _ => {}
                    }
                },
                if kind == RuntimePickerKind::Worktree && trigger_note.is_some() { WorktreeIcon {} }
                else if matches!(kind, RuntimePickerKind::Project | RuntimePickerKind::Worktree) { RuntimeCommandIcon { kind } }
                span { class: "composer-picker-label", "{trigger_label}" }
                if let Some(note) = &trigger_note { span { class: "composer-worktree", "{note}" } }
                svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, class: if open { "size-3 shrink-0 rotate-180 text-kanto-muted transition-transform duration-150" } else { "size-3 shrink-0 text-kanto-muted transition-transform duration-150" }, view_box: "0 0 24 24",
                    path { d: "m7 10 5 5 5-5" }
                }
            }
            if open {
                Div { class: "composer-runtime-menu {menu_class}", role: if matches!(kind, RuntimePickerKind::Project | RuntimePickerKind::Worktree) { "dialog" } else { "menu" }, aria_label: heading,
                    if !searchable { Div { class: "composer-picker-heading px-2 pb-1.5 pt-1 text-[10px] font-medium tracking-[0.03em] text-kanto-muted", "{heading}" } }
                    if searchable {
                        Div { class: "composer-project-search mb-1.5 flex h-10 items-center gap-2 rounded-lg border border-kanto-border bg-kanto-input px-3",
                            svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, class: "pointer-events-none size-4 shrink-0 text-kanto-muted", view_box: "0 0 24 24",
                                circle { cx: "11", cy: "11", r: "7" }
                                path { d: "m20 20-3.4-3.4" }
                            }
                        Input {
                            class: "h-5 min-w-0 flex-1 border-0 bg-transparent p-0 text-[13px] leading-5 text-kanto-primary outline-none placeholder:text-kanto-muted",
                            r#type: "search",
                            aria_label: if kind == RuntimePickerKind::Model { "Search models".to_owned() } else { format!("Search {search_heading}") },
                            placeholder: if kind == RuntimePickerKind::Model { "Search models".to_owned() } else if wide && matches!(kind, RuntimePickerKind::Project | RuntimePickerKind::Worktree) { format!("Search {search_heading}") } else { format!("Search {search_heading}…") },
                            autofocus: true,
                            value: "{query}",
                            oncompositionstart: move |_| composing.set(true),
                            oncompositionend: move |_| composing.set(false),
                            oninput: move |event: FormEvent| {
                                query.set(event.value());
                                highlighted_index.set(0);
                            },
                            onkeydown: move |event: KeyboardEvent| {
                                if event.is_composing() || composing() { return; }
                                let key = event.key();
                                match key {
                                Key::Enter if !selection_disabled && !event.is_auto_repeating() => {
                                    event.prevent_default();
                                    if let Some(option) = keyboard_options.get(highlighted) {
                                        on_select.call(option.value.clone());
                                        restore_mounted_focus(trigger_element());
                                    }
                                }
                                Key::ArrowDown | Key::ArrowUp => {
                                    event.prevent_default();
                                    if keyboard_options.is_empty() { return; }
                                    let index = if key == Key::ArrowDown { (highlighted + 1).min(keyboard_options.len() - 1) } else { highlighted.saturating_sub(1) };
                                    highlighted_index.set(index);
                                }
                                _ => {}
                                }
                            },
                            onclick: move |event: MouseEvent| event.stop_propagation(),
                        }
                        }
                    }
                    Div { class: if searchable { "composer-picker-options min-h-0 overflow-x-hidden overflow-y-auto scroll-py-1" } else { "composer-picker-options min-h-0 overflow-x-hidden overflow-y-auto" },
                        role: if kind == RuntimePickerKind::Project { Some("menu") } else { None }, aria_label: heading,
                    for (index, option) in visible_options.iter().enumerate() {
                        // The key belongs to the first node of the block.
                        Fragment {
                            key: "{option.value}",
                        // The wide project list has no group heading; its rows say enough.
                        if searchable && option.starts_group && !(wide && kind == RuntimePickerKind::Project) {
                            if index > 0 { Div { class: "composer-picker-separator mx-1 my-1 h-px bg-kanto-border" } }
                            Div { class: "composer-picker-group px-2 py-1.5 text-[11px] font-medium text-kanto-muted", "{option.group}" }
                        }
                        Button {
                            "data-highlighted": index == highlighted,
                            class: if index == highlighted {
                                "composer-picker-option flex min-h-9 w-full cursor-default select-none items-center gap-2 rounded-md border-0 bg-kanto-selected px-2 py-1.5 text-left text-kanto-primary outline-none focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-kanto-accent"
                            } else {
                                "composer-picker-option flex min-h-9 w-full cursor-default select-none items-center gap-2 rounded-md border-0 bg-transparent px-2 py-1.5 text-left text-kanto-primary outline-none hover:bg-kanto-hover focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-kanto-accent"
                            },
                            onmouseenter: move |_| highlighted_index.set(index),
                            disabled: selection_disabled,
                            title: option.detail.clone(),
                            r#type: "button",
                            role: "menuitemradio",
                            aria_checked: option.value == selected_value,
                            onclick: { let value = option.value.clone(); move |event: MouseEvent| {
                                event.stop_propagation();
                                on_select.call(value.clone());
                                restore_mounted_focus(trigger_element());
                            } },
                            if searchable && wide && kind == RuntimePickerKind::Project && option.value.is_empty() { NoProjectIcon {} }
                            else if searchable { RuntimeCommandIcon { kind } }
                            span { class: "menu-label min-w-0 flex-1 text-[13px]",
                                span { class: "block truncate", "{option.label}" }
                                if !option.detail.is_empty() && (kind == RuntimePickerKind::Project || (wide && kind == RuntimePickerKind::Worktree)) {
                                    small { class: "block break-words text-[11px] text-kanto-muted", "{option.detail}" }
                                }
                                if let Some(notice) = &option.notice {
                                    span { class: "runtime-option-notice block whitespace-normal text-xs text-kanto-secondary", "{notice}" }
                                }
                            }
                            if !searchable && !option.detail.is_empty() {
                                span { class: "ml-auto min-w-0 break-words text-[11px] text-kanto-muted", "{option.detail}" }
                            } else if option.value == selected_value {
                                svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, class: "size-4 shrink-0 text-kanto-primary", view_box: "0 0 24 24", path { d: "m5 12 4 4L19 6" } }
                            } else if !option.shortcut.is_empty() {
                                span { class: "ml-auto shrink-0 text-[11px] tracking-wide text-kanto-muted", "{option.shortcut}" }
                            }
                        }
                        }
                    }
                    if searchable && !has_visible_options {
                        Div { class: "py-8 text-center text-[13px] text-kanto-muted", "No results found." }
                    }
                    }
                    {footer}
                }
            }
        }
    }
}

#[component]
pub(crate) fn ComposerStyles() -> Element {
    rsx! {
        style { {include_str!("composer/composer.css")} }
        style { {include_str!("composer/runtime.css")} }
    }
}

pub(crate) fn restore_mounted_focus(element: Option<MountedEvent>) {
    if let Some(element) = element {
        crate::primitives::focus::current().restore_element(element);
    }
}

/// The settings-row picker: a bordered pill, its menu dropping below it.
const FIELD_STYLE: &str = ".runtime-field{position:relative;display:inline-flex;min-width:0}\
.runtime-field-trigger{position:relative;display:inline-flex;align-items:center;gap:6px;height:32px;max-width:240px;padding:0 10px;border:1px solid var(--kanto-border);border-radius:6px;background:var(--kanto-raised);color:var(--kanto-text-primary);font-size:13px;cursor:pointer;outline:none}\
.runtime-field-trigger:hover{background:var(--kanto-hover)}\
.runtime-field-trigger:focus-visible{border-color:var(--kanto-accent)}\
.runtime-field-trigger:disabled{cursor:default;opacity:.5}\
.runtime-field-trigger .composer-picker-label{min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}\
.runtime-field-menu{position:absolute;top:calc(100% + 5px);right:0;z-index:40;width:360px;max-width:calc(100vw - 24px);max-height:min(360px,calc(var(--kanto-viewport-height,100dvh) - 120px));overflow-y:auto;padding:6px;border:1px solid var(--kanto-border);border-radius:12px;background:var(--kanto-panel);color:var(--kanto-text-primary);box-shadow:0 18px 50px rgb(0 0 0/.22);text-align:left}";

fn runtime_option_metadata(kind: RuntimePickerKind, detail: &str) -> (String, String) {
    match kind {
        RuntimePickerKind::Model => {
            let mut parts = detail.split(" · ");
            let group = parts.next().unwrap_or("Models").to_owned();
            let shortcut = parts
                .find(|part| part.ends_with(" context"))
                .and_then(|part| part.strip_suffix(" context"))
                .unwrap_or_default()
                .to_owned();
            (group, shortcut)
        }
        RuntimePickerKind::Agent => ("Agents".into(), detail.to_owned()),
        RuntimePickerKind::Project => ("Projects".into(), String::new()),
        RuntimePickerKind::Variant => ("Thinking".into(), String::new()),
        RuntimePickerKind::Speed => ("Speed".into(), String::new()),
        RuntimePickerKind::Worktree => ("Worktrees".into(), String::new()),
    }
}

#[component]
fn RuntimeCommandIcon(kind: RuntimePickerKind) -> Element {
    let path = match kind {
        RuntimePickerKind::Agent => {
            "M16 21v-2a4 4 0 0 0-4-4H7a4 4 0 0 0-4 4v2M9.5 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8"
        }
        RuntimePickerKind::Project => "M3 7h7l2 2h9v10H3V7Z",
        RuntimePickerKind::Worktree => "M6 3v12M18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM18 9a9 9 0 0 1-9 9",
        RuntimePickerKind::Model | RuntimePickerKind::Variant | RuntimePickerKind::Speed => {
            "M9 3h6v3h3v6h-3v3H9v-3H6V6h3V3ZM9 8v2h6V8H9Z"
        }
    };
    rsx! { svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, class: "size-4 shrink-0 text-kanto-muted", view_box: "0 0 24 24", path { d: path } } }
}

/// The empty project row, as the mock's folder-x.
#[component]
fn NoProjectIcon() -> Element {
    rsx! { svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, class: "size-4 shrink-0 text-kanto-muted", view_box: "0 0 24 24",
        path { d: "M20 20a2 2 0 0 0 2-2V8a2 2 0 0 0-2-2h-7.9a2 2 0 0 1-1.69-.9L9.6 3.9A2 2 0 0 0 7.93 3H4a2 2 0 0 0-2 2v13a2 2 0 0 0 2 2ZM9.5 10.5l5 5M14.5 10.5l-5 5" }
    } }
}

/// A forked branch: the chat writes in its own worktree.
#[component]
fn WorktreeIcon() -> Element {
    rsx! { svg { style: crate::components::shared::icons::OUTLINE_ICON_STYLE, class: "size-4 shrink-0 text-kanto-muted", view_box: "0 0 24 24",
        path { d: "M12 21a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM6 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM18 9a3 3 0 1 0 0-6 3 3 0 0 0 0 6ZM18 9v2c0 .6-.4 1-1 1H7c-.6 0-1-.4-1-1V9M12 12v3" }
    } }
}

#[cfg(test)]
mod tests {
    use crate::features::settings_controls::{model_picker_value, parse_model_picker_value};

    #[cfg(feature = "server")]
    #[test]
    fn fast_picker_row_shows_its_usage_notice_before_selection() {
        use super::*;
        fn fixture() -> Element {
            rsx! { RuntimePicker {
                kind: RuntimePickerKind::Model, label: "Fixture", aria_label: "Model",
                open: true, disabled: false, selected_value: "fixture".to_owned(),
                options: vec![
                    RuntimePickerOption { group: None, provider_id: None, value: "fixture".into(), label: "Fixture".into(), detail: "Provider".into(), notice: None },
                    RuntimePickerOption { group: None, provider_id: None, value: "fixture-fast".into(), label: "Fixture (Fast)".into(), detail: "Provider".into(), notice: Some("Fast mode uses more allowance.".into()) },
                ],
                on_toggle: |_| {}, on_close: |_| {}, on_select: |_| {},
            } }
        }
        let mut dom = VirtualDom::new(fixture);
        dom.rebuild_in_place();
        let html = dioxus::ssr::render(&dom);
        assert!(html.contains("Fixture (Fast)"));
        assert!(html.contains("Fast mode uses more allowance."));
        assert_eq!(html.matches("role=\"menuitemradio\"").count(), 2);
        // Pinned Dioxus SSR emits boolean attribute values without quotes.
        assert_eq!(html.matches("aria-checked=true").count(), 1, "{html}");
        assert_eq!(html.matches("aria-checked=false").count(), 1, "{html}");
    }

    #[test]
    fn model_picker_identity_includes_provider() {
        let encoded = model_picker_value("provider-a", "shared/model:id");
        assert_eq!(
            parse_model_picker_value(&encoded),
            Some(("provider-a".into(), "shared/model:id".into()))
        );
    }
}
