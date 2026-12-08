//! Public run-event replay projection shared by graphical and terminal clients.
//!
//! Reconnect replays durable events after the client's last transcript
//! snapshot. Events at or before the last committed assistant boundary are
//! already represented by that snapshot; re-applying them would duplicate or
//! rewrite history. Tool stream deltas for calls that settle inside the
//! replayed window collapse into the single durable `ToolResult`, so a caller
//! never renders an empty start card followed by the result.
//!
//! This is a pure projection over committed facts. It does not decide terminal
//! meaning, cancellation or goal achievement; callers apply the retained
//! events through the shared run projection exactly once.

use kanto_contracts::runs::{AgentEvent, SequencedAgentEvent};
use std::collections::HashSet;

/// Only facts through a captured canonical transcript high-water mark belong
/// here. Completed assistant boundaries are already in that snapshot, so old
/// windows can be released without clipping an unfinished received message.
#[derive(Default)]
pub struct ReplayWindow {
    frames: Vec<(SequencedAgentEvent, usize)>,
    bytes: usize,
}
#[derive(Debug)]
pub enum ReplayLimit {
    Reasoning,
    Window,
}
impl std::fmt::Display for ReplayLimit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("The live replay window exceeds its safety bound. Durable history was not changed; inspect canonical history before reconnecting.")
    }
}
impl std::error::Error for ReplayLimit {}
impl ReplayWindow {
    pub fn push(&mut self, frame: SequencedAgentEvent) -> Result<(), ReplayLimit> {
        match &frame.event {
            AgentEvent::AssistantMessageCompleted => {
                *self = Self::default();
                return Ok(());
            }
            AgentEvent::ThinkingCompleted => {
                self.clear_reasoning();
                return Ok(());
            }
            _ => {}
        }
        let bytes = serde_json::to_vec(&frame)
            .map_err(|_| ReplayLimit::Window)?
            .len();
        if self.frames.len() >= 16_384 || bytes > (32 * 1024 * 1024usize).saturating_sub(self.bytes)
        {
            if matches!(&frame.event, AgentEvent::ThinkingDelta { .. }) {
                // A reader that can recover must skip the rest of this segment,
                // not display an incomplete prefix or suffix as a whole thought.
                self.clear_reasoning();
                return Err(ReplayLimit::Reasoning);
            }
            return Err(ReplayLimit::Window);
        }
        self.bytes += bytes;
        self.frames.push((frame, bytes));
        Ok(())
    }

    fn clear_reasoning(&mut self) {
        let bytes = &mut self.bytes;
        self.frames.retain(|(frame, size)| {
            if matches!(&frame.event, AgentEvent::ThinkingDelta { .. }) {
                *bytes -= *size;
                false
            } else {
                true
            }
        });
    }

    pub fn into_frames(self) -> Vec<SequencedAgentEvent> {
        self.frames.into_iter().map(|(frame, _)| frame).collect()
    }
}

/// Index of the first event the canonical transcript snapshot does not cover:
/// just after the last committed assistant message, or zero when the window has
/// no committed assistant boundary.
#[must_use]
pub fn unsettled_start(events: &[AgentEvent]) -> usize {
    events
        .iter()
        .rposition(|event| matches!(event, AgentEvent::AssistantMessageCompleted))
        .map_or(0, |index| index + 1)
}

/// Call ids settled by a durable `ToolResult` inside this window.
#[must_use]
pub fn settled_tool_calls(events: &[AgentEvent]) -> HashSet<&str> {
    events
        .iter()
        .filter_map(|event| match event {
            AgentEvent::ToolResult { call_id, .. } => Some(call_id.as_str()),
            _ => None,
        })
        .collect()
}

/// Project a reconnect replay window from the last committed assistant boundary.
///
/// Retained events are the unsettled reasoning/answer deltas, streaming tool
/// starts and results, retries, child progress, usage facts and terminal
/// settlement. `ToolResult` events stay in the projection even when the
/// snapshot may already hold the tool card: callers key tool messages by
/// provider call id, so re-applying one is idempotent rather than a duplicate.
#[must_use]
pub fn unsettled_replay(events: &[AgentEvent]) -> Vec<AgentEvent> {
    let window = &events[unsettled_start(events)..];
    let settled = settled_tool_calls(window);
    let reasoning_end = window
        .iter()
        .rposition(|event| matches!(event, AgentEvent::ThinkingCompleted));
    window
        .iter()
        .enumerate()
        .filter(|(index, event)| {
            retain_event(event, &settled) && retain_reasoning(*index, event, reasoning_end)
        })
        .map(|(_, event)| event)
        .cloned()
        .collect()
}

