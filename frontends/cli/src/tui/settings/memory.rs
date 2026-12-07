//! Memory settings in the terminal: the mode, the memory agent's model, the
//! memory budget, and the memory file or the saved memories. Every write is an
//! original memory operation. One whose reply was lost is checked by reading its
//! status and is never sent again.
use super::{
    refused,
    request::{Action as PanelAction, Reply, Request},
    same_source, ResourceBlockers,
};
use crate::{
    connection::Session,
    tui::{editor::Editor, events::RequestOwner, palette::ModelPin},
};
use crossterm::event::{Event, KeyCode, KeyModifiers};
use kanto_client::{
    connection::ClientError,
    context_memory::original::{reference, MemoryOperationsConnection},
};
use kanto_contracts::{
    memory::{operations::*, MemoryKind, MemoryLayers, MemoryLifecycle, StoredMemory},
    memory::{MemoryPage, MemorySettingsSnapshot},
    providers::pools::ModelSelection,
};
use kanto_frontend_shared::memory::{agent_model_name, pin_toggle, RecordFields, KINDS, MODES};
use std::cell::Cell;

mod input;
mod mount;
mod render;
#[cfg(test)]
mod tests;
pub(super) use render::draw;
#[cfg(test)]
pub(super) use tests::dump_scene;

const MAX_FIELD_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(in crate::tui) struct Owner {
    pub(super) visible: bool,
    origin: Option<RequestOwner>,
    pending: Option<Pending>,
    /// A write whose reply was lost. Its status is read; it is never sent again.
    lost: Option<SubmitMemoryOperation>,
    saved: Option<MemorySettingsSnapshot>,
    mode: MemoryLayers,
    agent_model: Option<ModelSelection>,
    /// The wrap width of the editor as painted in the current pane.
    editor_columns: Cell<u16>,
    records: Vec<StoredMemory>,
    records_loaded: bool,
    next_after: Option<String>,
    /// What the shown memories were searched for; more memories continue that search.
    shown_query: String,
    query: Editor,
    edit: Option<RecordEdit>,
    confirm_delete: Option<SubmitMemoryOperation>,
    screen: Screen,
    selected: usize,
    status: String,
    read_error: &'static str,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Screen {
    #[default]
    Rows,
    Record,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Row {
    Mode,
    AgentModel,
    Search,
    Memory(usize),
    Draft,
    More,
}
/// What the saved mode shows below the settings.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shows {
    Nothing,
    Memories,
}
impl Shows {
    fn of(mode: MemoryLayers) -> Self {
        match mode {
            mode if mode.agent => Self::Memories,
            _ => Self::Nothing,
        }
    }
}

/// One memory being edited. The fields are typed text; `base` is the saved version.
struct RecordEdit {
    base: StoredMemory,
    title: Editor,
    folder: Editor,
    kind: MemoryKind,
    when: Editor,
    content: Editor,
    selected: usize,
}
impl RecordEdit {
    const FIELDS: usize = 5;
    fn new(base: StoredMemory) -> Self {
        let mut edit = Self {
            base,
            title: Editor::default(),
            folder: Editor::default(),
            kind: MemoryKind::Fact,
            when: Editor::default(),
            content: Editor::default(),
            selected: 0,
        };
        edit.discard();
        edit
    }
    fn discard(&mut self) {
        self.title.set(&self.base.title);
        self.folder.set(&self.base.folder);
        self.kind = self.base.kind;
        self.when.set(self.base.when.as_deref().unwrap_or_default());
        self.content.set(&self.base.content);
    }
    fn fields(&self) -> RecordFields<'_> {
        RecordFields {
            title: self.title.text(),
            folder: self.folder.text(),
            kind: self.kind,
            when: self.when.text(),
            content: self.content.text(),
        }
    }
    fn dirty(&self) -> bool {
        self.fields().changed(&self.base)
    }
    /// The text editor of the selected field; the kind is chosen, not typed.
    fn editor(&mut self) -> Option<&mut Editor> {
        match self.selected {
            0 => Some(&mut self.title),
            1 => Some(&mut self.folder),
            3 => Some(&mut self.when),
            4 => Some(&mut self.content),
            _ => None,
        }
    }
}

