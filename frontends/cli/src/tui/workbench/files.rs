//! Authorized direct-child navigation and exact-path opens share retained tabs.
//! No frontend directory walk, Git-as-all-files, or unconditional write fallback.
use super::editor::{self, LanguageState};
use crate::tui::theme;
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use kanto_client::{
    connection::ClientError, project_editor::EditorConnection,
    project_files::ProjectFilesConnection,
};
use kanto_contracts::projects::{
    editor::{FileSnapshot, FileTarget, SaveOutcome, FILE_UNAVAILABLE_STATUS},
    file_tree::*,
    language::{DocumentVersion, LanguageScope},
};
use kanto_frontend_shared::editor::{Buffer, BufferError, SaveTicket};
use ratatui::{
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};
use std::{
    collections::HashSet,
    time::{Duration, Instant},
};
use unicode_segmentation::UnicodeSegmentation;

mod tree;
mod view;
use tree::Browser;
use view::{draw_browser, editor_area};
#[cfg(test)]
mod tests;

#[derive(Default)]
pub(super) struct Files {
    pub tabs: Vec<FileTab>,
    pub selected: usize,
    next_id: u64,
    opens: Vec<(u64, FileTarget)>,
    latest_open: Option<u64>,
    retired_language: Vec<DocumentVersion>,
    close_retries: Vec<(Instant, DocumentVersion, u8)>,
    path_form: Option<String>,
    discard: Option<(u64, u64)>,
    pub message: String,
    pub copy: Option<String>,
    browser: Browser,
    editor_preferences: kanto_contracts::configuration::EditorPreferences,
}
pub(super) struct FileTab {
    pub id: u64,
    pub buffer: Buffer,
    pub language: LanguageState,
    pub modal: editor::Modal,
    pending: Option<PendingSave>,
    save_notice: Option<&'static str>,
    inspect: bool,
    inspection: Option<u64>,
    conflict: bool,
    external_unknown: bool,
    external_stopped: bool,
    search: Option<editor::SearchForm>,
}
struct PendingSave {
    id: u64,
    ticket: SaveTicket,
    state: SaveState,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum SaveState {
    InFlight,
    Uncertain,
    Retryable,
}
pub(super) enum FileRequest {
    List {
        id: u64,
        request: ListDirectory,
    },
    Open {
        id: u64,
        target: FileTarget,
    },
    Save {
        file: u64,
        id: u64,
        ticket: SaveTicket,
    },
    Reconcile {
        file: u64,
        read: u64,
        id: u64,
        target: FileTarget,
    },
    ExternalInspect {
        file: u64,
        read: u64,
        target: FileTarget,
    },
}
pub(super) enum FileReply {
    List {
        id: u64,
        request: ListDirectory,
        result: Result<DirectoryListing, ClientError>,
    },
    Open {
        id: u64,
        target: FileTarget,
        result: Result<FileSnapshot, ClientError>,
    },
    Save {
        file: u64,
        id: u64,
        result: Result<SaveOutcome, ClientError>,
    },
    Reconcile {
        file: u64,
        read: u64,
        id: u64,
        result: Result<FileSnapshot, ClientError>,
    },
    ExternalInspect {
        file: u64,
        read: u64,
        result: Result<FileSnapshot, ClientError>,
    },
}
const OPEN_FILE: &str = "Couldn't open the file.";
const SAVE_FILE: &str = "Couldn't save the file.";
const CHECK_FILE: &str = "The file may not have saved.";
const CHANGED_FILE: &str = "The file changed. Review it before saving.";
const UNAVAILABLE_FILE: &str = "File unavailable. Copy your edits or discard them.";

fn edit_message(error: BufferError) -> &'static str {
    if error == BufferError::Composing {
        "Finish typing, then try again."
    } else {
        "Couldn't change the file."
    }
}

