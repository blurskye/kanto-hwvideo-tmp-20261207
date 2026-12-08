//! Retain, select, close and retire tabs without replacing their private owners.

use super::{
    same_epoch, scope, CloseBlockers, CloseResolution, RequestKind, ResourceBlockers,
    RetainedSessions, RunEnding, Session, SessionError, SessionState, TabId, TabProjection,
};

impl<T, W> RetainedSessions<T, W> {
    pub(crate) fn get(&self, id: TabId) -> Option<&SessionState<T, W>> {
        self.slots
            .iter()
            .find(|state| state.id == id)
            .map(Box::as_ref)
    }
    pub(crate) fn get_mut(&mut self, id: TabId) -> Option<&mut SessionState<T, W>> {
        self.slots
            .iter_mut()
            .find(|state| state.id == id)
            .map(Box::as_mut)
    }
    pub(crate) fn states(&self) -> impl Iterator<Item = &SessionState<T, W>> {
        self.slots.iter().map(Box::as_ref)
    }

    pub(crate) fn states_mut(&mut self) -> impl Iterator<Item = &mut SessionState<T, W>> {
        self.slots.iter_mut().map(Box::as_mut)
    }

    fn selected_state(&self) -> Option<&SessionState<T, W>> {
        self.selected.and_then(|id| self.get(id))
    }
    pub(crate) fn selected(&self, current: &Session) -> Option<&SessionState<T, W>> {
        self.selected_state()
            .filter(|state| same_epoch(&state.session, current))
    }
    pub(crate) fn selected_mut(&mut self, current: &Session) -> Option<&mut SessionState<T, W>> {
        let id = self.selected?;
        self.get_mut(id)
            .filter(|state| same_epoch(&state.session, current))
    }

    fn ensure_scope(session: &Session) -> Result<(), SessionError> {
        let value = scope(session);
        if value.0.is_empty() || value.1.is_empty() {
            return Err(SessionError::WrongScope);
        }
        // Labels route scope; the actual transport/epoch remains mandatory.
        // Labels never reconstitute authentication or authorize backend effects.
        Ok(())
    }

    fn insert(
        &mut self,
        session: &Session,
        chat_id: i64,
        owners: (T, W),
    ) -> Result<TabId, SessionError> {
        let id = TabId(self.next_id);
        let next_id = self
            .next_id
            .checked_add(1)
            .ok_or(SessionError::GenerationExhausted)?;
        self.slots.push(Box::new(SessionState::new(
            id, session, chat_id, owners.0, owners.1,
        )));
        self.next_id = next_id;
        self.activate(id, session)?;
        Ok(id)
    }

    /// Closing the last view needs a new empty home without implicitly
    /// reopening the slot the user just explicitly retained and closed.
    pub(crate) fn fresh_draft(
        &mut self,
        session: &Session,
        owners: (T, W),
    ) -> Result<TabId, SessionError> {
        Self::ensure_scope(session)?;
        self.insert(session, 0, owners)
    }

    /// New is local and idempotent: reuse the last unsent owner, even if dirty.
    /// An uncertain submission is not an unsent draft and cannot be reused.
    pub(crate) fn new_draft(
        &mut self,
        session: &Session,
        make_owners: impl FnOnce() -> (T, W),
    ) -> Result<TabId, SessionError> {
        Self::ensure_scope(session)?;
        let reusable = self
            .slots
            .iter()
            .rev()
            .find(|state| {
                state.chat_id == 0
                    && state.pending.is_none()
                    && state.run.is_none()
                    && !state.requests.values().any(|r| r.kind != RequestKind::View)
                    && same_epoch(&state.session, session)
            })
            .map(|state| state.id);
        if let Some(id) = reusable {
            self.reopen(id, session)?;
            return Ok(id);
        }
        self.insert(session, 0, make_owners())
    }