/// The one reply this panel is waiting for. A read expires on navigation; a write keeps its owner.
type Pending = Request<Operation>;
type Action = PanelAction<Operation>;
impl Request<Operation> {
    fn read(&self) -> bool {
        !matches!(self.operation, Operation::Submit(_))
    }
}
#[derive(Clone)]
pub(in crate::tui) enum Operation {
    /// The settings, then what the saved mode shows: the file or the first memories.
    Load {
        query: String,
    },
    /// The file or a page of memories again, for the mode that is saved.
    Refresh(Read),
    Submit(SubmitMemoryOperation),
    /// Reads how a write that was not confirmed ended.
    Check(SubmitMemoryOperation),
}
#[derive(Clone)]
pub(in crate::tui) struct Read {
    mode: MemoryLayers,
    query: String,
    after: Option<String>,
}
pub(in crate::tui) type Job = Request<Operation>;
pub(in crate::tui) type Outcome = Reply<Data>;
pub(in crate::tui) enum Data {
    Loaded {
        snapshot: MemorySettingsSnapshot,
        content: Content,
    },
    Refreshed(Content),
    Status(MemoryOperationStatus),
}
/// What the saved mode shows. A failed read of it never hides the settings.
pub(in crate::tui) enum Content {
    Nothing,
    Memories {
        query: String,
        append: bool,
        page: Result<MemoryPage, ClientError>,
    },
}

async fn read_content(session: &Session, chat: i64, read: &Read) -> Content {
    let connection = session.connection();
    match Shows::of(read.mode) {
        Shows::Memories if chat > 0 => Content::Memories {
            query: read.query.clone(),
            append: read.after.is_some(),
            page: connection
                .inspect_context_memories(chat, read.query.clone(), read.after.clone())
                .await,
        },
        _ => Content::Nothing,
    }
}
fn read_failure(mode: MemoryLayers, append: bool) -> &'static str {
    match Shows::of(mode) {
        Shows::Nothing => "Couldn't read memory settings. F5 retries.",
        Shows::Memories if append => "Couldn't read more memories. F6 retries.",
        Shows::Memories => "Couldn't read memories. F5 refreshes; Enter retries the search.",
    }
}

impl Job {
    async fn run(&self) -> Result<Data, ClientError> {
        let session = &self.owner.session;
        let chat = self.owner.source_chat;
        let connection = session.connection();
        match &self.operation {
            Operation::Load { query } => match connection.context_memory_settings().await {
                Ok(snapshot) => {
                    let read = Read {
                        mode: snapshot.settings.layers,
                        query: query.clone(),
                        after: None,
                    };
                    let content = read_content(session, chat, &read).await;
                    Ok(Data::Loaded { snapshot, content })
                }
                Err(error) => Err(error),
            },
            Operation::Refresh(read) => {
                Ok(Data::Refreshed(read_content(session, chat, read).await))
            }
            Operation::Submit(sent) => connection
                .submit_memory_operation(sent.clone())
                .await
                .map(Data::Status),
            Operation::Check(sent) => connection
                .memory_operation_status(sent.reference.clone())
                .await
                .map(Data::Status),
        }
    }
    async fn execute(self) -> Outcome {
        let mut result = self.run().await;
        let retry = match &result {
            Err(error) => !refused(error) || matches!(error, ClientError::Rejected(404)),
            Ok(Data::Refreshed(content) | Data::Loaded { content, .. }) => match content {
                Content::Memories {
                    page: Err(error), ..
                } => !refused(error),
                _ => false,
            },
            Ok(Data::Status(status)) => matches!(status.outcome, MemoryOperationOutcome::Unknown),
            _ => false,
        };
        if retry && self.read() {
            tokio::time::sleep(std::time::Duration::from_millis(150)).await;
            if let Ok(Data::Loaded { snapshot, content }) = &mut result {
                *content = read_content(
                    &self.owner.session,
                    self.owner.source_chat,
                    &Read {
                        mode: snapshot.settings.layers,
                        query: match &self.operation {
                            Operation::Load { query } => query.clone(),
                            _ => unreachable!(),
                        },
                        after: None,
                    },
                )
                .await;
            } else {
                result = self.run().await;
            }
        }
        Outcome {
            owner: self.owner,
            result,
        }
    }
}

/// A save of the open draft is written against the draft's own base version and keeps
/// the record's pinned flag. A pin is written against the listed version and flips the flag.
fn saves_draft(sent: &SubmitMemoryOperation, edit: Option<&RecordEdit>) -> bool {
    match (&sent.intent, edit) {
        (MemoryOperationIntent::Correct(request), Some(edit)) => {
            request.id == edit.base.id
                && request.expected_version == edit.base.version
                && request.pinned == edit.base.pinned
        }
        _ => false,
    }
}
const REVIEW_CHANGE: &str = "Couldn't confirm the save.";
const MEMORY_CHANGED: &str = "This memory changed. Your edit was kept.";

