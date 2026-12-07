//! Native Claude Code subscription adapter using Anthropic OAuth and Messages API.

mod exported_tools;
pub(crate) mod quota;

use super::{
    oauth,
    protocols::{body_for_model, normalize_response, ProtocolStreamParser},
    ChatRequest, ChatResponse, HeaderPair, Model, PreparedRequest, Provider, ProviderAdapter,
    ProviderCapability, ProviderStreamParser, ToolDefinition,
};
use serde_json::Value;
use std::time::Duration;
use tokio::time::{self, Instant};

use super::{
    api_key::{enrich_model_metadata, ModelMetadataSource},
    discovery::{parse_openai_catalog, read_bounded_json},
    quota as quota_contract, AuthenticatedRequest, ExportedToolContext, ExportedToolResult,
    ModelProtocol, OAuthConnection, OAuthDeviceAuthorization, ProviderFuture, ProviderRemoteState,
};

const MODELS_URL: &str = "https://api.anthropic.com/v1/models";
const MESSAGES_URL: &str = "https://api.anthropic.com/v1/messages?beta=true";
const USAGE_URL: &str = "https://api.anthropic.com/api/oauth/usage";
const USAGE_RETURN_MARGIN: Duration = Duration::from_secs(1);

pub use kanto_contracts::providers::inventory::CLAUDE as CONFIG;

pub static ADAPTER: AnthropicSubscriptionAdapter = AnthropicSubscriptionAdapter;

pub struct AnthropicSubscriptionAdapter;

impl ProviderAdapter for AnthropicSubscriptionAdapter {
    fn connection_method(&self) -> &'static str {
        "direct"
    }

    fn requires_credential(&self) -> bool {
        true
    }
    fn spec(&self) -> &'static Provider {
        &CONFIG
    }

    fn capabilities(&self) -> &'static [ProviderCapability] {
        &[
            ProviderCapability::ModelCatalog,
            ProviderCapability::ToolCalling,
            ProviderCapability::Reasoning,
            ProviderCapability::Vision,
        ]
    }

    fn exported_tools(&self) -> Vec<super::ProviderExportedTool> {
        exported_tools::definitions()
    }

    fn execute_exported_tool<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        tool_name: &'a str,
        arguments: &'a serde_json::Value,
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

    fn start_oauth<'a>(
        &'a self,
        _: &'a crate::providers::data::AdapterClient,
        _: Option<&'a str>,
    ) -> ProviderFuture<'a, OAuthDeviceAuthorization> {
        Box::pin(async move { oauth::start_browser_login().await })
    }

    fn abandon_oauth_flow(&self, authorization: &OAuthDeviceAuthorization) {
        oauth::abandon(authorization);
    }

    fn finish_oauth<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        authorization: OAuthDeviceAuthorization,
    ) -> ProviderFuture<'a, OAuthConnection> {
        Box::pin(async move {
            let credential = oauth::complete(client, &authorization).await?;
            let remote = discover_remote(client, &credential).await?;
            oauth::connection(&credential, remote)
        })
    }

    fn refresh_remote<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        stored: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            let mut credential = oauth::Credential::parse(stored)?;
            let changed =
                oauth::refresh(client, &mut credential, oauth::REQUEST_MARGIN_SECONDS).await?;
            let mut remote = discover_remote(client, &credential).await?;
            if changed {
                remote.updated_credential = Some(serde_json::to_string(&credential)?);
            }
            Ok(remote)
        })
    }

    fn authenticate<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        _: &'a Model,
        prepared: PreparedRequest,
        stored: &'a str,
    ) -> ProviderFuture<'a, AuthenticatedRequest> {
        Box::pin(async move {
            let mut credential = oauth::Credential::parse(stored)?;
            let changed =
                oauth::refresh(client, &mut credential, oauth::REQUEST_MARGIN_SECONDS).await?;
            Ok(AuthenticatedRequest {
                endpoint: prepared.endpoint,
                body: prepared.body,
                headers: oauth::oauth_headers(&credential.access_token),
                updated_credential: changed
                    .then(|| serde_json::to_string(&credential))
                    .transpose()?,
            })
        })
    }

    fn output_limit_field(&self, model: &Model) -> Option<&'static str> {
        crate::providers::response_budget::protocol_output_field(self.spec().id, model.protocol)
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        let mut body = body_for_model(model, request, self.connection_method(), stream)?;
        let mut system = vec![serde_json::json!({
            "type": "text",
            "text": "You are Claude Code, Anthropic's official CLI for Claude."
        })];
        if let Some(existing) = body.get("system").and_then(Value::as_str) {
            if !existing.trim().is_empty() {
                system.push(serde_json::json!({"type":"text", "text":existing}));
            }
        }
        body["system"] = Value::Array(system);
        super::api_key::cache_policy(request, &mut body);
        Ok(PreparedRequest {
            endpoint: model.endpoint.clone(),
            body,
        })
    }

    fn auth_headers(&self, _: &Model, stored: &str) -> anyhow::Result<Vec<HeaderPair>> {
        let credential = oauth::Credential::parse(stored)?;
        Ok(oauth::oauth_headers(&credential.access_token))
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &serde_json::Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        normalize_response(model.protocol, raw, tools)
    }

    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        Box::new(ProtocolStreamParser::new(model.protocol, tools))
    }
}

