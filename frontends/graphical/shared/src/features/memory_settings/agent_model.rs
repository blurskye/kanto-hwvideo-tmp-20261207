//! The memory agent's model: a model from a signed-in account, or the default
//! Flash model. A pool alias saved before stays listed.
use super::*;
use crate::components::shared::dropdown::{Dropdown, DropdownOption};
use crate::features::conversations::composer::{RuntimePicker, RuntimePickerOption};
use crate::features::provider_catalog::state::RuntimePickerView as RuntimePickerKind;
use crate::features::provider_catalog::{
    selection::use_ready_catalogs, state::ProviderAccountStatus,
};

use kanto_contracts::memory::DEFAULT_MEMORY_MODEL_LABEL;

#[component]
pub(super) fn AgentModelPicker(
    app: Signal<AppState>,
    draft: Signal<Option<SettingsDraft>>,
    active: bool,
    /// The phone draws the picker as its own value row.
    #[props(default)]
    compact: bool,
) -> Element {
    use_ready_catalogs(app, active);
    let mut open = use_signal(|| false);
    let Some(value) = draft() else {
        return rsx! {};
    };
    let selection = value.value.agent_model.clone();
    let name = agent_model_name(&value.value, value.agent_model_label.as_deref());
    let alias = matches!(selection, Some(ModelSelection::PoolAlias { .. }));
    // The empty value selects the default memory model. A saved alias is not in the
    // catalog, so its name stands in for its value.
    let picked = match &selection {
        None => String::new(),
        Some(selection @ ModelSelection::Direct { .. }) => direct_value(selection),
        Some(ModelSelection::PoolAlias { .. }) => name.clone(),
    };
    let mut options = vec![DropdownOption {
        value: String::new(),
        label: DEFAULT_MEMORY_MODEL_LABEL.into(),
    }];
    options.extend(direct_options(&app.read()));
    if !options.iter().any(|option| option.value == picked) {
        options.push(DropdownOption {
            value: picked.clone(),
            label: if alias {
                name
            } else {
                let account = match &selection {
                    Some(ModelSelection::Direct { account_id, .. }) => account_id.as_str(),
                    _ => "",
                };
                format!("{name} ({account}, not signed in)")
            },
        });
    }
    let on_change = move |chosen: String| {
        if chosen.is_empty() {
            choose(draft, None, None);
        } else if let Some((selection, label)) = direct_selection(&app.peek(), &chosen) {
            choose(draft, Some(selection), Some(label));
        }
    };
    if compact {
        return rsx! {
            Dropdown { value: picked, options, aria_label: "Memory agent model".to_owned(), searchable: true, disabled: !active,
                row: Some("Model".to_owned()), row_icon: Some("brain".to_owned()), on_change }
        };
    }
    use crate::features::settings::kit::SkRow;
    let choices = picker_options(&app.read(), &options);
    let label = choices
        .iter()
        .find(|option| option.value == picked)
        .map(|option| option.label.clone())
        .unwrap_or_else(|| DEFAULT_MEMORY_MODEL_LABEL.to_owned());
    rsx! {
        SkRow { title: "Model", icon: "brain", meta: "Recalls and learns. A cheap one is enough",
            end: rsx! {
                RuntimePicker { kind: RuntimePickerKind::Model, field: true, label, aria_label: "Memory agent model",
                    open: open(), disabled: !active, options: choices, selected_value: picked,
                    on_toggle: move |_| open.toggle(), on_close: move |_| open.set(false),
                    on_select: move |next: String| { open.set(false); on_change(next); } }
            } }
    }
}

fn choose(
    mut draft: Signal<Option<SettingsDraft>>,
    selection: Option<ModelSelection>,
    label: Option<String>,
) {
    draft.with_mut(|slot| {
        if let Some(d) = slot {
            d.value.agent_model = selection;
            d.agent_model_label = label;
            d.edited();
        }
    });
}

/// The selection for a model picked from the list: the signed-in account that
/// lists it, and the protocol that account's catalog gives the model.
fn direct_selection(app: &AppState, picked: &str) -> Option<(ModelSelection, String)> {
    let selected: ModelSelection = serde_json::from_str(picked).ok()?;
    let ModelSelection::Direct {
        provider_id,
        account_id,
        model_id,
        protocol,
    } = &selected
    else {
        return None;
    };
    ready_account(app, provider_id, account_id)?;
    let catalog = app
        .account_catalogs
        .get(&(provider_id.clone(), account_id.clone()))?;
    let model = catalog.models.iter().find(|model| {
        model.is_conversation() && &model.id == model_id && &model.protocol == protocol
    })?;
    Some((selected, model.label.clone()))
}

