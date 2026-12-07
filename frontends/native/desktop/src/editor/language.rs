//! Language services for the open files. The runtime keeps each file's document, parses it for
//! syntax colours, and runs the language servers the user chose. This module tracks the runtime's
//! copy of each document and the one call in flight for it, and it sends the calls the view needs.
//! Calls go one at a time per file, so the document version the runtime checks is always the one
//! it last answered with, except during cleanup after an unconfirmed change.

use super::{text_area::byte_at, EditorTab, FileState};
use crate::net;
use gpui::{Context, MouseMoveEvent};
use kanto_client::{
    connection::ClientError, native::NativeConnection, projects::language::LanguageConnection,
};
use kanto_contracts::projects::editor::FileTarget;
use kanto_contracts::projects::language::{
    ByteRange, CancelLanguageRequest, ChangeDocument, CompletionItem, DocumentOpened,
    DocumentVersion, LanguageDiagnostic, LanguageOperation, LanguageReply, LanguageRequest,
    LanguageResult, LanguageScope, LocateTarget, OpenDocument, Place, SyntaxRequest, SyntaxSpan,
    SyntaxView, TextEdit,
};
use kanto_frontend_shared::editor::{incremental_edit, language_id, Buffer, Selection};
use std::{
    ops::Range,
    sync::atomic::{AtomicU64, Ordering},
};

/// Notifies open editors after a saved language choice or registration changes.
pub(crate) struct LanguageSettingsChanged(pub String);
impl gpui::Global for LanguageSettingsChanged {}

/// What a call is for. Its answer applies only while that kind of answer is still wanted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Call {
    Open,
    Change,
    Syntax,
    Diagnostics,
    Hover,
    Completion,
    Definition,
}

impl Call {
    /// A request the user made at one place. Only the latest one is worth an answer.
    pub fn is_one_shot(self) -> bool {
        matches!(self, Self::Hover | Self::Completion | Self::Definition)
    }
}

/// The call in flight. Its answer is applied only while the call is still the one awaited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InFlight {
    pub id: String,
    pub call: Call,
    /// The buffer revision the call was made at. Positions in its answer hold only for it.
    pub revision: u64,
    /// The byte a hover, completion or definition asked about.
    pub at: usize,
}

/// A hover popup: the text under the pointer, at a byte of the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hover {
    pub at: usize,
    pub contents: Vec<String>,
}

/// A completion list opened at a byte of the document.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Completion {
    pub at: usize,
    pub items: Vec<CompletionItem>,
    pub selected: usize,
}

/// What the runtime holds for one open file, and what the view shows from it.
#[derive(Default)]
pub struct Language {
    /// The runtime's document, once it is open.
    pub document: Option<DocumentVersion>,
    /// A submitted revision that may have reached the runtime without a reply.
    uncertain_change: Option<u64>,
    /// The text the runtime holds. A change is the difference from it.
    pub sent: String,
    /// The buffer revision the runtime holds. A later revision needs a change call.
    pub synced: u64,
    /// The range covered by the last successful syntax query.
    highlighted: Option<ByteRange>,
    /// A failed query is not repeated for the same range.
    pub highlights: Vec<SyntaxSpan>,
    syntax_failure: Option<(u64, ByteRange, u8)>,
    pub diagnostics: Vec<LanguageDiagnostic>,
    pub hover: Option<Hover>,
    pub completion: Option<Completion>,
    /// The one call in flight.
    pub in_flight: Option<InFlight>,
    /// The latest one-shot request, waiting for the call in flight. It keeps the buffer revision
    /// it was asked at, so a request made for text that has since changed is dropped.
    pub queued: Option<(Call, LanguageOperation, u64)>,
    /// A hover or go-to that the server answered as still analyzing. It is asked once more.
    pub retry: Option<(Call, LanguageOperation, u64)>,
    /// Set once the current hover or go-to has had its one retry.
    pub retried: bool,
    /// Set after a change, so the diagnostics are asked for again.
    pub diagnostics_due: bool,
    diagnostics_attempts: u8,
    diagnostics_wait: Option<gpui::Task<()>>,
    diagnostics_retry_ready: bool,
    /// Set when the document could not be opened or kept in step. The file stays plain.
    pub broken: bool,
    /// Set when the tab closed while a change or an open was in flight. The document closes once
    /// that call answers, since only its answer names the document.
    pub closing: bool,
}

impl Language {
    /// Ask for a one-shot answer next. A newer request replaces the queued one. Returns the id of
    /// a one-shot call in flight that this request makes stale, so the caller can cancel it.
    pub fn queue(
        &mut self,
        call: Call,
        operation: LanguageOperation,
        revision: u64,
    ) -> Option<String> {
        // A hover follows the pointer. It must not replace or cancel a go-to
        // or completion that the user asked for.
        if call == Call::Hover && self.user_asked_for_one_shot() {
            return None;
        }
        self.queued = Some((call, operation, revision));
        self.in_flight
            .take_if(|flight| flight.call.is_one_shot())
            .map(|flight| flight.id)
    }

    /// Whether a go-to or completion that the user asked for is in flight or waiting.
    fn user_asked_for_one_shot(&self) -> bool {
        let asked = |call: Call| matches!(call, Call::Completion | Call::Definition);
        self.in_flight
            .as_ref()
            .is_some_and(|flight| asked(flight.call))
            || [&self.queued, &self.retry]
                .into_iter()
                .any(|request| request.as_ref().is_some_and(|(call, _, _)| asked(*call)))
    }