/// The same projection retaining original sequence numbers for terminal readers.
#[must_use]
pub fn unsettled_replay_frames(frames: &[SequencedAgentEvent]) -> Vec<SequencedAgentEvent> {
    let events = frames
        .iter()
        .map(|frame| frame.event.clone())
        .collect::<Vec<_>>();
    let start = unsettled_start(&events);
    let settled = settled_tool_calls(&events[start..]);
    let reasoning_end = events[start..]
        .iter()
        .rposition(|event| matches!(event, AgentEvent::ThinkingCompleted));
    frames[start..]
        .iter()
        .enumerate()
        .filter(|(index, frame)| {
            retain_event(&frame.event, &settled)
                && retain_reasoning(*index, &frame.event, reasoning_end)
        })
        .map(|(_, frame)| frame)
        .cloned()
        .collect()
}

// Thinking completion and its transcript row commit together. Only unfinished
// reasoning belongs in replay, regardless of its text or transcript pagination.
fn retain_reasoning(index: usize, event: &AgentEvent, end: Option<usize>) -> bool {
    !matches!(
        event,
        AgentEvent::ThinkingDelta { .. } | AgentEvent::ThinkingCompleted
    ) || end.is_none_or(|end| index > end)
}

/// Bounded snapshot catch-up followed by the original live events.
#[derive(Default)]
pub struct Replay {
    window: ReplayWindow,
    through: Option<i64>,
}

impl Replay {
    pub fn new(through: i64) -> Self {
        Self {
            window: ReplayWindow::default(),
            through: Some(through),
        }
    }

    pub fn push(&mut self, frame: SequencedAgentEvent) -> Result<Vec<AgentEvent>, ReplayLimit> {
        let Some(through) = self.through else {
            return Ok(vec![frame.event]);
        };
        let sequence = frame.sequence;
        let live = if sequence <= through {
            self.window.push(frame)?;
            None
        } else {
            Some(frame.event)
        };
        if sequence < through {
            return Ok(Vec::new());
        }
        self.through = None;
        let events: Vec<_> = std::mem::take(&mut self.window)
            .into_frames()
            .into_iter()
            .map(|frame| frame.event)
            .collect();
        let mut projected = unsettled_replay(&events);
        projected.extend(live);
        Ok(projected)
    }
}

