//! Request, response extraction and streaming protocol regression tests.

mod payloads;

use super::request::{anthropic_message, anthropic_tool, openai_message, openai_response_items};
use super::stream::normalize_tool_call_arguments;
use super::*;
use crate::providers::wire::{
    ChatContentPart, ChatMessage, ChatRequest, ChatRole, ChatStreamEvent, FinishReason, ToolCall,
    ToolChoice, ToolDefinition,
};
use kanto_contracts::providers::catalog::{ModelProtocol, ReasoningWireFormat};
use kanto_contracts::providers::metadata::Model;
use kanto_contracts::providers::wire::completes_turn;
use kanto_contracts::providers::ThinkingVariant;
use serde_json::{json, Value};

fn reasoning_model(variants: Vec<ThinkingVariant>) -> Model {
    Model {
        name: "Reasoning model".into(),
        id: "reasoning-model".into(),
        endpoint: "https://provider.test/v1/chat/completions".into(),
        protocol: ModelProtocol::OpenAiCompatible,
        thinking_variants: std::iter::once(ThinkingVariant::Default)
            .chain(variants.iter().copied())
            .collect(),
        supports_forced_tool_choice: false,
        operations: vec![kanto_contracts::providers::operations::ProviderOperation::Conversation],
        capabilities: kanto_contracts::providers::catalog::ModelCapabilities {
            reasoning: kanto_contracts::providers::catalog::CapabilityStatus::available(
                kanto_contracts::providers::catalog::ReasoningCapabilities {
                    supported: true,
                    variants,
                    wire_format: kanto_contracts::providers::catalog::CapabilityStatus::available(
                        ReasoningWireFormat::OpenAiCompatibleEffort,
                    ),
                },
            ),
            ..Default::default()
        },
        metadata: Value::Null,
    }
}

fn reasoning_request(variant: ThinkingVariant) -> ChatRequest {
    ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "test".into(),
        model_id: "reasoning-model".into(),
        account_id: None,
        api_key: String::new(),
        messages: vec![],
        thinking_variant: Some(variant),
        speed_variant: None,
        tools: vec![],
        tool_choice: ToolChoice::Auto,
    }
}

#[test]
fn pv2b_mistral_tool_results_keep_the_matching_name() {
    let model = reasoning_model(vec![]);
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.provider_id = "mistral".into();
    let mut call = ChatMessage::text(ChatRole::Assistant, "");
    call.tool_calls.push(ToolCall {
        id: "abc123456".into(),
        name: "read".into(),
        arguments: json!({}),
    });
    let mut result = ChatMessage::text(ChatRole::Tool, "done");
    result.tool_call_id = Some("abc123456".into());
    result.tool_name = Some("read".into());
    request.messages = vec![call, result];
    use crate::providers::{adapters::mistral::ADAPTER, ProviderAdapter};
    let body = ADAPTER
        .prepare_request(&model, &request, false)
        .unwrap()
        .body;
    assert_eq!(body["messages"][1]["name"], "read");
    assert!(body["messages"][1].get("tool_calls").is_none());
    request.messages[1].tool_name = Some("write".into());
    assert!(ADAPTER.prepare_request(&model, &request, false).is_err());
    request.messages[1].tool_name = None;
    assert!(ADAPTER.prepare_request(&model, &request, false).is_err());
}

#[test]
fn pv2b_mistral_ids_are_paired_unique_and_wire_only() {
    let mut model = reasoning_model(vec![]);
    model.id = "mistralai/mistral-large".into();
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.provider_id = "mistral".into();
    let mut call = ChatMessage::text(ChatRole::Assistant, "");
    let ids = ["foreign_call_1", "foreign-call-1", "000000000"];
    for id in ids {
        call.tool_calls.push(ToolCall {
            id: id.into(),
            name: "read".into(),
            arguments: json!({}),
        });
    }
    request.messages.push(call);
    for id in ids {
        let mut result = ChatMessage::text(ChatRole::Tool, "done");
        result.tool_call_id = Some(id.into());
        result.tool_name = Some("read".into());
        request.messages.push(result);
    }
    let original = request.messages.clone();
    let body = crate::providers::ProviderAdapter::prepare_request(
        &crate::providers::adapters::mistral::ADAPTER,
        &model,
        &request,
        false,
    )
    .unwrap()
    .body;
    let calls = body["messages"][0]["tool_calls"].as_array().unwrap();
    let wire_ids: std::collections::BTreeSet<_> = calls
        .iter()
        .map(|call| call["id"].as_str().unwrap())
        .collect();
    assert_eq!(wire_ids.len(), 3);
    assert!(wire_ids
        .iter()
        .all(|id| id.len() == 9 && id.bytes().all(|b| b.is_ascii_alphanumeric())));
    for (index, call) in calls.iter().enumerate() {
        assert_eq!(call["id"], body["messages"][index + 1]["tool_call_id"]);
    }
    assert_eq!(calls[2]["id"], "000000000");
    assert_eq!(request.messages, original);
    request.provider_id = "custom".into();
    model.id = "mixtral".into();
    assert_eq!(
        body_for_model(&model, &request, "", false).unwrap()["messages"][0]["tool_calls"][0]["id"],
        ids[0]
    );
    model.id = "ordinary".into();
    assert_eq!(
        body_for_model(&model, &request, "", false).unwrap()["messages"][0]["tool_calls"][0]["id"],
        ids[0]
    );
}

#[test]
fn chat_tool_images_follow_all_results_as_user_input() {
    let mut request = reasoning_request(ThinkingVariant::Default);
    let mut assistant = ChatMessage::text(ChatRole::Assistant, "");
    for id in ["first", "second"] {
        assistant.tool_calls.push(ToolCall {
            id: id.into(),
            name: "read".into(),
            arguments: json!({}),
        });
    }
    request.messages.push(assistant);
    for (id, part) in [
        (
            "first",
            ChatContentPart::Image {
                media_type: "image/png".into(),
                data: "aW1hZ2U=".into(),
            },
        ),
        (
            "second",
            ChatContentPart::ImageUrl {
                url: "https://example.test/image.png".into(),
            },
        ),
    ] {
        let mut result = ChatMessage::text(ChatRole::Tool, id);
        result.tool_call_id = Some(id.into());
        result.content_parts = vec![
            ChatContentPart::Text {
                text: "details".into(),
            },
            part,
        ];
        request.messages.push(result);
    }
    request
        .messages
        .push(ChatMessage::text(ChatRole::User, "next"));
    let mut model = reasoning_model(vec![]);
    let body = body_for_model(&model, &request, "", false).unwrap();
    assert_eq!(body["messages"][1]["content"], "first\ndetails");
    assert_eq!(body["messages"][2]["content"], "second\ndetails");
    assert_eq!(
        body["messages"][3],
        json!({"role":"user","content":[{"type":"image_url","image_url":{"url":"data:image/png;base64,aW1hZ2U="}},{"type":"image_url","image_url":{"url":"https://example.test/image.png"}}]})
    );
    assert_eq!(body["messages"][4]["content"], "next");
    model.capabilities.input_modalities =
        crate::providers::CapabilityStatus::available(vec!["text".into()]);
    assert_eq!(
        body_for_model(&model, &request, "", false).unwrap()["messages"]
            .as_array()
            .unwrap()
            .len(),
        4
    );
}

