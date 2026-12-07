//! Fireworks AI adapter.

mod payg;

use super::{
    api_key::ApiKeyProtocolAdapter, ChatRequest, ChatResponse, HeaderPair, Model, PreparedRequest,
    Provider, ProviderAdapter, ProviderCapability, ProviderStreamParser, ToolDefinition,
};
use super::{
    api_key::{enrich_model_metadata, ModelMetadataSource, ProbeAuthorization},
    discovery::{discover_openai_catalog, fetch_authenticated_json},
    ProviderFuture, ProviderRemoteState,
};

static BASE_ADAPTER: ApiKeyProtocolAdapter = ApiKeyProtocolAdapter::new(&CONFIG);
pub static ADAPTER: FireworksAdapter = FireworksAdapter;

pub struct FireworksAdapter;

pub use kanto_contracts::providers::inventory::FIREWORKS as CONFIG;

impl ProviderAdapter for FireworksAdapter {
    fn spec(&self) -> &'static Provider {
        &CONFIG
    }

    fn capabilities(&self) -> &'static [ProviderCapability] {
        BASE_ADAPTER.capabilities()
    }

    fn output_limit_field(&self, model: &Model) -> Option<&'static str> {
        BASE_ADAPTER.output_limit_field(model)
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        BASE_ADAPTER.prepare_request(model, request, stream)
    }

    fn auth_headers(&self, model: &Model, api_key: &str) -> anyhow::Result<Vec<HeaderPair>> {
        BASE_ADAPTER.auth_headers(model, api_key)
    }

    fn refresh_remote<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        stored_credential: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            let mut models = discover_openai_catalog(
                client,
                CONFIG.label,
                CONFIG.default_method().catalog,
                stored_credential,
            )
            .await?;
            enrich_model_metadata(
                client,
                &mut models,
                ModelMetadataSource::new("https://models.dev/api.json", "fireworks-ai"),
            )
            .await;
            let account = fetch_authenticated_json(
                client,
                "https://api.fireworks.ai/v1/accounts?pageSize=2",
                ProbeAuthorization::Bearer,
                stored_credential,
            )
            .await
            .and_then(|raw| payg::parse_single_account(&raw));
            let (payg, account_label) = match account {
                Ok(account) => {
                    let endpoint = format!(
                        "https://api.fireworks.ai/v1/accounts/{}/quotas/{}",
                        account.id,
                        payg::MONTHLY_QUOTA
                    );
                    let payg = fetch_authenticated_json(
                        client,
                        &endpoint,
                        ProbeAuthorization::Bearer,
                        stored_credential,
                    )
                    .await
                    .and_then(|raw| payg::parse_monthly_quota(&raw, &account.id))
                    .map(super::payg::Status::Available)
                    .unwrap_or(super::payg::Status::Unavailable);
                    (payg, account.label)
                }
                Err(_) => (super::payg::Status::Unavailable, None),
            };
            Ok(ProviderRemoteState {
                models,
                subscription_quota: super::quota::Status::Unavailable,
                payg,
                account_label,
                updated_credential: None,
                codex_usage: None,
            })
        })
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &serde_json::Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        BASE_ADAPTER.parse_response(model, raw, tools)
    }

    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        BASE_ADAPTER.stream_parser(model, tools)
    }
}

static ADAPTERS: [&'static dyn ProviderAdapter; 1] = [&ADAPTER];
pub(crate) fn adapters() -> &'static [&'static dyn ProviderAdapter] {
    &ADAPTERS
}
