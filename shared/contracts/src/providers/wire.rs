//! Provider wire data: the request/response shapes shared by every adapter.
//! Pure serde data only — no transport, storage or registry types live here. The
//! shapes live in `kanto-contracts` because the browser build compiles the API
//! client without the optional runtime dependency.
use crate::providers::catalog::ModelProtocol;
use crate::providers::{SpeedVariant, ThinkingVariant};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    /// Backend context data must not replace the latest human compaction boundary.
    #[serde(default)]
    pub injected: bool,
    pub role: ChatRole,
    pub content: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub content_parts: Vec<ChatContentPart>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tool_calls: Vec<ToolCall>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    /// A tool result's explicit failure flag, if the client supplied one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_result_is_error: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<NativeReplay>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct NativeReplay {
    /// Explicit opaque-checkpoint marker and adapter-allowlisted display, not wire data.
    #[serde(default)]
    pub checkpoint: Option<Vec<CompactionPart>>,
    pub scope: String,
    pub model_id: String,
    pub endpoint: String,
    pub protocol: ModelProtocol,
    pub items: Vec<Value>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CompactionPart {
    Text { role: String, text: String },
    Omitted { description: String },
}

impl ChatMessage {
    pub fn text(role: ChatRole, content: impl Into<String>) -> Self {
        Self {
            injected: false,
            role,
            content: content.into(),
            content_parts: Vec::new(),
            tool_calls: Vec::new(),
            tool_call_id: None,
            tool_name: None,
            tool_result_is_error: None,
            native: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatContentPart {
    Text {
        text: String,
    },
    Image {
        media_type: String,
        data: String,
    },
    ImageUrl {
        url: String,
    },
    VoiceInput {
        call_id: String,
        turn: u32,
        duration_ms: u32,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ChatRole {
    System,
    /// A chronological instruction change, never hoisted into the baseline.
    SystemUpdate,
    User,
    Assistant,
    Tool,
}

impl ChatRole {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::SystemUpdate => "user",
            Self::User => "user",
            Self::Assistant => "assistant",
            Self::Tool => "tool",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatRequest {
    /// Server-owned accounting bound; clients cannot set this on the wire.
    #[serde(skip)]
    pub operation_output_budget: Option<u64>,
    /// Backend-only routing hint; never accepted from provider-chat ingress.
    #[serde(skip)]
    pub cache_key: Option<String>,
    /// Admitted backend transport binding; ingress cannot provide it.
    #[serde(skip)]
    pub realtime_call: Option<String>,
    #[serde(skip)]
    pub realtime_text_only: bool,
    pub provider_id: String,
    pub model_id: String,
    #[serde(default)]
    pub account_id: Option<String>,
    #[serde(default)]
    pub api_key: String,
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub thinking_variant: Option<ThinkingVariant>,
    #[serde(default)]
    pub speed_variant: Option<SpeedVariant>,
    #[serde(default)]
    pub tools: Vec<ToolDefinition>,
    #[serde(default)]
    pub tool_choice: ToolChoice,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolDefinition {
    pub name: String,
    pub description: String,
    pub parameters: Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolChoice {
    #[default]
    Auto,
    Required,
    Tool(String),
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatResponse {
    pub text: String,
    pub tool_calls: Vec<ToolCall>,
    #[serde(default)]
    pub reasoning: String,
    #[serde(default)]
    pub usage: Option<ChatUsage>,
    #[serde(default)]
    pub finish_reason: Option<FinishReason>,
}

impl ChatResponse {
    pub fn completed(&self) -> bool {
        completes_turn(self.finish_reason.as_ref(), self.tool_calls.len())
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum FinishReason {
    Stop,
    Length,
    ToolCalls,
    ContentFilter,
    Error,
    Unknown,
}

/// A tool-call finish is complete only if at least one call was decoded.
pub fn completes_turn(reason: Option<&FinishReason>, tool_calls: usize) -> bool {
    match reason {
        Some(FinishReason::Stop) => true,
        Some(FinishReason::ToolCalls) => tool_calls > 0,
        _ => false,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ChatStreamEvent {
    /// Internal inference metadata; never projected into durable UI run events.
    NativeReplay {
        protocol: ModelProtocol,
        items: Vec<Value>,
    },
    Delta {
        text: String,
    },
    ThinkingDelta {
        text: String,
    },
    Usage {
        input_tokens: Option<u64>,
        output_tokens: Option<u64>,
        #[serde(default)]
        cache_read_tokens: Option<u64>,
        #[serde(default)]
        cache_write_tokens: Option<u64>,
    },
    ToolCallStart {
        id: String,
        name: String,
    },
    ToolCallArgumentsDelta {
        id: String,
        delta: String,
    },
    ToolCall {
        call: ToolCall,
    },
    Finish {
        reason: FinishReason,
    },
    Error {
        message: String,
        #[serde(default)]
        retryable: bool,
    },
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub arguments: Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn chat_message_omits_empty_optional_wire_fields() {
        let minimal = ChatMessage::text(ChatRole::User, "hello");
        assert_eq!(
            serde_json::to_value(&minimal).unwrap(),
            json!({"injected":false,"role":"user","content":"hello"})
        );
        let full = ChatMessage {
            injected: true,
            role: ChatRole::SystemUpdate,
            content: "update".into(),
            content_parts: vec![
                ChatContentPart::Text {
                    text: "part".into(),
                },
                ChatContentPart::Image {
                    media_type: "image/png".into(),
                    data: "AA==".into(),
                },
                ChatContentPart::ImageUrl {
                    url: "https://example.com/i.png".into(),
                },
            ],
            tool_calls: vec![ToolCall {
                id: "call-1".into(),
                name: "read".into(),
                arguments: json!({"path":"/tmp"}),
            }],
            tool_call_id: Some("call-1".into()),
            tool_name: Some("read".into()),
            tool_result_is_error: None,
            native: Some(NativeReplay {
                checkpoint: Some(vec![CompactionPart::Text {
                    role: "user".into(),
                    text: "kept".into(),
                }]),
                scope: "account".into(),
                model_id: "gpt".into(),
                endpoint: "https://api.example.com".into(),
                protocol: ModelProtocol::OpenAiResponses,
                items: vec![json!({"id":"item-1"})],
            }),
        };
        let encoded = serde_json::to_value(&full).unwrap();
        assert_eq!(encoded["role"], json!("system_update"));
        assert_eq!(
            encoded["content_parts"][0],
            json!({"type":"text","text":"part"})
        );
        assert_eq!(
            encoded["content_parts"][1],
            json!({"type":"image","media_type":"image/png","data":"AA=="})
        );
        assert_eq!(
            encoded["content_parts"][2],
            json!({"type":"image_url","url":"https://example.com/i.png"})
        );
        assert_eq!(
            encoded["tool_calls"][0],
            json!({"id":"call-1","name":"read","arguments":{"path":"/tmp"}})
        );
        assert_eq!(encoded["native"]["protocol"], json!("OpenAiResponses"));
        assert_eq!(
            encoded["native"]["checkpoint"][0],
            json!({"kind":"text","role":"user","text":"kept"})
        );
        assert_eq!(
            serde_json::from_value::<ChatMessage>(encoded).unwrap(),
            full
        );
    }

    #[test]
    fn compaction_parts_and_finish_reasons_keep_their_tags() {
        assert_eq!(
            serde_json::to_value(CompactionPart::Omitted {
                description: "dropped".into()
            })
            .unwrap(),
            json!({"kind":"omitted","description":"dropped"})
        );
        assert_eq!(
            serde_json::to_value(FinishReason::ToolCalls).unwrap(),
            json!("tool_calls")
        );
        assert_eq!(
            serde_json::to_value(FinishReason::Unknown).unwrap(),
            json!("unknown")
        );
        assert!(serde_json::from_value::<FinishReason>(json!("unknown_tag")).is_err());
    }

    #[test]
    fn tool_choice_and_stream_events_keep_their_encodings() {
        assert_eq!(
            serde_json::to_value(ToolChoice::default()).unwrap(),
            json!("auto")
        );
        assert_eq!(
            serde_json::to_value(ToolChoice::Required).unwrap(),
            json!("required")
        );
        assert_eq!(
            serde_json::to_value(ToolChoice::Tool("read".into())).unwrap(),
            json!({"tool":"read"})
        );
        assert_eq!(
            serde_json::to_value(ChatStreamEvent::NativeReplay {
                protocol: ModelProtocol::AnthropicMessages,
                items: vec![json!({"type":"message"})],
            })
            .unwrap(),
            json!({"type":"native_replay","protocol":"AnthropicMessages","items":[{"type":"message"}]})
        );
        assert_eq!(
            serde_json::to_value(ChatStreamEvent::Usage {
                input_tokens: Some(3),
                output_tokens: None,
                cache_read_tokens: None,
                cache_write_tokens: Some(7),
            })
            .unwrap(),
            json!({"type":"usage","input_tokens":3,"output_tokens":null,"cache_read_tokens":null,"cache_write_tokens":7})
        );
        assert_eq!(
            serde_json::to_value(ChatStreamEvent::Done).unwrap(),
            json!({"type":"done"})
        );
        assert!(serde_json::from_value::<ChatStreamEvent>(json!({"type":"delta"})).is_err());
    }

    #[test]
    fn request_shapes_never_serialize_the_backend_cache_key() {
        let request = ChatRequest {
            operation_output_budget: None,
            cache_key: Some("backend-only".into()),
            realtime_call: Some("call".into()),
            realtime_text_only: true,
            provider_id: "openai".into(),
            model_id: "gpt".into(),
            account_id: None,
            api_key: String::new(),
            messages: vec![ChatMessage::text(ChatRole::User, "hi")],
            thinking_variant: None,
            speed_variant: None,
            tools: vec![ToolDefinition {
                name: "read".into(),
                description: "Read".into(),
                parameters: json!({"type":"object"}),
            }],
            tool_choice: ToolChoice::Auto,
        };
        let encoded = serde_json::to_value(&request).unwrap();
        assert_eq!(encoded.get("cache_key"), None);
        assert_eq!(encoded.get("realtime_call"), None);
        assert_eq!(encoded.get("realtime_text_only"), None);
        assert_eq!(encoded["api_key"], json!(""));
        assert_eq!(encoded["tool_choice"], json!("auto"));
        assert_eq!(encoded["tools"][0]["name"], json!("read"));
        let decoded: ChatRequest = serde_json::from_value(encoded).unwrap();
        assert_eq!(decoded.cache_key, None);
        assert_eq!(decoded.realtime_call, None);
        assert!(!decoded.realtime_text_only);
        assert_eq!(decoded.messages, request.messages);
        assert_eq!(
            serde_json::to_value(ChatResponse {
                finish_reason: None,
                text: "done".into(),
                tool_calls: vec![],
                ..Default::default()
            })
            .unwrap(),
            json!({"text":"done","tool_calls":[],"reasoning":"","usage":null,"finish_reason":null})
        );
    }
}
