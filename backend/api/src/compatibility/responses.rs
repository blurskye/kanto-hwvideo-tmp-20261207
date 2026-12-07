use super::*;

pub(super) async fn compat_responses(
    Extension(principal): Extension<kanto_runtime::identity::Principal>,
    State(state): State<kanto_runtime::storage::installed::DurableStore>,
    Extension(resources): Extension<crate::resources::RuntimeResources>,
    Extension(caller): Extension<kanto_runtime::identity::caller::AuthenticatedCaller>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Result<Response, ApiError> {
    let model = required_model(&raw)?;
    let stream = wants_stream(&raw)?;
    let lowered = lower_responses(&raw)?;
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
        return sse_response(responses_stream(&model, &result));
    }
    json_response(responses_body(&model, &result))
}

pub(super) fn lower_responses(raw: &Value) -> Result<Lowered, ApiError> {
    let (tool_choice, offer_tools) = openai_tool_choice(raw.get("tool_choice"), false)?;
    let mut messages = Vec::new();
    if let Some(instructions) = raw.get("instructions").filter(|value| !value.is_null()) {
        messages.push(ChatMessage::text(
            ChatRole::System,
            text_only(Some(instructions))?,
        ));
    }
    lower_response_input(raw.get("input"), &mut messages)?;
    let tools = array_field(raw, "tools")?
        .unwrap_or_default()
        .iter()
        .map(|tool| {
            if tool.get("type").and_then(Value::as_str) != Some("function") {
                return Err(bad_request("only function tools are supported"));
            }
            // The Responses API permits null for description and parameters.
            function_definition(tool, "parameters", true)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let effort = object_field(raw, "reasoning")?.and_then(|reasoning| reasoning.get("effort"));
    Ok(Lowered {
        account_id: account_id(raw)?,
        messages,
        tools: offered_tools(tools, &tool_choice, offer_tools)?,
        tool_choice,
        thinking_variant: thinking(effort)?,
    })
}

pub(super) fn lower_response_input(
    input: Option<&Value>,
    messages: &mut Vec<ChatMessage>,
) -> Result<(), ApiError> {
    match input {
        None | Some(Value::Null) => {}
        Some(Value::String(text)) => messages.push(ChatMessage::text(ChatRole::User, text.clone())),
        Some(Value::Array(input)) => {
            for item in input {
                match item
                    .get("type")
                    .and_then(Value::as_str)
                    .unwrap_or("message")
                {
                    "message" => {
                        let content = item.get("content");
                        messages.push(match item.get("role").and_then(Value::as_str) {
                            Some("system" | "developer") => {
                                ChatMessage::text(ChatRole::System, text_only(content)?)
                            }
                            Some("assistant") => {
                                message_with(ChatRole::Assistant, content_of(content)?)
                            }
                            Some("user") | None => {
                                message_with(ChatRole::User, content_of(content)?)
                            }
                            Some(_) => return Err(bad_request("unsupported input role")),
                        });
                    }
                    "function_call" => messages.push(ChatMessage {
                        tool_calls: vec![ToolCall {
                            id: string_field(item, "call_id")?,
                            name: string_field(item, "name")?,
                            arguments: arguments_value(item.get("arguments"))?,
                        }],
                        ..ChatMessage::text(ChatRole::Assistant, String::new())
                    }),
                    "function_call_output" => {
                        let id = string_field(item, "call_id")?;
                        let name = called_tool_name(messages.as_slice(), &id)?;
                        messages.push(ChatMessage {
                            tool_call_id: Some(id),
                            tool_name: Some(name),
                            ..message_with(ChatRole::Tool, content_of(item.get("output"))?)
                        });
                    }
                    // Reasoning items are provider-private replay, which Kanto
                    // regenerates from its own record instead of client input.
                    "reasoning" => {}
                    _ => return Err(bad_request("unsupported input item")),
                }
            }
        }
        Some(_) => return Err(bad_request("input must be text or a list of items")),
    }
    Ok(())
}

pub(super) fn responses_format(format: &Value) -> Result<Value, ApiError> {
    match format.get("type").and_then(Value::as_str) {
        Some("text") => Ok(json!({"kind":"text"})),
        Some("json_object") => Ok(json!({"kind":"json"})),
        Some("json_schema") => Ok(json!({
            "kind": "json_schema",
            "name": string_field(format, "name")?,
            "schema": format.get("schema").cloned().ok_or_else(|| bad_request("json_schema needs a schema"))?,
        })),
        _ => Err(bad_request("unsupported text format")),
    }
}

pub(super) fn function_call_item(call: &ToolCall) -> Value {
    let (call_id, item_id) = split_call_id(&call.id);
    json!({
        "type": "function_call",
        "id": item_id,
        "call_id": call_id,
        "name": call.name,
        "arguments": arguments_text(&call.arguments),
        "status": "completed",
    })
}

/// The reply's text is one message item; it is omitted only when a tool call
/// is the whole answer.
pub(super) fn responses_body(model: &str, result: &ChatResponse) -> Value {
    let mut output = Vec::new();
    if writes_text(result) {
        output.push(json!({
            "type": "message",
            "id": response_id("msg"),
            "status": "completed",
            "role": "assistant",
            "content": [{"type":"output_text","text":result.text,"annotations":[]}],
        }));
    }
    output.extend(result.tool_calls.iter().map(function_call_item));
    if !result.reasoning.is_empty() {
        output.push(
            json!({"type":"reasoning","summary":[{"type":"summary_text","text":result.reasoning}]}),
        );
    }
    if !result.completed() {
        for item in &mut output {
            item["status"] = json!("incomplete");
        }
    }
    json!({
        "id": response_id("resp"),
        "object": "response",
        "status": if result.completed() { "completed" } else { "incomplete" },
        "incomplete_details": if result.completed() { Value::Null } else { json!({"reason":super::openai_chat::chat_finish(result)}) },
        "usage": result.usage.as_ref().map(|u| json!({"input_tokens":u.input_tokens,"output_tokens":u.output_tokens})),
        "model": model,
        "output": output,
    })
}

pub(super) fn responses_stream(model: &str, result: &ChatResponse) -> String {
    let mut response = json!({
        "id": response_id("resp"),
        "object": "response",
        "status": "in_progress",
        "model": model,
        "output": [],
    });
    let mut out = String::new();
    sse_data(
        &mut out,
        Some("response.created"),
        &json!({"type":"response.created","response":response}),
    );
    let mut output = Vec::new();
    let mut index = 0_usize;
    if writes_text(result) {
        let item_id = response_id("msg");
        let started = json!({"type":"message","id":item_id,"status":"in_progress","role":"assistant","content":[]});
        let part = json!({"type":"output_text","text":result.text,"annotations":[]});
        let done = json!({"type":"message","id":item_id,"status":"completed","role":"assistant","content":[part.clone()]});
        sse_data(
            &mut out,
            Some("response.output_item.added"),
            &json!({"type":"response.output_item.added","output_index":index,"item":started}),
        );
        sse_data(
            &mut out,
            Some("response.content_part.added"),
            &json!({"type":"response.content_part.added","item_id":item_id,"output_index":index,"content_index":0,"part":{"type":"output_text","text":"","annotations":[]}}),
        );
        sse_data(
            &mut out,
            Some("response.output_text.delta"),
            &json!({"type":"response.output_text.delta","item_id":item_id,"output_index":index,"content_index":0,"delta":result.text}),
        );
        sse_data(
            &mut out,
            Some("response.output_text.done"),
            &json!({"type":"response.output_text.done","item_id":item_id,"output_index":index,"content_index":0,"text":result.text}),
        );
        sse_data(
            &mut out,
            Some("response.content_part.done"),
            &json!({"type":"response.content_part.done","item_id":item_id,"output_index":index,"content_index":0,"part":part}),
        );
        sse_data(
            &mut out,
            Some("response.output_item.done"),
            &json!({"type":"response.output_item.done","output_index":index,"item":done}),
        );
        output.push(done);
        index += 1;
    }
    for call in &result.tool_calls {
        let (call_id, item_id) = split_call_id(&call.id);
        let arguments = arguments_text(&call.arguments);
        let started = json!({"type":"function_call","id":item_id,"call_id":call_id,"name":call.name,"arguments":"","status":"in_progress"});
        let done = function_call_item(call);
        sse_data(
            &mut out,
            Some("response.output_item.added"),
            &json!({"type":"response.output_item.added","output_index":index,"item":started}),
        );
        sse_data(
            &mut out,
            Some("response.function_call_arguments.delta"),
            &json!({"type":"response.function_call_arguments.delta","item_id":item_id,"output_index":index,"delta":arguments}),
        );
        sse_data(
            &mut out,
            Some("response.function_call_arguments.done"),
            &json!({"type":"response.function_call_arguments.done","item_id":item_id,"output_index":index,"arguments":arguments}),
        );
        sse_data(
            &mut out,
            Some("response.output_item.done"),
            &json!({"type":"response.output_item.done","output_index":index,"item":done}),
        );
        output.push(done);
        index += 1;
    }
    response["status"] = json!(if result.completed() {
        "completed"
    } else {
        "incomplete"
    });
    response["output"] = json!(output);
    sse_data(
        &mut out,
        Some(if result.completed() {
            "response.completed"
        } else {
            "response.incomplete"
        }),
        &json!({"type":if result.completed() { "response.completed" } else { "response.incomplete" },"response":response}),
    );
    out
}
