//! Translates OpenAI-, Anthropic- and Gemini-shaped HTTP requests and responses.
//! `router` registers model-listing and generation routes, which dispatch through
//! `provider_client::send_chat` using the authenticated caller's accounts.
//! Requests lower into the shared chat request with their tool calls, tool results,
//! images and effort. Replies raise the shared result back into
//! each protocol's own shape and stream events.
//! It does not implement another inference client or execute returned tool calls;
//! runtime provider adapters handle inference.
use dioxus::server::axum::{
    body::Body,
    extract::{Extension, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::Response,
    routing::{get, post},
    Json, Router,
};
use kanto_contracts::providers::catalog::ModelProtocol;
use kanto_contracts::providers::metadata::Model;
use kanto_contracts::providers::wire::{
    ChatContentPart, ChatMessage, ChatRequest, ChatResponse, ChatRole, ToolCall, ToolChoice,
    ToolDefinition,
};
use kanto_runtime::providers::inference::admission::IntentBounds;
use serde_json::{json, Map, Value};

mod anthropic;
mod gemini;
mod openai_chat;
mod responses;
#[cfg(test)]
mod tests;
use anthropic::compat_messages;
use gemini::{compat_gemini_generate, compat_gemini_models};
use openai_chat::compat_chat_completions;
use responses::compat_responses;

type ApiError = (StatusCode, Json<Value>);

pub fn router(store: kanto_runtime::storage::installed::DurableStore) -> Router {
    Router::new()
        .route("/v1/models", get(compat_models))
        .route("/v1/chat/completions", post(compat_chat_completions))
        .route("/v1/responses", post(compat_responses))
        .route("/v1/messages", post(compat_messages))
        .route("/v1beta/models", get(compat_gemini_models))
        .route("/v1beta/models/{*action}", post(compat_gemini_generate))
        .with_state(store)
}

fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// Response ids must be unique per reply, so they come from randomness, not the clock.
fn response_id(prefix: &str) -> String {
    format!("{prefix}-{:032x}", rand::random::<u128>())
}

fn internal(message: &str) -> ApiError {
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(json!({"error":message})),
    )
}

fn bad_request(message: &str) -> ApiError {
    (StatusCode::BAD_REQUEST, Json(json!({"error":message})))
}

async fn compat_models(
    Extension(principal): Extension<kanto_runtime::identity::Principal>,
    State(state): State<kanto_runtime::storage::installed::DurableStore>,
) -> Result<Json<Value>, ApiError> {
    let mut data = Vec::new();
    for (provider, model) in owned_models(&state, principal.user_id()).await? {
        data.push(json!({
            "id": format!("{}/{}", provider, model.id),
            "object": "model",
            "owned_by": provider,
            "name": model.name,
            "protocol": model.protocol,
        }));
    }
    Ok(Json(json!({"object":"list", "data":data})))
}

/// A protocol request after lowering. Each protocol fills the fields it
/// understands; everything else keeps the shared request's defaults.
struct Lowered {
    account_id: Option<String>,
    messages: Vec<ChatMessage>,
    tools: Vec<ToolDefinition>,
    tool_choice: ToolChoice,
    thinking_variant: Option<kanto_contracts::providers::ThinkingVariant>,
}

fn chat_request(provider_id: &str, model_id: &str, lowered: Lowered) -> ChatRequest {
    ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: provider_id.into(),
        model_id: model_id.into(),
        account_id: lowered.account_id,
        api_key: String::new(),
        messages: lowered.messages,
        thinking_variant: lowered.thinking_variant,
        speed_variant: None,
        tools: lowered.tools,
        tool_choice: lowered.tool_choice,
    }
}

fn required_model(raw: &Value) -> Result<String, ApiError> {
    raw.get("model")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| bad_request("model is required"))
}

fn wants_stream(raw: &Value) -> Result<bool, ApiError> {
    match raw.get("stream") {
        None => Ok(false),
        Some(value) => value
            .as_bool()
            .ok_or_else(|| bad_request("stream must be a boolean")),
    }
}

fn account_id(raw: &Value) -> Result<Option<String>, ApiError> {
    raw.get("account_id")
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| bad_request("account_id must be text"))
        })
        .transpose()
}

