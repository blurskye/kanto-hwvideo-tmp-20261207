//! Request lowering, reasoning settings and tool-name validation.
//! Native continuation windows are validated before lowering them for replay.

use super::replay;
use crate::providers::wire::{
    ChatContentPart, ChatMessage, ChatRequest, ChatRole, ToolChoice, ToolDefinition,
};
use kanto_contracts::providers::catalog::{ModelProtocol, ReasoningWireFormat};
use kanto_contracts::providers::metadata::Model;
use kanto_contracts::providers::ThinkingVariant;
use serde_json::{json, Value};

/// `method` is the account's connection method, which decides what model controls
/// the request may carry.
pub fn body_for_model(
    model: &Model,
    request: &ChatRequest,
    method: &str,
    stream: bool,
) -> anyhow::Result<Value> {
    validate_request_tool_names(request)?;
    match &request.tool_choice {
        ToolChoice::Required if request.tools.is_empty() => {
            anyhow::bail!("Required tool choice needs at least one offered tool.")
        }
        ToolChoice::Tool(name) if !request.tools.iter().any(|tool| &tool.name == name) => {
            anyhow::bail!("Named tool choice must select an offered tool.")
        }
        _ => {}
    }
    anyhow::ensure!(
        model.supports_forced_tool_choice
            || !matches!(
                request.tool_choice,
                ToolChoice::Required | ToolChoice::Tool(_)
            )
            || !matches!(
                model.protocol,
                ModelProtocol::OpenAiCompatible
                    | ModelProtocol::AlibabaChatCompletions
                    | ModelProtocol::OpenAiResponses
            ),
        "Selected model does not support required or named tool choice."
    );
    for message in &request.messages {
        if replay::items(message, request, model).is_none()
            && message
                .native
                .as_ref()
                .is_some_and(|native| native.checkpoint.is_some())
        {
            return Err(IncompatibleWindow.into());
        }
        if let Some(items) = replay::items(message, request, model) {
            replay::validate(model.protocol, items)?;
        }
    }
    let mut body = match model.protocol {
        ModelProtocol::ClaudeAgentSdk => {
            anyhow::bail!("SDK sessions cannot be encoded as HTTP inference.")
        }
        ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
            let mut body = json!({
                "model": model.id,
                "messages": openai_messages(model, request),
                "stream": stream,
            });

            if stream
                && model.protocol == ModelProtocol::OpenAiCompatible
                && model
                    .metadata
                    .pointer("/capabilities/supports/stream_usage")
                    .and_then(Value::as_bool)
                    != Some(false)
            {
                body["stream_options"] = json!({ "include_usage": true });
            }
            if !request.tools.is_empty() {
                body["tools"] = Value::Array(request.tools.iter().map(openai_tool).collect());
                body["tool_choice"] = openai_tool_choice(model, &request.tool_choice);
            }

            body
        }
        ModelProtocol::OpenAiResponses => {
            let instructions = request
                .messages
                .iter()
                .filter(|message| message.role == ChatRole::System)
                .map(|message| message.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n");
            let input = request
                .messages
                .iter()
                .filter(|message| message.role != ChatRole::System)
                .flat_map(|message| {
                    replay::items(message, request, model)
                        .cloned()
                        .unwrap_or_else(|| openai_response_items(message))
                })
                .collect::<Vec<_>>();
            let mut body = json!({
                "model": model.id,
                "input": input,
                "stream": stream,
            });
            if !instructions.is_empty() {
                body["instructions"] = Value::String(instructions);
            }
            if !request.tools.is_empty() {
                body["tools"] = Value::Array(request.tools.iter().map(responses_tool).collect());
                body["tool_choice"] = responses_tool_choice(model, &request.tool_choice);
            }
            body
        }
        ModelProtocol::AnthropicMessages => {
            // Messages requires a finite cap even when discovery has no maximum.
            let max_tokens = model
                .capabilities
                .max_output_tokens
                .value()
                .copied()
                .unwrap_or(32_000);
            let system = request
                .messages
                .iter()
                .filter(|message| message.role == ChatRole::System)
                .map(|message| message.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n");
            let messages = request
                .messages
                .iter()
                .filter(|message| message.role != ChatRole::System)
                .map(|message| {
                    replay::items(message, request, model).map_or_else(
                        || anthropic_message(message),
                        |items| json!({"role":"assistant", "content":items}),
                    )
                })
                .collect::<Vec<_>>();

            let mut body = if system.is_empty() {
                json!({
                    "model": model.id,
                    "messages": messages,
                    "stream": stream,
                })
            } else {
                json!({
                    "model": model.id,
                    "system": system,
                    "messages": messages,
                    "stream": stream,
                })
            };

            body["max_tokens"] = max_tokens.into();
            if !request.tools.is_empty() {
                body["tools"] = Value::Array(request.tools.iter().map(anthropic_tool).collect());
                body["tool_choice"] = anthropic_tool_choice(&request.tool_choice);
            }

            body
        }
        ModelProtocol::RadiusMessages => {
            let system_prompt = request
                .messages
                .iter()
                .filter(|message| message.role == ChatRole::System)
                .map(|message| message.content.as_str())
                .collect::<Vec<_>>()
                .join("\n\n");
            let messages = request
                .messages
                .iter()
                .filter(|message| message.role != ChatRole::System)
                .map(radius_message)
                .collect::<anyhow::Result<Vec<_>>>()?;
            let tools = request
                .tools
                .iter()
                .map(|tool| {
                    json!({
                        "name": tool.name,
                        "description": tool.description,
                        "parameters": tool.parameters,
                    })
                })
                .collect::<Vec<_>>();
            json!({
                "model": model.id,
                "context": {
                    "systemPrompt": system_prompt,
                    "messages": messages,
                    "tools": tools,
                },
                "options": {
                    "toolChoice": match &request.tool_choice {
                        ToolChoice::Auto => Value::String("auto".into()),
                        ToolChoice::Required => Value::String("required".into()),
                        ToolChoice::Tool(name) => Value::String(name.clone()),
                    }
                }
            })
        }
    };
    apply_reasoning(model, request, &mut body)?;
    if model.protocol == ModelProtocol::AnthropicMessages
        && matches!(
            request.tool_choice,
            ToolChoice::Required | ToolChoice::Tool(_)
        )
        && matches!(
            body.pointer("/thinking/type").and_then(Value::as_str),
            Some("enabled" | "adaptive")
        )
    {
        return Err(ThinkingWithForcedTools.into());
    }
    crate::providers::response_budget::fit_output_limit(
        &request.provider_id,
        method,
        model,
        request.operation_output_budget,
        &mut body,
    )?;
    Ok(body)
}

/// The selected Anthropic settings cannot be sent in the same request.
#[derive(Debug)]
pub struct ThinkingWithForcedTools;

impl std::fmt::Display for ThinkingWithForcedTools {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Forced tool choice cannot be combined with Anthropic thinking.")
    }
}

