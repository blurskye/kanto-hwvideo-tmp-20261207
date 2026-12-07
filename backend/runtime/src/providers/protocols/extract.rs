//! Final response text and tool-call extraction for the shared wire families.

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn anthropic_non_stream_input_includes_both_cache_counts() {
        for (input, cache_read, cache_write, total) in [
            (10, 100, 20, Some(130)),
            (10, 0, 0, Some(10)),
            (u64::MAX, 1, 1, None),
        ] {
            let raw = json!({"content":[{"type":"text", "text":"ok"}], "usage":{"input_tokens":input,"output_tokens":3,"cache_read_input_tokens":cache_read,"cache_creation_input_tokens":cache_write}});
            let usage = normalize_response(ModelProtocol::AnthropicMessages, &raw, &[])
                .unwrap()
                .usage
                .unwrap();
            assert_eq!(usage.input_tokens, total);
            assert_eq!(usage.output_tokens, Some(3));
            assert_eq!(usage.cache_read_tokens, Some(cache_read));
            assert_eq!(usage.cache_write_tokens, Some(cache_write));
        }
    }

    #[test]
    fn non_stream_replies_preserve_exact_text_bytes() {
        let exact = "\t  你好 Ω\r\n";
        for protocol in [
            ModelProtocol::OpenAiCompatible,
            ModelProtocol::AlibabaChatCompletions,
        ] {
            let raw = json!({"choices":[{"message":{"content":exact},"finish_reason":"stop"}]});
            let response = normalize_response(protocol, &raw, &[]).unwrap();
            assert_eq!(response.text.as_bytes(), exact.as_bytes());
        }
    }

    #[test]
    fn non_stream_replies_preserve_cutoffs_reasoning_and_usage() {
        for reason in [Some("stop"), Some("length"), Some("content_filter"), None] {
            let raw = json!({"choices":[{"message":{"content":"answer", "reasoning_content":"思考 🦀\r\nآخر"}, "finish_reason":reason}], "usage":{"prompt_tokens":12,"completion_tokens":34,"prompt_tokens_details":{"cached_tokens":5}}});
            let response = normalize_response(ModelProtocol::OpenAiCompatible, &raw, &[]).unwrap();
            assert_eq!(response.completed(), reason == Some("stop"));
            assert_eq!(response.reasoning, "思考 🦀\r\nآخر");
            let usage = response.usage.unwrap();
            assert_eq!(usage.input_tokens, Some(12));
            assert_eq!(usage.output_tokens, Some(34));
            assert_eq!(usage.cache_read_tokens, Some(5));
        }
        let raw = json!({"status":"incomplete","incomplete_details":{"reason":"max_output_tokens"},"output":[{"type":"message","content":[{"type":"output_text","text":"partial"}]}]});
        let response = normalize_response(ModelProtocol::OpenAiResponses, &raw, &[]).unwrap();
        assert!(!response.completed());
        assert_eq!(
            response.finish_reason,
            Some(crate::providers::wire::FinishReason::Length)
        );
    }
}

use super::stream::normalize_tool_call_arguments;
use super::usage::{bounded_tokens, cache_read_tokens, cache_write_tokens, token_count};
use crate::providers::wire::{ToolCall, ToolDefinition};
use kanto_contracts::providers::catalog::ModelProtocol;
#[cfg(test)]
use serde_json::json;
use serde_json::Value;