    /// The queued request, when the buffer is still at the revision it was asked at.
    pub fn take_queued(&mut self, revision: u64) -> Option<(Call, LanguageOperation)> {
        let (call, operation, asked) = self.queued.take()?;
        (asked == revision).then_some((call, operation))
    }

    /// Gives an unanswered code-help read one retry.
    fn schedule_retry(&mut self, call: Call, at: usize, revision: u64) -> bool {
        if self.retried || !call.is_one_shot() {
            return false;
        }
        self.retried = true;
        let offset = at as u32;
        let operation = match call {
            Call::Hover => LanguageOperation::Hover { offset },
            Call::Completion => LanguageOperation::Completion { offset },
            _ => LanguageOperation::Locate {
                target: LocateTarget::Definition,
                offset,
            },
        };
        self.retry = Some((call, operation, revision));
        true
    }

    /// Close the popups after an edit or a dismissal. Returns the id of a one-shot call in flight.
    pub fn dismiss(&mut self) -> Option<String> {
        self.hover = None;
        self.completion = None;
        self.queued = None;
        self.retry = None;
        self.in_flight
            .take_if(|flight| flight.call.is_one_shot())
            .map(|flight| flight.id)
    }

    /// Move the completion selection by one item, wrapping around the list.
    pub fn move_completion(&mut self, delta: isize) {
        if let Some(completion) = &mut self.completion {
            completion.selected =
                completion_next(completion.selected, completion.items.len(), delta);
        }
    }
}

/// The item `delta` steps from `selected`, wrapping around a list of `len` items.
pub fn completion_next(selected: usize, len: usize, delta: isize) -> usize {
    if len == 0 {
        return 0;
    }
    (selected as isize + delta).rem_euclid(len as isize) as usize
}

/// Where the identifier that ends at `caret` starts. A completion replaces it.
pub fn word_start(text: &str, caret: usize) -> usize {
    text[..caret]
        .char_indices()
        .rev()
        .take_while(|(_, ch)| ch.is_alphanumeric() || *ch == '_')
        .last()
        .map_or(caret, |(index, _)| index)
}

static EPOCHS: AtomicU64 = AtomicU64::new(0);
static REQUESTS: AtomicU64 = AtomicU64::new(0);

/// A client epoch for one editor: this process and a counter, in the characters the runtime takes.
pub(super) fn new_epoch() -> String {
    format!(
        "desktop-{}-{}",
        std::process::id(),
        EPOCHS.fetch_add(1, Ordering::Relaxed)
    )
}

fn unavailable_notice(call: Call) -> Option<&'static str> {
    match call {
        Call::Definition => Some("Couldn't find the definition."),
        Call::Completion => Some("Completions are unavailable."),
        _ => None,
    }
}

/// The byte an operation asks about, when it asks about one.
fn offset_of(operation: &LanguageOperation) -> usize {
    match operation {
        LanguageOperation::Hover { offset }
        | LanguageOperation::Completion { offset }
        | LanguageOperation::Definitions { offset }
        | LanguageOperation::Locate { offset, .. } => *offset as usize,
        _ => 0,
    }
}

/// The most bytes one syntax query asks for. The runtime refuses a larger range.
const QUERY_BYTES: usize = 60_000;

/// The part of the document the view shows, from the top line through the last visible one, in at
/// most `QUERY_BYTES`. A single line longer than that is cut at a character boundary.
fn visible_range(buffer: &Buffer, rows: usize) -> ByteRange {
    let top = buffer.view.top_line;
    let last = (top + rows).min(buffer.line_count().saturating_sub(1));
    let start = buffer.line_range(top).start;
    let mut end = buffer.line_range(top).end;
    for line in top + 1..=last {
        let next = buffer.line_range(line).end;
        if next - start > QUERY_BYTES {
            break;
        }
        end = next;
    }
    if end - start > QUERY_BYTES {
        let source = buffer.source();
        end = start + QUERY_BYTES;
        while !source.is_char_boundary(end) {
            end -= 1;
        }
    }
    ByteRange {
        start: start as u32,
        end: end as u32,
    }
}

/// The byte at a line and column of the buffer. The runtime counts both from 1, and the column
/// counts characters.
fn place_offset(buffer: &Buffer, line: u32, column: u32) -> usize {
    let index = (line.max(1) as usize - 1).min(buffer.line_count().saturating_sub(1));
    let span = buffer.line_range(index);
    let text = buffer.slice(span.clone());
    let within = text
        .char_indices()
        .nth(column.saturating_sub(1) as usize)
        .map_or(text.len(), |(at, _)| at);
    span.start + within
}

/// Whether `id` is the call the file awaits.
fn awaiting(language: &Language, id: &str) -> bool {
    language
        .in_flight
        .as_ref()
        .is_some_and(|flight| flight.id == id)
}

impl EditorTab {
    /// The language state of the open file that is showing.
    pub(super) fn active_language(&self) -> Option<&Language> {
        let number = self.active_number()?;
        self.languages.get(&number)
    }

    pub(super) fn active_number(&self) -> Option<u64> {
        let index = self.files.active()?;
        self.files.number(index)
    }

    /// The caret: the byte the primary selection ends at.
    fn caret_byte(&self) -> Option<usize> {
        let buffer = self.active_buffer()?;
        buffer.selections().first().map(|selection| selection.head)
    }

