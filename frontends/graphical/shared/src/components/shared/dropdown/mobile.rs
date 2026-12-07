//! Root-layer compact pickers escape clipped settings groups and editor transforms.
//! Only tapping Search opens the keyboard; opening a picker focuses Close instead.
use super::{command_option_parts, trigger_label, DropdownOption};
use crate::primitives::controls::{Button, Div, Header, Input, Section};
use dioxus::prelude::*;

#[derive(Clone, Copy)]
pub(crate) struct Pickers(Signal<Option<Request>>);

#[derive(Clone, PartialEq)]
struct Request {
    owner: ScopeId,
    value: String,
    options: Vec<DropdownOption>,
    label: String,
    searchable: bool,
    on_change: EventHandler<String>,
}

pub(crate) fn provide() {
    use_context_provider(|| Pickers(Signal::new(None)));
}

#[component]
pub(super) fn Trigger(
    value: String,
    options: Vec<DropdownOption>,
    aria_label: String,
    searchable: bool,
    on_mounted: Option<EventHandler<MountedEvent>>,
    placeholder: Option<String>,
    disabled: bool,
    busy: bool,
    row: Option<String>,
    row_icon: Option<String>,
    row_meta: Option<String>,
    on_change: EventHandler<String>,
) -> Element {
    let mut pickers = use_context::<Pickers>();
    let owner = dioxus::core::current_scope_id();
    let request = Request {
        owner,
        value: value.clone(),
        options: options.clone(),
        label: aria_label.clone(),
        searchable,
        on_change,
    };
    let updated = request.clone();
    // Catalog changes and disabled/unmounted editors must not leave a stale choice.
    use_effect(use_reactive!(|(updated, disabled)| {
        let replace = pickers
            .0
            .peek()
            .as_ref()
            .is_some_and(|old| old.owner == owner && (disabled || old != &updated));
        if replace {
            pickers.0.set((!disabled).then_some(updated));
        }
    }));
    use_drop(move || {
        let owns = pickers
            .0
            .try_peek()
            .ok()
            .is_some_and(|slot| slot.as_ref().is_some_and(|old| old.owner == owner));
        if owns {
            pickers.0.set(None);
        }
    });
    let expanded = pickers
        .0
        .read()
        .as_ref()
        .is_some_and(|old| old.owner == owner);
    let selected = options
        .iter()
        .find(|option| option.value == value)
        .map(|option| trigger_label(&option.label, &aria_label))
        .unwrap_or_else(|| {
            if value.is_empty() {
                placeholder.unwrap_or_else(|| "Select…".to_owned())
            } else {
                "Unavailable".to_owned()
            }
        });
    if let Some(title) = row {
        use crate::features::settings::kit::SkIcon;
        let class = if disabled {
            "sk-row valued"
        } else {
            "sk-row clickable valued"
        };
        return rsx! {
            Div { class,
                Button { class: "sk-row-main", r#type: "button", aria_label, aria_haspopup: "dialog", aria_expanded: expanded && !disabled,
                    disabled, aria_busy: busy,
                    onmounted: move |event| { if let Some(handler) = on_mounted { handler.call(event); } },
                    onclick: move |event: MouseEvent| { event.stop_propagation(); pickers.0.set(Some(request.clone())); },
                    if let Some(icon) = row_icon { span { class: "sk-row-icon", SkIcon { name: icon, size: 16 } } }
                    span { class: "sk-row-text",
                        span { class: "sk-row-title", "{title}" }
                        if let Some(meta) = row_meta { span { class: "sk-row-meta", "{meta}" } }
                    }
                    span { class: "sk-row-value", title: selected.clone(), "{selected}" }
                }
                span { class: "sk-chevron", aria_hidden: "true", SkIcon { name: "right", size: 15 } }
            }
        };
    }
    rsx! {
        Button {
            class: "mobile-picker-trigger", r#type: "button", aria_label, aria_haspopup: "dialog", aria_expanded: expanded && !disabled,
            disabled, aria_busy: busy,
            onmounted: move |event| { if let Some(handler) = on_mounted { handler.call(event); } },
            onclick: move |event: MouseEvent| { event.stop_propagation(); pickers.0.set(Some(request.clone())); },
            span { class: "min-w-0 flex-1 break-words", "{selected}" }
            if busy { span { class: "sk-busy-spinner", aria_hidden: "true" } }
            svg { style: super::super::icons::OUTLINE_ICON_STYLE, class: "size-4 shrink-0", view_box: "0 0 24 24", path { d: "m7 10 5 5 5-5" } }
        }
    }
}

