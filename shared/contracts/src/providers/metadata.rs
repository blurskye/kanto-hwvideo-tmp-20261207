//! Provider metadata shared by the server and the browser build: the static
//! provider inventory (id, label, logo, auth style, catalog shape) and the model
//! descriptor. Behaviour lives with the adapters in the runtime; these are pure
//! display/capability data with no transport or storage dependency.
use crate::providers::accounts::OAuthFlow;
use crate::providers::catalog::{ModelCapabilities, ModelPricing, ModelProtocol};
use crate::providers::operations::ProviderOperation;
use crate::providers::wire::ToolDefinition;
use crate::providers::ThinkingVariant;
use crate::tools::{ToolCancellation, ToolPresentationKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provider {
    pub id: &'static str,
    pub label: &'static str,
    /// Backgroundless, monochrome SVG supplied by this provider adapter.
    pub logo_svg: &'static str,
    /// Whether inference or exported tools need a stored account credential.
    /// Onboarding reads this from the spec; adapters must not keep a private copy.
    pub requires_credential: bool,
    /// One provider per company. Each method is one way to connect; the first
    /// is the default and must be Official.
    pub methods: &'static [ConnectionMethod],
}

/// Whether the company allows this connection to be used from other apps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MethodSupport {
    /// The company's own API key, or a sign-in its terms allow other tools to use.
    Official,
    /// Not allowed or not verified. Picking it shows `warning` and needs one confirm.
    Unofficial { warning: &'static str },
}

/// A hosting region of one company, such as China or Singapore. Regions are an
/// account setting: the account stores the region id and the adapter reads its catalog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub id: &'static str,
    pub label: &'static str,
    pub catalog: ModelCatalog,
    pub key_url: Option<&'static str>,
    /// models.dev provider id for this region's pricing and capabilities, when it
    /// differs from the company's own id.
    pub models_dev: Option<&'static str>,
    /// Balance or usage endpoint for this region, when it differs from the adapter's.
    pub usage_url: Option<&'static str>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConnectionMethod {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub support: MethodSupport,
    /// What this method asks the person for.
    pub auth: AuthType,
    /// Model catalog for this method. A method with regions uses each region's catalog.
    pub catalog: ModelCatalog,
    /// Empty when the company has one hosting region.
    pub regions: &'static [Region],
    /// Adapter-owned transport name, not another provider identity.
    pub adapter: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CredentialKind {
    ApiKey,
    OAuth,
}

impl Provider {
    /// The method with this id, or the default method when the id is empty.
    pub fn method(&self, id: &str) -> Option<&'static ConnectionMethod> {
        if id.is_empty() {
            self.methods.first()
        } else {
            self.methods.iter().find(|method| method.id == id)
        }
    }

    /// The first method; always Official.
    pub fn default_method(&self) -> &'static ConnectionMethod {
        &self.methods[0]
    }
}

impl ConnectionMethod {
    pub const fn credential(&self) -> CredentialKind {
        match self.auth {
            AuthType::OAuth { .. } => CredentialKind::OAuth,
            AuthType::ApiKey { .. } => CredentialKind::ApiKey,
        }
    }

    pub fn region(&self, id: &str) -> Option<&'static Region> {
        self.regions.iter().find(|region| region.id == id)
    }

    /// The catalog a region uses. A method without regions has one catalog, and
    /// only the empty region id selects it.
    pub fn catalog_for(&self, region: &str) -> Option<ModelCatalog> {
        if self.regions.is_empty() {
            return region.is_empty().then_some(self.catalog);
        }
        self.region(region).map(|region| region.catalog)
    }

    pub const fn is_official(&self) -> bool {
        matches!(self.support, MethodSupport::Official)
    }
}

/// The one method of a company that has a single way to connect.
pub const fn single_method(auth: AuthType, catalog: ModelCatalog) -> ConnectionMethod {
    let (id, label, hint) = match auth {
        AuthType::OAuth { .. } => ("oauth", "Sign in", "Sign in with your account"),
        _ => ("api_key", "API key", "Uses your API key"),
    };
    ConnectionMethod {
        id,
        label,
        hint,
        support: MethodSupport::Official,
        auth,
        catalog,
        regions: &[],
        adapter: "default",
    }
}

pub const UNKNOWN_PROVIDER_LOGO_SVG: &str = include_str!("generic-provider.svg");

