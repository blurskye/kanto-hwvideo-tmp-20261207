//! Bot setup projects saved account capabilities; it never probes a paid model.
use crate::components::shared::dropdown::DropdownOption;
use crate::features::bots::state::BotDraft;
use crate::features::provider_catalog::state::thinking_options_for_model;
use crate::features::provider_catalog::state::ProviderAccountStatus;
use crate::features::settings_controls::model_picker_value;
use crate::models::AppState;
use kanto_contracts::bots::EngineConfig;
use kanto_contracts::providers::ThinkingVariant;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModelStatus {
    MissingAgent,
    MissingModel,
    MissingConnection,
    AmbiguousAccount,
    UnavailableModel,
    UnavailableReasoning,
    Configured,
}

impl ModelStatus {
    pub(crate) fn detail(self) -> &'static str {
        match self {
            Self::MissingAgent => "Choose a main agent. Save new agents first.",
            Self::MissingModel => {
                "Choose a model for this bot. You can save now and finish connecting later."
            }
            Self::MissingConnection => "Connect an account for this model first.",
            Self::AmbiguousAccount => "Connect an account in Providers & accounts first.",
            Self::UnavailableModel => {
                "The saved model is not in this account's list. Your choice is kept; pick another model."
            }
            Self::UnavailableReasoning => {
                "This model does not support the saved reasoning level. Pick a supported level."
            }
            Self::Configured => "",
        }
    }
}

pub(crate) fn model_status(app: &AppState, draft: &BotDraft) -> ModelStatus {
    let agent_available = app.configuration.as_ref().is_some_and(|configuration| {
        configuration
            .agents
            .iter()
            .any(|agent| agent.id == draft.agent_id && agent.is_main_agent)
    });
    if !agent_available {
        return ModelStatus::MissingAgent;
    }
    if draft.provider.trim().is_empty() || draft.model.trim().is_empty() {
        return ModelStatus::MissingModel;
    }
    if !app.auth.accounts.iter().any(|account| {
        account.provider_id == draft.provider
            && account.status == ProviderAccountStatus::Ready
            && account.credential_present
    }) {
        return ModelStatus::MissingConnection;
    }
    let Some(account_id) = app.catalog_account(&draft.provider) else {
        return ModelStatus::AmbiguousAccount;
    };
    if !app.auth.accounts.iter().any(|account| {
        account.id == account_id
            && account.provider_id == draft.provider
            && account.credential_present
            && account.status == ProviderAccountStatus::Ready
    }) {
        return ModelStatus::MissingConnection;
    }
    let Some(model) = app
        .catalog_for(&draft.provider)
        .and_then(|models| models.iter().find(|model| model.id == draft.model))
    else {
        return ModelStatus::UnavailableModel;
    };
    if model
        .capabilities
        .lifecycle_status
        .value()
        .is_some_and(|status| !status.is_selectable())
    {
        return ModelStatus::UnavailableModel;
    }
    if !draft.thinking_variant.is_empty()
        && draft.thinking_variant != ThinkingVariant::Default.label()
        && !thinking_options_for_model(app, &draft.provider, &draft.model)
            .iter()
            .any(|option| option.variant.label() == draft.thinking_variant)
    {
        return ModelStatus::UnavailableReasoning;
    }
    ModelStatus::Configured
}

/// Changing a specialist is not permission to replace an explicitly chosen model.
pub(crate) fn select_agent(app: &mut AppState, id: &str) {
    if app.bots.saving || app.bots.reloading {
        return;
    }
    if app.configuration.as_ref().is_some_and(|configuration| {
        configuration
            .agents
            .iter()
            .any(|agent| agent.id == id && agent.is_main_agent)
    }) {
        app.bots.draft.agent_id = id.to_owned();
    }
}

/// Model changes keep the existing reasoning pin until explicitly changed.
pub(crate) fn select_model(app: &mut AppState, provider: &str, model: &str) {
    if app.bots.saving || app.bots.reloading {
        return;
    }
    if app.catalog_for(provider).is_some_and(|models| {
        models.iter().any(|candidate| {
            candidate.id == model
                && !candidate
                    .capabilities
                    .lifecycle_status
                    .value()
                    .is_some_and(|status| !status.is_selectable())
        })
    }) {
        app.bots.draft.provider = provider.to_owned();
        app.bots.draft.model = model.to_owned();
        app.bots.draft.model_selection = None;
        // Effort is never empty: keep the chosen one when the new model has it.
        let effort = effort(app, &app.bots.draft);
        app.bots.draft.thinking_variant = effort;
    }
}

