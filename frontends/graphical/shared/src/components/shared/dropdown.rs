use crate::primitives::controls::{Button, Div, Input};
use dioxus::prelude::*;
use std::rc::Rc;
pub(crate) mod mobile;

#[derive(Clone, PartialEq)]
pub(crate) struct DropdownOption {
    pub(crate) value: String,
    pub(crate) label: String,
}

#[derive(Clone)]
struct VisibleOption {
    value: String,
    display: String,
    group: String,
    starts_group: bool,
}

#[component]
pub(crate) fn Dropdown(
    value: String,
    options: Vec<DropdownOption>,
    aria_label: String,
    #[props(default)] class: String,
    #[props(default)] searchable: bool,
    #[props(default)] on_mounted: Option<EventHandler<MountedEvent>>,
    #[props(default)] disabled: bool,
    #[props(default)] busy: bool,
    /// Shown while nothing is chosen, instead of "Select…".
    #[props(default)]
    placeholder: Option<String>,
    /// Phone only: draw the trigger as a settings value row with this title
    /// (and icon), the chosen value and a chevron on its right.
    #[props(default)]
    row: Option<String>,
    #[props(default)] row_icon: Option<String>,
    /// Phone only: the row's muted line under its title.
    #[props(default)]
    row_meta: Option<String>,
    on_change: EventHandler<String>,
) -> Element {
    let layout = crate::routes::use_adaptive_layout();
    let has_host = try_consume_context::<mobile::Pickers>().is_some();
    if layout() == crate::routes::AdaptiveLayout::Mobile && has_host {
        rsx! { mobile::Trigger { value, options, aria_label, searchable, on_mounted, placeholder, disabled, busy, row, row_icon, row_meta, on_change } }
    } else {
        rsx! { DesktopDropdown { value, options: Rc::new(options), aria_label, class, searchable, on_mounted, placeholder, disabled, busy, on_change } }
    }
}

