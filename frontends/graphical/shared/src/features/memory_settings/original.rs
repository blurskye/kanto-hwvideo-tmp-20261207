//! Retain the original request for status checks and idempotent recovery.
use super::*;
use kanto_client::{
    connection::ClientError,
    context_memory::original::{reference, MemoryOperationsConnection},
};

pub(super) fn capture(intent: MemoryOperationIntent) -> Result<OriginalOperation, ClientError> {
    let app = consume_context::<Signal<AppState>>();
    let source = run_view::capture(app);
    let identity = source
        .identity()
        .filter(|i| i.is_valid())
        .ok_or(ClientError::Unauthorized)?;
    if !source.runtime_current() {
        return Err(ClientError::StaleContext);
    }
    let reference = reference(identity.runtime_id.clone(), &intent)?;
    let project_edit = intent
        .chat_id()
        .map(|_| app.peek().ui.project_selection_view.clone());
    Ok(OriginalOperation {
        source,
        submitted: SubmitMemoryOperation { reference, intent },
        project_edit,
    })
}
pub(super) fn operation_id() -> Result<String, ClientError> {
    let source = run_view::capture(consume_context::<Signal<AppState>>());
    let identity = source
        .identity()
        .filter(|i| i.is_valid())
        .ok_or(ClientError::Unauthorized)?;
    let value = crate::platform::submission_identity::new_reference(&identity.runtime_id)
        .map_err(|_| ClientError::InvalidRequest)?;
    Ok(format!("memory:{}:{}", value.runtime_id, value.nonce))
}
struct Read {
    source: run_view::Source,
    view: crate::features::session::operations::View,
    project_edit: Option<crate::features::draft::Edit>,
}
impl Read {
    fn capture(original: &OriginalOperation) -> Result<Self, ClientError> {
        let app = consume_context::<Signal<AppState>>();
        let source = run_view::capture(app);
        let identity = source
            .identity()
            .filter(|i| i.is_valid())
            .ok_or(ClientError::Unauthorized)?;
        let old = original
            .source
            .identity()
            .ok_or(ClientError::Unauthorized)?;
        if identity.runtime_id != original.submitted.reference.runtime_id
            || identity.principal_id != old.principal_id
        {
            return Err(ClientError::StaleContext);
        }
        let view = crate::features::session::operations::View::capture(&app.peek());
        let project_edit = original
            .submitted
            .intent
            .chat_id()
            .map(|_| app.peek().ui.project_selection_view.clone());
        Ok(Self {
            source,
            view,
            project_edit,
        })
    }
    fn current(&self) -> bool {
        self.source.authority_current()
            && self.view.current(self.source.app)
            && self.project_edit.as_ref().is_none_or(|edit| {
                self.source.retained_view_current()
                    && self.source.app.peek().ui.project_selection_view == *edit
            })
    }
    async fn status(
        &self,
        original: &OriginalOperation,
    ) -> Result<MemoryOperationStatus, ClientError> {
        if !self.current() {
            return Err(ClientError::StaleContext);
        }
        self.source.revalidate_retained().await?;
        if !self.current() {
            return Err(ClientError::StaleContext);
        }
        let endpoint = self.source.retained_endpoint()?;
        let mut result = endpoint
            .memory_operation_status(original.submitted.reference.clone())
            .await;
        if matches!(&result, Ok(status) if status.matches(&original.submitted) && matches!(status.outcome, MemoryOperationOutcome::NotObserved))
        {
            self.source.revalidate_retained().await?;
            if !self.current()
                || !original.source.root_current()
                || !original.source.authority_current()
                || original.project_edit.as_ref().is_some_and(|edit| {
                    !original.source.retained_view_current()
                        || self.source.app.peek().ui.project_selection_view != *edit
                })
            {
                return Err(ClientError::StaleContext);
            }
            result = endpoint
                .submit_memory_operation(original.submitted.clone())
                .await;
        }
        self.source
            .revalidate_retained()
            .await
            .map_err(|_| ClientError::StaleContext)?;
        if !self.current() {
            return Err(ClientError::StaleContext);
        }
        result
    }
}
fn same(a: &OriginalOperation, b: &OriginalOperation) -> bool {
    a.submitted.reference == b.submitted.reference
}

