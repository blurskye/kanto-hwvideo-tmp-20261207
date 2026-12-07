use super::super::{buffer::Buffer, store::EditorScope};
use crate::features::draft::Edit;
use kanto_contracts::projects::language::*;
use kanto_frontend_shared::editor::{incremental_edit, language_id};

/// Failed open, change and highlight calls before highlighting stops for the file. The text stays
/// editable and plain.
pub(crate) const MAX_FAILURES: u32 = 60;

/// Additional requests for a report that is not ready yet.
const DIAGNOSTICS_RETRIES: u8 = 3;

/// The server's copy of the file: the revision and text it holds.
#[derive(Clone)]
pub(crate) struct Acknowledged {
    pub document: DocumentVersion,
    pub text: String,
    pub support: SyntaxSupport,
}

/// One document call. Each is sent once. A failure starts the copy again from the text.
#[derive(Clone)]
pub(crate) enum SyncRequest {
    Open(OpenDocument),
    Change(ChangeDocument, String),
    Syntax(SyntaxRequest),
}

/// What the server says about the character at byte `at`.
#[derive(Clone)]
pub(crate) struct Hover {
    pub at: usize,
    pub contents: Vec<String>,
}

/// The completions for the caret. The list closes when the caret or the text moves.
#[derive(Clone)]
pub(crate) struct Completion {
    pub items: Vec<CompletionItem>,
    pub selected: usize,
}

#[derive(Clone, Default)]
pub(crate) struct LanguageState {
    /// The editor scope this file's server copy belongs to.
    pub scope: Option<EditorScope>,
    pub path: Option<String>,
    /// The server's copy, once `open` was answered.
    pub acknowledged: Option<Acknowledged>,
    /// Highlight spans for the acknowledged text, for the visible range.
    pub syntax: Option<SyntaxView>,
    /// The one open, change or highlight call that is out now.
    pub sync_pending: Option<Edit>,
    /// The retry waiting for the same session to reconnect.
    pub sync_retry: Option<Edit>,
    /// Failed open, change and highlight calls since the last answer.
    pub failures: u32,
    pub error: Option<String>,
    /// Counts the edits that asked for a change, so only the latest debounce sends it.
    pub debounce: u64,
    pub request_serial: u64,
    /// The registered servers for this file's language.
    pub servers: Vec<TrustedServerView>,
    pub registry_pending: Option<Edit>,
    /// A retry is scheduled, but no registry request is in flight.
    pub registry_waiting: bool,
    pub registry_loaded: bool,
    /// The server Editor & terminal settings chose for this file's language.
    pub selected_server: Option<String>,
    pub preference: Option<kanto_contracts::configuration::LanguageServerChoice>,
    pub preference_revision: Option<i64>,
    /// The one language request in flight. The server answers one at a time.
    pub lsp: Option<LanguageRequest>,
    /// The latest hover, completion or definition request, and the revision it asked at.
    pub queued: Option<(LanguageOperation, u64)>,
    /// Set when the server's copy changes, so diagnostics are asked for again.
    pub diagnostics_due: bool,
    pub diagnostics_retry: Option<Edit>,
    pub diagnostics_retries_left: u8,
    pub diagnostics: Vec<LanguageDiagnostic>,
    pub hover: Option<Hover>,
    pub completion: Option<Completion>,
    /// Why the last request the user made could not be answered, in words for the user.
    pub notice: Option<String>,
}

impl LanguageState {
    /// The state belongs to one editor scope. Another scope (chat, project, sign-in) starts over, and
    /// the server's copy it leaves behind is returned so it can be closed.
    pub fn activate(&mut self, scope: &EditorScope) -> Option<DocumentVersion> {
        if self.scope.as_ref() == Some(scope) {
            return None;
        }
        let retired = self.acknowledged.take().map(|a| a.document);
        let (serial, debounce) = (self.request_serial, self.debounce);
        *self = Self {
            scope: Some(scope.clone()),
            request_serial: serial,
            debounce,
            ..Self::default()
        };
        retired
    }
    /// The file closed. Its server copy is returned to close, and the next open starts from the text.
    pub fn forget(&mut self) -> Option<DocumentVersion> {
        let retired = self.acknowledged.take().map(|a| a.document);
        self.sync_pending = None;
        self.sync_retry = None;
        self.registry_pending = None;
        self.registry_waiting = false;
        self.syntax = None;
        self.lsp = None;
        self.queued = None;
        self.hover = None;
        self.completion = None;
        self.diagnostics.clear();
        self.diagnostics_due = false;
        self.diagnostics_retry = None;
        self.diagnostics_retries_left = 0;
        self.failures = 0;
        self.error = None;
        retired
    }
    /// Discard an expired copy without touching a newer document or the retained source.
    pub fn expire_document(&mut self, expired: &DocumentVersion) -> bool {
        if self
            .acknowledged
            .as_ref()
            .is_none_or(|ack| ack.document != *expired)
        {
            return false;
        }
        self.acknowledged = None;
        self.syntax = None;
        self.diagnostics.clear();
        self.diagnostics_retry = None;
        self.hover = None;
        self.completion = None;
        self.failures = 0;
        self.error = None;
        true
    }

