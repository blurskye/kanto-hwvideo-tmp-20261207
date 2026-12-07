//! Serialized backend document/syntax/LSP driver; no frontend parser or process.
use super::*;
use kanto_contracts::projects::language::{
    LanguageReply as OperationReply, LanguageRequest as OperationRequest,
};
mod panel;
#[cfg(test)]
mod tests;
mod validation;
pub(in super::super) use panel::draw_language;

#[derive(Default)]
pub(in super::super) struct LanguageState {
    next: u64,
    pending: Option<u64>,
    owner: Option<(u64, LanguageScope, String)>,
    synced: Option<Synced>,
    retired: Vec<DocumentVersion>,
    view: Option<SyntaxView>,
    highlight_ends: Vec<u32>,
    failed: bool,
    syntax_failed: Option<(DocumentVersion, ByteRange)>,
    retried: bool,
    retry_after: Option<std::time::Instant>,
    generation: u64,
    observed: Option<u64>,
    queued: Option<(u64, LanguageOperation)>,
    validation: Option<BufferEditProposal>,
    panel: Option<panel::Panel>,
}
struct Synced {
    document: DocumentVersion,
    source: String,
    support: SyntaxSupport,
}
pub(in super::super) struct LanguageRequest {
    file: u64,
    token: u64,
    path: String,
    action: LanguageAction,
}
enum LanguageAction {
    Close(DocumentVersion, u8),
    Open(OpenDocument),
    Change(ChangeDocument, String),
    Syntax(SyntaxRequest),
    Operation(OperationRequest, u64),
    Validate(ValidateEdits, u64),
}
pub(in super::super) struct LanguageReply {
    request: LanguageRequest,
    result: LanguageResultValue,
}
enum LanguageResultValue {
    Close(Result<(), ClientError>),
    Open(Result<DocumentOpened, ClientError>),
    Change(Result<DocumentVersion, ClientError>),
    Syntax(Result<SyntaxView, ClientError>),
    Operation(Result<OperationReply, ClientError>),
    Validate(Result<Vec<BufferEditProposal>, ClientError>),
}
impl LanguageRequest {
    pub fn is_close(&self) -> bool {
        matches!(&self.action, LanguageAction::Close(..))
    }

