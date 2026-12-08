use super::*;
use serde_json::json;
use crate::providers::{adapters::find_adapter, Model, ModelProtocol};

fn parser(method: &str) -> Box<dyn ProviderStreamParser> {
    find_adapter("google", method).unwrap().stream_parser(
        &Model {
            id: "gemini-fixture".into(),
            name: "Fixture".into(),
            endpoint: "https://example.com".into(),
            protocol: ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![],
            capabilities: Default::default(),
            metadata: Value::Null,
        },
        vec![],
    )
}

#[test]
fn all_gemini_routes_decode_the_same_split_frames_and_reject_malformed_json() {
    let mut expected = None;
    for (method, wrapped) in [
        ("api_key", false),
        ("gemini_signin", true),
        ("antigravity_signin", true),
    ] {
        let mut stream = parser(method);
        let response = json!({"usageMetadata":{"promptTokenCount":7,"candidatesTokenCount":3,"thoughtsTokenCount":2},
            "candidates":[{"content":{"parts":[{"text":"考える","thought":true},{"text":"answer"},
                {"functionCall":{"id":"call-1","name":"read_file"}}]},"finishReason":"STOP"}]});
        let raw = if wrapped {
            json!({"response":response})
        } else {
            response
        };
        let frame = format!("data: {raw}\r\n");
        let split = frame.find("answer").unwrap() + 3;
        assert!(stream.push(&frame[..split]).unwrap().is_empty());
        assert!(stream.push(&frame[split..]).unwrap().is_empty());
        let mut events = stream.push("\r\n").unwrap();
        events.extend(stream.finish().unwrap());
        assert!(events.iter().any(|event| matches!(event, ChatStreamEvent::ToolCall { call } if call.arguments == json!({}))));
        assert!(events.iter().any(|event| matches!(
            event,
            ChatStreamEvent::Usage {
                output_tokens: Some(5),
                ..
            }
        )));
        assert!(events.iter().any(
            |event| matches!(event, ChatStreamEvent::ThinkingDelta { text } if text == "考える")
        ));
        if let Some(expected) = &expected {
            assert_eq!(&events, expected);
        } else {
            expected = Some(events);
        }
        let mut invalid = parser(method);
        assert!(invalid.push("data: {bad json}\n\n").is_err());
        let mut unfinished = parser(method);
        assert!(unfinished.push(&frame).unwrap().is_empty());
        assert!(unfinished.finish().unwrap().is_empty());

        let bound = crate::providers::protocols::MAX_REPORTED_TOKENS;
        let usage = json!({"usageMetadata":{
            "promptTokenCount":bound + 1,"cachedContentTokenCount":bound + 1,
            "candidatesTokenCount":bound,"thoughtsTokenCount":1
        }});
        let usage = if wrapped {
            json!({"response":usage})
        } else {
            usage
        };
        assert_eq!(
            parser(method).push(&format!("data: {usage}\n\n")).unwrap(),
            vec![ChatStreamEvent::Usage {
                input_tokens: None,
                output_tokens: None,
                cache_read_tokens: None,
                cache_write_tokens: None,
            }]
        );
    }
}

#[test]
fn invalid_gemini_tool_name_keeps_public_text_but_ends_the_stream() {
    let mut parser = GeminiStreamParser::default();
    let frame = json!({"candidates":[{"content":{"parts":[
        {"functionCall":{"name":"invalid.name"},"thoughtSignature":"private"},
        {"text":"public text"}
    ]},"finishReason":"STOP"}]});
    let events = parser.push(&format!("data: {frame}\n\n")).unwrap();
    assert!(matches!(
        events.as_slice(),
        [ChatStreamEvent::Delta { text }, ChatStreamEvent::Error { .. }] if text == "public text"
    ));
    assert!(parser.finish().unwrap().is_empty());
}