pub(crate) fn validation(app: &AppState) -> Option<&'static str> {
    validate(app, &app.bots.draft)
}

/// What stops `draft` from saving, first problem only.
pub(crate) fn validate(app: &AppState, draft: &BotDraft) -> Option<&'static str> {
    if draft.name.trim().is_empty() {
        return Some("Give this bot a name.");
    }
    if draft.name.trim().chars().count() > 64 {
        return Some("Use a name of 64 characters or fewer.");
    }
    if draft.instructions.len() > 16 * 1024 {
        return Some("Bot instructions must be 16 KiB or smaller.");
    }
    if draft.agent_id.is_empty()
        || (app.bots.editing.is_none() && model_status(app, draft) == ModelStatus::MissingAgent)
    {
        return Some("Choose a saved, enabled main agent for this bot.");
    }
    None
}

/// The engine picker's choices, by `EngineConfig::kind`.
pub(crate) const ENGINE_KINDS: [&str; 4] = ["sandbox", "host", "container", "virtual_machine"];

/// A fresh engine of a kind, with only the fields the owner controls.
pub(crate) fn new_engine(kind: &str) -> EngineConfig {
    match kind {
        "host" => EngineConfig::Host,
        "container" => EngineConfig::container(),
        "virtual_machine" => EngineConfig::VirtualMachine {},
        _ => EngineConfig::default(),
    }
}

/// The model picker's value and choices: connected models, plus the saved one
/// marked unavailable when it is gone.
pub(crate) fn model_choices(state: &AppState, draft: &BotDraft) -> (String, Vec<DropdownOption>) {
    let value = if draft.model.trim().is_empty() {
        String::new()
    } else {
        model_picker_value(&draft.provider, &draft.model)
    };
    let mut options = state
        .model_catalogs()
        .into_iter()
        .flat_map(|(provider, models)| {
            models
                .into_iter()
                .filter(|model| {
                    !model
                        .capabilities
                        .lifecycle_status
                        .value()
                        .is_some_and(|status| !status.is_selectable())
                })
                .map(move |model| DropdownOption {
                    value: model_picker_value(&provider, &model.id),
                    label: format!(
                        "{} · {}",
                        model.label,
                        kanto_contracts::providers::inventory::find_provider(&provider)
                            .map(|spec| spec.label)
                            .unwrap_or(&provider)
                    ),
                })
        })
        .collect::<Vec<_>>();
    if !draft.model.is_empty() && !options.iter().any(|option| option.value == value) {
        options.insert(
            0,
            DropdownOption {
                value: value.clone(),
                label: format!("{} · {} · Unavailable", draft.model, draft.provider),
            },
        );
    }
    (value, options)
}

/// The efforts this model offers.
pub(crate) fn efforts(state: &AppState, draft: &BotDraft) -> Vec<ThinkingVariant> {
    thinking_options_for_model(state, &draft.provider, &draft.model)
        .into_iter()
        .map(|option| option.variant)
        .filter(|variant| *variant != ThinkingVariant::Default)
        .collect()
}

/// The effort the bot runs at, never empty while the model has levels: the
/// chosen one if this model offers it, else Medium, else the model's first.
pub(crate) fn effort(state: &AppState, draft: &BotDraft) -> String {
    let levels = efforts(state, draft);
    let chosen = draft.thinking_variant.as_str();
    if levels.iter().any(|level| level.label() == chosen) {
        return chosen.to_owned();
    }
    levels
        .iter()
        .find(|level| level.label() == "Medium")
        .or(levels.first())
        .map(|level| level.label().to_owned())
        .unwrap_or_else(|| {
            // A model whose levels aren't known yet keeps what was chosen.
            if chosen == ThinkingVariant::Default.label() {
                String::new()
            } else {
                chosen.to_owned()
            }
        })
}

/// Choose one of the levels this model offers.
pub(crate) fn select_effort(app: &mut AppState, value: String) {
    if app.bots.saving || app.bots.reloading {
        return;
    }
    if efforts(app, &app.bots.draft)
        .iter()
        .any(|level| level.label() == value)
    {
        app.bots.draft.thinking_variant = value;
    }
}

#[cfg(test)]
mod tests;
