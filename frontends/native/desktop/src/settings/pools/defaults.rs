//! Machine defaults are saved independently of the active chat's runtime selection.
use super::super::layout::{card, row, row_icon, row_text};
use super::super::models::retry_read;
use crate::{
    composer::{Composer, ComposerEvent, ComposerState, ModelCatalogStatus, RuntimeView},
    icons,
    session::Session,
    theme::Theme,
};
use futures_util::{stream, StreamExt};
use gpui::{prelude::*, Context, Entity, Render, Subscription, Task, Window};
use kanto_client::{
    configuration::ConfigurationConnection, connection::ClientError, native::NativeConnection,
    providers::pools::PoolsConnection,
};
use kanto_contracts::{
    configuration::Configuration,
    conversations::sessions::DefaultRuntimeSelection,
    providers::{
        catalog::{AccountCatalog, CatalogModelView, ModelCapabilities, ModelProtocol},
        inventory::find_provider,
        operations::ProviderOperation,
        pools::{
            AliasDraft, CapabilityRequirements, ModelSelection, PoolView, PreflightPool,
            RoutePreflight, RouteUnavailable,
        },
        ThinkingVariant,
    },
};

const SAVE_ERROR: &str = "Couldn't save defaults";
const UNCONFIRMED: &str = "Couldn't confirm defaults";

/// The saved model as a pick: its pin, or the provider and model saved before pins.
fn model_pick(selection: &DefaultRuntimeSelection) -> Pick {
    match &selection.model_selection {
        Some(pin) => Pick::Model(pin.clone()),
        None => Pick::UnpinnedModel(selection.provider_id.clone(), selection.model_id.clone()),
    }
}

/// The effort shown and saved: the saved level, else Medium when the model lists it or lists
/// none, else the model's first. Never "Default".
pub(in crate::settings) fn shown_effort(
    saved: ThinkingVariant,
    levels: &[ThinkingVariant],
) -> ThinkingVariant {
    if saved != ThinkingVariant::Default {
        return saved;
    }
    if levels.is_empty() || levels.contains(&ThinkingVariant::Medium) {
        return ThinkingVariant::Medium;
    }
    levels[0]
}

#[derive(Clone, PartialEq, Eq)]
enum Pick {
    Agent(String),
    Model(ModelSelection),
    UnpinnedModel(String, String),
    Thinking(ThinkingVariant),
}

fn has_model(selection: &DefaultRuntimeSelection) -> bool {
    selection.model_selection.is_some()
        || (!selection.provider_id.trim().is_empty() && !selection.model_id.trim().is_empty())
}

pub(in crate::settings) fn reasoning(capabilities: &ModelCapabilities) -> &[ThinkingVariant] {
    capabilities
        .reasoning
        .value()
        .filter(|value| value.supported && value.wire_format.value().is_some())
        .map_or(&[], |value| value.variants.as_slice())
}

// A default outlasts current cooldowns, usage limits and capacity pressure.
fn usable_for_thinking(route: &RoutePreflight) -> bool {
    use RouteUnavailable::{
        CoolingDown, PoolLimit, QuotaExhausted, QuotaRankingUnavailable, SharedCapacity,
    };

    route.reasons.iter().all(|reason| {
        matches!(
            reason,
            CoolingDown | PoolLimit | QuotaExhausted | QuotaRankingUnavailable | SharedCapacity
        )
    })
}

