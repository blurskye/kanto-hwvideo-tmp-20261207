//! "Runs with": the composer's agent | model | effort picker over this bot's draft.
use super::*;
use crate::composer::{
    Category, Choice, ComposerEvent, ComposerState, ModelCatalogStatus, ModelChoice, RuntimeView,
};
use kanto_contracts::bots::NewBot;
use kanto_contracts::providers::{pools::ModelSelection, ThinkingVariant};

/// The effort a draft shows is always a real level: its own, else its agent's, else Medium, else
/// the model's first. Until the catalog loads, Medium stands in.
fn effort_label(
    draft: &NewBot,
    configuration: Option<&Configuration>,
    listed: Option<&ModelChoice>,
) -> String {
    let default = ThinkingVariant::Default.label();
    if !draft.thinking_variant.is_empty() && draft.thinking_variant != default {
        return draft.thinking_variant.clone();
    }
    let agent = configuration
        .into_iter()
        .flat_map(|configuration| configuration.agents.iter())
        .find(|agent| !draft.agent_id.is_empty() && agent.id == draft.agent_id)
        .map(|agent| agent.default_thinking_variant.clone())
        .filter(|level| !level.is_empty() && level != default);
    let medium = ThinkingVariant::Medium.label();
    let levels: Vec<&str> = listed
        .into_iter()
        .flat_map(|model| model.efforts.iter())
        .map(|effort| effort.id.as_str())
        .filter(|level| *level != default)
        .collect();
    if levels.is_empty() {
        return agent.unwrap_or_else(|| medium.to_owned());
    }
    agent
        .filter(|level| levels.contains(&level.as_str()))
        .or_else(|| levels.contains(&medium).then(|| medium.to_owned()))
        .unwrap_or_else(|| levels[0].to_owned())
}

/// What the pill shows for a draft: its agent, its model as the catalog names it, and its effort,
/// or "Unavailable" once the catalog says the model has no such level.
fn runtime_view(
    draft: &NewBot,
    configuration: Option<&Configuration>,
    models: &[ModelChoice],
    catalog: ModelCatalogStatus,
) -> RuntimeView {
    let agent = Some(if draft.agent_id.is_empty() {
        Choice {
            id: String::new(),
            label: NONE.to_owned(),
        }
    } else {
        Choice {
            id: draft.agent_id.clone(),
            label: configuration
                .into_iter()
                .flat_map(|c| c.agents.iter())
                .find(|agent| agent.id == draft.agent_id)
                .map_or_else(|| "Agent".to_owned(), |agent| agent.name.clone()),
        }
    });
    // A bot on an agent with no model of its own runs on the agent's, and shows it.
    let own = draft.model_selection.is_some() || !draft.model.is_empty();
    let from_agent = (!own && !draft.agent_id.is_empty())
        .then(|| {
            configuration
                .into_iter()
                .flat_map(|c| c.agents.iter())
                .find(|agent| agent.id == draft.agent_id)
        })
        .flatten();
    let (model_selection, provider_id, model_id) = match from_agent {
        Some(agent) => (&agent.model_selection, &agent.provider, &agent.model),
        None => (&draft.model_selection, &draft.provider, &draft.model),
    };
    // A model saved as provider and id alone (an agent's own) is still named as the catalog names it.
    let listed = match model_selection.as_ref() {
        Some(selection) => models
            .iter()
            .find(|model| model.selection.as_ref() == Some(selection)),
        None => (!model_id.is_empty())
            .then(|| {
                models
                    .iter()
                    .find(|model| model.provider() == provider_id.as_str() && &model.id == model_id)
            })
            .flatten(),
    };
    let (provider, model) = match model_selection {
        Some(ModelSelection::PoolAlias {
            pool_id, alias_id, ..
        }) => (
            "Pools".to_owned(),
            Some(Choice {
                id: format!("{pool_id}/{alias_id}"),
                label: listed.map_or_else(|| alias_id.clone(), |model| model.label.clone()),
            }),
        ),
        Some(ModelSelection::Direct {
            provider_id,
            model_id,
            ..
        }) => (
            provider_id.clone(),
            Some(Choice {
                id: model_id.clone(),
                label: listed.map_or_else(|| model_id.clone(), |model| model.label.clone()),
            }),
        ),
        None => (
            provider_id.clone(),
            (!model_id.is_empty()).then(|| Choice {
                id: model_id.clone(),
                label: listed.map_or_else(|| model_id.clone(), |model| model.label.clone()),
            }),
        ),
    };
    let label = effort_label(draft, configuration, listed);
    let offered = listed.map_or(catalog != ModelCatalogStatus::Ready, |model| {
        model.efforts.iter().any(|effort| effort.id == label)
    });
    let effort = if offered {
        Choice {
            id: label.clone(),
            label,
        }
    } else {
        Choice {
            id: String::new(),
            label: "Unavailable".to_owned(),
        }
    };
    RuntimeView {
        agent,
        provider,
        model,
        model_selection: model_selection.clone(),
        effort: Some(effort),
    }
}

