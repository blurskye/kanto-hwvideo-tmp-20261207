//! Freeze next-send intent and retain submission state until exact admission or refusal.

use super::{
    scope, Admission, ComposerContext, PendingSend, RequestKind, RequestOwner, RetainedSessions,
    RunObservation, RunTicket, RuntimeEnvelope, RuntimeEvent, SessionError, SubmissionPreparation,
    TabId,
};
use kanto_contracts::runs::access::AccessScope;
use std::sync::{Arc, OnceLock};

impl SubmissionPreparation {
    pub(crate) fn owner(&self) -> &RequestOwner {
        &self.owner
    }
    pub(crate) fn access(&self) -> AccessScope {
        self.access
    }
    pub(crate) fn context(&self) -> &ComposerContext {
        &self.context
    }
    pub(crate) fn submitted(
        &self,
    ) -> Option<&kanto_contracts::runs::submissions::SubmitComposerRun> {
        self.submitted.get()
    }

    pub(crate) fn freeze_intent(
        &self,
        intent: kanto_contracts::runs::AgentChatIntent,
    ) -> Result<kanto_contracts::runs::AgentChatIntent, SessionError> {
        self.submitted
            .set(kanto_contracts::runs::submissions::SubmitComposerRun {
                reference: self.original_reference.clone(),
                intent: intent.clone(),
                composer_draft: None,
            })
            .map_err(|_| SessionError::SubmissionUnresolved)?;
        Ok(intent)
    }
}

impl<T, W> super::SessionState<T, W> {
    /// Capture the displayed choice; an unpinned send checks that it is still current.
    pub(crate) fn next_run_access(&self) -> AccessScope {
        self.context
            .selected_access
            .or(self.saved_next_access)
            .unwrap_or_default()
    }
}

impl<T, W> RetainedSessions<T, W> {
    pub(crate) fn begin_submission(
        &mut self,
        id: TabId,
        display: String,
    ) -> Result<RequestOwner, SessionError> {
        let state = self.get(id).ok_or(SessionError::MissingTab)?;
        if state.closed {
            return Err(SessionError::MissingTab);
        }
        if state.pending.is_some() {
            return Err(SessionError::SubmissionUnresolved);
        }
        if state.run.as_ref().is_some_and(RunObservation::unresolved) {
            return Err(SessionError::RunUnresolved);
        }
        let original_reference = crate::app::original::new_reference(&state.session)
            .map_err(|_| SessionError::IdentityUnavailable)?;
        let owner = self.capture_request(id, RequestKind::Submission)?;
        let state = self.get_mut(id).unwrap();
        state.pending = Some(PendingSend {
            owner: owner.clone(),
            access: state.next_run_access(),
            context: state.context.clone(),
            display,
            editor_revision: state.editor.revision(),
            uncertain: false,
            error: None,
            original_reference,
            submitted: Arc::new(OnceLock::new()),
            original_reading: false,
            preparation_claimed: false,
            consume_editor: true,
        });
        Ok(owner)
    }

    /// A captured command continuation is not a submission of whatever text
    /// the user has since entered. Retain that actual Editor/Undo/attachments;
    /// freeze the command's original next-run choices without a buffer swap.
    pub(crate) fn begin_followup(
        &mut self,
        id: TabId,
        display: String,
        context: ComposerContext,
    ) -> Result<RequestOwner, SessionError> {
        let owner = self.begin_submission(id, display)?;
        let state = self.get_mut(id).unwrap();
        let receipt = state.pending.as_mut().unwrap();
        receipt.access = context
            .selected_access
            .or(state.saved_next_access)
            .unwrap_or_default();
        receipt.context = context;
        receipt.consume_editor = false;
        Ok(owner)
    }

    /// Capture before spawn. Real access/default/project preparation uses the
    /// capture's actual Session. This is public intent, never admitted authority.
    pub(crate) fn capture_preparation(
        &mut self,
        owner: &RequestOwner,
    ) -> Result<SubmissionPreparation, SessionError> {
        let state = self.get_mut(owner.tab).ok_or(SessionError::MissingTab)?;
        state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        let receipt = state
            .pending
            .as_mut()
            .filter(|receipt| receipt.owner.request_generation == owner.request_generation)
            .ok_or(SessionError::StaleOwner)?;
        if receipt.preparation_claimed || receipt.uncertain {
            return Err(SessionError::SubmissionUnresolved);
        }
        receipt.preparation_claimed = true;
        Ok(SubmissionPreparation {
            owner: receipt.owner.clone(),
            access: receipt.access,
            context: receipt.context.clone(),
            original_reference: receipt.original_reference.clone(),
            submitted: receipt.submitted.clone(),
        })
    }

    pub(crate) fn submission_failed(
        &mut self,
        owner: &RequestOwner,
        definite: bool,
        message: String,
    ) -> Result<(), SessionError> {
        let state = self.get_mut(owner.tab).ok_or(SessionError::MissingTab)?;
        state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        let receipt = state
            .pending
            .as_mut()
            .filter(|receipt| receipt.owner.request_generation == owner.request_generation)
            .ok_or(SessionError::StaleOwner)?;
        if definite {
            state.pending = None;
            state.requests.remove(&owner.request_generation);
        } else {
            receipt.uncertain = true;
            receipt.error = Some(message);
        }
        // Neither failure restores text nor resets the actual editable owner.
        Ok(())
    }

