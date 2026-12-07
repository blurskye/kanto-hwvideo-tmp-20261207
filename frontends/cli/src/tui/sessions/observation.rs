//! Apply captured run events and install coherent history and run snapshots.

use super::snapshot::ChatSnapshot;
use super::{
    same_epoch, ClientError, ReconcileResult, RequestKind, RequestOwner, RetainedSessions,
    RunObservation, RunTicket, RuntimeEnvelope, RuntimeEvent, Session, SessionError, SessionState,
    ValidatedChatSnapshot,
};
use crate::tui::observation::RunResume;
use kanto_frontend_shared::conversations::ending::ending_from_event;

impl<T, W> SessionState<T, W> {
    pub(in crate::tui) fn follow_continuation(&mut self, run_id: String) -> bool {
        if self.closed
            || self.pending.is_some()
            || self
                .run
                .as_ref()
                .is_some_and(|run| run.unresolved() || run.ticket.run_id == run_id)
        {
            return false;
        }
        self.run = Some(RunObservation {
            ticket: RunTicket {
                run_id,
                chat_id: self.chat_id,
                accepted_sequence: 0,
            },
            cursor: 0,
            ending: None,
            transport_error: None,
        });
        true
    }
}

impl<T, W> RetainedSessions<T, W> {
    /// One existing reducer is called with the captured origin, never with the
    /// selected state. Cursor/terminal custody commits only after it succeeds.
    pub(crate) fn reconcile(
        &mut self,
        envelope: &RuntimeEnvelope,
        current: &Session,
        reduce: impl FnOnce(&mut SessionState<T, W>, &RuntimeEvent) -> Result<(), ClientError>,
    ) -> Result<ReconcileResult, ClientError> {
        let visible = self.selected == Some(envelope.owner.tab)
            && same_epoch(&envelope.owner.session, current);
        let Some(state) = self.get_mut(envelope.owner.tab) else {
            return Ok(ReconcileResult::Stale);
        };
        let Some(request) = state.request_matches(&envelope.owner) else {
            return Ok(ReconcileResult::Stale);
        };
        let kind = request.kind;
        if kind == RequestKind::Run
            && request.run_ticket.as_ref() != state.run.as_ref().map(|run| &run.ticket)
        {
            return Ok(ReconcileResult::WrongRun);
        }
        if matches!(&envelope.payload, RuntimeEvent::CancellationResult(_, _))
            && !request
                .run_ticket
                .as_ref()
                .zip(state.run.as_ref())
                .is_some_and(|(captured, run)| {
                    captured.run_id == run.ticket.run_id && captured.chat_id == run.ticket.chat_id
                })
        {
            return Ok(ReconcileResult::WrongRun);
        }
        if envelope.payload.generation() != envelope.owner.request_generation {
            return Ok(ReconcileResult::Stale);
        }
        // A correctly stamped command still cannot masquerade as a run frame.
        let allowed = match &envelope.payload {
            RuntimeEvent::Started { chat_id, .. } => {
                kind == RequestKind::Submission
                    && (*chat_id > 0 && (state.chat_id == 0 || state.chat_id == *chat_id))
            }
            RuntimeEvent::SubmissionFailed { .. }
            | RuntimeEvent::SubmissionAccessChanged { .. }
            | RuntimeEvent::OriginalAccepted { .. }
            | RuntimeEvent::OriginalObserved { .. } => kind == RequestKind::Submission,
            RuntimeEvent::Agent(_, _) | RuntimeEvent::SequencedAgent(_, _, _) => {
                kind == RequestKind::Run
            }
            RuntimeEvent::RunSnapshot { .. } => false, // dedicated acknowledged snapshot installation below
            RuntimeEvent::CancellationResult(_, _) => kind == RequestKind::Mutation,
            RuntimeEvent::AccessLoaded { chat_id, .. } => {
                kind == RequestKind::View && *chat_id == state.chat_id
            }
            RuntimeEvent::GoalResult { source_chat, .. } => {
                matches!(kind, RequestKind::View | RequestKind::Mutation)
                    && *source_chat == envelope.owner.source_chat
            }
            RuntimeEvent::Transcript(_, rows) => {
                kind == RequestKind::View && rows.iter().all(|row| row.chat_id == state.chat_id)
            }
            RuntimeEvent::CommandResult(_, _) => {
                matches!(kind, RequestKind::View | RequestKind::Mutation)
            }
            RuntimeEvent::Failed(_, _) => true,
        };
        if !allowed {
            return Ok(ReconcileResult::Stale);
        }
        let sequence = envelope.sequence();
        let event = match &envelope.payload {
            RuntimeEvent::SequencedAgent(_, ticket, event) => {
                let Some(run) = &state.run else {
                    return Ok(ReconcileResult::WrongRun);
                };
                if &run.ticket != ticket || ticket.chat_id != state.chat_id {
                    return Ok(ReconcileResult::WrongRun);
                }
                // Sparse unfinished snapshot replay at/below the floor belongs
                // to the real transcript reducer's dedup, not this live cursor.
                if event.sequence > ticket.accepted_sequence && event.sequence <= run.cursor {
                    return Ok(ReconcileResult::Duplicate);
                }
                Some(&event.event)
            }
            RuntimeEvent::Agent(_, event) if state.run.is_some() => Some(event),
            RuntimeEvent::Agent(_, _) => return Ok(ReconcileResult::WrongRun),
            _ => None,
        };
        // A durable outcome is immutable even if the reader subsequently fails.
        // Transport trouble is retained separately, without calling a reducer
        // that would turn a settled attempt into disconnected/failed.
        if let RuntimeEvent::Failed(_, error) = &envelope.payload {
            if kind == RequestKind::Run {
                if let Some(run) = &mut state.run {
                    run.transport_error = Some(error.clone());
                    if !run.unresolved() {
                        return Ok(ReconcileResult::Applied { visible });
                    }
                }
            }
        }
        reduce(state, &envelope.payload)?;
        if let Some(event) = event {
            if let Some(run) = &mut state.run {
                if let Some(sequence) = sequence {
                    run.cursor = run.cursor.max(sequence);
                }
                if run.unresolved() {
                    if let Some(ending) = ending_from_event(event) {
                        run.ending = Some(ending);
                    }
                }
            }
        }
        Ok(ReconcileResult::Applied { visible })
    }