/// A bot without an agent runs on its own prompts.
const NONE: &str = "None";

/// None first, then only the agents that can run a chat, by name, as the composer's list does.
fn main_agents(configuration: Option<&Configuration>) -> Option<Vec<Choice>> {
    configuration.map(|configuration| {
        std::iter::once(Choice {
            id: String::new(),
            label: NONE.to_owned(),
        })
        .chain(
            configuration
                .agents
                .iter()
                .filter(|agent| agent.is_main_agent)
                .map(|agent| Choice {
                    id: agent.id.clone(),
                    label: agent.name.clone(),
                }),
        )
        .collect()
    })
}

impl BotsPage {
    /// Every pool alias and every ready account's chat models, read the way the chat reads them.
    pub(super) fn load_model_catalogs(&mut self, cx: &mut Context<Self>) {
        if self.catalog_read.is_some() {
            return;
        }
        self.model_catalog = ModelCatalogStatus::Loading;
        let connection = self.session.connection.clone();
        self.catalog_read = Some(crate::net::run_owned(
            cx,
            async move {
                let mut models = Vec::new();
                let mut failed = false;
                match crate::chat::read_pool_models(&connection).await {
                    Ok(pools) => models.extend(pools),
                    Err(_) => failed = true,
                }
                for provider in kanto_contracts::providers::inventory::all_providers() {
                    match crate::chat::read_provider_models(&connection, provider.id, None).await {
                        Ok(batch) => {
                            for account in batch.into_values() {
                                match account {
                                    Ok(choices) => models.extend(choices),
                                    Err(_) => failed = true,
                                }
                            }
                        }
                        Err(_) => failed = true,
                    }
                }
                Ok::<_, ()>((models, failed))
            },
            |page, result, cx| {
                page.catalog_read = None;
                if let Ok((models, failed)) = result {
                    page.models = models.into();
                    page.model_catalog = if failed {
                        ModelCatalogStatus::Incomplete
                    } else {
                        ModelCatalogStatus::Ready
                    };
                    page.seed_new();
                }
                cx.notify();
            },
        ));
        cx.notify();
    }

