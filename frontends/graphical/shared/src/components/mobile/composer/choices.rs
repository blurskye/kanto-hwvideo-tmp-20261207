//! One bounded, IME-safe searchable choice list for phone composer pages.
use super::drawer::{OPTION, OPTION_SELECTED};
use crate::{
    features::conversations::composer::RuntimePickerOption,
    primitives::controls::{Button, Div, Input},
};
use crate::{features::provider_catalog::pool_picker::use_composer_pool_models, models::AppState};
use dioxus::prelude::*;

fn filtered(options: Vec<RuntimePickerOption>, query: &str) -> Vec<RuntimePickerOption> {
    let needle = query.trim().to_lowercase();
    options
        .into_iter()
        .filter(|option| {
            needle.is_empty()
                || option.label.to_lowercase().contains(&needle)
                || option.detail.to_lowercase().contains(&needle)
                || option.value.to_lowercase().contains(&needle)
        })
        .take(10)
        .collect()
}

#[component]
pub(crate) fn DrawerChoices(
    label: String,
    options: Vec<RuntimePickerOption>,
    selected: String,
    on_select: EventHandler<String>,
    #[props(default)] disabled: bool,
    #[props(default)] pool_app: Option<Signal<AppState>>,
    #[props(default)] on_pool_selected: Option<EventHandler<()>>,
) -> Element {
    let mut query = use_signal(String::new);
    let mut composing = use_signal(|| false);
    let mut highlight = use_signal(|| 0_usize);
    let mut nodes = use_signal(std::collections::BTreeMap::<String, MountedEvent>::new);
    let is_model = label == "Model";
    let (pools, pick_pool) = use_composer_pool_models(pool_app, on_pool_selected);
    let saved_pool = pool_app.and_then(|app| app.read().runtime.model_selection.clone());
    let selected = pools
        .iter()
        .find(|pool| Some(&pool.selection) == saved_pool.as_ref())
        .map_or(selected, |pool| pool.key());
    let pool_options = pools.iter().map(|pool| RuntimePickerOption {
        group: None,
        provider_id: None,
        value: pool.key(),
        label: pool.label.clone(),
        detail: pool.pool.clone(),
        notice: None,
    });
    let rows = filtered(pool_options.chain(options).collect(), &query());
    let keyboard_pools = pools.clone();
    let choose = use_callback(move |value: String| {
        if let Some(row) = keyboard_pools.iter().find(|pool| pool.key() == value) {
            pick_pool.call(row.clone());
        } else {
            on_select.call(value);
        }
    });
    let placeholder = if is_model {
        "Search models".to_owned()
    } else {
        format!("Search {label}…")
    };
    let visible_ids = rows.iter().map(|row| row.value.clone()).collect::<Vec<_>>();
    use_effect(use_reactive!(|visible_ids| {
        nodes.write().retain(|id, _| visible_ids.contains(id));
    }));
    let active = highlight().min(rows.len().saturating_sub(1));
    let keyboard = rows.clone();
    let list_id = format!("mobile-composer-{label}-choices");
    rsx! {
        Div { class: "runtime-search composer-drawer-search mx-1 mb-1.5 mt-0.5 flex min-h-11 items-center gap-2 border-b border-kanto-border px-1.5 py-1 text-kanto-muted [&>svg]:size-[15px] [&>svg]:flex-none",
            crate::components::shared::icons::MatchIcon { name: "search" }
            Input { class: "composer-drawer-search-input h-6 w-[14ch] min-w-0 flex-1 rounded-none border-0 bg-transparent text-base leading-6 text-kanto-primary outline-none focus-visible:outline-1 focus-visible:outline-offset-2 focus-visible:outline-kanto-primary", r#type: "text",
                aria_label: if is_model { "Search models".to_owned() } else { format!("Search {label}") }, placeholder, autofocus: !is_model,
                role: "combobox", aria_autocomplete: "list", aria_expanded: "true", aria_controls: list_id.clone(),
                aria_activedescendant: (!rows.is_empty()).then(|| format!("{list_id}-{active}")),
                value: "{query}",
                oninput: move |event: FormEvent| { query.set(event.value()); highlight.set(0); },
                oncompositionstart: move |_| composing.set(true), oncompositionend: move |_| composing.set(false),
                onkeydown: move |event: KeyboardEvent| {
                    if composing() || event.is_composing() { return; }
                    match event.key() {
                        Key::Enter if !disabled && !event.is_auto_repeating() => {
                            event.prevent_default(); event.stop_propagation();
                            if let Some(option) = keyboard.get(active) { choose.call(option.value.clone()); }
                        }
                        Key::ArrowDown | Key::ArrowUp => {
                            event.prevent_default(); event.stop_propagation();
                            if keyboard.is_empty() { return; }
                            let next = if event.key() == Key::ArrowDown { (active + 1).min(keyboard.len() - 1) } else { active.saturating_sub(1) };
                            highlight.set(next);
                            if let Some(node) = keyboard.get(next).and_then(|option| nodes.peek().get(&option.value).cloned()) {
                                spawn(async move { let _ = node.scroll_to_with_options(ScrollToOptions {
                                    behavior: ScrollBehavior::Instant, vertical: ScrollLogicalPosition::Nearest, horizontal: ScrollLogicalPosition::Nearest,
                                }).await; });
                            }
                        }
                        _ => {}
                    }
                },
            }
        }
        Div { class: "composer-drawer-options", id: list_id.clone(), role: "listbox", aria_label: label,
            for (index, option) in rows.iter().enumerate() {
                Button { key: "{option.value}", id: "{list_id}-{index}",
                    class: if option.value == selected { OPTION_SELECTED } else { OPTION },
                    role: "option", tabindex: "-1", aria_selected: (option.value == selected).to_string(),
                    disabled: disabled || pools.iter().any(|pool| pool.disabled && pool.key() == option.value),
                    "data-highlighted": (index == active).to_string(),
                    onmounted: { let value = option.value.clone(); move |node| { nodes.write().insert(value.clone(), node); } },
                    onmouseenter: move |_| highlight.set(index),
                    onclick: { let value = option.value.clone(); move |_| choose.call(value.clone()) },
                    span { class: "flex min-w-0 flex-1 flex-col gap-0.5",
                        span { class: "truncate", "{option.label}" }
                        if !option.detail.is_empty() { span { class: "truncate text-[11px] font-normal text-kanto-muted", "{option.detail}" } }
                        if let Some(notice) = &option.notice { span { class: "whitespace-normal text-xs font-normal text-kanto-secondary", "{notice}" } }
                    }
                    if option.value == selected { span { class: "shrink-0", crate::components::shared::icons::LineIcon { size: 16, path { d: "M20 6 9 17l-5-5" } } } }
                }
            }
            if rows.is_empty() { Div { class: "px-3 py-6 text-center text-[13px] text-kanto-muted", "No results found." } }
        }
    }
}

pub(crate) fn provider_label(id: &str) -> &str {
    kanto_contracts::providers::inventory::find_provider(id)
        .map_or("Custom Provider", |provider| provider.label)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_phone_picker_search_is_bounded_and_keeps_the_option_identity() {
        let options = (0..20)
            .map(|index| RuntimePickerOption {
                group: None,
                provider_id: None,
                value: format!("provider/{index}"),
                label: format!("Model {index}"),
                detail: "Provider".into(),
                notice: None,
            })
            .collect::<Vec<_>>();
        assert_eq!(filtered(options.clone(), "").len(), 10);
        let matching = filtered(options, " model 19 ");
        assert_eq!(matching.len(), 1);
        assert_eq!(matching[0].value, "provider/19");
    }
}