#[component]
pub(crate) fn Host() -> Element {
    let pickers = use_context::<Pickers>();
    let request = pickers.0();
    rsx! {
        crate::primitives::motion::Presented { open: request.is_some(),
            if let Some(request) = request { Picker { key: "{request.owner:?}", request } }
        }
    }
}

#[component]
fn Picker(request: Request) -> Element {
    let mut pickers = use_context::<Pickers>();
    let mut query = use_signal(String::new);
    crate::features::back::use_back_handler(move || {
        pickers.0.set(None);
        true
    });
    let needle = query().trim().to_lowercase();
    let options = request
        .options
        .iter()
        .filter(|option| option.label.to_lowercase().contains(&needle))
        .collect::<Vec<_>>();
    let mut group = String::new();
    rsx! {
        Div { class: "mobile-picker-layer mobile-sheet",
            Button { class: "mobile-picker-backdrop", r#type: "button", tabindex: "-1", aria_hidden: "true",
                onclick: move |_| pickers.0.set(None) }
            Section { class: "mobile-picker-panel", role: "dialog", aria_modal: "true", aria_label: "{request.label} picker",
                onkeydown: move |event: KeyboardEvent| if event.key() == Key::Escape {
                    event.prevent_default(); event.stop_propagation(); pickers.0.set(None);
                },
                Header { class: "mobile-picker-heading",
                    h2 { class: "m-0 min-w-0 flex-1 text-base font-semibold", "{request.label}" }
                    Button { class: "kanto-button bg-transparent", r#type: "button", aria_label: "Close {request.label} picker", autofocus: true,
                        onmounted: move |event| crate::primitives::focus::current().restore_element(event),
                        onclick: move |_| pickers.0.set(None), "Close" }
                }
                if request.searchable {
                    Div { class: "px-4 pb-3",
                        Input { class: "kanto-field", r#type: "search", aria_label: "Search {request.label}", placeholder: "Search…",
                            value: query(), oninput: move |event: FormEvent| query.set(event.value()) }
                    }
                }
                Div { class: "mobile-picker-options", role: "listbox", aria_label: request.label.clone(),
                    for option in options.iter() {
                        {
                            let (provider, display) = command_option_parts(&option.label, &request.label);
                            let heading = request.searchable && group != provider;
                            group = provider.clone();
                            let value = option.value.clone();
                            let selected = request.value == value;
                            rsx! {
                                Fragment { key: "{value}",
                                if heading { Div { class: "px-3 pb-1 pt-3 text-xs text-kanto-muted", "{provider}" } }
                                Button { class: "mobile-picker-option", r#type: "button", role: "option", aria_selected: selected,
                                    onclick: move |_| {
                                        // Close before the caller mutates/navigates, never select on dismissal.
                                        pickers.0.set(None);
                                        request.on_change.call(value.clone());
                                    },
                                    span { class: "min-w-0 flex-1 break-words", "{display}" }
                                    // The check alone, as the mock's phone picker; aria-selected says it.
                                    if selected { span { class: "shrink-0", crate::components::shared::icons::LineIcon { size: 16, path { d: "M20 6 9 17l-5-5" } } } }
                                }
                                }
                            }
                        }
                    }
                    if options.is_empty() { p { class: "p-3 text-sm text-kanto-muted", role: "status", "No options found." } }
                }
            }
        }
    }
}