impl Files {
    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }
    pub fn begin_open(
        &mut self,
        project: String,
        path: String,
    ) -> Result<Option<FileRequest>, ClientError> {
        let target = FileTarget {
            project_directory_id: project,
            path,
        };
        if !target.valid() {
            return Err(ClientError::InvalidRequest);
        }
        self.browser.focused = false;
        self.message.clear();
        if let Some(index) = self.tabs.iter().position(|t| t.buffer.target == target) {
            self.selected = index;
            self.latest_open = None;
            return Ok(None);
        }
        let previous = self.opens.iter().position(|(_, t)| t == &target);
        let id = self.id();
        // Manual retry of a cancelled/lost *read*. Fresh request identity rejects
        // its old response; this is never a revision-bound save replay.
        if let Some(index) = previous {
            self.opens[index] = (id, target.clone());
        } else {
            self.opens.push((id, target.clone()));
        }
        self.latest_open = Some(id);
        Ok(Some(FileRequest::Open { id, target }))
    }
    pub fn begin_save(&mut self) -> Result<FileRequest, ClientError> {
        let id = self.id();
        let tab = self
            .tabs
            .get_mut(self.selected)
            .ok_or(ClientError::InvalidRequest)?;
        self.message.clear();
        if let Some(pending) = tab
            .pending
            .as_mut()
            .filter(|p| p.state == SaveState::Retryable && tab.inspection.is_none())
        {
            // A user can explicitly retry only after checking the unchanged file.
            // The original compare-and-save ticket must be reused.
            pending.state = SaveState::InFlight;
            tab.save_notice = None;
            return Ok(FileRequest::Save {
                file: tab.id,
                id: pending.id,
                ticket: pending.ticket.clone(),
            });
        }
        if tab.pending.is_some() || tab.conflict || tab.external_unknown {
            tab.save_notice = tab.blocked_save_notice();
            return Err(ClientError::Conflict);
        }
        let ticket = tab.buffer.save_ticket().map_err(|error| {
            tab.save_notice = Some(if error == BufferError::Composing {
                edit_message(error)
            } else {
                SAVE_FILE
            });
            ClientError::InvalidRequest
        })?;
        tab.pending = Some(PendingSave {
            id,
            ticket: ticket.clone(),
            state: SaveState::InFlight,
        });
        tab.save_notice = None;
        Ok(FileRequest::Save {
            file: tab.id,
            id,
            ticket,
        })
    }
    fn reconcile(&mut self) -> Result<FileRequest, ClientError> {
        let read = self.id();
        self.tabs
            .get_mut(self.selected)
            .and_then(|tab| tab.inspect(read))
            .ok_or(ClientError::InvalidRequest)
    }
    pub fn apply(&mut self, reply: FileReply) -> Result<(), ClientError> {
        match reply {
            FileReply::List {
                id,
                request,
                result,
            } => {
                self.browser.apply(id, request, result)?;
            }
            FileReply::Open { id, target, result } => {
                let Some(index) = self
                    .opens
                    .iter()
                    .position(|(i, t)| *i == id && *t == target)
                else {
                    return Err(ClientError::StaleContext);
                };
                self.opens.remove(index);
                match result {
                    Ok(file) if file.target == target && file.revision.valid() => {
                        let Ok(buffer) = Buffer::open(file) else {
                            if self.latest_open.take_if(|latest| *latest == id).is_some() {
                                self.message = OPEN_FILE.into();
                            }
                            return Ok(());
                        };
                        let mut modal = editor::Modal::default();
                        modal
                            .set_vim(self.editor_preferences.vim_mode, &buffer)
                            .map_err(|_| ClientError::Conflict)?;
                        self.tabs.push(FileTab {
                            id,
                            buffer,
                            pending: None,
                            save_notice: None,
                            inspect: false,
                            inspection: None,
                            conflict: false,
                            external_unknown: false,
                            external_stopped: false,
                            search: None,
                            language: LanguageState::default(),
                            modal,
                        });
                        if self.latest_open == Some(id) {
                            self.selected = self.tabs.len() - 1;
                            self.latest_open = None;
                            self.message.clear();
                        }
                    }
                    Ok(_) | Err(ClientError::InvalidResponse | ClientError::StaleContext) => {
                        self.latest_open.take_if(|latest| *latest == id);
                    }
                    Err(error) => {
                        if matches!(error, ClientError::Unauthorized | ClientError::Forbidden) {
                            self.browser.revoke();
                        }
                        if self.latest_open.take_if(|latest| *latest == id).is_some() {
                            self.message = OPEN_FILE.into();
                        }
                    }
                }
            }
            FileReply::Save { file, id, result } => {
                let tab = self
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == file)
                    .ok_or(ClientError::StaleContext)?;
                let pending = tab
                    .pending
                    .as_ref()
                    .filter(|p| p.id == id && p.state == SaveState::InFlight)
                    .ok_or(ClientError::StaleContext)?;
                match result {
                    Ok(SaveOutcome::Saved { file })
                        if tab.buffer.acknowledge(&pending.ticket, &file) =>
                    {
                        tab.pending = None;
                        tab.save_notice = None;
                    }
                    Ok(SaveOutcome::Conflict { current_revision }) if current_revision.valid() => {
                        tab.pending = None;
                        tab.conflict = true;
                        tab.save_notice = Some(CHANGED_FILE);
                    }
                    Err(ClientError::Rejected(FILE_UNAVAILABLE_STATUS)) => {
                        tab.file_unavailable();
                    }
                    Err(error)
                        if error.definitely_rejected() && error != ClientError::StaleContext =>
                    {
                        if matches!(error, ClientError::Unauthorized | ClientError::Forbidden) {
                            self.browser.revoke();
                        }
                        tab.pending = None;
                        tab.save_notice = Some(SAVE_FILE);
                    }
                    _ => {
                        tab.pending.as_mut().expect("pending save").state = SaveState::Uncertain;
                        tab.save_notice = None;
                        tab.inspect = true;
                    }
                }
            }
            FileReply::ExternalInspect { file, read, result } => {
                let tab = self
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == file && t.external_unknown && t.inspection == Some(read))
                    .ok_or(ClientError::StaleContext)?;
                tab.inspection = None;
                match result {
                    Ok(snapshot)
                        if snapshot.target == tab.buffer.target
                            && snapshot.revision.valid()
                            && tab.external_stopped =>
                    {
                        tab.external_unknown = false;
                        tab.conflict = snapshot != tab.buffer.saved_snapshot();
                        tab.save_notice = tab.conflict.then_some(CHANGED_FILE);
                    }
                    result => {
                        if matches!(
                            result,
                            Err(ClientError::Unauthorized | ClientError::Forbidden)
                        ) {
                            self.browser.revoke();
                        }
                        tab.save_notice = Some(CHECK_FILE);
                    }
                }
            }
            FileReply::Reconcile {
                file,
                read,
                id,
                result,
            } => {
                let tab = self
                    .tabs
                    .iter_mut()
                    .find(|t| t.id == file && t.inspection == Some(read))
                    .ok_or(ClientError::StaleContext)?;
                let pending = tab
                    .pending
                    .as_ref()
                    .filter(|p| p.id == id && p.state != SaveState::InFlight)
                    .ok_or(ClientError::StaleContext)?;
                tab.inspection = None;
                match result {
                    Ok(file) if file.target == tab.buffer.target && file.revision.valid() => {
                        if file.content == pending.ticket.request.content
                            && tab.buffer.acknowledge(&pending.ticket, &file)
                        {
                            tab.pending = None;
                            tab.save_notice = None;
                        } else if file.revision != pending.ticket.request.expected_revision {
                            // The old expected-revision write cannot overwrite this
                            // new source. Do not adopt another writer's text/revision.
                            tab.pending = None;
                            tab.conflict = true;
                            tab.save_notice = Some(CHANGED_FILE);
                        } else {
                            tab.pending.as_mut().expect("pending save").state =
                                if file == tab.buffer.saved_snapshot() {
                                    SaveState::Retryable
                                } else {
                                    SaveState::Uncertain
                                };
                            tab.save_notice = Some(CHECK_FILE);
                        }
                    }
                    Err(ClientError::Rejected(FILE_UNAVAILABLE_STATUS)) => {
                        tab.file_unavailable();
                    }
                    result => {
                        if matches!(
                            result,
                            Err(ClientError::Unauthorized | ClientError::Forbidden)
                        ) {
                            self.browser.revoke();
                        }
                        tab.pending.as_mut().expect("pending save").state = SaveState::Uncertain;
                        tab.save_notice = Some(CHECK_FILE);
                    }
                }
            }
        }
        Ok(())
    }
    pub fn can_retire(&self) -> bool {
        self.tabs.iter().all(|t| {
            !t.buffer.dirty() && !t.buffer.composing() && t.pending.is_none() && !t.external_unknown
        })
    }
    pub fn close_selected(&mut self) -> Result<(), ClientError> {
        let tab = self
            .tabs
            .get(self.selected)
            .ok_or(ClientError::InvalidRequest)?;
        if tab.buffer.dirty()
            || tab.buffer.composing()
            || tab.pending.is_some()
            || tab.external_unknown
        {
            return Err(ClientError::Conflict);
        }
        let mut tab = self.tabs.remove(self.selected);
        self.message.clear();
        self.retired_language.extend(tab.language.retire());
        self.selected = self.selected.min(self.tabs.len().saturating_sub(1));
        Ok(())
    }
    pub fn retire_language(&mut self) -> Vec<editor::LanguageRequest> {
        for tab in &mut self.tabs {
            self.retired_language.extend(tab.language.retire());
        }
        self.retired_language
            .drain(..)
            .map(|document| editor::LanguageRequest::close(document, 0))
            .collect()
    }

    pub fn poll_language_cleanup(&mut self) -> Option<editor::LanguageRequest> {
        for tab in &mut self.tabs {
            self.retired_language.extend(tab.language.take_retired());
        }
        let now = Instant::now();
        if let Some(index) = self.close_retries.iter().position(|(at, _, _)| now >= *at) {
            let (_, document, retries) = self.close_retries.swap_remove(index);
            return Some(editor::LanguageRequest::close(document, retries));
        }
        self.retired_language
            .pop()
            .map(|document| editor::LanguageRequest::close(document, 0))
    }
    pub fn poll_language(
        &mut self,
        scope: LanguageScope,
        viewport: Rect,
    ) -> Option<editor::LanguageRequest> {
        if let Some(request) = self.poll_language_cleanup() {
            return Some(request);
        }
        if self.discard.is_some() || self.path_form.is_some() {
            return None;
        }
        let viewport = source_area(
            editor_area(files_body(viewport), &self.browser),
            self.notice(),
        );
        if viewport.is_empty() {
            return None;
        }
        let tab = self.tabs.get_mut(self.selected)?;
        let height = viewport.height;
        let search = tab
            .search
            .as_ref()
            .map_or(0, |_| editor::search_height(height));
        tab.buffer.view.visible_lines = usize::from(height.saturating_sub(search)).max(1);
        if tab.search.is_some() {
            tab.buffer.reveal_primary();
        } else {
            tab.modal.reveal(&mut tab.buffer);
        }
        tab.language
            .poll(tab.id, scope, &tab.buffer, tab.modal.caret(&tab.buffer))
    }
    pub fn apply_language(&mut self, reply: editor::LanguageReply) -> Result<(), ClientError> {
        if let Some((document, retries, result)) = reply.closed() {
            if retries < 2
                && matches!(
                    result,
                    Err(ClientError::Offline
                        | ClientError::Rejected(502..=504)
                        | ClientError::Refused {
                            status: 502..=504,
                            ..
                        })
                )
            {
                let delay = Duration::from_millis(200 * (1 << retries));
                self.close_retries
                    .push((Instant::now() + delay, document.clone(), retries + 1));
            }
            return Ok(());
        }
        let created = reply.created_document();
        let result = if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == reply.file_id()) {
            tab.language.apply(reply, &tab.buffer)
        } else {
            Err(ClientError::StaleContext)
        };
        if result.is_err() {
            if let Some(document) = created {
                self.retired_language.push(document);
            }
        }
        result
    }
    pub fn poll_listing(&mut self, project: String) -> Option<FileRequest> {
        if self
            .browser
            .target
            .as_ref()
            .is_some_and(|t| t.project_directory_id == project)
        {
            if let Some(index) = self
                .tabs
                .iter()
                .position(|tab| tab.inspect && tab.buffer.target.project_directory_id == project)
            {
                let read = self.id();
                return self.tabs[index].inspect(read);
            }
            let id = self.next_id + 1;
            let retry = self.browser.retry(id);
            if retry.is_some() {
                self.next_id = id;
            }
            return retry;
        }
        self.begin_list(project, String::new(), false)
    }
    /// Parent can revoke visible names on a session/grant retirement without
    /// discarding dirty buffers or uncertain writes belonging to that owner.
    pub fn revoke_listing(&mut self) {
        self.browser.revoke();
    }
    /// Saved choice arrives only through the root's matching runtime/session
    /// acknowledgement. All file buffers and Undo stay mounted. IME defers the
    /// entire grammar change rather than partially switching retained tabs.
    pub fn apply_editor_preferences(
        &mut self,
        preferences: kanto_contracts::configuration::EditorPreferences,
    ) -> Result<(), ClientError> {
        if self.tabs.iter().any(|t| t.buffer.composing()) {
            return Err(ClientError::Conflict);
        }
        if !preferences.valid() {
            return Err(ClientError::InvalidRequest);
        }
        for tab in &mut self.tabs {
            tab.modal
                .set_vim(preferences.vim_mode, &tab.buffer)
                .map_err(|_| ClientError::Conflict)?;
        }
        self.editor_preferences = preferences;
        Ok(())
    }
    /// Manual Open externally action. Root establishes verified local path and
    /// current Workbench owner first, then redraws the SAME terminal on return.
    /// Changed disk creates a comparison/reopen gate, never buffer replacement.
    pub fn handoff_selected(
        &mut self,
        path: &std::path::Path,
        selected_runtime: &str,
        installed_local_runtime: &str,
    ) -> anyhow::Result<()> {
        let tab = self
            .tabs
            .get_mut(self.selected)
            .ok_or_else(|| anyhow::anyhow!("Choose a file."))?;
        self.message.clear();
        if tab.pending.is_some() || tab.conflict || tab.external_unknown {
            tab.save_notice = tab.blocked_save_notice();
            return Ok(());
        }
        let outcome = match editor::handoff(
            &self.editor_preferences,
            path,
            selected_runtime,
            installed_local_runtime,
            &tab.buffer,
        ) {
            Ok(outcome) => outcome,
            Err(editor::HandoffError::Unknown { stopped }) => {
                tab.external_unknown = true;
                tab.external_stopped = stopped;
                tab.save_notice = None;
                tab.inspect = true;
                return Ok(());
            }
            Err(error) => {
                self.message = error.notice().into();
                return Ok(());
            }
        };
        if outcome.disk_changed {
            tab.conflict = true;
        }
        tab.save_notice = tab.conflict.then_some(CHANGED_FILE);
        Ok(())
    }
    pub fn set_explorer_width(&mut self, columns: u16) {
        self.browser.width = columns.clamp(28, 60);
    }
    fn begin_list(&mut self, project: String, path: String, more: bool) -> Option<FileRequest> {
        let id = self.id();
        if self.browser.focused {
            self.latest_open = None;
        }
        self.browser.begin(id, project, path, more)
    }
    pub fn handle_input(&mut self, event: &Event, project: String) -> Option<FileRequest> {
        if matches!(event, Event::Key(key) if key.kind == KeyEventKind::Release) {
            return None;
        }
        if self
            .tabs
            .get(self.selected)
            .is_some_and(|t| t.external_unknown)
        {
            if matches!(event, Event::Key(key) if key.code == KeyCode::F(3)) {
                return self.reconcile().ok();
            }
            if matches!(event, Event::Key(_) | Event::Paste(_))
                && self.tabs[self.selected].save_notice.is_none()
            {
                self.message.clear();
                self.tabs[self.selected].save_notice = Some(CHECK_FILE);
            }
            return None;
        }
        if let Some((file_id, revision)) = self.discard {
            if let Event::Key(key) = event {
                match key.code {
                    KeyCode::Esc => self.discard = None,
                    KeyCode::Enter
                        if key.kind == KeyEventKind::Press && key.modifiers.is_empty() =>
                    {
                        self.discard = None;
                        let Some(index) = self.tabs.iter().position(|t| t.id == file_id) else {
                            return None;
                        };
                        let tab = &self.tabs[index];
                        if tab.buffer.revision() != revision
                            || tab.buffer.composing()
                            || tab.pending.is_some()
                        {
                            self.message = "Something changed. Try discarding again.".into();
                            return None;
                        }
                        let path = tab.buffer.target.path.clone();
                        let project = tab.buffer.target.project_directory_id.clone();
                        let mut tab = self.tabs.remove(index);
                        self.retired_language.extend(tab.language.retire());
                        self.selected = self.selected.min(self.tabs.len().saturating_sub(1));
                        // Explicitly acknowledged local discard only. Reopen is an
                        // authorized backend read, never a write or forced save.
                        return match self.begin_open(project, path) {
                            Ok(request) => request,
                            Err(_) => {
                                self.message = OPEN_FILE.into();
                                None
                            }
                        };
                    }
                    _ => {}
                }
            }
            return None;
        }
        if let Some(path) = &mut self.path_form {
            match event {
                Event::Key(key) if key.code == KeyCode::Esc => {
                    self.path_form = None;
                    self.message.clear();
                }
                Event::Key(key) if key.code == KeyCode::Enter => {
                    let path = self.path_form.take().expect("path form");
                    match self.begin_open(project, path.clone()) {
                        Ok(request) => return request,
                        Err(_) => {
                            self.path_form = Some(path);
                            self.message = "Check the file name.".into();
                        }
                    }
                }
                _ => {
                    edit_field(path, event, 4096);
                    self.message.clear();
                }
            }
            return None;
        }
        // Forms own every key before the editor grammar or tab/focus shortcuts.
        if !self.browser.focused {
            if let Some(tab) = self.tabs.get_mut(self.selected) {
                if let Some(form) = &mut tab.search {
                    if matches!(event, Event::Key(key) if key.code == KeyCode::Esc) {
                        tab.search = None;
                    } else if tab.pending.is_some()
                        && matches!(event, Event::Key(key) if key.code == KeyCode::Enter && key.modifiers.contains(KeyModifiers::CONTROL))
                    {
                        self.message.clear();
                        tab.save_notice = tab.blocked_save_notice();
                    } else if let Err(error) = form.handle(event, &mut tab.buffer) {
                        self.message = edit_message(error).into();
                    } else {
                        self.message.clear();
                    }
                    return None;
                }
                if tab.modal.command.is_some() {
                    return self.handle_modal(event);
                }
                if tab.pending.is_some()
                    && (tab.language.is_modal()
                        || matches!(event, Event::Key(key) if key.code == KeyCode::F(9)))
                    && !matches!(event, Event::Key(key) if key.code == KeyCode::Esc
                        || key.code == KeyCode::Char('c') && key.modifiers == KeyModifiers::CONTROL)
                {
                    self.message.clear();
                    tab.save_notice = tab.blocked_save_notice();
                    return None;
                }
                if matches!(event, Event::Key(key) if key.code == KeyCode::F(9) && key.modifiers.is_empty() && key.kind == KeyEventKind::Press)
                    && !tab.language.is_modal()
                {
                    if let Err(error) = tab.modal.before_search(&mut tab.buffer) {
                        self.message = edit_message(error).into();
                        return None;
                    }
                }
                let (handled, notice) = tab.language.handle_input(event, &mut tab.buffer);
                if let Some(notice) = notice {
                    self.message = notice.into();
                }
                if handled {
                    return None;
                }
            }
        }
        if let Event::Key(key) = event {
            if key.code == KeyCode::F(7) {
                self.message.clear();
                self.path_form = Some(if self.browser.focused {
                    self.browser.selected.clone()
                } else {
                    String::new()
                });
                return None;
            }
            if matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
                && key.modifiers.contains(KeyModifiers::CONTROL)
                && !self.tabs.is_empty()
            {
                self.selected = if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.code == KeyCode::BackTab
                {
                    (self.selected + self.tabs.len() - 1) % self.tabs.len()
                } else {
                    (self.selected + 1) % self.tabs.len()
                };
                self.latest_open = None;
                self.message.clear();
                self.browser.focused = false;
                return None;
            }
            if key.code == KeyCode::Char('e') && key.modifiers.contains(KeyModifiers::CONTROL) {
                self.browser.focused = !self.browser.focused;
                self.latest_open = None;
                return None;
            }
            if key.code == KeyCode::F(3) {
                return match self.reconcile() {
                    Ok(r) => Some(r),
                    Err(_) => None,
                };
            }
            if self.browser.focused {
                // Ctrl navigation is owned by the parent, never a local alias.
                if key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
                {
                    return None;
                }
                match key.code {
                    KeyCode::Esc => self.browser.focused = false,
                    KeyCode::Up | KeyCode::Char('k') => self.browser.navigate(-1),
                    KeyCode::Down | KeyCode::Char('j') => self.browser.navigate(1),
                    KeyCode::Home | KeyCode::Char('g') => self.browser.top(),
                    KeyCode::End | KeyCode::Char('G') => self.browser.end(),
                    KeyCode::PageUp => self.browser.page(false),
                    KeyCode::PageDown => self.browser.page(true),
                    KeyCode::Backspace | KeyCode::Left | KeyCode::Char('h') => {
                        self.browser.parent()
                    }
                    KeyCode::Char('r') | KeyCode::F(5) => {
                        let path = self.browser.selected_directory().to_owned();
                        return self.begin_list(project, path, false);
                    }
                    KeyCode::Char('m') => {
                        let path = self.browser.selected_directory().to_owned();
                        return self.begin_list(project, path, true);
                    }
                    KeyCode::Enter | KeyCode::Right | KeyCode::Char('l') => {
                        let Some(row) = self.browser.selected_row().cloned() else {
                            return None;
                        };
                        match row.kind {
                            Some(EntryKind::Directory) => {
                                if self.browser.expanded(&row.path) {
                                    if key.code == KeyCode::Enter {
                                        self.browser.collapse(&row.path);
                                    } else {
                                        self.browser.first_child(&row.path);
                                    }
                                } else if self.browser.expand(&row.path) {
                                    return self.begin_list(project, row.path, false);
                                }
                            }
                            Some(EntryKind::File) if key.code == KeyCode::Enter => {
                                return match self.begin_open(project, row.path) {
                                    Ok(request) => request,
                                    Err(_) => {
                                        self.message = OPEN_FILE.into();
                                        None
                                    }
                                }
                            }
                            Some(EntryKind::Symlink) => {
                                self.browser.error = Some("Symlink: not followed or opened".into())
                            }
                            Some(EntryKind::Other) => {
                                self.browser.error = Some("Special file: cannot open".into())
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                return None;
            }
            if key.code == KeyCode::F(8) && !key.modifiers.contains(KeyModifiers::CONTROL) {
                self.close_action();
                return None;
            }
            if key.code == KeyCode::F(8) && key.modifiers.contains(KeyModifiers::CONTROL) {
                if key.kind != KeyEventKind::Press {
                    return None;
                }
                if let Some(tab) = self.tabs.get_mut(self.selected) {
                    if tab.pending.is_some() {
                        self.message.clear();
                        tab.save_notice = tab.blocked_save_notice();
                    } else if tab.buffer.composing() {
                        self.message = edit_message(BufferError::Composing).into();
                    } else {
                        self.discard = Some((tab.id, tab.buffer.revision()));
                    }
                }
                return None;
            }
            if key.code == KeyCode::Char('s') && key.modifiers.contains(KeyModifiers::CONTROL) {
                return match self.begin_save() {
                    Ok(r) => Some(r),
                    Err(_) => None,
                };
            }
        }
        if self.browser.focused {
            return None;
        }
        let Some(tab) = self.tabs.get_mut(self.selected) else {
            return None;
        };
        if let Event::Key(key) = event {
            if key.code == KeyCode::Char('f') && key.modifiers.contains(KeyModifiers::CONTROL) {
                if let Err(error) = tab.modal.before_search(&mut tab.buffer) {
                    self.message = edit_message(error).into();
                    return None;
                }
                tab.search = Some(editor::SearchForm::default());
                return None;
            }
            if key.code == KeyCode::F(5) {
                tab.language.retry();
                return None;
            }
            if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
                self.copy = Some(
                    tab.buffer
                        .selections()
                        .iter()
                        .map(|s| tab.buffer.slice(s.range()))
                        .collect::<Vec<_>>()
                        .join("\n"),
                );
                return None;
            }
        }
        self.handle_modal(event)
    }
    fn handle_modal(&mut self, event: &Event) -> Option<FileRequest> {
        let tab = self.tabs.get_mut(self.selected)?;
        let revision = tab.buffer.revision();
        let composing = tab.buffer.composing();
        let blocked = tab.pending.is_some() && tab.modal.command.is_none();
        let result = tab
            .modal
            .handle(event, &mut tab.buffer, tab.pending.is_some());
        match result {
            Ok(editor::Action::Save) => match self.begin_save() {
                Ok(request) => return Some(request),
                Err(_) => {}
            },
            Ok(editor::Action::Close) => {
                self.close_action();
            }
            Ok(editor::Action::Notice(_)) if blocked => {
                self.message.clear();
                tab.save_notice = tab.blocked_save_notice();
            }
            Ok(editor::Action::Notice(message)) => self.message = message,
            Err(error) => self.message = edit_message(error).into(),
            Ok(editor::Action::None) => {
                if revision != tab.buffer.revision() || composing != tab.buffer.composing() {
                    self.message.clear();
                    if tab.pending.is_none() && !tab.conflict {
                        tab.save_notice = None;
                    }
                }
            }
        }
        None
    }
    fn close_action(&mut self) {
        self.message.clear();
        if self.close_selected().is_ok() {
            return;
        }
        if let Some(tab) = self.tabs.get_mut(self.selected) {
            if tab.buffer.composing() {
                self.message = edit_message(BufferError::Composing).into();
            } else if tab.pending.is_some() || tab.external_unknown {
                tab.save_notice = tab.blocked_save_notice();
            } else if tab.buffer.dirty() {
                self.message = "Save your changes before closing.".into();
            }
        }
    }
    fn notice(&self) -> &str {
        if !self.message.is_empty() {
            return &self.message;
        }
        self.tabs
            .get(self.selected)
            .and_then(|tab| tab.save_notice)
            .unwrap_or_default()
    }
    pub fn input_is_modal(&self) -> bool {
        self.discard.is_some()
            || self.path_form.is_some()
            || !self.browser.focused
                && self.tabs.get(self.selected).is_some_and(|tab| {
                    tab.search.is_some()
                        || tab.modal.command.is_some()
                        || tab.language.is_modal()
                        || tab.buffer.composing()
                })
    }
    /// Parent calls only for its focused Editor workspace; no global mode flag.
    pub fn cursor_style(&self) -> Option<crossterm::cursor::SetCursorStyle> {
        if self.browser.focused || self.discard.is_some() || self.path_form.is_some() {
            return None;
        }
        let tab = self.tabs.get(self.selected)?;
        if tab.search.is_some() {
            return Some(crossterm::cursor::SetCursorStyle::SteadyBar);
        }
        if tab.language.is_modal() {
            return None;
        }
        Some(tab.modal.cursor_style())
    }
}
impl FileTab {
    fn file_unavailable(&mut self) {
        self.pending = None;
        self.inspect = false;
        self.inspection = None;
        self.conflict = true;
        self.save_notice = Some(UNAVAILABLE_FILE);
    }

    fn blocked_save_notice(&self) -> Option<&'static str> {
        if self.conflict {
            self.save_notice.or(Some(CHANGED_FILE))
        } else if self.external_unknown
            || self
                .pending
                .as_ref()
                .is_some_and(|save| save.state != SaveState::InFlight)
        {
            Some(CHECK_FILE)
        } else {
            None
        }
    }

    // Capture one read of the same file; never repeat the write or process launch here.
    fn inspect(&mut self, read: u64) -> Option<FileRequest> {
        let target = self.buffer.target.clone();
        let request = if self.external_unknown {
            FileRequest::ExternalInspect {
                file: self.id,
                read,
                target,
            }
        } else {
            let save = self
                .pending
                .as_ref()
                .filter(|save| save.state != SaveState::InFlight)?;
            FileRequest::Reconcile {
                file: self.id,
                read,
                id: save.id,
                target,
            }
        };
        self.inspect = false;
        self.inspection = Some(read);
        Some(request)
    }
}
pub(super) fn edit_field(text: &mut String, event: &Event, limit: usize) {
    match event {
        Event::Key(key) if key.code == KeyCode::Backspace => {
            if let Some((byte, _)) = text.grapheme_indices(true).next_back() {
                text.truncate(byte);
            }
        }
        Event::Key(key)
            if !key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            if let KeyCode::Char(c) = key.code {
                if !c.is_control() && text.len() + c.len_utf8() <= limit {
                    text.push(c);
                }
            }
        }
        Event::Paste(value)
            if text.len() + value.len() <= limit && !value.chars().any(char::is_control) =>
        {
            text.push_str(value)
        }
        _ => {}
    }
}
pub(super) async fn execute<C: EditorConnection + ProjectFilesConnection>(
    client: &C,
    request: FileRequest,
) -> FileReply {
    match request {
        FileRequest::List { id, request } => {
            let result = client.list_directory(request.clone()).await;
            FileReply::List {
                id,
                request,
                result,
            }
        }
        FileRequest::Open { id, target } => {
            let result = client.open_file(target.clone()).await;
            FileReply::Open { id, target, result }
        }
        FileRequest::Save { file, id, ticket } => FileReply::Save {
            file,
            id,
            result: client.save_file(ticket.request).await,
        },
        FileRequest::Reconcile {
            file,
            read,
            id,
            target,
        } => FileReply::Reconcile {
            file,
            read,
            id,
            result: client.open_file(target).await,
        },
        FileRequest::ExternalInspect { file, read, target } => FileReply::ExternalInspect {
            file,
            read,
            result: client.open_file(target).await,
        },
    }
}
fn files_body(area: Rect) -> Rect {
    Rect::new(area.x, area.y, area.width, area.height.saturating_sub(2))
}
fn source_area(editor: Rect, notice: &str) -> Rect {
    let chrome = 2 + message_height(editor, notice);
    Rect::new(
        editor.x,
        editor.y.saturating_add(chrome),
        editor.width,
        editor.height.saturating_sub(chrome),
    )
}
fn message_height(area: Rect, message: &str) -> u16 {
    let width = usize::from(area.width.saturating_sub(1));
    if message.is_empty() || width == 0 || area.height < 3 {
        0
    } else {
        ((unicode_width::UnicodeWidthStr::width(message) / width + 1) as u16)
            .clamp(1, 3)
            .min(area.height.saturating_sub(2))
    }
}
fn tab_label(path: &str, width: usize) -> String {
    crate::tui::widgets::fit_text(&crate::render::display_text(path), width)
}
fn parent_suffix<'a>(path: &'a str, name: &str, tabs: &[FileTab]) -> Option<(&'a str, &'a str)> {
    let (parent, _) = path.rsplit_once('/').unwrap_or(("", path));
    let mut common: Option<usize> = None;
    for tab in tabs {
        let other = tab.buffer.target.path.as_str();
        let (other_parent, other_name) = other.rsplit_once('/').unwrap_or(("", other));
        if other != path && other_name == name {
            let shared = parent
                .graphemes(true)
                .rev()
                .zip(other_parent.graphemes(true).rev())
                .take_while(|(a, b)| a == b)
                .map(|(a, _)| a.len())
                .sum::<usize>();
            common = Some(common.unwrap_or(0).max(shared));
        }
    }
    let distinct_end = parent.len() - common?;
    let Some((distinct, _)) = parent
        .grapheme_indices(true)
        .rev()
        .find(|(offset, _)| *offset < distinct_end)
    else {
        // A complete parent that is also a suffix of another path.
        let parent = if parent.is_empty() {
            "/"
        } else {
            &path[..path.len() - name.len()]
        };
        return Some((parent, "/"));
    };
    let start = parent[..distinct].rfind('/').map_or(0, |slash| slash + 1);
    Some((&parent[start..], &parent[distinct..]))
}
pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    files: &Files,
    no_color: bool,
    focused: bool,
) {
    if area.is_empty() {
        return;
    }
    frame.render_widget(
        Paragraph::new("").style(theme::style(no_color, theme::TEXT, theme::PANEL)),
        area,
    );
    let body = files_body(area);
    let editor = editor_area(body, &files.browser);
    let tree = if editor.x > body.x {
        Rect::new(
            body.x,
            body.y,
            editor.x.saturating_sub(body.x + 1),
            body.height,
        )
    } else if files.browser.focused {
        body
    } else {
        Rect::new(body.x, body.y, 0, body.height)
    };
    let modal = files.discard.is_some() || files.path_form.is_some();
    if !modal {
        draw_browser(
            frame,
            tree,
            &files.browser,
            if editor.is_empty() {
                files.notice()
            } else {
                ""
            },
            no_color,
            focused,
        );
        if !tree.is_empty() && !editor.is_empty() {
            let border = super::pane_border_style(no_color, focused);
            let divider = editor.x.saturating_sub(1);
            frame.render_widget(
                Paragraph::new("│\n".repeat(usize::from(body.height))).style(border),
                Rect::new(divider, body.y, 1, body.height),
            );
        }
    }
    let editor = if modal { body } else { editor };
    let mut search_no_match = false;
    if !editor.is_empty() {
        let start = if editor.width >= 40 {
            files.selected.saturating_sub(1)
        } else {
            files.selected
        };
        let tab_width = if editor.width >= 40 && files.tabs.len() > 1 {
            editor.width / 2
        } else {
            editor.width
        };
        let mut remaining = usize::from(editor.width);
        let mut labels = Vec::new();
        for tab in files.tabs.iter().skip(start) {
            if remaining == 0 || (!labels.is_empty() && remaining < 3) {
                break;
            }
            let path = &tab.buffer.target.path;
            let name = path.rsplit('/').next().unwrap_or("");
            let marker = if tab.conflict {
                " !"
            } else if tab.pending.is_some() {
                " ?"
            } else if tab.buffer.dirty() {
                " •"
            } else {
                ""
            };
            let chrome = 2 + unicode_width::UnicodeWidthStr::width(marker);
            let width = remaining.min(usize::from(tab_width)).saturating_sub(chrome);
            let parents = if width >= 6 {
                parent_suffix(path, name, &files.tabs)
            } else {
                None
            };
            let label = if let Some((parent, distinct)) = parents {
                let name_width = unicode_width::UnicodeWidthStr::width(name).min((width - 3) / 2);
                let name = tab_label(name, name_width);
                let parent_width = width - 3 - name_width;
                let parent = if unicode_width::UnicodeWidthStr::width(parent) <= parent_width {
                    tab_label(parent, parent_width)
                } else {
                    // Drop the common prefix before clipping shared trailing
                    // context, so the differing grapheme remains visible.
                    tab_label(distinct, parent_width)
                };
                format!("{name} · {parent}")
            } else {
                tab_label(name, width)
            };
            let cells = unicode_width::UnicodeWidthStr::width(label.as_str()) + chrome;
            remaining = remaining.saturating_sub(cells);
            labels.push((label, marker));
        }
        let mut seen = HashSet::new();
        let duplicates: HashSet<_> = labels
            .iter()
            .map(|(label, _)| label.as_str())
            .filter(|&label| !label.is_empty() && !seen.insert(label))
            .collect();
        let spans: Vec<_> = labels
            .iter()
            .enumerate()
            .map(|(slot, (label, marker))| {
                let index = start + slot;
                let mut label = label.as_str();
                let disambiguated;
                if duplicates.contains(label) {
                    // Distinct parent suffixes can still clip to the same label.
                    // Only spend cells on a tab number for a visible collision.
                    let width = unicode_width::UnicodeWidthStr::width(label);
                    let number = (slot + 1).to_string();
                    let base = tab_label(label, width.saturating_sub(number.len() + 2));
                    disambiguated = if !base.is_empty() {
                        format!("{base} #{number}")
                    } else if number.len() < width {
                        format!("#{number}")
                    } else {
                        tab_label(&number, width)
                    };
                    label = &disambiguated;
                }
                Span::styled(
                    format!(" {label}{marker} "),
                    if index == files.selected {
                        theme::selected(no_color)
                    } else {
                        theme::style(no_color, theme::MUTED, theme::PANEL)
                    },
                )
            })
            .collect();
        frame.render_widget(
            Paragraph::new(Line::from(spans)),
            Rect::new(editor.x, editor.y, editor.width, 1),
        );
        if editor.height > 1 {
            frame.render_widget(
                Paragraph::new("─".repeat(usize::from(editor.width))).style(theme::style(
                    no_color,
                    theme::LINE,
                    theme::PANEL,
                )),
                Rect::new(editor.x, editor.y + 1, editor.width, 1),
            );
        }
        let notice = files.notice();
        let notice_height = message_height(editor, notice);
        if notice_height > 0 {
            let tone = theme::action_notice_color(notice, theme::ORANGE);
            frame.render_widget(
                Paragraph::new(crate::render::display_text(notice))
                    .wrap(ratatui::widgets::Wrap { trim: true })
                    .style(theme::style(no_color, tone, theme::PANEL)),
                Rect::new(editor.x + 1, editor.y + 2, editor.width - 1, notice_height),
            );
        }
        let source = source_area(editor, notice);
        if files.discard.is_some() {
            frame.render_widget(
                Paragraph::new(
                    "Discard your edits and reopen the file?\n\nEnter Discard · Esc Cancel",
                ),
                source,
            );
        } else if let Some(path) = &files.path_form {
            let (value, column) =
                crate::tui::widgets::field_view(path, path.len(), usize::from(source.width));
            frame.render_widget(
                Paragraph::new(vec![
                    Line::raw("Go to file…"),
                    Line::raw(""),
                    Line::raw(value),
                    Line::raw("Enter Open · Esc Cancel"),
                ]),
                source,
            );
            if focused && source.width > 0 && source.height > 2 {
                frame.set_cursor_position((source.x + column as u16, source.y + 2));
            }
        } else if let Some(tab) = files.tabs.get(files.selected) {
            if let Some(form) = &tab.search {
                let height = editor::search_height(source.height);
                search_no_match = height == 1 && form.no_match();
                let bar = Rect::new(source.x, source.y, source.width, height);
                editor::draw_search(
                    frame,
                    bar,
                    form,
                    no_color,
                    focused && !files.browser.focused,
                );
                editor::draw(
                    frame,
                    Rect::new(source.x, bar.bottom(), source.width, source.height - height),
                    &tab.buffer,
                    &tab.language,
                    &tab.modal,
                    no_color,
                    false,
                );
            } else {
                editor::draw(
                    frame,
                    source,
                    &tab.buffer,
                    &tab.language,
                    &tab.modal,
                    no_color,
                    focused
                        && !files.browser.focused
                        && tab.modal.command.is_none()
                        && !tab.language.is_modal(),
                );
                editor::draw_language(frame, source, &tab.language, &tab.buffer, no_color);
            }
        } else {
            let empty = Rect::new(
                source.x.saturating_add(2),
                source.y.saturating_add(2),
                source.width.saturating_sub(4),
                source.height.saturating_sub(4),
            );
            frame.render_widget(Paragraph::new("No file open"), empty);
        }
    }
    if area.height > 1 {
        frame.render_widget(
            Paragraph::new("─".repeat(usize::from(area.width))).style(theme::style(
                no_color,
                theme::LINE,
                theme::PANEL,
            )),
            Rect::new(area.x, area.y + area.height - 2, area.width, 1),
        );
    }
    let status_area = Rect::new(area.x, area.y + area.height - 1, area.width, 1);
    if let Some(tab) = files.tabs.get(files.selected) {
        let (line, column) = tab.buffer.position(tab.modal.caret(&tab.buffer));
        let state = if tab.buffer.dirty()
            || tab.pending.is_some()
            || tab.external_unknown
            || tab.conflict
        {
            "Modified"
        } else {
            "Saved"
        };
        let label = if files.browser.focused {
            "FILES"
        } else {
            tab.modal.label()
        };
        let mode_style = if no_color {
            theme::selected(true)
        } else {
            theme::style(false, theme::GROUND, theme::ACCENT).add_modifier(Modifier::BOLD)
        };
        let hint = if files.browser.focused {
            "Ctrl+E editor"
        } else {
            "F9 language"
        };
        let mode = format!(" {label} ");
        let position = format!("{}:{}", line + 1, column + 1);
        let path = crate::render::display_text(&tab.buffer.target.path);
        let language = editor::language_id(&tab.buffer.target.path);
        let fields = [
            (state, 0),
            (hint, 2),
            (position.as_str(), 0),
            (path.as_str(), 1),
            (language, 3),
            ("UTF-8", 4),
        ];
        let mut spans = Vec::new();
        let mut width = status_area.width.saturating_sub(mode.len() as u16 + 1);
        if search_no_match {
            let notice = "No matches";
            spans.push(Span::styled(
                notice,
                theme::style(no_color, theme::ORANGE, theme::PANEL),
            ));
            spans.push(Span::raw(" · "));
            width = width.saturating_sub(notice.len() as u16 + 3);
        }
        let footer = crate::tui::widgets::hint_footer(&fields, width, no_color);
        spans.extend([Span::styled(mode, mode_style), Span::raw(" ")]);
        spans.extend(footer.spans);
        if let Some(command) = &tab.modal.command {
            let command = crate::render::display_text(command);
            let cells = unicode_width::UnicodeWidthStr::width(command.as_str());
            let left = cells.saturating_sub(usize::from(status_area.width.saturating_sub(2)));
            let mut offset = 0;
            let shown: String = command
                .graphemes(true)
                .filter(|g| {
                    let start = offset;
                    offset += unicode_width::UnicodeWidthStr::width(*g);
                    start >= left
                })
                .collect();
            let column = (unicode_width::UnicodeWidthStr::width(shown.as_str()) + 1)
                .min(usize::from(status_area.width.saturating_sub(1)));
            spans = vec![Span::raw(format!(":{shown}"))];
            if focused && !files.browser.focused {
                frame.set_cursor_position((status_area.x + column as u16, status_area.y));
            }
        }
        frame.render_widget(Paragraph::new(Line::from(spans)), status_area);
    } else {
        frame.render_widget(
            Paragraph::new("Ctrl+E Files / editor · F7 path").style(theme::style(
                no_color,
                theme::MUTED,
                theme::PANEL,
            )),
            status_area,
        );
    }
}