    /// Reserve an owner for real history loading; no create_chat call. Nothing
    /// is rendered as loaded until install_snapshot succeeds for this request.
    pub(crate) fn open_chat(
        &mut self,
        session: &Session,
        chat_id: i64,
        make_owners: impl FnOnce() -> (T, W),
    ) -> Result<TabId, SessionError> {
        if chat_id <= 0 {
            return Err(SessionError::InvalidSnapshot);
        }
        Self::ensure_scope(session)?;
        if let Some(id) = self
            .slots
            .iter()
            .find(|state| state.chat_id == chat_id && same_epoch(&state.session, session))
            .map(|state| state.id)
        {
            self.reopen(id, session)?;
            return Ok(id);
        }
        // Same chat numbers on different machines/principals are distinct.
        // A new epoch cannot duplicate custody within the SAME owning scope.
        if self
            .slots
            .iter()
            .any(|state| state.chat_id == chat_id && scope(&state.session) == scope(session))
        {
            return Err(SessionError::ChatAlreadyRetained);
        }
        self.insert(session, chat_id, make_owners())
    }

    pub(crate) fn activate(&mut self, id: TabId, current: &Session) -> Result<(), SessionError> {
        let target = self.get(id).ok_or(SessionError::MissingTab)?;
        if target.closed {
            return Err(SessionError::MissingTab);
        }
        if !same_epoch(&target.session, current) {
            return Err(SessionError::WrongScope);
        }
        if self.selected == Some(id) {
            return Ok(());
        }
        if let Some(old) = self.selected {
            self.get_mut(old).unwrap().bump_selection();
        }
        self.get_mut(id).unwrap().bump_selection();
        self.selected = Some(id);
        Ok(())
    }

    /// Swap display positions only; keep selection generations and boxed owners intact.
    pub(crate) fn move_selected(&mut self, current: &Session, right: bool) {
        let visible: Vec<_> = self
            .slots
            .iter()
            .enumerate()
            .filter(|(_, state)| !state.closed && same_epoch(&state.session, current))
            .map(|(index, _)| index)
            .collect();
        let Some(at) = visible
            .iter()
            .position(|index| Some(self.slots[*index].id) == self.selected)
        else {
            return;
        };
        let next = if right {
            (at + 1).min(visible.len() - 1)
        } else {
            at.saturating_sub(1)
        };
        self.slots.swap(visible[at], visible[next]);
    }