    /// The revision of the open file with `number`, once its text has loaded.
    fn buffer_revision(&self, number: u64) -> Option<u64> {
        let index = self.files.index_of(number)?;
        match self.files.get(index)?.1 {
            FileState::Ready(buffer) => Some(buffer.revision()),
            _ => None,
        }
    }

    /// The scope every language call names: this runtime, this project and this editor.
    fn language_scope(&self) -> LanguageScope {
        LanguageScope {
            runtime_id: self.session.runtime_id.clone(),
            project_directory_id: self.project.clone(),
            client_epoch: self.epoch.clone(),
            chat_id: None,
        }
    }

    fn request_id(&self) -> String {
        format!(
            "{}-{}",
            self.epoch,
            REQUESTS.fetch_add(1, Ordering::Relaxed)
        )
    }

    /// Open the file's document in the runtime.
    pub(super) fn start_language(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(index) = self.files.index_of(number) else {
            return;
        };
        let Some((key, FileState::Ready(buffer))) = self.files.get(index) else {
            return;
        };
        let path = key.path.clone();
        let content = buffer.source();
        let revision = buffer.revision();
        let id = self.request_id();
        let request = OpenDocument {
            scope: self.language_scope(),
            language: language_id(&path).to_owned(),
            path,
            revision,
            content: content.clone(),
        };
        let language = self.languages.entry(number).or_default();
        language.in_flight = Some(InFlight {
            id: id.clone(),
            call: Call::Open,
            revision,
            at: 0,
        });
        let connection = self.session.connection.clone();
        let pending = net::spawn(cx, async move {
            connection
                .open_language_document(request)
                .await
                .map_err(|_| "Couldn't open the file for language services.".to_owned())
        });
        let connection = self.session.connection.clone();
        let runtime = cx.global::<net::Runtime>().0.clone();
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let document = result.as_ref().ok().map(|opened| opened.document.clone());
            if this
                .update(cx, |tab, cx| {
                    tab.open_done(number, id, content, revision, result, cx)
                })
                .is_err()
            {
                if let Some(document) = document {
                    runtime.spawn(async move {
                        let _ = connection.close_language_document(document).await;
                    });
                }
            }
        })
        .detach();
    }

    fn open_done(
        &mut self,
        number: u64,
        id: String,
        content: String,
        revision: u64,
        result: Result<DocumentOpened, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        if !awaiting(language, &id) {
            return;
        }
        language.in_flight = None;
        match result {
            Ok(opened) => {
                language.document = Some(opened.document);
                language.sent = content;
                language.synced = revision;
                language.diagnostics_due = true;
            }
            Err(_) => language.broken = true,
        }
        if self.finish_closing(number, cx) {
            return;
        }
        cx.notify();
        self.drive(cx);
    }

    /// Send the next call for the active file, if none is in flight. The order is: bring the
    /// runtime's copy level with the buffer, then the one-shot request waiting, then the syntax for
    /// the view, then the diagnostics.
    pub(super) fn drive(&mut self, cx: &mut Context<Self>) {
        self.drive_language(false, cx);
    }

    pub(super) fn drive_rendered_diagnostics(&mut self, cx: &mut Context<Self>) {
        if self
            .active_language()
            .is_some_and(|language| language.diagnostics_due || language.diagnostics_retry_ready)
        {
            self.drive_language(true, cx);
        }
    }

    fn drive_language(&mut self, rendered: bool, cx: &mut Context<Self>) {
        // A change that alters no text only moves the revision on. The loop asks again after it.
        for _ in 0..3 {
            let Some(index) = self.files.active() else {
                return;
            };
            let Some(number) = self.files.number(index) else {
                return;
            };
            let rows = self.rows();
            let Some((_, FileState::Ready(buffer))) = self.files.get(index) else {
                return;
            };
            let revision = buffer.revision();
            let visible = visible_range(buffer, rows);
            let Some(language) = self.languages.get_mut(&number) else {
                return;
            };
            if language.broken || language.in_flight.is_some() || language.document.is_none() {
                return;
            }
            if language.synced != revision {
                let text = buffer.source();
                let edit = incremental_edit(&language.sent, &text);
                if edit.text.is_empty() && edit.range.start == edit.range.end {
                    language.sent = text;
                    language.synced = revision;
                    continue;
                }
                self.send_change(number, text, revision, edit, cx);
                return;
            }
            if let Some((call, operation)) = language.take_queued(revision) {
                self.send_lsp(number, call, operation, revision, cx);
                return;
            }
            if language.syntax_failure != Some((revision, visible, 2))
                && !language
                    .highlighted
                    .is_some_and(|range| range.start <= visible.start && visible.end <= range.end)
            {
                self.send_syntax(number, revision, visible, cx);
                return;
            }
            if language.diagnostics_due || (rendered && language.diagnostics_retry_ready) {
                language.diagnostics_due = false;
                language.diagnostics_retry_ready = false;
                self.send_lsp(
                    number,
                    Call::Diagnostics,
                    LanguageOperation::Diagnostics,
                    revision,
                    cx,
                );
            }
            return;
        }
    }

    fn send_change(
        &mut self,
        number: u64,
        text: String,
        revision: u64,
        edit: TextEdit,
        cx: &mut Context<Self>,
    ) {
        let id = self.request_id();
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        let Some(document) = language.document.clone() else {
            return;
        };
        language.in_flight = Some(InFlight {
            id: id.clone(),
            call: Call::Change,
            revision,
            at: 0,
        });
        let request = ChangeDocument {
            document: document.clone(),
            next_revision: revision,
            edits: vec![edit],
        };
        let connection = self.session.connection.clone();
        let pending = net::spawn(cx, async move {
            connection.change_language_document(request).await
        });
        let connection = self.session.connection.clone();
        let runtime = cx.global::<net::Runtime>().0.clone();
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let (document, uncertain_change) = match &result {
                Ok(version) => (version.clone(), None),
                Err(error) => (document, (!error.definitely_rejected()).then_some(revision)),
            };
            if this
                .update(cx, |tab, cx| {
                    tab.change_done(number, id, text, revision, result, cx)
                })
                .is_err()
            {
                runtime.spawn(close_document(connection, document, uncertain_change));
            }
        })
        .detach();
    }

    fn change_done(
        &mut self,
        number: u64,
        id: String,
        text: String,
        revision: u64,
        result: Result<DocumentVersion, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        if !awaiting(language, &id) {
            return;
        }
        language.in_flight = None;
        match result {
            Ok(version) => {
                language.document = Some(version);
                language.sent = text;
                language.synced = revision;
                language.diagnostics_due = true;
                language.diagnostics_attempts = 0;
                language.diagnostics_wait = None;
                language.diagnostics_retry_ready = false;
                language.diagnostics.clear();
                // The highlights were for the text before this change.
                language.highlighted = None;
            }
            Err(error) => {
                language.uncertain_change = (!error.definitely_rejected()).then_some(revision);
                language.broken = true;
            }
        }
        if self.finish_closing(number, cx) {
            return;
        }
        cx.notify();
        self.drive(cx);
    }

    fn send_syntax(
        &mut self,
        number: u64,
        revision: u64,
        range: ByteRange,
        cx: &mut Context<Self>,
    ) {
        let id = self.request_id();
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        let Some(document) = language.document.clone() else {
            return;
        };
        language.in_flight = Some(InFlight {
            id: id.clone(),
            call: Call::Syntax,
            revision,
            at: 0,
        });
        let request = SyntaxRequest { document, range };
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                connection
                    .project_syntax(request)
                    .await
                    .map_err(|_| "Syntax colours are unavailable for this file.".to_owned())
            },
            move |tab, result, cx| tab.syntax_done(number, id, revision, range, result, cx),
        );
    }

    fn syntax_done(
        &mut self,
        number: u64,
        id: String,
        revision: u64,
        range: ByteRange,
        result: Result<SyntaxView, String>,
        cx: &mut Context<Self>,
    ) {
        let current = self.active_number() == Some(number)
            && self.active_buffer().is_some_and(|buffer| {
                buffer.revision() == revision && visible_range(buffer, self.rows()) == range
            });
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        if !awaiting(language, &id) {
            return;
        }
        language.in_flight = None;
        if current {
            match result {
                Ok(view)
                    if language.document.as_ref() == Some(&view.document)
                        && view.queried_range == range =>
                {
                    language.highlighted = Some(range);
                    language.highlights = view.highlights;
                    language.syntax_failure = None;
                }
                _ => {
                    language.highlighted = None;
                    language.highlights.clear();
                    let attempts = if language.syntax_failure == Some((revision, range, 1)) {
                        2
                    } else {
                        1
                    };
                    language.syntax_failure = Some((revision, range, attempts));
                }
            }
        }
        cx.notify();
        self.drive(cx);
    }

    /// Send one operation to the runtime, with the language server the user chose for the file.
    fn send_lsp(
        &mut self,
        number: u64,
        call: Call,
        operation: LanguageOperation,
        revision: u64,
        cx: &mut Context<Self>,
    ) {
        let id = self.request_id();
        let at = offset_of(&operation);
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        let Some(document) = language.document.clone() else {
            return;
        };
        let flight = InFlight {
            id: id.clone(),
            call,
            revision,
            at,
        };
        language.in_flight = Some(flight.clone());
        let request = LanguageRequest {
            document,
            // The runtime resolves the current saved choice, including disabled settings.
            server_id: String::new(),
            request_id: id,
            operation,
        };
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move { Ok(connection.project_language_operation(request).await) },
            move |tab, result, cx| {
                if let Ok(result) = result {
                    tab.lsp_done(number, flight, result, cx);
                }
            },
        );
    }

    fn lsp_done(
        &mut self,
        number: u64,
        flight: InFlight,
        result: Result<LanguageReply, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let InFlight {
            id,
            call,
            revision,
            at,
        } = flight;
        let current = self.buffer_revision(number);
        let hover_current = self.active_number() == Some(number) && self.hover_target == Some(at);
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        if !awaiting(language, &id) {
            return;
        }
        language.in_flight = None;
        let mut notice = None;
        let mut definitions = None;
        let mut retry_diagnostics = false;
        let mut retry_one_shot = false;
        match result {
            Ok(reply)
                if reply.request_id == id
                    && language.document.as_ref() == Some(&reply.document)
                    && current == Some(revision) =>
            {
                match (call, reply.result) {
                    (Call::Hover, LanguageResult::Hover { contents, .. }) if hover_current => {
                        language.hover = (!contents.is_empty()).then_some(Hover { at, contents });
                    }
                    (Call::Completion, LanguageResult::Completion { items, .. }) => {
                        if items.is_empty() {
                            notice = Some("No completions found.");
                        }
                        self.completion_scroll.scroll_to_top_of_item(0);
                        language.completion = (!items.is_empty()).then_some(Completion {
                            at,
                            items,
                            selected: 0,
                        });
                    }
                    (Call::Definition, LanguageResult::Places(places)) => {
                        definitions = Some(places);
                    }
                    (Call::Diagnostics, LanguageResult::Diagnostics { items, .. }) => {
                        language.diagnostics = items;
                    }
                    (_, LanguageResult::Pending { .. }) if call.is_one_shot() => {
                        retry_one_shot = language.schedule_retry(call, at, revision);
                        if !retry_one_shot {
                            notice = unavailable_notice(call);
                        }
                    }
                    (Call::Diagnostics, LanguageResult::Pending { .. }) => {
                        retry_diagnostics = true;
                    }
                    (Call::Diagnostics, LanguageResult::Unavailable { .. }) => {
                        language.diagnostics.clear();
                    }
                    (_, LanguageResult::Unavailable { .. }) => {
                        notice = unavailable_notice(call);
                    }
                    _ => {}
                }
            }
            // The text changed while the call was out, so its positions no longer hold.
            Ok(_) => {}
            Err(error) if current == Some(revision) => {
                if error.definitely_rejected() {
                    notice = unavailable_notice(call);
                } else if call.is_one_shot() {
                    retry_one_shot = language.schedule_retry(call, at, revision);
                    if !retry_one_shot {
                        notice = unavailable_notice(call);
                    }
                } else if call == Call::Diagnostics {
                    retry_diagnostics = true;
                }
            }
            Err(_) => language.diagnostics_due |= call == Call::Diagnostics,
        }
        if self.active_number() == Some(number) {
            if let Some(notice) = notice {
                crate::toast::show(notice, cx);
            }
            if let Some(locations) = definitions {
                self.go_to(locations, cx);
            }
        }
        if retry_diagnostics {
            self.retry_diagnostics_later(number, cx);
        }
        if retry_one_shot {
            self.retry_one_shot_later(number, cx);
        }
        self.drive(cx);
        cx.notify();
    }

    /// Retry a temporary diagnostics failure only a few times, and only from a rendered editor.
    fn retry_diagnostics_later(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        if language.diagnostics_due
            || language.diagnostics_retry_ready
            || language.diagnostics_attempts >= 3
        {
            return;
        }
        let delay = std::time::Duration::from_secs(1 << language.diagnostics_attempts);
        language.diagnostics_attempts += 1;
        language.diagnostics_wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(delay).await;
            this.update(cx, |tab, cx| {
                if let Some(language) = tab.languages.get_mut(&number) {
                    language.diagnostics_retry_ready = true;
                    cx.notify();
                }
            })
            .ok();
        }));
    }

    pub(super) fn language_settings_changed(&mut self, cx: &mut Context<Self>) {
        if cx.global::<LanguageSettingsChanged>().0 != self.session.runtime_id {
            return;
        }
        let mut stale = Vec::new();
        for (&number, language) in &mut self.languages {
            language.diagnostics_due = true;
            language.diagnostics_attempts = 0;
            language.diagnostics_wait = None;
            language.diagnostics_retry_ready = false;
            language.diagnostics.clear();
            if let Some(flight) = language
                .in_flight
                .take_if(|flight| flight.call == Call::Diagnostics)
            {
                stale.push((number, flight.id));
            }
        }
        for (number, id) in stale {
            self.cancel_call(number, id, cx);
        }
        self.dismiss_popups(cx);
        cx.notify();
    }

    /// Asks a hover or go-to once more, a second after the server answered that it was still
    /// analyzing. A newer request, an edit or a dismissal cancels the retry first.
    fn retry_one_shot_later(&mut self, number: u64, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_secs(1))
                .await;
            this.update(cx, |tab, cx| tab.fire_retry(number, cx)).ok();
        })
        .detach();
    }

    fn fire_retry(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        let Some((call, operation, revision)) = language.retry.take() else {
            return;
        };
        if let Some(stale) = language.queue(call, operation, revision) {
            self.cancel_call(number, stale, cx);
        }
        self.drive(cx);
        cx.notify();
    }

    /// Ask for a one-shot answer at `operation`, for the active file. A newer request replaces a
    /// queued one, and an in-flight one that it makes stale is cancelled.
    fn request_one_shot(
        &mut self,
        call: Call,
        operation: LanguageOperation,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.files.active() else {
            return;
        };
        let Some(number) = self.files.number(index) else {
            return;
        };
        let Some(revision) = self.buffer_revision(number) else {
            return;
        };
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        if language.broken {
            if let Some(notice) = unavailable_notice(call) {
                crate::toast::show(notice, cx);
            }
            return;
        }
        if call == Call::Hover && language.user_asked_for_one_shot() {
            return;
        }
        match call {
            Call::Hover => language.hover = None,
            Call::Completion => language.completion = None,
            _ => {}
        }
        // A new request makes a pending retry of an older one stale.
        language.retry = None;
        language.retried = false;
        if let Some(stale) = language.queue(call, operation, revision) {
            self.cancel_call(number, stale, cx);
        }
        self.drive(cx);
        cx.notify();
    }

    /// Tell the runtime to stop a one-shot request that no longer matters. Its answer, if it still
    /// arrives, is ignored.
    fn cancel_call(&mut self, number: u64, id: String, cx: &mut Context<Self>) {
        let Some(document) = self
            .languages
            .get(&number)
            .and_then(|language| language.document.clone())
        else {
            return;
        };
        let request = CancelLanguageRequest {
            document,
            request_id: id,
        };
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                connection
                    .cancel_language_request(request)
                    .await
                    .map_err(|_| "The request could not be cancelled.".to_owned())
            },
            |_, _, _| {},
        );
    }

    /// Close the file's document in the runtime, once its tab has closed. A change or an open still
    /// in flight is awaited first, because the answer to it names the document to close.
    pub(super) fn close_language(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        let awaiting_mutation = matches!(
            language.in_flight.as_ref().map(|flight| flight.call),
            Some(Call::Open | Call::Change)
        );
        if awaiting_mutation {
            language.closing = true;
            return;
        }
        self.close_file_document(number, cx);
    }

    /// The file closed while a change or an open was out. Once that call answers, its state goes and
    /// its document closes. Returns whether it did.
    fn finish_closing(&mut self, number: u64, cx: &mut Context<Self>) -> bool {
        if !self
            .languages
            .get(&number)
            .is_some_and(|language| language.closing)
        {
            return false;
        }
        self.close_file_document(number, cx);
        true
    }

    pub(super) fn close_documents_on_release(&mut self, cx: &mut gpui::App) {
        let runtime = cx.global::<net::Runtime>().0.clone();
        for (_, language) in self.languages.drain() {
            // The open/change task closes the document if this editor is gone.
            if matches!(
                language.in_flight.as_ref().map(|flight| flight.call),
                Some(Call::Open | Call::Change)
            ) {
                continue;
            }
            if let Some(document) = language.document {
                runtime.spawn(close_document(
                    self.session.connection.clone(),
                    document,
                    language.uncertain_change,
                ));
            }
        }
    }

    /// Close the removed file's document in the runtime. Nothing waits for the answer.
    fn close_file_document(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(language) = self.languages.remove(&number) else {
            return;
        };
        if let Some(document) = language.document {
            cx.global::<net::Runtime>().0.spawn(close_document(
                self.session.connection.clone(),
                document,
                language.uncertain_change,
            ));
        }
    }

    /// Drop the popups after a change to the text, and cancel a request they were waiting for.
    pub(super) fn language_edited(&mut self, cx: &mut Context<Self>) {
        if let Some(number) = self.active_number() {
            let revision = self.buffer_revision(number);
            if let Some(language) = self.languages.get_mut(&number) {
                if revision != Some(language.synced) {
                    language.highlighted = None;
                    language.highlights.clear();
                    language.syntax_failure = None;
                }
            }
        }
        self.dismiss_popups(cx);
        self.drive(cx);
    }

    /// Close the hover and completion popups, and cancel a request that was still out for them.
    pub(super) fn dismiss_popups(&mut self, cx: &mut Context<Self>) {
        self.hover_target = None;
        self.hover_anchor = None;
        self.hover_wait = None;
        let Some(number) = self.active_number() else {
            return;
        };
        let stale = self
            .languages
            .get_mut(&number)
            .and_then(|language| language.dismiss());
        if let Some(stale) = stale {
            self.cancel_call(number, stale, cx);
        }
        cx.notify();
    }

    pub(super) fn clear_hover(&mut self, cx: &mut Context<Self>) {
        self.hover_wait = None;
        self.hover_target = None;
        self.hover_anchor = None;
        let Some(number) = self.active_number() else {
            return;
        };
        let Some(language) = self.languages.get_mut(&number) else {
            return;
        };
        let shown = language.hover.take().is_some();
        language.queued.take_if(|(call, _, _)| *call == Call::Hover);
        language.retry.take_if(|(call, _, _)| *call == Call::Hover);
        if let Some(flight) = language
            .in_flight
            .take_if(|flight| flight.call == Call::Hover)
        {
            self.cancel_call(number, flight.id, cx);
            self.drive(cx);
        }
        if shown {
            cx.notify();
        }
    }

    /// Wait for the pointer to settle before asking for its hover.
    pub(super) fn hover_text(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button.is_some() {
            return;
        }
        let (Some(geometry), Some(buffer)) = (self.geometry.get(), self.active_buffer()) else {
            return;
        };
        let at = byte_at(buffer, geometry, event.position);
        if self.hover_target == Some(at) {
            return;
        }
        self.clear_hover(cx);
        self.hover_target = Some(at);
        self.hover_anchor = Some(event.position);
        self.hover_wait = Some(cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(250))
                .await;
            this.update(cx, |tab, cx| {
                if tab.hover_target == Some(at) {
                    tab.request_one_shot(
                        Call::Hover,
                        LanguageOperation::Hover { offset: at as u32 },
                        cx,
                    );
                }
            })
            .ok();
        }));
    }

    /// Ctrl+Space: the completions at the caret.
    pub(super) fn trigger_completion(&mut self, cx: &mut Context<Self>) {
        let Some(caret) = self.caret_byte() else {
            return;
        };
        self.request_one_shot(
            Call::Completion,
            LanguageOperation::Completion {
                offset: caret as u32,
            },
            cx,
        );
    }

    /// F12: the definition of the symbol at the caret.
    pub(super) fn go_to_definition(&mut self, cx: &mut Context<Self>) {
        let Some(caret) = self.caret_byte() else {
            return;
        };
        self.request_one_shot(
            Call::Definition,
            LanguageOperation::Locate {
                target: LocateTarget::Definition,
                offset: caret as u32,
            },
            cx,
        );
    }

    /// The first place the definition lookup found. In this file the caret moves to it. In another
    /// file, that file opens with the caret placed there once it has loaded.
    fn go_to(&mut self, places: Vec<Place>, cx: &mut Context<Self>) {
        let found = !places.is_empty();
        // Only a place inside the project opens here. A library or another absolute path does not.
        let project = self.project.clone();
        let inside = places.into_iter().find(|place| {
            FileTarget {
                project_directory_id: project.clone(),
                path: place.path.clone(),
            }
            .valid()
        });
        let Some(place) = inside else {
            crate::toast::show(
                if found {
                    "The definition is outside this project."
                } else {
                    "No definition found."
                },
                cx,
            );
            return;
        };
        if self.active_file_path().as_deref() == Some(place.path.as_str()) {
            let Some(buffer) = self.active_buffer() else {
                return;
            };
            let at = place_offset(buffer, place.line, place.column.unwrap_or(1));
            self.apply(move |buffer| buffer.select(vec![Selection::caret(at)]), cx);
        } else {
            self.open_path(place.path, cx);
            if let Some(number) = self.active_number() {
                self.pending_reveals
                    .insert(number, (place.line, place.column.unwrap_or(1)));
                if self.active_buffer().is_some() {
                    self.apply_pending_reveal(number, cx);
                }
            }
        }
    }

    /// Apply the jump to the open that requested it, even if another tab is now active.
    pub(super) fn apply_pending_reveal(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some((line, column)) = self.pending_reveals.remove(&number) else {
            return;
        };
        if self.active_number() == Some(number) {
            if let Some(buffer) = self.active_buffer() {
                let at = place_offset(buffer, line, column);
                self.apply(|buffer| buffer.select(vec![Selection::caret(at)]), cx);
            }
        } else if let Some(index) = self.files.index_of(number) {
            if let Some(FileState::Ready(buffer)) = self.files.get_mut(index) {
                let at = place_offset(buffer, line, column);
                if buffer.select(vec![Selection::caret(at)]).is_ok() {
                    buffer.reveal_primary();
                }
            }
        }
    }

    /// Whether the completion list is open for the active file.
    pub(super) fn completion_open(&self) -> bool {
        self.active_language()
            .is_some_and(|language| language.completion.is_some())
    }

    pub(super) fn move_completion(&mut self, delta: isize, cx: &mut Context<Self>) {
        if let Some(number) = self.active_number() {
            if let Some(language) = self.languages.get_mut(&number) {
                language.move_completion(delta);
                if let Some(completion) = &language.completion {
                    self.completion_scroll.scroll_to_item(completion.selected);
                }
            }
        }
        cx.notify();
    }

    /// Insert the completion picked from the list. Its edit replaces the text it names. Without an
    /// edit, the insert text replaces the word before the caret. An item with neither is read-only.
    pub(super) fn accept_completion(&mut self, cx: &mut Context<Self>) {
        let Some(number) = self.active_number() else {
            return;
        };
        let Some(completion) = self
            .languages
            .get_mut(&number)
            .and_then(|language| language.completion.take())
        else {
            return;
        };
        let Some(item) = completion.items.get(completion.selected) else {
            return;
        };
        let replacement = match (&item.edit, &item.insert_text) {
            (Some(edit), _) => Some((
                edit.range.start as usize..edit.range.end as usize,
                edit.text.clone(),
            )),
            (None, Some(text)) => {
                let Some(caret) = self.caret_byte() else {
                    return;
                };
                let Some(buffer) = self.active_buffer() else {
                    return;
                };
                let source = buffer.source();
                let start = word_start(&source, caret.min(source.len()));
                Some((start..caret, text.clone()))
            }
            (None, None) => None,
        };
        match replacement {
            Some((range, text)) => {
                self.apply(move |buffer| buffer.replace_range(range, &text), cx);
            }
            None => crate::toast::show("This completion cannot be inserted.", cx),
        }
        cx.notify();
    }

    /// A click on a completion row: select it and insert it.
    pub(super) fn choose_completion(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some(number) = self.active_number() {
            if let Some(completion) = self
                .languages
                .get_mut(&number)
                .and_then(|language| language.completion.as_mut())
            {
                completion.selected = index;
            }
        }
        self.accept_completion(cx);
    }
}