fn thinking(
    value: Option<&Value>,
) -> Result<Option<kanto_contracts::providers::ThinkingVariant>, ApiError> {
    value
        .map(|value| {
            value
                .as_str()
                .and_then(kanto_contracts::providers::ThinkingVariant::from_wire)
                .ok_or_else(|| bad_request("unsupported reasoning effort"))
        })
        .transpose()
}

/// Only one choice exists in the shared reply, so asking for more is refused.
fn reject_multiple_choices(raw: &Value) -> Result<(), ApiError> {
    if raw.get("n").is_some_and(|value| value.as_u64() != Some(1)) {
        return Err(bad_request(
            "n must be the integer 1; only one choice is supported",
        ));
    }
    Ok(())
}

fn array_field<'a>(value: &'a Value, key: &str) -> Result<Option<&'a [Value]>, ApiError> {
    value
        .get(key)
        .map(|value| {
            value
                .as_array()
                .map(Vec::as_slice)
                .ok_or_else(|| bad_request(&format!("{key} must be a list")))
        })
        .transpose()
}

fn required_array<'a>(value: &'a Value, key: &str) -> Result<&'a [Value], ApiError> {
    match array_field(value, key)? {
        None => Err(bad_request(&format!("{key} is required"))),
        Some([]) => Err(bad_request(&format!("{key} must not be empty"))),
        Some(items) => Ok(items),
    }
}

fn object_field<'a>(value: &'a Value, key: &str) -> Result<Option<&'a Value>, ApiError> {
    match value.get(key) {
        None => Ok(None),
        Some(value) if value.is_object() => Ok(Some(value)),
        Some(_) => Err(bad_request(&format!("{key} must be an object"))),
    }
}

fn string_field(value: &Value, key: &str) -> Result<String, ApiError> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| bad_request("a required field is missing or not text"))
}

fn message_with(
    role: ChatRole,
    (content, content_parts): (String, Vec<ChatContentPart>),
) -> ChatMessage {
    ChatMessage {
        content_parts,
        ..ChatMessage::text(role, content)
    }
}

/// Splits protocol content into the message's text and parts, in their original
/// order. Text-only content is one string; content with images keeps every part
/// in place, because a message's text cannot move behind the images it labels.
fn content_of(value: Option<&Value>) -> Result<(String, Vec<ChatContentPart>), ApiError> {
    let items: Vec<&Value> = match value {
        None | Some(Value::Null) => return Ok((String::new(), Vec::new())),
        Some(Value::String(text)) => return Ok((text.clone(), Vec::new())),
        Some(Value::Array(parts)) => parts.iter().collect(),
        Some(_) => {
            return Err(bad_request(
                "message content must be text or a list of parts",
            ))
        }
    };
    let mut parts = Vec::new();
    for part in items {
        parts.push(match part.get("type").and_then(Value::as_str) {
            Some("text" | "input_text" | "output_text") => ChatContentPart::Text {
                text: string_field(part, "text")?,
            },
            Some("image_url" | "input_image") => openai_image(part)?,
            Some("image") => anthropic_image(part)?,
            _ => return Err(bad_request("unsupported message content part")),
        });
    }
    Ok(shape_content(parts))
}

/// Text-only parts join into the message content; anything with an image keeps
/// its parts in order and leaves the content empty.
fn shape_content(parts: Vec<ChatContentPart>) -> (String, Vec<ChatContentPart>) {
    if parts
        .iter()
        .all(|part| matches!(part, ChatContentPart::Text { .. }))
    {
        let text: Vec<String> = parts
            .into_iter()
            .filter_map(|part| match part {
                ChatContentPart::Text { text } => Some(text),
                _ => None,
            })
            .collect();
        (text.join("\n"), Vec::new())
    } else {
        (String::new(), parts)
    }
}

/// For messages that carry no images, such as system and developer instructions.
fn text_only(value: Option<&Value>) -> Result<String, ApiError> {
    let (text, parts) = content_of(value)?;
    if parts.is_empty() {
        Ok(text)
    } else {
        Err(bad_request("instructions accept text only"))
    }
}