    pub fn close(document: DocumentVersion, retries: u8) -> Self {
        Self {
            file: 0,
            token: 0,
            path: String::new(),
            action: LanguageAction::Close(document, retries),
        }
    }
}
impl LanguageReply {
    pub fn closed(&self) -> Option<(&DocumentVersion, u8, &Result<(), ClientError>)> {
        match (&self.request.action, &self.result) {
            (LanguageAction::Close(document, retries), LanguageResultValue::Close(result)) => {
                Some((document, *retries, result))
            }
            _ => None,
        }
    }
    pub fn created_document(&self) -> Option<DocumentVersion> {
        match &self.result {
            LanguageResultValue::Open(Ok(opened)) => Some(opened.document.clone()),
            LanguageResultValue::Change(Ok(document)) => Some(document.clone()),
            _ => None,
        }
    }
    pub fn file_id(&self) -> u64 {
        self.request.file
    }
}
impl LanguageState {
    pub fn retry(&mut self) {
        // Never reload disk or recreate the retained source/Undo model.
        self.pending = None;
        if let Some(synced) = self.synced.take() {
            self.retired.push(synced.document);
        }
        self.view = None;
        self.failed = false;
        self.syntax_failed = None;
        self.retried = false;
        self.retry_after = None;
        self.dismiss();
    }
    pub fn take_retired(&mut self) -> Vec<DocumentVersion> {
        std::mem::take(&mut self.retired)
    }
    pub fn retire(&mut self) -> Vec<DocumentVersion> {
        self.retry();
        self.take_retired()
    }
    fn dismiss(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.panel = None;
        self.queued = None;
        self.validation = None;
    }
    fn observe(&mut self, buffer: &Buffer) {
        if self.observed.is_some_and(|r| r != buffer.revision()) {
            self.view = None;
            self.retried = false;
            self.failed = false;
            self.syntax_failed = None;
            self.retry_after = None;
            if self.panel.is_some() {
                self.dismiss();
                self.notice("The file changed. F9 to try again.");
            }
        }
        self.observed = Some(buffer.revision());
    }
    fn current(&self, buffer: &Buffer) -> Option<&DocumentVersion> {
        let (_, scope, path) = self.owner.as_ref()?;
        let synced = self.synced.as_ref()?;
        (path == &buffer.target.path
            && scope.project_directory_id == buffer.target.project_directory_id
            && synced.document.scope == *scope
            && synced.document.revision == buffer.revision() + 1)
            .then_some(&synced.document)
    }
    pub fn poll(
        &mut self,
        file: u64,
        scope: LanguageScope,
        buffer: &Buffer,
        caret: usize,
    ) -> Option<LanguageRequest> {
        let owner = (file, scope.clone(), buffer.target.path.clone());
        if self.owner.as_ref().is_some_and(|old| old != &owner) {
            self.retry();
        }
        self.owner = Some(owner);
        self.observe(buffer);
        if scope.project_directory_id != buffer.target.project_directory_id {
            self.failed = true;
            return None;
        }
        if self.pending.is_some() || self.failed || buffer.composing() {
            return None;
        }
        if let Some(at) = self.retry_after {
            if std::time::Instant::now() >= at {
                self.retry_after = None;
                self.syntax_failed = None;
            } else if self.synced.is_none() || self.queued.is_none() && self.validation.is_none() {
                return None;
            }
        }
        let revision = buffer.revision() + 1;
        let action = if let Some(synced) = &self.synced {
            if synced.document.revision != revision {
                let source = buffer.source();
                let edit = incremental_edit(&synced.source, &source);
                LanguageAction::Change(
                    ChangeDocument {
                        document: synced.document.clone(),
                        next_revision: revision,
                        edits: vec![edit],
                    },
                    source,
                )
            } else if let Some(proposal) = self.validation.take() {
                LanguageAction::Validate(
                    ValidateEdits {
                        scope,
                        proposals: vec![proposal],
                    },
                    self.generation,
                )
            } else {
                let range = visible_range(buffer, caret);
                if !self
                    .view
                    .as_ref()
                    .is_some_and(|v| v.document == synced.document && v.queried_range == range)
                    && self.syntax_failed.as_ref() != Some(&(synced.document.clone(), range))
                {
                    LanguageAction::Syntax(SyntaxRequest {
                        document: synced.document.clone(),
                        range,
                    })
                } else if let Some((expected, operation)) = self.queued.take() {
                    if expected != buffer.revision() {
                        self.notice("The file changed. F9 to try again.");
                        return None;
                    }
                    LanguageAction::Operation(
                        OperationRequest {
                            document: synced.document.clone(),
                            server_id: String::new(),
                            request_id: format!("cli-{file}-{}-{}", self.generation, self.next + 1),
                            operation,
                        },
                        self.generation,
                    )
                } else {
                    return None;
                }
            }
        } else {
            LanguageAction::Open(OpenDocument {
                scope,
                path: buffer.target.path.clone(),
                language: language_id(&buffer.target.path).into(),
                revision,
                content: buffer.source(),
            })
        };
        self.next += 1;
        self.pending = Some(self.next);
        Some(LanguageRequest {
            file,
            token: self.next,
            path: buffer.target.path.clone(),
            action,
        })
    }
    pub fn apply(&mut self, reply: LanguageReply, buffer: &Buffer) -> Result<(), ClientError> {
        if self.pending != Some(reply.request.token)
            || self.owner.as_ref().is_none_or(|(file, _, path)| {
                *file != reply.request.file
                    || path != &reply.request.path
                    || path != &buffer.target.path
            })
        {
            return Err(ClientError::StaleContext);
        }
        self.pending = None;
        self.observe(buffer);
        let language_action = matches!(
            &reply.request.action,
            LanguageAction::Operation(..) | LanguageAction::Validate(..)
        );
        let edit_validation = matches!(&reply.request.action, LanguageAction::Validate(..));
        let awaiting_suggestions = self
            .panel
            .as_ref()
            .is_some_and(panel::Panel::awaiting_suggestions);
        let syntax_request = match &reply.request.action {
            LanguageAction::Syntax(request) => Some((request.document.clone(), request.range)),
            _ => None,
        };
        let result = match (reply.request.action, reply.result) {
            (LanguageAction::Open(request), LanguageResultValue::Open(result)) => {
                result.and_then(|opened| {
                    if self
                        .owner
                        .as_ref()
                        .is_none_or(|(_, scope, _)| scope != &request.scope)
                        || opened.document.scope != request.scope
                        || opened.document.revision != request.revision
                        || opened.document.document_id.is_empty()
                        || opened.document.document_id.len() > 4096
                        || opened.document.document_id.chars().any(char::is_control)
                    {
                        return Err(ClientError::InvalidResponse);
                    }
                    self.synced = Some(Synced {
                        document: opened.document,
                        source: request.content,
                        support: opened.syntax,
                    });
                    self.view = None;
                    Ok(())
                })
            }
            (LanguageAction::Change(request, source), LanguageResultValue::Change(result)) => {
                result.and_then(|document| {
                    let expected = DocumentVersion {
                        revision: request.next_revision,
                        ..request.document.clone()
                    };
                    let synced = self.synced.as_mut().ok_or(ClientError::StaleContext)?;
                    if document != expected || synced.document != request.document {
                        return Err(ClientError::InvalidResponse);
                    }
                    synced.document = document;
                    synced.source = source;
                    self.view = None;
                    Ok(())
                })
            }
            (LanguageAction::Syntax(request), LanguageResultValue::Syntax(result)) => result
                .and_then(|view| {
                    if view.document != request.document || view.queried_range != request.range {
                        return Err(ClientError::InvalidResponse);
                    }
                    if view.document.revision != buffer.revision() + 1 {
                        return Ok(());
                    }
                    if self.current(buffer) != Some(&view.document)
                        || !validation::syntax(&view, buffer)
                        || self
                            .synced
                            .as_ref()
                            .is_none_or(|s| s.support != view.support)
                    {
                        return Err(ClientError::InvalidResponse);
                    }
                    let mut view = view;
                    view.highlights.sort_by_key(|span| span.range.start);
                    let mut end = 0;
                    self.highlight_ends = view
                        .highlights
                        .iter()
                        .map(|span| {
                            end = end.max(span.range.end);
                            end
                        })
                        .collect();
                    self.view = Some(view);
                    self.syntax_failed = None;
                    Ok(())
                }),
            (
                LanguageAction::Operation(request, generation),
                LanguageResultValue::Operation(result),
            ) => {
                if generation != self.generation || self.current(buffer) != Some(&request.document)
                {
                    Ok(())
                } else {
                    result.and_then(|reply| {
                        if reply.document != request.document
                            || reply.request_id != request.request_id
                            || !validation::result(&request, &reply.result, buffer)
                        {
                            return Err(ClientError::InvalidResponse);
                        }
                        if let LanguageResult::Unavailable { reason } = &reply.result {
                            if awaiting_suggestions {
                                self.notice(unavailable_notice(reason));
                            }
                        } else if matches!(&reply.result, LanguageResult::Pending { .. }) {
                            if awaiting_suggestions {
                                self.notice("The language server is still preparing this file.");
                            }
                        } else {
                            self.panel =
                                Some(panel::Panel::results(reply, &request.operation, buffer));
                        }
                        Ok(())
                    })
                }
            }
            (
                LanguageAction::Validate(request, generation),
                LanguageResultValue::Validate(result),
            ) => {
                if generation != self.generation
                    || request
                        .proposals
                        .first()
                        .is_none_or(|p| self.current(buffer) != Some(&p.document))
                {
                    Ok(())
                } else {
                    result.and_then(|proposals| {
                        if request.scope != request.proposals[0].document.scope
                            || proposals != request.proposals
                            || proposals.len() != 1
                            || !validation::proposal(&proposals[0], buffer)
                        {
                            return Err(ClientError::InvalidResponse);
                        }
                        // A response only arms confirmation. It never changes source.
                        self.panel =
                            Some(panel::Panel::preview(proposals[0].clone(), true, buffer));
                        Ok(())
                    })
                }
            }
            _ => Err(ClientError::InvalidResponse),
        };
        if let Err(error) = result {
            let expired = matches!(
                error,
                ClientError::Refused { status: 410, .. } | ClientError::Rejected(410)
            );
            if expired {
                self.synced = None;
                self.view = None;
            }
            if edit_validation {
                self.notice(panel::EDIT_FAILED);
            } else if language_action && awaiting_suggestions {
                self.notice(panel::SUGGESTIONS_FAILED);
            }
            if !language_action || expired {
                self.syntax_failed = syntax_request;
                if !self.retried {
                    self.retried = true;
                    if self.syntax_failed.is_none() && !expired {
                        if let Some(synced) = self.synced.take() {
                            self.retired.push(synced.document);
                        }
                    }
                    self.retry_after =
                        Some(std::time::Instant::now() + std::time::Duration::from_millis(200));
                } else if self.syntax_failed.is_none() || expired {
                    self.failed = true;
                    if self.queued.take().is_some() && awaiting_suggestions {
                        self.notice(panel::SUGGESTIONS_FAILED);
                    }
                }
            }
        }
        Ok(())
    }
    pub(in super::super) fn highlights(&self, buffer: &Buffer, start: usize) -> &[SyntaxSpan] {
        self.view
            .as_ref()
            .filter(|v| self.current(buffer) == Some(&v.document))
            .map(|v| {
                // A span starting on an earlier row may still cover this row.
                let first = self
                    .highlight_ends
                    .partition_point(|&end| end as usize <= start);
                &v.highlights[first..]
            })
            .unwrap_or(&[])
    }
}