pub fn normalize_response(
    protocol: ModelProtocol,
    raw: &Value,
    tools: &[ToolDefinition],
) -> anyhow::Result<crate::providers::wire::ChatResponse> {
    let tool_calls = extract_tool_calls(protocol, raw, tools)?;
    let text = match extract_text(protocol, raw) {
        Ok(text) => text,
        Err(_) if !tool_calls.is_empty() => String::new(),
        Err(error) => return Err(error),
    };
    use crate::providers::wire::{ChatResponse, ChatUsage};
    let refusal = match protocol {
        ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
            non_empty_string(raw.pointer("/choices/0/message/refusal"))
        }
        ModelProtocol::OpenAiResponses => raw
            .get("output")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|item| item.get("content").and_then(Value::as_array))
            .flatten()
            .filter(|part| part["type"] == "refusal")
            .filter_map(|part| part.get("refusal").and_then(Value::as_str))
            .collect::<String>()
            .into_non_empty(),
        _ => None,
    };
    let finish_reason = if refusal.is_some() {
        Some(crate::providers::wire::FinishReason::ContentFilter)
    } else {
        match protocol {
            ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
                raw.pointer("/choices/0/finish_reason")
            }
            ModelProtocol::OpenAiResponses => {
                if raw.get("status").and_then(Value::as_str) == Some("incomplete") {
                    raw.pointer("/incomplete_details/reason")
                } else {
                    raw.get("status")
                }
            }
            ModelProtocol::AnthropicMessages => raw.get("stop_reason"),
            ModelProtocol::RadiusMessages => raw.get("stopReason"),
            ModelProtocol::ClaudeAgentSdk => None,
        }
        .and_then(Value::as_str)
        .map(super::stream::normalize_finish_reason)
    };
    let reasoning = match protocol {
        ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
            super::replay::public_reasoning(&raw["choices"][0]["message"])
        }
        ModelProtocol::OpenAiResponses => raw
            .get("output")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|item| item["type"] == "reasoning")
            .filter_map(|item| item.get("summary").and_then(Value::as_array))
            .flatten()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect(),
        _ => raw
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|part| part["type"] == "thinking")
            .filter_map(|part| part.get("thinking").and_then(Value::as_str))
            .collect(),
    };
    let usage = raw
        .get("usage")
        .filter(|usage| !usage.is_null())
        .or_else(|| {
            matches!(
                protocol,
                ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions
            )
            .then(|| raw.pointer("/choices/0/usage"))
            .flatten()
        })
        .map(|usage| ChatUsage {
            input_tokens: token_count(
                usage
                    .get("prompt_tokens")
                    .or_else(|| usage.get("input_tokens")),
            )
            .and_then(|tokens| {
                if protocol == ModelProtocol::AnthropicMessages {
                    bounded_tokens(
                        tokens
                            + cache_read_tokens(usage).unwrap_or(0)
                            + cache_write_tokens(usage).unwrap_or(0),
                    )
                } else {
                    Some(tokens)
                }
            }),
            output_tokens: token_count(
                usage
                    .get("completion_tokens")
                    .or_else(|| usage.get("output_tokens")),
            ),
            cache_read_tokens: cache_read_tokens(usage),
            cache_write_tokens: cache_write_tokens(usage),
        });
    Ok(ChatResponse {
        text,
        tool_calls,
        reasoning,
        usage,
        finish_reason,
    })
}

pub fn extract_text(protocol: ModelProtocol, raw: &Value) -> anyhow::Result<String> {
    match protocol {
        ModelProtocol::ClaudeAgentSdk => anyhow::bail!("SDK sessions have no HTTP response shape."),
        ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
            let message = raw
                .pointer("/choices/0/message")
                .ok_or_else(|| anyhow::anyhow!("response did not contain choices[0].message"))?;

            non_empty_string(message.get("content"))
                .or_else(|| non_empty_string(message.get("refusal")))
                .ok_or_else(|| anyhow::anyhow!("response did not contain non-empty final text"))
        }
        ModelProtocol::OpenAiResponses => raw
            .get("output")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|item| item.get("type").and_then(Value::as_str) == Some("message"))
            .filter_map(|item| item.get("content").and_then(Value::as_array))
            .flatten()
            .filter_map(|part| match part.get("type").and_then(Value::as_str) {
                Some("output_text") => part.get("text").and_then(Value::as_str),
                Some("refusal") => part.get("refusal").and_then(Value::as_str),
                _ => None,
            })
            .collect::<String>()
            .into_non_empty()
            .ok_or_else(|| anyhow::anyhow!("response did not contain Responses output text")),
        ModelProtocol::AnthropicMessages => raw
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<Vec<_>>()
            .join("")
            .into_non_empty()
            .ok_or_else(|| anyhow::anyhow!("response did not contain Anthropic text content")),
        ModelProtocol::RadiusMessages => raw
            .get("content")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter(|part| part.get("type").and_then(Value::as_str) == Some("text"))
            .filter_map(|part| part.get("text").and_then(Value::as_str))
            .collect::<String>()
            .into_non_empty()
            .ok_or_else(|| anyhow::anyhow!("response did not contain Pi Messages text")),
    }
}

