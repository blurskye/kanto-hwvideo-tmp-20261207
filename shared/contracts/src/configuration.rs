//! Selected-machine configuration shared by its authorized administrators.
//! No provider credentials or device appearance settings belong in this snapshot.
use crate::conversations::sessions::DefaultRuntimeSelection;
use serde::{Deserialize, Serialize};
pub const MAX_AGENT_NAME_BYTES: usize = 512;
pub const MAX_CONFIGURATION_BYTES: usize = 2 * 1024 * 1024;

mod context_editor;
pub mod operations;
pub use context_editor::*;
mod chat_budget;
pub use chat_budget::OrdinaryChatBudget;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppPreferences {
    pub display_name: String,
    #[serde(default)]
    pub prompts: crate::prompts::PromptSettings,
    pub composer_motion: bool,
    #[serde(default)]
    pub composer_stick_to_bottom: bool,
    #[serde(default = "default_true")]
    pub subagents_enabled: bool,
    #[serde(default)]
    pub model_rules: crate::providers::model_rules::ModelRules,
    #[serde(default)]
    pub context: ContextPreferences,
    #[serde(default)]
    pub editor: EditorPreferences,
    #[serde(default)]
    pub search: SearchSettings,
    /// Explicit installed instruction selection; grants/discovery never inject text.
    #[serde(default)]
    pub instruction_bundles: Vec<crate::extension_settings::ExtensionRef>,
    /// Explicit saved per-root limits; absence imposes no user-configured limit.
    #[serde(default)]
    pub chat_budget: Option<OrdinaryChatBudget>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct SearchSettings {
    pub mode: SearchMode,
    pub providers: Vec<String>,
    pub combine_model: Option<SearchModel>,
    /// Exact model ids, or a trailing * for a model family. Exact matches win.
    pub model_overrides: std::collections::BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SearchMode {
    #[default]
    Single,
    Combined,
    Raw,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SearchModel {
    pub provider_id: String,
    pub model_id: String,
}

impl SearchSettings {
    pub const ID_LIMIT: usize = 512;

    pub fn valid_id(id: &str) -> bool {
        !id.is_empty()
            && id == id.trim()
            && id.len() <= Self::ID_LIMIT
            && !id.chars().any(char::is_control)
    }

    pub fn valid(&self) -> bool {
        self.providers.len() <= 32
            && self.providers.iter().all(|s| Self::valid_id(s))
            && self
                .providers
                .iter()
                .collect::<std::collections::BTreeSet<_>>()
                .len()
                == self.providers.len()
            && self.model_overrides.len() <= 128
            && self
                .model_overrides
                .iter()
                .all(|(model, provider)| Self::valid_id(model) && Self::valid_id(provider))
            && self
                .combine_model
                .as_ref()
                .is_none_or(|m| Self::valid_id(&m.provider_id) && Self::valid_id(&m.model_id))
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Codemode {
    /// Normal tool calls only.
    Off,
    /// Normal tools plus `exec`, which runs JavaScript on QuickJS.
    On,
    /// Everything runs through `exec`; the model sees only that tool.
    #[default]
    Only,
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CompactionMode {
    #[default]
    Kanto,
    /// Prefer the adapter's native operation; unsupported capability uses the harness.
    Provider,
}
impl Default for AppPreferences {
    fn default() -> Self {
        Self {
            display_name: String::new(),
            prompts: Default::default(),
            composer_motion: true,
            composer_stick_to_bottom: false,
            subagents_enabled: true,
            model_rules: Default::default(),
            context: ContextPreferences::default(),
            editor: EditorPreferences::default(),
            search: SearchSettings::default(),
            instruction_bundles: Vec::new(),
            chat_budget: None,
        }
    }
}
#[cfg(test)]
mod tests;
fn default_true() -> bool {
    true
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct StoredAgent {
    pub id: String,
    pub name: String,
    #[serde(default = "default_true")]
    pub is_main_agent: bool,
    #[serde(default)]
    pub is_subagent: bool,
    pub description: String,
    pub icon: String,
    pub provider: String,
    pub model: String,
    pub default_thinking_variant: String,
    pub prompt: String,
    /// None inherits all available tools; an empty list disables tools.
    #[serde(default)]
    pub tools: Option<Vec<String>>,
    #[serde(default)]
    pub tail: Option<TailFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_selection: Option<crate::providers::pools::ModelSelection>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TailFile {
    pub path: String,
    pub every_turns: u16,
}
impl Default for TailFile {
    fn default() -> Self {
        Self {
            path: "tail.md".into(),
            every_turns: 10,
        }
    }
}
impl TailFile {
    pub fn valid(&self) -> bool {
        (1..=1000).contains(&self.every_turns) && Self::valid_path(&self.path)
    }

    pub fn valid_path(path: &str) -> bool {
        !path.is_empty()
            && path.len() <= 4096
            && !path.contains('\\')
            && !path.chars().any(char::is_control)
            && path.split('/').all(|part| !matches!(part, "" | "." | ".."))
    }
}
pub fn valid_machine_name(name: &str) -> bool {
    !name.trim().is_empty() && name.chars().count() <= 64 && !name.chars().any(char::is_control)
}

/// Id of the built-in Sisyphus profile that a fresh install seeds.
pub const SISYPHUS_AGENT_ID: &str = "coding";
pub const REVIEWER_AGENT_ID: &str = "reviewer";

/// The main agent a run uses when it names none: Sisyphus while it is still a
/// main agent, otherwise the first main agent in list order. `agents` lists
/// `(id, is_main_agent)` in list order. None when no main agent is left.
pub fn default_main_agent_id<'a>(
    agents: impl IntoIterator<Item = (&'a str, bool)>,
) -> Option<&'a str> {
    let mut first = None;
    for (id, is_main) in agents {
        if !is_main {
            continue;
        }
        if id == SISYPHUS_AGENT_ID {
            return Some(id);
        }
        first = first.or(Some(id));
    }
    first
}

/// One coherent revision covers preferences, independent profile roles and defaults.
/// Revision zero is never a writable observation.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct Configuration {
    pub revision: i64,
    /// A shared Kanto label, never an OS hostname or authorization identity.
    #[serde(deserialize_with = "Deserialize::deserialize")]
    pub machine_name: Option<String>,
    pub preferences: AppPreferences,
    pub agents: Vec<StoredAgent>,
    pub default_runtime: Option<DefaultRuntimeSelection>,
}

/// Delete a saved agent at the revision shown in its confirmation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeleteAgent {
    pub id: String,
    pub expected_revision: i64,
}

/// The main agent that takes over references, with its current display name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSuccessor {
    pub id: String,
    pub name: String,
}

/// What the confirmation can show before committing a deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentDeletion {
    pub revision: i64,
    pub successor: Option<AgentSuccessor>,
    pub bot_count: u64,
}

/// The saved configuration and the successor used by the committed deletion.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeletedAgent {
    pub configuration: Configuration,
    pub deletion: AgentDeletion,
}

/// Selectable groups for a saved agent's tool allowlist.
pub const AGENT_TOOL_GROUPS: [(&str, &str); 7] = [
    ("read", "Read files"),
    ("edit", "Edit files"),
    ("shell", "Run commands"),
    ("web", "Web search"),
    ("browser", "Browser"),
    ("subagents", "Subagents"),
    ("mcp", "MCP servers"),
];

/// The mock's read-only allowlist; execution access rules still apply.
pub const READ_ONLY_AGENT_TOOL_GROUPS: [&str; 2] = ["read", "web"];

impl Configuration {
    pub fn primary_prompt_agent(&self) -> &str {
        self.default_runtime
            .as_ref()
            .map(|selection| selection.agent_id.as_str())
            .filter(|id| self.agents.iter().any(|agent| agent.id == *id))
            .or_else(|| {
                default_main_agent_id(
                    self.agents
                        .iter()
                        .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
                )
            })
            .or_else(|| self.agents.first().map(|agent| agent.id.as_str()))
            .unwrap_or(SISYPHUS_AGENT_ID)
    }

    /// The named personal text block of the primary agent, not a shared prompt.
    pub fn primary_agent_prompt_text(&self) -> &str {
        self.preferences
            .prompts
            .personal_text(self.primary_prompt_agent())
    }

    pub fn set_primary_agent_prompt_text(&mut self, text: String) {
        let id = self.primary_prompt_agent().to_owned();
        self.preferences.prompts.set_personal_text(&id, text);
    }
}