fn failed_write(intent: &MemoryOperationIntent) -> &'static str {
    match intent {
        MemoryOperationIntent::Delete(_) => "Couldn't delete the memory.",
        MemoryOperationIntent::Correct(_) => "Couldn't save the memory.",
        _ => "Couldn't save.",
    }
}

impl Operation {
    fn failure(&self) -> &'static str {
        match self {
            Self::Submit(sent) => failed_write(&sent.intent),
            _ => "",
        }
    }
}

impl Owner {
    /// Keep the current panel when reopening it on the same chat and connection.
    pub(in crate::tui) fn open(&mut self, owner: RequestOwner) -> Result<Job, ClientError> {
        if self
            .origin
            .as_ref()
            .is_some_and(|origin| !same_source(origin, &owner))
        {
            *self = Self::default();
        }
        self.visible = true;
        let query = self.query.text().to_owned();
        let operation = self
            .lost
            .clone()
            .map_or(Operation::Load { query }, Operation::Check);
        self.begin(owner, operation)
    }
    pub(in crate::tui) fn blockers(&self) -> ResourceBlockers {
        ResourceBlockers {
            dirty: self.settings_dirty() || self.content_unsaved(),
            live: false,
            // A read only fills the panel, so an expired one must not block navigation or close.
            pending_effect: self.lost.is_some()
                || self.pending.as_ref().is_some_and(|pending| !pending.read()),
        }
    }
    fn begin(&mut self, owner: RequestOwner, operation: Operation) -> Result<Job, ClientError> {
        if self.pending.is_some()
            || self
                .origin
                .as_ref()
                .is_some_and(|origin| !same_source(origin, &owner))
        {
            return Err(ClientError::StaleContext);
        }
        self.origin.get_or_insert_with(|| owner.clone());
        self.pending = Some(Pending {
            owner: owner.clone(),
            operation: operation.clone(),
        });
        if !self.pending.as_ref().unwrap().read() {
            self.status.clear();
        }
        Ok(Job { owner, operation })
    }
    /// A read is valid only for the navigation that issued it. Once that navigation is gone, its
    /// reply is refused by the registry, so clear the read here or the panel stays busy.
    pub(in crate::tui) fn invalidate_read(&mut self, session: &Session, selection: u64) {
        let expired = self
            .pending
            .as_ref()
            .is_some_and(|pending| pending.read() && pending.expired(session, selection));
        if expired {
            self.pending = None;
        }
    }

    pub(super) fn search_on_slash(&self) -> bool {
        matches!(self.screen, Screen::Rows)
            && self.confirm_delete.is_none()
            && !matches!(self.row(), Some(Row::Search))
    }

    pub(super) fn find(&mut self, query: &str) {
        if query.is_empty() || !matches!(self.screen, Screen::Rows) || self.confirm_delete.is_some()
        {
            return;
        }
        if let Some(row) = self.rows().iter().position(|row| {
            let label = match row {
                Row::Mode => "Memory",
                Row::AgentModel => "Agent model",
                Row::Search => "Search memories",
                Row::Memory(index) => &self.records[*index].title,
                Row::More => "More memories",
                Row::Draft => "Unsaved memory",
            };
            label.to_lowercase().contains(query)
        }) {
            self.selected = row;
            self.status.clear();
        }
    }

    pub(super) fn shows_saved(&self) -> bool {
        self.saved.is_some()
            && self.confirm_delete.is_none()
            && self.lost.is_none()
            && self.status.is_empty()
            && self.read_error.is_empty()
            && !self.blockers().pending_effect
    }