impl std::error::Error for ThinkingWithForcedTools {}

pub fn reasoning_effort(
    model: &Model,
    request: &ChatRequest,
) -> anyhow::Result<Option<(ReasoningWireFormat, &'static str)>> {
    let Some(variant) = request
        .thinking_variant
        .filter(|variant| *variant != ThinkingVariant::Default)
    else {
        return Ok(None);
    };
    if variant == ThinkingVariant::None
        && model
            .thinking_variants
            .iter()
            .all(|v| *v == ThinkingVariant::Default)
    {
        return Ok(None);
    }
    let reasoning = model
        .capabilities
        .reasoning
        .value()
        .filter(|reasoning| reasoning.supported)
        .ok_or_else(|| anyhow::anyhow!("model does not advertise configurable reasoning"))?;
    if !reasoning.variants.contains(&variant) {
        anyhow::bail!(
            "model does not advertise the '{}' reasoning variant",
            variant.label()
        );
    }
    let effort = match variant {
        ThinkingVariant::Default => unreachable!(),
        ThinkingVariant::None => "none",
        ThinkingVariant::Minimal => "minimal",
        ThinkingVariant::Low => "low",
        ThinkingVariant::Medium => "medium",
        ThinkingVariant::High => "high",
        ThinkingVariant::XHigh => "xhigh",
        ThinkingVariant::Max => "max",
    };
    let wire_format = reasoning
        .wire_format
        .value()
        .copied()
        .ok_or_else(|| anyhow::anyhow!("model reasoning transport is unavailable"))?;
    Ok(Some((wire_format, effort)))
}

