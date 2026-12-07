//! Account-discovered display metadata. No registry, endpoints or execution state.
use super::{SpeedVariant, ThinkingVariant};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountCatalog {
    pub provider_id: String,
    pub account_id: String,
    pub revision: i64,
    pub models: Vec<CatalogModelView>,
    #[serde(default)]
    pub usage: Option<super::usage::ProviderUsageView>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum CapabilityStatus<T> {
    Available {
        value: T,
    },
    #[default]
    Unavailable,
}
impl<T> CapabilityStatus<T> {
    pub fn available(value: T) -> Self {
        Self::Available { value }
    }
    pub fn value(&self) -> Option<&T> {
        match self {
            Self::Available { value } => Some(value),
            Self::Unavailable => None,
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReasoningWireFormat {
    OpenAiCompatibleEffort,
    OpenRouterEffort,
    OpenAiResponsesEffort,
    AnthropicAdaptiveEffort,
    AnthropicManualEffort,
    GeminiThinkingLevel,
    GeminiThinkingBudget,
    /// Claude Code's `--effort` flag on the session's command line.
    ClaudeCodeEffort,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ModelLifecycleStatus {
    Active,
    Preview,
    Beta,
    Deprecated,
    Retired,
    Unavailable,
}
impl ModelLifecycleStatus {
    #[must_use]
    pub fn is_selectable(self) -> bool {
        !matches!(self, Self::Deprecated | Self::Retired | Self::Unavailable)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReasoningCapabilities {
    pub supported: bool,
    pub variants: Vec<ThinkingVariant>,
    pub wire_format: CapabilityStatus<ReasoningWireFormat>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SpeedWireFormat {
    OpenAiResponsesServiceTier,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SpeedCapabilities {
    pub supported: bool,
    pub variants: Vec<SpeedVariant>,
    pub wire_format: CapabilityStatus<SpeedWireFormat>,
    /// Shown when a non-default variant with cost or allowance impact is chosen.
    #[serde(default)]
    pub notice: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct ModelCapabilities {
    pub input_modalities: CapabilityStatus<Vec<String>>,
    pub output_modalities: CapabilityStatus<Vec<String>>,
    pub context_window: CapabilityStatus<u64>,
    pub max_input_tokens: CapabilityStatus<u64>,
    pub max_output_tokens: CapabilityStatus<u64>,
    pub reasoning: CapabilityStatus<ReasoningCapabilities>,
    #[serde(default)]
    pub speed: CapabilityStatus<SpeedCapabilities>,
    #[serde(default)]
    pub lifecycle_status: CapabilityStatus<ModelLifecycleStatus>,
}
/// A model descriptor obtained from an authenticated provider catalog.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ModelPricing {
    pub input: Option<f64>,
    pub output: Option<f64>,
    pub cache_read: Option<f64>,
    pub cache_write: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum ModelProtocol {
    OpenAiCompatible,
    OpenAiResponses,
    AnthropicMessages,
    AlibabaChatCompletions,
    RadiusMessages,
    /// Official Claude runtime session; never an HTTP message shape.
    ClaudeAgentSdk,
}
impl ModelProtocol {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::OpenAiCompatible => "OpenAI compatible",
            Self::OpenAiResponses => "OpenAI Responses",
            Self::AnthropicMessages => "Anthropic Messages",
            Self::AlibabaChatCompletions => "Alibaba chat completions",
            Self::RadiusMessages => "Radius Messages",
            Self::ClaudeAgentSdk => "Claude Agent SDK session",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CatalogModelView {
    pub id: String,
    pub label: String,
    /// The family the provider inventory names, e.g. "claude-opus"; absent when
    /// it names none. Pools group the same model across accounts by it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub family: Option<String>,
    pub protocol: ModelProtocol,
    #[serde(default)]
    pub speed_variants: Vec<SpeedVariant>,
    pub supports_forced_tool_choice: bool,
    /// Operations this model declares. Chat pickers list only conversation models.
    pub operations: Vec<crate::providers::operations::ProviderOperation>,
    pub capabilities: ModelCapabilities,
    #[serde(default)]
    pub selection_notice: Option<String>,
    pub cached_at: i64,
}
impl CatalogModelView {
    /// Chat pickers list only models that declare the conversation operation.
    #[must_use]
    pub fn is_conversation(&self) -> bool {
        self.operations
            .contains(&crate::providers::operations::ProviderOperation::Conversation)
    }
}