    pub fn protocol_scope(&self) -> Option<LanguageScope> {
        let scope = self.scope.as_ref()?;
        Some(LanguageScope {
            runtime_id: scope.binding.runtime_id.clone(),
            project_directory_id: scope.project_directory_id.clone(),
            client_epoch: format!("web-editor-{}", scope.chat_id),
            chat_id: scope.language_chat(),
        })
    }
    /// The next document call the buffer needs, or None when the server's copy is current.
    pub fn plan(&self, buffer: &Buffer, range: ByteRange) -> Option<SyncRequest> {
        if self.sync_pending.is_some()
            || self.sync_retry.is_some()
            || self.error.is_some()
            || buffer.composing()
        {
            return None;
        }
        let scope = self.protocol_scope()?;
        let path = buffer.target.path.as_str();
        let Some(ack) = &self.acknowledged else {
            return Some(SyncRequest::Open(OpenDocument {
                scope,
                path: path.into(),
                language: language_id(path).into(),
                revision: buffer.revision(),
                content: buffer.source(),
            }));
        };
        if self.path.as_deref() != Some(path) {
            return None;
        }
        if ack.document.revision != buffer.revision() {
            let text = buffer.source();
            return Some(SyncRequest::Change(
                ChangeDocument {
                    document: ack.document.clone(),
                    next_revision: buffer.revision(),
                    edits: vec![incremental_edit(&ack.text, &text)],
                },
                text,
            ));
        }
        if !self
            .syntax
            .as_ref()
            .is_some_and(|s| s.document == ack.document && s.queried_range == range)
        {
            return Some(SyncRequest::Syntax(SyntaxRequest {
                document: ack.document.clone(),
                range,
            }));
        }
        None
    }
    /// The open call's answer. False when it does not answer this open.
    pub fn opened(&mut self, request: &OpenDocument, reply: DocumentOpened) -> bool {
        if self.protocol_scope().as_ref() != Some(&request.scope)
            || reply.document.scope != request.scope
            || reply.document.revision != request.revision
            || reply.document.document_id.is_empty()
        {
            return false;
        }
        self.path = Some(request.path.clone());
        self.acknowledged = Some(Acknowledged {
            document: reply.document,
            text: request.content.clone(),
            support: reply.syntax,
        });
        self.syntax = None;
        self.refresh_diagnostics();
        self.failures = 0;
        true
    }
    /// The change call's answer. False when it does not answer the change that was sent.
    pub fn changed(
        &mut self,
        request: &ChangeDocument,
        text: String,
        reply: DocumentVersion,
    ) -> bool {
        let expected = DocumentVersion {
            revision: request.next_revision,
            ..request.document.clone()
        };
        let Some(ack) = &mut self.acknowledged else {
            return false;
        };
        if ack.document != request.document || reply != expected {
            return false;
        }
        ack.document = reply;
        ack.text = text;
        self.syntax = None;
        self.refresh_diagnostics();
        self.failures = 0;
        true
    }

    /// A new revision, save or settings change needs a fresh report.
    pub fn refresh_diagnostics(&mut self) {
        self.diagnostics_due = true;
        self.diagnostics_retry = None;
        self.diagnostics_retries_left = DIAGNOSTICS_RETRIES;
    }