async fn close_document(
    connection: NativeConnection,
    document: DocumentVersion,
    uncertain_change: Option<u64>,
) {
    // Closing the acknowledged revision prevents a late change from applying.
    // If the change already applied, only the submitted revision can close it.
    let submitted = uncertain_change.map(|revision| DocumentVersion {
        revision,
        ..document.clone()
    });
    if connection.close_language_document(document).await.is_err() {
        if let Some(submitted) = submitted {
            let _ = connection.close_language_document(submitted).await;
        }
    }
}

/// The diagnostic and syntax spans of one line, for the code area to paint. `range` is the span in
/// the document and `line` is the line's byte range. The result is relative to the line.
pub(super) fn line_range_within(range: &ByteRange, line: &Range<usize>) -> Option<Range<usize>> {
    let start = (range.start as usize).max(line.start);
    let end = (range.end as usize).min(line.end);
    (start < end).then(|| start - line.start..end - line.start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gpui::test]
    fn unavailable_hover_stays_quiet_after_a_retry(cx: &mut gpui::TestAppContext) {
        super::super::tests::with_editor_file(cx, |tab, cx| {
            let number = tab.files.number(0).unwrap();
            let revision = tab.buffer_revision(number).unwrap();
            let flight = InFlight {
                id: "hover".into(),
                call: Call::Hover,
                revision,
                at: 0,
            };
            let document = DocumentVersion {
                scope: tab.language_scope(),
                document_id: "file".into(),
                revision,
            };
            let mut language = Language::default();
            assert!(language.schedule_retry(Call::Hover, 0, revision));
            language.retry = None;
            language.synced = revision;
            language.document = Some(document.clone());
            language.in_flight = Some(flight.clone());
            tab.languages.insert(number, language);

            tab.lsp_done(
                number,
                flight.clone(),
                Ok(LanguageReply {
                    document,
                    request_id: flight.id,
                    result: LanguageResult::Pending {
                        reason: "private detail".into(),
                    },
                }),
                cx,
            );
            assert!(tab.languages[&number].retry.is_none());
            assert!(crate::toast::shown(cx).is_none());
        });
    }

    #[gpui::test]
    fn refused_definition_says_so_in_the_toast_without_changing_text(
        cx: &mut gpui::TestAppContext,
    ) {
        super::super::tests::with_editor_file(cx, |tab, cx| {
            let number = tab.files.number(0).unwrap();
            let revision = tab.buffer_revision(number).unwrap();
            let flight = InFlight {
                id: "definition".into(),
                call: Call::Definition,
                revision,
                at: 0,
            };
            tab.languages.entry(number).or_default().in_flight = Some(flight.clone());

            tab.lsp_done(number, flight, Err(ClientError::Forbidden), cx);
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't find the definition.")
            );
            assert_eq!(tab.active_buffer().unwrap().source(), "draft");
        });
    }

    #[test]
    fn a_completion_selection_wraps_around_the_list() {
        assert_eq!(completion_next(0, 3, -1), 2);
        assert_eq!(completion_next(2, 3, 1), 0);
        assert_eq!(completion_next(1, 3, 1), 2);
        assert_eq!(completion_next(0, 0, 1), 0);
    }

    #[test]
    fn the_word_before_the_caret_starts_at_its_first_identifier_char() {
        assert_eq!(word_start("let fo", 6), 4);
        assert_eq!(word_start("let ", 4), 4);
        assert_eq!(word_start("a_1+bc", 6), 4);
    }

    #[test]
    fn a_queued_request_is_dropped_when_the_text_has_changed() {
        let mut language = Language::default();
        language.queue(Call::Hover, LanguageOperation::Hover { offset: 1 }, 7);
        assert!(language.take_queued(8).is_none());
        language.queue(Call::Hover, LanguageOperation::Hover { offset: 1 }, 7);
        assert!(language.take_queued(7).is_some());
    }

    #[test]
    fn a_newer_one_shot_request_makes_the_one_in_flight_stale() {
        let mut language = Language::default();
        language.in_flight = Some(InFlight {
            id: "old".to_owned(),
            call: Call::Hover,
            revision: 1,
            at: 0,
        });
        let stale = language.queue(
            Call::Completion,
            LanguageOperation::Completion { offset: 2 },
            1,
        );
        assert_eq!(stale.as_deref(), Some("old"));
        assert!(language.in_flight.is_none());
    }

    #[test]
    fn a_hover_never_displaces_a_go_to_or_completion_the_user_asked_for() {
        let mut language = Language::default();
        language.in_flight = Some(InFlight {
            id: "go-to".to_owned(),
            call: Call::Definition,
            revision: 1,
            at: 0,
        });
        let hover = LanguageOperation::Hover { offset: 2 };
        assert!(language.queue(Call::Hover, hover.clone(), 1).is_none());
        assert_eq!(
            language.in_flight.as_ref().map(|flight| flight.id.as_str()),
            Some("go-to")
        );

        language.in_flight = None;
        language.queue(
            Call::Definition,
            LanguageOperation::Locate {
                target: LocateTarget::Definition,
                offset: 2,
            },
            1,
        );
        assert!(language.queue(Call::Hover, hover, 1).is_none());
        assert_eq!(
            language.queued.as_ref().map(|queued| queued.0),
            Some(Call::Definition)
        );
    }

    #[test]
    fn a_still_analyzing_hover_or_go_to_is_asked_once_more() {
        let mut language = Language::default();
        assert!(!language.schedule_retry(Call::Diagnostics, 3, 1));
        assert!(language.schedule_retry(Call::Definition, 9, 1));
        assert!(matches!(
            language.retry,
            Some((
                Call::Definition,
                LanguageOperation::Locate { offset: 9, .. },
                1
            ))
        ));
        assert!(!language.schedule_retry(Call::Hover, 9, 1));
    }

    #[test]
    fn dismissing_the_popups_cancels_a_pending_retry() {
        let mut language = Language::default();
        assert!(language.schedule_retry(Call::Hover, 4, 1));
        language.dismiss();
        assert!(language.retry.is_none());
    }

    #[test]
    fn a_go_to_asks_at_the_caret_so_a_retry_asks_there_again() {
        let locate = LanguageOperation::Locate {
            target: LocateTarget::Definition,
            offset: 12,
        };
        assert_eq!(offset_of(&locate), 12);
    }

    #[test]
    fn a_span_is_clipped_to_the_line_it_falls_on() {
        let span = ByteRange { start: 3, end: 12 };
        assert_eq!(line_range_within(&span, &(0..5)), Some(3..5));
        assert_eq!(line_range_within(&span, &(5..9)), Some(0..4));
        assert_eq!(line_range_within(&span, &(12..20)), None);
    }
}