#[test]
fn chat_stream_usage_respects_explicit_model_support() {
    let request = reasoning_request(ThinkingVariant::Default);
    let mut model = reasoning_model(vec![]);
    for (metadata, expected) in [
        (Value::Null, true),
        (
            json!({"capabilities":{"supports":{"stream_usage":true}}}),
            true,
        ),
        (
            json!({"capabilities":{"supports":{"stream_usage":false}}}),
            false,
        ),
    ] {
        model.metadata = metadata;
        let body = body_for_model(&model, &request, "", true).unwrap();
        assert_eq!(body.get("stream_options").is_some(), expected);
        assert!(body_for_model(&model, &request, "", false)
            .unwrap()
            .get("stream_options")
            .is_none());
    }
}

#[test]
fn chat_drops_empty_assistants_and_text_parts_but_keeps_calls() {
    let mut request = reasoning_request(ThinkingVariant::Default);
    let mut empty = ChatMessage::text(ChatRole::Assistant, "");
    empty
        .content_parts
        .push(ChatContentPart::Text { text: "".into() });
    let mut calls = empty.clone();
    calls.tool_calls.push(ToolCall {
        id: "call".into(),
        name: "read".into(),
        arguments: json!({}),
    });
    let mut text = ChatMessage::text(ChatRole::Assistant, "answer");
    text.content_parts = empty.content_parts.clone();
    request.messages = vec![
        ChatMessage::text(ChatRole::Assistant, ""),
        empty,
        calls,
        text,
    ];
    let body = body_for_model(&reasoning_model(vec![]), &request, "", false).unwrap();
    assert_eq!(body["messages"].as_array().unwrap().len(), 2);
    assert_eq!(body["messages"][0]["tool_calls"][0]["id"], "call");
    assert_eq!(body["messages"][1]["content"], "answer");
}

#[test]
fn chat_instruction_role_is_declared_per_model() {
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.messages = vec![
        ChatMessage::text(ChatRole::System, "instructions"),
        ChatMessage::text(ChatRole::SystemUpdate, "update"),
        ChatMessage::text(ChatRole::User, "question"),
    ];
    let mut model = reasoning_model(vec![]);
    for (metadata, expected) in [
        (Value::Null, "system"),
        (
            json!({"capabilities":{"instruction_role":"system"}}),
            "system",
        ),
        (
            json!({"capabilities":{"instruction_role":"developer"}}),
            "developer",
        ),
    ] {
        model.metadata = metadata;
        let body = body_for_model(&model, &request, "", false).unwrap();
        assert_eq!(body["messages"][0]["role"], expected);
        assert_eq!(
            body["messages"][1]["role"],
            if expected == "developer" {
                "developer"
            } else {
                "user"
            }
        );
        assert_eq!(body["messages"][2]["role"], "user");
    }
}

#[test]
fn openai_api_key_requests_reasoning_summaries_only_for_enabled_responses_effort() {
    use crate::providers::ProviderAdapter;
    use kanto_contracts::providers::catalog::{CapabilityStatus, ReasoningCapabilities};
    let mut model = reasoning_model(vec![ThinkingVariant::None, ThinkingVariant::Low]);
    model.protocol = ModelProtocol::OpenAiResponses;
    model.capabilities.reasoning = CapabilityStatus::available(ReasoningCapabilities {
        supported: true,
        variants: vec![ThinkingVariant::None, ThinkingVariant::Low],
        wire_format: CapabilityStatus::available(ReasoningWireFormat::OpenAiResponsesEffort),
    });
    for stream in [false, true] {
        for variant in [
            ThinkingVariant::Low,
            ThinkingVariant::None,
            ThinkingVariant::Default,
        ] {
            let mut request = reasoning_request(variant);
            request.provider_id = "openai".into();
            let body = crate::providers::adapters::openai::ADAPTER
                .prepare_request(&model, &request, stream)
                .unwrap()
                .body;
            assert_eq!(
                body.pointer("/reasoning/summary"),
                (variant == ThinkingVariant::Low).then_some(&json!("auto"))
            );
            let codex = crate::providers::adapters::openai::codex_signin::ADAPTER
                .prepare_request(&model, &request, stream)
                .unwrap()
                .body;
            assert_eq!(
                codex.pointer("/reasoning/summary"),
                (variant != ThinkingVariant::Default).then_some(&json!("auto"))
            );
        }
    }
}

#[test]
fn unknown_output_limits_are_omitted_for_chat_protocols() {
    let request = reasoning_request(ThinkingVariant::Default);
    let mut model = reasoning_model(vec![]);
    for protocol in [
        ModelProtocol::OpenAiCompatible,
        ModelProtocol::OpenAiResponses,
    ] {
        model.protocol = protocol;
        let body = body_for_model(&model, &request, "", false).unwrap();
        assert!(body.get("max_tokens").is_none());
        assert!(body.get("max_output_tokens").is_none());
        assert!(body.get("max_completion_tokens").is_none());
    }
}

#[test]
fn anthropic_unknown_maximum_has_a_finite_default() {
    let mut model = reasoning_model(vec![]);
    model.protocol = ModelProtocol::AnthropicMessages;
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.provider_id = "claude".into();
    let body = body_for_model(&model, &request, "direct", false).unwrap();
    assert_eq!(body["max_tokens"], 32_000);
    assert!(model.capabilities.max_output_tokens.value().is_none());
}

#[test]
fn reply_caps_fit_the_pending_prompt_without_changing_history() {
    use crate::providers::CapabilityStatus;
    let mut model = reasoning_model(vec![]);
    model.capabilities.context_window = CapabilityStatus::available(16_000);
    model.capabilities.max_output_tokens = CapabilityStatus::available(8_000);
    for (provider, method, protocol, field) in [
        (
            "claude",
            "direct",
            ModelProtocol::AnthropicMessages,
            "max_tokens",
        ),
        ("custom", "", ModelProtocol::OpenAiCompatible, "max_tokens"),
        (
            "openai",
            "api_key",
            ModelProtocol::OpenAiResponses,
            "max_output_tokens",
        ),
    ] {
        model.protocol = protocol;
        let mut request = reasoning_request(ThinkingVariant::Default);
        request.provider_id = provider.into();
        request.messages = vec![ChatMessage::text(ChatRole::User, "x".repeat(36_000))];
        if provider != "claude" {
            request.operation_output_budget = Some(8_000);
        }
        let body = body_for_model(&model, &request, method, false).unwrap();
        let cap = body[field].as_u64().unwrap();
        assert!(cap > 0 && cap <= 16_000 - 9_000 - 4_096);
        assert!(serde_json::to_string(&body)
            .unwrap()
            .contains(&"x".repeat(36_000)));
        assert_eq!(model.capabilities.max_output_tokens.value(), Some(&8_000));
    }
}