    /// The highlight call's answer. It is shown only for the text it was asked about.
    pub fn parsed(&mut self, request: &SyntaxRequest, reply: SyntaxView, buffer: &Buffer) -> bool {
        let Some(ack) = &self.acknowledged else {
            return false;
        };
        if self.path.as_deref() != Some(buffer.target.path.as_str())
            || reply.document != request.document
            || reply.queried_range != request.range
            || ack.document != reply.document
            || reply.support != ack.support
            || reply.document.revision != buffer.revision()
            || ack.text != buffer.source()
            || reply.highlights.len() > 4096
            || reply.folds.len() > 4096
        {
            return false;
        }
        let source = &ack.text;
        if !valid_range(source, reply.queried_range)
            || reply
                .highlights
                .iter()
                .any(|s| !valid_range(source, s.range) || s.capture.len() > 128)
            || reply.folds.iter().any(|r| !valid_range(source, *r))
            || (reply.support == SyntaxSupport::PlainText
                && (!reply.highlights.is_empty() || !reply.folds.is_empty()))
        {
            return false;
        }
        self.syntax = Some(reply);
        true
    }
    pub fn visible_syntax(&self, buffer: &Buffer) -> Option<&SyntaxView> {
        self.syntax.as_ref().filter(|s| {
            s.document.revision == buffer.revision()
                && self
                    .acknowledged
                    .as_ref()
                    .is_some_and(|a| a.document == s.document)
        })
    }
    pub fn current_document(&self, buffer: &Buffer) -> Option<DocumentVersion> {
        if self.path.as_deref() != Some(buffer.target.path.as_str()) {
            return None;
        }
        self.acknowledged
            .as_ref()
            .filter(|a| a.document.revision == buffer.revision())
            .map(|a| a.document.clone())
    }
    /// Whether the server Settings chose for this file's language is registered.
    pub fn registered(&self, path: &str) -> bool {
        self.selected_server.as_ref().is_some_and(|id| {
            self.servers.iter().any(|s| {
                &s.id == id
                    && server_compatible(
                        &s.language_id,
                        &s.file_extensions,
                        language_id(path),
                        path,
                    )
            })
        })
    }
    pub fn can_request(&self, buffer: &Buffer) -> bool {
        self.registered(&buffer.target.path)
            && !buffer.composing()
            && self.lsp.is_none()
            && self.current_document(buffer).is_some()
    }
    pub fn accept_lsp(
        &mut self,
        request: &LanguageRequest,
        reply: LanguageReply,
        buffer: &Buffer,
    ) -> bool {
        if self
            .lsp
            .as_ref()
            .is_none_or(|r| r.request_id != request.request_id || r.document != request.document)
            || reply.document != request.document
            || reply.request_id != request.request_id
            || self.current_document(buffer).as_ref() != Some(&reply.document)
        {
            return false;
        }
        let shape = matches!(
            (&request.operation, &reply.result),
            (
                _,
                LanguageResult::Pending { .. } | LanguageResult::Unavailable { .. }
            ) | (
                LanguageOperation::Hover { .. },
                LanguageResult::Hover { .. }
            ) | (
                LanguageOperation::Completion { .. },
                LanguageResult::Completion { .. }
            ) | (
                LanguageOperation::Locate {
                    target: LocateTarget::Definition,
                    ..
                },
                LanguageResult::Places(_)
            ) | (
                LanguageOperation::Diagnostics,
                LanguageResult::Diagnostics { .. }
            )
        );
        if !shape || !valid_result(&reply, &buffer.source()) {
            return false;
        }
        self.lsp = None;
        let at = match request.operation {
            LanguageOperation::Hover { offset } => offset as usize,
            _ => 0,
        };
        match reply.result {
            LanguageResult::Hover { contents, .. } => {
                self.hover = (!contents.is_empty()).then_some(Hover { at, contents });
            }
            LanguageResult::Completion { items, .. } => {
                if items.is_empty() {
                    self.notice = Some("No completions here.".into());
                } else {
                    self.completion = Some(Completion { items, selected: 0 });
                }
            }
            LanguageResult::Diagnostics { items, .. } => self.diagnostics = items,
            LanguageResult::Pending { reason } | LanguageResult::Unavailable { reason } => {
                // Only a request the user made says why nothing came back.
                if !matches!(
                    request.operation,
                    LanguageOperation::Hover { .. } | LanguageOperation::Diagnostics
                ) {
                    self.notice = Some(reason);
                }
            }
            // The controller opens the definition itself.
            LanguageResult::Places(_)
            | LanguageResult::Definitions(_)
            | LanguageResult::Symbols(_)
            | LanguageResult::EditProposal(_)
            | LanguageResult::Rename(_) => {}
        }
        true
    }
}

pub(crate) fn valid_range(text: &str, range: ByteRange) -> bool {
    range.start <= range.end
        && (range.end as usize) <= text.len()
        && text.is_char_boundary(range.start as usize)
        && text.is_char_boundary(range.end as usize)
}
fn valid_result(reply: &LanguageReply, source: &str) -> bool {
    match &reply.result {
        LanguageResult::Hover { contents, range } => {
            contents.len() <= 64 && range.is_none_or(|r| valid_range(source, r))
        }
        LanguageResult::Completion { items, .. } => {
            items.len() <= 512
                && items
                    .iter()
                    .all(|i| i.edit.as_ref().is_none_or(|e| valid_range(source, e.range)))
        }
        LanguageResult::Diagnostics { items, .. } => {
            items.len() <= 4096 && items.iter().all(|d| valid_range(source, d.range))
        }
        LanguageResult::Places(places) => places.len() <= 128,
        LanguageResult::Pending { .. } | LanguageResult::Unavailable { .. } => true,
        // The editor never asks for these, so a reply of their shape is refused.
        LanguageResult::Definitions(_)
        | LanguageResult::Symbols(_)
        | LanguageResult::EditProposal(_)
        | LanguageResult::Rename(_) => false,
    }
}
