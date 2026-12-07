//! One attempt's owned provider stream.
//!
//! The attempt-owned cleanup task stays attached until the consumer consumes
//! its terminal frame or quiesces it. It records received public reasoning in
//! the existing durable event log before forwarding it, keeps the physical
//! run-owner clone until that cleanup ends, and never executes or exposes tool
//! frames or protected native replay — including when the consumer is aborted
//! and the public receiver is dropped before it reads them.
pub(in crate::runs) mod operation;
use super::capture::AttemptCapture;
use super::TurnPurpose;
use crate::providers::inference::attempt::AttemptControl;
use kanto_contracts::providers::wire::ChatStreamEvent;
use std::sync::Arc;
use std::time::Duration;

/// How long cleanup waits for the provider task to drain and stop. A refresh
/// that is already running finishes within the transport's own 15 second limit
/// and persists its rotated credential before the task notices cancellation, so
/// this leaves room for that and for the final durable writes.
const CLEANUP_BOUND: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub(in crate::runs) struct CleanupPending(Duration);

impl std::fmt::Display for CleanupPending {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "The provider stream task did not stop within {:?}; the runtime keeps it until it ends.", self.0)
    }
}
impl std::error::Error for CleanupPending {}

pub(super) struct ProviderStream {
    pub(super) rx: tokio::sync::mpsc::Receiver<ChatStreamEvent>,
    pub(super) task: Option<tokio::task::JoinHandle<anyhow::Result<()>>>,
    pub(super) control: Arc<AttemptControl>,
    /// The attempt-owned durability and physical-owner capture. The cleanup
    /// task keeps this alive after the consumer drops.
    pub(super) _capture: Arc<AttemptCapture>,
}

impl Drop for ProviderStream {
    fn drop(&mut self) {
        // Unwind/abort path: the attempt future may be dropped without ever
        // reaching `quiesce`. Cancelling the boundary is synchronous, so no new
        // local provider request can start after this point. The provider
        // cleanup task is not detached: it still owns the capture and the
        // physical run-owner clone, keeps recording already-received reasoning,
        // and stops at its next cancellation check (or owned shutdown aborts
        // it). Credential rotation is deliberately never aborted, so a returned
        // rotation is still persisted before the send boundary refuses the
        // request.
        self.control.cancel();
    }
}

impl ProviderStream {
    pub(super) async fn next(&mut self) -> Option<ChatStreamEvent> {
        self.rx.recv().await
    }

    /// Stop starting new local provider work, drain the public events the
    /// cleanup task already delivered, and join that task. The capture task
    /// records each received public event durably before forwarding it, so the
    /// drain here keeps the exact received prefix for the completed turn and
    /// joins the owner; queued tool frames, provider errors and protected native
    /// replay are never executed or exposed during cleanup. A failed durable
    /// append or a join failure is returned after the drain completes: the
    /// attempt must not report success on a failed cleanup, and its received
    /// reasoning is materialized from the durable log, never from `thinking`.
    pub(super) async fn quiesce(
        &mut self,
        purpose: &TurnPurpose,
        thinking: &mut String,
    ) -> anyhow::Result<()> {
        self.quiesce_within(CLEANUP_BOUND, purpose, thinking).await
    }

    /// [`Self::quiesce`] with an explicit bound. Drain and join together wait
    /// at most `bound`. A task that has not stopped by then is reported as
    /// unclean but never aborted: it stays registered with the runtime, which
    /// still joins it at shutdown, so a credential rotation it is persisting is
    /// not cut off. It may still append to the reasoning segment, so the queue
    /// is closed: the task then knows the consumer is gone and materializes
    /// everything durable when it stops, and nothing here may write a receipt
    /// for the prefix this side happened to drain. The run fails honestly even
    /// if the runtime still owns this cleanup task.
    pub(super) async fn quiesce_within(
        &mut self,
        bound: Duration,
        purpose: &TurnPurpose,
        thinking: &mut String,
    ) -> anyhow::Result<()> {
        self.control.cancel();
        let drained = tokio::time::timeout(bound, async {
            while let Some(event) = self.rx.recv().await {
                if *purpose != TurnPurpose::Answer {
                    continue;
                }
                match event {
                    ChatStreamEvent::ThinkingDelta { text } => thinking.push_str(&text),
                    // The capture already appended answer deltas durably before it
                    // forwarded them; cleanup only needs the received prefix the
                    // caller materializes from.
                    ChatStreamEvent::Delta { .. } => {}
                    // Tool frames must not execute after cancellation, and
                    // protected provider replay must never become public rows.
                    ChatStreamEvent::ToolCallStart { .. }
                    | ChatStreamEvent::ToolCallArgumentsDelta { .. }
                    | ChatStreamEvent::ToolCall { .. }
                    | ChatStreamEvent::NativeReplay { .. }
                    | ChatStreamEvent::Usage { .. }
                    | ChatStreamEvent::Finish { .. }
                    | ChatStreamEvent::Error { .. }
                    | ChatStreamEvent::Done => {}
                }
            }
            match self.task.take() {
                Some(task) => match task.await {
                    Ok(result) => result.err(),
                    Err(_) => Some(anyhow::anyhow!(
                        "The provider stream task did not stop cleanly."
                    )),
                },
                None => None,
            }
        })
        .await;
        let join_error = match drained {
            Ok(join_error) => join_error,
            Err(_) => {
                self.rx.close();
                Some(CleanupPending(bound).into())
            }
        };
        match join_error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }
}