#[test]
fn small_context_preparation_preserves_a_fitting_explicit_cap() {
    use crate::providers::CapabilityStatus;
    let mut model = reasoning_model(vec![]);
    model.capabilities.max_output_tokens = CapabilityStatus::available(100);
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.provider_id = "custom".into();
    request.operation_output_budget = Some(37);
    request.messages = vec![ChatMessage::text(ChatRole::User, "Hi")];
    let adapter = crate::providers::adapters::find_adapter("custom", "").unwrap();
    for context in [512, 1_024, 2_048, 4_096] {
        model.capabilities.context_window = CapabilityStatus::available(context);
        let prepared = adapter.prepare_request(&model, &request, true).unwrap();
        assert_eq!(prepared.body["max_tokens"], 37, "context: {context}");
    }
}

#[test]
fn encoded_images_and_replay_do_not_consume_text_token_budget() {
    use crate::providers::wire::NativeReplay;
    use crate::providers::CapabilityStatus;
    let mut model = reasoning_model(vec![]);
    model.protocol = ModelProtocol::OpenAiResponses;
    model.capabilities.context_window = CapabilityStatus::available(16_000);
    model.capabilities.max_output_tokens = CapabilityStatus::available(8_000);
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.provider_id = "openai".into();
    request.operation_output_budget = Some(8_000);
    request.cache_key = Some("fixture".into());
    let mut user = ChatMessage::text(ChatRole::User, "Describe this");
    user.content_parts.push(ChatContentPart::Image {
        media_type: "image/png".into(),
        data: "A".repeat(100_000),
    });
    let mut assistant = ChatMessage::text(ChatRole::Assistant, "");
    assistant.native = Some(NativeReplay {
        checkpoint: None,
        scope: "fixture".into(),
        model_id: model.id.clone(),
        endpoint: model.endpoint.clone(),
        protocol: model.protocol,
        items: vec![
            json!({"type":"reasoning","encrypted_content":"x".repeat(100_000),"summary":[]}),
        ],
    });
    request.messages = vec![assistant, user];
    let body = body_for_model(&model, &request, "api_key", false).unwrap();
    assert_eq!(body["max_output_tokens"], 8_000);
    assert!(serde_json::to_string(&body)
        .unwrap()
        .contains(&"A".repeat(100_000)));
}

#[test]
fn parser_delivers_multilingual_prefix_before_chunk_failure() {
    for tail in [
        "data: {invalid}\n\n".to_owned(),
        "x".repeat(MAX_STREAM_LINE_BYTES + 1),
    ] {
        let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
        let events = parser.push(&format!("data: {}\n\n{tail}", json!({"choices":[{"delta":{"reasoning_content":"思考 🦀 آخر", "content":"回答 café"}}]}))).unwrap();
        // Capture consumers serialize these events before observing the failure.
        let restored: Vec<ChatStreamEvent> =
            serde_json::from_str(&serde_json::to_string(&events).unwrap()).unwrap();
        assert!(
            matches!(&restored[0], ChatStreamEvent::ThinkingDelta { text } if text == "思考 🦀 آخر")
        );
        assert!(matches!(&restored[1], ChatStreamEvent::Delta { text } if text == "回答 café"));
        assert!(matches!(
            &restored[2],
            ChatStreamEvent::Error {
                retryable: false,
                ..
            }
        ));
        assert!(parser.finish().unwrap().is_empty());
    }
}

#[test]
fn streamed_errors_are_bounded_and_do_not_echo_credentials() {
    for (protocol, frame) in [
        (
            ModelProtocol::OpenAiResponses,
            json!({"type":"error", "message":"Bad Authorization: Bearer fixture-access-token-123456789 api_key=fixture-secret-987654321"}),
        ),
        (
            ModelProtocol::RadiusMessages,
            json!({"type":"error", "errorMessage":"Bad Authorization: Bearer fixture-access-token-123456789 api_key=fixture-secret-987654321"}),
        ),
    ] {
        let mut parser = ProtocolStreamParser::new(protocol, vec![]);
        let events = parser
            .push(&format!("data: {frame}\n\n"))
            .unwrap()
            .into_iter()
            .map(|event| crate::providers::inference::public_stream_event(event, &[]))
            .collect::<Vec<_>>();
        let error = events
            .iter()
            .find_map(|event| match event {
                ChatStreamEvent::Error { message, .. } => Some(message),
                _ => None,
            })
            .unwrap();
        assert!(!error.contains("fixture-access-token"));
        assert!(!error.contains("fixture-secret"));
        assert!(matches!(
            error.as_str(),
            "Provider stream request failed."
                | "Bad Authorization: Bearer [redacted] api_key=[redacted]"
        ));
    }
}

#[test]
fn streamed_tool_names_accumulate_and_deepseek_reasoning_survives_reload() {
    use kanto_contracts::providers::wire::NativeReplay;
    for suffix in ["_read", ""] {
        let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
        let first_name = if suffix.is_empty() {
            "file_read"
        } else {
            "file"
        };
        let mut events = vec![];
        for delta in [
            json!({"reasoning_content":"考える "}),
            json!({"reasoning_content":"exact\n","tool_calls":[{"index":0,"id":"c","function":{"name":first_name,"arguments":"{\"path\":"}}]}),
            json!({"tool_calls":[{"index":0,"function":{"name":suffix,"arguments":"\"x\"}"}}]}),
        ] {
            events.extend(
                parser
                    .push(&format!(
                        "data: {}\n\n",
                        json!({"choices":[{"delta":delta}]})
                    ))
                    .unwrap(),
            );
        }
        events.extend(parser.finish().unwrap());
        let calls = events
            .iter()
            .filter_map(|event| {
                if let ChatStreamEvent::ToolCall { call } = event {
                    Some(call.clone())
                } else {
                    None
                }
            })
            .collect::<Vec<_>>();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "file_read");
        assert_eq!(calls[0].arguments, json!({"path":"x"}));
        let items = events
            .iter()
            .find_map(|event| {
                if let ChatStreamEvent::NativeReplay { items, .. } = event {
                    Some(items.clone())
                } else {
                    None
                }
            })
            .unwrap();
        let model = reasoning_model(vec![]);
        let mut message = ChatMessage::text(ChatRole::Assistant, "");
        message.tool_calls = calls;
        message.native = Some(NativeReplay {
            protocol: model.protocol,
            endpoint: model.endpoint.clone(),
            scope: "scope".into(),
            model_id: model.id.clone(),
            items,
            checkpoint: None,
        });
        let restored = serde_json::from_value(serde_json::to_value(&message).unwrap()).unwrap();
        let mut request = reasoning_request(ThinkingVariant::Default);
        request.provider_id = "deepseek".into();
        request.cache_key = Some("scope".into());
        request.messages = vec![restored];
        let mut result = ChatMessage::text(ChatRole::Tool, "found");
        result.tool_call_id = Some("c".into());
        request.messages.push(result);
        let body = body_for_model(&model, &request, "", true).unwrap();
        assert_eq!(body["messages"][0]["reasoning_content"], "考える exact\n");
        request.provider_id = "custom".into();
        request.cache_key = Some("other-account-scope".into());
        assert!(
            body_for_model(&model, &request, "", true).unwrap()["messages"][0]
                .get("reasoning_content")
                .is_none()
        );
    }
}

