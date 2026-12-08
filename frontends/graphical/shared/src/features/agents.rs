//! Saved agent profiles: Settings › Agents and the composer's agent picks.
mod desktop;
#[cfg(test)]
mod desktop_tests;
mod page;
#[cfg(test)]
mod preservation_tests;
pub(crate) mod saving;
mod settings;
pub(crate) mod state;
use crate::features::agents::state::AgentConfig;
use crate::features::provider_catalog::state::ProviderAccountStatus;
use crate::models::AppState;
pub(crate) use desktop::AgentsSettings;
use dioxus::prelude::*;
use kanto_contracts::configuration::StoredAgent;

impl AppState {
    pub(crate) fn published_agents(&self) -> &[StoredAgent] {
        self.configuration
            .as_ref()
            .map_or(&[], |saved| saved.agents.as_slice())
    }

    pub(crate) fn active_agent(&self) -> Option<&StoredAgent> {
        let id = self.effective_agent_id();
        self.published_agents()
            .iter()
            .find(|agent| agent.id == id && agent.is_main_agent)
    }

    pub(crate) fn chat_agent_unavailable(&self) -> bool {
        self.configuration.is_some()
            && !self.runtime.selected_agent_id.is_empty()
            && self.active_agent().is_none()
    }

    pub(crate) fn chat_agent_label(&self) -> String {
        if self.chat_agent_unavailable() {
            let id = &self.runtime.selected_agent_id;
            let name = self
                .published_agents()
                .iter()
                .find(|agent| &agent.id == id)
                .map_or(id.as_str(), |agent| agent.name.as_str());
            return format!("{name} · Unavailable");
        }
        self.active_agent()
            .map_or_else(|| "Agent".into(), |agent| agent.name.clone())
    }

