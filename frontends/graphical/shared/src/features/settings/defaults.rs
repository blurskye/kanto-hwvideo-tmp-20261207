//! Existing machine default selection, separate from personal Chat & input.
//! Pool selection requires the real saved-alias contract; never encode fake IDs.
use crate::{
    features::{
        provider_catalog::state::thinking_options_for_model,
        settings_controls::{model_picker_value, parse_model_picker_value, SettingsSelectRow},
    },
    models::AppState,
    primitives::controls::Section,
};
use dioxus::prelude::*;
use kanto_contracts::{
    conversations::sessions::DefaultRuntimeSelection, providers::ThinkingVariant,
};

pub(crate) fn empty_runtime_selection(state: &AppState) -> DefaultRuntimeSelection {
    state
        .empty_runtime
        .clone()
        .unwrap_or_else(|| state.current_runtime_selection())
}

fn with_model(
    mut selection: DefaultRuntimeSelection,
    provider_id: String,
    model_id: String,
) -> DefaultRuntimeSelection {
    selection.provider_id = provider_id;
    selection.model_id = model_id;
    selection.model_selection = None;
    // Changing a model is not permission to discard explicit effort intent.
    selection
}

pub(crate) fn persist_settings_runtime(
    mut app: Signal<AppState>,
    selection: DefaultRuntimeSelection,
    mut saving: Signal<bool>,
    mut saved: Signal<bool>,
) {
    if app.peek().chat.conversation_pending {
        crate::features::notice::show(app, "A conversation change is still pending.");
        return;
    }
    let source = crate::features::run_view::capture(app);
    let edit = crate::features::draft::Edit::default();
    app.with_mut(|s| {
        s.chat.conversation_pending = true;
        s.default_runtime_edit = edit.clone();
    });
    saving.set(true);
    saved.set(false);
    let receipt = crate::features::configuration::save_default(app, selection);
    source.clone().spawn(async move {
        let result = receipt.await;
        if !source.authority_current() || app.peek().default_runtime_edit != edit {
            return;
        }
        app.write().chat.conversation_pending = false;
        if source.root_current() {
            if let Ok(mut value) = saved.try_write() {
                *value = result.is_ok();
            }
            if let Err(failure) = result {
                crate::features::notice::show(app, format!("Couldn't confirm the save: {failure}"));
            }
        }
        if let Ok(mut value) = saving.try_write() {
            *value = false;
        }
    });
}

/// Option label for a saved default that is missing from the current catalog.
fn unavailable_label(id: &str) -> String {
    if id.is_empty() {
        "Not set".to_owned()
    } else {
        format!("{id} (unavailable)")
    }
}

/// What the three default pickers offer, shared by the phone and wide layouts.
struct Choices {
    agent_id: String,
    agents: Vec<(String, String)>,
    model_value: String,
    models: Vec<(String, String)>,
    available: bool,
    effort: String,
    thinking: Vec<(String, String)>,
    disabled: bool,
}

fn choices(state: &AppState) -> Choices {
    let selection = empty_runtime_selection(state);
    let mut agents: Vec<_> = state
        .agents
        .items
        .iter()
        .filter(|a| a.is_main_agent)
        .map(|a| (a.id.clone(), a.name.clone()))
        .collect();
    let agent_id = selection.agent_id.clone();
    if !agents.iter().any(|(id, _)| id == &agent_id) {
        agents.push((agent_id.clone(), unavailable_label(&agent_id)));
    }
    let mut models: Vec<_> = state
        .model_catalogs()
        .iter()
        .flat_map(|(provider, models)| {
            models.iter().map(move |model| {
                (
                    model_picker_value(provider, &model.id),
                    format!("{}, {}", model.label, provider),
                )
            })
        })
        .collect();
    let model_value = model_picker_value(&selection.provider_id, &selection.model_id);
    let available = models.iter().any(|(id, _)| id == &model_value);
    if !available {
        models.push((model_value.clone(), unavailable_label(&selection.model_id)));
    }
    let mut thinking: Vec<_> =
        thinking_options_for_model(state, &selection.provider_id, &selection.model_id)
            .iter()
            .map(|t| (t.variant.label().to_owned(), t.label.to_owned()))
            .collect();
    let effort = selection.thinking_variant.label().to_owned();
    if !thinking.is_empty() && !thinking.iter().any(|(id, _)| id == &effort) {
        thinking.push((effort.clone(), unavailable_label(&effort)));
    }
    Choices {
        agent_id,
        agents,
        model_value,
        models,
        available: available || selection.model_id.is_empty(),
        effort,
        thinking,
        disabled: state.configuration.is_none() || state.configuration_pending,
    }
}

