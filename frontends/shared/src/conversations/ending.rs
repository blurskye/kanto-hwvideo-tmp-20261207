//! One typed durable run ending shared by graphical and terminal clients.
//!
//! Graphical and terminal frontends observe the same committed `AgentEvent`
//! stream but own different layout and reconnect loops. The meaning of a
//! terminal event, and the fact that transport EOF is not a durable ending,
//! belong here once. Callers project the typed value into their own status,
//! activity or reconnect state; they do not re-derive it from prose or from
//! their event loop ending.
//!
//! `Disconnected` records that no durable terminal event was observed. It is
//! the honest outcome of reader loss: reconnecting may still observe the run's
//! real settlement, so it is never rendered as completion and never resolves
//! an active run.

use kanto_contracts::runs::AgentEvent;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunEnding {
    Completed,
    Cancelled,
    Failed,
    Interrupted,
    /// No durable terminal event was observed (stream EOF or reader loss).
    Disconnected,
}

impl RunEnding {
    /// True for endings backed by a committed terminal event. Transport loss
    /// stays distinguishable so no frontend turns it into durable settlement.
    #[must_use]
    pub fn is_durable(self) -> bool {
        !matches!(self, Self::Disconnected)
    }
}

/// The durable run ending one committed event settles, if the event is terminal.
#[must_use]
pub fn ending_from_event(event: &AgentEvent) -> Option<RunEnding> {
    match event {
        AgentEvent::RunCompleted => Some(RunEnding::Completed),
        AgentEvent::RunCancelled { .. } => Some(RunEnding::Cancelled),
        AgentEvent::RunFailed { .. } => Some(RunEnding::Failed),
        AgentEvent::RunInterrupted { .. } => Some(RunEnding::Interrupted),
        _ => None,
    }
}

/// The first durable ending in an observed trace. A run settles once, so later
/// frames cannot re-settle a run whose terminal fact was already committed.
#[must_use]
pub fn observed_ending(events: &[AgentEvent]) -> Option<RunEnding> {
    events.iter().find_map(ending_from_event)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn terminal_trace() -> Vec<AgentEvent> {
        vec![
            AgentEvent::AssistantMessageCompleted,
            AgentEvent::ToolStarted {
                call_id: "call".into(),
                name: "file_read".into(),
                target: None,
                presentation_json: None,
            },
            AgentEvent::RunCompleted,
            AgentEvent::Done,
        ]
    }

    #[test]
    fn every_durable_terminal_event_has_one_typed_ending() {
        assert_eq!(
            ending_from_event(&AgentEvent::RunCompleted),
            Some(RunEnding::Completed)
        );
        assert_eq!(
            ending_from_event(&AgentEvent::RunCancelled {
                message: "Cancelled by user".into(),
            }),
            Some(RunEnding::Cancelled)
        );
        assert_eq!(
            ending_from_event(&AgentEvent::RunFailed {
                message: "provider refused".into(),
                stop: None,
                user_started: false,
            }),
            Some(RunEnding::Failed)
        );
        assert_eq!(
            ending_from_event(&AgentEvent::RunInterrupted {
                message: "app restarted".into(),
            }),
            Some(RunEnding::Interrupted)
        );
    }

    #[test]
    fn deltas_framing_and_tool_facts_are_not_endings() {
        assert_eq!(ending_from_event(&AgentEvent::Done), None);
        assert_eq!(
            ending_from_event(&AgentEvent::AssistantDelta { text: "hi".into() }),
            None
        );
        assert_eq!(
            ending_from_event(&AgentEvent::TurnStarted {
                turn: 1,
                attempt: 1
            }),
            None
        );
    }

    #[test]
    fn the_first_durable_ending_settles_the_trace_and_eof_does_not() {
        assert_eq!(
            observed_ending(&terminal_trace()),
            Some(RunEnding::Completed)
        );
        assert_eq!(observed_ending(&[]), None);
        assert_eq!(
            observed_ending(&[AgentEvent::Done, AgentEvent::AssistantMessageCompleted]),
            None,
            "framing and transcript boundaries are not settlement"
        );
        assert!(!RunEnding::Disconnected.is_durable());
        assert!(observed_ending(&terminal_trace()).unwrap().is_durable());
    }

    /// The durable interrupted framing is `run_interrupted`, then a matching
    /// `error`, then `done`; the later error must not replace the explicit
    /// interruption as the observed ending.
    #[test]
    fn explicit_interruption_is_not_overwritten_by_its_trailing_error() {
        let trace = vec![
            AgentEvent::RunInterrupted {
                message: "backend restarted".into(),
            },
            AgentEvent::Error {
                message: "backend restarted".into(),
            },
            AgentEvent::Done,
        ];
        assert_eq!(observed_ending(&trace), Some(RunEnding::Interrupted));
    }

    /// A cancellation that won the settlement race stays cancelled even if a
    /// stale completion frame is observed later; there is one terminal fact.
    #[test]
    fn cancellation_winning_completion_is_reported_as_cancelled() {
        let mut trace = vec![
            AgentEvent::CancellationRequested,
            AgentEvent::RunCancelled {
                message: "Run cancelled.".into(),
            },
            AgentEvent::Done,
        ];
        assert_eq!(observed_ending(&trace), Some(RunEnding::Cancelled));
        trace.push(AgentEvent::RunCompleted);
        assert_eq!(observed_ending(&trace), Some(RunEnding::Cancelled));
    }
}