fn image_url(part: &Value) -> Result<String, ApiError> {
    part.get("image_url")
        .and_then(|value| value.as_str().or_else(|| value.get("url")?.as_str()))
        .map(str::to_owned)
        .ok_or_else(|| bad_request("image part needs a url"))
}

fn openai_image(part: &Value) -> Result<ChatContentPart, ApiError> {
    use base64::Engine;
    let url = image_url(part)?;
    if !url.starts_with("data:") {
        return Ok(ChatContentPart::ImageUrl { url });
    }
    let (header, data) = url
        .split_once(',')
        .ok_or_else(|| bad_request("invalid image data URL"))?;
    let media_type = header
        .strip_prefix("data:")
        .and_then(|h| h.strip_suffix(";base64"))
        .filter(|m| matches!(*m, "image/png" | "image/jpeg" | "image/gif" | "image/webp"))
        .ok_or_else(|| bad_request("image data URL must use a supported base64 image type"))?;
    if data.is_empty() || data.len() > 28 * 1024 * 1024 {
        return Err(bad_request("embedded image exceeds bounds"));
    }
    base64::engine::general_purpose::STANDARD
        .decode(data)
        .map_err(|_| bad_request("embedded image is not valid base64"))?;
    Ok(ChatContentPart::Image {
        media_type: media_type.into(),
        data: data.into(),
    })
}

fn anthropic_image(part: &Value) -> Result<ChatContentPart, ApiError> {
    let source = part
        .get("source")
        .ok_or_else(|| bad_request("image source is required"))?;
    match source.get("type").and_then(Value::as_str) {
        Some("base64") => Ok(ChatContentPart::Image {
            media_type: image_media_type(source, "media_type")?,
            data: string_field(source, "data")?,
        }),
        Some("url") => Ok(ChatContentPart::ImageUrl {
            url: string_field(source, "url")?,
        }),
        _ => Err(bad_request("unsupported image source")),
    }
}

fn image_media_type(value: &Value, key: &str) -> Result<String, ApiError> {
    let media_type = string_field(value, key)?;
    if media_type.starts_with("image/") {
        Ok(media_type)
    } else {
        Err(bad_request("only image parts are supported"))
    }
}

/// The function a tool result answers: the call with the same id, made earlier in
/// this conversation. Provider adapters need that name to answer the call.
fn called_tool_name(messages: &[ChatMessage], call_id: &str) -> Result<String, ApiError> {
    messages
        .iter()
        .flat_map(|message| message.tool_calls.iter())
        .find(|call| call.id == call_id)
        .map(|call| call.name.clone())
        .ok_or_else(|| bad_request("tool result has no matching earlier tool call"))
}

/// Whether the model's wire encoder sends a required or named tool choice as written.
/// OpenAI-shaped encoders send it only when the model says it can enforce it; the
/// Anthropic encoder always sends it.
fn forced_choice_enforceable(protocol: &ModelProtocol, flag: bool) -> bool {
    matches!(protocol, ModelProtocol::AnthropicMessages) || flag
}

/// OpenAI sends call arguments as a JSON string; the shared call holds the parsed value.
fn arguments_value(value: Option<&Value>) -> Result<Value, ApiError> {
    match value {
        None | Some(Value::Null) => Ok(json!({})),
        Some(Value::String(text)) if text.trim().is_empty() => Ok(json!({})),
        Some(Value::String(text)) => {
            serde_json::from_str(text).map_err(|_| bad_request("tool call arguments must be JSON"))
        }
        Some(other) => Ok(other.clone()),
    }
}

fn split_call_id(id: &str) -> (&str, String) {
    match id.split_once('|') {
        Some((call, item)) => (call, item.to_owned()),
        None => (id, format!("fc_{id}")),
    }
}