fn apply_reasoning(model: &Model, request: &ChatRequest, body: &mut Value) -> anyhow::Result<()> {
    let Some((wire_format, effort)) = reasoning_effort(model, request)? else {
        return Ok(());
    };
    match wire_format {
        ReasoningWireFormat::OpenAiCompatibleEffort => {
            body["reasoning_effort"] = Value::String(effort.to_owned())
        }
        ReasoningWireFormat::OpenRouterEffort | ReasoningWireFormat::OpenAiResponsesEffort => {
            body["reasoning"] = json!({ "effort": effort })
        }
        ReasoningWireFormat::AnthropicManualEffort => {
            if effort == "none" {
                body["thinking"] = json!({"type":"disabled"});
            } else {
                body["thinking"] = json!({"type":"enabled","budget_tokens":16_000});
                body["output_config"] = json!({"effort":effort});
            }
        }
        ReasoningWireFormat::AnthropicAdaptiveEffort if effort == "none" => {
            body["thinking"] = json!({"type":"disabled"});
        }
        ReasoningWireFormat::AnthropicAdaptiveEffort => {
            body["thinking"] = json!({ "type": "adaptive" });
            body["output_config"] = json!({ "effort": effort });
        }
        ReasoningWireFormat::GeminiThinkingLevel | ReasoningWireFormat::GeminiThinkingBudget => {
            anyhow::bail!("Gemini reasoning must be lowered by its native adapter")
        }
        ReasoningWireFormat::ClaudeCodeEffort => {
            anyhow::bail!("Claude Code takes its effort on the command line")
        }
    }
    Ok(())
}

pub fn validate_tool_name(name: &str) -> anyhow::Result<()> {
    if name.is_empty()
        || name.len() > 64
        || !name
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    {
        anyhow::bail!(
            "tool name `{name}` must start with an ASCII letter or underscore and contain at most 64 letters, digits, underscores, or hyphens"
        )
    }
    Ok(())
}

fn validate_request_tool_names(request: &ChatRequest) -> anyhow::Result<()> {
    for tool in &request.tools {
        validate_tool_name(&tool.name)?;
    }
    if let ToolChoice::Tool(name) = &request.tool_choice {
        validate_tool_name(name)?;
    }
    for message in &request.messages {
        for call in &message.tool_calls {
            validate_tool_name(&call.name)?;
        }
        if let Some(name) = message.tool_name.as_deref() {
            validate_tool_name(name)?;
        }
    }
    Ok(())
}