    pub(crate) fn select_chat_agent(&mut self, id: &str) -> bool {
        let Some(agent) = self
            .published_agents()
            .iter()
            .find(|agent| agent.id == id && agent.is_main_agent)
            .cloned()
        else {
            return false;
        };
        self.select_agent_runtime(state::agent_from_store(agent));
        true
    }
    /// The agent a send uses now. A blank choice means no pick, so it follows the
    /// current roster's default main agent, the same rule the backend applies.
    pub(crate) fn effective_agent_id(&self) -> String {
        if !self.runtime.selected_agent_id.is_empty() {
            return self.runtime.selected_agent_id.clone();
        }
        kanto_contracts::configuration::default_main_agent_id(
            self.published_agents()
                .iter()
                .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
        )
        .unwrap_or_default()
        .to_owned()
    }
    /// The agent's display name, or the id itself when no agent has that id.
    pub(crate) fn agent_name(&self, id: &str) -> String {
        self.agents
            .items
            .iter()
            .find(|agent| agent.id == id)
            .map_or_else(|| id.to_owned(), |agent| agent.name.clone())
    }
    pub(crate) fn select_agent_runtime(&mut self, agent: AgentConfig) {
        let effort = agent.thinking_variant();
        let ready = self.auth.accounts.iter().any(|account| {
            account.provider_id == agent.provider && account.status == ProviderAccountStatus::Ready
        });
        self.runtime.selection_epoch = Default::default();
        self.runtime.selected_agent_id = agent.id;
        if !agent.is_main_agent && agent.is_subagent {
            self.runtime.model_selection = agent.model_selection.clone();
            self.runtime.pool_label = agent
                .model_selection
                .as_ref()
                .map(|_| "Saved delegated pool alias".into());
        }
        if !agent.is_main_agent && agent.is_subagent && ready && !agent.model.trim().is_empty() {
            self.runtime.provider = agent.provider;
            self.runtime.selected_model = agent.model;
            self.runtime.model_override = None;
        }
        self.runtime.selected_thinking_variant = effort;
        self.runtime.thinking_override = None;
    }
}
pub(crate) fn edit_agent(
    app: &mut Signal<AppState>,
    id: &str,
    update: impl FnOnce(&mut AgentConfig),
) {
    // An edit made while a save is in flight stays in the draft; the next
    // save carries it.
    app.with_mut(|state| {
        if let Some(agent) = state.agents.items.iter_mut().find(|agent| agent.id == id) {
            let previous = agent.clone();
            update(agent);
            if *agent != previous {
                state.configuration_edit.edited();
                state.configuration_status = "Unsaved agent changes".into();
            }
        }
    });
}
pub(crate) fn update_agent_name(app: &mut Signal<AppState>, id: &str, value: String) {
    edit_agent(app, id, |a| a.name = value);
}
pub(crate) fn update_agent_main_role(app: &mut Signal<AppState>, id: &str, value: bool) {
    edit_agent(app, id, |a| a.is_main_agent = value);
}
pub(crate) fn update_agent_subagent_role(app: &mut Signal<AppState>, id: &str, value: bool) {
    edit_agent(app, id, |a| a.is_subagent = value);
}
pub(crate) fn update_agent_description(app: &mut Signal<AppState>, id: &str, value: String) {
    edit_agent(app, id, |a| a.description = value);
}
pub(crate) fn update_agent_provider(app: &mut Signal<AppState>, id: &str, value: String) {
    edit_agent(app, id, |a| {
        a.provider = value;
        a.model_selection = None;
    });
}
pub(crate) fn update_agent_model(app: &mut Signal<AppState>, id: &str, value: String) {
    edit_agent(app, id, |a| {
        a.model = value;
        a.model_selection = None;
    });
}
pub(crate) fn update_agent_prompt(app: &mut Signal<AppState>, id: &str, value: String) {
    edit_agent(app, id, |a| a.prompt = value);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn main_agent_keeps_exact_chat_pin_and_disabled_profiles_are_not_enabled() {
        let mut state = AppState::default();
        state.runtime.provider = "chat-provider".into();
        state.runtime.selected_model = "chat-model".into();
        let agent = AgentConfig {
            tools: None,
            id: "main".into(),
            name: "Main".into(),
            is_main_agent: true,
            is_subagent: false,
            description: String::new(),
            icon: "agent".into(),
            provider: "agent-provider".into(),
            model: "agent-model".into(),
            model_selection: None,
            default_thinking_variant: Default::default(),
            prompt: String::new(),
            tail: None,
        };
        state.configuration = Some(kanto_contracts::configuration::Configuration {
            agents: vec![stored_main_agent("main", "Main")],
            ..Default::default()
        });
        state.select_agent_runtime(agent);
        assert_eq!(state.effective_provider(), "chat-provider");
        assert_eq!(state.effective_model(), "chat-model");
        assert_eq!(state.active_agent().unwrap().id, "main");

        state.configuration.as_mut().unwrap().agents[0].is_main_agent = false;
        assert!(state.active_agent().is_none());
        assert!(state.chat_agent_unavailable());
        assert_eq!(state.chat_agent_label(), "Main · Unavailable");
        assert_eq!(state.effective_agent_id(), "main");
    }

    fn stored_main_agent(id: &str, name: &str) -> kanto_contracts::configuration::StoredAgent {
        kanto_contracts::configuration::StoredAgent {
            tools: None,
            id: id.into(),
            name: name.into(),
            is_main_agent: true,
            is_subagent: false,
            description: String::new(),
            icon: "agent".into(),
            provider: String::new(),
            model: String::new(),
            default_thinking_variant: "Default".into(),
            prompt: String::new(),
            tail: None,
            model_selection: None,
        }
    }

    #[test]
    fn a_machine_without_a_saved_runtime_starts_on_the_default_main_agent() {
        let bootstrap = crate::features::bootstrap::AppBootstrap {
            configuration: Some(kanto_contracts::configuration::Configuration {
                agents: vec![
                    stored_main_agent("writer", "Writer"),
                    stored_main_agent("coding", "Sisyphus"),
                ],
                ..Default::default()
            }),
            ..Default::default()
        };
        let state = bootstrap.into_app_state();
        assert_eq!(state.effective_agent_id(), "coding");
        assert_eq!(
            state.active_agent().map(|agent| agent.name.as_str()),
            Some("Sisyphus")
        );
    }

    #[test]
    fn a_chat_saved_without_an_agent_shows_the_default_main_agent() {
        let mut state = AppState::default();
        state.configuration = Some(kanto_contracts::configuration::Configuration {
            agents: vec![
                stored_main_agent("writer", "Writer"),
                stored_main_agent("coding", "Sisyphus"),
            ],
            ..Default::default()
        });
        // A chat whose first run named no agent stores a blank agent id.
        state.apply_runtime_selection(
            &kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
                model_selection: None,
                agent_id: String::new(),
                provider_id: "provider".into(),
                model_id: "model".into(),
                thinking_variant: kanto_contracts::providers::ThinkingVariant::Default,
            },
        );
        assert_eq!(
            state.active_agent().map(|agent| agent.name.as_str()),
            Some("Sisyphus")
        );
    }

    #[test]
    fn a_blank_choice_follows_a_main_agent_added_after_startup() {
        let mut state = AppState::default();
        assert!(state.active_agent().is_none(), "no roster, no agent");
        state.configuration = Some(kanto_contracts::configuration::Configuration {
            agents: vec![stored_main_agent("writer", "Writer")],
            ..Default::default()
        });
        assert_eq!(
            state.active_agent().map(|agent| agent.name.as_str()),
            Some("Writer")
        );
    }

    #[test]
    fn a_blank_choice_follows_the_roster_after_the_default_is_removed() {
        let mut state = AppState::default();
        state.configuration = Some(kanto_contracts::configuration::Configuration {
            agents: vec![
                stored_main_agent("coding", "Sisyphus"),
                stored_main_agent("writer", "Writer"),
            ],
            ..Default::default()
        });
        // A chat saved without an agent stores nothing: the roster decides at send time.
        state.apply_runtime_selection(
            &kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
                model_selection: None,
                agent_id: String::new(),
                provider_id: "provider".into(),
                model_id: "model".into(),
                thinking_variant: kanto_contracts::providers::ThinkingVariant::Default,
            },
        );
        assert_eq!(state.runtime.selected_agent_id, "");
        state
            .agents
            .items
            .push(state::agent_from_store(stored_main_agent("draft", "Draft")));
        assert_eq!(state.effective_agent_id(), "coding");
        assert!(!state.select_chat_agent("draft"));
        state
            .configuration
            .as_mut()
            .unwrap()
            .agents
            .retain(|agent| agent.id != "coding");
        assert_eq!(state.effective_agent_id(), "writer");
        assert_eq!(
            state.active_agent().map(|agent| agent.name.as_str()),
            Some("Writer")
        );
    }
}
