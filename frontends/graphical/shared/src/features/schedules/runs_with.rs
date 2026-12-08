//! A schedule's "Runs with": its agent and model in one picker, built from the
//! composer's own pieces: the runtime menu on wide screens, the drawer list in a
//! sheet on the phone. A bot's schedule has none; it runs on the bot's own.
use super::state::Draft;
use super::*;
use crate::components::mobile::composer::{provider_label, DrawerChoices};
use crate::components::mobile::sheet::{use_sheet_gate, Sheet};
use crate::components::shared::icons::LineIcon;
use crate::features::conversations::composer::{
    runtime::{readable_model_label, RuntimeControl, RuntimeOpen},
    ComposerStyles, RuntimePickerOption,
};
use crate::features::provider_catalog::state::RuntimePickerView as RuntimePickerKind;
use crate::features::settings_controls::{model_picker_value, parse_model_picker_value};

/// One model a pool offers.
#[derive(Clone, PartialEq)]
pub(super) struct PoolChoice {
    pub pool_id: String,
    pub alias_id: String,
    pub revision: i64,
    pub label: String,
}

impl PoolChoice {
    fn value(&self) -> String {
        format!("pool:{}:{}", self.pool_id, self.alias_id)
    }
}

/// One model, listed once: the schedule keeps its own account when that
/// account has the model, else the first signed-in account offering it.
#[derive(Clone, PartialEq)]
struct ModelChoice {
    provider: String,
    account: String,
    model: String,
    label: String,
    account_label: String,
}

fn model_choices(state: &AppState, selection: &ScheduleSelection) -> Vec<ModelChoice> {
    let mut choices = Vec::<ModelChoice>::new();
    for ((provider, account), catalog) in &state.account_catalogs {
        let account_label = state
            .auth
            .accounts
            .iter()
            .find(|a| &a.provider_id == provider && &a.id == account)
            .map_or(account.as_str(), |a| a.label.as_str());
        for model in catalog
            .models
            .iter()
            .filter(|model| model.is_conversation())
        {
            let choice = ModelChoice {
                provider: provider.clone(),
                account: account.clone(),
                model: model.id.to_string(),
                label: model.label.to_string(),
                account_label: account_label.to_owned(),
            };
            let saved = matches!(selection, ScheduleSelection::Direct { provider_id, account_id, model_id }
                if provider_id == provider && account_id == account && *model_id == choice.model);
            match choices
                .iter_mut()
                .find(|c| &c.provider == provider && c.model == choice.model)
            {
                Some(existing) => {
                    if saved {
                        *existing = choice;
                    }
                }
                None => choices.push(choice),
            }
        }
    }
    choices
}

fn choose_model(
    mut draft: Signal<Draft>,
    value: &str,
    pools: &[PoolChoice],
    models: &[ModelChoice],
) {
    let selection = if let Some(pool) = pools.iter().find(|pool| pool.value() == value) {
        ScheduleSelection::Pool {
            pool_id: pool.pool_id.clone(),
            alias_id: pool.alias_id.clone(),
            revision: pool.revision,
        }
    } else if let Some(model) = parse_model_picker_value(value).and_then(|(provider, model)| {
        models
            .iter()
            .find(|c| c.provider == provider && c.model == model)
    }) {
        ScheduleSelection::Direct {
            provider_id: model.provider.clone(),
            account_id: model.account.clone(),
            model_id: model.model.clone(),
        }
    } else {
        return;
    };
    let mut d = draft.write();
    d.definition.selection = selection;
    d.changed();
}

fn choose_agent(mut draft: Signal<Draft>, value: String) {
    let mut d = draft.write();
    d.definition.agent_id = (!value.is_empty()).then_some(value);
    d.changed();
}

