//! Saved inference routes. Public intent is deliberately not execution authority.
use super::{
    catalog::{ModelCapabilities, ModelProtocol},
    operations::ProviderOperation,
    ThinkingVariant,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ModelSelection {
    Direct {
        provider_id: String,
        account_id: String,
        model_id: String,
        protocol: ModelProtocol,
    },
    PoolAlias {
        pool_id: String,
        alias_id: String,
        revision: i64,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RoutingStrategy {
    #[default]
    QuotaAware,
    Ordered,
    Weighted,
    RoundRobin,
    SoonestReset,
}

/// Minimum semantics, never repaired by dropping context, tools or modalities.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CapabilityRequirements {
    pub operation: ProviderOperation,
    pub input_tokens: u64,
    pub output_tokens: u64,
    pub input_modalities: Vec<String>,
    pub output_modalities: Vec<String>,
    pub tools: bool,
    pub forced_tool_choice: bool,
    pub reasoning: Option<ThinkingVariant>,
}
impl Default for CapabilityRequirements {
    fn default() -> Self {
        Self {
            operation: ProviderOperation::Conversation,
            input_tokens: 0,
            output_tokens: 0,
            input_modalities: vec!["text".into()],
            output_modalities: vec!["text".into()],
            tools: false,
            forced_tool_choice: false,
            reasoning: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolMember {
    pub provider_id: String,
    pub account_id: String,
    pub enabled: bool,
    pub priority: u16,
    pub weight: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TargetDraft {
    /// None creates an identity on Save. A supplied ID must already belong here.
    pub id: Option<String>,
    pub provider_id: String,
    pub account_id: String,
    /// Exact discovered upstream slug. No normalization or name matching.
    pub model_id: String,
    pub protocol: ModelProtocol,
    pub enabled: bool,
    pub priority: Option<u16>,
    pub weight: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AliasDraft {
    pub id: Option<String>,
    pub slug: String,
    pub label: String,
    /// Explicit user-declared same-model identity/version, not provider verification.
    pub declared_identity: String,
    pub requirements: CapabilityRequirements,
    pub targets: Vec<TargetDraft>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolLimits {
    pub concurrent_operations: u16,
    /// Lifetime admitted physical attempts, not a misleading calendar reset.
    pub physical_attempts: Option<u64>,
    /// Conservative input+output token reservations; different tokenizers are not capacity.
    pub reserved_tokens: Option<u64>,
}
impl Default for PoolLimits {
    fn default() -> Self {
        Self {
            concurrent_operations: 1,
            physical_attempts: None,
            reserved_tokens: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolDraft {
    pub slug: String,
    pub label: String,
    pub description: String,
    pub paused: bool,
    pub members: Vec<PoolMember>,
    pub aliases: Vec<AliasDraft>,
    pub strategy: RoutingStrategy,
    /// At most two alternate routes. Ambiguous/partial results never qualify.
    pub max_alternates: u8,
    pub limits: PoolLimits,
    /// Explicit spending policy. Old pools/defaults remain ManualOnly.
    #[serde(default = "manual_reset_policy")]
    pub reset_policy: super::usage::reporting::ResetPolicy,
}
impl PoolDraft {
    /// Copies configuration into a paused pool with new alias and route identities.
    pub fn duplicate(mut self, slug: String, label: String) -> Self {
        self.slug = slug;
        self.label = label;
        self.paused = true;
        for alias in &mut self.aliases {
            alias.id = None;
            for target in &mut alias.targets {
                target.id = None;
            }
        }
        self
    }
}

fn manual_reset_policy() -> super::usage::reporting::ResetPolicy {
    super::usage::reporting::ResetPolicy::ManualOnly
}
impl Default for PoolDraft {
    fn default() -> Self {
        Self {
            slug: String::new(),
            label: String::new(),
            description: String::new(),
            paused: false,
            members: vec![],
            aliases: vec![],
            strategy: RoutingStrategy::QuotaAware,
            max_alternates: 2,
            limits: PoolLimits::default(),
            reset_policy: manual_reset_policy(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavePool {
    /// None + revision 0 creates; existing IDs use aggregate CAS.
    pub pool_id: Option<String>,
    pub expected_revision: i64,
    pub draft: PoolDraft,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolRevision {
    pub pool_id: String,
    pub expected_revision: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DuplicatePool {
    pub source: PoolRevision,
    pub slug: String,
    pub label: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolView {
    pub id: String,
    pub revision: i64,
    pub retired: bool,
    /// A default pool is scoped to this provider and this principal, not global active account.
    pub default_provider: Option<String>,
    pub configuration: PoolDraft,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolPage {
    pub pools: Vec<PoolView>,
    pub next_after: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListPools {
    pub after: Option<String>,
    pub limit: u16,
}
impl Default for ListPools {
    fn default() -> Self {
        Self {
            after: None,
            limit: 50,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PoolActivityRequest {
    pub pool_id: String,
    pub after_sequence: u64,
    pub limit: u16,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PoolChange {
    Save,
    AccountRemoved,
    Retire,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolActivity {
    pub sequence: u64,
    pub revision: i64,
    pub change: PoolChange,
    pub at: i64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolActivityPage {
    pub pool_id: String,
    pub changes: Vec<PoolActivity>,
    pub next_after: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreflightPool {
    pub selection: ModelSelection,
    pub requirements: CapabilityRequirements,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteUnavailable {
    PoolPaused,
    PoolRetired,
    MembershipDisabled,
    OwnershipLost,
    CatalogUnavailable,
    ModelMissing,
    ProtocolChanged,
    OperationUnsupported,
    ContextUnknown,
    ContextTooSmall,
    OutputUnknown,
    OutputTooSmall,
    OutputBoundUnsupported,
    InputUnsupported,
    OutputUnsupported,
    ToolsUnknown,
    ToolsUnsupported,
    ReasoningUnsupported,
    ForcedChoiceUnsupported,
    AccountDisabled,
    CoolingDown,
    QuotaExhausted,
    QuotaRankingUnavailable,
    SharedCapacity,
    PoolLimit,
    ConfigurationChanged,
    OpaqueContinuity,
    EngineUnsupported,
}
impl RouteUnavailable {
    pub fn label(self) -> &'static str {
        match self {
            Self::PoolPaused => "Pool is paused",
            Self::PoolRetired => "Pool is retired",
            Self::MembershipDisabled => "Membership or target is disabled",
            Self::OwnershipLost => "Account isn't available",
            Self::CatalogUnavailable => "Refresh the account catalog",
            Self::ModelMissing => "Model is no longer offered by this account",
            Self::ProtocolChanged => "Exact protocol changed",
            Self::OperationUnsupported => "Provider doesn't support this",
            Self::ContextUnknown => "Context size is unknown",
            Self::ContextTooSmall => "Context is too large for this model",
            Self::OutputUnknown => "Output ceiling is unknown",
            Self::OutputTooSmall => "Output is too large for this model",
            Self::OutputBoundUnsupported => {
                "Adapter cannot enforce the accepted output reservation ceiling"
            }
            Self::InputUnsupported => "Required input modality is unsupported or unknown",
            Self::OutputUnsupported => "Required output modality is unsupported or unknown",
            Self::ToolsUnknown => "Tool support is unknown",
            Self::ToolsUnsupported => "Tool calling is unsupported",
            Self::ReasoningUnsupported => "Required reasoning setting is unsupported or unknown",
            Self::ForcedChoiceUnsupported => "Forced tool choice is unsupported",
            Self::AccountDisabled => "Account is disabled",
            Self::CoolingDown => "Account is rate limited",
            Self::QuotaRankingUnavailable => {
                "This strategy requires fresh, comparable provider allowance measurements"
            }
            Self::QuotaExhausted => "Usage limit reached",
            Self::SharedCapacity => "Account is busy",
            Self::PoolLimit => "Pool limit reached",
            Self::ConfigurationChanged => "Pool or account changed",
            Self::OpaqueContinuity => "This chat continues on a different model",
            Self::EngineUnsupported => "This engine can't use pools",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RoutePreflight {
    pub target_id: String,
    pub provider_id: String,
    pub account_id: String,
    pub model_id: String,
    pub reasons: Vec<RouteUnavailable>,
}
impl RoutePreflight {
    /// Busy routes can wait; automatic reset spending still happens only at dispatch.
    pub fn admission_eligible(&self, reset_policy: super::usage::reporting::ResetPolicy) -> bool {
        self.reasons.iter().all(|reason| {
            *reason == RouteUnavailable::SharedCapacity
                || (reset_policy != super::usage::reporting::ResetPolicy::ManualOnly
                    && *reason == RouteUnavailable::QuotaExhausted)
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PoolPreflight {
    pub selection: ModelSelection,
    pub routes: Vec<RoutePreflight>,
    /// Intersection only; missing metadata remains unavailable, never union.
    pub capabilities: ModelCapabilities,
    pub quota_support: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn admission_allows_busy_routes_and_only_automatic_quota_resets() {
        use super::super::usage::reporting::ResetPolicy;
        let mut route = RoutePreflight {
            target_id: "t".into(),
            provider_id: "p".into(),
            account_id: "a".into(),
            model_id: "m".into(),
            reasons: vec![RouteUnavailable::SharedCapacity],
        };
        assert!(route.admission_eligible(ResetPolicy::ManualOnly));
        route.reasons.push(RouteUnavailable::QuotaExhausted);
        assert!(!route.admission_eligible(ResetPolicy::ManualOnly));
        let automatic = ResetPolicy::OnPoolExhaustion;
        assert!(route.admission_eligible(automatic));
        route.reasons.push(RouteUnavailable::ToolsUnknown);
        assert!(!route.admission_eligible(automatic));
    }
    #[test]
    fn operation_intent_rejects_frozen_authority() {
        let bad = serde_json::json!({"kind":"pool_alias","pool_id":"p","alias_id":"a","revision":1,"principal_id":"admin"});
        assert!(serde_json::from_value::<ModelSelection>(bad).is_err());
        let bad = serde_json::json!({"pool_id":null,"expected_revision":0,"draft":PoolDraft::default(),"grants":["admin"]});
        assert!(serde_json::from_value::<SavePool>(bad).is_err());
    }
    #[test]
    fn direct_model_bytes_and_protocol_are_not_normalized() {
        let selection = ModelSelection::Direct {
            provider_id: "gateway".into(),
            account_id: "a".into(),
            model_id: "anthropic/gpt-6-256k".into(),
            protocol: ModelProtocol::OpenAiResponses,
        };
        assert_eq!(
            serde_json::from_slice::<ModelSelection>(&serde_json::to_vec(&selection).unwrap())
                .unwrap(),
            selection
        );
    }
}
