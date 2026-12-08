//! Payload assertions exercise the same adapter preparation used by inference.
use super::*;
use kanto_contracts::providers::catalog::{CapabilityStatus, ModelCapabilities};

fn prepare(
    request: &ChatRequest,
    stream: bool,
) -> anyhow::Result<crate::providers::adapter::PreparedRequest> {
    let (protocol, forced) = match request.model_id.as_str() {
        "kimi-k2.6" => (ModelProtocol::OpenAiCompatible, false),
        "glm-5.1" => (ModelProtocol::OpenAiCompatible, true),
        "minimax-m2.7" => (ModelProtocol::AnthropicMessages, true),
        "qwen3.5-plus" => (ModelProtocol::AlibabaChatCompletions, true),
        _ => panic!("unknown fixture"),
    };
    let model = Model {
        name: request.model_id.clone(),
        id: request.model_id.clone(),
        endpoint: "https://provider.test/v1/chat".into(),
        protocol,
        thinking_variants: vec![ThinkingVariant::Default],
        supports_forced_tool_choice: forced,
        operations: vec![kanto_contracts::providers::operations::ProviderOperation::Conversation],
        capabilities: ModelCapabilities {
            max_output_tokens: CapabilityStatus::available(64_000),
            ..Default::default()
        },
        metadata: Value::Null,
    };
    crate::providers::adapters::find_adapter(&request.provider_id, "")
        .unwrap()
        .prepare_request(&model, request, stream)
}

#[test]
fn builds_openai_compatible_payload() {
    let request = smoke_request("kimi-k2.6");
    let prepared = prepare(&request, false).unwrap();
    assert_eq!(prepared.body["model"], "kimi-k2.6");
    assert_eq!(prepared.body["messages"][0]["role"], "system");
    assert_eq!(prepared.body["messages"][1]["role"], "user");
    assert_eq!(prepared.body["stream"], false);
    assert!(prepared.body.get("max_tokens").is_none());
}

#[test]
fn builds_openai_tool_payload_with_named_choice() {
    let request = tool_request("glm-5.1");
    let prepared = prepare(&request, false).unwrap();
    assert_eq!(prepared.body["tools"][0]["type"], "function");
    assert_eq!(
        prepared.body["tools"][0]["function"]["name"],
        "inspect_repo"
    );
    assert_eq!(
        prepared.body["tool_choice"]["function"]["name"],
        "inspect_repo"
    );
}

#[test]
fn rejects_forced_tool_choice_for_models_that_do_not_support_it() {
    for choice in [
        ToolChoice::Required,
        ToolChoice::Tool("inspect_repo".into()),
    ] {
        let mut request = tool_request("kimi-k2.6");
        request.tool_choice = choice;
        for stream in [false, true] {
            let error = prepare(&request, stream).unwrap_err();
            assert!(error
                .to_string()
                .contains("does not support required or named tool choice"));
        }
    }
}

#[test]
fn builds_anthropic_messages_payload() {
    let request = smoke_request("minimax-m2.7");
    let prepared = prepare(&request, false).unwrap();
    assert_eq!(prepared.body["model"], "minimax-m2.7");
    assert_eq!(prepared.body["system"], "Answer tersely.");
    assert_eq!(prepared.body["messages"][0]["role"], "user");
    assert_eq!(prepared.body["stream"], false);
    assert_eq!(prepared.body["max_tokens"], 64_000);
}

#[test]
fn builds_anthropic_tool_payload_with_named_choice() {
    let request = tool_request("minimax-m2.7");
    let prepared = prepare(&request, false).unwrap();
    assert_eq!(prepared.body["tools"][0]["name"], "inspect_repo");
    assert_eq!(prepared.body["tool_choice"]["type"], "tool");
    assert_eq!(prepared.body["tool_choice"]["name"], "inspect_repo");
}

#[test]
fn builds_alibaba_payload() {
    let request = smoke_request("qwen3.5-plus");
    let prepared = prepare(&request, false).unwrap();
    assert_eq!(prepared.body["model"], "qwen3.5-plus");
    assert_eq!(prepared.body["messages"][1]["content"], "Say ok.");
}

fn smoke_request(model_id: &str) -> ChatRequest {
    ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "opencode-go".to_owned(),
        model_id: model_id.to_owned(),
        account_id: None,
        api_key: "sk-test".to_owned(),
        thinking_variant: None,
        speed_variant: None,
        tools: Vec::new(),
        tool_choice: ToolChoice::Auto,
        messages: vec![
            ChatMessage::text(ChatRole::System, "Answer tersely."),
            ChatMessage::text(ChatRole::User, "Say ok."),
        ],
    }
}

fn tool_request(model_id: &str) -> ChatRequest {
    ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "opencode-go".to_owned(),
        model_id: model_id.to_owned(),
        account_id: None,
        api_key: "sk-test".to_owned(),
        thinking_variant: None,
        speed_variant: None,
        tools: vec![inspect_repo_tool()],
        tool_choice: ToolChoice::Tool("inspect_repo".to_owned()),
        messages: vec![ChatMessage::text(
            ChatRole::User,
            "Inspect src with depth 2.",
        )],
    }
}

fn inspect_repo_tool() -> ToolDefinition {
    ToolDefinition {
        name: "inspect_repo".to_owned(),
        description: "Inspect a repository path before editing.".to_owned(),
        parameters: json!({
            "type": "object",
            "additionalProperties": false,
            "properties": {
                "path": { "type": "string" },
                "depth": { "type": "integer" },
                "include_hidden": { "type": "boolean" },
                "focus": { "type": "array", "items": { "type": "string" } }
            },
            "required": ["path", "depth", "include_hidden", "focus"]
        }),
    }
}