#[component]
pub(crate) fn DesktopDropdown(
    value: String,
    options: Rc<Vec<DropdownOption>>,
    #[props(default)] unavailable_label: Option<String>,
    aria_label: String,
    #[props(default)] class: String,
    #[props(default)] searchable: bool,
    #[props(default)] on_mounted: Option<EventHandler<MountedEvent>>,
    #[props(default)] placeholder: Option<String>,
    #[props(default)] disabled: bool,
    #[props(default)] busy: bool,
    on_change: EventHandler<String>,
) -> Element {
    let mut open = use_signal(|| false);
    let mut query = use_signal(String::new);
    let mut highlighted_index = use_signal(|| 0_usize);
    let mut trigger_element = use_signal(|| None::<MountedEvent>);
    let selected_label = options
        .iter()
        .find(|option| option.value == value)
        .map(|option| trigger_label(&option.label, &aria_label))
        .unwrap_or_else(|| {
            if value.is_empty() {
                placeholder.clone().unwrap_or_else(|| "Select…".to_owned())
            } else {
                unavailable_label.unwrap_or_else(|| "Unavailable".to_owned())
            }
        });
    let selected_index = options
        .iter()
        .position(|option| option.value == value)
        .unwrap_or(0);
    let expanded = open() && !disabled;
    let options = if expanded {
        let needle = query().trim().to_lowercase();
        let mut previous_group = String::new();
        options
            .iter()
            .filter(|option| needle.is_empty() || option.label.to_lowercase().contains(&needle))
            .map(|option| {
                let (group, display) = command_option_parts(&option.label, &aria_label);
                let starts_group = group != previous_group;
                previous_group.clone_from(&group);
                VisibleOption {
                    value: option.value.clone(),
                    display,
                    group,
                    starts_group,
                }
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let has_options = !options.is_empty();
    let keyboard_options = options.clone();
    let trigger_options = options.clone();
    let root_class = if class.contains("inline-dropdown") {
        "relative w-full max-w-80"
    } else {
        "relative w-full"
    };
    let popup_class = if searchable && aria_label.to_lowercase().contains("provider") {
        "dropdown-menu-in kanto-dropdown absolute inset-x-0 top-[calc(100%+5px)] z-[100] origin-top-left"
    } else if searchable {
        "dropdown-menu-in kanto-dropdown absolute right-0 top-[calc(100%+5px)] z-[100] w-[340px] max-w-[calc(100vw-24px)] origin-top-right"
    } else {
        "dropdown-menu-in kanto-dropdown absolute right-0 top-[calc(100%+5px)] z-[100] min-w-full w-max max-w-[min(28rem,calc(100vw-24px))] origin-top-right"
    };
    let search_placeholder = format!("Search {}…", aria_label.to_lowercase());

    rsx! {
        Div { class: root_class,
            if expanded {
                Button {
                    class: "fixed inset-0 z-[80] cursor-default border-0 bg-transparent",
                    r#type: "button",
                    tabindex: "-1",
                    aria_label: "Close dropdown",
                    onclick: move |_| {
                        open.set(false);
                        restore_mounted_focus(trigger_element());
                    },
                }
            }
            Button {
                class: if open() {
                    "relative z-[90] inline-flex min-h-8 w-full cursor-pointer items-center justify-between gap-2 rounded-md border border-kanto-accent bg-kanto-hover px-2 py-1 text-left text-[13px] font-normal text-kanto-primary max-[760px]:min-h-11"
                } else {
                    "relative z-[90] inline-flex min-h-8 w-full cursor-pointer items-center justify-between gap-2 rounded-md border border-kanto-border bg-transparent px-2 py-1 text-left text-[13px] font-normal text-kanto-primary hover:bg-kanto-hover max-[760px]:min-h-11"
                },
                r#type: "button",
                aria_label: aria_label.clone(),
                aria_haspopup: "listbox",
                aria_expanded: expanded,
                disabled,
                aria_busy: busy,
                onmounted: move |event: MountedEvent| {
                    trigger_element.set(Some(event.clone()));
                    if let Some(on_mounted) = on_mounted {
                        on_mounted.call(event);
                    }
                },
                onclick: move |event: MouseEvent| {
                    event.stop_propagation();
                    if !open() {
                        query.set(String::new());
                        highlighted_index.set(selected_index);
                    }
                    open.set(!open());
                },
                onkeydown: move |event: KeyboardEvent| match event.key() {
                    Key::ArrowDown => {
                        event.prevent_default();
                        if open() && !trigger_options.is_empty() {
                            highlighted_index.set((highlighted_index() + 1).min(trigger_options.len() - 1));
                        } else if !open() {
                            query.set(String::new());
                            highlighted_index.set(selected_index);
                            open.set(true);
                        }
                    }
                    Key::ArrowUp => {
                        event.prevent_default();
                        if open() {
                            highlighted_index.set(highlighted_index().saturating_sub(1));
                        } else {
                            query.set(String::new());
                            highlighted_index.set(selected_index);
                            open.set(true);
                        }
                    }
                    Key::Enter if open() && !searchable => {
                        event.prevent_default();
                        if let Some(option) = trigger_options.get(highlighted_index()) {
                            on_change.call(option.value.clone());
                            open.set(false);
                            restore_mounted_focus(trigger_element());
                        }
                    }
                    Key::Escape if open() => {
                        event.prevent_default();
                        event.stop_propagation();
                        open.set(false);
                        restore_mounted_focus(trigger_element());
                    }
                    _ => {}
                },
                span { class: "min-w-0 flex-1 truncate", "{selected_label}" }
                if busy { span { class: "sk-busy-spinner", aria_hidden: "true" } }
                svg { style: super::icons::OUTLINE_ICON_STYLE, class: if open() { "size-3.5 shrink-0 rotate-180 text-kanto-muted transition-transform duration-150" } else { "size-3.5 shrink-0 text-kanto-muted transition-transform duration-150" }, view_box: "0 0 24 24",
                    path { d: "m7 10 5 5 5-5" }
                }
            }
            if expanded {
                Div { class: popup_class, role: "listbox", aria_label: aria_label.clone(),
                    if searchable {
                        Div { class: "relative mb-1.5",
                            svg { style: super::icons::OUTLINE_ICON_STYLE, class: "pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-kanto-muted", view_box: "0 0 24 24",
                                circle { cx: "11", cy: "11", r: "7" }
                                path { d: "m20 20-3.4-3.4" }
                            }
                            Input {
                                class: "kanto-dropdown-search",
                                r#type: "search",
                                aria_label: "Search options",
                                placeholder: search_placeholder,
                                autofocus: true,
                                value: "{query}",
                                oninput: move |event: FormEvent| {
                                    query.set(event.value());
                                    highlighted_index.set(0);
                                },
                                onkeydown: move |event: KeyboardEvent| match event.key() {
                                    Key::Enter => {
                                        event.prevent_default();
                                        if let Some(option) = keyboard_options.get(highlighted_index()) {
                                            on_change.call(option.value.clone());
                                            open.set(false);
                                            restore_mounted_focus(trigger_element());
                                        }
                                    }
                                    Key::ArrowDown => {
                                        event.prevent_default();
                                        if !keyboard_options.is_empty() {
                                            highlighted_index.set((highlighted_index() + 1).min(keyboard_options.len() - 1));
                                        }
                                    }
                                    Key::ArrowUp => {
                                        event.prevent_default();
                                        highlighted_index.set(highlighted_index().saturating_sub(1));
                                    }
                                    Key::Escape => {
                                        event.prevent_default();
                                        event.stop_propagation();
                                        open.set(false);
                                        restore_mounted_focus(trigger_element());
                                    }
                                    _ => {}
                                },
                                onclick: move |event: MouseEvent| event.stop_propagation(),
                            }
                        }
                    }
                    Div { class: "max-h-[min(330px,calc(var(--kanto-viewport-height,_100dvh)*0.52))] overflow-x-hidden overflow-y-auto scroll-py-1",
                        for (index, option) in options.into_iter().enumerate() {
                            // The key belongs to the first node of the block.
                            Fragment {
                                key: "{option.value}",
                            if searchable && option.starts_group {
                                if index > 0 { Div { class: "mx-1 my-1 h-px bg-kanto-border" } }
                                Div { class: "px-2 py-1.5 text-[11px] font-medium text-kanto-muted", "{option.group}" }
                            }
                            Button {
                                class: "kanto-search-row kanto-dropdown-row",
                                "data-highlighted": index == highlighted_index(),
                                onmouseenter: move |_| highlighted_index.set(index),
                                r#type: "button",
                                role: "option",
                                aria_selected: option.value == value,
                                onclick: { let selected = option.value.clone(); move |event: MouseEvent| {
                                    event.stop_propagation();
                                    on_change.call(selected.clone());
                                    open.set(false);
                                    restore_mounted_focus(trigger_element());
                                } },
                                if searchable { CommandOptionIcon { kind: aria_label.clone() } }
                                span { class: "min-w-0 flex-1 truncate", "{option.display}" }
                                if option.value == value {
                                    svg { style: super::icons::OUTLINE_ICON_STYLE, class: "size-4 shrink-0 text-kanto-primary", view_box: "0 0 24 24", path { d: "m5 12 4 4L19 6" } }
                                }
                            }
                            }
                        }
                        if searchable && !has_options {
                            Div { class: "kanto-search-empty", "No results found." }
                        }
                    }
                }
            }
        }
    }
}

fn restore_mounted_focus(element: Option<MountedEvent>) {
    if let Some(element) = element {
        crate::primitives::focus::current().restore_element(element);
    }
}

/// What a closed picker shows: a model alone, as the mock's model picker does
/// ("Ridge 14B"); its provider is the group it is listed under when open.
fn trigger_label(label: &str, aria_label: &str) -> String {
    command_option_parts(label, aria_label).1
}

fn command_option_parts(label: &str, aria_label: &str) -> (String, String) {
    if aria_label.to_lowercase().contains("model") {
        if let Some((model, provider)) = label.split_once(" · ") {
            return (provider.to_owned(), model.to_owned());
        }
    }
    let group = if aria_label.to_lowercase().contains("agent") {
        "Agents"
    } else if aria_label.to_lowercase().contains("provider") {
        "Providers"
    } else {
        "Options"
    };
    (group.to_owned(), label.to_owned())
}

#[component]
fn CommandOptionIcon(kind: String) -> Element {
    let kind = kind.to_lowercase();
    let path = if kind.contains("agent") {
        "M16 21v-2a4 4 0 0 0-4-4H7a4 4 0 0 0-4 4v2M9.5 11a4 4 0 1 0 0-8 4 4 0 0 0 0 8"
    } else if kind.contains("provider") {
        "M4 7h16v10H4zM8 11h.01M12 11h4"
    } else {
        "M9 3h6v3h3v6h-3v3H9v-3H6V6h3V3ZM9 8v2h6V8H9Z"
    };
    rsx! { svg { style: super::icons::OUTLINE_ICON_STYLE, class: "size-4 shrink-0 text-kanto-muted", view_box: "0 0 24 24", path { d: path } } }
}