    /// Status reads keep the ORIGINAL ledger ticket, including a closed slot.
    /// They never bind it to today's selected tab/session or prepare access again.
    pub(crate) fn begin_original_read(
        &mut self,
        id: TabId,
    ) -> Result<
        (
            RequestOwner,
            kanto_contracts::runs::submissions::SubmitComposerRun,
        ),
        SessionError,
    > {
        let state = self.get_mut(id).ok_or(SessionError::MissingTab)?;
        let receipt = state
            .pending
            .as_mut()
            .ok_or(SessionError::SubmissionUnresolved)?;
        if !receipt.uncertain || receipt.original_reading || receipt.submitted().is_none() {
            return Err(SessionError::SubmissionUnresolved);
        }
        let submitted = receipt
            .submitted()
            .ok_or(SessionError::SubmissionUnresolved)?
            .clone();
        receipt.original_reading = true;
        Ok((receipt.owner.clone(), submitted))
    }
    pub(crate) fn finish_original_read(
        &mut self,
        owner: &RequestOwner,
    ) -> Result<(), SessionError> {
        let state = self.get_mut(owner.tab).ok_or(SessionError::MissingTab)?;
        state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        let receipt = state
            .pending
            .as_mut()
            .filter(|receipt| receipt.owner.request_generation == owner.request_generation)
            .ok_or(SessionError::StaleOwner)?;
        receipt.original_reading = false;
        Ok(())
    }
    pub(crate) fn admit_original(
        &mut self,
        owner: &RequestOwner,
        accepted: &kanto_contracts::runs::submissions::ComposerSubmissionReceipt,
    ) -> Result<Admission, SessionError> {
        let state = self.get(owner.tab).ok_or(SessionError::MissingTab)?;
        state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        let pending = state.pending.as_ref().ok_or(SessionError::StaleOwner)?;
        let submitted = pending.submitted().ok_or(SessionError::InvalidSnapshot)?;
        if pending.owner.request_generation != owner.request_generation
            || accepted.reference.runtime_id != owner.session.context().runtime_id
            || !kanto_client::runs::submissions::receipt_matches(submitted, accepted)
        {
            return Err(SessionError::InvalidSnapshot);
        }
        self.admit(
            owner,
            RunTicket {
                run_id: accepted.run.run_id.clone(),
                chat_id: accepted.run.chat_id,
                accepted_sequence: 0,
            },
        )
    }

    /// Admission entry for foundation's Started payload; validates its exact
    /// generation before consuming custody. The floor is an ACTUAL applied
    /// snapshot cursor (0 if no event has been projected), never a guessed count.
    pub(crate) fn admit_started(
        &mut self,
        envelope: &RuntimeEnvelope,
        applied_snapshot_floor: i64,
    ) -> Result<Admission, SessionError> {
        let RuntimeEvent::Started {
            generation,
            run_id,
            chat_id,
        } = &envelope.payload
        else {
            return Err(SessionError::StaleOwner);
        };
        if *generation != envelope.owner.request_generation {
            return Err(SessionError::StaleOwner);
        }
        self.admit(
            &envelope.owner,
            RunTicket {
                run_id: run_id.clone(),
                chat_id: *chat_id,
                accepted_sequence: applied_snapshot_floor,
            },
        )
    }

    /// Promote the draft unless the chat already has a retained owner.
    /// Returning the receipt lets the transcript reducer insert the user row once.
    pub(crate) fn admit(
        &mut self,
        owner: &RequestOwner,
        ticket: RunTicket,
    ) -> Result<Admission, SessionError> {
        if ticket.chat_id <= 0 || ticket.run_id.is_empty() || ticket.accepted_sequence < 0 {
            return Err(SessionError::InvalidSnapshot);
        }
        let state = self.get(owner.tab).ok_or(SessionError::MissingTab)?;
        state
            .request_matches(owner)
            .ok_or(SessionError::StaleOwner)?;
        if state
            .pending
            .as_ref()
            .is_none_or(|receipt| receipt.owner.request_generation != owner.request_generation)
        {
            return Err(SessionError::StaleOwner);
        }
        if state.chat_id != 0 && state.chat_id != ticket.chat_id {
            return Err(SessionError::InvalidSnapshot);
        }
        let existing_tab = self
            .slots
            .iter()
            .find(|other| {
                other.id != owner.tab
                    && other.chat_id == ticket.chat_id
                    && scope(&other.session) == scope(&owner.session)
            })
            .map(|other| other.id);
        let state = self.get_mut(owner.tab).unwrap();
        let receipt = state.pending.take().unwrap();
        let unchanged = receipt.consume_editor
            && state.editor.revision() != u64::MAX
            && state.editor.revision() == receipt.editor_revision
            && state.context == receipt.context;
        if unchanged {
            state.editor.clear();
        }
        // New attachment/context edits are independent from this receipt.
        if unchanged {
            state.context.attachments.clear();
            state.clean_context = state.context.clone();
        }
        if existing_tab.is_some() {
            // A verified acceptance resolves the send, but never merges two drafts.
            state.requests.remove(&owner.request_generation);
            return Ok(Admission {
                receipt,
                cleared_unchanged_draft: unchanged,
                existing_tab,
            });
        }
        state.chat_id = ticket.chat_id;
        state.run = Some(RunObservation {
            cursor: ticket.accepted_sequence,
            ticket,
            ending: None,
            transport_error: None,
        });
        // The original source_chat (including draft 0) stays in the ledger.
        // No recapture of authority after draft -> chat promotion.
        state.requests.retain(|generation, request| {
            *generation == owner.request_generation || request.kind != RequestKind::Run
        });
        let request = state.requests.get_mut(&owner.request_generation).unwrap();
        request.kind = RequestKind::Run;
        request.run_ticket = state.run.as_ref().map(|run| run.ticket.clone());
        Ok(Admission {
            receipt,
            cleared_unchanged_draft: unchanged,
            existing_tab: None,
        })
    }
}
