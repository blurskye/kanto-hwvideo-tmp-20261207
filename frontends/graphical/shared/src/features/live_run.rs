//! In-flight streaming text lives outside `AppState` so a token delta never
//! marks the whole application state dirty. Durable history stays in
//! `AppState.chat.messages`; the chat transcript merges the live tail.
use crate::features::conversations::state::MessageRole;
use dioxus::prelude::*;

#[derive(Clone, PartialEq)]
pub(crate) struct LiveRun {
    /// Zero when nothing is streaming.
    pub(crate) message_id: usize,
    pub(crate) chat_id: i64,
    pub(crate) role: MessageRole,
    pub(crate) content: String,
}

impl Default for LiveRun {
    fn default() -> Self {
        Self {
            message_id: 0,
            chat_id: 0,
            role: MessageRole::Assistant,
            content: String::new(),
        }
    }
}

impl LiveRun {
    pub(crate) fn is_streaming(&self) -> bool {
        self.message_id != 0
    }
}

/// Provided once per chat route: readers merge the live tail, the run reader
/// writes deltas into it.
pub(crate) fn provide() -> Signal<LiveRun> {
    use_context_provider(|| Signal::new(LiveRun::default()))
}