/// A provider capability that can influence setup, model selection, or tool exposure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderCapability {
    ModelCatalog,
    ToolCalling,
    Reasoning,
    Vision,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProviderExportedTool {
    pub definition: ToolDefinition,
    pub label: String,
    /// Adapter-owned hint for durable, provider-agnostic presentation.
    pub presentation: ToolPresentationKind,
    /// Invocation policy must also account for persisted OAuth rotation and remote state.
    pub cancellation: ToolCancellation,
    pub experimental: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OAuthFlowSupport {
    Browser,
    DeviceCode,
    BrowserAndDeviceCode,
}
impl OAuthFlowSupport {
    pub const fn supports(self, flow: OAuthFlow) -> bool {
        matches!(
            (self, flow),
            (Self::Browser, OAuthFlow::Browser)
                | (Self::DeviceCode, OAuthFlow::DeviceCode)
                | (Self::BrowserAndDeviceCode, _)
        )
    }

    pub fn flows(self) -> Vec<OAuthFlow> {
        match self {
            Self::Browser => vec![OAuthFlow::Browser],
            Self::DeviceCode => vec![OAuthFlow::DeviceCode],
            Self::BrowserAndDeviceCode => vec![OAuthFlow::Browser, OAuthFlow::DeviceCode],
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AuthType {
    ApiKey {
        placeholder: &'static str,
        key_url: Option<&'static str>,
    },
    OAuth {
        provider: &'static str,
        flows: OAuthFlowSupport,
    },
}
impl AuthType {
    pub const fn supports_oauth_flow(self, flow: OAuthFlow) -> bool {
        match self {
            Self::OAuth { flows, .. } => flows.supports(flow),
            _ => false,
        }
    }

    pub fn oauth_flows(self) -> Vec<OAuthFlow> {
        match self {
            Self::OAuth { flows, .. } => flows.flows(),
            _ => Vec::new(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelCatalog {
    /// OpenAI-compatible `GET /models` catalog with one inference transport.
    OpenAi {
        models_endpoint: &'static str,
        inference_endpoint: &'static str,
        protocol: ModelProtocol,
    },
    /// OpenAI-compatible catalog constrained by a provider-advertised naming
    /// convention rather than a bundled identity list.
    OpenAiIdSuffix {
        models_endpoint: &'static str,
        inference_endpoint: &'static str,
        protocol: ModelProtocol,
        suffix: &'static str,
    },
    /// Google Generative Language's native model catalog and per-model methods.
    Google { models_endpoint: &'static str },
    /// OpenAI-style model list where each model names the wire routes it accepts.
    /// Kanto routes each model to one of them; `base_url` plus the route suffix is the endpoint.
    Routed {
        models_endpoint: &'static str,
        base_url: &'static str,
    },
    /// The adapter has a provider-specific authenticated discovery implementation.
    Adapter,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Model {
    pub name: String,
    pub id: String,
    pub endpoint: String,
    pub protocol: ModelProtocol,
    /// Compatibility projection for existing agent configuration. New code must
    /// use `capabilities.reasoning`, which distinguishes unavailable metadata.
    pub thinking_variants: Vec<ThinkingVariant>,
    pub supports_forced_tool_choice: bool,
    /// Operations Kanto can run on this model. Adapters declare them during
    /// discovery; a model never serves an operation it does not declare.
    #[serde(default = "conversation_operations")]
    pub operations: Vec<ProviderOperation>,
    #[serde(default)]
    pub capabilities: ModelCapabilities,
    #[serde(default)]
    pub metadata: Value,
}
fn conversation_operations() -> Vec<ProviderOperation> {
    vec![ProviderOperation::Conversation]
}
impl Model {
    /// Whether this discovered model declares the operation.
    #[must_use]
    pub fn supports(&self, operation: ProviderOperation) -> bool {
        self.operations.contains(&operation)
    }

    #[must_use]
    pub fn pricing(&self) -> ModelPricing {
        let cost = self
            .metadata
            .pointer("/models_dev/cost")
            .or_else(|| self.metadata.get("cost"));
        let rate = |field: &str| {
            cost.and_then(|cost| cost.get(field))
                .and_then(Value::as_f64)
                .filter(|rate| rate.is_finite() && *rate >= 0.0)
        };
        ModelPricing {
            input: rate("input"),
            output: rate("output"),
            cache_read: rate("cache_read"),
            cache_write: rate("cache_write"),
        }
    }

    /// The family the provider inventory names for this model (models.dev's
    /// `family`, else the listing's own), so one model groups across accounts.
    #[must_use]
    pub fn family(&self) -> Option<String> {
        ["/models_dev/family", "/family"]
            .iter()
            .find_map(|pointer| {
                self.metadata
                    .pointer(pointer)
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|family| !family.is_empty() && family.len() <= 128)
                    .map(str::to_owned)
            })
    }

    #[must_use]
    pub fn is_selectable(&self) -> bool {
        self.capabilities
            .lifecycle_status
            .value()
            .is_none_or(|status| status.is_selectable())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn family_comes_from_the_inventory_never_the_id() {
        let mut model = Model {
            name: "Claude Opus 5.5".into(),
            id: "claude-opus-5-5".into(),
            endpoint: String::new(),
            protocol: ModelProtocol::AnthropicMessages,
            thinking_variants: Vec::new(),
            supports_forced_tool_choice: true,
            operations: conversation_operations(),
            capabilities: ModelCapabilities::default(),
            metadata: serde_json::json!({}),
        };
        assert_eq!(model.family(), None);
        model.metadata = serde_json::json!({"family": " claude-opus "});
        assert_eq!(model.family().as_deref(), Some("claude-opus"));
        model.metadata =
            serde_json::json!({"family": "  ", "models_dev": {"family": "claude-opus"}});
        assert_eq!(model.family().as_deref(), Some("claude-opus"));
        model.metadata = serde_json::json!({"family": "own", "models_dev": {"family": "dev"}});
        assert_eq!(model.family().as_deref(), Some("dev"));
    }

    #[test]
    fn missing_model_capability_serializes_explicitly() {
        assert_eq!(
            serde_json::to_value(crate::providers::catalog::CapabilityStatus::<u64>::Unavailable)
                .unwrap(),
            serde_json::json!({"status":"unavailable"})
        );
    }

    #[test]
    fn reads_models_dev_pricing() {
        let model = Model {
            name: "Model".into(),
            id: "model".into(),
            endpoint: "https://provider.test/chat".into(),
            protocol: ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![ProviderOperation::Conversation],
            capabilities: Default::default(),
            metadata: serde_json::json!({
                "models_dev": {"cost": {"input": 2.0, "output": 8.0, "cache_read": 0.2, "cache_write": 2.5}}
            }),
        };
        assert_eq!(
            model.pricing(),
            ModelPricing {
                input: Some(2.0),
                output: Some(8.0),
                cache_read: Some(0.2),
                cache_write: Some(2.5),
            }
        );
    }

    #[test]
    fn model_capabilities_gate_selectability() {
        let mut model = Model {
            name: "Model".into(),
            id: "model".into(),
            endpoint: "https://provider.test/chat".into(),
            protocol: ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![ProviderOperation::Conversation],
            capabilities: Default::default(),
            metadata: serde_json::json!({}),
        };
        assert!(model.is_selectable(), "missing metadata stays selectable");
        model.capabilities.lifecycle_status =
            crate::providers::catalog::CapabilityStatus::available(
                crate::providers::catalog::ModelLifecycleStatus::Deprecated,
            );
        assert!(!model.is_selectable());
    }

    #[test]
    fn auth_types_report_their_oauth_flows() {
        use crate::providers::accounts::OAuthFlow;
        let both = AuthType::OAuth {
            provider: "fixture",
            flows: OAuthFlowSupport::BrowserAndDeviceCode,
        };
        assert!(both.supports_oauth_flow(OAuthFlow::Browser));
        assert!(both.supports_oauth_flow(OAuthFlow::DeviceCode));
        assert_eq!(both.oauth_flows().len(), 2);
        let device = AuthType::OAuth {
            provider: "fixture",
            flows: OAuthFlowSupport::DeviceCode,
        };
        assert!(!device.supports_oauth_flow(OAuthFlow::Browser));
        assert_eq!(device.oauth_flows(), vec![OAuthFlow::DeviceCode]);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinkingOption {
    pub variant: ThinkingVariant,
    pub label: &'static str,
    pub sort_order: i64,
}