#[test]
fn responses_keep_optional_fields_optional_without_weakening_execution() {
    let schema = crate::todos::schema();
    let tool = ToolDefinition {
        name: "todo_write".into(),
        description: "Plan".into(),
        parameters: schema.clone(),
    };
    let mut model = reasoning_model(vec![]);
    model.protocol = ModelProtocol::OpenAiResponses;
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.tools = vec![tool];
    for stream in [false, true] {
        let wire = body_for_model(&model, &request, "", stream).unwrap();
        assert_eq!(wire["tools"][0]["strict"], false);
        assert_eq!(wire["tools"][0]["parameters"], schema);
        assert_eq!(wire["tools"][0]["parameters"]["required"], json!(["todos"]));
    }
    let mut arguments = json!({"todos":[{"content":"Repair","status":"pending"}]});
    assert!(kanto_contracts::todos::parse(&arguments).is_ok());
    arguments["todos"][0]["done"] = json!(true);
    assert!(kanto_contracts::todos::parse(&arguments).is_err());
}

#[test]
fn chronological_instruction_updates_do_not_change_responses_prefix() {
    let mut model = reasoning_model(vec![]);
    model.protocol = ModelProtocol::OpenAiResponses;
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.messages = vec![
        ChatMessage::text(ChatRole::System, "frozen baseline"),
        ChatMessage::text(ChatRole::User, "first"),
    ];
    let first = body_for_model(&model, &request, "", true).unwrap();
    request
        .messages
        .push(ChatMessage::text(ChatRole::SystemUpdate, "updated rules"));
    request
        .messages
        .push(ChatMessage::text(ChatRole::User, "second"));
    let second = body_for_model(&model, &request, "", true).unwrap();
    assert_eq!(first["instructions"], second["instructions"]);
    assert_eq!(first["input"][0], second["input"][0]);
    assert_eq!(second["input"][1]["role"], "developer");
    assert_eq!(second["input"][1]["content"], "updated rules");
}

