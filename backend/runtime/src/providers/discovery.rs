//! Authenticated remote model-catalog discovery.
//!
//! Model IDs and capabilities are data returned by providers. This module does
//! not contain a model allowlist or a guessed fallback catalog.

use super::inference::network::read_bounded_bytes;
use kanto_contracts::providers::catalog::{
    CapabilityStatus, ModelCapabilities, ModelLifecycleStatus, ModelProtocol,
    ReasoningCapabilities, ReasoningWireFormat,
};
use kanto_contracts::providers::metadata::{Model, ModelCatalog};
use kanto_contracts::providers::ThinkingVariant;
use serde_json::Value;

const MAX_CATALOG_BYTES: usize = 4 * 1024 * 1024;

pub async fn fetch_authenticated_json(
    client: &crate::providers::data::AdapterClient,
    endpoint: &str,
    authorization: crate::providers::api_key::ProbeAuthorization,
    credential: &str,
) -> anyhow::Result<Value> {
    let authorization = match authorization {
        crate::providers::api_key::ProbeAuthorization::Bearer => format!("Bearer {credential}"),
        crate::providers::api_key::ProbeAuthorization::Raw => credential.to_owned(),
    };
    let response = client
        .get(endpoint)
        .header("accept", "application/json")
        .header("authorization", authorization)
        .send()
        .await?;
    read_catalog_response(response, endpoint, &[credential]).await
}

pub async fn discover_openai_catalog(
    client: &crate::providers::data::AdapterClient,
    label: &'static str,
    catalog: ModelCatalog,
    credential: &str,
) -> anyhow::Result<Vec<Model>> {
    if let ModelCatalog::Routed {
        models_endpoint,
        base_url,
    } = catalog
    {
        return discover_routed_catalog(client, label, models_endpoint, base_url, credential).await;
    }
    let (models_endpoint, inference_endpoint, protocol, id_suffix) = match catalog {
        ModelCatalog::OpenAi {
            models_endpoint,
            inference_endpoint,
            protocol,
        } => (models_endpoint, inference_endpoint, protocol, None),
        ModelCatalog::OpenAiIdSuffix {
            models_endpoint,
            inference_endpoint,
            protocol,
            suffix,
        } => (models_endpoint, inference_endpoint, protocol, Some(suffix)),
        _ => anyhow::bail!("{label} has no OpenAI-compatible model catalog"),
    };

    if protocol == ModelProtocol::AnthropicMessages {
        let raw = read_anthropic_catalog(
            client,
            models_endpoint,
            vec![
                super::HeaderPair {
                    name: "x-api-key".into(),
                    value: credential.into(),
                },
                super::HeaderPair {
                    name: "anthropic-version".into(),
                    value: "2023-06-01".into(),
                },
            ],
        )
        .await?;
        return parse_openai_catalog(&raw, inference_endpoint, protocol);
    }
    let mut request = client
        .get(models_endpoint)
        .header("accept", "application/json");
    if !credential.is_empty() {
        request = request.header("authorization", format!("Bearer {credential}"));
    }
    let response = request.send().await?;
    let raw = read_catalog_response(response, models_endpoint, &[credential]).await?;
    let mut models = parse_openai_catalog(&raw, inference_endpoint, protocol)?;
    if let Some(suffix) = id_suffix {
        retain_id_suffix(&mut models, suffix);
        if models.is_empty() {
            anyhow::bail!("remote model catalog returned no models matching '{suffix}'")
        }
    }
    Ok(models)
}

/// Lists models whose entries name the wire routes they accept. Each model is
/// routed to its preferred route (Responses, then Messages, then Chat Completions);
/// a model that names none of them is skipped because Kanto cannot call it.
async fn discover_routed_catalog(
    client: &crate::providers::data::AdapterClient,
    _label: &'static str,
    models_endpoint: &str,
    base_url: &str,
    credential: &str,
) -> anyhow::Result<Vec<Model>> {
    let response = client
        .get(models_endpoint)
        .header("accept", "application/json")
        .header("authorization", format!("Bearer {credential}"))
        .send()
        .await?;
    let raw = read_catalog_response(response, models_endpoint, &[credential]).await?;
    let mut models = Vec::new();
    for entry in raw
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        let Some((protocol, suffix)) = preferred_route(entry) else {
            continue;
        };
        let endpoint = format!("{base_url}{suffix}");
        models.extend(parse_openai_catalog(
            &serde_json::json!({"data": [entry]}),
            &endpoint,
            protocol,
        )?);
    }
    Ok(models)
}

