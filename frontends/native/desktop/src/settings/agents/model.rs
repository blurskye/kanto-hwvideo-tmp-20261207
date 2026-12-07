//! What an agent runs on: the pools' models and each account's models, how they are named, and
//! the efforts the model in use lists.
use super::*;
use crate::composer::{Choice, ComposerEvent, ComposerState, ModelCatalogStatus, RuntimeView};
use kanto_contracts::providers::{catalog::CatalogModelView, pools::AliasDraft};

/// One model the picker offers. No pick is the chat's model.
#[derive(Clone)]
pub(super) struct ModelChoice {
    pub(super) label: String,
    pub(super) hint: String,
    pub(super) pick: Option<Pick>,
}

/// A chosen model: the legacy provider and model fields, and the exact selection.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Pick {
    pub(super) provider: String,
    pub(super) model: String,
    pub(super) selection: ModelSelection,
}

impl Pick {
    pub(super) fn apply(pick: Option<Self>, agent: &mut StoredAgent) {
        match pick {
            Some(pick) => {
                agent.provider = pick.provider;
                agent.model = pick.model;
                agent.model_selection = Some(pick.selection);
            }
            None => {
                agent.provider.clear();
                agent.model.clear();
                agent.model_selection = None;
            }
        }
    }
}

/// The same model, whatever pool revision it was picked at.
pub(super) fn same_selection(a: &ModelSelection, b: &ModelSelection) -> bool {
    match (a, b) {
        (
            ModelSelection::PoolAlias {
                pool_id, alias_id, ..
            },
            ModelSelection::PoolAlias {
                pool_id: other_pool,
                alias_id: other_alias,
                ..
            },
        ) => pool_id == other_pool && alias_id == other_alias,
        _ => a == b,
    }
}

/// An agent with no model of its own runs on the chat's model.
pub(super) fn has_own_model(agent: &StoredAgent) -> bool {
    agent.model_selection.is_some() || !agent.model.is_empty()
}