#[test]
fn native_responses_replay_is_exact_and_scope_model_endpoint_bound() {
    let mut model = reasoning_model(vec![]);
    model.protocol = ModelProtocol::OpenAiResponses;
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.cache_key = Some("scope-a".into());
    let items = vec![
        json!({"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"opaque"}),
        json!({"type":"message","id":"msg_1","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"Done"}],"status":"completed"}),
    ];
    let mut assistant = ChatMessage::text(ChatRole::Assistant, "Done");
    assistant.native = Some(kanto_contracts::providers::wire::NativeReplay {
        checkpoint: None,
        scope: "scope-a".into(),
        model_id: request.model_id.clone(),
        endpoint: model.endpoint.clone(),
        protocol: model.protocol,
        items: items.clone(),
    });
    request.messages.push(assistant);
    assert_eq!(
        body_for_model(&model, &request, "", true).unwrap()["input"],
        json!(items)
    );
    request.cache_key = Some("scope-b".into());
    assert!(!body_for_model(&model, &request, "", true)
        .unwrap()
        .to_string()
        .contains("opaque"));
    request.cache_key = Some("scope-a".into());
    request.model_id = "other-model".into();
    assert!(!body_for_model(&model, &request, "", true)
        .unwrap()
        .to_string()
        .contains("opaque"));
    request.model_id = "reasoning-model".into();
    model.endpoint = "https://other.test".into();
    assert!(!body_for_model(&model, &request, "", true)
        .unwrap()
        .to_string()
        .contains("opaque"));
}

#[test]
fn streamed_reasoning_and_signatures_survive_native_capture() {
    for (protocol, events, expected) in [
        (
            ModelProtocol::OpenAiResponses,
            vec![
                json!({"type":"response.output_item.done","output_index":0,"item":{"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"opaque"}}),
                json!({"type":"response.completed","response":{"output":[{"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"re-encrypted"}]}}),
            ],
            json!({"type":"reasoning","id":"rs_1","summary":[],"encrypted_content":"opaque"}),
        ),
        (
            ModelProtocol::AnthropicMessages,
            vec![
                json!({"type":"content_block_start","index":0,"content_block":{"type":"thinking","thinking":"","signature":""}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"thinking_delta","thinking":"reason"}}),
                json!({"type":"content_block_delta","index":0,"delta":{"type":"signature_delta","signature":"signed"}}),
            ],
            json!({"type":"thinking","thinking":"reason","signature":"signed"}),
        ),
    ] {
        let mut parser = ProtocolStreamParser::new(protocol, vec![]);
        for event in events {
            parser.push(&format!("data: {event}\n\n")).unwrap();
        }
        let events = parser.finish().unwrap();
        assert!(events.iter().any(|event| matches!(event, ChatStreamEvent::NativeReplay { items, .. } if items == &vec![expected.clone()])));
    }
    assert!(replay::validate(
        ModelProtocol::OpenAiResponses,
        &[json!({"type":"message","role":"system"})]
    )
    .is_err());
    assert!(replay::validate(
        ModelProtocol::OpenAiResponses,
        &vec![json!({"type":"reasoning"}); 1025]
    )
    .is_err());
    assert!(replay::validate(
        ModelProtocol::OpenAiResponses,
        &[json!({"type":"reasoning","encrypted_content":"x".repeat(4*1024*1024)})]
    )
    .is_err());
}

#[test]
fn native_replay_rejects_changed_text_and_tool_arguments() {
    for events in [
        vec![
            json!({"type":"response.output_text.delta","delta":"streamed"}),
            json!({"type":"response.output_item.done","output_index":0,"item":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"different"}]}}),
        ],
        vec![
            json!({"type":"response.output_item.added","output_index":0,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"file_read"}}),
            json!({"type":"response.function_call_arguments.delta","output_index":0,"delta":"{\"path\":\"a\"}"}),
            json!({"type":"response.output_item.done","output_index":0,"item":{"type":"function_call","id":"fc_1","call_id":"call_1","name":"file_read","arguments":"{\"path\":\"b\"}"}}),
        ],
    ] {
        let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiResponses, vec![]);
        for event in events {
            parser.push(&format!("data: {event}\n\n")).unwrap();
        }
        assert!(parser.finish().is_err());
    }
}

#[test]
fn responses_cache_write_usage_is_not_lost() {
    assert_eq!(
        cache_write_tokens(&json!({"input_tokens_details":{"cache_write_tokens":123}})),
        Some(123)
    );
}

#[test]
fn lowers_only_an_explicitly_discovered_reasoning_level() {
    let model = reasoning_model(vec![ThinkingVariant::Low, ThinkingVariant::Max]);
    let body = body_for_model(&model, &reasoning_request(ThinkingVariant::Max), "", false).unwrap();
    assert_eq!(body["reasoning_effort"], "max");
    assert!(body_for_model(
        &model,
        &reasoning_request(ThinkingVariant::Medium),
        "",
        false,
    )
    .is_err());
}

#[test]
fn lowers_anthropic_adaptive_effort_when_provider_metadata_verifies_it() {
    let mut model = reasoning_model(vec![ThinkingVariant::Low, ThinkingVariant::High]);
    model.protocol = ModelProtocol::AnthropicMessages;
    model.capabilities.max_output_tokens =
        kanto_contracts::providers::catalog::CapabilityStatus::available(64_000);
    if let Some(reasoning) = model.capabilities.reasoning.value().cloned() {
        model.capabilities.reasoning =
            kanto_contracts::providers::catalog::CapabilityStatus::available(
                kanto_contracts::providers::catalog::ReasoningCapabilities {
                    wire_format: kanto_contracts::providers::catalog::CapabilityStatus::available(
                        ReasoningWireFormat::AnthropicAdaptiveEffort,
                    ),
                    ..reasoning
                },
            );
    }
    let body =
        body_for_model(&model, &reasoning_request(ThinkingVariant::High), "", false).unwrap();
    assert_eq!(body["thinking"], json!({"type":"adaptive"}));
    assert_eq!(body["output_config"], json!({"effort":"high"}));
    assert_eq!(body["max_tokens"], 64_000);
}

#[test]
fn canonical_tool_names_are_wire_safe_without_aliasing() {
    assert!(validate_tool_name("openai__web_search").is_ok());
    assert!(validate_tool_name("openai.web_search").is_err());
}

#[test]
fn lowers_typed_images_without_flattening_them_into_text() {
    let mut message = ChatMessage::text(ChatRole::User, "describe");
    message.content_parts.push(ChatContentPart::Image {
        media_type: "image/png".into(),
        data: "aW1hZ2U=".into(),
    });

    assert_eq!(openai_message(&message)["content"][1]["type"], "image_url");
    assert_eq!(
        openai_response_items(&message)[0]["content"][1]["type"],
        "input_image"
    );
    assert_eq!(
        anthropic_message(&message)["content"][1]["source"]["media_type"],
        "image/png"
    );
}

#[test]
fn replays_native_tool_calls_and_results_for_each_wire_family() {
    let assistant = ChatMessage {
        injected: false,
        role: ChatRole::Assistant,
        content: String::new(),
        content_parts: vec![],
        tool_calls: vec![ToolCall {
            id: "call_1|fc_1".into(),
            name: "provider__search".into(),
            arguments: json!({"q":"rust"}),
        }],
        tool_call_id: None,
        tool_name: None,
        tool_result_is_error: None,
        native: None,
    };
    let result = ChatMessage {
        injected: false,
        role: ChatRole::Tool,
        content: "found".into(),
        content_parts: vec![],
        tool_calls: vec![],
        tool_call_id: Some("call_1|fc_1".into()),
        tool_name: Some("provider__search".into()),
        tool_result_is_error: Some(true),
        native: None,
    };

    let chat = openai_message(&assistant);
    assert_eq!(chat["tool_calls"][0]["id"], "call_1|fc_1");
    assert_eq!(openai_message(&result)["tool_call_id"], "call_1|fc_1");

    let response_call = &openai_response_items(&assistant)[0];
    assert_eq!(response_call["call_id"], "call_1");
    assert_eq!(response_call["id"], "fc_1");
    assert_eq!(openai_response_items(&result)[0]["call_id"], "call_1");

    let anthropic_call = anthropic_message(&assistant);
    assert_eq!(anthropic_call["content"][0]["type"], "tool_use");
    assert_eq!(anthropic_call["content"][0]["id"], "call_1");
    let restored: ChatMessage =
        serde_json::from_value(serde_json::to_value(&assistant).unwrap()).unwrap();
    assert_eq!(anthropic_message(&restored), anthropic_call);
    let anthropic_result = anthropic_message(&result);
    assert_eq!(anthropic_result["content"][0]["tool_use_id"], "call_1");
    assert_eq!(anthropic_result["content"][0]["is_error"], true);
}

#[test]
fn anthropic_tool_names_use_the_canonical_name() {
    let tool = ToolDefinition {
        name: "provider__search".to_owned(),
        description: "Search".to_owned(),
        parameters: json!({"type":"object","properties":{}}),
    };
    let body = anthropic_tool(&tool);
    assert_eq!(body["name"], tool.name.clone());

    let mut call = ToolCall {
        id: "call-1".to_owned(),
        name: body["name"].as_str().unwrap().to_owned(),
        arguments: json!({}),
    };
    normalize_tool_call_arguments(&mut call, &[tool]);
    assert_eq!(call.name, "provider__search");
}

#[test]
fn separates_openai_reasoning_from_answer_text() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
    let events = parser.push("data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"considering\",\"content\":\"answer\"}}]}\n\n").unwrap();
    assert_eq!(
        events,
        vec![
            ChatStreamEvent::ThinkingDelta {
                text: "considering".into()
            },
            ChatStreamEvent::Delta {
                text: "answer".into()
            },
        ]
    );
}

#[test]
fn pi_messages_terminal_event_completes_answers_and_tool_turns_with_usage() {
    use crate::providers::inference::framing::StreamFraming;

    for (reason, finish, content) in [
        (
            "stop",
            FinishReason::Stop,
            json!({"type":"text","text":"Hello 雪"}),
        ),
        (
            "toolUse",
            FinishReason::ToolCalls,
            json!({
                "type":"toolCall", "id":"call_1", "name":"file_read",
                "arguments":{"path":"README.md","nested":[{"number":9007199254740993_u64},1]}
            }),
        ),
    ] {
        let mut parser = ProtocolStreamParser::new(ModelProtocol::RadiusMessages, vec![]);
        let mut framing = StreamFraming::default();
        let chunk = if reason == "stop" {
            json!({"type":"text_delta","contentIndex":0,"delta":"Hello 雪"})
        } else {
            let start = json!({
                "type":"toolcall_start","contentIndex":0,"id":"call_1","toolName":"file_read"
            });
            let delta = json!({
                "type":"toolcall_delta","contentIndex":0,"delta":"{\"path\":\"README.md\",\"nested\":[{\"number\":9007199254740993.0},10e-1]}"
            });
            for frame in [start, delta] {
                for event in parser.push(&format!("data: {frame}\n\n")).unwrap() {
                    framing.observe(&event);
                }
            }
            json!({"type":"toolcall_end","contentIndex":0,"toolCall":content})
        };
        let prefix = parser.push(&format!("data: {chunk}\n\n")).unwrap();
        for event in &prefix {
            framing.observe(event);
        }
        assert!(
            !framing.successful(),
            "output alone must not complete a turn"
        );
        if reason == "toolUse" {
            assert!(matches!(&prefix[..], [ChatStreamEvent::ToolCall { call }]
                if call.id == "call_1" && call.arguments == content["arguments"]));
        }
        let terminal = json!({
            "type":"done", "reason":reason,
            "message":{
                "role":"assistant", "content":[content], "api":"pi-messages",
                "provider":"radius", "model":"fixture-model", "stopReason":reason,
                "timestamp":1720000000000_u64,
                "usage":{
                    "input":123, "output":17, "cacheRead":64, "cacheWrite":32,
                    "totalTokens":236,
                    "cost":{"input":0.000123,"output":0.000085,"cacheRead":0.0000064,"cacheWrite":0.00004,"total":0.0002544}
                }
            }
        });
        let events = parser.push(&format!("data: {terminal}\n\n")).unwrap();
        assert_eq!(
            events,
            vec![
                ChatStreamEvent::Usage {
                    input_tokens: Some(219),
                    output_tokens: Some(17),
                    cache_read_tokens: Some(64),
                    cache_write_tokens: Some(32),
                },
                ChatStreamEvent::Finish { reason: finish },
            ]
        );
        for event in events.into_iter().chain(parser.finish().unwrap()) {
            framing.observe(&event);
        }
        assert!(
            framing.successful(),
            "the terminal {reason} must complete the turn"
        );
    }
}

#[test]
fn anthropic_stop_sequence_succeeds_without_reclassifying_cutoffs_or_failures() {
    for (wire_reason, reason) in [
        ("stop_sequence", FinishReason::Stop),
        ("end_turn", FinishReason::Stop),
        ("max_tokens", FinishReason::Length),
        ("content_filter", FinishReason::ContentFilter),
        ("error", FinishReason::Error),
        ("pause_turn", FinishReason::Unknown),
    ] {
        let mut parser = ProtocolStreamParser::new(ModelProtocol::AnthropicMessages, vec![]);
        let terminal = json!({
            "type":"message_delta",
            "delta":{"stop_reason":wire_reason,"stop_sequence":"__END__"},
            "usage":{"output_tokens":17}
        });
        let events = parser.push(&format!("data: {terminal}\n\n")).unwrap();
        assert_eq!(
            events,
            vec![
                ChatStreamEvent::Usage {
                    input_tokens: None,
                    output_tokens: Some(17),
                    cache_read_tokens: None,
                    cache_write_tokens: None,
                },
                ChatStreamEvent::Finish {
                    reason: reason.clone()
                },
            ]
        );
        assert_eq!(
            completes_turn(Some(&reason), 0),
            wire_reason == "stop_sequence" || wire_reason == "end_turn",
        );
    }
}

#[test]
fn parses_openai_finish_reason() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
    let events = parser
        .push("data: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n")
        .unwrap();
    assert_eq!(
        events,
        vec![ChatStreamEvent::Finish {
            reason: FinishReason::Stop,
        }]
    );
}

#[test]
fn truncated_openai_stream_surfaces_observed_calls_but_has_no_terminal_event() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
    let events = parser
        .push("data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_1\",\"function\":{\"name\":\"write_file\",\"arguments\":\"{\\\"path\\\":\\\"proof\\\"}\"}}]},\"finish_reason\":null}]}\n\n")
        .unwrap();
    assert!(events.is_empty());
    let final_events = parser.finish().unwrap();
    assert!(final_events
        .iter()
        .any(|event| matches!(event, ChatStreamEvent::ToolCallStart { .. })));
    assert!(
        final_events
            .iter()
            .any(|event| matches!(event, ChatStreamEvent::ToolCall { .. })),
        "the observed call is surfaced for honest reconciliation: {final_events:?}"
    );
    assert!(
        final_events.iter().all(|event| !matches!(
            event,
            ChatStreamEvent::Done | ChatStreamEvent::Finish { .. }
        )),
        "EOF must not synthesize a terminal event: {final_events:?}"
    );
}

#[test]
fn parses_openai_reported_usage_without_a_choice_delta() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
    let events = parser
        .push("data: {\"choices\":[],\"usage\":{\"prompt_tokens\":321,\"completion_tokens\":45,\"prompt_tokens_details\":{\"cached_tokens\":120}}}\n\n")
        .unwrap();
    assert_eq!(
        events,
        vec![ChatStreamEvent::Usage {
            input_tokens: Some(321),
            output_tokens: Some(45),
            cache_read_tokens: Some(120),
            cache_write_tokens: None,
        }]
    );
}

#[test]
fn parses_anthropic_thinking_delta() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::AnthropicMessages, vec![]);
    parser
        .push("data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"thinking\",\"thinking\":\"\"}}\n\n")
        .unwrap();
    let events = parser.push("data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"thinking_delta\",\"thinking\":\"checking\"}}\n\n").unwrap();
    assert_eq!(
        events,
        vec![ChatStreamEvent::ThinkingDelta {
            text: "checking".into()
        }]
    );
    let event = "data: {\"type\":\"content_block_delta\",\"index\":0,\"delta\":{\"type\":\"text_delta\",\"text\":\"wrong block\"}}\n\n";
    assert!(parser
        .push(event)
        .unwrap_err()
        .to_string()
        .contains("does not match"));
    assert!(parser.finish().unwrap().is_empty());
}