pub(super) fn settle_settings(
    mut draft: Signal<Option<SettingsDraft>>,
    flight: &SettingsFlight,
    original: &OriginalOperation,
    status: MemoryOperationStatus,
) -> bool {
    if !status.matches(&original.submitted) || !status.definitive() {
        return false;
    }
    draft.with_mut(|slot| {
        let Some(d) = slot else {
            return false;
        };
        if !d.owns(flight) || !d.original.as_ref().is_some_and(|o| same(o, original)) {
            return false;
        }
        // Custody may settle while newer text/composition stays exact. Saved base
        // projection still requires original scope and revision; never equality.
        if let MemoryOperationOutcome::ConfirmedSettings(saved) = &status.outcome {
            if original.source.root_current()
                && original.source.authority_current()
                && d.base.revision == flight.request.revision
            {
                d.accept(saved.clone());
            }
        }
        d.receipt = Some(status);
        d.pending = false;
        d.flight = None;
        d.checking = false;
        true
    })
}
pub(super) fn check_settings(
    mut draft: Signal<Option<SettingsDraft>>,
    mut error: Signal<Option<String>>,
) {
    let Some(d) = draft.peek().clone().filter(|d| d.pending && !d.checking) else {
        return;
    };
    let (Some(flight), Some(original)) = (d.flight, d.original) else {
        return;
    };
    let read = match Read::capture(&original) {
        Ok(read) => read,
        Err(_) => {
            error.set(Some(
                "Sign in on the same machine to see if it saved.".into(),
            ));
            return;
        }
    };
    draft.with_mut(|d| {
        if let Some(d) = d {
            d.checking = true;
        }
    });
    read.source.clone().spawn(async move {
        let result = read.status(&original).await;
        let owns = draft.peek().as_ref().is_some_and(|d| {
            d.owns(&flight) && d.original.as_ref().is_some_and(|o| same(o, &original))
        });
        if !owns {
            return;
        }
        match result {
            Ok(status) if settle_settings(draft, &flight, &original, status.clone()) => error.set(
                if matches!(status.outcome, MemoryOperationOutcome::Refused(_)) {
                    Some("The save was refused; review your edits before saving again.".into())
                } else {
                    None
                },
            ),
            _ => error.set(Some("Still checking whether it saved.".into())),
        }
        draft.with_mut(|d| {
            if let Some(d) = d {
                if d.owns(&flight) {
                    d.checking = false;
                }
            }
        });
    });
}
pub(super) fn settle_record(
    mut editor: Signal<RecordEditor>,
    flight: &RecordFlight,
    original: &OriginalOperation,
    status: MemoryOperationStatus,
    mut records: Signal<RecordPages>,
) -> bool {
    if !status.matches(&original.submitted) || !status.definitive() {
        return false;
    }
    editor.with_mut(|e| {
        if !e.owns(flight) || !e.original.as_ref().is_some_and(|o| same(o, original)) {
            return false;
        }
        if let MemoryOperationOutcome::ConfirmedMemory(saved) = &status.outcome {
            // A correction records its own source; deletion keeps the old sources.
            if e.base.version == flight.request.version()
                && (saved.scope != e.base.scope
                    || saved.scope_id != e.base.scope_id
                    || (matches!(flight.request, RecordRequest::Delete { .. })
                        && saved.sources != e.base.sources))
            {
                return false;
            }
            if flight.owner.current()
                && e.base.id == saved.id
                && e.base.version == flight.request.version()
            {
                // No input assignment, even for a positive correction ACK: keep
                // SAME native receiver, exact text, composition and Undo.
                if saved.lifecycle == kanto_contracts::memory::MemoryLifecycle::Deleted
                    && e.edit == flight.edit
                    && !e.composing
                    && !e.dirty()
                {
                    // A pristine original editor's exact deletion receipt is
                    // acknowledged. Preexisting/newer/ABA corrections are NOT.
                    // Keep the SAME native input text/Undo; no value assignment.
                    e.settled_deletion_edit = Some(flight.edit);
                }
                e.base = saved.clone();
                records.with_mut(|p| {
                    if let Some(page) = &mut p.page {
                        if saved.lifecycle == kanto_contracts::memory::MemoryLifecycle::Deleted {
                            page.records.retain(|m| m.id != saved.id);
                        } else if let Some(old) = page.records.iter_mut().find(|m| m.id == saved.id)
                        {
                            if old.version <= saved.version {
                                *old = saved.clone();
                            }
                        }
                    }
                    if let Some(old) = p.retained.iter_mut().find(|m| m.observed.id == saved.id) {
                        if old.observed.version <= saved.version {
                            old.observed = saved.clone();
                        }
                    }
                });
            }
        }
        e.receipt = Some(status);
        e.flight = None;
        e.checking = false;
        true
    })
}
pub(super) fn check_record(
    mut editor: Signal<RecordEditor>,
    records: Signal<RecordPages>,
    mut error: Signal<Option<String>>,
) {
    let e = editor.peek().clone();
    if e.checking {
        return;
    }
    let (Some(flight), Some(original)) = (e.flight, e.original) else {
        return;
    };
    let read = match Read::capture(&original) {
        Ok(read) => read,
        Err(_) => {
            error.set(Some(
                "Sign in on the same machine to see if the memory changed.".into(),
            ));
            return;
        }
    };
    editor.write().checking = true;
    read.source.clone().spawn(async move {
        let result = read.status(&original).await;
        if !editor.peek().owns(&flight) {
            return;
        }
        match result {
            Ok(status) if settle_record(editor, &flight, &original, status.clone(), records) => {
                error.set(
                    if matches!(status.outcome, MemoryOperationOutcome::Refused(_)) {
                        Some("The change was refused; review the saved memory.".into())
                    } else {
                        None
                    },
                )
            }
            _ => error.set(Some("Still checking whether it changed.".into())),
        }
        if editor.peek().owns(&flight) {
            editor.write().checking = false;
        }
    });
}
