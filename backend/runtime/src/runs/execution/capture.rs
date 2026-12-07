//! Save public output before forwarding it; keep the run owned until cleanup ends.
use crate::resources::RuntimeLifecycle;
use crate::runs::coordinator::RunOwner;
use crate::storage::db::Database;
use kanto_contracts::{providers::wire::ChatStreamEvent, runs::AgentEvent};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::Sender;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn streamed_errors_are_redacted_before_the_consumer_can_persist_them() {
        let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
        let lifecycle = crate::resources::RuntimeLifecycle::new_shared();
        let capture = AttemptCapture::new(false, None, lifecycle, None);
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let credentials = [crate::providers::HeaderPair {
            name: "authorization".into(),
            value: "Bearer fixture-bearer-secret".into(),
        }];
        let event = crate::providers::inference::public_stream_event(
            ChatStreamEvent::Error {
                message: "Incorrect API key provided: sk-proj-fixture-secret123 Bearer fixture-bearer-secret".into(),
                retryable: false,
            },
            &credentials,
        );
        let expected = event.clone();
        capture
            .publish(&fixture.database, "unused", event, &tx)
            .await
            .unwrap();
        let event = rx.recv().await.unwrap();
        assert_eq!(event, expected);
        let ChatStreamEvent::Error { message, .. } = event else {
            panic!("expected error");
        };
        assert!(!message.contains("sk-proj-fixture-secret123"));
        assert!(!message.contains("fixture-bearer-secret"));
        assert!(message.contains("[redacted]"));
        std::fs::remove_dir_all(fixture.root).unwrap();
    }
}

const PERSIST_RETRY_DELAYS: [Duration; 5] = [
    Duration::from_millis(250),
    Duration::from_millis(500),
    Duration::from_secs(1),
    Duration::from_secs(2),
    Duration::from_secs(4),
];

pub(super) struct AttemptCapture {
    record_public: bool,
    _owner: Option<Arc<RunOwner>>,
    lifecycle: Arc<RuntimeLifecycle>,
    operation: Option<Arc<super::stream::operation::Receipt>>,
    #[cfg(test)]
    pub(super) write_retry: tokio::sync::Notify,
}

impl AttemptCapture {
    pub(super) fn new(
        record_public: bool,
        owner: Option<Arc<RunOwner>>,
        lifecycle: Arc<RuntimeLifecycle>,
        operation: Option<Arc<super::stream::operation::Receipt>>,
    ) -> Self {
        Self {
            record_public,
            _owner: owner,
            lifecycle,
            operation,
            #[cfg(test)]
            write_retry: tokio::sync::Notify::new(),
        }
    }

    pub(super) async fn settle_operation(
        &self,
        database: &Database,
        failure: Option<&anyhow::Error>,
    ) -> anyhow::Result<()> {
        if let Some(operation) = &self.operation {
            if let Some(error) = failure {
                operation.failure(error);
            }
            let mut delays = PERSIST_RETRY_DELAYS.into_iter();
            loop {
                match operation.settle(database).await {
                    Ok(()) => break,
                    Err(error) => {
                        let Some(delay) = delays.next() else {
                            return Err(error);
                        };
                        tokio::time::sleep(delay).await;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) async fn publish(
        &self,
        database: &Database,
        run_id: &str,
        event: ChatStreamEvent,
        public: &Sender<ChatStreamEvent>,
    ) -> anyhow::Result<()> {
        if let Some(operation) = &self.operation {
            operation.observe(&event);
        }
        let durable = match &event {
            ChatStreamEvent::ThinkingDelta { text } if self.record_public => {
                Some(AgentEvent::ThinkingDelta { text: text.clone() })
            }
            ChatStreamEvent::Delta { text } if self.record_public => {
                Some(AgentEvent::AssistantDelta { text: text.clone() })
            }
            _ => None,
        };
        let inspection = match &event {
            ChatStreamEvent::ThinkingDelta { text } if !self.record_public => self
                .operation
                .as_ref()
                .and_then(|operation| operation.compaction_chat())
                .map(|chat| (chat, text)),
            _ => None,
        };
        if durable.is_some() || inspection.is_some() {
            let mut delays = PERSIST_RETRY_DELAYS.into_iter();
            loop {
                let saved = if let Some(durable) = &durable {
                    crate::runs::events::append_event(database, run_id, durable)
                        .await
                        .map(|_| ())
                } else if let Some((chat, text)) = inspection {
                    crate::conversations::inspection::record(
                        database,
                        chat,
                        "Compaction reasoning",
                        "assistant",
                        text,
                    )
                    .await
                } else {
                    unreachable!()
                };
                match saved {
                    Ok(_) => break,
                    Err(error) => {
                        let Some(delay) = delays.next().filter(|_| !self.lifecycle.is_stopping())
                        else {
                            anyhow::bail!("Kanto couldn't save the model's output: {error}");
                        };
                        #[cfg(test)]
                        self.write_retry.notify_one();
                        tokio::select! {
                            _ = tokio::time::sleep(delay) => {}
                            _ = self.lifecycle.wait_for_stop() => {}
                        }
                    }
                }
            }
        }
        let _ = public.send(event).await;
        Ok(())
    }

    pub(super) async fn finish(
        &self,
        database: &Database,
        run_id: &str,
        public: &Sender<ChatStreamEvent>,
    ) -> anyhow::Result<()> {
        if self.record_public && public.is_closed() {
            crate::runs::events::materialize_received_text(database, run_id, true).await?;
        }
        Ok(())
    }
}