async fn pool_thinking(
    connection: &NativeConnection,
    selection: ModelSelection,
    pool: &PoolView,
    alias_id: &str,
) -> Vec<ThinkingVariant> {
    use ThinkingVariant::{High, Low, Max, Medium, Minimal, XHigh};

    let Some(alias) = pool
        .configuration
        .aliases
        .iter()
        .find(|alias| alias.id.as_deref() == Some(alias_id))
    else {
        return Vec::new();
    };
    if alias.requirements.operation != ProviderOperation::Conversation {
        return Vec::new();
    }
    let preflight = |reasoning| {
        let request = PreflightPool {
            selection: selection.clone(),
            requirements: CapabilityRequirements {
                reasoning,
                ..CapabilityRequirements::default()
            },
        };
        async move { retry_read(|| connection.preflight_pool(request.clone())).await }
    };
    let Ok(base) = preflight(None).await else {
        return Vec::new();
    };
    let usable: Vec<_> = base
        .routes
        .iter()
        .filter(|route| usable_for_thinking(route))
        .map(|route| &route.target_id)
        .collect();
    if usable.is_empty() {
        return Vec::new();
    }
    // Admission picks a representative before it validates thinking. Every route that
    // can be the representative must support the level; unusable routes don't count.
    let levels = [
        ThinkingVariant::None,
        Minimal,
        Low,
        Medium,
        High,
        XHigh,
        Max,
    ]
    .into_iter()
    .filter(|level| {
        alias
            .requirements
            .reasoning
            .is_none_or(|saved| saved == *level)
    });
    stream::iter(levels)
        .map(|level| {
            let usable = &usable;
            let check = preflight(Some(level));
            async move {
                let view = check.await.ok()?;
                usable
                    .iter()
                    .all(|target| {
                        view.routes
                            .iter()
                            .any(|route| &route.target_id == *target && usable_for_thinking(route))
                    })
                    .then_some(level)
            }
        })
        .buffered(3)
        .filter_map(std::future::ready)
        .collect()
        .await
}

pub(super) struct DefaultsPanel {
    session: Session,
    configuration: Option<Configuration>,
    catalogs: Vec<(AccountCatalog, String)>,
    last_model_label: Option<(Pick, String)>,
    pool: Option<PoolView>,
    pool_thinking: Option<(ModelSelection, Vec<ThinkingVariant>)>,
    pool_read: Option<Task<()>>,
    configuration_read: Option<Task<()>>,
    refresh_pending: bool,
    saving: bool,
    /// Whether the account catalogs have been read once.
    catalog_status: ModelCatalogStatus,
    /// The composer's runtime picker: Agent, Model and Effort.
    picker: Entity<Composer>,
    _picks: Subscription,
}
impl DefaultsPanel {
    pub(super) fn new(session: Session, cx: &mut Context<Self>) -> Self {
        let picker = cx.new(Composer::field);
        let picks = cx.subscribe(&picker, Self::picker_event);
        Self {
            session,
            configuration: None,
            catalogs: Vec::new(),
            last_model_label: None,
            pool: None,
            pool_thinking: None,
            pool_read: None,
            configuration_read: None,
            refresh_pending: false,
            saving: false,
            catalog_status: ModelCatalogStatus::Loading,
            picker,
            _picks: picks,
        }
    }
    pub(super) fn apply_catalogs(
        &mut self,
        catalogs: Option<Vec<(AccountCatalog, String)>>,
        cx: &mut Context<Self>,
    ) {
        self.finish_catalog_read(catalogs);
        cx.notify();
    }

    fn finish_catalog_read(&mut self, catalogs: Option<Vec<(AccountCatalog, String)>>) {
        match catalogs {
            Some(catalogs) => {
                self.remember_model_label();
                self.catalogs = catalogs;
                self.remember_model_label();
                self.catalog_status = ModelCatalogStatus::Ready;
            }
            None if self.catalogs.is_empty() => {
                self.catalog_status = ModelCatalogStatus::Incomplete;
            }
            None => {}
        }
    }

    pub(super) fn read_configuration(&mut self, cx: &mut Context<Self>) {
        if self.saving || self.configuration_read.is_some() {
            self.refresh_pending = true;
            return;
        }
        let connection = self.session.connection.clone();
        let read = crate::net::spawn(cx, async move {
            retry_read(|| connection.load_configuration()).await
        });
        self.configuration_read = Some(cx.spawn(async move |this, cx| {
            let result = read.await;
            this.update(cx, |page, cx| {
                page.configuration_read = None;
                if let Ok(configuration) = result {
                    page.apply_configuration(configuration);
                    page.read_saved_pool(cx);
                    cx.notify();
                }
                if std::mem::take(&mut page.refresh_pending) {
                    page.read_configuration(cx);
                }
            })
            .ok();
        }));
    }