pub(super) async fn discover_remote(
    client: &crate::providers::data::AdapterClient,
    credential: &oauth::Credential,
) -> anyhow::Result<ProviderRemoteState> {
    let raw = super::discovery::read_anthropic_catalog(
        client,
        MODELS_URL,
        oauth::oauth_headers(&credential.access_token),
    )
    .await?;
    let mut models = parse_openai_catalog(&raw, MESSAGES_URL, ModelProtocol::AnthropicMessages)?;
    enrich_model_metadata(
        client,
        &mut models,
        ModelMetadataSource::new("https://models.dev/api.json", "anthropic"),
    )
    .await;
    super::api_key::configure_reasoning(&mut models);
    Ok(observe_account(client, credential, models).await)
}

/// Fetch the OAuth account's usage independently of how its models were discovered.
pub(super) async fn observe_account(
    client: &crate::providers::data::AdapterClient,
    credential: &oauth::Credential,
    models: Vec<Model>,
) -> ProviderRemoteState {
    let lookup = async {
        let response = client
            .get(USAGE_URL)
            .header("accept", "application/json")
            .header(
                "authorization",
                format!("Bearer {}", credential.access_token),
            )
            .header("anthropic-beta", "oauth-2025-04-20")
            .header("user-agent", "claude-code/2.1.220")
            .send()
            .await
            .ok()?;
        if !response.status().is_success() {
            return None;
        }
        let raw = read_bounded_json(response).await.ok()?;
        quota::parse(&raw).ok()
    };
    // Usage is optional. Leave time to return the catalog and account label.
    let parsed = match client.operation_deadline() {
        Some(deadline) => {
            let deadline = deadline - USAGE_RETURN_MARGIN;
            if deadline <= Instant::now() {
                None
            } else {
                time::timeout_at(deadline, lookup).await.ok().flatten()
            }
        }
        None => lookup.await,
    };
    ProviderRemoteState {
        models,
        subscription_quota: parsed
            .as_ref()
            .and_then(|usage| usage.subscription.clone())
            .map(quota_contract::Status::Available)
            .unwrap_or(quota_contract::Status::Unavailable),
        payg: parsed
            .and_then(|usage| usage.payg)
            .map(super::payg::Status::Available)
            .unwrap_or(super::payg::Status::Unavailable),
        account_label: credential.email.clone().filter(|value| !value.is_empty()),
        updated_credential: None,
        codex_usage: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::{
        CapabilityStatus, ChatMessage, ChatRole, ModelCapabilities, ModelProtocol, ThinkingVariant,
        ToolChoice,
    };
    use kanto_contracts::providers::metadata::AuthType;

    #[test]
    fn is_a_subscription_provider() {
        assert_eq!(CONFIG.id, "claude");
        assert!(matches!(
            CONFIG.method("direct").unwrap().auth,
            AuthType::OAuth { .. }
        ));
    }

    #[test]
    fn sends_required_claude_code_oauth_identity() {
        let model = Model {
            name: "Claude".into(),
            id: "claude-test".into(),
            endpoint: "https://api.anthropic.com/v1/messages".into(),
            protocol: ModelProtocol::AnthropicMessages,
            thinking_variants: vec![ThinkingVariant::Default],
            supports_forced_tool_choice: false,
            operations: vec![
                kanto_contracts::providers::operations::ProviderOperation::Conversation,
            ],
            capabilities: ModelCapabilities {
                max_output_tokens: CapabilityStatus::available(64_000),
                ..Default::default()
            },
            metadata: Value::Null,
        };
        let request = ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_call: None,
            realtime_text_only: false,
            provider_id: CONFIG.id.into(),
            model_id: model.id.clone(),
            account_id: None,
            api_key: String::new(),
            messages: vec![
                ChatMessage::text(ChatRole::System, "Follow the user's instructions."),
                ChatMessage::text(ChatRole::User, "hello"),
            ],
            thinking_variant: None,
            speed_variant: None,
            tools: vec![],
            tool_choice: ToolChoice::Auto,
        };
        let prepared = ADAPTER.prepare_request(&model, &request, true).unwrap();
        assert_eq!(
            prepared.body["system"][0]["text"],
            "You are Claude Code, Anthropic's official CLI for Claude."
        );
        assert_eq!(
            prepared.body["system"][1]["text"],
            "Follow the user's instructions."
        );
        let headers = oauth::oauth_headers("token");
        assert!(headers.iter().any(|header| {
            header.name == "anthropic-beta"
                && header.value == "claude-code-20250219,oauth-2025-04-20"
        }));
        assert!(headers
            .iter()
            .any(|header| header.name == "x-app" && header.value == "cli"));
    }
}
