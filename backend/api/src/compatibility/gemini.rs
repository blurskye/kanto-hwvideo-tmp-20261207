use super::*;

pub(super) async fn compat_gemini_models(
    Extension(principal): Extension<kanto_runtime::identity::Principal>,
    State(state): State<kanto_runtime::storage::installed::DurableStore>,
) -> Result<Json<Value>, ApiError> {
    let mut models = Vec::new();
    for (provider, model) in owned_models(&state, principal.user_id()).await? {
        models.push(json!({
            "name": format!("models/{}/{}", provider, model.id),
            "displayName": model.name,
            "supportedGenerationMethods": ["generateContent", "streamGenerateContent"]
        }));
    }
    Ok(Json(json!({"models": models})))
}

pub(super) async fn compat_gemini_generate(
    Extension(principal): Extension<kanto_runtime::identity::Principal>,
    Path(action): Path<String>,
    State(state): State<kanto_runtime::storage::installed::DurableStore>,
    Extension(resources): Extension<crate::resources::RuntimeResources>,
    Extension(caller): Extension<kanto_runtime::identity::caller::AuthenticatedCaller>,
    headers: HeaderMap,
    Json(raw): Json<Value>,
) -> Result<Response, ApiError> {
    let action = action.trim_start_matches('/');
    let (selected, method) = action
        .rsplit_once(':')
        .ok_or_else(|| bad_request("Gemini model action is invalid"))?;
    if !matches!(method, "generateContent" | "streamGenerateContent") {
        return Err(bad_request("unsupported Gemini model action"));
    }
    let selected = selected.trim_start_matches("models/");
    let lowered = lower_gemini(&raw)?;
    let bounds = provider_intent_headers(&headers)?;
    let (provider_id, model_id) = resolve_compat_model(
        &state,
        principal.user_id(),
        selected,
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
    let response = gemini_body(&result);
    if method == "streamGenerateContent" {
        return sse_response(format!("data: {response}\n\n"));
    }
    json_response(response)
}

pub(super) fn gemini_tool_choice(raw: &Value) -> Result<(ToolChoice, bool), ApiError> {
    let Some(config) = object_field(raw, "toolConfig")? else {
        return Ok((ToolChoice::Auto, true));
    };
    let Some(config) = object_field(config, "functionCallingConfig")? else {
        return Ok((ToolChoice::Auto, true));
    };
    let mode = match config.get("mode") {
        None => "AUTO",
        Some(value) => value
            .as_str()
            .ok_or_else(|| bad_request("functionCallingConfig mode must be text"))?,
    };
    let names = array_field(config, "allowedFunctionNames")?.unwrap_or_default();
    if names.iter().any(|name| !name.is_string()) {
        return Err(bad_request("allowed function names must be text"));
    }
    if !names.is_empty() && mode != "ANY" {
        return Err(bad_request("allowed function names require ANY mode"));
    }
    match mode {
        "AUTO" => Ok((ToolChoice::Auto, true)),
        "NONE" => Ok((ToolChoice::Auto, false)),
        "ANY" => match names {
            [] => Ok((ToolChoice::Required, true)),
            [Value::String(name)] => Ok((ToolChoice::Tool(name.clone()), true)),
            _ => Err(bad_request("only one allowed function name is supported")),
        },
        _ => Err(bad_request("unsupported functionCallingConfig mode")),
    }
}

pub(super) fn lower_gemini(raw: &Value) -> Result<Lowered, ApiError> {
    let config = object_field(raw, "generationConfig")?;
    if let Some(count) = config.and_then(|config| config.get("candidateCount")) {
        if count.as_u64() != Some(1) {
            return Err(bad_request(
                "candidateCount must be the integer 1; only one candidate is supported",
            ));
        }
    }
    let (tool_choice, offer_tools) = gemini_tool_choice(raw)?;
    let mut messages = Vec::new();
    for content in required_array(raw, "contents")? {
        let role = match content.get("role") {
            None => ChatRole::User,
            Some(role) if role.as_str() == Some("model") => ChatRole::Assistant,
            Some(role) if role.as_str() == Some("user") => ChatRole::User,
            _ => return Err(bad_request("unsupported content role")),
        };
        let mut parts = Vec::new();
        let mut calls = Vec::new();
        let mut results = Vec::new();
        for part in required_array(content, "parts")? {
            if gemini_thought(part, role)? {
                continue;
            }
            if let Some(value) = part.get("text").and_then(Value::as_str) {
                parts.push(ChatContentPart::Text {
                    text: value.to_owned(),
                });
            } else if let Some(call) = part.get("functionCall") {
                let name = string_field(call, "name")?;
                calls.push(ToolCall {
                    id: call
                        .get("id")
                        .and_then(Value::as_str)
                        .map_or_else(|| name.clone(), str::to_owned),
                    name,
                    arguments: call.get("args").cloned().unwrap_or_else(|| json!({})),
                });
            } else if let Some(response) = part.get("functionResponse") {
                let name = string_field(response, "name")?;
                results.push(ChatMessage {
                    tool_call_id: Some(
                        response
                            .get("id")
                            .and_then(Value::as_str)
                            .map_or_else(|| name.clone(), str::to_owned),
                    ),
                    tool_name: Some(name),
                    ..ChatMessage::text(
                        ChatRole::Tool,
                        response
                            .get("response")
                            .map(Value::to_string)
                            .unwrap_or_default(),
                    )
                });
            } else if let Some(image) = part.get("inlineData") {
                parts.push(ChatContentPart::Image {
                    media_type: image_media_type(image, "mimeType")?,
                    data: string_field(image, "data")?,
                });
            } else if let Some(file) = part.get("fileData") {
                image_media_type(file, "mimeType")?;
                parts.push(ChatContentPart::ImageUrl {
                    url: string_field(file, "fileUri")?,
                });
            } else {
                return Err(bad_request("unsupported Gemini content part"));
            }
        }
        messages.extend(results);
        let (content, content_parts) = shape_content(parts);
        let turn = ChatMessage {
            content_parts,
            ..ChatMessage::text(role, content)
        };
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
    if messages.is_empty() {
        return Err(bad_request("contents must contain a message"));
    }
    if let Some(system) = raw.get("systemInstruction") {
        messages.insert(0, ChatMessage::text(ChatRole::System, gemini_text(system)?));
    }
    let mut tools = Vec::new();
    for tool in array_field(raw, "tools")?.unwrap_or_default() {
        if !tool
            .as_object()
            .is_some_and(|fields| fields.len() == 1 && fields.contains_key("functionDeclarations"))
        {
            return Err(bad_request("only functionDeclarations tools are supported"));
        }
        for declaration in required_array(tool, "functionDeclarations")? {
            let schema = match (
                declaration.get("parameters"),
                declaration.get("parametersJsonSchema"),
            ) {
                (Some(_), Some(_)) => return Err(bad_request("send only one function schema")),
                (None, Some(_)) => "parametersJsonSchema",
                _ => "parameters",
            };
            tools.push(function_definition(declaration, schema, false)?);
        }
    }
    let thinking_config = match config {
        Some(config) => object_field(config, "thinkingConfig")?,
        None => None,
    };
    let effort = thinking_config.and_then(|config| config.get("thinkingLevel"));
    Ok(Lowered {
        account_id: account_id(raw)?,
        messages,
        tools: offered_tools(tools, &tool_choice, offer_tools)?,
        tool_choice,
        thinking_variant: thinking(effort)?,
    })
}

fn gemini_thought(part: &Value, role: ChatRole) -> Result<bool, ApiError> {
    if part.get("thoughtSignature").is_some() {
        return Err(bad_request("Gemini thought signatures are not supported"));
    }
    match part.get("thought") {
        None | Some(Value::Bool(false)) => Ok(false),
        Some(Value::Bool(true))
            if role == ChatRole::Assistant
                && part.get("text").is_some_and(Value::is_string)
                && part.as_object().is_some_and(|fields| fields.len() == 2) =>
        {
            Ok(true)
        }
        _ => Err(bad_request("unsupported Gemini thought part")),
    }
}

pub(super) fn gemini_text(system: &Value) -> Result<String, ApiError> {
    let parts = required_array(system, "parts")?;
    let mut text = Vec::new();
    for part in parts {
        gemini_thought(part, ChatRole::System)?;
        text.push(string_field(part, "text")?);
    }
    Ok(text.join("\n"))
}

pub(super) fn gemini_body(result: &ChatResponse) -> Value {
    let mut parts = Vec::new();
    if writes_text(result) {
        parts.push(json!({"text": result.text}));
    }
    parts.extend(
        result.tool_calls.iter().map(
            |call| json!({"functionCall":{"id":call.id,"name":call.name,"args":call.arguments}}),
        ),
    );
    if !result.reasoning.is_empty() {
        parts.push(json!({"thought":true,"text":result.reasoning}));
    }
    let reason = match super::openai_chat::chat_finish(result) {
        Some("stop" | "tool_calls") => Some("STOP"),
        Some("length") => Some("MAX_TOKENS"),
        Some("content_filter") => Some("SAFETY"),
        other => other,
    };
    json!({"candidates":[{"content":{"role":"model","parts":parts},"finishReason":reason}],"usageMetadata":result.usage.as_ref().map(|u| json!({"promptTokenCount":u.input_tokens,"candidatesTokenCount":u.output_tokens,"cachedContentTokenCount":u.cache_read_tokens}))})
}