fn unavailable_notice(reason: &str) -> &'static str {
    if reason.starts_with("No compatible trusted LSP server is registered")
        || reason == "No language server handles this file type."
    {
        "No compatible language server is registered."
    } else if reason == "Requested trusted LSP server is not registered." {
        "Choose a registered language server in Settings."
    } else if reason
        == "Requested trusted LSP server is incompatible with the captured document language or extension."
    {
        "Choose a compatible language server in Settings."
    } else if reason.starts_with("Multiple compatible trusted LSP servers are registered") {
        "Choose a language server in Settings."
    } else if reason.starts_with("Server does not advertise ") {
        "The language server doesn't support this action."
    } else if matches!(
        reason,
        "Language server is explicitly disabled in Editor & terminal settings."
            | "Formatting is disabled for this language in Settings."
            | "Diagnostics are disabled for this language in Settings."
    ) {
        "This language server action is disabled in Settings."
    } else {
        panel::SUGGESTIONS_FAILED
    }
}
pub(in super::super) async fn execute<C: LanguageConnection>(
    client: &C,
    request: LanguageRequest,
) -> LanguageReply {
    let result = match &request.action {
        LanguageAction::Close(document, _) => {
            LanguageResultValue::Close(client.close_language_document(document.clone()).await)
        }
        LanguageAction::Open(r) => {
            LanguageResultValue::Open(client.open_language_document(r.clone()).await)
        }
        LanguageAction::Change(r, _) => {
            LanguageResultValue::Change(client.change_language_document(r.clone()).await)
        }
        LanguageAction::Syntax(r) => {
            LanguageResultValue::Syntax(client.project_syntax(r.clone()).await)
        }
        LanguageAction::Operation(r, _) => {
            LanguageResultValue::Operation(client.project_language_operation(r.clone()).await)
        }
        LanguageAction::Validate(r, _) => {
            LanguageResultValue::Validate(client.validate_language_edits(r.clone()).await)
        }
    };
    LanguageReply { request, result }
}