fn function_definition(
    raw: &Value,
    schema_key: &str,
    nullable: bool,
) -> Result<ToolDefinition, ApiError> {
    let name = string_field(raw, "name")?;
    kanto_runtime::providers::validate_tool_name(&name)
        .map_err(|_| bad_request("tool name is invalid"))?;
    let field = |key| raw.get(key).filter(|value| !nullable || !value.is_null());
    let description = match field("description") {
        Some(value) => value
            .as_str()
            .ok_or_else(|| bad_request("tool description must be text"))?,
        None => "",
    };
    let parameters = match field(schema_key) {
        Some(value) if value.is_object() => value.clone(),
        Some(_) => return Err(bad_request(&format!("{schema_key} must be an object"))),
        None => json!({"type":"object"}),
    };
    Ok(ToolDefinition {
        name,
        description: description.into(),
        parameters,
    })
}

fn offered_tools(
    mut tools: Vec<ToolDefinition>,
    choice: &ToolChoice,
    offer: bool,
) -> Result<Vec<ToolDefinition>, ApiError> {
    match choice {
        ToolChoice::Required if tools.is_empty() => {
            return Err(bad_request(
                "a required tool choice needs at least one tool",
            ));
        }
        ToolChoice::Tool(name) if !tools.iter().any(|tool| &tool.name == name) => {
            return Err(bad_request("the chosen tool must be in tools"));
        }
        _ => {}
    }
    if !offer {
        tools.clear();
    }
    Ok(tools)
}

/// OpenAI-style choice: `none` means the model may not call tools, so none are offered.
fn openai_tool_choice(value: Option<&Value>, nested: bool) -> Result<(ToolChoice, bool), ApiError> {
    Ok(match value {
        None => (ToolChoice::Auto, true),
        Some(Value::String(mode)) => match mode.as_str() {
            "auto" => (ToolChoice::Auto, true),
            "none" => (ToolChoice::Auto, false),
            "required" => (ToolChoice::Required, true),
            _ => return Err(bad_request("unsupported tool_choice")),
        },
        // Chat nests the name under `function`; Responses keeps it at the top level.
        Some(choice) if choice.get("type").and_then(Value::as_str) == Some("function") => {
            let name = if nested {
                choice.pointer("/function/name")
            } else {
                choice.get("name")
            }
            .and_then(Value::as_str)
            .ok_or_else(|| bad_request("tool_choice needs a function name"))?;
            (ToolChoice::Tool(name.into()), true)
        }
        Some(_) => return Err(bad_request("unsupported tool_choice")),
    })
}