    pub(super) fn chrome(&self) -> (usize, usize) {
        let count = match self.screen {
            Screen::Record => 5,
            _ => self.rows().len(),
        };
        let changed = self.saved.as_ref().map_or(0, |saved| {
            usize::from(self.mode != saved.settings.layers)
                + usize::from(self.agent_model != saved.settings.agent_model)
        });
        (count, changed + usize::from(self.record_unsaved()))
    }
    fn saved_mode(&self) -> MemoryLayers {
        self.saved
            .as_ref()
            .map_or(MemoryLayers::OFF, |saved| saved.settings.layers)
    }
    fn chat_id(&self) -> i64 {
        self.origin.as_ref().map_or(0, |origin| origin.source_chat)
    }
    fn settings_dirty(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| {
            let settings = &saved.settings;
            self.mode != settings.layers || self.agent_model != settings.agent_model
        })
    }
    fn record_unsaved(&self) -> bool {
        self.edit.as_ref().is_some_and(RecordEdit::dirty)
    }
    fn content_unsaved(&self) -> bool {
        self.record_unsaved()
    }
    fn reset_settings(&mut self) {
        if let Some(saved) = &self.saved {
            self.mode = saved.settings.layers;
            self.agent_model = saved.settings.agent_model.clone();
        }
    }
    /// The rows in the order of the app's page. Unsaved text always stays reachable.
    fn rows(&self) -> Vec<Row> {
        if self.saved.is_none() {
            return Vec::new();
        }
        let mut rows = vec![Row::Mode];
        if self.mode.agent {
            rows.push(Row::AgentModel);
        }
        let shows = Shows::of(self.saved_mode());
        if (shows == Shows::Memories || self.record_unsaved()) && self.chat_id() > 0 {
            rows.push(Row::Search);
            rows.extend((0..self.records.len()).map(Row::Memory));
            if self.next_after.is_some() {
                rows.push(Row::More);
            }
        }
        if self.edit.as_ref().is_some_and(|edit| {
            edit.dirty() && !self.records.iter().any(|record| record.id == edit.base.id)
        }) {
            rows.push(Row::Draft);
        }
        rows
    }
    fn row(&self) -> Option<Row> {
        self.rows().get(self.selected).copied()
    }
    fn clamp(&mut self) {
        self.selected = self.selected.min(self.rows().len().saturating_sub(1));
    }
    /// The settings as they would be saved, or why they cannot be.
    fn settings_request(&self) -> Result<MemorySettingsSnapshot, String> {
        let saved = self
            .saved
            .as_ref()
            .ok_or("Memory settings are not loaded.")?;
        let mut settings = saved.settings.clone();
        settings.layers = self.mode;
        settings.agent_model = self.agent_model.clone();
        if Shows::of(saved.settings.layers) != Shows::of(self.mode) {
            if self.record_unsaved() {
                return Err(
                    "Save or discard the memory you are editing before changing the mode.".into(),
                );
            }
        }
        Ok(MemorySettingsSnapshot {
            revision: saved.revision,
            settings,
        })
    }
    /// The memory agent's model in words, with the draft applied.
    fn agent_model_label(&self) -> String {
        let mut settings = self
            .saved
            .as_ref()
            .map(|saved| saved.settings.clone())
            .unwrap_or_default();
        settings.agent_model = self.agent_model.clone();
        agent_model_name(&settings, None)
    }
    /// The models Left and Right step through: the chat's own, the chat's chosen model, and a
    /// saved or drafted choice that is neither.
    fn agent_choices(&self, pin: Option<&ModelPin>) -> Vec<Option<ModelSelection>> {
        let mut choices = vec![None];
        let saved = self
            .saved
            .as_ref()
            .and_then(|saved| saved.settings.agent_model.clone());
        let chat = pin.map(|pin| ModelSelection::Direct {
            provider_id: pin.provider_id.clone(),
            account_id: pin.account_id.clone(),
            model_id: pin.model_id.clone(),
            protocol: pin.protocol,
        });
        for choice in [saved, self.agent_model.clone(), chat]
            .into_iter()
            .flatten()
        {
            if !choices.contains(&Some(choice.clone())) {
                choices.push(Some(choice));
            }
        }
        choices
    }

    /// Applies the reply of the request this panel was waiting for. A follow-up is a read
    /// the caller should request next.
    fn accept(&mut self, outcome: Outcome) -> Option<Operation> {
        let Outcome { owner, result } = outcome;
        let pending = self.pending.take_if(|pending| pending.matches(&owner))?;
        let mut follow_up = None;
        match (pending.operation, result) {
            (Operation::Load { .. }, Ok(Data::Loaded { snapshot, content })) => {
                let (keep_mode, keep_model) = self.saved.as_ref().map_or((false, false), |saved| {
                    let settings = &saved.settings;
                    (
                        self.mode != settings.layers,
                        self.agent_model != settings.agent_model,
                    )
                });
                if !keep_mode {
                    self.mode = snapshot.settings.layers;
                }
                if !keep_model {
                    self.agent_model.clone_from(&snapshot.settings.agent_model);
                }
                if self.set_saved(snapshot) {
                    if let Content::Memories { query, .. } = &content {
                        if self.query.text() != query {
                            self.query.set(query);
                        }
                    }
                }
                self.show(content, true);
            }
            (Operation::Load { .. }, Err(_)) => {
                self.read_error = "Couldn't read memory settings. F5 retries.";
            }
            (Operation::Refresh(_), Ok(Data::Refreshed(content))) => self.show(content, false),
            (Operation::Refresh(read), Err(_)) => {
                self.read_error = read_failure(read.mode, read.after.is_some());
            }
            (Operation::Submit(sent), result) => follow_up = self.settle(sent, result, false),
            (Operation::Check(sent), result) => follow_up = self.settle(sent, result, true),
            _ => {}
        }
        self.clamp();
        follow_up
    }
    /// Takes new saved settings. Content the new mode no longer shows is dropped, unless it
    /// holds text that was not saved. Returns whether a different kind of content is shown now.
    fn set_saved(&mut self, snapshot: MemorySettingsSnapshot) -> bool {
        let before = Shows::of(self.saved_mode());
        self.saved = Some(snapshot);
        let changed = Shows::of(self.saved_mode()) != before;
        if changed {
            if !self.record_unsaved() {
                self.edit = None;
                self.records.clear();
                self.records_loaded = false;
                self.next_after = None;
                self.shown_query.clear();
                self.query.clear();
            }
            if self.screen != Screen::Rows && !self.content_unsaved() {
                self.screen = Screen::Rows;
            }
        }
        changed
    }
    fn show(&mut self, content: Content, _opening: bool) {
        self.read_error = "";
        match content {
            Content::Nothing => {}
            Content::Memories {
                query,
                append,
                page: Ok(page),
            } => {
                self.next_after = if page.more {
                    page.records.last().map(|memory| memory.id.clone())
                } else {
                    None
                };
                if append {
                    for memory in page.records {
                        if !self.records.iter().any(|shown| shown.id == memory.id) {
                            self.records.push(memory);
                        }
                    }
                } else {
                    self.records = page.records;
                    self.reload_open_record();
                }
                self.records_loaded = true;
                self.shown_query = query;
            }
            Content::Memories {
                append,
                page: Err(_),
                ..
            } => self.read_error = read_failure(MemoryLayers::LEARNER, append),
        }
    }
    /// An open record with no unsaved edits shows the freshly loaded copy. A record
    /// the refresh no longer returns is closed, so its old text is not shown.
    fn reload_open_record(&mut self) {
        let Some(edit) = self.edit.as_ref().filter(|edit| !edit.dirty()) else {
            return;
        };
        match self.records.iter().find(|memory| memory.id == edit.base.id) {
            Some(memory) => self.edit = Some(RecordEdit::new(memory.clone())),
            None => {
                self.edit = None;
                if self.screen == Screen::Record {
                    self.screen = Screen::Rows;
                }
            }
        }
    }
    /// The reply to a write, or to reading its status. Only a definite answer settles it.
    fn settle(
        &mut self,
        sent: SubmitMemoryOperation,
        result: Result<Data, ClientError>,
        checked: bool,
    ) -> Option<Operation> {
        let status = match result {
            Ok(Data::Status(status)) if status.matches(&sent) => status,
            Err(error) if !checked && refused(&error) => {
                self.status = if error == ClientError::Conflict {
                    MEMORY_CHANGED
                } else {
                    failed_write(&sent.intent)
                }
                .into();
                return None;
            }
            _ => return self.not_confirmed(sent, checked),
        };
        match status.outcome {
            MemoryOperationOutcome::ConfirmedSettings(saved) => {
                self.lost = None;
                self.status.clear();
                let mode = saved.settings.layers;
                // The draft is whatever was typed since; a change of mode shows other content.
                return (self.set_saved(saved) && Shows::of(mode) != Shows::Nothing).then(|| {
                    Operation::Refresh(Read {
                        mode,
                        query: String::new(),
                        after: None,
                    })
                });
            }
            MemoryOperationOutcome::ConfirmedMemory(memory) => {
                self.lost = None;
                let saves = saves_draft(&sent, self.edit.as_ref());
                self.apply_memory(memory, saves);
            }
            MemoryOperationOutcome::Refused(reason) => {
                self.lost = None;
                self.status = if checked {
                    ""
                } else if reason == MemoryOperationRefusal::VersionConflict {
                    MEMORY_CHANGED
                } else {
                    failed_write(&sent.intent)
                }
                .into();
            }
            MemoryOperationOutcome::NotObserved if checked => {
                // The edits are checked against the saved version when they are sent again, so a
                // late arrival of the first write cannot be applied twice.
                self.lost = None;
                self.status.clear();
            }
            MemoryOperationOutcome::Unknown | MemoryOperationOutcome::NotObserved => {
                return self.not_confirmed(sent, checked)
            }
        }
        None
    }
    fn not_confirmed(&mut self, sent: SubmitMemoryOperation, checked: bool) -> Option<Operation> {
        self.lost = Some(sent.clone());
        (!checked).then_some(Operation::Check(sent))
    }
    fn apply_memory(&mut self, memory: StoredMemory, saves_draft: bool) {
        if memory.lifecycle == MemoryLifecycle::Deleted {
            self.records.retain(|shown| shown.id != memory.id);
            if self
                .edit
                .as_ref()
                .is_some_and(|edit| edit.base.id == memory.id && !edit.dirty())
            {
                self.edit = None;
                self.screen = Screen::Rows;
            }
            self.status.clear();
        } else {
            if let Some(shown) = self
                .records
                .iter_mut()
                .find(|shown| shown.id == memory.id && shown.version <= memory.version)
            {
                *shown = memory.clone();
            }
            // A save moves the draft to the version it saved. Any other write, such as a
            // pin, leaves unsaved text on its old base so the next save is checked for conflicts.
            if let Some(edit) = self.edit.as_mut().filter(|edit| edit.base.id == memory.id) {
                if saves_draft || !edit.dirty() {
                    edit.base = memory;
                }
            }
            self.status.clear();
        }
    }

    fn operation_id(&mut self) -> Option<String> {
        match kanto_platform::request_identity::opaque_request_id() {
            Ok(id) => Some(format!("memory:{id}")),
            Err(_) => {
                self.status = "Couldn't save.".into();
                None
            }
        }
    }
    fn write_allowed(&mut self) -> bool {
        if self.lost.is_some() {
            self.status = REVIEW_CHANGE.into();
        }
        self.lost.is_none()
    }
    /// The original operation for `intent`, ready to send or to ask the user about.
    fn submitted(&mut self, intent: MemoryOperationIntent) -> Option<SubmitMemoryOperation> {
        let runtime_id = self.origin.as_ref()?.session.context().runtime_id.clone();
        match reference(runtime_id, &intent) {
            Ok(reference) => Some(SubmitMemoryOperation { reference, intent }),
            Err(_) => {
                self.status = failed_write(&intent).into();
                None
            }
        }
    }
    fn send(&mut self, intent: MemoryOperationIntent) -> Option<Action> {
        let sent = self.submitted(intent)?;
        Some(Action::Request(Operation::Submit(sent)))
    }
    fn save_settings(&mut self) -> Option<Action> {
        if !self.settings_dirty() {
            self.status = "No changes to save.".into();
            return None;
        }
        let value = match self.settings_request() {
            Ok(value) => value,
            Err(problem) => {
                self.status = problem;
                return None;
            }
        };
        let operation_id = self.operation_id()?;
        self.send(MemoryOperationIntent::Settings(SaveMemorySettings {
            operation_id,
            value,
        }))
    }
    fn toggle_pin(&mut self, index: usize) -> Option<Action> {
        let id = self.operation_id()?;
        let request = pin_toggle(self.records.get(index)?, self.chat_id(), id);
        self.send(MemoryOperationIntent::Correct(request))
    }
    fn save_record(&mut self) -> Option<Action> {
        let edit = self.edit.as_ref()?;
        if !edit.dirty() {
            self.status = "No changes to save.".into();
            return None;
        }
        let id = self.operation_id()?;
        let edit = self.edit.as_ref()?;
        let request = match edit.fields().correction(&edit.base, self.chat_id(), id) {
            Ok(request) => request,
            Err(problem) => {
                self.status = problem.into();
                return None;
            }
        };
        self.send(MemoryOperationIntent::Correct(request))
    }
    fn ask_to_delete(&mut self, index: usize) {
        let Some(base) = self.records.get(index).cloned() else {
            return;
        };
        if self
            .edit
            .as_ref()
            .is_some_and(|edit| edit.base.id == base.id && edit.dirty())
        {
            self.status = "Save or discard this memory's edit before deleting it.".into();
            return;
        }
        let Some(mutation_id) = self.operation_id() else {
            return;
        };
        let intent = MemoryOperationIntent::Delete(DeleteMemory {
            chat_id: self.chat_id(),
            id: base.id,
            expected_version: base.version,
            mutation_id,
            confirmed: true,
        });
        if let Some(sent) = self.submitted(intent) {
            self.confirm_delete = Some(sent);
            self.status.clear();
        }
    }
}