#[test]
fn emits_incremental_response_tool_call_events_before_the_final_call() {
    let tool = ToolDefinition {
        name: "provider__search".into(),
        description: "Search".into(),
        parameters: json!({"type":"object","properties":{"q":{"type":"string"}}}),
    };
    let wire_name = tool.name.clone();
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiResponses, vec![tool]);
    let start = parser
        .push(&format!(
            "data: {{\"type\":\"response.output_item.added\",\"output_index\":0,\"item\":{{\"type\":\"function_call\",\"id\":\"fc_1\",\"call_id\":\"call_1\",\"name\":\"{wire_name}\"}}}}\n\n"
        ))
        .unwrap();
    assert_eq!(
        start,
        vec![ChatStreamEvent::ToolCallStart {
            id: "call_1|fc_1".into(),
            name: "provider__search".into(),
        }]
    );
    let delta = parser
        .push("data: {\"type\":\"response.function_call_arguments.delta\",\"output_index\":0,\"delta\":\"{\\\"q\\\":\\\"rust\\\"}\"}\n\n")
        .unwrap();
    assert_eq!(
        delta,
        vec![ChatStreamEvent::ToolCallArgumentsDelta {
            id: "call_1|fc_1".into(),
            delta: "{\"q\":\"rust\"}".into(),
        }]
    );
    let final_events = parser.finish().unwrap();
    assert!(matches!(
        &final_events[0],
        ChatStreamEvent::ToolCall { call }
            if call.id == "call_1|fc_1"
                && call.name == "provider__search"
                && call.arguments == json!({"q":"rust"})
    ));
}

