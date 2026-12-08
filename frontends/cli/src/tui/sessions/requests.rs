//! Capture request owners and resolve replies against their original tab and epoch.

use super::{
    scope, CapturedRequest, RequestKind, RequestOwner, RetainedSessions, RunObservation,
    SessionError, SessionState, TabId,
};

impl<T, W> RetainedSessions<T, W> {
    /// Typed leaf outcomes use the same ledger as RuntimeEnvelope. Read results
    /// expire on navigation; issued effects retain their originating custody.
    pub(crate) fn with_request<R>(
        &mut self,
        owner: &RequestOwner,
        apply: impl FnOnce(&mut SessionState<T, W>) -> R,
    ) -> Option<R> {
        let state = self.get_mut(owner.tab)?;
        state.request_matches(owner)?;
        Some(apply(state))
    }

    pub(crate) fn capture_request(
        &mut self,
        id: TabId,
        kind: RequestKind,
    ) -> Result<RequestOwner, SessionError> {
        let state = self.get_mut(id).ok_or(SessionError::MissingTab)?;
        if state.closed && kind == RequestKind::View {
            return Err(SessionError::StaleOwner);
        }
        if kind == RequestKind::Run && state.run.is_none() {
            return Err(SessionError::InvalidSnapshot);
        }
        let generation = state
            .request_generation
            .checked_add(1)
            .ok_or(SessionError::GenerationExhausted)?;
        let owner = RequestOwner::capture(
            id,
            &state.session,
            state.selection_generation,
            generation,
            state.chat_id,
        );
        let run_ticket = state.run.as_ref().map(|run| run.ticket.clone());
        if kind == RequestKind::Run {
            // Explicit reconnect replaces the reader, never the accepted run.
            state
                .requests
                .retain(|_, request| request.kind != RequestKind::Run);
        }
        state.request_generation = generation;
        state.requests.insert(
            generation,
            CapturedRequest {
                owner: owner.clone(),
                kind,
                run_ticket,
            },
        );
        Ok(owner)
    }

    /// A goal-create receipt may materialize an unsent owner without a run.
    /// It is still the same Editor/owner; never open a second private draft.
    pub(crate) fn bind_goal(
        &mut self,
        owner: &RequestOwner,
        chat_id: i64,
    ) -> Result<(), SessionError> {
        if chat_id <= 0 {
            return Err(SessionError::InvalidSnapshot);
        }
        let state = self.get(owner.tab).ok_or(SessionError::MissingTab)?;
        let request = state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        if request.kind != RequestKind::Mutation || (state.chat_id != 0 && state.chat_id != chat_id)
        {
            return Err(SessionError::InvalidSnapshot);
        }
        if self.slots.iter().any(|other| {
            other.id != owner.tab
                && other.chat_id == chat_id
                && scope(&other.session) == scope(&owner.session)
        }) {
            return Err(SessionError::ChatAlreadyRetained);
        }
        let state = self.get_mut(owner.tab).unwrap();
        if state.chat_id == 0 {
            state.chat_id = chat_id;
            state.title = format!("Chat {chat_id}");
        }
        Ok(())
    }

    /// Remove only an exactly matched request after its effect/read is resolved.
    /// Submission custody requires authoritative refusal/admission instead.
    pub(crate) fn finish_request(&mut self, owner: &RequestOwner) -> Result<(), SessionError> {
        let state = self.get_mut(owner.tab).ok_or(SessionError::MissingTab)?;
        let request = state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        if request.kind == RequestKind::Submission {
            return Err(SessionError::SubmissionUnresolved);
        }
        if request.kind == RequestKind::Run
            && state.run.as_ref().is_some_and(RunObservation::unresolved)
        {
            return Err(SessionError::RunUnresolved);
        }
        state.requests.remove(&owner.request_generation);
        Ok(())
    }
}