fn pick_agent(app: Signal<AppState>, id: String, saving: Signal<bool>, saved: Signal<bool>) {
    let mut next = empty_runtime_selection(&app.peek());
    if next.agent_id == id {
        return;
    }
    next.agent_id = id;
    persist_settings_runtime(app, next, saving, saved);
}

fn pick_model(app: Signal<AppState>, value: String, saving: Signal<bool>, saved: Signal<bool>) {
    let Some((provider_id, model_id)) = parse_model_picker_value(&value) else {
        return;
    };
    let current = empty_runtime_selection(&app.peek());
    if current.provider_id == provider_id
        && current.model_id == model_id
        && current.model_selection.is_none()
    {
        return;
    }
    let next = with_model(current, provider_id, model_id);
    persist_settings_runtime(app, next, saving, saved);
}

fn pick_thinking(app: Signal<AppState>, value: String, saving: Signal<bool>, saved: Signal<bool>) {
    let mut next = empty_runtime_selection(&app.peek());
    let variant = ThinkingVariant::from_label(&value);
    if next.thinking_variant == variant {
        return;
    }
    next.thinking_variant = variant;
    persist_settings_runtime(app, next, saving, saved);
}

#[component]
pub(crate) fn MachineDefaultsPanel(app: Signal<AppState>) -> Element {
    let saving = use_signal(|| false);
    let saved = use_signal(|| false);
    let c = choices(&app.read());
    let thinking_available = !c.thinking.is_empty();
    rsx! {
        Section { class: "settings-release-section settings-defaults", aria_label: "Machine defaults for new conversations",
            h2 { "New chats start with" }
            div { class: "settings-card",
            SettingsSelectRow { label: "Agent", hint: "", icon: "agents", value: c.agent_id, options: c.agents, disabled: c.disabled, busy: saving(),
                onchange: move |id: String| pick_agent(app, id, saving, saved) }
            SettingsSelectRow { label: "Model", hint: "", icon: "memory", value: c.model_value, options: c.models, disabled: c.disabled, busy: saving(),
                onchange: move |value: String| pick_model(app, value, saving, saved) }
            SettingsSelectRow { label: "Thinking", hint: "", icon: "diagnostics", value: c.effort.clone(), options: if thinking_available { c.thinking } else { vec![(c.effort.clone(), unavailable_label(&c.effort))] }, disabled: c.disabled || !thinking_available, busy: saving(),
                onchange: move |value: String| pick_thinking(app, value, saving, saved) }
            }
            if !c.available { p { role: "status", class: "settings-release-help", "The saved model isn't available. Choose another." } }
        }
    }
}

/// Lucide `activity`, which the settings kit doesn't carry.
const ACTIVITY_PATH: &str = "M22 12h-2.48a2 2 0 0 0-1.93 1.46l-2.35 8.36a.25.25 0 0 1-.48 0L9.24 2.18a.25.25 0 0 0-.48 0l-2.35 8.36A2 2 0 0 1 4.49 12H2";

