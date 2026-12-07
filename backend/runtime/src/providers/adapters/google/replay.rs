//! Gemini assistant parts include opaque signatures needed for the next tool turn.
use crate::providers::wire::{ChatMessage, ChatRequest, ChatRole, ChatStreamEvent};
use kanto_contracts::providers::metadata::Model;
use serde_json::{json, Value};

const MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Default)]
pub(crate) struct Capture {
    parts: Vec<Value>,
    bytes: usize,
}

impl Capture {
    pub(crate) fn push(&mut self, parts: &[Value]) -> anyhow::Result<()> {
        let size = serde_json::to_vec(parts)?.len();
        anyhow::ensure!(
            self.bytes.saturating_add(size) <= MAX_BYTES
                && self.parts.len().saturating_add(parts.len()) <= 1024,
            "Gemini replay exceeds its size limit"
        );
        self.bytes += size;
        self.parts.extend_from_slice(parts);
        Ok(())
    }

    pub(crate) fn finish(&mut self) -> Option<ChatStreamEvent> {
        let parts = std::mem::take(&mut self.parts);
        parts
            .iter()
            .any(|part| part.get("thoughtSignature").is_some())
            .then(|| ChatStreamEvent::NativeReplay {
                protocol: super::super::ModelProtocol::OpenAiCompatible,
                items: vec![json!({"type":"gemini_parts", "parts":parts})],
            })
    }
}

/// Trim an interrupted exchange without changing any retained signed part.
pub(in crate::providers) fn retain_paired_calls(items: &mut [Value], paired: &[bool]) {
    let [item] = items else {
        return;
    };
    if item["type"] != "gemini_parts" {
        return;
    }
    let Some(parts) = item.get_mut("parts").and_then(Value::as_array_mut) else {
        return;
    };
    if parts
        .iter()
        .filter(|part| part.get("functionCall").is_some())
        .count()
        != paired.len()
    {
        return;
    }
    // The portable calls were captured in part order, even for parts with no ID.
    let mut paired = paired.iter().copied();
    parts.retain(|part| part.get("functionCall").is_none() || paired.next() == Some(true));
}

