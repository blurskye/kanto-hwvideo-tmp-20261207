//! Saved document metadata for a native external editor. Transport verifies
//! its own session; this capture does not grant file access.
use crate::{
    identity::SessionBinding,
    projects::{editor::FileSnapshot, language::DocumentVersion},
};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetainedDocumentCapture {
    pub operation_id: String,
    pub binding: SessionBinding,
    pub document: DocumentVersion,
    pub input: FileSnapshot,
}
impl std::fmt::Debug for RetainedDocumentCapture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetainedDocumentCapture")
            .field("input_bytes", &self.input.content.len())
            .finish_non_exhaustive()
    }
}
impl RetainedDocumentCapture {
    pub fn valid(&self) -> bool {
        !self.operation_id.is_empty()
            && self.operation_id.len() <= 128
            && !self.operation_id.chars().any(char::is_control)
            && !self.binding.session_id.is_empty()
            && !self.binding.principal_id.is_empty()
            && self.document.scope.runtime_id == self.binding.runtime_id
            && self.document.scope.project_directory_id == self.input.target.project_directory_id
            && !self.document.scope.client_epoch.is_empty()
            && !self.document.document_id.is_empty()
            && self.input.target.valid()
            && self.input.revision.valid()
            && self.input.content.len() <= crate::projects::editor::MAX_FILE_BYTES
    }
}