#[test]
fn parses_responses_failure_as_error_finish() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiResponses, vec![]);
    let events = parser
        .push("data: {\"type\":\"response.failed\",\"response\":{\"error\":{\"message\":\"bad request\"}}}\n\n")
        .unwrap();
    assert_eq!(
        events,
        vec![
            ChatStreamEvent::Error {
                message: "bad request".into(),
                retryable: false,
            },
            ChatStreamEvent::Finish {
                reason: FinishReason::Error,
            }
        ]
    );
}

#[test]
fn a_responses_done_is_a_clean_stop_only_when_its_status_is_completed() {
    let finish = |response: Value| {
        let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiResponses, vec![]);
        let line = json!({"type": "response.done", "response": response});
        parser.push(&format!("data: {line}\n\n"))
    };
    let stop = vec![ChatStreamEvent::Finish {
        reason: FinishReason::Stop,
    }];
    assert_eq!(finish(json!({"status": "completed"})).unwrap(), stop);
    assert!(finish(json!({})).is_err(), "a missing status is not a stop");
    assert_eq!(
        finish(json!({
            "status": "incomplete",
            "incomplete_details": {"reason": "max_output_tokens"}
        }))
        .unwrap(),
        vec![ChatStreamEvent::Finish {
            reason: FinishReason::Length
        }]
    );
    assert_eq!(
        finish(json!({"status": "failed", "error": {"message": "overloaded"}})).unwrap(),
        vec![
            ChatStreamEvent::Error {
                message: "overloaded".into(),
                retryable: false,
            },
            ChatStreamEvent::Finish {
                reason: FinishReason::Error,
            }
        ]
    );
    assert!(matches!(
        finish(json!({"status": "cancelled"})).unwrap().last(),
        Some(ChatStreamEvent::Finish {
            reason: FinishReason::Error
        })
    ));
}

#[test]
fn parses_responses_reasoning_summary_delta() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiResponses, vec![]);
    let events = parser
        .push(
            "data: {\"type\":\"response.reasoning_summary_text.delta\",\"delta\":\"checking\"}\n\n",
        )
        .unwrap();
    assert_eq!(
        events,
        vec![ChatStreamEvent::ThinkingDelta {
            text: "checking".into()
        }]
    );
}

#[test]
fn unfinished_stream_line_is_refused_at_the_bound() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
    assert!(parser.push(&"x".repeat(MAX_STREAM_LINE_BYTES)).is_ok());
    assert!(parser.push("x").is_err());
}

#[test]
fn pv2c_structured_reasoning_survives_scoped_tool_continuation() {
    let model = reasoning_model(vec![]);
    let mut parser = ProtocolStreamParser::new(model.protocol, vec![]);
    let details = json!([
        {"type":"reasoning.text","text":"public","signature":"signed","index":0},
        {"type":"reasoning.encrypted","data":"private","index":1}
    ]);
    parser
        .push(&format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"reasoning_details":details}}]})
        ))
        .unwrap();
    let items = parser
        .finish()
        .unwrap()
        .into_iter()
        .find_map(|event| match event {
            ChatStreamEvent::NativeReplay { items, .. } => Some(items),
            _ => None,
        })
        .expect("structured native reasoning");
    let mut message = ChatMessage::text(ChatRole::Assistant, "");
    message.tool_calls.push(ToolCall {
        id: "call".into(),
        name: "read".into(),
        arguments: json!({}),
    });
    message.native = Some(kanto_contracts::providers::wire::NativeReplay {
        protocol: model.protocol,
        endpoint: model.endpoint.clone(),
        scope: "account".into(),
        model_id: model.id.clone(),
        items,
        checkpoint: None,
    });
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.provider_id = "openrouter".into();
    request.cache_key = Some("account".into());
    request.messages =
        vec![serde_json::from_value(serde_json::to_value(message).unwrap()).unwrap()];
    let mut result = ChatMessage::text(ChatRole::Tool, "done");
    result.tool_call_id = Some("call".into());
    request.messages.push(result);
    assert_eq!(
        body_for_model(&model, &request, "", false).unwrap()["messages"][0]["reasoning_details"],
        details
    );
    for changed in ["account", "model", "endpoint"] {
        let mut other = request.clone();
        let mut target = model.clone();
        match changed {
            "account" => other.cache_key = Some("other".into()),
            "model" => other.model_id = "other".into(),
            _ => target.endpoint.push_str("/other"),
        }
        assert!(
            body_for_model(&target, &other, "", false).unwrap()["messages"][0]
                .get("reasoning_details")
                .is_none()
        );
    }
}

#[test]
fn pv2c_scalar_reasoning_replays_the_received_field_on_compatible_routes() {
    let model = reasoning_model(vec![]);
    for provider in ["moonshotai", "nvidia", "custom", "opencode-go"] {
        let mut message = ChatMessage::text(ChatRole::Assistant, "answer");
        message.native = Some(kanto_contracts::providers::wire::NativeReplay {
            protocol: model.protocol,
            endpoint: model.endpoint.clone(),
            scope: "account".into(),
            model_id: model.id.clone(),
            items: vec![json!({"type":"reasoning_content","text":"thinking"})],
            checkpoint: None,
        });
        let mut request = reasoning_request(ThinkingVariant::Default);
        request.provider_id = provider.into();
        request.cache_key = Some("account".into());
        request.messages = vec![message];
        assert_eq!(
            body_for_model(&model, &request, "", false).unwrap()["messages"][0]
                ["reasoning_content"],
            "thinking",
            "{provider}"
        );
    }
}