/// The effort shown and saved: the agent's own, else Medium when the model lists it, else the
/// model's first.
pub(super) fn shown_effort(saved: &str, efforts: &[&'static str]) -> String {
    // "None" is a model without levels: it never shows as an effort.
    if !saved.is_empty() && saved != "Default" && saved != "None" {
        return saved.to_owned();
    }
    if efforts.is_empty() || efforts.contains(&"Medium") {
        return "Medium".to_owned();
    }
    efforts[0].to_owned()
}

impl AgentsPage {
    pub(super) fn reload_catalogs(&mut self, cx: &mut Context<Self>) {
        if self.catalogs_loading {
            self.catalogs_pending = true;
            return;
        }
        self.catalogs_loading = true;
        let connection = self.session.connection.clone();
        run(
            cx,
            async move {
                let catalogs = read_labeled_catalogs(&connection);
                let (catalogs, pools) = futures_util::join!(catalogs, async {
                    let mut pools = Vec::new();
                    let mut after = None;
                    loop {
                        let page = retry_read(|| {
                            connection.list_pools(ListPools {
                                after: after.clone(),
                                limit: 50,
                            })
                        })
                        .await?;
                        pools.extend(page.pools);
                        match page.next_after {
                            Some(next) => after = Some(next),
                            None => return Ok::<_, ClientError>(pools),
                        }
                    }
                });
                Ok((catalogs.ok(), pools.ok()))
            },
            |page, result, cx| {
                let (catalogs, pools) = result.unwrap_or_default();
                page.finish_catalog_refresh(catalogs, pools, cx);
            },
        );
    }

    pub(super) fn finish_catalog_refresh(
        &mut self,
        catalogs: Option<Vec<LabeledCatalog>>,
        pools: Option<Vec<PoolView>>,
        cx: &mut Context<Self>,
    ) {
        let read = catalogs.is_some() && pools.is_some();
        if let Some(catalogs) = catalogs {
            self.catalogs = catalogs;
        }
        if let Some(pools) = pools {
            self.pools = pools;
        }
        self.catalogs_read |= read;
        self.catalogs_loading = false;
        if std::mem::take(&mut self.catalogs_pending) {
            self.reload_catalogs(cx);
        }
        cx.notify();
    }

    fn pool_alias(&self, pool_id: &str, alias_id: &str) -> Option<(&PoolView, &AliasDraft)> {
        let pool = self
            .pools
            .iter()
            .find(|pool| pool.id == pool_id && !pool.retired)?;
        let alias = pool
            .configuration
            .aliases
            .iter()
            .find(|alias| alias.id.as_deref() == Some(alias_id))?;
        Some((pool, alias))
    }

    fn catalog_account_label(&self, entry: &LabeledCatalog) -> String {
        let name = entry.account_name();
        // Account labels need not be unique. Keep matching names distinguishable.
        if self.catalogs.iter().any(|other| {
            other.catalog.provider_id == entry.catalog.provider_id
                && other.catalog.account_id != entry.catalog.account_id
                && other.account_name() == name
        }) {
            format!("{name} ({})", entry.catalog.account_id)
        } else {
            name.to_owned()
        }
    }

    /// The model's name on the agent's page: "Pool · Alias", or the model's own name.
    pub(super) fn selected_model_label(&self, agent: &StoredAgent) -> String {
        match &agent.model_selection {
            Some(ModelSelection::PoolAlias {
                pool_id, alias_id, ..
            }) => self
                .pool_alias(pool_id, alias_id)
                .map(|(pool, alias)| format!("{} · {}", pool.configuration.label, alias.label))
                .unwrap_or_else(|| "Pool model unavailable".to_owned()),
            _ if !has_own_model(agent) => "Chat's model".to_owned(),
            _ => self
                .selected_catalog_model(agent)
                .map_or_else(|| agent.model.clone(), |model| model.label.clone()),
        }
    }

    /// Whether the model the agent names is one it can run on now. Unknown until the catalogs
    /// have been read once.
    pub(super) fn model_missing(&self, agent: &StoredAgent) -> bool {
        if !self.catalogs_read || !has_own_model(agent) {
            return false;
        }
        match &agent.model_selection {
            Some(ModelSelection::PoolAlias {
                pool_id, alias_id, ..
            }) => self.pool_alias(pool_id, alias_id).is_none(),
            _ => self.selected_catalog_model(agent).is_none(),
        }
    }

    pub(super) fn selected_catalog_model(&self, agent: &StoredAgent) -> Option<&CatalogModelView> {
        self.selection_model(
            agent.model_selection.as_ref(),
            &agent.provider,
            &agent.model,
        )
    }

    /// The catalog model a selection runs: a pool alias's first working route, or the model.
    fn selection_model(
        &self,
        selection: Option<&ModelSelection>,
        provider: &str,
        model: &str,
    ) -> Option<&CatalogModelView> {
        let (provider, account, id, protocol) = match selection {
            Some(ModelSelection::PoolAlias {
                pool_id, alias_id, ..
            }) => {
                let (_, alias) = self.pool_alias(pool_id, alias_id)?;
                let target = alias.targets.iter().find(|target| target.enabled)?;
                (
                    target.provider_id.as_str(),
                    Some(target.account_id.as_str()),
                    target.model_id.as_str(),
                    Some(target.protocol),
                )
            }
            Some(ModelSelection::Direct {
                provider_id,
                account_id,
                model_id,
                protocol,
            }) => (
                provider_id.as_str(),
                Some(account_id.as_str()),
                model_id.as_str(),
                Some(*protocol),
            ),
            None => (provider, None, model, None),
        };
        self.catalog_model(provider, account, id, protocol)
    }

    fn catalog_model(
        &self,
        provider: &str,
        account: Option<&str>,
        id: &str,
        protocol: Option<kanto_contracts::providers::catalog::ModelProtocol>,
    ) -> Option<&CatalogModelView> {
        self.catalogs
            .iter()
            .map(|entry| &entry.catalog)
            .filter(|catalog| {
                catalog.provider_id == provider && account.is_none_or(|id| catalog.account_id == id)
            })
            .flat_map(|catalog| &catalog.models)
            .find(|model| model.id == id && protocol.is_none_or(|value| model.protocol == value))
    }

    /// The efforts the model in use lists: the agent's own model, else the chat's default model.
    pub(super) fn efforts(&self, agent: &StoredAgent) -> Vec<&'static str> {
        let model = if has_own_model(agent) {
            self.selected_catalog_model(agent)
        } else {
            self.saved
                .as_ref()
                .and_then(|saved| saved.default_runtime.as_ref())
                .and_then(|chat| self.catalog_model(&chat.provider_id, None, &chat.model_id, None))
        };
        levels(model)
    }

    /// What the shared picker shows for the agent: its model, or "Chat's model" listed first
    /// for a chat agent, and its effort, always a real level.
    pub(super) fn runtime_state(&self, agent: &StoredAgent) -> ComposerState {
        let inherit = (!agent.is_subagent).then(|| CHATS_MODEL.to_owned());
        let (provider, id) = match &agent.model_selection {
            Some(ModelSelection::PoolAlias {
                pool_id, alias_id, ..
            }) => ("Pools".to_owned(), format!("{pool_id}/{alias_id}")),
            Some(ModelSelection::Direct {
                provider_id,
                model_id,
                ..
            }) => (provider_id.clone(), model_id.clone()),
            None => (agent.provider.clone(), agent.model.clone()),
        };
        let model = if has_own_model(agent) {
            Choice {
                id,
                label: self.selected_model_label(agent),
            }
        } else {
            Choice {
                id: String::new(),
                label: inherit
                    .clone()
                    .unwrap_or_else(|| "Choose a model".to_owned()),
            }
        };
        let effort = shown_effort(&agent.default_thinking_variant, &self.efforts(agent));
        let models = self
            .model_choices(agent)
            .into_iter()
            .filter_map(|choice| {
                let pick = choice.pick?;
                let id = match &pick.selection {
                    ModelSelection::PoolAlias {
                        pool_id, alias_id, ..
                    } => format!("{pool_id}/{alias_id}"),
                    ModelSelection::Direct { model_id, .. } => model_id.clone(),
                };
                let efforts = levels(self.selection_model(
                    Some(&pick.selection),
                    &pick.provider,
                    &pick.model,
                ))
                .into_iter()
                .map(|level| Choice {
                    id: level.to_owned(),
                    label: level.to_owned(),
                })
                .collect();
                Some(crate::composer::ModelChoice {
                    speeds: Vec::new(),
                    selection: Some(pick.selection),
                    id,
                    label: choice.label,
                    notice: None,
                    account_label: (!choice.hint.is_empty()).then_some(choice.hint),
                    stale: false,
                    context_window: None,
                    efforts,
                })
            })
            .collect();
        ComposerState {
            runtime: RuntimeView {
                agent: None,
                provider,
                model: Some(model),
                model_selection: agent.model_selection.clone(),
                effort: Some(Choice {
                    id: effort.clone(),
                    label: effort,
                }),
            },
            models: Some(models),
            model_catalog: if self.catalogs_read && !self.catalogs_loading {
                ModelCatalogStatus::Ready
            } else {
                ModelCatalogStatus::Loading
            },
            inherit,
            ..ComposerState::default()
        }
    }

    /// A pick in the shared picker: a model, "Chat's model" or an effort.
    pub(super) fn runtime_event(
        &mut self,
        _: Entity<crate::composer::Composer>,
        event: &ComposerEvent,
        cx: &mut Context<Self>,
    ) {
        let Some(agent) = self.editor.as_ref().map(|editor| editor.draft.clone()) else {
            return;
        };
        match event {
            ComposerEvent::CategoryOpened(_) if !self.catalogs_read => self.reload_catalogs(cx),
            ComposerEvent::InheritModel if !agent.is_subagent => self.pick_model(None, cx),
            ComposerEvent::Model(selection) => {
                let pick = self
                    .model_choices(&agent)
                    .into_iter()
                    .filter_map(|choice| choice.pick)
                    .find(|pick| same_selection(&pick.selection, selection));
                if let Some(pick) = pick {
                    self.pick_model(Some(pick), cx);
                }
            }
            ComposerEvent::Effort(level) if !level.is_empty() => {
                self.pick_effort(level.clone(), cx)
            }
            _ => {}
        }
    }

    /// Every model the agent can pick: the chat's model first for a chat agent, then the pools'
    /// models, then each account's chat models.
    pub(super) fn model_choices(&self, agent: &StoredAgent) -> Vec<ModelChoice> {
        let mut choices = Vec::new();
        if !agent.is_subagent {
            choices.push(ModelChoice {
                label: "Chat's model".to_owned(),
                hint: String::new(),
                pick: None,
            });
        }
        for pool in self.pools.iter().filter(|pool| !pool.retired) {
            for alias in &pool.configuration.aliases {
                let Some(alias_id) = &alias.id else { continue };
                choices.push(ModelChoice {
                    label: alias.label.clone(),
                    hint: format!("Pool · {}", pool.configuration.label),
                    pick: Some(Pick {
                        provider: String::new(),
                        model: String::new(),
                        selection: ModelSelection::PoolAlias {
                            pool_id: pool.id.clone(),
                            alias_id: alias_id.clone(),
                            revision: pool.revision,
                        },
                    }),
                });
            }
        }
        for entry in &self.catalogs {
            let catalog = &entry.catalog;
            let account = self.catalog_account_label(entry);
            let provider = find_provider(&catalog.provider_id)
                .map_or(catalog.provider_id.as_str(), |p| p.label);
            for model in catalog
                .models
                .iter()
                .filter(|model| model.is_conversation())
            {
                choices.push(ModelChoice {
                    label: model.label.clone(),
                    hint: format!("{provider} · {account}"),
                    pick: Some(Pick {
                        provider: catalog.provider_id.clone(),
                        model: model.id.clone(),
                        selection: ModelSelection::Direct {
                            provider_id: catalog.provider_id.clone(),
                            account_id: catalog.account_id.clone(),
                            model_id: model.id.clone(),
                            protocol: model.protocol,
                        },
                    }),
                });
            }
        }
        choices
    }
}

/// The picker's first model row for a chat agent, and its label when it has no model.
const CHATS_MODEL: &str = "Chat's model";

/// A model's effort levels, Default and None left out: effort is always a real level.
fn levels(model: Option<&CatalogModelView>) -> Vec<&'static str> {
    model
        .and_then(|model| model.capabilities.reasoning.value())
        .map(|reasoning| {
            reasoning
                .variants
                .iter()
                .map(|variant| variant.label())
                .filter(|label| !matches!(*label, "Default" | "None"))
                .collect()
        })
        .unwrap_or_default()
}

/// Which choice the agent has picked, if it is listed.
#[cfg(test)]
pub(super) fn chosen(choices: &[ModelChoice], agent: &StoredAgent) -> Option<usize> {
    choices
        .iter()
        .position(|choice| match (&choice.pick, &agent.model_selection) {
            (None, _) => !has_own_model(agent),
            (Some(pick), Some(selection)) => same_selection(&pick.selection, selection),
            (Some(pick), None) => {
                has_own_model(agent) && pick.provider == agent.provider && pick.model == agent.model
            }
        })
}