pub(super) fn parts(
    message: &ChatMessage,
    request: &ChatRequest,
    model: &Model,
) -> anyhow::Result<Option<Vec<Value>>> {
    let Some(native) = message.native.as_ref().filter(|native| {
        message.role == ChatRole::Assistant
            && native.protocol == model.protocol
            && native.endpoint == model.endpoint
            && native.model_id == request.model_id
            && request.cache_key.as_deref() == Some(native.scope.as_str())
    }) else {
        return Ok(None);
    };
    anyhow::ensure!(
        native.items.len() == 1 && native.items[0]["type"] == "gemini_parts",
        "Unsupported Gemini replay"
    );
    let parts = native.items[0]["parts"]
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Invalid Gemini replay"))?;
    anyhow::ensure!(
        parts.len() <= 1024 && serde_json::to_vec(parts)?.len() <= MAX_BYTES,
        "Gemini replay exceeds its size limit"
    );
    let text: String = parts
        .iter()
        .filter(|part| part["thought"] != true)
        .filter_map(|part| part["text"].as_str())
        .collect();
    anyhow::ensure!(text == message.content, "Gemini replay answer changed");
    let calls: Vec<_> = parts
        .iter()
        .filter_map(|part| part.get("functionCall"))
        .collect();
    anyhow::ensure!(
        calls.len() == message.tool_calls.len(),
        "Gemini replay tool calls changed"
    );
    for (original, call) in calls.iter().zip(&message.tool_calls) {
        anyhow::ensure!(
            original["name"].as_str() == Some(call.name.as_str())
                && original.get("args").map_or_else(
                    || call.arguments.as_object().is_some_and(|args| args.is_empty()),
                    |args| args == &call.arguments,
                ),
            "Gemini replay tool call changed"
        );
        if let Some(id) = original.get("id").and_then(Value::as_str) {
            anyhow::ensure!(id == call.id, "Gemini replay tool identity changed");
        }
    }
    Ok(Some(parts.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::wire::{NativeReplay, ToolChoice};
    use crate::providers::{ModelProtocol, ProviderAdapter, ThinkingVariant};

    #[test]
    fn signed_parts_survive_all_gemini_transports_reload_and_scoped_continuation() {
        let model = Model {
            name: "Gemini".into(),
            id: "gemini-test".into(),
            endpoint: "https://provider.test/models/gemini-test:generateContent".into(),
            protocol: ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![ThinkingVariant::Default],
            supports_forced_tool_choice: false,
            operations: vec![
                kanto_contracts::providers::operations::ProviderOperation::Conversation,
            ],
            capabilities: Default::default(),
            metadata: Value::Null,
        };
        let original = vec![
            json!({"text":"Checking"}),
            json!({"functionCall":{"name":"read_file", "args":{"path":"a"}}, "thoughtSignature":"private-signature-a"}),
            json!({"functionCall":{"id":"upstream-b", "name":"read_file", "args":{"path":"b"}}, "thoughtSignature":"private-signature-b"}),
        ];
        let frame = json!({"candidates":[{"content":{"parts":original}, "finishReason":"STOP"}]});
        let adapters: [&dyn ProviderAdapter; 3] = [
            &super::super::ADAPTER,
            &super::super::gemini_signin::ADAPTER,
            &super::super::antigravity_signin::ADAPTER,
        ];
        for (index, adapter) in adapters.into_iter().enumerate() {
            let mut parser = adapter.stream_parser(&model, vec![]);
            let wire = if index == 0 {
                frame.clone()
            } else {
                json!({"response":frame})
            };
            let mut events = parser.push(&format!("data: {wire}\n\n")).unwrap();
            events.extend(parser.finish().unwrap());
            let calls = events
                .iter()
                .filter_map(|event| match event {
                    ChatStreamEvent::ToolCall { call } => Some(call.clone()),
                    _ => None,
                })
                .collect();
            let items = events
                .iter()
                .find_map(|event| match event {
                    ChatStreamEvent::NativeReplay { items, .. } => Some(items.clone()),
                    _ => None,
                })
                .unwrap();
            let mut assistant = ChatMessage::text(ChatRole::Assistant, "Checking");
            assistant.tool_calls = calls;
            assistant.native = Some(NativeReplay {
                protocol: model.protocol,
                endpoint: model.endpoint.clone(),
                model_id: model.id.clone(),
                scope: "account-a".into(),
                items,
                checkpoint: None,
            });
            let assistant: ChatMessage =
                serde_json::from_slice(&serde_json::to_vec(&assistant).unwrap()).unwrap();
            let mut request = ChatRequest {
                provider_id: "google".into(),
                model_id: model.id.clone(),
                account_id: Some("a".into()),
                api_key: String::new(),
                cache_key: Some("account-a".into()),
                realtime_call: None,
                realtime_text_only: false,
                operation_output_budget: None,
                thinking_variant: None,
                speed_variant: None,
                messages: vec![assistant],
                tools: vec![],
                tool_choice: ToolChoice::Auto,
            };
            let prepared = super::super::ADAPTER
                .prepare_request(&model, &request, false)
                .unwrap();
            assert_eq!(prepared.body["contents"][0]["parts"], json!(original));

            for kept in 0..2 {
                let assistant = request.messages[0].clone();
                let call = &assistant.tool_calls[kept];
                let mut result = ChatMessage::text(ChatRole::Tool, "Interrupted");
                result.tool_call_id = Some(call.id.clone());
                result.tool_name = Some(call.name.clone());
                let mut recovered = request.clone();
                recovered.messages = crate::providers::protocols::omit_unpaired_calls(vec![
                    assistant,
                    result,
                    ChatMessage::text(ChatRole::User, "Continue"),
                ]);
                let prepared = super::super::ADAPTER
                    .prepare_request(&model, &recovered, false)
                    .unwrap();
                assert_eq!(
                    prepared.body["contents"][0]["parts"],
                    json!([original[0], original[kept + 1]])
                );
                assert_eq!(
                    prepared.body["contents"][1]["parts"][0]["functionResponse"]["id"],
                    json!(request.messages[0].tool_calls[kept].id)
                );
            }

            assert!(!events.iter().any(|event| matches!(event, ChatStreamEvent::Delta {text} | ChatStreamEvent::ThinkingDelta {text} if text.contains("private-signature"))));
            request.cache_key = Some("account-b".into());
            assert!(!super::super::ADAPTER
                .prepare_request(&model, &request, false)
                .unwrap()
                .body
                .to_string()
                .contains("private-signature"));
            request.cache_key = Some("account-a".into());
            request.messages[0].tool_calls[0].arguments = json!({"path":"changed"});
            assert!(super::super::ADAPTER
                .prepare_request(&model, &request, false)
                .is_err());
        }
    }
}