// Pi Messages uses camel-case tool blocks and identified tool-result messages.
fn radius_message(message: &ChatMessage) -> anyhow::Result<Value> {
    let mut content = Vec::new();
    if !message.content.is_empty() {
        content.push(json!({"type":"text", "text":message.content}));
    }
    for part in &message.content_parts {
        content.push(match part {
            ChatContentPart::Text { text } => json!({"type":"text", "text":text}),
            ChatContentPart::Image { media_type, data } => {
                json!({"type":"image", "mimeType":media_type, "data":data})
            }
            ChatContentPart::ImageUrl { .. } | ChatContentPart::VoiceInput { .. } => {
                anyhow::bail!("Radius requires inline image data and does not support audio input.")
            }
        });
    }
    content.extend(message.tool_calls.iter().map(|call| {
        json!({"type":"toolCall", "id":call.id, "name":call.name, "arguments":call.arguments})
    }));
    let mut value = json!({
        "role": match message.role {
            ChatRole::Tool => "toolResult",
            ChatRole::Assistant => "assistant",
            ChatRole::System | ChatRole::SystemUpdate | ChatRole::User => "user",
        },
        "content": content,
        "timestamp": 0,
    });
    if message.role == ChatRole::Tool {
        value["toolCallId"] = json!(message
            .tool_call_id
            .as_deref()
            .filter(|id| !id.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Radius tool result is missing its call ID."))?);
        value["toolName"] = json!(message
            .tool_name
            .as_deref()
            .filter(|name| !name.is_empty())
            .ok_or_else(|| anyhow::anyhow!("Radius tool result is missing its tool name."))?);
        value["isError"] = json!(false);
    }
    Ok(value)
}

// OpenAI chat completions.

fn openai_messages(model: &Model, request: &ChatRequest) -> Vec<Value> {
    let mut messages = Vec::new();
    let mut images = Vec::new();
    let image_input = model
        .capabilities
        .input_modalities
        .value()
        .is_none_or(|modalities| modalities.iter().any(|modality| modality == "image"));
    let developer = model
        .metadata
        .pointer("/capabilities/instruction_role")
        .and_then(Value::as_str)
        == Some("developer");
    for message in &request.messages {
        let mut value = openai_message(message);
        if let Some(items) = replay::items(message, request, model) {
            for item in items {
                match item["type"].as_str() {
                    Some("reasoning_details") => {
                        value["reasoning_details"] = item["details"].clone()
                    }
                    Some(field @ ("reasoning_content" | "reasoning" | "reasoning_text")) => {
                        // OpenCode Go emits `reasoning` but requires the content
                        // spelling when continuing its own assistant messages.
                        let field = if request.provider_id == "opencode-go" && field == "reasoning"
                        {
                            "reasoning_content"
                        } else {
                            field
                        };
                        value[field] = item["text"].clone();
                    }
                    _ => {}
                }
            }
        }
        // Keep call-only assistants, but omit aborted empty answers before they
        // can split a contiguous group of tool results.
        if message.role == ChatRole::Assistant
            && message.tool_calls.is_empty()
            && value["content"].as_str().is_some_and(str::is_empty)
            && [
                "reasoning_content",
                "reasoning",
                "reasoning_text",
                "reasoning_details",
            ]
            .iter()
            .all(|field| value.get(*field).is_none())
        {
            continue;
        }
        if message.role != ChatRole::Tool && !images.is_empty() {
            messages.push(json!({"role":"user", "content":std::mem::take(&mut images)}));
        }
        if message.role == ChatRole::Tool && image_input {
            if let Value::Array(parts) = openai_chat_content(message) {
                images.extend(parts.into_iter().filter(|part| part["type"] == "image_url"));
            }
        }
        if developer && matches!(message.role, ChatRole::System | ChatRole::SystemUpdate) {
            value["role"] = json!("developer");
        }
        messages.push(value);
    }
    if !images.is_empty() {
        messages.push(json!({"role":"user", "content":images}));
    }
    messages
}

pub(super) fn openai_message(message: &ChatMessage) -> Value {
    if message.role == ChatRole::Tool {
        return json!({
            "role": "tool",
            "tool_call_id": message.tool_call_id,
            "content": match openai_chat_content(message) {
                Value::Array(parts) => Value::String(parts.iter().filter_map(|part| part.get("text").and_then(Value::as_str)).collect::<Vec<_>>().join("\n")),
                content => content,
            },
        });
    }
    let mut value = json!({
        "role": message.role.as_str(),
        "content": openai_chat_content(message),
    });
    if !message.tool_calls.is_empty() {
        value["tool_calls"] = Value::Array(
            message
                .tool_calls
                .iter()
                .map(|call| {
                    json!({
                        "id": call.id,
                        "type": "function",
                        "function": {
                            "name": call.name.clone(),
                            "arguments": serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".to_owned()),
                        }
                    })
                })
                .collect(),
        );
    }
    value
}

fn openai_chat_content(message: &ChatMessage) -> Value {
    if message
        .content_parts
        .iter()
        .all(|part| matches!(part, ChatContentPart::Text { text } if text.is_empty()))
    {
        return Value::String(message.content.clone());
    }
    let mut parts = Vec::new();
    if !message.content.is_empty() {
        parts.push(json!({"type":"text", "text":message.content}));
    }
    parts.extend(message.content_parts.iter().filter(|part| !matches!(part, ChatContentPart::Text { text } if text.is_empty())).map(|part| match part {
        ChatContentPart::VoiceInput { duration_ms, .. } => json!({"type":"text", "text":format!("Voice message ({} ms); audio was not sent to this provider.",duration_ms)}),
        ChatContentPart::Text { text } => json!({"type":"text", "text":text}),
        ChatContentPart::Image { media_type, data } => json!({
            "type":"image_url",
            "image_url":{"url":format!("data:{media_type};base64,{data}")}
        }),
        ChatContentPart::ImageUrl { url } => {
            json!({"type":"image_url", "image_url":{"url":url}})
        }
    }));
    Value::Array(parts)
}

fn openai_tool(tool: &ToolDefinition) -> Value {
    json!({
        "type": "function",
        "function": {
            "name": tool.name.clone(),
            "description": tool.description,
            "parameters": tool.parameters,
        },
    })
}

fn openai_tool_choice(model: &Model, choice: &ToolChoice) -> Value {
    if !model.supports_forced_tool_choice {
        return Value::String("auto".to_owned());
    }

    match choice {
        ToolChoice::Auto => Value::String("auto".to_owned()),
        ToolChoice::Required => Value::String("required".to_owned()),
        ToolChoice::Tool(name) => json!({
            "type": "function",
            "function": { "name": name.clone() },
        }),
    }
}

// OpenAI Responses.

pub(super) fn openai_response_items(message: &ChatMessage) -> Vec<Value> {
    if message.role == ChatRole::SystemUpdate {
        return vec![json!({"role":"developer", "content":message.content})];
    }
    if message.role == ChatRole::Tool {
        let call_id = message
            .tool_call_id
            .as_deref()
            .map(|id| id.split_once('|').map(|parts| parts.0).unwrap_or(id));
        return vec![json!({
            "type": "function_call_output",
            "call_id": call_id,
            "output": if message.content_parts.is_empty() {
                Value::String(message.content.clone())
            } else {
                Value::Array(responses_content(message))
            },
        })];
    }

    let mut items = Vec::new();
    if !message.content.is_empty() || !message.content_parts.is_empty() {
        items.push(json!({
            "role": message.role.as_str(),
            "content": responses_content(message),
        }));
    }
    items.extend(message.tool_calls.iter().map(|call| {
        let (call_id, item_id) = call
            .id
            .split_once('|')
            .map(|(call_id, item_id)| (call_id, Some(item_id)))
            .unwrap_or((call.id.as_str(), None));
        let mut item = json!({
            "type": "function_call",
            "call_id": call_id,
            "name": call.name.clone(),
            "arguments": serde_json::to_string(&call.arguments).unwrap_or_else(|_| "{}".to_owned()),
        });
        if let Some(item_id) = item_id {
            item["id"] = Value::String(item_id.to_owned());
        }
        item
    }));
    items
}

fn responses_content(message: &ChatMessage) -> Vec<Value> {
    let text_type = if message.role == ChatRole::Assistant {
        "output_text"
    } else {
        "input_text"
    };
    let mut parts = Vec::new();
    if !message.content.is_empty() {
        parts.push(json!({"type":text_type, "text":message.content}));
    }
    parts.extend(message.content_parts.iter().map(|part| match part {
        ChatContentPart::VoiceInput { duration_ms, .. } => json!({"type":text_type,"text":format!("Voice message ({} ms); audio was not sent to this provider.",duration_ms)}),
        ChatContentPart::Text { text } => json!({"type":text_type, "text":text}),
        ChatContentPart::Image { media_type, data } => json!({
            "type":"input_image",
            "image_url":format!("data:{media_type};base64,{data}")
        }),
        ChatContentPart::ImageUrl { url } => json!({"type":"input_image", "image_url":url}),
    }));
    parts
}

fn responses_tool(tool: &ToolDefinition) -> Value {
    // These schemas deliberately contain optional/operation-specific fields.
    // Responses otherwise normalizes them to required fields, making a valid
    // operation impossible for tagged parsers that reject unrelated arguments.
    json!({
        "type": "function",
        "name": tool.name.clone(),
        "description": tool.description,
        "parameters": tool.parameters,
        "strict": false,
    })
}

fn responses_tool_choice(model: &Model, choice: &ToolChoice) -> Value {
    if !model.supports_forced_tool_choice {
        return Value::String("auto".to_owned());
    }
    match choice {
        ToolChoice::Auto => Value::String("auto".to_owned()),
        ToolChoice::Required => Value::String("required".to_owned()),
        ToolChoice::Tool(name) => {
            json!({ "type": "function", "name": name.clone() })
        }
    }
}

// Anthropic messages.

pub(super) fn anthropic_message(message: &ChatMessage) -> Value {
    if message.role == ChatRole::Tool {
        let mut result = json!({
            "type": "tool_result",
            "tool_use_id": message.tool_call_id.as_deref().map(anthropic_call_id),
            "content": if message.content_parts.is_empty() {
                Value::String(message.content.clone())
            } else {
                Value::Array(anthropic_content(message))
            },
        });
        if let Some(is_error) = message.tool_result_is_error {
            result["is_error"] = Value::Bool(is_error);
        }
        return json!({"role": "user", "content": [result]});
    }

    let role = match message.role {
        ChatRole::Assistant => "assistant",
        ChatRole::System | ChatRole::SystemUpdate | ChatRole::User => "user",
        ChatRole::Tool => unreachable!(),
    };
    let mut content = anthropic_content(message);
    content.extend(message.tool_calls.iter().map(|call| {
        json!({
            "type": "tool_use",
            "id": anthropic_call_id(&call.id),
            "name": call.name.clone(),
            "input": call.arguments,
        })
    }));

    json!({
        "role": role,
        "content": content,
    })
}

fn anthropic_call_id(id: &str) -> &str {
    // Responses keeps its item identity after the portable call identity.
    id.split_once('|').map_or(id, |(call, _)| call)
}

fn anthropic_content(message: &ChatMessage) -> Vec<Value> {
    let mut parts = Vec::new();
    if !message.content.is_empty() {
        parts.push(json!({"type":"text", "text":message.content}));
    }
    parts.extend(message.content_parts.iter().map(|part| match part {
        ChatContentPart::VoiceInput { duration_ms, .. } => json!({"type":"text", "text":format!("Voice message ({} ms); audio was not sent to this provider.",duration_ms)}),
        ChatContentPart::Text { text } => json!({"type":"text", "text":text}),
        ChatContentPart::Image { media_type, data } => json!({
            "type":"image",
            "source":{"type":"base64", "media_type":media_type, "data":data}
        }),
        ChatContentPart::ImageUrl { url } => {
            json!({"type":"image", "source":{"type":"url", "url":url}})
        }
    }));
    parts
}

pub(super) fn anthropic_tool(tool: &ToolDefinition) -> Value {
    json!({
        "name": tool.name.clone(),
        "description": tool.description,
        "input_schema": tool.parameters,
    })
}

fn anthropic_tool_choice(choice: &ToolChoice) -> Value {
    match choice {
        ToolChoice::Auto => json!({ "type": "auto" }),
        ToolChoice::Required => json!({ "type": "any" }),
        ToolChoice::Tool(name) => {
            json!({ "type": "tool", "name": name.clone() })
        }
    }
}

/// A native continuation that cannot be replayed on this runtime.
#[derive(Debug)]
pub struct IncompatibleWindow;
impl std::fmt::Display for IncompatibleWindow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Native continuation is incompatible with this runtime. Disable Prefer native compaction to rebuild saved history.")
    }
}
impl std::error::Error for IncompatibleWindow {}