#[test]
fn pv2c_openrouter_effort_is_nested_including_off() {
    use crate::providers::adapter::ProviderAdapter;
    let model = reasoning_model(vec![ThinkingVariant::High, ThinkingVariant::None]);
    for (variant, expected) in [
        (ThinkingVariant::High, "high"),
        (ThinkingVariant::None, "none"),
    ] {
        let mut request = reasoning_request(variant);
        request.provider_id = "openrouter".into();
        let body = crate::providers::adapters::openrouter::ADAPTER
            .prepare_request(&model, &request, false)
            .unwrap()
            .body;
        assert_eq!(body["reasoning"]["effort"], expected);
        assert!(body.get("reasoning_effort").is_none());
    }
}

#[test]
fn pv2c_reasoning_details_display_only_public_text_in_stream_and_completion() {
    let details = json!([
        {"type":"reasoning.summary","summary":"summary"},
        {"type":"reasoning.text","text":"public","signature":"secret"},
        {"type":"reasoning.encrypted","data":"private"}
    ]);
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
    let events = parser
        .push(&format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":{"reasoning_details":details}}]})
        ))
        .unwrap();
    let visible = events
        .iter()
        .filter_map(|e| match e {
            ChatStreamEvent::ThinkingDelta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert_eq!(visible, "summarypublic");
    let response = normalize_response(ModelProtocol::OpenAiCompatible, &json!({"choices":[{"message":{"content":"answer","reasoning_details":details},"finish_reason":"stop"}]}), &[]).unwrap();
    assert_eq!(response.reasoning, visible);
}

#[test]
fn pv2c_reasoning_text_uses_first_nonempty_field_and_survives_reload() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
    let delta = json!({"reasoning_content":"","reasoning":"","reasoning_text":"thought"});
    let mut events = parser
        .push(&format!(
            "data: {}\n\n",
            json!({"choices":[{"delta":delta}]})
        ))
        .unwrap();
    events.extend(parser.finish().unwrap());
    assert!(events
        .iter()
        .any(|e| matches!(e, ChatStreamEvent::ThinkingDelta {text} if text == "thought")));
    assert!(events.iter().any(|e| matches!(e, ChatStreamEvent::NativeReplay {items, ..} if items == &vec![json!({"type":"reasoning_text","text":"thought"})])));
    let response = normalize_response(ModelProtocol::OpenAiCompatible, &json!({"choices":[{"message":{"content":"answer","reasoning_text":"thought"},"finish_reason":"stop"}]}), &[]).unwrap();
    assert_eq!(response.reasoning, "thought");
    let items = events
        .into_iter()
        .find_map(|e| match e {
            ChatStreamEvent::NativeReplay { items, .. } => Some(items),
            _ => None,
        })
        .unwrap();
    let model = reasoning_model(vec![]);
    let mut message = ChatMessage::text(ChatRole::Assistant, "answer");
    message.native = Some(kanto_contracts::providers::wire::NativeReplay {
        protocol: model.protocol,
        endpoint: model.endpoint.clone(),
        scope: "account".into(),
        model_id: model.id.clone(),
        items,
        checkpoint: None,
    });
    let mut request = reasoning_request(ThinkingVariant::Default);
    request.provider_id = "custom".into();
    request.cache_key = Some("account".into());
    request.messages =
        vec![serde_json::from_value(serde_json::to_value(message).unwrap()).unwrap()];
    assert_eq!(
        body_for_model(&model, &request, "", false).unwrap()["messages"][0]["reasoning_text"],
        "thought"
    );
    let response = normalize_response(ModelProtocol::OpenAiCompatible, &json!({"choices":[{"message":{"content":"answer","reasoning_content":"once","reasoning":"once","reasoning_text":"once"}}]}), &[]).unwrap();
    assert_eq!(response.reasoning, "once");
}

#[test]
fn pv2c_structured_reasoning_merges_public_fragments_but_not_encrypted_entries() {
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiCompatible, vec![]);
    for details in [
        json!([{"type":"reasoning.text","text":"a","id":"r","index":0}]),
        json!([{"type":"reasoning.text","text":"b","signature":"signed","index":0}]),
        json!([{"type":"reasoning.encrypted","data":"x","index":1},{"type":"reasoning.encrypted","data":"y","index":1}]),
    ] {
        parser
            .push(&format!(
                "data: {}\n\n",
                json!({"choices":[{"delta":{"reasoning_details":details}}]})
            ))
            .unwrap();
    }
    let items = parser
        .finish()
        .unwrap()
        .into_iter()
        .find_map(|event| match event {
            ChatStreamEvent::NativeReplay { items, .. } => Some(items),
            _ => None,
        })
        .unwrap();
    assert_eq!(
        items[0]["details"],
        json!([
            {"type":"reasoning.text","text":"ab","id":"r","signature":"signed","index":0},
            {"type":"reasoning.encrypted","data":"x","index":1},{"type":"reasoning.encrypted","data":"y","index":1}
        ])
    );
    let oversized = vec![
        json!({"type":"reasoning_details","details":[{"type":"reasoning.encrypted","data":"x".repeat(4*1024*1024)}]}),
    ];
    assert!(super::replay::validate(ModelProtocol::OpenAiCompatible, &oversized).is_err());
}

#[test]
fn pv2c_toggle_is_not_an_effort_variant() {
    let caps = crate::providers::discovery::capabilities_from_metadata(
        &json!({"reasoning":true,"reasoning_options":[{"type":"toggle"}]}),
        ModelProtocol::OpenAiCompatible,
    );
    assert!(caps.reasoning.value().unwrap().variants.is_empty());
}

#[test]
fn pv2c_opus45_keeps_effort_with_manual_thinking() {
    use crate::providers::adapter::ProviderAdapter;
    let mut model = reasoning_model(vec![ThinkingVariant::High]);
    model.id = "claude-opus-4-5".into();
    model.protocol = ModelProtocol::AnthropicMessages;
    model.capabilities.max_output_tokens =
        kanto_contracts::providers::catalog::CapabilityStatus::available(4096);
    let mut request = reasoning_request(ThinkingVariant::High);
    request.provider_id = "claude".into();
    request.model_id = model.id.clone();
    let body = crate::providers::adapters::claude::api_key::ADAPTER
        .prepare_request(&model, &request, false)
        .unwrap()
        .body;
    assert_eq!(
        body["thinking"],
        json!({"type":"enabled","budget_tokens":4095})
    );
    assert_eq!(body["output_config"]["effort"], "high");
}
