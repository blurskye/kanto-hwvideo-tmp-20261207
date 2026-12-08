//! Anthropic adapter.

use super::ReasoningWireFormat;
pub(super) use crate::providers::api_key::{
    enrich_model_metadata, ApiKeyProtocolAdapter, ModelMetadataSource,
};

pub static ADAPTER: ApiKeyProtocolAdapter =
    ApiKeyProtocolAdapter::new(&kanto_contracts::providers::inventory::CLAUDE)
        .for_method("api_key")
        .with_model_metadata(super::api_key::ModelMetadataSource::new(
            "https://models.dev/api.json",
            "anthropic",
        ))
        .with_capability_override(configure_reasoning)
        .with_cache_policy(cache_policy);

fn manual_thinking(model: &crate::providers::Model) -> bool {
    let id = model.id.to_ascii_lowercase().replace('.', "-");
    id.contains("claude-3-7-sonnet")
        || ["sonnet-4", "opus-4", "haiku-4-5"].iter().any(|family| {
            id.contains(family) && !["4-6", "4-7", "4-8"].iter().any(|version| id.contains(version))
        })
}

pub(super) fn configure_reasoning(models: &mut [crate::providers::Model]) {
    use crate::providers::{CapabilityStatus, ThinkingVariant};
    for model in models {
        let id = model.id.to_ascii_lowercase().replace('.', "-");
        let opus45 = id.contains("opus-4-5");
        if opus45 {
            crate::providers::discovery::set_reasoning_wire_format(
                model,
                ReasoningWireFormat::AnthropicManualEffort,
            );
        } else if manual_thinking(model) {
            if let CapabilityStatus::Available { value } = &mut model.capabilities.reasoning {
                value.variants.clear();
                value.wire_format = CapabilityStatus::Unavailable;
            }
            model.thinking_variants = vec![ThinkingVariant::Default];
        } else if ["opus-4-6", "opus-4-7", "opus-4-8", "sonnet-4-6"]
            .iter()
            .any(|family| id.contains(family))
        {
            crate::providers::discovery::set_reasoning_wire_format(
                model,
                ReasoningWireFormat::AnthropicAdaptiveEffort,
            );
        }
    }
}

pub(super) fn cache_policy(request: &super::ChatRequest, body: &mut serde_json::Value) {
    use serde_json::{json, Value};
    if request.cache_key.is_none() {
        return;
    }
    if let Some(system) = body.get("system").and_then(Value::as_str) {
        body["system"] = json!([{"type":"text", "text":system}]);
    }
    let existing = body
        .get("tools")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .chain(
            body.get("system")
                .and_then(Value::as_array)
                .into_iter()
                .flatten(),
        )
        .chain(
            body.get("messages")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .flat_map(|message| {
                    message
                        .get("content")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten()
                }),
        )
        .filter(|part| part.get("cache_control").is_some())
        .count();
    let mut remaining = 4usize.saturating_sub(existing);
    let mut mark = |part: &mut Value| {
        if remaining > 0 && part.get("cache_control").is_none() {
            part["cache_control"] = json!({"type":"ephemeral"});
            remaining -= 1;
        }
    };
    if let Some(tool) = body
        .get_mut("tools")
        .and_then(Value::as_array_mut)
        .and_then(|tools| tools.last_mut())
    {
        mark(tool);
    }
    if let Some(system) = body.get_mut("system").and_then(Value::as_array_mut) {
        let last = system.len().saturating_sub(1);
        for (index, part) in system.iter_mut().enumerate() {
            if index == 0 || index == last {
                mark(part);
            }
        }
    }
    fn last_block(message: &mut Value) -> Option<&mut Value> {
        message
            .get_mut("content")
            .and_then(Value::as_array_mut)
            .and_then(|parts| {
                parts.iter_mut().rev().find(|part| {
                    matches!(
                        part.get("type").and_then(Value::as_str),
                        Some("text" | "image" | "tool_result" | "tool_use")
                    )
                })
            })
    }
    if let Some(messages) = body.get_mut("messages").and_then(Value::as_array_mut) {
        // Text always goes as blocks, so a message has the same bytes whether
        // or not it carries a mark in this request.
        for message in messages.iter_mut() {
            if let Some(text) = message.get("content").and_then(Value::as_str) {
                message["content"] = json!([{"type":"text", "text":text}]);
            }
        }
        // The newest block, then the end of the previous request: the message
        // before the newest assistant turn. That one still hits when a turn adds
        // more blocks than the provider looks back over.
        let previous = messages
            .iter()
            .rposition(|message| {
                message.get("role").and_then(Value::as_str) == Some("assistant")
            })
            .and_then(|index| index.checked_sub(1));
        let newest = messages.len().checked_sub(1);
        for index in [newest, previous].into_iter().flatten() {
            if let Some(part) = last_block(&mut messages[index]) {
                mark(part);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cache_policy_is_explicit_and_uses_default_ephemeral_retention() {
        let mut request: super::super::ChatRequest = serde_json::from_value(
            serde_json::json!({"provider_id":"claude","model_id":"fixture","messages":[]}),
        )
        .unwrap();
        let mut body = serde_json::json!({"tools":[{"name":"read"}],"system":[{"type":"text","text":"base"},{"type":"text","text":"project"}],"messages":[{"role":"user","content":[{"type":"tool_result","tool_use_id":"a","content":"result"}]}]});
        cache_policy(&request, &mut body);
        assert!(body.get("cache_control").is_none());
        request.cache_key = Some("backend-scope".into());
        cache_policy(&request, &mut body);
        assert!(body.get("cache_control").is_none());
        for part in [
            &body["tools"][0],
            &body["system"][0],
            &body["system"][1],
            &body["messages"][0]["content"][0],
        ] {
            assert_eq!(
                part["cache_control"],
                serde_json::json!({"type":"ephemeral"})
            );
        }
        let prior = body.clone();
        cache_policy(&request, &mut body);
        assert_eq!(body, prior);
        assert!(body.get("prompt_cache_key").is_none());
    }

    // Append-only history: the previous request's end keeps a mark, and text
    // goes as blocks everywhere, so earlier messages keep their bytes.
    #[test]
    fn cache_marks_the_newest_block_and_where_the_previous_request_ended() {
        let mut request: super::super::ChatRequest = serde_json::from_value(
            serde_json::json!({"provider_id":"claude","model_id":"fixture","messages":[]}),
        )
        .unwrap();
        request.cache_key = Some("backend-scope".into());
        let mut body = serde_json::json!({"tools":[{"name":"read"}],"system":"base","messages":[
            {"role":"user","content":"first"},
            {"role":"assistant","content":[{"type":"tool_use","id":"a","name":"read","input":{}}]},
            {"role":"user","content":[{"type":"tool_result","tool_use_id":"a","content":"one"},{"type":"tool_result","tool_use_id":"b","content":"two"}]}
        ]});
        cache_policy(&request, &mut body);
        let ephemeral = serde_json::json!({"type":"ephemeral"});
        assert_eq!(body["tools"][0]["cache_control"], ephemeral);
        assert_eq!(body["system"][0]["cache_control"], ephemeral);
        assert_eq!(body["messages"][2]["content"][1]["cache_control"], ephemeral);
        assert_eq!(
            body["messages"][0]["content"],
            serde_json::json!([{"type":"text","text":"first","cache_control":ephemeral}])
        );
        assert!(body["messages"][1]["content"][0].get("cache_control").is_none());
        assert!(body["messages"][2]["content"][0].get("cache_control").is_none());
    }
}