    fn apply_configuration(&mut self, configuration: Configuration) {
        if self
            .configuration
            .as_ref()
            .is_some_and(|saved| configuration.revision < saved.revision)
        {
            return;
        }
        self.configuration = Some(configuration);
        self.remember_model_label();
    }

    fn read_saved_pool(&mut self, cx: &mut Context<Self>) {
        self.pool_read = None;
        let Some(ModelSelection::PoolAlias {
            pool_id,
            alias_id,
            revision,
        }) = self.selection().model_selection
        else {
            self.pool = None;
            self.pool_thinking = None;
            return;
        };
        let connection = self.session.connection.clone();
        let read = crate::net::spawn(cx, async move {
            let pool = retry_read(|| connection.load_pool(pool_id.clone()))
                .await
                .ok();
            let pin = ModelSelection::PoolAlias {
                pool_id,
                alias_id: alias_id.clone(),
                revision,
            };
            let levels = match &pool {
                Some(pool)
                    if pool.revision == revision && !pool.retired && !pool.configuration.paused =>
                {
                    pool_thinking(&connection, pin.clone(), pool, &alias_id).await
                }
                _ => Vec::new(),
            };
            (pool, pin, levels)
        });
        self.pool_read = Some(cx.spawn(async move |this, cx| {
            let (pool, pin, levels) = read.await;
            this.update(cx, |page, cx| {
                if let Some(pool) = pool {
                    page.pool = Some(pool);
                    page.remember_model_label();
                }
                page.pool_thinking = Some((pin, levels));
                cx.notify();
            })
            .ok();
        }));
    }

    fn remember_model_label(&mut self) {
        let value = model_pick(&self.selection());
        if let Some(label) = self.model_label(&value) {
            self.last_model_label = Some((value, label));
        }
    }

