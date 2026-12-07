//! Capture the saved document while an external editor owns it.
use super::store::{EditorScope, EditorStore};
use crate::models::AppState;
use kanto_client::connection::ClientError;
use kanto_contracts::{
    projects::editor::RetainedDocumentCapture,
    projects::language::{DocumentVersion, LanguageScope},
};

#[derive(Clone)]
pub(super) struct PendingExternalEditor {
    pub capture: RetainedDocumentCapture,
}
impl EditorStore {
    pub(crate) fn capture_external_editor(
        &mut self,
        app: &AppState,
        scope: &EditorScope,
        index: usize,
    ) -> Result<RetainedDocumentCapture, ClientError> {
        if !scope.current(app) || !self.accepts(scope, index) {
            return Err(ClientError::StaleContext);
        }
        let d = &self.documents[index];
        if d.buffer.dirty()
            || d.buffer.composing()
            || d.pending_save.is_some()
            || d.pending_inspect.is_some()
            || d.custody.is_some()
        {
            return Err(ClientError::Conflict);
        }
        // The native external editor requires a verified cookie session.
        let binding = scope.binding.cookie().ok_or(ClientError::Incompatible)?;
        self.custody_serial = self
            .custody_serial
            .checked_add(1)
            .ok_or(ClientError::InvalidRequest)?;
        let capture = RetainedDocumentCapture {
            operation_id: format!("retained-{}-{}", binding.session_id, self.custody_serial),
            binding: binding.clone(),
            document: DocumentVersion {
                scope: LanguageScope {
                    runtime_id: scope.binding.runtime_id.clone(),
                    project_directory_id: scope.project_directory_id.clone(),
                    client_epoch: format!(
                        "{}:{}:{}",
                        binding.session_id, scope.chat_epoch, self.custody_serial
                    ),
                    chat_id: scope.language_chat(),
                },
                document_id: format!("file-{index}"),
                revision: d.buffer.revision(),
            },
            input: d.buffer.saved_snapshot(),
        };
        if !capture.valid() {
            return Err(ClientError::InvalidRequest);
        }
        self.documents[index].custody = Some(PendingExternalEditor {
            capture: capture.clone(),
        });
        Ok(capture)
    }
    pub(crate) fn release_external_editor(&mut self, capture: &RetainedDocumentCapture) -> bool {
        let Some(d) = self
            .documents
            .iter_mut()
            .find(|d| d.custody.as_ref().is_some_and(|c| c.capture == *capture))
        else {
            return false;
        };
        d.custody = None;
        true
    }
}
