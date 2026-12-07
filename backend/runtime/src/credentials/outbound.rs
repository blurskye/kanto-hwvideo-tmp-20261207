//! The final text boundary for provider requests and provider-owned replay.
use super::scrub::Scrubber;
use anyhow::{ensure, Result};
use kanto_contracts::providers::wire::{
    ChatContentPart, ChatMessage, ChatRequest, CompactionPart, ToolChoice,
};
use serde_json::Value;

impl Scrubber {
    pub(crate) fn outbound(&self, request: &mut ChatRequest) -> Result<()> {
        self.messages(&mut request.messages)?;
        for tool in &mut request.tools {
            ensure!(
                !self.contains(&tool.name),
                "Provider tool identity contains a saved secret."
            );
            tool.description = self.redact_output(&tool.description);
            // These fields are executable schema, not free text: changing a
            // property name, enum, or reference can authorize a different call.
            ensure!(
                !self.contains_json(&tool.parameters),
                "Provider tool schema contains a saved secret."
            );
        }
        if let ToolChoice::Tool(name) = &request.tool_choice {
            ensure!(
                !self.contains(name),
                "Provider tool selection contains a saved secret."
            );
        }
        ensure!(
            !self.contains(&request.model_id)
                && request
                    .cache_key
                    .as_deref()
                    .is_none_or(|key| !self.contains(key))
                && request
                    .realtime_call
                    .as_deref()
                    .is_none_or(|id| !self.contains(id)),
            "Provider routing metadata contains a saved secret."
        );
        // api_key is a transport credential, not a model field; routing rejects
        // inline API keys separately. Never serialize a credential into input.
        Ok(())
    }

    pub(crate) fn messages(&self, messages: &mut [ChatMessage]) -> Result<()> {
        for message in messages {
            message.content = self.redact_output(&message.content);
            message.content_parts.retain_mut(|part| match part {
                ChatContentPart::Text { text } => {
                    *text = self.redact_output(text);
                    true
                }
                ChatContentPart::Image { media_type, data } => {
                    !self.contains(media_type) && !self.contains(data)
                }
                ChatContentPart::ImageUrl { url } => !self.contains(url),
                ChatContentPart::VoiceInput { call_id, .. } => !self.contains(call_id),
            });
            for call in &mut message.tool_calls {
                ensure!(
                    !self.contains(&call.name) && !self.contains(&call.id),
                    "Provider call identity contains a saved secret."
                );
                self.redact_named_json(&mut call.arguments)?;
            }
            for id in [&message.tool_name, &message.tool_call_id]
                .into_iter()
                .flatten()
            {
                ensure!(
                    !self.contains(id),
                    "Provider call identity contains a saved secret."
                );
            }
            if let Some(replay) = &mut message.native {
                if self.contains(&replay.scope)
                    || self.contains(&replay.model_id)
                    || self.contains(&replay.endpoint)
                {
                    message.native = None;
                } else {
                    let original_count = replay.items.len();
                    self.replay_items(&mut replay.items);
                    // A checkpoint is atomic: an incomplete window cannot
                    // stand in for the history it was meant to replace.
                    if replay.items.is_empty()
                        || (replay.checkpoint.is_some() && replay.items.len() != original_count)
                    {
                        message.native = None;
                    } else if let Some(parts) = &mut replay.checkpoint {
                        for part in parts {
                            match part {
                                CompactionPart::Text { role, text } => {
                                    *role = self.redact_output(role);
                                    *text = self.redact_output(text);
                                }
                                CompactionPart::Omitted { description } => {
                                    *description = self.redact_output(description);
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn replay_items(&self, items: &mut Vec<Value>) {
        items.retain_mut(|item| self.clean_replay(item).unwrap_or(false));
    }

    fn clean_replay(&self, item: &mut Value) -> Result<bool> {
        let allowed: &[&str] = match item["type"].as_str() {
            Some("message") if item["role"] == "assistant" => {
                let Some(parts) = item["content"].as_array() else {
                    return Ok(false);
                };
                if !parts.iter().all(|part| {
                    part["type"] == "output_text"
                        && part["text"].is_string()
                        && fields(part, &["type", "text", "annotations", "logprobs"])
                }) {
                    return Ok(false);
                }
                // This optional vendor metadata is not needed for continuation.
                if let Some(parts) = item["content"].as_array_mut() {
                    for part in parts {
                        if let Some(part) = part.as_object_mut() {
                            part.remove("annotations");
                            part.remove("logprobs");
                        }
                    }
                }
                &["type", "role", "content", "id", "status", "phase"]
            }
            Some("text") if item["text"].is_string() => &["type", "text"],
            Some("thinking") if item["thinking"].is_string() => &["type", "thinking"],
            Some("reasoning_content" | "reasoning" | "reasoning_text")
                if item["text"].is_string() =>
            {
                &["type", "text"]
            }
            Some("function_call") => {
                let Some(encoded) = item["arguments"].as_str() else {
                    return Ok(false);
                };
                let mut arguments: Value = serde_json::from_str(encoded)?;
                self.redact_named_json(&mut arguments)?;
                if serde_json::from_str::<Value>(encoded)? != arguments {
                    item["arguments"] = serde_json::to_string(&arguments)?.into();
                }
                &["type", "name", "arguments", "id", "call_id", "status"]
            }
            Some("tool_use") if item["input"].is_object() => &["type", "id", "name", "input"],
            // Unknown types, signed thinking, opaque compaction/windows,
            // encrypted reasoning and provider-signed Gemini parts never replay.
            _ => return Ok(false),
        };
        if !fields(item, allowed) {
            return Ok(false);
        }
        for field in ["id", "name", "call_id", "role", "status", "phase", "type"] {
            if item
                .get(field)
                .and_then(Value::as_str)
                .is_some_and(|s| self.contains(s))
            {
                return Ok(false);
            }
        }
        self.redact_named_json(item)?;
        Ok(!self.contains_json(item))
    }
}

fn fields(value: &Value, keys: &[&str]) -> bool {
    value
        .as_object()
        .is_some_and(|map| map.keys().all(|key| keys.contains(&key.as_str())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn outbound_drops_opaque_and_signed_replay_even_with_an_empty_vault() {
        let mut items = vec![
            json!({"type":"reasoning", "encrypted_content":"opaque"}),
            json!({"type":"thinking", "thinking":"readable", "signature":"uninspectable"}),
            json!({"type":"compaction", "id":"window"}),
            json!({"type":"text", "text":"readable"}),
        ];
        Scrubber::default().replay_items(&mut items);
        assert_eq!(items, vec![json!({"type":"text", "text":"readable"})]);

        let mut items = vec![json!({
            "type":"function_call", "id":"fc_1", "call_id":"call_1", "name":"lookup",
            "arguments":"{\"text\":\"saved-value\"}"
        })];
        Scrubber::new([("TOKEN", "saved-value")]).replay_items(&mut items);
        assert_eq!(items[0]["arguments"], "{\"text\":\"[secret TOKEN]\"}");
    }
}