    /// Install on the SAME request/run/session, including hidden/closed owners.
    pub(crate) fn install_retry(
        &mut self,
        owner: &RequestOwner,
        ticket: RunTicket,
    ) -> Result<(), SessionError> {
        let state = self.get_mut(owner.tab).ok_or(SessionError::MissingTab)?;
        let request = state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        if request.kind != RequestKind::Mutation
            || state.chat_id != ticket.chat_id
            || state.pending.is_some()
            || state.run.as_ref().is_some_and(RunObservation::unresolved)
        {
            return Err(SessionError::InvalidSnapshot);
        }
        state
            .requests
            .retain(|_, request| request.kind != RequestKind::Run);
        state.run = Some(RunObservation {
            cursor: 0,
            ticket,
            ending: None,
            transport_error: None,
        });
        Ok(())
    }

    /// Projection must preflight canonical bindings before any mutation. A
    /// changed floor is committed only with that coherent projection, never by
    /// substituting a newer snapshot cursor for an applied event/terminal fact.
    pub(crate) fn install_run_observation(
        &mut self,
        owner: &RequestOwner,
        ticket: &RunTicket,
        applied_cursor: i64,
        project: impl FnOnce(&mut SessionState<T, W>) -> anyhow::Result<RunResume>,
    ) -> anyhow::Result<RunResume> {
        let state = self.get_mut(owner.tab).ok_or(SessionError::MissingTab)?;
        let request = state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        let run = state.run.as_ref().ok_or(SessionError::InvalidSnapshot)?;
        anyhow::ensure!(
            request.kind == RequestKind::Run
                && request.run_ticket.as_ref() == Some(ticket)
                && &run.ticket == ticket
                && run.cursor == applied_cursor
                && state.chat_id == ticket.chat_id,
            "This view is out of date. Nothing was sent again."
        );
        let resume = project(state)?;
        anyhow::ensure!(
            resume.ticket.run_id == ticket.run_id
                && resume.ticket.chat_id == ticket.chat_id
                && resume.ticket.accepted_sequence >= applied_cursor,
            "Couldn't load the run."
        );
        let run = state.run.as_mut().unwrap();
        run.ticket = resume.ticket.clone();
        run.cursor = run.cursor.max(resume.ticket.accepted_sequence);
        run.transport_error = None;
        state
            .requests
            .get_mut(&owner.request_generation)
            .unwrap()
            .run_ticket = Some(resume.ticket.clone());
        // Ending and requested stop remain unchanged. Status is not a terminal event.
        Ok(resume)
    }

    /// Backend snapshot projection remains in T's real owner. Loading a settled
    /// chat requires no active run; project/preferences never come from globals.
    pub(crate) fn install_snapshot(
        &mut self,
        snapshot: ValidatedChatSnapshot,
        project: impl FnOnce(&mut T, &ChatSnapshot),
    ) -> Result<(), SessionError> {
        let snapshot = snapshot.snapshot();
        let owner = snapshot.owner();
        let state = self.get_mut(owner.tab).ok_or(SessionError::MissingTab)?;
        let request = state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        if request.kind != RequestKind::View || state.chat_id != owner.source_chat {
            return Err(SessionError::StaleOwner);
        }
        if state.pending.is_some() {
            return Err(SessionError::SubmissionUnresolved);
        }
        if state.run.as_ref().is_some_and(RunObservation::unresolved) {
            return Err(SessionError::RunUnresolved);
        }
        project(&mut state.transcript, snapshot);
        state.saved_next_access = snapshot.runtime().and_then(|row| row.access_scope);
        state.saved_runtime = snapshot.runtime().cloned();
        state.chat_project = snapshot.history().project.clone();
        state.run = snapshot.active().map(|active| RunObservation {
            ticket: RunTicket {
                run_id: active.run_id.clone(),
                chat_id: active.chat_id,
                accepted_sequence: active.snapshot_sequence,
            },
            cursor: active.snapshot_sequence,
            ending: None,
            transport_error: None,
        });
        state.snapshot_loaded = true;
        state.requests.remove(&owner.request_generation);
        Ok(())
    }
}