/// The route a model should use, from the `supported_endpoints` names it lists.
fn preferred_route(entry: &Value) -> Option<(ModelProtocol, &'static str)> {
    let routes: Vec<&str> = entry
        .get("supported_endpoints")?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .collect();
    let offers = |suffix: &str| routes.iter().any(|route| route.ends_with(suffix));
    if offers("/responses") {
        Some((ModelProtocol::OpenAiResponses, "/responses"))
    } else if offers("/messages") {
        Some((ModelProtocol::AnthropicMessages, "/messages"))
    } else if offers("/chat/completions") {
        Some((ModelProtocol::OpenAiCompatible, "/chat/completions"))
    } else {
        None
    }
}

pub(crate) async fn read_anthropic_catalog(
    client: &crate::providers::data::AdapterClient,
    endpoint: &str,
    headers: Vec<super::HeaderPair>,
) -> anyhow::Result<Value> {
    let headers = crate::providers::inference::headers_from_pairs(headers)?;
    let mut entries = Vec::new();
    let mut cursor: Option<String> = None;
    let mut cursors = std::collections::BTreeSet::new();
    loop {
        let mut url = url::Url::parse(endpoint)?;
        if let Some(cursor) = &cursor {
            url.query_pairs_mut().append_pair("after_id", cursor);
        }
        let response = client
            .get(url)
            .header("accept", "application/json")
            .headers(headers.clone())
            .send()
            .await?;
        let secrets: Vec<&str> = headers
            .values()
            .filter_map(|value| value.to_str().ok())
            .collect();
        let raw = read_catalog_response(response, endpoint, &secrets).await?;
        cursor = append_anthropic_page(&mut entries, raw)?;
        let Some(cursor) = &cursor else { break };
        anyhow::ensure!(
            cursors.len() < 100 && cursors.insert(cursor.clone()),
            "Claude model catalog repeated a cursor or exceeded the page limit"
        );
    }
    Ok(serde_json::json!({"data": entries}))
}

fn append_anthropic_page(entries: &mut Vec<Value>, raw: Value) -> anyhow::Result<Option<String>> {
    let page = raw["data"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Claude model catalog has no data array"))?;
    entries.extend(page.iter().cloned());
    anyhow::ensure!(
        entries.len() <= 4096 && serde_json::to_vec(&entries)?.len() <= MAX_CATALOG_BYTES,
        "Claude model catalog exceeds the supported bound"
    );
    if raw["has_more"].as_bool() != Some(true) {
        return Ok(None);
    }
    Ok(Some(
        raw["last_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Claude model catalog has no pagination cursor"))?
            .to_owned(),
    ))
}

pub fn parse_openai_catalog(
    raw: &Value,
    inference_endpoint: &str,
    default_protocol: ModelProtocol,
) -> anyhow::Result<Vec<Model>> {
    let data = raw
        .as_array()
        .or_else(|| raw.get("data").and_then(Value::as_array))
        .ok_or_else(|| anyhow::anyhow!("remote model catalog has no model array"))?;
    let mut models = Vec::new();
    for entry in data {
        let Some(id) = entry.get("id").and_then(Value::as_str).map(str::trim) else {
            continue;
        };
        if id.is_empty() {
            continue;
        }
        let name = ["name", "display_name", "displayName"]
            .into_iter()
            .find_map(|key| entry.get(key).and_then(Value::as_str))
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(id);
        let advertised = advertised_protocol(entry);
        let protocol = advertised.unwrap_or(default_protocol);
        let endpoint = if advertised.is_some() && protocol != default_protocol {
            endpoint_for_advertised_protocol(inference_endpoint, protocol)
        } else {
            inference_endpoint.to_owned()
        };
        models.push(model_from_metadata(entry, id, name, &endpoint, protocol));
    }
    if models.is_empty() {
        anyhow::bail!("remote model catalog returned no usable models")
    }
    Ok(models)
}

pub(crate) fn model_from_metadata(
    entry: &Value,
    id: &str,
    name: &str,
    endpoint: &str,
    protocol: ModelProtocol,
) -> Model {
    let capabilities = capabilities_from_metadata(entry, protocol);
    let thinking_variants = capabilities
        .reasoning
        .value()
        .map(|reasoning| {
            let mut variants = vec![ThinkingVariant::Default];
            variants.extend(reasoning.variants.iter().copied());
            variants
        })
        .unwrap_or_else(|| vec![ThinkingVariant::Default]);
    let supports_forced_tool_choice = entry
        .pointer("/capabilities/supports/forced_tool_choice")
        .and_then(Value::as_bool)
        .or_else(|| {
            entry
                .pointer("/capabilities/supports/tool_choice")
                .and_then(Value::as_bool)
        })
        .or_else(|| {
            entry
                .get("supported_parameters")
                .and_then(Value::as_array)
                .map(|parameters| {
                    parameters
                        .iter()
                        .filter_map(Value::as_str)
                        .any(|parameter| parameter == "tool_choice")
                })
        })
        .unwrap_or(false);
    Model {
        name: name.to_owned(),
        id: id.to_owned(),
        endpoint: endpoint.to_owned(),
        protocol,
        thinking_variants,
        supports_forced_tool_choice,
        operations: if advertises_conversation(entry, &capabilities) {
            vec![kanto_contracts::providers::operations::ProviderOperation::Conversation]
        } else {
            Vec::new()
        },
        capabilities,
        metadata: entry.clone(),
    }
}

