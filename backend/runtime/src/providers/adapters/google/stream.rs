//! Gemini SSE decoding shared by API-key and Code Assist transports.
use super::{decode_part, decode_usage, gemini_finish_reason, replay};
use crate::providers::{
    inference::{errors, ProviderHttpError},
    protocols::{validate_response_tool_name, SseEvents},
    ChatStreamEvent, ProviderStreamParser,
};
use kanto_contracts::providers::ProviderFailureReason;
use serde_json::Value;
use std::time::Duration;

#[cfg(test)]
mod tests;

pub(crate) struct GeminiStreamParser {
    wrapped: bool,
    id_prefix: &'static str,
    sse: SseEvents,
    failed: bool,
    /// Set only when a candidate carried an explicit upstream `finishReason`.
    terminal: bool,
    replay: replay::Capture,
    failure: Option<ProviderHttpError>,
}

impl Default for GeminiStreamParser {
    fn default() -> Self {
        Self {
            wrapped: false,
            id_prefix: "gemini-call",
            sse: SseEvents::default(),
            failed: false,
            terminal: false,
            replay: Default::default(),
            failure: None,
        }
    }
}

impl GeminiStreamParser {
    pub(crate) fn code_assist(id_prefix: &'static str) -> Self {
        Self {
            wrapped: true,
            id_prefix,
            ..Self::default()
        }
    }

    fn handle_data(&mut self, data: &str, events: &mut Vec<ChatStreamEvent>) -> anyhow::Result<()> {
        if data.is_empty() || data == "[DONE]" {
            return Ok(());
        }
        let raw = serde_json::from_str::<Value>(data)?;
        let value = if self.wrapped {
            raw.get("response").unwrap_or(&raw)
        } else {
            &raw
        };
        if let Some(envelope) = [&raw, value]
            .into_iter()
            .find(|value| value.get("error").is_some_and(|error| !error.is_null()))
        {
            let (mut failure, failure_events) =
                errors::stream_failure(envelope, google_failure_reason(envelope));
            failure.retry_after = failure
                .retry_after
                .or_else(|| google_retry_delay(envelope));
            self.failure = Some(failure);
            self.failed = true;
            events.extend(failure_events);
            return Ok(());
        }
        if let Some(usage) = value.get("usageMetadata").map(decode_usage) {
            events.push(ChatStreamEvent::Usage {
                input_tokens: usage.input_tokens,
                output_tokens: usage.output_tokens,
                cache_read_tokens: usage.cache_read_tokens,
                cache_write_tokens: usage.cache_write_tokens,
            });
        }
        let parts = value
            .pointer("/candidates/0/content/parts")
            .and_then(Value::as_array)
            .map_or(&[][..], Vec::as_slice);
        let calls_valid = parts
            .iter()
            .filter_map(|part| part.get("functionCall"))
            .try_for_each(|call| validate_response_tool_name(call["name"].as_str().unwrap_or("")));
        let replay = calls_valid.and_then(|()| {
            if parts.is_empty() {
                Ok(())
            } else {
                self.replay.push(parts)
            }
        });

        // Public text survives an invalid call in the same event.
        for part in parts {
            if let Some(text) = part.get("text").and_then(Value::as_str) {
                events.push(if part.get("thought").and_then(Value::as_bool) == Some(true) {
                    ChatStreamEvent::ThinkingDelta {
                        text: text.to_owned(),
                    }
                } else {
                    ChatStreamEvent::Delta {
                        text: text.to_owned(),
                    }
                });
            }
            if replay.is_ok() {
                if let (_, Some(call)) = decode_part(part, self.id_prefix) {
                    events.push(ChatStreamEvent::ToolCall { call });
                }
            }
        }
        replay?;
        if let Some(reason) = value
            .pointer("/candidates/0/finishReason")
            .and_then(Value::as_str)
        {
            self.terminal = true;
            events.extend(self.replay.finish());
            events.push(ChatStreamEvent::Finish {
                reason: gemini_finish_reason(reason),
            });
        }
        Ok(())
    }
}

fn google_failure_reason(envelope: &Value) -> ProviderFailureReason {
    let error = &envelope["error"];
    let canonical = match error["status"].as_str() {
        Some("RESOURCE_EXHAUSTED") => Some(ProviderFailureReason::RateLimit),
        Some("UNAVAILABLE" | "INTERNAL" | "DEADLINE_EXCEEDED") => {
            Some(ProviderFailureReason::Overloaded)
        }
        Some("UNAUTHENTICATED") => Some(ProviderFailureReason::Authentication),
        _ => match error["code"].as_u64() {
            Some(8) => Some(ProviderFailureReason::RateLimit),
            Some(4 | 13 | 14) => Some(ProviderFailureReason::Overloaded),
            Some(16) => Some(ProviderFailureReason::Authentication),
            _ => None,
        },
    };
    canonical.unwrap_or_else(|| errors::failure_reason(envelope, None))
}

fn google_retry_delay(envelope: &Value) -> Option<Duration> {
    envelope
        .pointer("/error/details")?
        .as_array()?
        .iter()
        .filter(|detail| {
            detail.get("@type").and_then(Value::as_str)
                == Some("type.googleapis.com/google.rpc.RetryInfo")
        })
        .find_map(|detail| {
            let seconds: f64 = detail.get("retryDelay")?.as_str()?.strip_suffix('s')?.parse().ok()?;
            (seconds.is_finite() && seconds >= 0.0)
                .then(|| Duration::from_secs_f64(seconds.min(30.0)))
        })
}

impl ProviderStreamParser for GeminiStreamParser {
    fn failure(&self) -> Option<ProviderHttpError> {
        self.failure.clone()
    }

    fn is_complete(&self) -> bool {
        self.failed
    }

    fn push(&mut self, chunk: &str) -> anyhow::Result<Vec<ChatStreamEvent>> {
        if self.failed {
            return Ok(Vec::new());
        }
        let mut events = Vec::new();
        let mut sse = std::mem::take(&mut self.sse);
        let result = sse.push(chunk, |data| {
            self.handle_data(data, &mut events)?;
            Ok(!self.failed)
        });
        if let Err(error) = result {
            self.failed = true;
            if events.is_empty() {
                return Err(error);
            }
            events.push(ChatStreamEvent::Error {
                message: "Gemini stream contained invalid or oversized data.".into(),
                retryable: false,
            });
        } else {
            self.sse = sse;
        }
        Ok(events)
    }

    fn finish(&mut self) -> anyhow::Result<Vec<ChatStreamEvent>> {
        let mut events = Vec::new();
        // `Done` frames the turn only when the upstream actually sent a
        // `finishReason`. EOF (or a bare `[DONE]` sentinel, which the line
        // decoder ignores) must not manufacture completion for a truncated
        // text or functionCall stream.
        if self.terminal && !self.failed {
            events.push(ChatStreamEvent::Done);
        }
        Ok(events)
    }
}

