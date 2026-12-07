//! Received terminal framing for the ONE provider transport, shared by native
//! HTTP/WebSocket and ingress. EOF/output alone never establishes completion.
use kanto_contracts::providers::wire::{completes_turn, ChatStreamEvent, FinishReason};

#[derive(Default)]
pub struct StreamFraming {
    terminal: bool,
    done: bool,
    failed: bool,
    finish: Option<FinishReason>,
    tool_calls: usize,
}
impl StreamFraming {
    pub fn observe(&mut self, event: &ChatStreamEvent) {
        match event {
            ChatStreamEvent::Finish { reason } => {
                self.terminal = true;
                self.finish = Some(reason.clone());
            }
            ChatStreamEvent::ToolCall { .. } => self.tool_calls += 1,
            ChatStreamEvent::Done => {
                self.terminal = true;
                self.done = true;
            }
            ChatStreamEvent::Error { .. } => self.fail(),
            _ => {}
        }
    }
    pub fn fail(&mut self) {
        self.failed = true;
    }
    pub fn successful(&self) -> bool {
        !self.failed && completes_turn(self.finish.as_ref(), self.tool_calls)
    }
    /// Only after the original transport/parser returned cleanly. A parser's
    /// own Done is not duplicated; any error or unterminated prefix stays open.
    pub fn closing(&self) -> Option<ChatStreamEvent> {
        if self.done {
            None
        } else {
            self.deferred_closing()
        }
    }

    pub(super) fn received_done(&self) -> bool {
        self.done
    }

    /// An accepted relay withholds even an explicit Done until settlement.
    pub(super) fn deferred_closing(&self) -> Option<ChatStreamEvent> {
        (self.terminal && !self.failed).then_some(ChatStreamEvent::Done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_clean_stop_or_delivered_tool_calls_complete_a_turn() {
        assert!(completes_turn(Some(&FinishReason::Stop), 0));
        assert!(completes_turn(Some(&FinishReason::ToolCalls), 1));
        assert!(!completes_turn(Some(&FinishReason::ToolCalls), 0));
        for reason in [
            FinishReason::Length,
            FinishReason::ContentFilter,
            FinishReason::Error,
            FinishReason::Unknown,
        ] {
            assert!(!completes_turn(Some(&reason), 1), "{reason:?} completed");
        }
        assert!(!completes_turn(None, 1), "no reason is not a completion");
    }

    #[test]
    fn original_terminal_only_closes_after_final_parser_items_without_duplicate_or_error_success() {
        let mut state = StreamFraming::default();
        state.observe(&ChatStreamEvent::Delta {
            text: "exact 雪 e\u{301} ▎\r\n\rfinal\n".into(),
        });
        assert!(state.closing().is_none());
        assert!(!state.successful());
        state.observe(&ChatStreamEvent::Finish {
            reason: FinishReason::Stop,
        });
        assert!(state.successful());
        assert_eq!(state.closing(), Some(ChatStreamEvent::Done));
        state.observe(&ChatStreamEvent::Done);
        assert!(state.closing().is_none());
        assert_eq!(state.deferred_closing(), Some(ChatStreamEvent::Done));
        state.observe(&ChatStreamEvent::Error {
            message: "original failed".into(),
            retryable: false,
        });
        assert!(!state.successful());
        assert!(state.closing().is_none());
        let mut failed = StreamFraming::default();
        failed.observe(&ChatStreamEvent::Finish {
            reason: FinishReason::Stop,
        });
        failed.fail();
        assert!(failed.closing().is_none());
    }
}