    fn selection(&self) -> DefaultRuntimeSelection {
        self.configuration
            .as_ref()
            .and_then(|c| c.default_runtime.clone())
            .unwrap_or_else(|| DefaultRuntimeSelection {
                model_selection: None,
                agent_id: String::new(),
                provider_id: String::new(),
                model_id: String::new(),
                thinking_variant: ThinkingVariant::Default,
            })
    }
    fn choose(&mut self, value: Pick, cx: &mut Context<Self>) {
        let Some(mut configuration) = self.configuration.clone() else {
            return;
        };
        if self.saving {
            return;
        }
        let mut next = self.selection();
        match value {
            Pick::Agent(agent_id) => next.agent_id = agent_id,
            Pick::Model(pin @ ModelSelection::Direct { .. }) => {
                if let ModelSelection::Direct {
                    provider_id,
                    model_id,
                    ..
                } = &pin
                {
                    next.provider_id.clone_from(provider_id);
                    next.model_id.clone_from(model_id);
                }
                let route_changed = next.model_selection.as_ref() != Some(&pin);
                next.model_selection = Some(pin);
                let levels: Vec<_> = self
                    .thinking_options(&next)
                    .into_iter()
                    .filter(|level| *level != ThinkingVariant::Default)
                    .collect();
                if route_changed && !levels.contains(&next.thinking_variant) {
                    // A level the new model lists, or none for a model without levels.
                    next.thinking_variant = if levels.is_empty() {
                        ThinkingVariant::Default
                    } else {
                        shown_effort(ThinkingVariant::Default, &levels)
                    };
                }
            }
            Pick::Thinking(variant) => next.thinking_variant = variant,
            _ => return,
        }
        if !has_model(&next) {
            crate::toast::show("Choose a model first", cx);
            return;
        }
        configuration.default_runtime = Some(next);
        self.saving = true;
        self.configuration_read = None;
        let connection = self.session.connection.clone();
        let save = crate::net::spawn(cx, async move {
            if super::super::capture_settings_failures() {
                return Err(ClientError::Forbidden);
            }
            connection.save_configuration(configuration).await
        });
        cx.spawn(async move |this, cx| {
            let result = save.await;
            this.update(cx, |page, cx| {
                let failure = page.finish_save(result);
                if let Some(failure) = failure {
                    crate::toast::show(failure, cx);
                }
                if std::mem::take(&mut page.refresh_pending) || failure.is_some() {
                    // Re-read the actual saved choice, never repeat a write.
                    page.read_configuration(cx);
                } else {
                    page.read_saved_pool(cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Takes the saved defaults, or names why the save failed.
    fn finish_save(&mut self, result: Result<Configuration, ClientError>) -> Option<&'static str> {
        self.saving = false;
        match result {
            Ok(configuration) => {
                self.apply_configuration(configuration);
                None
            }
            Err(error) if !error.definitely_rejected() && error != ClientError::Conflict => {
                Some(UNCONFIRMED)
            }
            Err(_) => Some(SAVE_ERROR),
        }
    }

    fn direct_model(
        &self,
        provider: &str,
        account: &str,
        model: &str,
        protocol: ModelProtocol,
    ) -> Option<(&CatalogModelView, &str)> {
        let (catalog, label) = self
            .catalogs
            .iter()
            .find(|(c, _)| c.provider_id == provider && c.account_id == account)?;
        let model = catalog
            .models
            .iter()
            .find(|m| m.id == model && m.protocol == protocol && m.is_conversation())?;
        Some((model, label))
    }

    fn unpinned_model(&self, provider: &str, model: &str) -> Option<&CatalogModelView> {
        self.catalogs
            .iter()
            .filter(|(catalog, _)| catalog.provider_id == provider)
            .flat_map(|(catalog, _)| &catalog.models)
            .find(|m| m.id == model && m.is_conversation())
    }

    fn pool_alias(&self, pool_id: &str, alias_id: &str) -> Option<(&PoolView, &AliasDraft)> {
        let pool = self.pool.as_ref().filter(|pool| pool.id == pool_id)?;
        let alias = pool
            .configuration
            .aliases
            .iter()
            .find(|alias| alias.id.as_deref() == Some(alias_id))?;
        Some((pool, alias))
    }

    fn model_label(&self, value: &Pick) -> Option<String> {
        match value {
            Pick::Model(ModelSelection::Direct {
                provider_id,
                account_id,
                model_id,
                protocol,
            }) => {
                let (model, _) = self.direct_model(provider_id, account_id, model_id, *protocol)?;
                Some(model.label.clone())
            }
            Pick::Model(ModelSelection::PoolAlias {
                pool_id, alias_id, ..
            }) => {
                let (pool, alias) = self.pool_alias(pool_id, alias_id)?;
                Some(format!("{} · {}", pool.configuration.label, alias.label))
            }
            Pick::UnpinnedModel(provider, model) => {
                Some(self.unpinned_model(provider, model)?.label.clone())
            }
            _ => None,
        }
    }

    fn thinking_options(&self, selection: &DefaultRuntimeSelection) -> Vec<ThinkingVariant> {
        match &selection.model_selection {
            Some(ModelSelection::Direct {
                provider_id,
                account_id,
                model_id,
                protocol,
            }) => self
                .direct_model(provider_id, account_id, model_id, *protocol)
                .map_or_else(Vec::new, |(model, _)| {
                    reasoning(&model.capabilities).to_vec()
                }),
            Some(pin @ ModelSelection::PoolAlias { .. }) => self
                .pool_thinking
                .as_ref()
                .filter(|(selection, _)| selection == pin)
                .map_or_else(Vec::new, |(_, levels)| levels.clone()),
            None => self
                .unpinned_model(&selection.provider_id, &selection.model_id)
                .map_or_else(Vec::new, |model| reasoning(&model.capabilities).to_vec()),
        }
    }

    fn control_label(&self, value: &Pick) -> Option<String> {
        match value {
            Pick::Thinking(level) => Some(level.label().into()),
            Pick::Agent(_) => None,
            _ => self
                .model_label(value)
                .or_else(|| {
                    self.last_model_label
                        .as_ref()
                        .filter(|(id, _)| id == value)
                        .map(|(_, label)| label.clone())
                })
                .or_else(|| match value {
                    Pick::Model(ModelSelection::Direct {
                        provider_id,
                        account_id,
                        model_id,
                        ..
                    }) => Some(format!("{model_id} · {provider_id} / {account_id}")),
                    Pick::Model(ModelSelection::PoolAlias {
                        pool_id, alias_id, ..
                    }) => Some(format!("{pool_id} / {alias_id}")),
                    Pick::UnpinnedModel(provider, model) if !model.is_empty() => {
                        Some(format!("{model} · {provider}"))
                    }
                    _ => None,
                }),
        }
    }

    /// Every account's chat models, by name, for the picker's Model list.
    fn model_choices(&self) -> Vec<crate::composer::ModelChoice> {
        let mut models: Vec<_> = self
            .catalogs
            .iter()
            .flat_map(|(catalog, account)| {
                let provider = find_provider(&catalog.provider_id)
                    .map_or(catalog.provider_id.as_str(), |entry| entry.label);
                catalog
                    .models
                    .iter()
                    .filter(|model| model.is_conversation())
                    .map(move |model| crate::composer::ModelChoice {
                        speeds: Vec::new(),
                        selection: Some(ModelSelection::Direct {
                            provider_id: catalog.provider_id.clone(),
                            account_id: catalog.account_id.clone(),
                            model_id: model.id.clone(),
                            protocol: model.protocol,
                        }),
                        id: model.id.clone(),
                        label: model.label.clone(),
                        notice: None,
                        account_label: Some(format!("{provider} · {account}")),
                        stale: false,
                        context_window: None,
                        efforts: effort_choices(reasoning(&model.capabilities)),
                    })
            })
            .collect();
        models.sort_by(|a, b| {
            a.label
                .cmp(&b.label)
                .then(a.account_label.cmp(&b.account_label))
        });
        models
    }

    /// What the picker shows: the saved agent, model and effort, the effort always a level.
    fn picker_state(&self) -> ComposerState {
        let selection = self.selection();
        let agents: Option<Vec<_>> = self.configuration.as_ref().map(|configuration| {
            configuration
                .agents
                .iter()
                .filter(|agent| agent.is_main_agent)
                .map(|agent| crate::composer::Choice {
                    id: agent.id.clone(),
                    label: agent.name.clone(),
                })
                .collect()
        });
        let agent = agents.as_ref().and_then(|agents| {
            agents
                .iter()
                .find(|agent| agent.id == selection.agent_id)
                .cloned()
        });
        let (provider, id) = match &selection.model_selection {
            Some(ModelSelection::PoolAlias {
                pool_id, alias_id, ..
            }) => ("Pools".to_owned(), format!("{pool_id}/{alias_id}")),
            Some(ModelSelection::Direct {
                provider_id,
                model_id,
                ..
            }) => (provider_id.clone(), model_id.clone()),
            None => (selection.provider_id.clone(), selection.model_id.clone()),
        };
        let model = crate::composer::Choice {
            id,
            label: self
                .control_label(&model_pick(&selection))
                .unwrap_or_else(|| "Choose a model".to_owned()),
        };
        let levels: Vec<_> = self
            .thinking_options(&selection)
            .into_iter()
            .filter(|level| *level != ThinkingVariant::Default)
            .collect();
        let effort = shown_effort(selection.thinking_variant, &levels).label();
        ComposerState {
            runtime: RuntimeView {
                agent,
                provider,
                model: Some(model),
                model_selection: selection.model_selection.clone(),
                effort: Some(crate::composer::Choice {
                    id: effort.to_owned(),
                    label: effort.to_owned(),
                }),
            },
            models: Some(self.model_choices()),
            model_catalog: self.catalog_status,
            agents,
            ..ComposerState::default()
        }
    }

    /// A pick in the picker saves that part of the defaults.
    fn picker_event(&mut self, _: Entity<Composer>, event: &ComposerEvent, cx: &mut Context<Self>) {
        match event {
            ComposerEvent::Agent(id) => self.choose(Pick::Agent(id.clone()), cx),
            ComposerEvent::Model(selection) => self.choose(Pick::Model(selection.clone()), cx),
            ComposerEvent::Effort(label) => match ThinkingVariant::from_label(label) {
                ThinkingVariant::Default => {}
                level => self.choose(Pick::Thinking(level), cx),
            },
            _ => {}
        }
    }
}

/// A model's levels as picker rows, without "Default".
fn effort_choices(levels: &[ThinkingVariant]) -> Vec<crate::composer::Choice> {
    levels
        .iter()
        .filter(|level| !matches!(level, ThinkingVariant::Default | ThinkingVariant::None))
        .map(|level| crate::composer::Choice {
            id: level.label().to_owned(),
            label: level.label().to_owned(),
        })
        .collect()
}

impl Render for DefaultsPanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let state = self.picker_state();
        self.picker
            .update(cx, |picker, cx| picker.set_state(state, cx));
        card(theme).child(
            row(theme, true)
                .child(row_icon(icons::SET_CHAT, theme))
                .child(row_text("New chats start with", "", theme))
                .child(self.picker.clone()),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[gpui::test]
    fn effort_is_a_real_level_without_levels(cx: &mut gpui::TestAppContext) {
        let page = cx.new(|cx| DefaultsPanel::new(crate::settings::tests::session(), cx));
        page.read_with(cx, |page, _| {
            let state = page.picker_state();
            let effort = state.runtime.effort.expect("an effort");
            assert_eq!(effort.label, "Medium");
        });
        assert_eq!(
            shown_effort(
                ThinkingVariant::Default,
                &[ThinkingVariant::Low, ThinkingVariant::High]
            ),
            ThinkingVariant::Low
        );
        assert_eq!(
            shown_effort(ThinkingVariant::High, &[ThinkingVariant::Low]),
            ThinkingVariant::High
        );
    }

    #[gpui::test]
    fn failed_catalog_read_keeps_choices_quiet(cx: &mut gpui::TestAppContext) {
        cx.new(|cx| {
            let mut page = DefaultsPanel::new(crate::settings::tests::session(), cx);
            let catalog = AccountCatalog {
                provider_id: "provider".into(),
                account_id: "account".into(),
                revision: 1,
                models: Vec::new(),
                usage: None,
            };
            page.finish_catalog_read(Some(vec![(catalog, "Test account".into())]));
            let pin = Pick::UnpinnedModel("provider".into(), "model".into());
            page.last_model_label = Some((pin.clone(), "Known model".into()));
            page.finish_catalog_read(None);
            assert_eq!(page.catalogs[0].0.account_id, "account");
            assert_eq!(page.control_label(&pin).as_deref(), Some("Known model"));
            page
        });
    }

    #[gpui::test]
    fn rejected_default_keeps_the_saved_choice_and_names_the_failure(
        cx: &mut gpui::TestAppContext,
    ) {
        cx.new(|cx| {
            let mut page = DefaultsPanel::new(crate::settings::tests::session(), cx);
            let mut saved = page.selection();
            saved.provider_id = "provider".into();
            saved.model_id = "saved".into();
            let configuration = Configuration {
                default_runtime: Some(saved.clone()),
                ..Configuration::default()
            };
            page.apply_configuration(configuration.clone());
            assert_eq!(
                page.finish_save(Err(ClientError::Forbidden)),
                Some(SAVE_ERROR)
            );
            page.apply_configuration(configuration);
            assert_eq!(page.selection(), saved);
            assert_eq!(
                page.finish_save(Err(ClientError::Offline)),
                Some(UNCONFIRMED)
            );
            assert_eq!(page.selection(), saved);
            page
        });
    }

    #[gpui::test]
    fn defaults_render_without_catalogs(cx: &mut gpui::TestAppContext) {
        let page = cx.add_window(|_, cx| DefaultsPanel::new(crate::settings::tests::session(), cx));
        page.update(cx, |page, window, cx| {
            let _ = page.render(window, cx);
        })
        .unwrap();
    }
}