pub(crate) fn advertises_conversation(entry: &Value, capabilities: &ModelCapabilities) -> bool {
    // Only explicit non-chat declarations exclude an otherwise plausible text model.
    if entry
        .pointer("/capabilities/completion_chat")
        .and_then(Value::as_bool)
        == Some(false)
    {
        return false;
    }
    if let Some(kind) = entry.get("type").and_then(Value::as_str) {
        if matches!(
            kind,
            "embedding"
                | "embeddings"
                | "image"
                | "audio"
                | "video"
                | "rerank"
                | "moderation"
                | "transcription"
                | "speech"
                | "classifier"
        ) {
            return false;
        }
    }
    if let Some(endpoints) = entry.get("supported_endpoints").and_then(Value::as_array) {
        if !endpoints.is_empty() && advertised_protocol(entry).is_none() {
            return false;
        }
    }
    [
        &capabilities.input_modalities,
        &capabilities.output_modalities,
    ]
    .into_iter()
    .all(|modalities| {
        modalities
            .value()
            .is_none_or(|values| values.iter().any(|value| value == "text"))
    })
}

pub fn capabilities_from_metadata(raw: &Value, protocol: ModelProtocol) -> ModelCapabilities {
    let (mut capabilities, invalid_ceiling) = parse_capabilities(raw, protocol, None);
    if invalid_ceiling {
        capabilities.lifecycle_status =
            CapabilityStatus::available(ModelLifecycleStatus::Unavailable);
    }
    capabilities
}

