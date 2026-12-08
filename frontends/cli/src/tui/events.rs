//! Frontend request routing identities. None of these grant backend authority.
use crate::connection::Session;
use kanto_contracts::conversations::transcript::TranscriptMessage;
use kanto_contracts::runs::{AgentEvent, SequencedAgentEvent};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct TabId(pub u64);

#[derive(Clone)]
pub(crate) struct RequestOwner {
    pub tab: TabId,
    pub session: Session,
    pub selection_generation: u64,
    pub request_generation: u64,
    pub source_chat: i64,
}

impl RequestOwner {
    pub(crate) fn capture(
        tab: TabId,
        session: &Session,
        selection_generation: u64,
        request_generation: u64,
        source_chat: i64,
    ) -> Self {
        Self {
            tab,
            session: session.clone(),
            selection_generation,
            request_generation,
            source_chat,
        }
    }

    pub(crate) fn is_current(
        &self,
        tab: TabId,
        session: &Session,
        selection_generation: u64,
        request_generation: u64,
    ) -> bool {
        self.tab == tab
            && self.selection_generation == selection_generation
            && self.request_generation == request_generation
            // Compare the captured epoch with the selected session, not with
            // itself or with reusable runtime/principal/project labels.
            && self.session.reply(Ok(())).into_current(session).is_ok()
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RunTicket {
    pub run_id: String,
    pub chat_id: i64,
    pub accepted_sequence: i64,
}

pub(crate) struct RuntimeEnvelope {
    pub owner: RequestOwner,
    pub payload: RuntimeEvent,
}

impl RuntimeEnvelope {
    pub(crate) fn sequence(&self) -> Option<i64> {
        match &self.payload {
            RuntimeEvent::SequencedAgent(_, _, event) => Some(event.sequence),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub(crate) enum RuntimeEvent {
    Transcript(u64, Vec<TranscriptMessage>),
    Started {
        generation: u64,
        run_id: String,
        chat_id: i64,
    },
    OriginalAccepted {
        generation: u64,
        receipt: kanto_contracts::runs::submissions::ComposerSubmissionReceipt,
        startup: kanto_contracts::runs::submissions::ComposerStartup,
    },
    OriginalObserved {
        generation: u64,
        status: Result<kanto_contracts::runs::submissions::ComposerSubmissionStatus, String>,
    },
    RunSnapshot {
        generation: u64,
        snapshot: super::observation::RunSnapshot,
        installed: tokio::sync::oneshot::Sender<Result<super::observation::RunResume, String>>,
    },
    // Existing unsequenced producers do not acquire a fabricated cursor.
    // The production exact-run forwarder publishes SequencedAgent only.
    Agent(u64, AgentEvent),
    SequencedAgent(u64, RunTicket, SequencedAgentEvent),
    /// Only a known local preparation failure BEFORE the original POST is
    /// definite. HTTP refusal/NotObserved after dispatch retains uncertainty.
    SubmissionFailed {
        generation: u64,
        definite: bool,
        message: String,
    },
    /// The saved choice changed before dispatch. No message was sent.
    SubmissionAccessChanged {
        generation: u64,
        access: kanto_contracts::runs::access::AccessScope,
    },
    Failed(u64, String),
    AccessLoaded {
        generation: u64,
        chat_id: i64,
        result: Result<Option<kanto_contracts::runs::access::AccessScope>, String>,
    },
    GoalResult {
        generation: u64,
        source_chat: i64,
        /// Show is a read; Set and Clear are writes that may have applied.
        write: bool,
        /// The flag is true when the daemon refused the request before it started.
        result: Result<kanto_contracts::conversations::ChatGoal, (bool, String)>,
        plan_after: Option<String>,
    },
    CommandResult(u64, Result<String, String>),
    CancellationResult(u64, Result<(), String>),
}

impl RuntimeEvent {
    pub(crate) fn generation(&self) -> u64 {
        match self {
            Self::Transcript(generation, _)
            | Self::Agent(generation, _)
            | Self::SequencedAgent(generation, _, _)
            | Self::Failed(generation, _)
            | Self::CommandResult(generation, _)
            | Self::CancellationResult(generation, _)
            | Self::Started { generation, .. }
            | Self::SubmissionFailed { generation, .. }
            | Self::SubmissionAccessChanged { generation, .. }
            | Self::OriginalAccepted { generation, .. }
            | Self::OriginalObserved { generation, .. }
            | Self::RunSnapshot { generation, .. }
            | Self::AccessLoaded { generation, .. }
            | Self::GoalResult { generation, .. } => *generation,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::connection::ResourceContext;
    use kanto_client::http::HttpConnection;

    fn session() -> Session {
        Session::new(
            HttpConnection::new("http://localhost:8192", "fixture-token")
                .unwrap()
                .into(),
            ResourceContext {
                runtime_id: "fixture".into(),
                principal_id: "fixture".into(),
                project_directory_id: Some("project".into()),
            },
        )
    }

    #[test]
    fn routing_uses_actual_session_epoch_and_every_ui_generation() {
        let first = session();
        let owner = RequestOwner::capture(TabId(1), &first, 2, 3, 4);
        assert!(owner.is_current(TabId(1), &first.clone(), 2, 3));
        assert!(!owner.is_current(TabId(1), &session(), 2, 3));
        assert!(!owner.is_current(TabId(2), &first, 2, 3));
        assert!(!owner.is_current(TabId(1), &first, 3, 3));
        assert!(!owner.is_current(TabId(1), &first, 2, 4));
        assert_eq!(owner.source_chat, 4);
    }

    #[test]
    fn envelope_keeps_subscription_sequence_and_run_ticket() {
        let envelope = RuntimeEnvelope {
            owner: RequestOwner::capture(TabId(1), &session(), 0, 7, 4),
            payload: RuntimeEvent::SequencedAgent(
                7,
                RunTicket {
                    run_id: "run".into(),
                    chat_id: 4,
                    accepted_sequence: 20,
                },
                SequencedAgentEvent {
                    sequence: 23,
                    event: AgentEvent::RunCompleted,
                },
            ),
        };
        assert_eq!(envelope.sequence(), Some(23));
        assert_eq!(envelope.payload.generation(), 7);
    }
}
