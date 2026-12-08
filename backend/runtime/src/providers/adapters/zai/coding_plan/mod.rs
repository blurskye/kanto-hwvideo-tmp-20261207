//! Z.AI global Coding Plan adapter.
pub(super) use super::*;

mod exported_tools;
pub(crate) mod quota;

use super::{
    api_key::{ApiKeyProtocolAdapter, ModelMetadataSource, SubscriptionQuotaProbe},
    ChatResponse, HeaderPair, Model, PreparedRequest, Provider, ProviderAdapter,
    ProviderCapability, ProviderStreamParser, ToolDefinition,
};
use serde_json::Value;

use super::{ExportedToolContext, ExportedToolResult, ProviderFuture, ProviderRemoteState};

static BASE: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::with_subscription_quota(
    &CONFIG,
    SubscriptionQuotaProbe::raw(
        "https://api.z.ai/api/monitor/usage/quota/limit",
        quota::parse,
    ),
)
.with_model_metadata(ModelMetadataSource::new(
    "https://models.dev/api.json",
    "zai-coding-plan",
))
.for_method("coding_plan");

pub static ADAPTER: ZaiCodingAdapter = ZaiCodingAdapter;
pub use kanto_contracts::providers::inventory::ZAI as CONFIG;

pub struct ZaiCodingAdapter;

impl ProviderAdapter for ZaiCodingAdapter {
    fn connection_method(&self) -> &'static str {
        "coding_plan"
    }

    fn spec(&self) -> &'static Provider {
        &CONFIG
    }

    fn capabilities(&self) -> &'static [ProviderCapability] {
        BASE.capabilities()
    }

    fn exported_tools(&self) -> Vec<super::ProviderExportedTool> {
        Vec::new()
    }

    fn output_limit_field(&self, model: &Model) -> Option<&'static str> {
        BASE.output_limit_field(model)
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &super::ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        BASE.prepare_request(model, request, stream)
    }

    fn auth_headers(&self, model: &Model, api_key: &str) -> anyhow::Result<Vec<HeaderPair>> {
        BASE.auth_headers(model, api_key)
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        BASE.parse_response(model, raw, tools)
    }

    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        BASE.stream_parser(model, tools)
    }

    fn enrich_cached_models<'a>(
        &'a self,
        client: &'a crate::providers::data::AdapterClient,
        models: &'a mut [Model],
        region: &'a str,
    ) -> ProviderFuture<'a, ()> {
        BASE.enrich_cached_models(client, models, region)
    }

    fn refresh_remote<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        stored_credential: &'a str,
        region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        BASE.refresh_remote(client, stored_credential, region)
    }

    fn has_dynamic_exported_tools(&self) -> bool {
        true
    }

    fn discover_exported_tools<'a>(
        &'a self,
        client: &'a crate::providers::data::AdapterClient,
        stored_credential: &'a str,
        deadline: tokio::time::Instant,
    ) -> ProviderFuture<'a, super::ExportedToolDiscovery> {
        Box::pin(exported_tools::discover(client, stored_credential, deadline))
    }

    fn execute_exported_tool<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        tool_name: &'a str,
        arguments: &'a Value,
        context: ExportedToolContext,
        stored_credential: &'a str,
    ) -> ProviderFuture<'a, ExportedToolResult> {
        Box::pin(exported_tools::execute(
            client,
            tool_name,
            arguments,
            context,
            stored_credential,
        ))
    }
}