    pub(super) fn runtime_event(
        &mut self,
        _: Entity<crate::composer::Composer>,
        event: &ComposerEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            ComposerEvent::CategoryOpened(Category::Model | Category::Effort)
                if self.model_catalog != ModelCatalogStatus::Ready =>
            {
                self.load_model_catalogs(cx)
            }
            ComposerEvent::CategoryOpened(Category::Agent) if self.configuration.is_none() => {
                self.load_configuration(cx)
            }
            ComposerEvent::Model(selection) => self.choose_model(selection.clone(), cx),
            ComposerEvent::Agent(agent_id) => self.choose_agent(agent_id.clone(), cx),
            ComposerEvent::Effort(label) => self.choose_effort(label.clone(), cx),
            _ => {}
        }
    }

    fn choose_agent(&mut self, agent_id: String, cx: &mut Context<Self>) {
        let main = main_agents(self.configuration.as_ref())
            .is_some_and(|agents| agents.iter().any(|agent| agent.id == agent_id));
        if self.busy || !main {
            return;
        }
        if let Some(editor) = &mut self.editor {
            editor.draft.agent_id = agent_id;
        }
        self.sync_agent_stack(cx);
        cx.notify();
    }

    fn choose_effort(&mut self, label: String, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if let Some(editor) = &mut self.editor {
            editor.draft.thinking_variant = label;
            cx.notify();
        }
    }

    /// A pool alias keeps no provider or model of its own, as an agent's pool pick does.
    fn choose_model(&mut self, selection: ModelSelection, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(editor) = &mut self.editor else {
            return;
        };
        let (provider, model) = match &selection {
            ModelSelection::Direct {
                provider_id,
                model_id,
                ..
            } => (provider_id.clone(), model_id.clone()),
            ModelSelection::PoolAlias { .. } => (String::new(), String::new()),
        };
        editor.draft.provider = provider;
        editor.draft.model = model;
        editor.draft.model_selection = Some(selection);
        // Changing model does not silently replace an effort pin.
        cx.notify();
    }

    pub(super) fn model_section(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let editor = self.editor.as_ref().unwrap();
        let state = ComposerState {
            runtime: runtime_view(
                &editor.draft,
                self.configuration.as_ref(),
                &self.models,
                self.model_catalog,
            ),
            models: (self.model_catalog != ModelCatalogStatus::Idle).then(|| self.models.to_vec()),
            model_catalog: self.model_catalog,
            agents: main_agents(self.configuration.as_ref()),
            ..ComposerState::default()
        };
        self.runtime
            .update(cx, |picker, cx| picker.set_state(state, cx));
        // The settings row's two lines: a 14px title, then the 12.5px meta.
        let label = super::super::layout::row_text("Runs with", "Agent, model and effort", theme);
        compact_section(
            "Model",
            div(),
            card(theme).child(
                div()
                    .min_h(px(56.))
                    .px(px(12.))
                    .py(px(7.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(super::super::layout::row_icon(
                        crate::icons::KIT_BRAIN,
                        theme,
                    ))
                    .child(label)
                    .child(self.runtime.clone()),
            ),
            theme,
        )
        .into_any_element()
    }

    /// Closing the page or the bot takes its open list with it.
    pub(super) fn dismiss_runtime(&self, cx: &mut Context<Self>) {
        self.runtime
            .update(cx, |picker, cx| picker.dismiss_menu(cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(value: serde_json::Value) -> NewBot {
        serde_json::from_value(value).unwrap()
    }

    fn model(selection: ModelSelection, id: &str, label: &str, efforts: &[&str]) -> ModelChoice {
        ModelChoice {
            speeds: Vec::new(),
            selection: Some(selection),
            id: id.into(),
            label: label.into(),
            notice: None,
            account_label: None,
            stale: false,
            context_window: None,
            efforts: efforts
                .iter()
                .map(|effort| Choice {
                    id: (*effort).into(),
                    label: (*effort).into(),
                })
                .collect(),
        }
    }

    #[test]
    fn the_pill_names_the_catalog_model_and_marks_an_effort_it_lacks() {
        let selection = ModelSelection::Direct {
            provider_id: "openai".into(),
            account_id: "work".into(),
            model_id: "gpt".into(),
            protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiResponses,
        };
        let mut bot = draft(serde_json::json!({
            "name":"Reviewer", "agent_id":"coding", "provider":"openai", "model":"gpt",
            "thinking_variant":"High", "model_selection": selection,
        }));
        let models = [model(selection.clone(), "gpt", "GPT", &["Default", "High"])];
        let view = runtime_view(&bot, None, &models, ModelCatalogStatus::Ready);
        assert_eq!(view.provider, "openai");
        assert_eq!(view.model.unwrap().label, "GPT");
        assert_eq!(view.effort.unwrap().id, "High");
        bot.thinking_variant = "Max".into();
        let view = runtime_view(&bot, None, &models, ModelCatalogStatus::Ready);
        assert_eq!(view.effort.unwrap().label, "Unavailable");
        // Before the catalog answers, the saved level stands.
        let view = runtime_view(&bot, None, &[], ModelCatalogStatus::Loading);
        assert_eq!(view.effort.unwrap().id, "Max");
        // With no level of its own it shows a real one: the model offers no Medium, so its first.
        bot.thinking_variant.clear();
        let view = runtime_view(&bot, None, &models, ModelCatalogStatus::Ready);
        assert_eq!(view.effort.unwrap().id, "High");
        bot.thinking_variant = ThinkingVariant::Default.label().into();
        let view = runtime_view(&bot, None, &[], ModelCatalogStatus::Loading);
        assert_eq!(view.effort.unwrap().id, "Medium");
    }

    #[test]
    fn a_pool_shows_under_pools_and_only_main_agents_are_offered() {
        let selection = ModelSelection::PoolAlias {
            pool_id: "team".into(),
            alias_id: "fast".into(),
            revision: 3,
        };
        let bot = draft(serde_json::json!({
            "name":"Reviewer", "agent_id":"retired", "model_selection": selection,
        }));
        let configuration = Configuration {
            agents: vec![
                serde_json::from_value(serde_json::json!({
                    "id":"retired", "name":"Researcher", "is_main_agent":false,
                    "description":"", "icon":"", "provider":"", "model":"", "default_thinking_variant":"", "prompt":""
                }))
                .unwrap(),
                serde_json::from_value(serde_json::json!({
                    "id":"coding", "name":"Coding", "is_main_agent":true,
                    "description":"", "icon":"", "provider":"", "model":"", "default_thinking_variant":"", "prompt":""
                }))
                .unwrap(),
            ],
            ..Default::default()
        };
        let models = [model(selection, "team/fast", "Team / Fast", &[])];
        let view = runtime_view(
            &bot,
            Some(&configuration),
            &models,
            ModelCatalogStatus::Ready,
        );
        assert_eq!(view.provider, "Pools");
        assert_eq!(view.model.unwrap().id, "team/fast");
        // A saved agent that can't run a chat keeps its name on the pill but isn't offered.
        assert_eq!(view.agent.unwrap().label, "Researcher");
        let offered: Vec<_> = main_agents(Some(&configuration))
            .unwrap()
            .into_iter()
            .map(|agent| agent.id)
            .collect();
        assert_eq!(offered, ["", "coding"]);
        // No agent reads None on the pill.
        let none = draft(serde_json::json!({ "name":"Reviewer", "agent_id":"" }));
        let view = runtime_view(
            &none,
            Some(&configuration),
            &[],
            ModelCatalogStatus::Loading,
        );
        assert_eq!(view.agent.unwrap().label, "None");
    }

    #[gpui::test]
    fn picking_a_model_enables_save_and_is_sent(cx: &mut gpui::TestAppContext) {
        crate::settings::tests::runtime(cx);
        let page = cx.add_window(|_, cx| {
            let trail = cx.new(|_| Trail::default());
            BotsPage::new(super::super::super::tests::session(), trail, cx)
        });
        page.update(cx, |page, window, cx| {
            page.bots = Some(vec![serde_json::from_value(serde_json::json!({
                "id":"bot", "revision":7, "created_at":1, "name":"Reviewer", "icon":"agent",
                "instructions":"Read carefully", "agent_id":"coding", "provider":"p", "model":"old", "thinking_variant":"High",
                "model_selection":{
                    "kind":"direct", "provider_id":"p", "account_id":"old-account",
                    "model_id":"old", "protocol":"OpenAiCompatible"
                }
            })).unwrap()]);
            page.open(Some(0), window, cx);
            let original = page
                .editor
                .as_ref()
                .unwrap()
                .draft
                .model_selection
                .clone()
                .unwrap();
            page.choose_model(original.clone(), cx);
            let editor = page.editor.as_ref().unwrap();
            assert!(!editor.can_save(false, cx));
            assert_eq!(editor.draft.model_selection, Some(original));
            let selection = ModelSelection::Direct {
                provider_id: "account-provider".into(),
                account_id: "account-one".into(),
                model_id: "new-model".into(),
                protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiResponses,
            };
            page.choose_model(selection.clone(), cx);
            let editor = page.editor.as_ref().unwrap();
            assert!(editor.can_save(false, cx));
            let sent = editor.update_request(cx).unwrap().draft;
            assert_eq!(sent.model_selection, Some(selection));
            assert_eq!((sent.provider.as_str(), sent.model.as_str(), sent.thinking_variant.as_str()), ("account-provider", "new-model", "High"));
            // A pool alias drops the direct provider and model, as an agent's pool pick does.
            let pool = ModelSelection::PoolAlias { pool_id: "team".into(), alias_id: "fast".into(), revision: 1 };
            page.choose_model(pool.clone(), cx);
            let sent = page.editor.as_ref().unwrap().update_request(cx).unwrap().draft;
            assert_eq!((sent.provider.as_str(), sent.model.as_str()), ("", ""));
            assert_eq!(sent.model_selection, Some(pool));
            page.choose_effort("Low".into(), cx);
            assert_eq!(page.editor.as_ref().unwrap().draft.thinking_variant, "Low");
        }).unwrap();
    }
}
