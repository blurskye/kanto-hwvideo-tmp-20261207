//! Attempt-scoped provider-send boundary.
//!
//! The transport owns the decision whether a local provider request may start;
//! the run owns one attempt's lifetime and cancels this control when that
//! attempt stops consuming. `begin_send` atomically decides: after `cancel` a
//! new local request can never start, while a request admitted before it may
//! already have left the process, so its remote outcome stays unknown and is
//! never replayed.

use std::sync::Arc;

pub(crate) struct AttemptControl {
    state: std::sync::Mutex<AttemptControlState>,
    cancelled: tokio::sync::watch::Sender<bool>,
}

#[derive(Default)]
struct AttemptControlState {
    cancelled: bool,
    send_started: bool,
}

/// A provider request was refused locally because the attempt was cancelled.
#[derive(Debug)]
pub(crate) struct AttemptCancelled;

impl std::fmt::Display for AttemptCancelled {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The attempt was cancelled before a provider request could start.")
    }
}

impl std::error::Error for AttemptCancelled {}

impl AttemptControl {
    pub(crate) fn new() -> Arc<Self> {
        let (cancelled, _) = tokio::sync::watch::channel(false);
        Arc::new(Self {
            state: std::sync::Mutex::new(AttemptControlState::default()),
            cancelled,
        })
    }

    /// Atomically refuse a new local provider request after cancellation, or
    /// record that this attempt may already have left the process. A request
    /// admitted here is never replayed.
    pub(crate) fn begin_send(&self) -> bool {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.cancelled {
            return false;
        }
        state.send_started = true;
        true
    }

    pub(crate) fn cancel(&self) {
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            state.cancelled = true;
        }
        self.cancelled.send_replace(true);
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .cancelled
    }

    /// Whether a local provider request may already have been delivered. It is
    /// set only once a send passed its dispatch check, so a request that was
    /// refused never counts. A request that started is never replayed.
    pub(crate) fn send_started(&self) -> bool {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .send_started
    }

    pub(crate) fn ensure_active(&self) -> anyhow::Result<()> {
        anyhow::ensure!(!self.is_cancelled(), AttemptCancelled);
        Ok(())
    }

    /// Resolve when the attempt cancels, including a cancellation that already
    /// happened. Used to stop an in-flight provider request promptly without
    /// aborting credential-rotation custody.
    pub(crate) async fn cancelled(&self) {
        let mut receiver = self.cancelled.subscribe();
        if *receiver.borrow_and_update() {
            return;
        }
        let _ = receiver.changed().await;
    }
}
