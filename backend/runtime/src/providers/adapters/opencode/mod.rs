//! OpenCode provider family. Free, Zen, and Go remain separate routes because
//! they have distinct authentication, billing, and remote catalogs.

mod go;

use kanto_contracts::providers::inventory::{OPENCODE_FREE, OPENCODE_GO, OPENCODE_ZEN};

use super::{
    api_key::{ApiKeyProtocolAdapter, ModelMetadataSource, SubscriptionQuotaProbe},
    CapabilityStatus, Model, ProviderAdapter, ReasoningCapabilities, ReasoningWireFormat,
    ThinkingVariant,
};

const MODELS_DEV: ModelMetadataSource =
    ModelMetadataSource::new("https://models.dev/api.json", "opencode");
const MODELS_DEV_GO: ModelMetadataSource =
    ModelMetadataSource::new("https://models.dev/api.json", "opencode-go");

pub static FREE_ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&OPENCODE_FREE)
    .with_model_metadata(MODELS_DEV)
    .with_request_headers(request_headers);
pub static ZEN_ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&OPENCODE_ZEN)
    .with_model_metadata(MODELS_DEV)
    .with_request_headers(request_headers);
pub static GO_ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_subscription_quota(
    &OPENCODE_GO,
    SubscriptionQuotaProbe::bearer("https://opencode.ai/zen/go/v1/usage", go::quota::parse),
)
.with_model_metadata(MODELS_DEV_GO)
.with_request_headers(request_headers)
.with_capability_override(apply_go_verified_capabilities);

// OpenCode routes use a stable conversation session for routing and prompt caching.
fn request_headers(request: &kanto_contracts::providers::wire::ChatRequest) -> Vec<crate::providers::HeaderPair> {
    let session = request.cache_key.clone().unwrap_or_else(|| {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or_default();
        format!("kanto-{:x}-{:x}", std::process::id(), stamp)
    });
    vec![
        crate::providers::HeaderPair { name: "x-opencode-session".into(), value: session },
        crate::providers::HeaderPair { name: "user-agent".into(), value: format!("kanto-bot/{}", env!("CARGO_PKG_VERSION")) },
    ]
}

fn apply_go_verified_capabilities(models: &mut [Model]) {
    for model in models.iter_mut().filter(|model| model.id == "mimo-v2.5") {
        let variants = vec![
            ThinkingVariant::None,
            ThinkingVariant::Minimal,
            ThinkingVariant::Low,
            ThinkingVariant::Medium,
            ThinkingVariant::High,
        ];
        model.capabilities.reasoning = CapabilityStatus::available(ReasoningCapabilities {
            supported: true,
            variants: variants.clone(),
            wire_format: CapabilityStatus::available(ReasoningWireFormat::OpenAiCompatibleEffort),
        });
        model.thinking_variants = std::iter::once(ThinkingVariant::Default)
            .chain(variants)
            .collect();
        if let Some(metadata) = model.metadata.as_object_mut() {
            metadata.insert(
                "verified_reasoning_controls".into(),
                serde_json::json!({
                    "source": "live_openai_compatible_probe",
                    "field": "reasoning_effort",
                    "values": ["none", "minimal", "low", "medium", "high"]
                }),
            );
        }
    }
}

static ADAPTERS: [&'static dyn ProviderAdapter; 3] = [&FREE_ADAPTER, &ZEN_ADAPTER, &GO_ADAPTER];

pub(crate) fn adapters() -> &'static [&'static dyn ProviderAdapter] {
    &ADAPTERS
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_opencode_routes_require_credentials() {
        assert!(FREE_ADAPTER.requires_credential());
        assert!(ZEN_ADAPTER.requires_credential());
        assert!(GO_ADAPTER.requires_credential());
    }

    #[test]
    fn mimo_uses_live_verified_openai_reasoning_efforts() {
        let mut models = vec![Model {
            name: "MiMo V2.5".into(),
            id: "mimo-v2.5".into(),
            endpoint: "https://provider.test/chat/completions".into(),
            protocol: super::super::ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![ThinkingVariant::Default],
            supports_forced_tool_choice: false,
            operations: vec![kanto_contracts::providers::operations::ProviderOperation::Conversation],
            capabilities: Default::default(),
            metadata: serde_json::json!({}),
        }];
        apply_go_verified_capabilities(&mut models);
        assert_eq!(
            models[0].thinking_variants,
            [
                ThinkingVariant::Default,
                ThinkingVariant::None,
                ThinkingVariant::Minimal,
                ThinkingVariant::Low,
                ThinkingVariant::Medium,
                ThinkingVariant::High,
            ]
        );
        assert_eq!(
            models[0]
                .capabilities
                .reasoning
                .value()
                .unwrap()
                .wire_format
                .value(),
            Some(&ReasoningWireFormat::OpenAiCompatibleEffort)
        );
    }
}
