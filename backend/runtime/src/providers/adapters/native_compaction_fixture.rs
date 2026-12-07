//! Test-support-only registered unrelated codec. Discovery/authentication and
//! conversation use the real configured adapter; compaction owns its own wire.
//! No mutable registry, synthetic catalog/grant, or always-Ok effect guard.
#![cfg(feature = "test-support")]
use super::*;
use serde_json::Value;
use std::sync::LazyLock;

static SPEC: LazyLock<Provider> = LazyLock::new(|| {
    let mut spec = kanto_contracts::providers::inventory::CUSTOM.clone();
    spec.id = "fixture-native";
    spec.label = "Owned native compaction fixture";
    spec
});
pub struct NativeCompactionFixture;
pub static ADAPTER: NativeCompactionFixture = NativeCompactionFixture;
fn configured() -> configured::ConfiguredEndpointAdapter {
    configured::ConfiguredEndpointAdapter::new(&SPEC, configured::ConfiguredKind::Custom)
}
impl ProviderAdapter for NativeCompactionFixture {
    fn spec(&self) -> &'static Provider {
        &SPEC
    }
    fn capabilities(&self) -> &'static [ProviderCapability] {
        &[ProviderCapability::ModelCatalog]
    }
    fn prepare_request(
        &self,
        model: &Model,
        request: &ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        configured().prepare_request(model, request, stream)
    }
    fn auth_headers(&self, model: &Model, credential: &str) -> anyhow::Result<Vec<HeaderPair>> {
        configured().auth_headers(model, credential)
    }
    fn parse_response(
        &self,
        model: &Model,
        raw: &Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        configured().parse_response(model, raw, tools)
    }
    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        configured().stream_parser(model, tools)
    }
    fn refresh_remote<'a>(
        &'a self,
        client: &'a data::AdapterClient,
        credential: &'a str,
        region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            configured()
                .refresh_remote(client, credential, region)
                .await
        })
    }
    fn authenticate<'a>(
        &'a self,
        client: &'a data::AdapterClient,
        model: &'a Model,
        prepared: PreparedRequest,
        credential: &'a str,
    ) -> ProviderFuture<'a, AuthenticatedRequest> {
        Box::pin(async move {
            configured()
                .authenticate(client, model, prepared, credential)
                .await
        })
    }
    fn prepare_compaction(
        &self,
        model: &Model,
        request: &ChatRequest,
    ) -> anyhow::Result<Option<PreparedRequest>> {
        Ok(model.metadata["native"]
            .as_bool()
            .unwrap_or(false)
            .then(|| PreparedRequest {
                endpoint: model.endpoint.clone(),
                body: serde_json::json!({"conversation":request.messages[0].content}),
            }))
    }
    fn parse_compaction(
        &self,
        model: &Model,
        request: &ChatRequest,
        raw: &Value,
    ) -> anyhow::Result<CompactionResponse> {
        anyhow::ensure!(raw["packed"].as_str().is_some(), "Invalid fixture response");
        let mut window = ChatMessage::text(ChatRole::Assistant, "");
        window.native = Some(NativeReplay {
            checkpoint: Some(vec![CompactionPart::Text {
                role: "user".into(),
                text: raw["packed"].as_str().unwrap().into(),
            }]),
            scope: request
                .cache_key
                .clone()
                .ok_or_else(|| anyhow::anyhow!("Original native scope is unavailable"))?,
            model_id: request.model_id.clone(),
            endpoint: model.endpoint.clone(),
            protocol: model.protocol,
            items: vec![raw["private_state"].clone()],
        });
        Ok(CompactionResponse {
            continuation: vec![window],
            input_tokens: Some(100),
            output_tokens: Some(12),
            cache_read_tokens: Some(30),
            cache_write_tokens: None,
        })
    }
}
