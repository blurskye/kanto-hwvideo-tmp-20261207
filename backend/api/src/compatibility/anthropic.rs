use super::*;

pub(super) async fn compat_messages(
    Extension(principal): Extension<kanto_runtime::identity::Principal>,
    State(state): State<kanto_runtime::storage::installed::DurableStore>,
    Extension(resources): Extension<crate::resources::RuntimeResources>,
    Extension(caller): Extension<kanto_runtime::identity::caller::AuthenticatedCaller>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Result<Response, ApiError> {
    let model = required_model(&raw)?;
    let stream = wants_stream(&raw)?;
    let lowered = lower_anthropic(&raw)?;
    let bounds = provider_intent_headers(&headers)?;
    let (provider_id, model_id) = resolve_compat_model(
        &state,
        principal.user_id(),
        &model,
        lowered.account_id.as_deref(),
    )
    .await?;
    let request = chat_request(&provider_id, &model_id, lowered);
    let result = dispatch_compat(
        &resources,
        &caller,
        bounds,
        &provider_id,
        &model_id,
        request,
    )
    .await?;
    if stream {
        return sse_response(anthropic_stream(&model, &result));
    }
    json_response(anthropic_body(&model, &result))
}

pub(super) fn anthropic_tool_choice(value: Option<&Value>) -> Result<(ToolChoice, bool), ApiError> {
    let Some(choice) = value else {
        return Ok((ToolChoice::Auto, true));
    };
    match choice.get("type").and_then(Value::as_str) {
        Some("auto") => Ok((ToolChoice::Auto, true)),
        Some("any") => Ok((ToolChoice::Required, true)),
        Some("none") => Ok((ToolChoice::Auto, false)),
        Some("tool") => Ok((ToolChoice::Tool(string_field(choice, "name")?), true)),
        _ => Err(bad_request("unsupported tool_choice")),
    }
}

pub(super) fn lower_anthropic(raw: &Value) -> Result<Lowered, ApiError> {
    let (tool_choice, offer_tools) = anthropic_tool_choice(raw.get("tool_choice"))?;
    let mut messages = Vec::new();
    if let Some(system) = raw.get("system").filter(|value| !value.is_null()) {
        messages.push(ChatMessage::text(
            ChatRole::System,
            text_only(Some(system))?,
        ));
    }
    messages.extend(lower_anthropic_messages(required_array(raw, "messages")?)?);
    let tools = array_field(raw, "tools")?
        .unwrap_or_default()
        .iter()
        .map(|tool| {
            if tool
                .get("type")
                .is_some_and(|value| value.as_str() != Some("custom"))
            {
                return Err(bad_request("only custom tools are supported"));
            }
            if tool.get("input_schema").is_none() {
                return Err(bad_request("tool input_schema is required"));
            }
            function_definition(tool, "input_schema", false)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let effort = object_field(raw, "output_config")?.and_then(|config| config.get("effort"));
    Ok(Lowered {
        account_id: account_id(raw)?,
        messages,
        tools: offered_tools(tools, &tool_choice, offer_tools)?,
        tool_choice,
        thinking_variant: thinking(effort)?,
    })
}

pub(super) fn lower_anthropic_messages(input: &[Value]) -> Result<Vec<ChatMessage>, ApiError> {
    let mut messages = Vec::new();
    for message in input {
        let role = match message.get("role").and_then(Value::as_str) {
            Some("user") => ChatRole::User,
            Some("assistant") => ChatRole::Assistant,
            _ => return Err(bad_request("unsupported message role")),
        };
        let blocks = match message.get("content") {
            Some(Value::String(text)) => vec![json!({"type":"text","text":text})],
            Some(Value::Array(blocks)) => blocks.clone(),
            _ => return Err(bad_request("message content must be text or blocks")),
        };
        // Tool results lead a user turn, each as its own tool message. Text and
        // images form the turn's content; tool_use blocks become the reply's calls.
        let mut results = Vec::new();
        let mut content = Vec::new();
        let mut calls = Vec::new();
        for block in blocks {
            match block.get("type").and_then(Value::as_str) {
                Some("tool_use") => calls.push(ToolCall {
                    id: string_field(&block, "id")?,
                    name: string_field(&block, "name")?,
                    arguments: block.get("input").cloned().unwrap_or_else(|| json!({})),
                }),
                Some("tool_result") => {
                    let tool_result_is_error = match block.get("is_error") {
                        None => None,
                        Some(Value::Bool(value)) => Some(*value),
                        _ => return Err(bad_request("tool_result is_error must be a boolean")),
                    };
                    let id = string_field(&block, "tool_use_id")?;
                    let name = called_tool_name(&messages, &id)?;
                    results.push(ChatMessage {
                        tool_call_id: Some(id),
                        tool_name: Some(name),
                        tool_result_is_error,
                        ..message_with(ChatRole::Tool, content_of(block.get("content"))?)
                    });
                }
                Some("text" | "image") => content.push(block),
                _ => return Err(bad_request("unsupported content block")),
            }
        }
        messages.extend(results);
        let turn = message_with(role, content_of(Some(&Value::Array(content)))?);
        if role == ChatRole::Assistant {
            if !turn.content.is_empty() || !turn.content_parts.is_empty() || !calls.is_empty() {
                messages.push(ChatMessage {
                    tool_calls: calls,
                    ..turn
                });
            }
        } else if !turn.content.is_empty() || !turn.content_parts.is_empty() {
            messages.push(turn);
        }
    }
    Ok(messages)
}

/// Anthropic's stop reason. Tool calls end the turn with `tool_use`.
pub(super) fn anthropic_stop(result: &ChatResponse) -> Option<&str> {
    match super::openai_chat::chat_finish(result) {
        Some("stop") => Some("end_turn"),
        Some("tool_calls") => Some("tool_use"),
        Some("length") => Some("max_tokens"),
        Some("content_filter") => Some("refusal"),
        reason => reason,
    }
}

pub(super) fn anthropic_body(model: &str, result: &ChatResponse) -> Value {
    let mut content = Vec::new();
    if writes_text(result) {
        content.push(json!({"type":"text","text":result.text}));
    }
    if !result.reasoning.is_empty() {
        content.push(json!({"type":"thinking","thinking":result.reasoning}));
    }
    content.extend(result.tool_calls.iter().map(
        |call| json!({"type":"tool_use","id":call.id,"name":call.name,"input":call.arguments}),
    ));
    json!({
        "id": response_id("msg"),
        "type": "message",
        "role": "assistant",
        "model": model,
        "content": content,
        "stop_reason": anthropic_stop(result),
        "usage": result.usage.as_ref().map(|u| json!({"input_tokens":u.input_tokens,"output_tokens":u.output_tokens,"cache_read_input_tokens":u.cache_read_tokens,"cache_creation_input_tokens":u.cache_write_tokens})),
    })
}

pub(super) fn anthropic_stream(model: &str, result: &ChatResponse) -> String {
    let mut out = String::new();
    sse_data(
        &mut out,
        Some("message_start"),
        &json!({"type":"message_start","message":{"id":response_id("msg"),"type":"message","role":"assistant","model":model,"content":[],"stop_reason":null,"stop_sequence":null}}),
    );
    let mut index = 0_usize;
    if writes_text(result) {
        sse_data(
            &mut out,
            Some("content_block_start"),
            &json!({"type":"content_block_start","index":index,"content_block":{"type":"text","text":""}}),
        );
        sse_data(
            &mut out,
            Some("content_block_delta"),
            &json!({"type":"content_block_delta","index":index,"delta":{"type":"text_delta","text":result.text}}),
        );
        sse_data(
            &mut out,
            Some("content_block_stop"),
            &json!({"type":"content_block_stop","index":index}),
        );
        index += 1;
    }
    for call in &result.tool_calls {
        sse_data(
            &mut out,
            Some("content_block_start"),
            &json!({"type":"content_block_start","index":index,"content_block":{"type":"tool_use","id":call.id,"name":call.name,"input":{}}}),
        );
        sse_data(
            &mut out,
            Some("content_block_delta"),
            &json!({"type":"content_block_delta","index":index,"delta":{"type":"input_json_delta","partial_json":arguments_text(&call.arguments)}}),
        );
        sse_data(
            &mut out,
            Some("content_block_stop"),
            &json!({"type":"content_block_stop","index":index}),
        );
        index += 1;
    }
    sse_data(
        &mut out,
        Some("message_delta"),
        &json!({"type":"message_delta","delta":{"stop_reason":anthropic_stop(result),"stop_sequence":null}}),
    );
    sse_data(
        &mut out,
        Some("message_stop"),
        &json!({"type":"message_stop"}),
    );
    out
}
