//! Runtime-configured providers whose catalog URL depends on account, deployment,
//! or gateway identifiers. Credentials are JSON bundles so secrets and routing
//! configuration remain one protected value.

use crate::providers::adapter::{
    AuthenticatedRequest, HeaderPair, PreparedRequest, ProviderAdapter, ProviderFuture,
    ProviderRemoteState,
};
use crate::providers::discovery::{model_from_metadata, read_catalog_response};
use crate::providers::protocols::{
    body_for_model, normalize_response, ProtocolStreamParser, ProviderStreamParser,
};
use kanto_contracts::providers::catalog::ModelProtocol;
use kanto_contracts::providers::metadata::{Model, Provider, ProviderCapability};
use kanto_contracts::providers::operations::ProviderOperation;
use kanto_contracts::providers::wire::{ChatRequest, ChatResponse, ToolDefinition};
use serde_json::Value;

mod lmstudio;

#[derive(Clone, Copy)]
pub enum ConfiguredKind {
    AzureOpenAi,
    Bedrock,
    CloudflareWorkers,
    CloudflareGateway,
    Custom,
}

pub struct ConfiguredEndpointAdapter {
    spec: &'static Provider,
    kind: ConfiguredKind,
}

impl ConfiguredEndpointAdapter {
    pub const fn new(spec: &'static Provider, kind: ConfiguredKind) -> Self {
        Self { spec, kind }
    }
}

impl ProviderAdapter for ConfiguredEndpointAdapter {
    fn spec(&self) -> &'static Provider {
        self.spec
    }

    fn capabilities(&self) -> &'static [ProviderCapability] {
        &[
            ProviderCapability::ModelCatalog,
            ProviderCapability::ToolCalling,
        ]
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
        Ok(PreparedRequest {
            endpoint: model.endpoint.clone(),
            body: body_for_model(model, request, self.connection_method(), stream)?,
        })
    }

    fn auth_headers(&self, _model: &Model, credential: &str) -> anyhow::Result<Vec<HeaderPair>> {
        let config = parse_config(self.kind, credential)?;
        Ok(config.headers())
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &Value,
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

    fn refresh_remote<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        stored_credential: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            let config = parse_config(self.kind, stored_credential)?;
            let mut request = client
                .get(&config.models_url)
                .header("accept", "application/json");
            for header in config.headers() {
                request = request.header(header.name, header.value);
            }
            let response = request.send().await?;
            let raw = read_catalog_response(
                response,
                &config.models_url,
                &[config.api_key.as_deref().unwrap_or_default()],
            )
            .await?;
            Ok(ProviderRemoteState {
                models: parse_models(&raw, &config)?,
                subscription_quota: super::quota::Status::Unavailable,
                payg: super::payg::Status::Unavailable,
                account_label: None,
                updated_credential: None,
                codex_usage: None,
            })
        })
    }

    fn authenticate<'a>(
        &'a self,
        _client: &'a super::data::AdapterClient,
        _model: &'a Model,
        prepared: PreparedRequest,
        stored_credential: &'a str,
    ) -> ProviderFuture<'a, AuthenticatedRequest> {
        Box::pin(async move {
            let config = parse_config(self.kind, stored_credential)?;
            Ok(AuthenticatedRequest {
                endpoint: prepared.endpoint,
                body: prepared.body,
                headers: config.headers(),
                updated_credential: None,
            })
        })
    }
}

/// A declared endpoint dialect, not arbitrary request JSON.
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
enum ThinkingFormat {
    Deepseek,
    Qwen,
    ChatTemplate,
    Openrouter,
    Together,
    Zai,
}
impl ThinkingFormat {}

struct RuntimeConfig {
    api_key: Option<String>,
    models_url: String,
    inference_url: String,
    auth_header: String,
    auth_scheme: Option<String>,
    protocol: ModelProtocol,
    name_is_model_id: bool,
    /// A custom endpoint's model list rarely says whether tools work. The user
    /// set it up for chat, so treat tools as supported unless an entry says
    /// `"tool_call": false`; otherwise routing refuses every tool turn.
    assume_tools: bool,
    /// Wire declarations from the existing protected endpoint configuration.
    stream_usage: Option<bool>,
    instruction_role: Option<String>,
    thinking_format: Option<ThinkingFormat>,
}