/// Report an oversized ceiling only if no authoritative primary ceiling covers it.
fn parse_capabilities(
    raw: &Value,
    protocol: ModelProtocol,
    primary: Option<&ModelCapabilities>,
) -> (ModelCapabilities, bool) {
    let input_modalities = string_array(raw.pointer("/modalities/input"))
        .or_else(|| string_array(raw.pointer("/architecture/input_modalities")));
    let output_modalities = string_array(raw.pointer("/modalities/output"))
        .or_else(|| string_array(raw.pointer("/architecture/output_modalities")));
    let context_window = first_u64(
        raw,
        &[
            "/top_provider/context_length",
            "/limit/context",
            "/context_window",
            "/context_length",
            "/max_context_length",
            "/max_model_len",
            "/inputTokenLimit",
            "/metadata/context_limit",
        ],
    );
    let max_input_tokens = first_u64(
        raw,
        &["/limit/input", "/max_input_tokens", "/inputTokenLimit"],
    );
    let max_output_tokens = first_u64(
        raw,
        &[
            "/limit/output",
            "/max_output_tokens",
            "/outputTokenLimit",
            "/top_provider/max_completion_tokens",
            "/metadata/output_budget",
        ],
    );
    const MAX_CATALOG_TOKENS: u64 = 1_000_000_000_000;
    let oversized = |reported: Option<u64>, existing: Option<&u64>| {
        existing.is_none() && reported.is_some_and(|value| value > MAX_CATALOG_TOKENS)
    };
    let invalid_ceiling = oversized(
        context_window,
        primary.and_then(|p| p.context_window.value()),
    ) || oversized(
        max_input_tokens,
        primary.and_then(|p| p.max_input_tokens.value()),
    ) || oversized(
        max_output_tokens,
        primary.and_then(|p| p.max_output_tokens.value()),
    );
    let lifecycle_status = lifecycle_status(raw);

    let explicitly_supported = raw
        .get("reasoning")
        .and_then(Value::as_bool)
        .or_else(|| {
            raw.pointer("/capabilities/supports/reasoning")
                .and_then(Value::as_bool)
        })
        .or_else(|| {
            raw.pointer("/capabilities/supports/reasoning_effort")
                .and_then(Value::as_bool)
        });
    let mut variants = Vec::new();
    if let Some(options) = raw.get("reasoning_options").and_then(Value::as_array) {
        for option in options {
            match option.get("type").and_then(Value::as_str) {
                Some("toggle" | "budget_tokens") => {}
                Some("effort") => {
                    if let Some(values) = option.get("values").and_then(Value::as_array) {
                        for value in values.iter().filter_map(Value::as_str) {
                            if let Some(variant) = reasoning_variant(value) {
                                push_variant(&mut variants, variant);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
    }
    if let Some(levels) = raw
        .get("supported_reasoning_levels")
        .and_then(Value::as_array)
    {
        for level in levels {
            let value = level
                .get("effort")
                .and_then(Value::as_str)
                .or_else(|| level.as_str());
            if let Some(variant) = value.and_then(reasoning_variant) {
                push_variant(&mut variants, variant);
            }
        }
    }
    let reasoning_known = explicitly_supported.is_some()
        || raw.get("reasoning_options").is_some()
        || raw.get("supported_reasoning_levels").is_some();
    let reasoning = if reasoning_known {
        let supported = explicitly_supported.unwrap_or(
            !variants.is_empty()
                || raw
                    .get("reasoning_options")
                    .and_then(Value::as_array)
                    .is_some_and(|options| {
                        options.iter().any(|option| {
                            matches!(option["type"].as_str(), Some("toggle" | "budget_tokens"))
                        })
                    }),
        );
        let wire_format = if supported && !variants.is_empty() {
            match protocol {
                ModelProtocol::OpenAiCompatible => {
                    CapabilityStatus::available(ReasoningWireFormat::OpenAiCompatibleEffort)
                }
                ModelProtocol::OpenAiResponses => {
                    CapabilityStatus::available(ReasoningWireFormat::OpenAiResponsesEffort)
                }
                _ => CapabilityStatus::Unavailable,
            }
        } else {
            CapabilityStatus::Unavailable
        };
        CapabilityStatus::available(ReasoningCapabilities {
            supported,
            variants,
            wire_format,
        })
    } else {
        CapabilityStatus::Unavailable
    };

    let capabilities = ModelCapabilities {
        input_modalities: input_modalities
            .map(CapabilityStatus::available)
            .unwrap_or_default(),
        output_modalities: output_modalities
            .map(CapabilityStatus::available)
            .unwrap_or_default(),
        context_window: context_window
            .filter(|value| *value <= MAX_CATALOG_TOKENS)
            .map(CapabilityStatus::available)
            .unwrap_or_default(),
        max_input_tokens: max_input_tokens
            .filter(|value| *value <= MAX_CATALOG_TOKENS)
            .map(CapabilityStatus::available)
            .unwrap_or_default(),
        max_output_tokens: max_output_tokens
            .filter(|value| *value <= MAX_CATALOG_TOKENS)
            .map(CapabilityStatus::available)
            .unwrap_or_default(),
        reasoning,
        speed: Default::default(),
        lifecycle_status: lifecycle_status
            .map(CapabilityStatus::available)
            .unwrap_or_default(),
    };
    (capabilities, invalid_ceiling)
}

pub fn set_reasoning_wire_format(model: &mut Model, wire_format: ReasoningWireFormat) {
    if let CapabilityStatus::Available { value: reasoning } = &mut model.capabilities.reasoning {
        if wire_format == ReasoningWireFormat::AnthropicAdaptiveEffort {
            reasoning.variants.retain(|variant| {
                matches!(
                    variant,
                    ThinkingVariant::None
                        | ThinkingVariant::Low
                        | ThinkingVariant::Medium
                        | ThinkingVariant::High
                        | ThinkingVariant::XHigh
                        | ThinkingVariant::Max
                )
            });
            model.thinking_variants.retain(|variant| {
                *variant == ThinkingVariant::Default || reasoning.variants.contains(variant)
            });
        }
        if reasoning.supported && !reasoning.variants.is_empty() {
            reasoning.wire_format = CapabilityStatus::available(wire_format);
        } else if wire_format == ReasoningWireFormat::AnthropicAdaptiveEffort {
            reasoning.wire_format = CapabilityStatus::Unavailable;
        }
    }
}

pub fn merge_capabilities(target: &mut ModelCapabilities, raw: &Value, protocol: ModelProtocol) {
    let (discovered, invalid_ceiling) = parse_capabilities(raw, protocol, Some(target));
    macro_rules! fill_unavailable {
        ($field:ident) => {
            if matches!(target.$field, CapabilityStatus::Unavailable)
                && matches!(discovered.$field, CapabilityStatus::Available { .. })
            {
                target.$field = discovered.$field;
            }
        };
    }
    fill_unavailable!(input_modalities);
    fill_unavailable!(output_modalities);
    fill_unavailable!(context_window);
    fill_unavailable!(max_input_tokens);
    fill_unavailable!(max_output_tokens);
    fill_unavailable!(lifecycle_status);
    // Do not fall back to context for a ceiling present but out of bounds.
    if invalid_ceiling {
        target.lifecycle_status = CapabilityStatus::available(ModelLifecycleStatus::Unavailable);
    }

    match (&mut target.reasoning, discovered.reasoning) {
        (
            CapabilityStatus::Available { value: current },
            CapabilityStatus::Available {
                value: supplemental,
            },
        ) if current.supported && current.variants.is_empty() => {
            current.variants = supplemental.variants;
            current.wire_format = supplemental.wire_format;
        }
        (slot @ CapabilityStatus::Unavailable, available @ CapabilityStatus::Available { .. }) => {
            *slot = available;
        }
        _ => {}
    }
}

fn lifecycle_status(raw: &Value) -> Option<ModelLifecycleStatus> {
    if raw.get("deprecated").and_then(Value::as_bool) == Some(true) {
        return Some(ModelLifecycleStatus::Deprecated);
    }
    let status = ["/status", "/lifecycle/status", "/capabilities/status"]
        .iter()
        .find_map(|pointer| raw.pointer(pointer).and_then(Value::as_str))?
        .trim()
        .to_ascii_lowercase();
    match status.as_str() {
        "active" | "available" | "stable" | "ga" => Some(ModelLifecycleStatus::Active),
        "preview" | "alpha" | "experimental" => Some(ModelLifecycleStatus::Preview),
        "beta" => Some(ModelLifecycleStatus::Beta),
        "deprecated" | "legacy" => Some(ModelLifecycleStatus::Deprecated),
        "retired" | "sunset" | "end_of_life" | "eol" => Some(ModelLifecycleStatus::Retired),
        "unavailable" | "disabled" => Some(ModelLifecycleStatus::Unavailable),
        _ => None,
    }
}

fn first_u64(raw: &Value, pointers: &[&str]) -> Option<u64> {
    pointers.iter().find_map(|pointer| {
        raw.pointer(pointer)
            .and_then(Value::as_u64)
            .filter(|value| *value > 0)
    })
}

fn string_array(value: Option<&Value>) -> Option<Vec<String>> {
    let values = value?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .collect::<Vec<_>>();
    (!values.is_empty()).then_some(values)
}

fn reasoning_variant(value: &str) -> Option<ThinkingVariant> {
    match value.to_ascii_lowercase().as_str() {
        "none" => Some(ThinkingVariant::None),
        "minimal" => Some(ThinkingVariant::Minimal),
        "low" => Some(ThinkingVariant::Low),
        "medium" => Some(ThinkingVariant::Medium),
        "high" => Some(ThinkingVariant::High),
        "xhigh" => Some(ThinkingVariant::XHigh),
        "max" => Some(ThinkingVariant::Max),
        _ => None,
    }
}

fn push_variant(variants: &mut Vec<ThinkingVariant>, variant: ThinkingVariant) {
    if !variants.contains(&variant) {
        variants.push(variant);
    }
}

fn retain_id_suffix(models: &mut Vec<Model>, suffix: &str) {
    models.retain(|model| model.id.ends_with(suffix));
}

fn advertised_protocol(entry: &Value) -> Option<ModelProtocol> {
    let endpoints = entry.get("supported_endpoints")?.as_array()?;
    if endpoints
        .iter()
        .filter_map(Value::as_str)
        .any(|path| path.ends_with("/responses"))
    {
        return Some(ModelProtocol::OpenAiResponses);
    }
    if endpoints
        .iter()
        .filter_map(Value::as_str)
        .any(|path| path.ends_with("/messages"))
    {
        return Some(ModelProtocol::AnthropicMessages);
    }
    if endpoints
        .iter()
        .filter_map(Value::as_str)
        .any(|path| path.ends_with("/chat/completions"))
    {
        return Some(ModelProtocol::OpenAiCompatible);
    }
    None
}

fn endpoint_for_advertised_protocol(base_endpoint: &str, protocol: ModelProtocol) -> String {
    let suffixes = ["/chat/completions", "/responses", "/messages"];
    let base = suffixes
        .into_iter()
        .find_map(|suffix| base_endpoint.strip_suffix(suffix))
        .unwrap_or(base_endpoint)
        .trim_end_matches('/');
    match protocol {
        ModelProtocol::ClaudeAgentSdk => "claude-agent-sdk://session".into(),
        ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
            format!("{base}/chat/completions")
        }
        ModelProtocol::OpenAiResponses => format!("{base}/responses"),
        ModelProtocol::AnthropicMessages | ModelProtocol::RadiusMessages => {
            format!("{base}/messages")
        }
    }
}

#[derive(Debug)]
pub struct CredentialRejected(pub String);

impl std::fmt::Display for CredentialRejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for CredentialRejected {}

/// Only this sanitized error may cross the account UI boundary.
#[derive(Debug)]
pub(crate) struct DiscoveryFailure(pub String);

impl std::fmt::Display for DiscoveryFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for DiscoveryFailure {}

pub(crate) async fn read_catalog_response(
    response: reqwest::Response,
    endpoint: &str,
    secrets: &[&str],
) -> anyhow::Result<Value> {
    let status = response.status();
    if status.is_success() {
        return read_bounded_json(response).await;
    }
    let rejected = matches!(status.as_u16(), 401 | 403);
    let bytes = match read_bounded_bytes(response, MAX_CATALOG_BYTES, None).await {
        Ok(bytes) => bytes,
        Err(_) if rejected => {
            return Err(CredentialRejected("The provider rejected the key.".into()).into());
        }
        Err(error) => return Err(error),
    };
    let raw: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    let message = ["/error/message", "/error", "/message", "/detail"]
        .into_iter()
        .find_map(|path| raw.pointer(path).and_then(Value::as_str))
        .unwrap_or("The request failed");
    let message = scrub_provider_message(message, secrets);
    if rejected {
        return Err(CredentialRejected(format!("The provider rejected the key: {message}")).into());
    }
    let reason = if status.as_u16() == 404 {
        format!(
            "Model list not found at {}",
            scrub_models_url(endpoint, secrets)?
        )
    } else {
        format!("{status}: {message}")
    };
    Err(DiscoveryFailure(reason).into())
}

fn scrub_models_url(endpoint: &str, secrets: &[&str]) -> anyhow::Result<String> {
    let mut url = url::Url::parse(endpoint)?;
    // User info, queries and fragments can contain credentials.
    let _ = url.set_username("");
    let _ = url.set_password(None);
    url.set_query(None);
    url.set_fragment(None);
    // URL separators are not token characters: preserve the host and ordinary
    // path segments even when the complete URL is long.
    let keys = regex::Regex::new(r"(?i)sk-[a-z0-9_-]+|[a-z0-9_+=-]{32,}").unwrap();
    let path = keys.replace_all(url.path(), "[redacted]").into_owned();
    url.set_path(&path);
    let mut url = url.to_string();
    for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
        url = url.replace(secret, "[redacted]");
    }
    Ok(url)
}

fn scrub_provider_message(message: &str, secrets: &[&str]) -> String {
    let mut message = message.to_owned();
    for secret in secrets.iter().filter(|secret| !secret.is_empty()) {
        message = message.replace(secret, "[redacted]");
    }
    // Catch echoed headers, common key prefixes and opaque tokens, even when
    // they are not the credential we sent. Scrub before truncating.
    let keys = regex::Regex::new(
        r"(?i)authorization\s*[:=]\s*[^\r\n]+|bearer\s+[^\s,;]+|sk-[a-z0-9_-]+|[a-z0-9_+/=-]{32,}",
    )
    .unwrap();
    let message = keys.replace_all(&message, "[redacted]");
    message
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .filter(|ch| !ch.is_control())
        .take(200)
        .collect()
}

pub async fn read_bounded_json(response: reqwest::Response) -> anyhow::Result<Value> {
    Ok(serde_json::from_slice(
        &read_bounded_bytes(response, MAX_CATALOG_BYTES, None).await?,
    )?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn advertised_protocol_changes_preserve_the_messages_api_version() {
        for (path, expected) in [
            (
                "/chat/completions",
                "https://example.test/prefix/v1/chat/completions",
            ),
            ("/responses", "https://example.test/prefix/v1/responses"),
        ] {
            let models = parse_openai_catalog(
                &json!({"data":[{"id":"fixture", "supported_endpoints":[path]}]}),
                "https://example.test/prefix/v1/messages",
                ModelProtocol::AnthropicMessages,
            )
            .unwrap();
            assert_eq!(models[0].endpoint, expected);
        }
    }

    #[test]
    fn anthropic_catalog_retains_later_pages_and_requires_cursor() {
        let mut entries = Vec::new();
        assert_eq!(
            append_anthropic_page(
                &mut entries,
                json!({"data":[{"id":"first"}],"has_more":true,"last_id":"first"})
            )
            .unwrap()
            .as_deref(),
            Some("first")
        );
        assert!(append_anthropic_page(
            &mut entries,
            json!({"data":[{"id":"later"}],"has_more":false})
        )
        .unwrap()
        .is_none());
        let models = parse_openai_catalog(
            &json!({"data":entries}),
            "https://example.com/messages",
            ModelProtocol::AnthropicMessages,
        )
        .unwrap();
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["first", "later"]
        );
        assert!(append_anthropic_page(&mut entries, json!({"data":[],"has_more":true})).is_err());
    }

    #[tokio::test]
    async fn chunked_catalog_is_rejected_before_eof() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = [0; 4096];
            let _ = socket.read(&mut request).await.unwrap();
            socket
                .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                .await
                .unwrap();
            let chunk = vec![b'x'; 64 * 1024];
            for _ in 0..=MAX_CATALOG_BYTES / chunk.len() {
                socket.write_all(b"10000\r\n").await.unwrap();
                socket.write_all(&chunk).await.unwrap();
                socket.write_all(b"\r\n").await.unwrap();
            }
            // No terminating chunk: rejection must not wait for EOF.
            let mut byte = [0];
            let _ = socket.read(&mut byte).await;
        });
        let response = reqwest::get(url).await.unwrap();
        let error = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            read_bounded_json(response),
        )
        .await
        .unwrap()
        .unwrap_err();
        assert!(error.to_string().contains("exceeds"));
        tokio::time::timeout(std::time::Duration::from_secs(5), server)
            .await
            .unwrap()
            .unwrap();
    }

    #[test]
    fn catalog_is_entirely_remote_and_capabilities_are_conservative() {
        let models = parse_openai_catalog(
            &json!({"data":[
                {"id":"remote-a","name":"Remote A","supported_parameters":["tools","tool_choice"]},
                {"id":"remote-b","supported_endpoints":["/responses"],"reasoning":true}
            ]}),
            "https://provider.test/v1/chat/completions",
            ModelProtocol::OpenAiCompatible,
        )
        .unwrap();
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["remote-a", "remote-b"]
        );
        assert!(models[0].supports_forced_tool_choice);
        assert!(!models[1].supports_forced_tool_choice);
        assert_eq!(models[1].protocol, ModelProtocol::OpenAiResponses);
        assert_eq!(models[1].endpoint, "https://provider.test/v1/responses");
        assert_eq!(models[1].thinking_variants, [ThinkingVariant::Default]);
        let reasoning = models[1].capabilities.reasoning.value().unwrap();
        assert!(reasoning.supported);
        assert!(reasoning.variants.is_empty());
        assert_eq!(reasoning.wire_format, CapabilityStatus::Unavailable);
    }

    #[test]
    fn custom_catalog_reads_architecture_and_metadata_limits() {
        let models = parse_openai_catalog(
            &json!({"data":[{
                "id":"deepseek-v4.1-flash",
                "architecture":{"input_modalities":["text","image"],"output_modalities":["text"]},
                "metadata":{"context_limit":1048000,"context_budget":328000,"output_budget":128000}
            }]}),
            "https://provider.test/v1/chat/completions",
            ModelProtocol::OpenAiCompatible,
        )
        .unwrap();
        let caps = &models[0].capabilities;
        assert_eq!(caps.input_modalities.value().unwrap(), &["text", "image"]);
        assert_eq!(caps.output_modalities.value().unwrap(), &["text"]);
        assert_eq!(caps.context_window.value(), Some(&1048000));
        assert_eq!(caps.max_output_tokens.value(), Some(&128000));
        assert_eq!(caps.max_input_tokens.value(), None);
        assert_eq!(caps.reasoning.value(), None);
        assert!(!models[0].supports_forced_tool_choice);
    }

    #[test]
    fn pv1b_bare_array_catalog_keeps_ids() {
        let models = parse_openai_catalog(
            &json!([{"id":"Exact/Model:free"}]),
            "https://example.test/chat/completions",
            ModelProtocol::OpenAiCompatible,
        )
        .unwrap();
        assert_eq!(models[0].id, "Exact/Model:free");
    }

    #[test]
    fn pv1b_openrouter_selects_account_catalog() {
        let ModelCatalog::OpenAi {
            models_endpoint, ..
        } = kanto_contracts::providers::inventory::OPENROUTER
            .default_method()
            .catalog
        else {
            panic!("expected OpenAI catalog")
        };
        assert_eq!(models_endpoint, "https://openrouter.ai/api/v1/models/user");
    }

    #[test]
    fn pv1b_serving_context_precedes_general_context() {
        for (route, expected) in [(json!(4096), 4096), (json!(0), 8192), (Value::Null, 8192)] {
            let caps = capabilities_from_metadata(
                &json!({"context_length":8192,
                "top_provider":{"context_length":route}}),
                ModelProtocol::OpenAiCompatible,
            );
            assert_eq!(caps.context_window.value(), Some(&expected));
        }
    }

    #[test]
    fn pv1b_explicit_non_chat_models_are_not_conversations() {
        for entry in [
            json!({"type":"embedding"}),
            json!({"type":"image"}),
            json!({"architecture":{"output_modalities":["audio"]}}),
            json!({"modalities":{"input":["image"],"output":["text"]}}),
            json!({"supported_endpoints":["/embeddings"]}),
            json!({"capabilities":{"completion_chat":false}}),
        ] {
            let model = model_from_metadata(
                &entry,
                "exact",
                "Exact",
                "https://example.test/chat/completions",
                ModelProtocol::OpenAiCompatible,
            );
            assert!(model.operations.is_empty(), "{entry}");
        }
        for entry in [json!({}), json!({"type":"chat"}), json!({"type":"future"})] {
            let model = model_from_metadata(
                &entry,
                "exact",
                "Exact",
                "https://example.test/chat/completions",
                ModelProtocol::OpenAiCompatible,
            );
            assert_eq!(
                model.operations,
                [kanto_contracts::providers::operations::ProviderOperation::Conversation]
            );
        }
    }

    #[test]
    fn openrouter_catalog_reads_common_limits() {
        let caps = capabilities_from_metadata(
            &json!({"context_length":1048000,"top_provider":{"max_completion_tokens":128000}}),
            ModelProtocol::OpenAiCompatible,
        );
        assert_eq!(caps.context_window.value(), Some(&1048000));
        assert_eq!(caps.max_output_tokens.value(), Some(&128000));
        assert_eq!(caps.input_modalities.value(), None);
        assert_eq!(caps.output_modalities.value(), None);
    }

    #[test]
    fn normalizes_only_explicit_modalities_limits_and_reasoning_levels() {
        let capabilities = capabilities_from_metadata(
            &json!({
                "reasoning": true,
                "reasoning_options": [
                    {"type":"toggle"},
                    {"type":"effort","values":["low","high","max","future"]}
                ],
                "modalities":{"input":["text","image"],"output":["text"]},
                "limit":{"context":200000,"input":180000,"output":128000},
                "status":"deprecated"
            }),
            ModelProtocol::OpenAiCompatible,
        );
        assert_eq!(
            capabilities.input_modalities.value().unwrap(),
            &["text".to_owned(), "image".to_owned()]
        );
        assert_eq!(capabilities.context_window.value(), Some(&200000));
        assert_eq!(capabilities.max_input_tokens.value(), Some(&180000));
        assert_eq!(capabilities.max_output_tokens.value(), Some(&128000));
        assert_eq!(
            capabilities.lifecycle_status.value(),
            Some(&ModelLifecycleStatus::Deprecated)
        );
        let reasoning = capabilities.reasoning.value().unwrap();
        assert_eq!(
            reasoning.variants,
            [
                ThinkingVariant::Low,
                ThinkingVariant::High,
                ThinkingVariant::Max,
            ]
        );
        assert_eq!(
            reasoning.wire_format.value(),
            Some(&ReasoningWireFormat::OpenAiCompatibleEffort)
        );
    }

    #[test]
    fn supplemental_metadata_fills_gaps_without_overriding_provider_limits() {
        let mut provider = capabilities_from_metadata(
            &json!({"reasoning":true,"limit":{"context":100000}}),
            ModelProtocol::OpenAiCompatible,
        );
        merge_capabilities(
            &mut provider,
            &json!({
                "reasoning":true,
                "reasoning_options":[{"type":"effort","values":["low","high"]}],
                "limit":{"context":2000000000000u64,"output":32000}
            }),
            ModelProtocol::OpenAiCompatible,
        );
        assert_eq!(provider.lifecycle_status.value(), None);
        assert_eq!(provider.context_window.value(), Some(&100000));
        assert_eq!(provider.max_output_tokens.value(), Some(&32000));
        assert_eq!(
            provider.reasoning.value().unwrap().variants,
            [ThinkingVariant::Low, ThinkingVariant::High]
        );
    }

    #[test]
    fn free_tier_filter_uses_only_remote_catalog_ids() {
        let mut models = parse_openai_catalog(
            &json!({"data":[{"id":"paid"},{"id":"new-model-free"}]}),
            "https://provider.test/v1/chat/completions",
            ModelProtocol::OpenAiCompatible,
        )
        .unwrap();
        retain_id_suffix(&mut models, "-free");
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            ["new-model-free"]
        );
    }
}

#[cfg(test)]
mod routed_tests {
    use super::*;

    #[test]
    fn routes_each_model_to_its_preferred_wire_route() {
        let both = serde_json::json!({"supported_endpoints": ["/chat/completions", "/responses"]});
        assert!(matches!(
            preferred_route(&both),
            Some((ModelProtocol::OpenAiResponses, "/responses"))
        ));
        let claude = serde_json::json!({"supported_endpoints": ["/messages"]});
        assert!(matches!(
            preferred_route(&claude),
            Some((ModelProtocol::AnthropicMessages, "/messages"))
        ));
        let chat = serde_json::json!({"supported_endpoints": ["/chat/completions"]});
        assert!(matches!(
            preferred_route(&chat),
            Some((ModelProtocol::OpenAiCompatible, "/chat/completions"))
        ));
        assert!(
            preferred_route(&serde_json::json!({"supported_endpoints": ["/embeddings"]})).is_none()
        );
        assert!(preferred_route(&serde_json::json!({"id": "no-routes"})).is_none());
    }
}