#[component]
pub(super) fn RunsWith(
    app: Signal<AppState>,
    draft: Signal<Draft>,
    pools: Vec<PoolChoice>,
    disabled: bool,
) -> Element {
    let wide = crate::routes::use_wide_layout();
    let mut open = use_signal(|| None::<RuntimeOpen>);
    let mut sheet = use_signal(|| None::<RuntimePickerKind>);
    let gate = use_sheet_gate();
    let definition = draft.read().definition.clone();
    let state = app.read();
    let models = Rc::new(model_choices(&state, &definition.selection));
    let mut agents = vec![RuntimePickerOption {
        value: String::new(),
        provider_id: None,
        label: "Default".to_owned(),
        detail: String::new(),
        notice: None,
        group: None,
    }];
    agents.extend(
        state
            .agents
            .items
            .iter()
            .filter(|agent| agent.is_main_agent)
            .map(|agent| RuntimePickerOption {
                value: agent.id.clone(),
                provider_id: None,
                label: agent.name.clone(),
                detail: String::new(),
                notice: None,
                group: None,
            }),
    );
    drop(state);
    // An agent that is no longer listed reads as the default, as the mock does.
    let agent = definition
        .agent_id
        .clone()
        .filter(|id| agents.iter().any(|option| &option.value == id))
        .unwrap_or_default();
    let agent_label = agents
        .iter()
        .find(|option| option.value == agent)
        .map(|option| option.label.clone())
        .unwrap_or_default();
    let pools = Rc::new(pools);
    let (model, pool) = match &definition.selection {
        ScheduleSelection::Direct {
            provider_id,
            model_id,
            ..
        } if !model_id.is_empty() => (model_picker_value(provider_id, model_id), None),
        ScheduleSelection::Pool {
            pool_id, alias_id, ..
        } => (String::new(), Some(format!("pool:{pool_id}:{alias_id}"))),
        _ => (String::new(), None),
    };
    let model_label = match &pool {
        Some(value) => pools
            .iter()
            .find(|p| &p.value() == value)
            .map_or_else(|| "Pool".to_owned(), |p| p.label.clone()),
        None => models
            .iter()
            .find(|c| model_picker_value(&c.provider, &c.model) == model)
            .map(|c| c.label.clone())
            .or_else(|| match &definition.selection {
                ScheduleSelection::Direct { model_id, .. } if !model_id.is_empty() => {
                    Some(readable_model_label(model_id))
                }
                _ => None,
            })
            .unwrap_or_else(|| "Choose a model".to_owned()),
    };
    // The pill names who serves a direct model while its panel is open.
    let model_provider = match &definition.selection {
        ScheduleSelection::Direct {
            provider_id,
            model_id,
            ..
        } if pool.is_none() && !model_id.is_empty() => provider_label(provider_id).to_owned(),
        _ => String::new(),
    };
    let model_options = models
        .iter()
        .map(|c| RuntimePickerOption {
            value: model_picker_value(&c.provider, &c.model),
            provider_id: Some(c.provider.clone()),
            label: c.label.clone(),
            detail: format!("{} · {}", provider_label(&c.provider), c.account_label),
            notice: None,
            group: None,
        })
        .collect::<Vec<_>>();

    if !wide {
        // The phone: two value rows, each opening the composer drawer's list in a sheet.
        let page = sheet();
        let on_agent = page == Some(RuntimePickerKind::Agent);
        // Both rows and the sheet are titled Runs with, as in the mock; the list
        // inside still says which it picks.
        let list = if on_agent { "Agent" } else { "Model" };
        let selected = if on_agent {
            agent.clone()
        } else {
            pool.clone().unwrap_or(model)
        };
        let options = if on_agent {
            agents
        } else {
            pools
                .iter()
                .map(|p| RuntimePickerOption {
                    value: p.value(),
                    provider_id: None,
                    label: p.label.clone(),
                    detail: "Pool".to_owned(),
                    notice: None,
                    group: None,
                })
                .chain(model_options)
                .collect()
        };
        return rsx! {
            Button { r#type: "button", class: "schedule-editor-row schedule-picker-row", disabled,
                aria_label: "Runs with agent: {agent_label}", aria_haspopup: "dialog",
                onclick: move |_| sheet.set(Some(RuntimePickerKind::Agent)),
                span { "Runs with" }
                span { class: "schedule-picker-value", "{agent_label}" crate::features::settings::kit::SkIcon { name: "right", size: 15 } }
            }
            Button { r#type: "button", class: "schedule-editor-row schedule-picker-row", disabled,
                aria_label: "Runs with model: {model_label}", aria_haspopup: "dialog",
                onclick: move |_| sheet.set(Some(RuntimePickerKind::Model)),
                span { "Runs with" }
                span { class: "schedule-picker-value", "{model_label}" crate::features::settings::kit::SkIcon { name: "right", size: 15 } }
            }
            if page.is_some() {
                div { class: "schedule-sheet-host",
                    Sheet { label: "Runs with", gate, on_close: move |_| sheet.set(None),
                        h2 { class: "schedule-sheet-title", "Runs with" }
                        DrawerChoices { label: list, options, selected, disabled,
                            on_select: move |value: String| {
                                if on_agent {
                                    choose_agent(draft, value);
                                } else {
                                    choose_model(draft, &value, &pools, &models);
                                }
                                sheet.set(None);
                            },
                        }
                    }
                }
            }
        };
    }

    // Wide: the composer's agent | model pill at the row's end; its menu opens downward.
    let pool_rows = pools
        .iter()
        .map(|choice| {
            let value = choice.value();
            let chosen = pool.as_ref() == Some(&value);
            let label = choice.label.clone();
            let (pools, models) = (pools.clone(), models.clone());
            rsx! {
                Button { key: "{choice.pool_id}:{choice.alias_id}", r#type: "button",
                    class: "runtime-option flex w-full items-center justify-between gap-2 text-left", aria_pressed: chosen,
                    onclick: move |_| {
                        choose_model(draft, &value, &pools, &models);
                        open.set(None);
                    },
                    span { class: "menu-label", span { "{label}" } }
                    span { class: "runtime-option-check",
                        if chosen { LineIcon { size: 14, path { d: "M20 6 9 17l-5-5" } } }
                    }
                }
            }
        })
        .collect::<Vec<Element>>();
    let has_pools = !pools.is_empty();
    let on_model = move |value: String| choose_model(draft, &value, &pools, &models);
    rsx! {
        ComposerStyles {}
        div { class: "schedule-editor-row",
            span { "Runs with" }
            div { class: "schedule-runs-with",
                RuntimeControl {
                    field: true,
                    aria_label: "Runs with",
                    open,
                    agent: agent_label,
                    agents,
                    agent_selected: agent,
                    on_agent: move |value: String| choose_agent(draft, value),
                    model: model_label,
                    provider: model_provider,
                    models: model_options,
                    model_selected: pool.clone().unwrap_or(model),
                    on_model,
                    pools: has_pools.then(|| rsx! { {pool_rows.into_iter()} }),
                    pool_selected: pool.is_some(),
                    disabled,
                }
            }
        }
    }
}
