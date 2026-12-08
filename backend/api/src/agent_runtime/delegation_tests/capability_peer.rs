//! cfg(test) disposable peer: pinned configured decoder + implemented choices.
//! Native child/task/effect authority and all original assertions stay upstream.
use super::{json, tool, Value};
use kanto_contracts::providers::{
    catalog::ModelProtocol,
    metadata::Model,
    wire::{
        ChatMessage, ChatRequest, ChatRole, ChatStreamEvent, FinishReason, ToolCall, ToolChoice,
    },
};

pub(super) fn descriptor() -> Value {
    json!({"id":"child-fixture","limit":{"context":100000,"output":1000},
        "modalities":{"input":["text"],"output":["text"]},"tool_call":true,"reasoning":false,
        "capabilities":{"supports":{"tool_choice":true}}})
}

pub(super) fn stream(delta: Value, finish: &str) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":delta,"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{},"finish_reason":finish}]})
    )
}

/// Only the peer's real implemented operations are selectable. Do not claim a
/// verification tool the native registry lacks or emit empty args for unknowns.
pub(super) fn forced_call(body: &Value) -> Option<(Value, &'static str)> {
    let name = match &body["tool_choice"] {
        Value::Null => return None,
        Value::String(choice) if choice == "auto" || choice == "none" => return None,
        Value::String(choice) if choice == "required" => "file_read",
        Value::Object(_) => {
            assert_eq!(body["tool_choice"]["type"], "function");
            body.pointer("/tool_choice/function/name")
                .and_then(Value::as_str)
                .unwrap()
        }
        _ => panic!("peer received an unimplemented tool-choice shape"),
    };
    let definition = body["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["function"]["name"] == name)
        .expect("forced tool must actually be declared");
    let arguments = match name {
        "file_read" => {
            let results = body["messages"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|m| m["role"] == "tool")
                .count();
            json!({"path":if results >= 2 { "proof.txt" } else { "input.txt" }})
        }
        "file_patch" => {
            json!({"patch":"*** Begin Patch\n*** Add File: proof.txt\n+verified fixture marker\n*** End Patch"})
        }
        "subagent_start" => {
            let agent = definition
                .pointer("/function/parameters/properties/agent_id/enum/0")
                .and_then(Value::as_str)
                .unwrap();
            json!({"agent_id":agent,"task":"Read input.txt, write proof.txt and read back the result to verify it."})
        }
        _ => panic!("forced tool has no implemented peer assignment"),
    };
    Some(tool("forced-original", name, arguments))
}

/// Called with the actual account catalog returned by resolve_runtimes, not a
/// caller-constructed Model or a metadata boolean patched after decoding.
pub(super) fn assert_decoded(model: &Model) {
    assert_eq!(model.id, "child-fixture");
    assert_eq!(model.protocol, ModelProtocol::OpenAiCompatible);
    assert_eq!(model.capabilities.context_window.value(), Some(&100000));
    assert_eq!(model.capabilities.max_output_tokens.value(), Some(&1000));
    assert!(model.capabilities.max_input_tokens.value().is_none());
    assert_eq!(
        model.capabilities.input_modalities.value().unwrap(),
        &["text"]
    );
    assert_eq!(
        model.capabilities.output_modalities.value().unwrap(),
        &["text"]
    );
    assert!(!model.capabilities.reasoning.value().unwrap().supported);
    assert!(model.capabilities.speed.value().is_none());
    assert!(model.supports_forced_tool_choice);
    assert_eq!(model.metadata["tool_call"], true);
    let adapter = kanto_runtime::providers::adapters::find_adapter("custom", "").unwrap();
    let definition = kanto_runtime::tools::registry::builtin_tools()
        .iter()
        .find(|t| t.name == "file_read")
        .unwrap()
        .clone();
    for choice in [ToolChoice::Required, ToolChoice::Tool("file_read".into())] {
        let mut messages = vec![ChatMessage::text(
            ChatRole::User,
            "Read the fixture input through the declared tool.",
        )];
        let expected_path = if matches!(&choice, ToolChoice::Tool(_)) {
            for (id, path) in [("prior-input", "input.txt"), ("prior-proof", "proof.txt")] {
                let mut call = ChatMessage::text(ChatRole::Assistant, "");
                call.tool_calls.push(ToolCall {
                    id: id.into(),
                    name: "file_read".into(),
                    arguments: json!({"path":path}),
                });
                messages.push(call);
                let mut result = ChatMessage::text(ChatRole::Tool, "fixture marker");
                result.tool_call_id = Some(id.into());
                result.tool_name = Some("file_read".into());
                messages.push(result);
            }
            "proof.txt"
        } else {
            "input.txt"
        };
        let request = ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_call: None,
            realtime_text_only: false,
            provider_id: "custom".into(),
            model_id: model.id.clone(),
            account_id: Some("fixture-account".into()),
            api_key: String::new(),
            messages,
            thinking_variant: None,
            speed_variant: None,
            tools: vec![definition.clone()],
            tool_choice: choice.clone(),
        };
        let body = adapter.prepare_request(model, &request, true).unwrap().body;
        match choice {
            ToolChoice::Required => assert_eq!(body["tool_choice"], "required"),
            ToolChoice::Tool(_) => assert_eq!(
                body["tool_choice"],
                json!({"type":"function","function":{"name":"file_read"}})
            ),
            _ => unreachable!(),
        }
        let (delta, finish) = forced_call(&body).unwrap();
        let mut parser = adapter.stream_parser(model, request.tools);
        let mut events = parser.push(&stream(delta, finish)).unwrap();
        events.extend(parser.finish().unwrap());
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, ChatStreamEvent::ToolCall { call }
            if call.name == "file_read" && call.arguments == json!({"path":expected_path})))
                .count(),
            1
        );
        assert!(events.iter().any(|e| matches!(
            e,
            ChatStreamEvent::Finish {
                reason: FinishReason::ToolCalls
            }
        )));
    }
}

#[test]
fn forced_choice_remains_a_current_turn_constraint_after_prior_tool_results() {
    let body = json!({"tool_choice":{"type":"function","function":{"name":"file_read"}},
        "tools":[{"type":"function","function":{"name":"file_read"}}],
        "messages":[{"role":"tool","content":"read"},{"role":"tool","content":"written"}]});
    let (delta, finish) = forced_call(&body).unwrap();
    assert_eq!(finish, "tool_calls");
    let arguments: Value = serde_json::from_str(
        delta
            .pointer("/tool_calls/0/function/arguments")
            .and_then(Value::as_str)
            .unwrap(),
    )
    .unwrap();
    assert_eq!(arguments, json!({"path":"proof.txt"}));
    let mut automatic = body;
    automatic["tool_choice"] = json!("auto");
    assert!(
        forced_call(&automatic).is_none(),
        "ordinary original read/write/verify sequencing stays authoritative"
    );
}

#[test]
#[should_panic(expected = "forced tool has no implemented peer assignment")]
fn unimplemented_forced_verification_is_not_fake_supported() {
    let body = json!({"tool_choice":{"type":"function","function":{"name":"nonexistent_verifier"}},
        "tools":[{"function":{"name":"nonexistent_verifier"}}],"messages":[]});
    forced_call(&body);
}