/// Wide layout: "Default for new chats", three rows with a picker each.
#[component]
pub(crate) fn DesktopDefaults(
    app: Signal<AppState>,
    #[props(default = true)] active: bool,
) -> Element {
    use crate::components::shared::dropdown::{Dropdown, DropdownOption};
    use crate::features::settings::kit::{SkCard, SkRow, SkSection};
    let saving = use_signal(|| false);
    let saved = use_signal(|| false);
    let c = choices(&app.read());
    let disabled = c.disabled || saving() || !active;
    let note = |value: &str, options: &[(String, String)]| -> String {
        if saving() {
            "Saving…".to_owned()
        } else {
            options
                .iter()
                .find(|(id, _)| id == value)
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| "Not set".to_owned())
        }
    };
    let options = |list: &[(String, String)]| -> Vec<DropdownOption> {
        list.iter()
            .map(|(value, label)| DropdownOption {
                value: value.clone(),
                label: label.clone(),
            })
            .collect()
    };
    let agent_note = note(&c.agent_id, &c.agents);
    let model_note = note(&c.model_value, &c.models);
    let (agent_options, model_options, thinking_options) =
        (options(&c.agents), options(&c.models), options(&c.thinking));
    let thinking_off = c.thinking.is_empty();
    rsx! {
        SkSection { title: "Default for new chats",
            SkCard {
                SkRow { title: "Agent", icon: "bot",
                    end: rsx! { div { class: "sk-control",
                        if disabled { span { class: "sk-note", "{agent_note}" } }
                        else { Dropdown { value: c.agent_id.clone(), options: agent_options, aria_label: "Agent", searchable: true,
                            on_change: move |id: String| pick_agent(app, id, saving, saved) } }
                    } }
                }
                SkRow { title: "Model", icon: "brain",
                    end: rsx! { div { class: "sk-control",
                        if disabled { span { class: "sk-note", "{model_note}" } }
                        else { Dropdown { value: c.model_value.clone(), options: model_options, aria_label: "Model", searchable: true,
                            on_change: move |value: String| pick_model(app, value, saving, saved) } }
                    } }
                }
                SkRow { title: "Thinking",
                    leading: rsx! { span { class: "sk-row-icon",
                        svg { class: "lucide-icon", width: "16", height: "16", view_box: "0 0 24 24", fill: "none",
                            stroke: "currentColor", stroke_width: "1.5", stroke_linecap: "round", stroke_linejoin: "round", "aria-hidden": "true",
                            path { d: ACTIVITY_PATH }
                        }
                    } },
                    end: rsx! { div { class: "sk-control",
                        if disabled || thinking_off {
                            button { class: "inline-flex min-h-8 w-full items-center justify-between gap-2 rounded-md border border-kanto-border bg-transparent px-2 py-1 text-left text-[13px] text-kanto-muted",
                                r#type: "button", disabled: true, aria_label: "Thinking", aria_haspopup: "listbox",
                                span { "Model default" }
                                crate::components::shared::icons::IconChevronDown {}
                            }
                        }
                        else { Dropdown { value: c.effort.clone(), options: thinking_options, aria_label: "Thinking",
                            on_change: move |value: String| pick_thinking(app, value, saving, saved) } }
                    } }
                }
            }
            if !c.available { p { class: "sk-note", role: "status", "The saved model isn't available. Choose another." } }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_model_change_preserves_agent_and_unavailable_effort_intent() {
        let current = DefaultRuntimeSelection {
            model_selection: None,
            agent_id: "disabled-saved-profile".into(),
            provider_id: "old-provider".into(),
            model_id: "exact-old".into(),
            thinking_variant: ThinkingVariant::XHigh,
        };
        let next = with_model(current.clone(), "gateway".into(), "publisher/模型-α".into());
        assert_eq!(next.agent_id, current.agent_id);
        assert_eq!(next.thinking_variant, ThinkingVariant::XHigh);
        assert_eq!(next.model_id, "publisher/模型-α");
        assert_eq!(current.model_id, "exact-old");
    }
    #[test]
    fn opening_defaults_keeps_the_saved_default_independent_of_current_composer_pin() {
        let mut state = AppState::default();
        let saved = DefaultRuntimeSelection {
            model_selection: None,
            agent_id: "saved".into(),
            provider_id: "exact-provider".into(),
            model_id: "exact-model".into(),
            thinking_variant: ThinkingVariant::Max,
        };
        state.empty_runtime = Some(saved.clone());
        state.runtime.provider = "another-provider".into();
        state.runtime.selected_model = "another-model".into();
        let before = state.clone();
        assert_eq!(empty_runtime_selection(&state), saved);
        assert!(state == before);
    }
}