fn extract_tool_calls(
    protocol: ModelProtocol,
    raw: &Value,
    tools: &[ToolDefinition],
) -> anyhow::Result<Vec<ToolCall>> {
    let entries = match protocol {
        ModelProtocol::ClaudeAgentSdk => return Ok(Vec::new()),
        ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
            raw.pointer("/choices/0/message/tool_calls")
        }
        ModelProtocol::OpenAiResponses => raw.get("output"),
        ModelProtocol::AnthropicMessages | ModelProtocol::RadiusMessages => raw.get("content"),
    };
    let Some(entries) = entries.filter(|value| !value.is_null()) else {
        return Ok(Vec::new());
    };
    let entries = entries
        .as_array()
        .ok_or_else(|| anyhow::anyhow!("Invalid provider response item list"))?;
    let mut calls = Vec::new();
    for entry in entries {
        let kind = entry.get("type").and_then(Value::as_str);
        let mut call = match protocol {
            ModelProtocol::OpenAiCompatible | ModelProtocol::AlibabaChatCompletions => {
                let function = entry
                    .get("function")
                    .ok_or_else(|| anyhow::anyhow!("Provider tool call has no function"))?;
                decode_call(
                    entry.get("id").and_then(Value::as_str),
                    function,
                    "arguments",
                )?
            }
            ModelProtocol::OpenAiResponses if kind == Some("function_call") => {
                let id = responses_call_id(entry);
                let has_call_id = entry["call_id"]
                    .as_str()
                    .is_some_and(|id| !id.trim().is_empty());
                decode_call(has_call_id.then_some(id.as_str()), entry, "arguments")?
            }
            ModelProtocol::AnthropicMessages if kind == Some("tool_use") => {
                decode_call(entry.get("id").and_then(Value::as_str), entry, "input")?
            }
            ModelProtocol::RadiusMessages if kind == Some("toolCall") => {
                decode_call(entry.get("id").and_then(Value::as_str), entry, "arguments")?
            }
            _ => continue,
        };
        normalize_tool_call_arguments(&mut call, tools);
        calls.push(call);
    }
    Ok(calls)
}

fn decode_call(id: Option<&str>, fields: &Value, key: &str) -> anyhow::Result<ToolCall> {
    let id = id
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("Provider tool call has no ID"))?;
    let name = fields["name"]
        .as_str()
        .filter(|name| !name.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("Provider tool call has no name"))?;
    let arguments = match &fields[key] {
        Value::String(raw) => serde_json::from_str(raw)
            .map_err(|_| anyhow::anyhow!("Provider tool call arguments are not valid JSON"))?,
        value => value.clone(),
    };
    anyhow::ensure!(
        arguments.is_object(),
        "Provider tool call arguments are not an object"
    );
    Ok(ToolCall {
        id: id.into(),
        name: name.into(),
        arguments,
    })
}

pub(super) fn responses_call_id(value: &Value) -> String {
    let call_id = value
        .get("call_id")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let item_id = value.get("id").and_then(Value::as_str).unwrap_or_default();
    match (call_id.is_empty(), item_id.is_empty()) {
        (false, false) if call_id != item_id => format!("{call_id}|{item_id}"),
        (false, _) => call_id.to_owned(),
        (_, false) => item_id.to_owned(),
        _ => String::new(),
    }
}

pub(super) fn pi_tool_call(value: &Value) -> Option<ToolCall> {
    if value.get("type").and_then(Value::as_str) != Some("toolCall") {
        return None;
    }
    Some(ToolCall {
        id: value.get("id")?.as_str()?.to_owned(),
        name: value.get("name")?.as_str()?.to_owned(),
        arguments: value.get("arguments").cloned().unwrap_or(Value::Null),
    })
}

fn non_empty_string(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .map(ToOwned::to_owned)
}

trait IntoNonEmpty {
    fn into_non_empty(self) -> Option<String>;
}

impl IntoNonEmpty for String {
    fn into_non_empty(self) -> Option<String> {
        if self.is_empty() {
            None
        } else {
            Some(self)
        }
    }
}
