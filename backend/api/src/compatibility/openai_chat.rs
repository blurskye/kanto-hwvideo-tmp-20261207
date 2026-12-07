use super::*;

pub(super) async fn compat_chat_completions(
    Extension(principal): Extension<kanto_runtime::identity::Principal>,
    State(state): State<kanto_runtime::storage::installed::DurableStore>,
    Extension(resources): Extension<crate::resources::RuntimeResources>,
    Extension(caller): Extension<kanto_runtime::identity::caller::AuthenticatedCaller>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Result<Response, ApiError> {
    let model = required_model(&raw)?;
    let stream = wants_stream(&raw)?;
    let lowered = lower_openai_chat(&raw)?;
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
        return sse_response(chat_completion_stream(&model, &result));
    }
    json_response(chat_completion_body(&model, &result))
}

pub(super) fn lower_openai_chat(raw: &Value) -> Result<Lowered, ApiError> {
    reject_multiple_choices(raw)?;
    let (tool_choice, offer_tools) = openai_tool_choice(raw.get("tool_choice"), true)?;
    let tools = array_field(raw, "tools")?
        .unwrap_or_default()
        .iter()
        .map(|tool| {
            if tool.get("type").and_then(Value::as_str) != Some("function") {
                return Err(bad_request("only function tools are supported"));
            }
            let function = object_field(tool, "function")?
                .ok_or_else(|| bad_request("tool function is required"))?;
            function_definition(function, "parameters", false)
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Lowered {
        account_id: account_id(raw)?,
        messages: lower_openai_messages(required_array(raw, "messages")?)?,
        tools: offered_tools(tools, &tool_choice, offer_tools)?,
        tool_choice,
        thinking_variant: thinking(raw.get("reasoning_effort"))?,
    })
}

pub(super) fn lower_openai_messages(input: &[Value]) -> Result<Vec<ChatMessage>, ApiError> {
    let mut messages = Vec::new();
    for message in input {
        let role = message
            .get("role")
            .and_then(Value::as_str)
            .ok_or_else(|| bad_request("message role is required"))?;
        match role {
            "system" | "developer" => messages.push(ChatMessage::text(
                ChatRole::System,
                text_only(message.get("content"))?,
            )),
            "user" => messages.push(message_with(
                ChatRole::User,
                content_of(message.get("content"))?,
            )),
            "assistant" => {
                let calls = array_field(message, "tool_calls")?
                    .unwrap_or_default()
                    .iter()
                    .map(openai_tool_call)
                    .collect::<Result<Vec<_>, _>>()?;
                messages.push(ChatMessage {
                    tool_calls: calls,
                    ..message_with(ChatRole::Assistant, content_of(message.get("content"))?)
                });
            }
            "tool" => {
                let id = string_field(message, "tool_call_id")?;
                let name = called_tool_name(&messages, &id)?;
                messages.push(ChatMessage {
                    tool_call_id: Some(id),
                    tool_name: Some(name),
                    ..message_with(ChatRole::Tool, content_of(message.get("content"))?)
                });
            }
            _ => return Err(bad_request("unsupported message role")),
        }
    }
    Ok(messages)
}

pub(super) fn openai_tool_call(call: &Value) -> Result<ToolCall, ApiError> {
    let function = call
        .get("function")
        .ok_or_else(|| bad_request("tool call needs a function"))?;
    Ok(ToolCall {
        id: string_field(call, "id")?,
        name: string_field(function, "name")?,
        arguments: arguments_value(function.get("arguments"))?,
    })
}

pub(super) fn openai_format(format: &Value) -> Result<Value, ApiError> {
    match format.get("type").and_then(Value::as_str) {
        Some("text") => Ok(json!({"kind":"text"})),
        Some("json_object") => Ok(json!({"kind":"json"})),
        Some("json_schema") => {
            let schema = format
                .get("json_schema")
                .ok_or_else(|| bad_request("json_schema format needs json_schema"))?;
            Ok(json!({
                "kind": "json_schema",
                "name": string_field(schema, "name")?,
                "schema": schema.get("schema").cloned().ok_or_else(|| bad_request("json_schema needs a schema"))?,
            }))
        }
        _ => Err(bad_request("unsupported response_format")),
    }
}

/// OpenAI chat's stop reason. Tool calls end the turn with `tool_calls`.
pub(super) fn chat_finish(result: &ChatResponse) -> Option<&str> {
    use kanto_contracts::providers::wire::FinishReason;
    match &result.finish_reason {
        Some(FinishReason::Stop) if !result.tool_calls.is_empty() => Some("tool_calls"),
        Some(FinishReason::Stop) => Some("stop"),
        Some(FinishReason::ToolCalls) => Some("tool_calls"),
        Some(FinishReason::Length) => Some("length"),
        Some(FinishReason::ContentFilter) => Some("content_filter"),
        Some(FinishReason::Error) => Some("error"),
        Some(FinishReason::Unknown) => Some("unknown"),
        None => None,
    }
}

pub(super) fn openai_call_json(call: &ToolCall) -> Value {
    json!({
        "id": call.id,
        "type": "function",
        "function": {"name": call.name, "arguments": arguments_text(&call.arguments)},
    })
}

pub(super) fn chat_completion_body(model: &str, result: &ChatResponse) -> Value {
    let calls: Vec<Value> = result.tool_calls.iter().map(openai_call_json).collect();
    let content = if result.text.is_empty() && !calls.is_empty() {
        Value::Null
    } else {
        json!(result.text)
    };
    let mut message = json!({"role":"assistant","content":content});
    if !calls.is_empty() {
        message["tool_calls"] = json!(calls);
    }
    if !result.reasoning.is_empty() {
        message["reasoning_content"] = json!(result.reasoning);
    }
    let usage = result.usage.as_ref().map(|usage| json!({
        "prompt_tokens": usage.input_tokens,
        "completion_tokens": usage.output_tokens,
        "total_tokens": usage.input_tokens.zip(usage.output_tokens).map(|(a,b)| a.saturating_add(b)),
        "prompt_tokens_details": {"cached_tokens": usage.cache_read_tokens},
    }));
    json!({
        "id": response_id("chatcmpl"),
        "object": "chat.completion",
        "created": now(),
        "model": model,
        "choices": [{"index":0,"message":message,"finish_reason":chat_finish(result)}],
        "usage": usage,
    })
}

pub(super) fn chat_completion_stream(model: &str, result: &ChatResponse) -> String {
    let id = response_id("chatcmpl");
    let created = now();
    let chunk = |delta: Value, finish: Value| {
        json!({
            "id": id,
            "object": "chat.completion.chunk",
            "created": created,
            "model": model,
            "choices": [{"index":0,"delta":delta,"finish_reason":finish}],
        })
    };
    let mut out = String::new();
    sse_data(
        &mut out,
        None,
        &chunk(json!({"role":"assistant"}), Value::Null),
    );
    if !result.text.is_empty() {
        sse_data(
            &mut out,
            None,
            &chunk(json!({"content":result.text}), Value::Null),
        );
    }
    if !result.reasoning.is_empty() {
        sse_data(
            &mut out,
            None,
            &chunk(json!({"reasoning_content":result.reasoning}), Value::Null),
        );
    }
    for (index, call) in result.tool_calls.iter().enumerate() {
        let mut call = openai_call_json(call);
        call["index"] = json!(index);
        sse_data(
            &mut out,
            None,
            &chunk(json!({"tool_calls":[call]}), Value::Null),
        );
    }
    sse_data(
        &mut out,
        None,
        &chunk(json!({}), json!(chat_finish(result))),
    );
    out.push_str("data: [DONE]\n\n");
    out
}