/// Tool-call arguments as the text that OpenAI and Responses clients expect.
fn arguments_text(arguments: &Value) -> String {
    match arguments {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

fn sse_data(out: &mut String, event: Option<&str>, data: &Value) {
    if let Some(event) = event {
        out.push_str("event: ");
        out.push_str(event);
        out.push('\n');
    }
    out.push_str("data: ");
    out.push_str(&data.to_string());
    out.push_str("\n\n");
}

async fn dispatch_compat(
    resources: &crate::resources::RuntimeResources,
    caller: &kanto_runtime::identity::caller::AuthenticatedCaller,
    bounds: IntentBounds,
    provider_id: &str,
    model_id: &str,
    request: ChatRequest,
) -> Result<ChatResponse, ApiError> {
    caller
        .verify()
        .await
        .map_err(|_| bad_request("provider caller is no longer authenticated"))?;
    let principal = caller.principal().user_id();
    let adapter = kanto_runtime::providers::adapters::account_adapter(
        &resources.store.database,
        provider_id,
        request.account_id.as_deref(),
    )
    .await
    .map_err(|_| bad_request("provider is not registered"))?;
    let mut request = request;
    let accounts = kanto_runtime::providers::accounts::scoped::owned_accounts(
        &resources.store.database,
        principal,
        provider_id,
    )
    .await
    .map_err(|_| internal("could not read provider accounts"))?;
    let eligible = accounts
        .into_iter()
        .filter(|a| a.enabled && (a.credential_present || !adapter.requires_credential()))
        .collect::<Vec<_>>();
    let account = match request.account_id.as_deref() {
        Some(id) => eligible
            .iter()
            .find(|a| a.id == id)
            .ok_or_else(|| bad_request("the pinned provider account is not available"))?,
        None if eligible.len() == 1 => &eligible[0],
        None => {
            return Err(bad_request(
                "select an explicit account_id; exactly one ready default account is required otherwise",
            ));
        }
    };
    request.account_id = Some(account.id.clone());
    // The chosen account's own observation decides whether this model can enforce a
    // required or named tool choice; another account's flag for the same model does not.
    if matches!(
        request.tool_choice,
        ToolChoice::Required | ToolChoice::Tool(_)
    ) && !account_forced_choice(resources, principal, provider_id, &account.id, model_id).await?
    {
        return Err(bad_request(
            "this model cannot enforce a required or named tool choice",
        ));
    }
    crate::provider_client::send_chat(resources, caller, bounds, request)
        .await
        .map_err(|error| {
            if let Some(conflict) =
                error.downcast_ref::<kanto_runtime::providers::protocols::ThinkingWithForcedTools>()
            {
                return bad_request(&conflict.to_string());
            }
            (
                StatusCode::BAD_GATEWAY,
                Json(json!({"error":"provider request failed"})),
            )
        })
}

/// Whether this account's observation of the model can enforce a required or named
/// tool choice.
async fn account_forced_choice(
    resources: &crate::resources::RuntimeResources,
    principal: &str,
    provider_id: &str,
    account_id: &str,
    model_id: &str,
) -> Result<bool, ApiError> {
    let (_, observation) = kanto_runtime::providers::accounts::scoped::account_observation(
        &resources.store.database,
        principal,
        provider_id,
        account_id,
    )
    .await
    .map_err(|_| internal("could not read the account's models"))?;
    Ok(observation.models.iter().any(|model| {
        model.id == model_id
            && forced_choice_enforceable(&model.protocol, model.supports_forced_tool_choice)
    }))
}

/// Stable user intent only. An uncertain response retains these SAME headers;
/// a fresh ID is a new explicit operation, never an automatic compatibility retry.
fn provider_intent_headers(headers: &HeaderMap) -> Result<IntentBounds, ApiError> {
    let operation = headers
        .get("x-kanto-operation-id")
        .and_then(|value| value.to_str().ok())
        .ok_or_else(|| bad_request("x-kanto-operation-id is required"))?;
    let elapsed = headers
        .get("x-kanto-elapsed-seconds")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u32>().ok())
        .ok_or_else(|| bad_request("x-kanto-elapsed-seconds must be an integer"))?;
    IntentBounds::new(operation, elapsed).map_err(|error| bad_request(&error.to_string()))
}

async fn owned_models(
    store: &kanto_runtime::storage::installed::DurableStore,
    principal: &str,
) -> Result<Vec<(String, Model)>, ApiError> {
    kanto_runtime::providers::accounts::scoped::conversation_models(
        &store.database,
        principal,
        None,
        None,
        None,
    )
    .await
    .map_err(|_| internal("Provider catalog is unavailable"))
}

async fn resolve_compat_model(
    store: &kanto_runtime::storage::installed::DurableStore,
    principal: &str,
    value: &str,
    account: Option<&str>,
) -> Result<(String, String), ApiError> {
    let qualified = value.split_once('/').filter(|(provider, _)| {
        kanto_contracts::providers::inventory::find_provider(provider).is_some()
    });
    let models = kanto_runtime::providers::accounts::scoped::conversation_models(
        &store.database,
        principal,
        account,
        Some(value),
        qualified,
    )
    .await
    .map_err(|_| internal("Provider catalog is unavailable"))?;
    match models.as_slice() {
        [(provider, model)] => Ok((provider.clone(), model.id.clone())),
        _ => Err(bad_request(
            "model is unavailable or ambiguous; refresh an owned account and use provider/model",
        )),
    }
}

fn json_response(value: Value) -> Result<Response, ApiError> {
    Response::builder()
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(value.to_string()))
        .map_err(|_| internal("could not build response"))
}

fn sse_response(value: String) -> Result<Response, ApiError> {
    Response::builder()
        .header(header::CONTENT_TYPE, "text/event-stream")
        .header(header::CACHE_CONTROL, "no-cache")
        .body(Body::from(value))
        .map_err(|_| internal("could not build stream"))
}

fn writes_text(result: &ChatResponse) -> bool {
    !result.text.is_empty() || result.tool_calls.is_empty()
}