    pub(crate) fn tabs(
        &self,
        current: &Session,
        resources: impl Fn(&T, &W) -> ResourceBlockers,
    ) -> Vec<TabProjection<'_>> {
        self.slots
            .iter()
            .filter(|state| !state.closed && same_epoch(&state.session, current))
            .map(|state| {
                let blockers = state.blockers(resources(&state.transcript, &state.workbench));
                TabProjection {
                    id: state.id,
                    title: &state.title,
                    selected: self.selected == Some(state.id),
                    indicator: if state
                        .pending
                        .as_ref()
                        .is_some_and(|receipt| receipt.uncertain)
                    {
                        "unconfirmed"
                    } else if state.pending.is_some() {
                        "starting"
                    } else if blockers.pending_effect {
                        "unconfirmed operation"
                    } else if state.run.as_ref().is_some_and(|run| {
                        run.unresolved()
                            && (run.transport_error.is_some()
                                || run.ending == Some(RunEnding::Disconnected))
                    }) {
                        "unconfirmed"
                    } else if blockers.live {
                        "live"
                    } else if blockers.dirty {
                        "dirty"
                    } else {
                        match state.run.as_ref().and_then(|run| run.ending) {
                            Some(RunEnding::Completed) => "completed",
                            Some(
                                RunEnding::Cancelled | RunEnding::Failed | RunEnding::Interrupted,
                            ) => "failed",
                            _ => "", // No run/history framing is not proof of completion.
                        }
                    },
                }
            })
            .collect()
    }

    pub(crate) fn close(
        &mut self,
        id: TabId,
        resolution: CloseResolution,
        resources: ResourceBlockers,
    ) -> Result<(), SessionError> {
        let state = self.get(id).ok_or(SessionError::MissingTab)?;
        if state.closed {
            return Ok(());
        }
        let blockers = state.blockers(resources);
        if resolution == CloseResolution::IfSafe && blockers.any() {
            return Err(SessionError::Guarded(blockers));
        }
        // Closing a view does not stop its work.
        let session = state.session.clone();
        let fallback = self
            .slots
            .iter()
            .rev()
            .find(|state| !state.closed && state.id != id && same_epoch(&state.session, &session))
            .map(|state| state.id);
        let state = self.get_mut(id).unwrap();
        state.bump_selection();
        state.closed = true;
        self.closed_order.retain(|closed| *closed != id);
        self.closed_order.push(id);
        if self.selected == Some(id) {
            self.selected = None;
            if let Some(fallback) = fallback {
                self.activate(fallback, &session)?;
            }
        }
        Ok(())
    }

    fn reopen(&mut self, id: TabId, current: &Session) -> Result<(), SessionError> {
        let state = self.get(id).ok_or(SessionError::MissingTab)?;
        if !same_epoch(&state.session, current) {
            return Err(SessionError::WrongScope);
        }
        self.get_mut(id).unwrap().closed = false;
        self.closed_order.retain(|closed| *closed != id);
        self.activate(id, current)
    }

    pub(crate) fn reopen_last(&mut self, current: &Session) -> Result<Option<TabId>, SessionError> {
        let id = self.closed_order.iter().rev().copied().find(|id| {
            self.get(*id)
                .is_some_and(|state| same_epoch(&state.session, current))
        });
        let Some(id) = id else {
            return Ok(None);
        };
        self.reopen(id, current)?;
        Ok(Some(id))
    }

    /// What retiring one scope would have to resolve first, read without changing
    /// any tab. A refused machine switch therefore leaves every tab where it was.
    pub(crate) fn scope_blockers(
        &self,
        runtime: &str,
        principal: &str,
        resources: impl Fn(&T, &W) -> ResourceBlockers,
    ) -> CloseBlockers {
        let mut all = CloseBlockers::default();
        for state in self.slots.iter().filter(|state| {
            state.session.context().runtime_id == runtime
                && state.session.context().principal_id == principal
        }) {
            let blockers = state.blockers(resources(&state.transcript, &state.workbench));
            all.dirty |= blockers.dirty;
            all.live |= blockers.live;
            all.unconfirmed |= blockers.unconfirmed;
            all.pending_effect |= blockers.pending_effect;
        }
        all
    }

    /// All slots (including closed custody) must be resolved before forgetting
    /// private state or changing runtime/principal. Caller obtains real W/T
    /// dirty/live/pending-effect facts. No implicit stop, save, discard or retry.
    pub(crate) fn retire_scope(
        &mut self,
        runtime: &str,
        principal: &str,
        resources: impl Fn(&T, &W) -> ResourceBlockers,
    ) -> Result<(), SessionError> {
        let matches_scope = |state: &SessionState<T, W>| {
            state.session.context().runtime_id == runtime
                && state.session.context().principal_id == principal
        };
        if !self.slots.iter().any(|state| matches_scope(state)) {
            return Err(SessionError::WrongScope);
        }
        let all = self.scope_blockers(runtime, principal, resources);
        if all.any() {
            return Err(SessionError::Guarded(all));
        }
        if self.selected_state().is_some_and(matches_scope) {
            self.selected = None;
        }
        self.slots.retain(|state| !matches_scope(state));
        let remaining: Vec<_> = self.slots.iter().map(|state| state.id).collect();
        self.closed_order.retain(|id| remaining.contains(id));
        // Tab IDs are never reused, even across retired principals.
        Ok(())
    }
}