/// The wide picker's rows: the default first, then each signed-in model under
/// its provider, then a saved model no account offers now.
fn picker_options(app: &AppState, options: &[DropdownOption]) -> Vec<RuntimePickerOption> {
    options
        .iter()
        .map(|option| {
            let direct = serde_json::from_str::<ModelSelection>(&option.value).ok();
            let provider_id = match &direct {
                Some(ModelSelection::Direct { provider_id, .. }) => Some(provider_id.clone()),
                _ => None,
            };
            let ready = direct_selection(app, &option.value);
            let (group, detail) = if option.value.is_empty() {
                (Some("Default"), String::new())
            } else if direct.is_none() {
                (Some("Pools"), String::new())
            } else if let (Some(provider_id), Some(_)) = (&provider_id, &ready) {
                (
                    None,
                    crate::features::quota_usage::provider_name(provider_id),
                )
            } else {
                (Some("Not signed in"), String::new())
            };
            RuntimePickerOption {
                value: option.value.clone(),
                provider_id: provider_id.filter(|_| ready.is_some()),
                label: option.label.clone(),
                detail,
                notice: None,
                group,
            }
        })
        .collect()
}

fn direct_value(selection: &ModelSelection) -> String {
    serde_json::to_string(selection).expect("model selection serializes")
}

fn ready_account<'a>(
    app: &'a AppState,
    provider_id: &str,
    account_id: &str,
) -> Option<&'a crate::features::provider_catalog::state::ProviderAccount> {
    app.auth.accounts.iter().find(|account| {
        account.provider_id == provider_id
            && account.id == account_id
            && account.status == ProviderAccountStatus::Ready
    })
}

fn direct_options(app: &AppState) -> Vec<DropdownOption> {
    app.account_catalogs
        .values()
        .flat_map(|catalog| {
            ready_account(app, &catalog.provider_id, &catalog.account_id)
                .into_iter()
                .flat_map(move |account| {
                    catalog
                        .models
                        .iter()
                        .filter(|model| model.is_conversation())
                        .map(move |model| DropdownOption {
                            value: direct_value(&ModelSelection::Direct {
                                provider_id: catalog.provider_id.clone(),
                                account_id: catalog.account_id.clone(),
                                model_id: model.id.clone(),
                                protocol: model.protocol.clone(),
                            }),
                            label: format!("{} ({})", model.label, account.label),
                        })
                })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::features::provider_catalog::state::ProviderAccount;
    use kanto_contracts::providers::catalog::{AccountCatalog, CatalogModelView, ModelProtocol};

    fn app_with_model() -> AppState {
        let mut app = AppState::default();
        app.auth.accounts = vec![ProviderAccount {
            id: "account".into(),
            provider_id: "provider".into(),
            label: "Account".into(),
            credential_present: true,
            status: ProviderAccountStatus::Ready,
            detail: None,
            method: String::new(),
            region: String::new(),
        }];
        app.account_catalogs.insert(
            ("provider".into(), "account".into()),
            AccountCatalog {
                provider_id: "provider".into(),
                account_id: "account".into(),
                revision: 1,
                usage: None,
                models: vec![CatalogModelView {
                    family: None,
                    id: "model".into(),
                    label: "Fixture model".into(),
                    protocol: ModelProtocol::AnthropicMessages,
                    speed_variants: vec![],
                    supports_forced_tool_choice: false,
                    operations: vec![
                        kanto_contracts::providers::operations::ProviderOperation::Conversation,
                    ],
                    capabilities: Default::default(),
                    selection_notice: None,
                    cached_at: 1,
                }],
            },
        );
        app
    }

    #[test]
    fn a_picked_model_becomes_a_direct_selection_with_its_account_and_protocol() {
        let app = app_with_model();
        let options = direct_options(&app);
        assert_eq!(options.len(), 1);
        let (selection, label) = direct_selection(&app, &options[0].value).unwrap();
        assert_eq!(label, "Fixture model");
        assert_eq!(
            selection,
            ModelSelection::Direct {
                provider_id: "provider".into(),
                account_id: "account".into(),
                model_id: "model".into(),
                protocol: ModelProtocol::AnthropicMessages,
            }
        );
        let unavailable = ModelSelection::Direct {
            provider_id: "provider".into(),
            account_id: "removed-account".into(),
            model_id: "model".into(),
            protocol: ModelProtocol::AnthropicMessages,
        };
        assert_ne!(options[0].value, direct_value(&unavailable));
        assert!(direct_selection(&app, &direct_value(&unavailable)).is_none());
        assert!(options[0].label.contains("Account"));
        let changed_protocol = ModelSelection::Direct {
            provider_id: "provider".into(),
            account_id: "account".into(),
            model_id: "model".into(),
            protocol: ModelProtocol::OpenAiResponses,
        };
        assert!(direct_selection(&app, &direct_value(&changed_protocol)).is_none());
        assert!(direct_selection(&AppState::default(), &options[0].value).is_none());
    }
}