impl RuntimeConfig {
    fn headers(&self) -> Vec<HeaderPair> {
        let mut headers = vec![HeaderPair {
            name: "content-type".into(),
            value: "application/json".into(),
        }];
        if let Some(api_key) = &self.api_key {
            let value = self
                .auth_scheme
                .as_ref()
                .map(|scheme| format!("{scheme} {api_key}"))
                .unwrap_or_else(|| api_key.clone());
            headers.push(HeaderPair {
                name: self.auth_header.clone(),
                value,
            });
        }
        // Anthropic Messages endpoints, including gateways, reject requests without it.
        if self.protocol == ModelProtocol::AnthropicMessages {
            headers.push(HeaderPair {
                name: "anthropic-version".into(),
                value: "2023-06-01".into(),
            });
        }
        headers
    }
}

fn parse_config(kind: ConfiguredKind, credential: &str) -> anyhow::Result<RuntimeConfig> {
    let raw: Value = serde_json::from_str(credential).map_err(|_| {
        anyhow::anyhow!(
            "{} credential must be a JSON configuration bundle",
            kind.label()
        )
    })?;
    let string = |key: &str| {
        raw.get(key)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    // Routing labels may be normalized, but protected credential bytes are
    // never silently trimmed or newline-normalized before header validation.
    let secret = |key: &str| {
        raw.get(key)
            .and_then(Value::as_str)
            .filter(|value| !value.is_empty())
            .map(str::to_owned)
    };
    let key = secret("api_key");
    let is_api_key = key.is_some();
    let api_key = key
        .or_else(|| secret("access_token"))
        .or_else(|| secret("token"));
    match raw.get("auth_mode") {
        Some(Value::String(mode)) if mode == "none" => {
            anyhow::ensure!(
                matches!(kind, ConfiguredKind::Custom) && api_key.is_none(),
                "No-auth mode requires a custom connection without a secret."
            );
        }
        None => anyhow::ensure!(
            api_key.is_some(),
            "configuration omitted api_key/access_token"
        ),
        _ => anyhow::bail!("unsupported configured authentication mode"),
    }

    let default_protocol = match kind {
        ConfiguredKind::AzureOpenAi | ConfiguredKind::Bedrock => ModelProtocol::OpenAiResponses,
        _ => ModelProtocol::OpenAiCompatible,
    };
    let protocol = match string("protocol").as_deref() {
        Some("openai_responses") => ModelProtocol::OpenAiResponses,
        Some("anthropic_messages") => ModelProtocol::AnthropicMessages,
        Some("pi_messages") => ModelProtocol::RadiusMessages,
        Some("openai_compatible") => ModelProtocol::OpenAiCompatible,
        None => default_protocol,
        Some(value) => anyhow::bail!("unsupported configured protocol '{value}'"),
    };
    let needs_operation_url = match kind {
        ConfiguredKind::AzureOpenAi | ConfiguredKind::Bedrock => protocol != default_protocol,
        ConfiguredKind::Custom | ConfiguredKind::CloudflareGateway => true,
        ConfiguredKind::CloudflareWorkers => false,
    };
    let explicit_inference_url = string("inference_url");
    anyhow::ensure!(
        !needs_operation_url || explicit_inference_url.is_some(),
        "Use a complete inference URL for the selected protocol."
    );

    let (models_url, inference_url, auth_header, auth_scheme) = match kind {
        ConfiguredKind::AzureOpenAi => {
            let endpoint = string("endpoint")
                .ok_or_else(|| anyhow::anyhow!("Azure configuration omitted endpoint"))?;
            let mut endpoint = validate_url(&endpoint, kind)?;
            anyhow::ensure!(
                matches!(
                    endpoint.path().trim_end_matches('/'),
                    "" | "/openai" | "/openai/v1" | "/openai/v1/responses"
                ),
                "Azure endpoint path is not supported."
            );
            endpoint.set_path("/openai/v1/models");
            let models_url = string("models_url").unwrap_or_else(|| endpoint.to_string());
            endpoint.set_path("/openai/v1/responses");
            (
                models_url,
                explicit_inference_url.unwrap_or_else(|| endpoint.to_string()),
                if is_api_key {
                    "api-key"
                } else {
                    "authorization"
                }
                .to_owned(),
                if is_api_key {
                    None
                } else {
                    Some("Bearer".to_owned())
                },
            )
        }
        ConfiguredKind::Bedrock => {
            let (models_url, inference_url) = match (string("models_url"), explicit_inference_url) {
                (Some(models), Some(inference)) => (models, inference),
                (models, inference) => {
                    let base = if let Some(endpoint) = string("endpoint") {
                        endpoint
                    } else {
                        let region = string("region").ok_or_else(|| {
                            anyhow::anyhow!("Bedrock configuration omitted region")
                        })?;
                        let valid_region = region.len() <= 63
                            && region.rsplit_once('-').is_some_and(|(name, number)| {
                                name.contains('-')
                                    && name.split('-').all(|part| {
                                        !part.is_empty()
                                            && part.bytes().all(|b| b.is_ascii_lowercase())
                                    })
                                    && !number.is_empty()
                                    && number.bytes().all(|b| b.is_ascii_digit())
                            });
                        anyhow::ensure!(valid_region, "Bedrock region is invalid.");
                        format!("https://bedrock-mantle.{region}.api.aws/v1")
                    };
                    let base = base.trim_end_matches('/');
                    (
                        models.unwrap_or_else(|| format!("{base}/models")),
                        inference.unwrap_or_else(|| format!("{base}/responses")),
                    )
                }
            };
            (
                models_url,
                inference_url,
                "authorization".to_owned(),
                Some("Bearer".to_owned()),
            )
        }
        ConfiguredKind::CloudflareWorkers => {
            let account = string("account_id")
                .ok_or_else(|| anyhow::anyhow!("Cloudflare configuration omitted account_id"))?;
            let base = format!("https://api.cloudflare.com/client/v4/accounts/{account}/ai");
            (
                string("models_url").unwrap_or_else(|| format!("{base}/models/search")),
                explicit_inference_url.unwrap_or_else(|| format!("{base}/v1/chat/completions")),
                "authorization".to_owned(),
                Some("Bearer".to_owned()),
            )
        }
        ConfiguredKind::CloudflareGateway | ConfiguredKind::Custom => (
            string("models_url")
                .ok_or_else(|| anyhow::anyhow!("configuration omitted models_url"))?,
            explicit_inference_url
                .ok_or_else(|| anyhow::anyhow!("configuration omitted inference_url"))?,
            string("auth_header").unwrap_or_else(|| "authorization".to_owned()),
            if raw.get("auth_scheme").is_some() {
                string("auth_scheme")
            } else {
                Some("Bearer".to_owned())
            },
        ),
    };
    validate_url(&models_url, kind)?;
    let mut inference = validate_url(&inference_url, kind)?;
    anyhow::ensure!(["authorization", "api-key", "x-api-key", "x-goog-api-key"].iter().any(|name| auth_header.eq_ignore_ascii_case(name)),
        "Configured credential field is unsupported; use a supported adapter authentication header, not transport/proxy/identity headers.");
    anyhow::ensure!(
        auth_scheme.as_ref().is_none_or(|scheme| !scheme.is_empty()
            && scheme.len() <= 32
            && scheme.bytes().all(|byte| byte.is_ascii_alphabetic())),
        "Configured authentication scheme is invalid."
    );
    if let Some(api_key) = &api_key {
        let value = auth_scheme
            .as_ref()
            .map(|scheme| format!("{scheme} {api_key}"))
            .unwrap_or_else(|| api_key.clone());
        reqwest::header::HeaderValue::from_str(&value).map_err(|_| {
            anyhow::anyhow!("Configured credential is not a valid protected HTTP header value.")
        })?;
    }

    let stream_usage = raw
        .get("stream_usage")
        .map(|value| {
            value
                .as_bool()
                .ok_or_else(|| anyhow::anyhow!("stream_usage must be a boolean"))
        })
        .transpose()?;
    let instruction_role = string("instruction_role");
    anyhow::ensure!(
        instruction_role
            .as_deref()
            .is_none_or(|role| matches!(role, "system" | "developer")),
        "instruction_role must be system or developer"
    );
    let thinking_format = raw
        .get("thinking_format")
        .map(|value| serde_json::from_value::<ThinkingFormat>(value.clone()))
        .transpose()
        .map_err(|_| anyhow::anyhow!("Thinking format is not supported."))?;
    let inference_url = if needs_operation_url {
        let operation = match protocol {
            ModelProtocol::OpenAiCompatible => "/chat/completions",
            ModelProtocol::OpenAiResponses => "/responses",
            ModelProtocol::AnthropicMessages | ModelProtocol::RadiusMessages => "/messages",
            _ => unreachable!("configured protocols are selected above"),
        };
        let path = inference.path().trim_end_matches('/').to_owned();
        let known_operation = ["/chat/completions", "/responses", "/messages"]
            .into_iter()
            .find(|suffix| path.ends_with(*suffix));
        let allow_custom_path =
            matches!(kind, ConfiguredKind::AzureOpenAi | ConfiguredKind::Bedrock);
        anyhow::ensure!(
            known_operation == Some(operation) || (allow_custom_path && known_operation.is_none()),
            "Use a complete inference URL for the selected protocol."
        );
        if known_operation.is_some() {
            inference.set_path(&path);
            inference.to_string()
        } else {
            inference_url
        }
    } else {
        inference_url
    };
    Ok(RuntimeConfig {
        thinking_format,
        stream_usage,
        instruction_role,
        api_key,
        models_url,
        inference_url,
        auth_header,
        auth_scheme,
        protocol,
        // Workers AI search results carry an opaque record id beside the name that
        // inference must send.
        name_is_model_id: matches!(kind, ConfiguredKind::CloudflareWorkers),
        assume_tools: matches!(kind, ConfiguredKind::Custom),
    })
}

fn validate_url(value: &str, kind: ConfiguredKind) -> anyhow::Result<url::Url> {
    let url = url::Url::parse(value).map_err(|_| {
        anyhow::anyhow!("Configured provider URL is invalid; endpoint values are withheld.")
    })?;
    let mut query = url.query_pairs();
    let azure_version = matches!(kind, ConfiguredKind::AzureOpenAi)
        && query.next().is_some_and(|(key, value)| {
            key == "api-version"
                && !value.is_empty()
                && value.len() <= 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
        })
        && query.next().is_none();
    let local_http = url.scheme() == "http"
        && matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
    if (url.scheme() != "https" && !local_http)
        || url.username() != ""
        || url.password().is_some()
        || url.host_str().is_none()
        || (url.query().is_some() && !azure_version)
        || url.fragment().is_some()
    {
        anyhow::bail!("configured provider URL is unsafe")
    }
    Ok(url)
}

fn parse_models(raw: &Value, config: &RuntimeConfig) -> anyhow::Result<Vec<Model>> {
    let entries = raw
        .as_array()
        .or_else(|| {
            raw.get("data")
                .or_else(|| raw.get("models"))
                .or_else(|| raw.get("result"))
                .and_then(|value| {
                    value
                        .as_array()
                        .or_else(|| value.get("models").and_then(Value::as_array))
                })
        })
        .ok_or_else(|| anyhow::anyhow!("configured catalog has no model array"))?;
    let native_lmstudio = url::Url::parse(&config.models_url)?
        .path()
        .ends_with("/api/v1/models");
    let models = entries
        .iter()
        .filter(|entry| entry.get("enabled").and_then(Value::as_bool) != Some(false))
        .filter_map(|entry| {
            let mut metadata = if native_lmstudio
                && entry.get("key").is_some()
                && entry.get("loaded_instances").is_some()
            {
                lmstudio::model_metadata(entry)?
            } else {
                entry.clone()
            };
            let entry = &metadata;
            let key = if config.name_is_model_id {
                entry.get("name").or_else(|| entry.get("id"))
            } else {
                entry.get("id").or_else(|| entry.get("name"))
            };
            let id = key?.as_str()?.trim().to_owned();
            if id.is_empty() {
                return None;
            }
            let name = entry
                .get("display_name")
                .or_else(|| entry.get("displayName"))
                .or_else(|| entry.get("name"))
                .and_then(Value::as_str)
                .unwrap_or(&id)
                .to_owned();
            // Only the protected endpoint declaration selects the dialect.
            metadata.as_object_mut()?.remove("thinking_format");
            if let Some(format) = config.thinking_format {
                metadata["thinking_format"] = serde_json::to_value(format).ok()?;
            }
            // Endpoint opt-outs and explicit model denials both win over a
            // permissive default. A model-specific instruction role wins over
            // the endpoint default.
            if (config.stream_usage.is_some() || config.instruction_role.is_some())
                && !metadata["capabilities"].is_object()
            {
                metadata["capabilities"] = serde_json::json!({});
            }
            if let Some(supported) = config.stream_usage {
                if !metadata["capabilities"]["supports"].is_object() {
                    metadata["capabilities"]["supports"] = serde_json::json!({});
                }
                if metadata
                    .pointer("/capabilities/supports/stream_usage")
                    .and_then(Value::as_bool)
                    != Some(false)
                {
                    metadata["capabilities"]["supports"]["stream_usage"] = Value::Bool(supported);
                }
            }
            if metadata.pointer("/capabilities/instruction_role").is_none() {
                if let Some(role) = &config.instruction_role {
                    metadata["capabilities"]["instruction_role"] = Value::String(role.clone());
                }
            }
            if config.assume_tools && metadata.get("tool_call").is_none() {
                if let Some(fields) = metadata.as_object_mut() {
                    fields.insert("tool_call".into(), Value::Bool(true));
                }
            }
            Some(model_from_metadata(
                &metadata,
                &id,
                &name,
                &config.inference_url,
                config.protocol,
            ))
        })
        .collect::<Vec<_>>();
    if models.is_empty() {
        anyhow::bail!("configured catalog returned no usable models")
    }
    Ok(models)
}

impl ConfiguredKind {
    fn label(self) -> &'static str {
        match self {
            Self::AzureOpenAi => "Azure OpenAI",
            Self::Bedrock => "Amazon Bedrock",
            Self::CloudflareWorkers => "Cloudflare Workers AI",
            Self::CloudflareGateway => "Cloudflare AI Gateway",
            Self::Custom => "Custom provider",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn configured_stream_usage_reaches_requests_and_preserves_model_denials() {
        let mut bundle = json!({"api_key":"fixture", "models_url":"https://example.test/models", "inference_url":"https://example.test/chat/completions"});
        for supported in [false, true] {
            bundle["stream_usage"] = json!(supported);
            let config = parse_config(ConfiguredKind::Custom, &bundle.to_string()).unwrap();
            let models = parse_models(&json!({"data":[{"id":"unknown"},{"id":"denied","capabilities":{"supports":{"stream_usage":false}}}]}), &config).unwrap();
            let request: ChatRequest = serde_json::from_value(
                json!({"provider_id":"custom", "model_id":"unknown", "messages":[]}),
            )
            .unwrap();
            assert_eq!(
                body_for_model(&models[0], &request, "", true)
                    .unwrap()
                    .get("stream_options")
                    .is_some(),
                supported
            );
            assert!(body_for_model(&models[1], &request, "", true)
                .unwrap()
                .get("stream_options")
                .is_none());
        }
    }

    #[test]
    fn api_address_1_azure_version_query_is_preserved_and_other_queries_are_rejected() {
        let mut bundle = json!({"api_key":"fixture", "endpoint":"https://example.test",
            "models_url":"https://example.test/openai/models?api-version=2025-04-01-preview",
            "inference_url":"https://example.test/openai/responses?api-version=2025-04-01-preview"});
        let config = parse_config(ConfiguredKind::AzureOpenAi, &bundle.to_string()).unwrap();
        assert_eq!(config.models_url, bundle["models_url"].as_str().unwrap());
        let models = parse_models(&json!({"data":[{"id":"fixture"}]}), &config).unwrap();
        assert_eq!(
            models[0].endpoint,
            bundle["inference_url"].as_str().unwrap()
        );
        let defaults = parse_config(
            ConfiguredKind::AzureOpenAi,
            &json!({"api_key":"fixture", "endpoint":"https://example.test?api-version=preview"})
                .to_string(),
        )
        .unwrap();
        assert_eq!(
            defaults.models_url,
            "https://example.test/openai/v1/models?api-version=preview"
        );
        assert_eq!(
            defaults.inference_url,
            "https://example.test/openai/v1/responses?api-version=preview"
        );
        for value in [
            "https://user:secret@example.test/responses?api-version=v1",
            "https://example.test/responses?api-version=v1#secret",
            "http://example.test/responses?api-version=v1",
            "https://example.test/responses?token=secret",
            "https://example.test/responses?api-version=v1&token=secret",
            "https://example.test/responses?api-version=v1&api-version=preview",
            "https://example.test/responses?api-version=",
        ] {
            bundle["inference_url"] = json!(value);
            assert!(parse_config(ConfiguredKind::AzureOpenAi, &bundle.to_string()).is_err());
        }
        assert!(validate_url(
            "https://example.test/responses?api-version=v1",
            ConfiguredKind::Custom
        )
        .is_err());
    }

    #[test]
    fn api_address_2_azure_resource_and_base_paths_build_routes_once() {
        for path in [
            "",
            "/",
            "/openai",
            "/openai/",
            "/openai/v1",
            "/openai/v1/",
            "/openai/v1/responses",
            "/openai/v1/responses/",
        ] {
            let bundle =
                json!({"api_key":"fixture", "endpoint":format!("https://example.test{path}")});
            let config = parse_config(ConfiguredKind::AzureOpenAi, &bundle.to_string()).unwrap();
            assert_eq!(config.models_url, "https://example.test/openai/v1/models");
            assert_eq!(
                config.inference_url,
                "https://example.test/openai/v1/responses"
            );
        }
        for path in [
            "/openai/deployments/fixture",
            "/openai/deployments/fixture/chat/completions",
            "/other",
        ] {
            let bundle =
                json!({"api_key":"fixture", "endpoint":format!("https://example.test{path}")});
            assert!(parse_config(ConfiguredKind::AzureOpenAi, &bundle.to_string()).is_err());
        }
    }

    #[test]
    fn configured_instruction_role_reaches_requests_and_preserves_model_roles() {
        let config = parse_config(ConfiguredKind::Custom, &json!({"api_key":"fixture", "models_url":"https://example.test/models", "inference_url":"https://example.test/chat/completions", "instruction_role":"developer"}).to_string()).unwrap();
        let models = parse_models(&json!({"data":[{"id":"unknown"},{"id":"ordinary","capabilities":{"instruction_role":"system"}}]}), &config).unwrap();
        let request: ChatRequest = serde_json::from_value(json!({"provider_id":"custom", "model_id":"unknown", "messages":[{"role":"system","content":"instructions"}]})).unwrap();
        assert_eq!(
            body_for_model(&models[0], &request, "", false).unwrap()["messages"][0]["role"],
            "developer"
        );
        assert_eq!(
            body_for_model(&models[1], &request, "", false).unwrap()["messages"][0]["role"],
            "system"
        );
    }

    #[test]
    fn api_address_3_custom_inference_requires_selected_operation_and_normalizes_slash() {
        for kind in [ConfiguredKind::Custom, ConfiguredKind::CloudflareGateway] {
            for (protocol, operation) in [
                ("openai_compatible", "/chat/completions"),
                ("openai_responses", "/responses"),
                ("anthropic_messages", "/messages"),
                ("pi_messages", "/messages"),
            ] {
                let mut bundle = json!({"api_key":"fixture", "models_url":"https://example.test/models", "protocol":protocol});
                for base in ["", "/", "/v1", "/v1/", "/gateway/v1/", "/models"] {
                    bundle["inference_url"] = json!(format!("https://example.test{base}"));
                    assert!(parse_config(kind, &bundle.to_string()).is_err());
                }
                for wrong in ["/chat/completions", "/responses", "/messages"]
                    .into_iter()
                    .filter(|path| *path != operation)
                {
                    bundle["inference_url"] = json!(format!("https://example.test/v1{wrong}"));
                    assert!(parse_config(kind, &bundle.to_string()).is_err());
                }
                for trailing in ["", "/"] {
                    bundle["inference_url"] = json!(format!(
                        "https://example.test/gateway/v1{operation}{trailing}"
                    ));
                    let config = parse_config(kind, &bundle.to_string()).unwrap();
                    assert_eq!(
                        config.inference_url,
                        format!("https://example.test/gateway/v1{operation}")
                    );
                }
            }
        }
    }

    #[test]
    fn azure_credential_kind_selects_the_authentication_header() {
        for (field, header, value) in [
            ("access_token", "authorization", "Bearer fixture"),
            ("token", "authorization", "Bearer fixture"),
            ("api_key", "api-key", "fixture"),
        ] {
            let mut bundle = json!({"endpoint":"https://example.test"});
            bundle[field] = json!("fixture");
            let config = parse_config(ConfiguredKind::AzureOpenAi, &bundle.to_string()).unwrap();
            assert_eq!(config.headers()[1].name, header);
            assert_eq!(config.headers()[1].value, value);
        }
    }

    #[test]
    fn custom_no_auth_is_explicit_and_omits_credentials() {
        let mut bundle = json!({"auth_mode":"none", "models_url":"http://localhost:1234/models", "inference_url":"http://localhost:1234/chat/completions"});
        let config = parse_config(ConfiguredKind::Custom, &bundle.to_string()).unwrap();
        assert_eq!(config.headers().len(), 1);
        assert_eq!(config.headers()[0].name, "content-type");
        for kind in [
            ConfiguredKind::AzureOpenAi,
            ConfiguredKind::Bedrock,
            ConfiguredKind::CloudflareWorkers,
            ConfiguredKind::CloudflareGateway,
        ] {
            assert!(parse_config(kind, &bundle.to_string()).is_err());
        }
        bundle["api_key"] = json!("fixture");
        assert!(parse_config(ConfiguredKind::Custom, &bundle.to_string()).is_err());
        bundle.as_object_mut().unwrap().remove("api_key");
        bundle.as_object_mut().unwrap().remove("auth_mode");
        assert!(parse_config(ConfiguredKind::Custom, &bundle.to_string()).is_err());
    }

    #[test]
    fn configured_transport_headers_and_credential_bytes_are_not_normalized_or_repurposed() {
        let exact = parse_config(ConfiguredKind::Custom,
            r#"{"api_key":"  fixture-token ","models_url":"https://example.test/models","inference_url":"https://example.test/chat/completions"}"#).unwrap();
        assert_eq!(exact.headers()[1].value, "Bearer   fixture-token ");
        for header in [
            "user-agent",
            "proxy-authorization",
            "host",
            "connection",
            "invalid\\r\\nheader",
        ] {
            let bundle = json!({"api_key":"fixture","models_url":"https://example.test/models","inference_url":"https://example.test/chat/completions","auth_header":header});
            assert!(parse_config(ConfiguredKind::Custom, &bundle.to_string()).is_err());
        }
        let bundle = json!({"api_key":"fixture\r\nsecret","models_url":"https://example.test/models","inference_url":"https://example.test/chat/completions"});
        let error = parse_config(ConfiguredKind::Custom, &bundle.to_string())
            .err()
            .unwrap()
            .to_string();
        assert!(!error.contains("secret"));
        for url in [
            "https://user:private@example.test/models",
            "https://example.test/models?token=private",
            "https://example.test/models#private",
        ] {
            assert!(validate_url(url, ConfiguredKind::Custom).is_err());
        }
    }

    #[test]
    fn explicit_protocol_overrides_responses_defaults() {
        for kind in [ConfiguredKind::AzureOpenAi, ConfiguredKind::Bedrock] {
            for (selection, expected) in [
                (None, ModelProtocol::OpenAiResponses),
                (Some("openai_compatible"), ModelProtocol::OpenAiCompatible),
                (Some("openai_responses"), ModelProtocol::OpenAiResponses),
                (Some("anthropic_messages"), ModelProtocol::AnthropicMessages),
                (Some("pi_messages"), ModelProtocol::RadiusMessages),
            ] {
                let mut bundle = json!({"api_key":"fixture", "region":"us-east-1", "endpoint":"https://example.test"});
                if let Some(selection) = selection {
                    bundle["protocol"] = json!(selection);
                }
                if expected != ModelProtocol::OpenAiResponses {
                    assert!(parse_config(kind, &bundle.to_string()).is_err());
                    bundle["inference_url"] = json!("https://example.test/responses");
                    assert!(parse_config(kind, &bundle.to_string()).is_err());
                    let url = if expected == ModelProtocol::OpenAiCompatible {
                        "https://example.test/chat/completions"
                    } else {
                        "https://example.test/messages"
                    };
                    bundle["inference_url"] = json!(url);
                    assert!(parse_config(kind, &bundle.to_string()).is_ok());
                    bundle["inference_url"] = json!("https://example.test/generate/");
                    if matches!(kind, ConfiguredKind::Bedrock) {
                        bundle.as_object_mut().unwrap().remove("endpoint");
                        bundle["region"] = json!("fixture-label");
                        assert!(parse_config(kind, &bundle.to_string()).is_err());
                        bundle["models_url"] = json!("https://example.test/models");
                    }
                }
                let config = parse_config(kind, &bundle.to_string()).unwrap();
                if let Some(explicit_url) = bundle["inference_url"].as_str() {
                    assert_eq!(config.inference_url, explicit_url);
                }
                let models = parse_models(&json!({"data":[{"id":"fixture"}]}), &config).unwrap();
                assert_eq!(models[0].protocol, expected);
                if expected == ModelProtocol::OpenAiCompatible {
                    let request: ChatRequest = serde_json::from_value(json!({
                        "provider_id":"fixture", "model_id":"fixture", "messages":[]
                    }))
                    .unwrap();
                    let body = body_for_model(&models[0], &request, "", false).unwrap();
                    assert!(body.get("messages").is_some());
                    assert!(body.get("input").is_none());
                    let response = normalize_response(
                        expected,
                        &json!({"choices":[{"message":{"content":"ok"}}]}),
                        &[],
                    )
                    .unwrap();
                    assert_eq!(response.text, "ok");
                }
            }
        }
    }

    #[test]
    fn configured_and_standard_catalogs_share_tool_choice_capabilities() {
        let config = parse_config(ConfiguredKind::Custom,
            r#"{"api_key":"x","models_url":"https://example.test/models","inference_url":"https://example.test/chat/completions"}"#).unwrap();
        for declaration in [
            json!({"supported_parameters":["tools","tool_choice"]}),
            json!({"capabilities":{"supports":{"forced_tool_choice":true}}}),
        ] {
            let mut entry = declaration;
            entry["id"] = json!("fixture");
            entry["tool_call"] = json!(true);
            let raw = json!({"data":[entry]});
            let configured = parse_models(&raw, &config).unwrap();
            let standard = crate::providers::discovery::parse_openai_catalog(
                &raw,
                &config.inference_url,
                config.protocol,
            )
            .unwrap();
            assert_eq!(configured, standard);
            assert!(configured[0].supports_forced_tool_choice);
            for choice in ["required", "named"] {
                let mut request: ChatRequest = serde_json::from_value(json!({
                    "provider_id":"custom", "model_id":"fixture", "messages":[],
                    "tools":[{"name":"read", "description":"read", "parameters":{"type":"object"}}]
                }))
                .unwrap();
                request.tool_choice = if choice == "required" {
                    kanto_contracts::providers::wire::ToolChoice::Required
                } else {
                    kanto_contracts::providers::wire::ToolChoice::Tool("read".into())
                };
                let body = body_for_model(&configured[0], &request, "", false).unwrap();
                assert_eq!(
                    body,
                    body_for_model(&standard[0], &request, "", false).unwrap()
                );
                assert_ne!(body["tool_choice"], json!("auto"));
            }
        }
    }

    #[test]
    fn pv1b_configured_bare_array_keeps_ids() {
        let config = parse_config(ConfiguredKind::Custom,
            r#"{"api_key":"x","models_url":"https://example.test/models","inference_url":"https://example.test/chat/completions"}"#).unwrap();
        let models = parse_models(&json!([{"id":"Exact/Model:free"}]), &config).unwrap();
        assert_eq!(models[0].id, "Exact/Model:free");
    }

    #[test]
    fn pv1b_lmstudio_native_list_maps_loaded_context_and_capabilities() {
        let config = parse_config(ConfiguredKind::Custom,
            r#"{"api_key":"x","models_url":"http://localhost:1234/api/v1/models","inference_url":"http://localhost:1234/v1/chat/completions"}"#).unwrap();
        for (vision, tools) in [(true, true), (false, false)] {
            let raw = json!({"models":[{"key":"Exact/Model","type":"llm","max_context_length":32768,
                "loaded_instances":[{"config":{"context_length":8192}},{"config":{"context_length":4096}}],
                "capabilities":{"vision":vision,"trained_for_tool_use":tools}}]});
            let models = parse_models(&raw, &config).unwrap();
            assert_eq!(models[0].id, "Exact/Model");
            assert_eq!(models[0].capabilities.context_window.value(), Some(&4096));
            assert_eq!(models[0].metadata["tool_call"], json!(tools));
            assert_eq!(
                models[0]
                    .capabilities
                    .input_modalities
                    .value()
                    .unwrap()
                    .contains(&"image".to_owned()),
                vision
            );
        }
    }

    #[test]
    fn parses_runtime_catalog_without_provider_model_constants() {
        let config = parse_config(
            ConfiguredKind::Custom,
            r#"{"api_key":"x","models_url":"https://example.test/models","inference_url":"https://example.test/chat/completions"}"#,
        )
        .unwrap();
        let models = parse_models(
            &json!({"data":[{"id":"future"},{"id":"plain","tool_call":false}]}),
            &config,
        )
        .unwrap();
        assert_eq!(models[0].id, "future");
        assert_eq!(models[0].metadata["tool_call"], json!(true));
        assert_eq!(models[1].metadata["tool_call"], json!(false));
    }
}
