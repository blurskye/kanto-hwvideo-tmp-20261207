//! Saved agent profile roster state owned by the agents feature.
use kanto_contracts::configuration::StoredAgent;
use kanto_contracts::providers::ThinkingVariant;

#[derive(Clone, PartialEq, Default)]
pub(crate) struct AgentStore {
    pub(crate) items: Vec<AgentConfig>,
    pub(crate) save_conflict: Option<super::saving::SavedConflict>,
}

#[derive(Clone, PartialEq)]
pub(crate) struct AgentConfig {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) is_main_agent: bool,
    pub(crate) is_subagent: bool,
    pub(crate) description: String,
    pub(crate) icon: String,
    pub(crate) provider: String,
    pub(crate) model: String,
    pub(crate) model_selection: Option<kanto_contracts::providers::pools::ModelSelection>,
    pub(crate) default_thinking_variant: String,
    pub(crate) prompt: String,
    pub(crate) tools: Option<Vec<String>>,
    pub(crate) tail: Option<kanto_contracts::configuration::TailFile>,
}

/// Presentation only; durable Bot.id remains a separate runtime identity.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct AgentsPage {
    pub selected_id: Option<String>,
    pub detail_open: bool,
    /// A duplicate not added yet, and the agent whose prompt stack it copies.
    pub stack_from: Option<(String, String)>,
}
impl AgentsPage {
    pub fn back(&mut self) -> bool {
        if self.detail_open {
            self.detail_open = false;
            true
        } else {
            false
        }
    }
}

pub(crate) fn is_last_subagent(agents: &[AgentConfig], agent_id: &str) -> bool {
    kanto_frontend_shared::presentation::agents::is_last_subagent(
        agents
            .iter()
            .map(|agent| (agent.id.as_str(), agent.is_subagent)),
        agent_id,
    )
}

pub(crate) fn agent_from_store(agent: StoredAgent) -> AgentConfig {
    AgentConfig {
        id: agent.id,
        name: agent.name,
        is_main_agent: agent.is_main_agent,
        is_subagent: agent.is_subagent,
        description: agent.description,
        icon: agent.icon,
        provider: agent.provider,
        model: agent.model,
        model_selection: agent.model_selection,
        default_thinking_variant: agent.default_thinking_variant,
        prompt: agent.prompt,
        tail: agent.tail,
        tools: agent.tools,
    }
}

impl From<&AgentConfig> for StoredAgent {
    fn from(agent: &AgentConfig) -> Self {
        Self {
            id: agent.id.clone(),
            name: agent.name.clone(),
            is_main_agent: agent.is_main_agent,
            is_subagent: agent.is_subagent,
            description: agent.description.clone(),
            icon: agent.icon.clone(),
            provider: agent.provider.clone(),
            model: agent.model.clone(),
            model_selection: agent.model_selection.clone(),
            default_thinking_variant: agent.default_thinking_variant.clone(),
            prompt: agent.prompt.clone(),
            tail: agent.tail.clone(),
            tools: agent.tools.clone(),
        }
    }
}

impl AgentConfig {
    pub(crate) fn thinking_variant(&self) -> ThinkingVariant {
        ThinkingVariant::from_label(&self.default_thinking_variant)
    }
}

pub(super) fn thinking_variant_from_store(value: &str) -> Option<ThinkingVariant> {
    let variant = ThinkingVariant::from_label(value);
    (variant.label() == value).then_some(variant)
}

pub(super) fn effort_choices(
    saved: &str,
    available: &[kanto_contracts::providers::metadata::ThinkingOption],
) -> (
    String,
    Vec<crate::components::shared::dropdown::DropdownOption>,
) {
    use crate::components::shared::dropdown::DropdownOption;
    let mut options = available
        .iter()
        .filter(|effort| effort.variant != ThinkingVariant::Default)
        .map(|effort| DropdownOption {
            value: effort.variant.label().into(),
            label: effort.label.into(),
        })
        .collect::<Vec<_>>();
    if thinking_variant_from_store(saved).is_some() {
        return (saved.to_owned(), options);
    }
    if options.is_empty() {
        options.push(DropdownOption {
            value: "None".into(),
            label: "None".into(),
        });
    }
    options.insert(
        0,
        DropdownOption {
            value: String::new(),
            label: format!("Unsupported: {saved}"),
        },
    );
    (String::new(), options)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn warns_only_when_disabling_the_last_subagent() {
        let agent = |id: &str, is_subagent| AgentConfig {
            tools: None,
            id: id.into(),
            name: id.into(),
            is_main_agent: true,
            is_subagent,
            description: String::new(),
            icon: "agent".into(),
            provider: String::new(),
            model: String::new(),
            model_selection: None,
            default_thinking_variant: ThinkingVariant::Medium.label().into(),
            prompt: String::new(),
            tail: None,
        };
        assert!(is_last_subagent(&[agent("one", true)], "one"));
        assert!(!is_last_subagent(
            &[agent("one", true), agent("two", true)],
            "one"
        ));
        assert!(!is_last_subagent(&[agent("one", false)], "one"));
    }

    #[test]
    fn stored_agent_projection_keeps_role_model_and_thinking() {
        let agent = agent_from_store(StoredAgent {
            tools: None,
            id: "reviewer".into(),
            name: "Reviewer".into(),
            is_main_agent: false,
            is_subagent: true,
            description: "Checks changes".into(),
            icon: "agent".into(),
            provider: "opencode-go".into(),
            model: "deepseek-v4.1-flash".into(),
            model_selection: None,
            default_thinking_variant: "High".into(),
            prompt: "Review carefully".into(),
            tail: None,
        });
        assert_eq!(agent.id, "reviewer");
        assert!(!agent.is_main_agent && agent.is_subagent);
        assert_eq!(agent.provider, "opencode-go");
        assert_eq!(agent.model, "deepseek-v4.1-flash");
        assert_eq!(agent.thinking_variant(), ThinkingVariant::High);
    }
}
