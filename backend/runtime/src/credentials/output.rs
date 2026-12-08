//! Holds back unverified assistant bytes until complete credential matches are known.
use std::collections::HashMap;

use kanto_contracts::providers::wire::ChatStreamEvent;
use tokio::sync::mpsc::Sender;

use super::scrub::{ScrubStream, Scrubber};

impl Scrubber {
    pub(crate) fn provider_error_event(&self, event: ChatStreamEvent) -> ChatStreamEvent {
        match event {
            ChatStreamEvent::Error { message, retryable } => ChatStreamEvent::Error {
                message: self.redact_output(&message),
                retryable,
            },
            event => event,
        }
    }
}

pub(crate) struct OutputGate {
    scrub: Scrubber,
    answer: ScrubStream,
    reasoning: ScrubStream,
    arguments: HashMap<String, Option<String>>,
}

impl OutputGate {
    pub(crate) fn new(scrub: Scrubber) -> Self {
        Self {
            answer: scrub.stream(),
            reasoning: scrub.stream(),
            arguments: HashMap::new(),
            scrub,
        }
    }

    pub(crate) async fn forward(
        &mut self,
        event: ChatStreamEvent,
        to: &Sender<ChatStreamEvent>,
        native: bool,
    ) -> anyhow::Result<()> {
        let event = match event {
            ChatStreamEvent::Delta { text } => {
                let text = self.answer.push_text(&text, false);
                if text.is_empty() {
                    return Ok(());
                }
                ChatStreamEvent::Delta { text }
            }
            ChatStreamEvent::ThinkingDelta { text } => {
                let text = self.reasoning.push_text(&text, false);
                if text.is_empty() {
                    return Ok(());
                }
                ChatStreamEvent::ThinkingDelta { text }
            }
            ChatStreamEvent::Error { .. } => self.scrub.provider_error_event(event),
            ChatStreamEvent::NativeReplay {
                protocol,
                mut items,
            } => {
                if !native {
                    return Ok(());
                }
                self.scrub.replay_items(&mut items);
                if items.is_empty() {
                    return Ok(());
                }
                ChatStreamEvent::NativeReplay { protocol, items }
            }
            ChatStreamEvent::ToolCallArgumentsDelta { id, delta } => {
                self.call_identity(&id, "")?;
                let Some(delta) = self.argument_observation(&id, delta)? else {
                    return Ok(());
                };
                ChatStreamEvent::ToolCallArgumentsDelta { id, delta }
            }
            ChatStreamEvent::ToolCallStart { id, name } => {
                self.call_identity(&id, &name)?;
                ChatStreamEvent::ToolCallStart { id, name }
            }
            ChatStreamEvent::ToolCall { mut call } => {
                self.call_identity(&call.id, &call.name)?;
                self.arguments.remove(&call.id);
                if !native {
                    self.scrub.redact_named_json(&mut call.arguments)?;
                }
                ChatStreamEvent::ToolCall { call }
            }
            ChatStreamEvent::Finish { reason } => {
                self.flush(to).await;
                ChatStreamEvent::Finish { reason }
            }
            ChatStreamEvent::Done => {
                self.flush(to).await;
                ChatStreamEvent::Done
            }
            other => other,
        };
        let _ = to.send(event).await;
        Ok(())
    }

    fn argument_observation(&mut self, id: &str, delta: String) -> anyhow::Result<Option<String>> {
        if self.scrub.is_empty() {
            return Ok(Some(delta));
        }
        // An arbitrary partial JSON string can hide a credential behind provider-chosen
        // escapes. Publish only a small complete object, after decoding and scrubbing it.
        const MAX_OBSERVED_CALLS: usize = 128;
        const MAX_OBSERVED_BYTES: usize = 16 * 1024;
        if self.arguments.len() >= MAX_OBSERVED_CALLS && !self.arguments.contains_key(id) {
            return Ok(None);
        }
        let slot = self
            .arguments
            .entry(id.to_owned())
            .or_insert_with(|| Some(String::new()));
        let Some(pending) = slot.as_mut() else {
            return Ok(None);
        };
        if pending.len().saturating_add(delta.len()) > MAX_OBSERVED_BYTES {
            *slot = None;
            return Ok(None);
        }
        pending.push_str(&delta);
        if !pending.trim_end().ends_with('}') {
            return Ok(None);
        }
        let Ok(mut object @ serde_json::Value::Object(_)) = serde_json::from_str(pending) else {
            return Ok(None);
        };
        *slot = None;
        if self.scrub.redact_named_json(&mut object).is_err() {
            // Two keys can redact to the same key. The observation is optional.
            return Ok(None);
        }
        Ok(Some(serde_json::to_string(&object)?))
    }

    fn call_identity(&self, id: &str, name: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            !self.scrub.contains(id) && !self.scrub.contains(name),
            "Provider tool call identity contains a saved secret."
        );
        Ok(())
    }

    pub(crate) async fn flush(&mut self, to: &Sender<ChatStreamEvent>) {
        let text = self.reasoning.push_text("", true);
        if !text.is_empty() {
            let _ = to.send(ChatStreamEvent::ThinkingDelta { text }).await;
        }
        let text = self.answer.push_text("", true);
        if !text.is_empty() {
            let _ = to.send(ChatStreamEvent::Delta { text }).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tool_observations_wait_for_decoded_and_scrubbed_arguments() {
        let mut gate = OutputGate::new(Scrubber::new([("", "private-fixture-token")]));
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        for delta in [r#"{"value":"\u0070rivate-"#, r#"fixture-token"}"#] {
            gate.forward(
                ChatStreamEvent::ToolCallArgumentsDelta {
                    id: "call".into(),
                    delta: delta.into(),
                },
                &tx,
                false,
            )
            .await
            .unwrap();
            if !delta.ends_with('}') {
                assert!(rx.try_recv().is_err());
            }
        }
        assert_eq!(
            rx.try_recv().unwrap(),
            ChatStreamEvent::ToolCallArgumentsDelta {
                id: "call".into(),
                delta: r#"{"value":"[REDACTED]"}"#.into(),
            }
        );
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn answer_and_reasoning_split_across_frames_are_safe_before_publication() {
        let mut gate = OutputGate::new(Scrubber::new([("", "private-fixture-token")]));
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        gate.forward(
            ChatStreamEvent::Delta {
                text: "private-".into(),
            },
            &tx,
            true,
        )
        .await
        .unwrap();
        gate.forward(
            ChatStreamEvent::ThinkingDelta {
                text: "private-".into(),
            },
            &tx,
            true,
        )
        .await
        .unwrap();
        assert!(rx.try_recv().is_err());
        gate.forward(
            ChatStreamEvent::Delta {
                text: "fixture-token".into(),
            },
            &tx,
            true,
        )
        .await
        .unwrap();
        gate.forward(
            ChatStreamEvent::ThinkingDelta {
                text: "fixture-token".into(),
            },
            &tx,
            true,
        )
        .await
        .unwrap();
        gate.forward(ChatStreamEvent::Done, &tx, true)
            .await
            .unwrap();
        let mut text = String::new();
        let mut reasoning = String::new();
        while let Ok(event) = rx.try_recv() {
            match event {
                ChatStreamEvent::Delta { text: delta } => text.push_str(&delta),
                ChatStreamEvent::ThinkingDelta { text: delta } => reasoning.push_str(&delta),
                ChatStreamEvent::Done => break,
                _ => panic!("unexpected output event"),
            }
        }
        assert_eq!(text, "[REDACTED]");
        assert_eq!(reasoning, "[REDACTED]");
    }
}