fn retain_event(event: &AgentEvent, settled: &HashSet<&str>) -> bool {
    match event {
        AgentEvent::ToolStarted { call_id, .. }
        | AgentEvent::ToolArgumentsDelta { call_id, .. } => !settled.contains(call_id.as_str()),
        AgentEvent::BotAskUpdated { ask, .. } => ask
            .call_id
            .as_deref()
            .is_none_or(|id| !settled.contains(id)),
        AgentEvent::QuestionUpdated { question } => {
            !settled.contains(question.tool_call_id.as_str())
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::runs::{AgentEvent, ToolOutcome};

    fn tool_started(call_id: &str, name: &str) -> AgentEvent {
        AgentEvent::ToolStarted {
            call_id: call_id.into(),
            name: name.into(),
            target: None,
            presentation_json: None,
        }
    }

    fn tool_result(call_id: &str, name: &str, ok: bool) -> AgentEvent {
        AgentEvent::ToolResult {
            call_id: call_id.into(),
            name: name.into(),
            target: None,
            presentation_json: None,
            output: "done".into(),
            ok,
            outcome: ok.then_some(ToolOutcome::Success),
            duration_ms: None,
        }
    }

    #[test]
    fn completed_reasoning_is_not_replayed_but_interleaved_answers_and_open_reasoning_are() {
        let thinking = AgentEvent::ThinkingDelta {
            text: "same".into(),
        };
        let answer = AgentEvent::AssistantDelta {
            text: "exact answer".into(),
        };
        let events = vec![
            thinking.clone(),
            answer.clone(),
            AgentEvent::ThinkingCompleted,
            thinking.clone(),
            AgentEvent::ThinkingCompleted,
            thinking.clone(),
        ];
        assert_eq!(unsettled_replay(&events), vec![answer, thinking]);
    }

    #[test]
    fn streaming_snapshot_replay_uses_completion_not_text_matching() {
        let thinking = AgentEvent::ThinkingDelta {
            text: "same".into(),
        };
        let answer = AgentEvent::AssistantDelta {
            text: "answer".into(),
        };
        let mut replay = Replay::new(7);
        let mut push = |sequence, event| {
            replay
                .push(SequencedAgentEvent { sequence, event })
                .unwrap()
        };
        assert!(push(1, thinking.clone()).is_empty());
        assert!(push(2, answer.clone()).is_empty());
        assert!(push(3, AgentEvent::ThinkingCompleted).is_empty());
        assert!(push(4, thinking.clone()).is_empty());
        assert!(push(5, AgentEvent::ThinkingCompleted).is_empty());
        assert!(push(6, thinking.clone()).is_empty());
        assert_eq!(
            push(7, answer.clone()),
            vec![answer.clone(), thinking.clone(), answer]
        );
        assert_eq!(push(8, thinking.clone()), vec![thinking]);
        assert_eq!(
            push(9, AgentEvent::ThinkingCompleted),
            vec![AgentEvent::ThinkingCompleted]
        );
    }

    #[test]
    fn an_empty_window_projects_nothing() {
        assert_eq!(unsettled_start(&[]), 0);
        assert_eq!(unsettled_replay(&[]), Vec::new());
    }

    #[test]
    fn committed_history_before_the_last_assistant_message_is_not_replayed() {
        let events = vec![
            AgentEvent::AssistantDelta { text: "old".into() },
            AgentEvent::AssistantMessageCompleted,
            AgentEvent::TurnStarted {
                turn: 2,
                attempt: 1,
            },
            AgentEvent::ThinkingDelta {
                text: "reasoning".into(),
            },
            AgentEvent::AssistantDelta {
                text: "answer".into(),
            },
        ];
        assert_eq!(unsettled_start(&events), 2);
        assert_eq!(unsettled_replay(&events), events[2..]);
        assert!(!unsettled_replay(&events)
            .iter()
            .any(|event| matches!(event, AgentEvent::AssistantDelta { text } if text == "old")));
    }

    #[test]
    fn settled_tool_streams_collapse_to_their_result() {
        let events = vec![
            AgentEvent::AssistantMessageCompleted,
            tool_started("settled", "file_read"),
            AgentEvent::ToolArgumentsDelta {
                call_id: "settled".into(),
                delta: "{\"path".into(),
            },
            tool_result("settled", "file_read", true),
            tool_started("pending", "write_file"),
            AgentEvent::ToolArgumentsDelta {
                call_id: "pending".into(),
                delta: "{\"path".into(),
            },
        ];
        assert_eq!(
            unsettled_replay(&events),
            vec![
                tool_result("settled", "file_read", true),
                tool_started("pending", "write_file"),
                events[5].clone()
            ]
        );
    }

    #[test]
    fn settled_tool_calls_are_scoped_to_the_replayed_window() {
        let events = vec![
            tool_result("old", "file_read", true),
            AgentEvent::AssistantMessageCompleted,
            tool_started("old", "file_read"),
        ];
        assert_eq!(unsettled_replay(&events), vec![events[2].clone()]);
    }

    #[test]
    fn terminal_settlement_after_the_boundary_is_retained() {
        let events = vec![
            AgentEvent::AssistantMessageCompleted,
            AgentEvent::RunFailed {
                message: "provider refused".into(),
                stop: None,
                user_started: false,
            },
            AgentEvent::Done,
        ];
        assert_eq!(unsettled_replay(&events), events[1..]);
    }

    #[test]
    fn sequenced_replay_retains_the_same_facts_without_renumbering() {
        let events = vec![
            AgentEvent::AssistantDelta { text: "old".into() },
            AgentEvent::AssistantMessageCompleted,
            tool_started("settled", "file_read"),
            AgentEvent::ToolArgumentsDelta {
                call_id: "settled".into(),
                delta: "{}".into(),
            },
            tool_result("settled", "file_read", true),
            tool_started("pending", "file_read"),
            AgentEvent::ThinkingDelta {
                text: "saved reasoning".into(),
            },
            AgentEvent::ThinkingCompleted,
            AgentEvent::ThinkingDelta {
                text: "中文 café🙂".into(),
            },
            AgentEvent::RunCompleted,
        ];
        let frames = events
            .iter()
            .enumerate()
            .map(|(index, event)| SequencedAgentEvent {
                sequence: index as i64 + 10,
                event: event.clone(),
            })
            .collect::<Vec<_>>();
        let replay = unsettled_replay_frames(&frames);
        assert_eq!(
            replay
                .iter()
                .map(|frame| frame.event.clone())
                .collect::<Vec<_>>(),
            unsettled_replay(&events)
        );
        assert_eq!(
            replay
                .iter()
                .map(|frame| frame.sequence)
                .collect::<Vec<_>>(),
            vec![14, 15, 18, 19]
        );
    }

    #[test]
    fn retries_child_progress_and_unicode_deltas_survive_replay() {
        let events = vec![
            AgentEvent::AssistantMessageCompleted,
            AgentEvent::RetryScheduled {
                turn: 1,
                attempt: 2,
                max: 2,
                delay_ms: 250,
                reason: kanto_contracts::providers::ProviderFailureReason::RateLimit,
                user_started: true,
            },
            AgentEvent::ChildRunProgress {
                run_id: "child".into(),
                agent_id: "reviewer".into(),
                status: "retrying".into(),
                detail: "retrying attempt 2".into(),
            },
            AgentEvent::ThinkingDelta {
                text: "café ☕".into(),
            },
        ];
        assert_eq!(unsettled_replay(&events), events[1..]);
    }
}