/// A Responses compaction window carries at least one checkpoint item.
pub fn is_window(items: &[Value]) -> bool {
    items.iter().any(|item| item["type"] == "compaction")
}

/// Bound and validate a Responses compaction window before it is replayed.
pub fn validate(items: &[Value]) -> anyhow::Result<()> {
    anyhow::ensure!(
        !items.is_empty()
            && items.len() <= 1024
            && serde_json::to_vec(items)?.len() <= 4 * 1024 * 1024,
        "Native compaction window exceeds its limit."
    );
    anyhow::ensure!(
        is_window(items),
        "Native compaction returned no checkpoint; original history was retained."
    );
    for item in items {
        let valid = match item["type"].as_str() {
            Some("compaction") => item["encrypted_content"]
                .as_str()
                .is_some_and(|s| !s.is_empty()),
            Some("reasoning") => item["summary"].is_array(),
            Some("message") => {
                matches!(item["role"].as_str(), Some("user" | "assistant"))
                    && item["content"].as_array().is_some_and(|parts| {
                        !parts.is_empty()
                            && parts.iter().all(|part| match part["type"].as_str() {
                                Some("input_text" | "output_text") => part["text"].is_string(),
                                Some("input_image") => {
                                    part["image_url"].is_string() || part["file_id"].is_string()
                                }
                                Some("input_file") => {
                                    part["file_url"].is_string()
                                        || part["file_data"].is_string()
                                        || part["file_id"].is_string()
                                }
                                _ => false,
                            })
                    })
            }
            Some("function_call") => ["call_id", "name", "arguments"]
                .iter()
                .all(|key| item.get(*key).is_some_and(Value::is_string)),
            _ => false,
        };
        anyhow::ensure!(valid, "Native compaction returned an unsupported item.");
    }
    Ok(())
}
