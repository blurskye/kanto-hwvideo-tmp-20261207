//! Context & memory: explicitly saved ordinary-chat budget, existing config CAS.
//! This editor grants no execution authority and never invents absent limits.
use super::{matches_request, refused, same_source, ResourceBlockers};
use crate::tui::{editor::Editor, events::RequestOwner};
use crossterm::event::{Event, KeyCode, KeyModifiers};
use kanto_client::{configuration::ConfigurationConnection, connection::ClientError};
use kanto_contracts::configuration::{Codemode, Configuration, OrdinaryChatBudget};

mod mount;
#[cfg(test)]
mod protocol_tests;
mod render;
#[cfg(test)]
mod tests;
pub(super) use render::draw;
#[cfg(test)]
pub(in crate::tui) use tests::dump_context_scene;

const SAVE_AGAIN: &str = "Couldn't save.";
const CHECK_SAVED: &str = "Couldn't confirm the save.";
const LOAD_FAILED: &str = "Couldn't load Context. Press F5 to reload.";

#[derive(Default)]
pub(in crate::tui) struct Owner {
    pub(super) visible: bool,
    form: Option<Form>,
}
struct Form {
    origin: RequestOwner,
    base: Option<Configuration>,
    fields: [Editor; 3],
    instructions: String,
    editing: Option<Editor>,
    edit_action: usize,
    enabled: bool,
    budget_conflict: Option<[bool; 3]>,
    codemode: Codemode,
    baseline: RawPolicy,
    selected: usize,
    load: Option<RequestOwner>,
    pending: Option<Pending>,
    reviewed: Option<Configuration>,
    close_guard: bool,
    reload_conflict: bool,
    retry_read: bool,
    read_retried: bool,
    status: String,
}
#[derive(Clone, Debug, PartialEq, Eq)]
struct RawPolicy {
    instructions: String,
    enabled: bool,
    values: [String; 3],
    codemode: Codemode,
}
const NO_LIMIT: &str = "No limit";

impl RawPolicy {
    fn saved(config: &Configuration) -> Self {
        let instructions = config.primary_agent_prompt_text().to_owned();
        let codemode = config.preferences.model_rules.all.codemode();
        match config.preferences.chat_budget {
            Some(value) => Self {
                instructions,
                enabled: true,
                codemode,
                values: [
                    value.model_attempts,
                    value.tool_calls,
                    value.elapsed_seconds,
                ]
                .map(|value| {
                    if value == u32::MAX {
                        NO_LIMIT.to_owned()
                    } else {
                        value.to_string()
                    }
                }),
            },
            None => Self {
                instructions,
                enabled: false,
                codemode,
                values: Default::default(),
            },
        }
    }
    fn policy(&self) -> Result<Option<OrdinaryChatBudget>, ClientError> {
        if !self.enabled {
            return Ok(None);
        }
        let number = |raw: &str| {
            if raw == NO_LIMIT {
                return Ok(u32::MAX);
            }
            if raw.is_empty() || !raw.bytes().all(|byte| byte.is_ascii_digit()) {
                return Err(ClientError::InvalidRequest);
            }
            raw.parse::<u32>().map_err(|_| ClientError::InvalidRequest)
        };
        let value = OrdinaryChatBudget {
            model_attempts: number(&self.values[0])?,
            tool_calls: number(&self.values[1])?,
            elapsed_seconds: number(&self.values[2])?,
        };
        if !value.valid() {
            return Err(ClientError::InvalidRequest);
        }
        Ok(Some(value))
    }
}
struct Pending {
    ticket: RequestOwner,
    request: Configuration,
    raw: RawPolicy,
    unknown: bool,
}
pub(in crate::tui) struct Job {
    pub(in crate::tui) ticket: RequestOwner,
    request: Option<Configuration>,
}
pub(in crate::tui) struct Outcome {
    pub(in crate::tui) ticket: RequestOwner,
    saving: bool,
    result: Result<Configuration, ClientError>,
}
impl Job {
    pub(in crate::tui) async fn execute(self) -> Outcome {
        let saving = self.request.is_some();
        let result = match self.request {
            Some(request) => {
                self.ticket
                    .session
                    .connection()
                    .save_configuration(request)
                    .await
            }
            None => self.ticket.session.connection().load_configuration().await,
        };
        Outcome {
            ticket: self.ticket,
            saving,
            result,
        }
    }
    fn offline(self) -> Outcome {
        Outcome {
            ticket: self.ticket,
            saving: self.request.is_some(),
            result: Err(ClientError::Offline),
        }
    }
}
impl Form {
    fn raw(&self) -> RawPolicy {
        RawPolicy {
            instructions: self.instructions.clone(),
            enabled: self.enabled,
            codemode: self.codemode,
            values: std::array::from_fn(|i| self.fields[i].text().to_owned()),
        }
    }
    fn dirty(&self) -> bool {
        self.budget_conflict.is_some()
            || self.raw() != self.baseline
            || self
                .editing
                .as_ref()
                .is_some_and(|edit| edit.text() != self.instructions)
    }
    fn source(&self, owner: &RequestOwner) -> bool {
        same_source(&self.origin, owner)
    }
    fn rebase(&mut self, raw: RawPolicy) {
        if self.instructions == self.baseline.instructions && self.instructions != raw.instructions
        {
            if let Some(editor) = &mut self.editing {
                if editor.text() == self.instructions {
                    editor.set(&raw.instructions);
                }
            }
            self.instructions = raw.instructions.clone();
        }
        if self.enabled && self.baseline.enabled && !raw.enabled {
            let edited = std::array::from_fn(|i| self.fields[i].text() != self.baseline.values[i]);
            if edited.contains(&true) {
                self.budget_conflict = Some(edited);
                self.enabled = false;
            }
        }
        if self.budget_conflict.is_none() && self.enabled == self.baseline.enabled {
            self.enabled = raw.enabled;
        }
        for (index, (field, value)) in self.fields.iter_mut().zip(&raw.values).enumerate() {
            // A disabled budget has no numbers to merge. Keep the prior limits
            // for an explicit re-enable, but pick up new limits if they return.
            let untouched = match self.budget_conflict {
                Some(edited) => raw.enabled && !edited[index],
                None => field.text() == self.baseline.values[index],
            };
            if untouched && field.text() != value {
                field.set(value);
            }
        }
        if self.codemode == self.baseline.codemode {
            self.codemode = raw.codemode;
        }
        self.baseline = raw;
        if !self.enabled {
            self.selected = 0;
        }
    }
    fn install(&mut self, raw: RawPolicy) {
        self.instructions = raw.instructions.clone();
        self.enabled = raw.enabled;
        self.budget_conflict = None;
        self.codemode = raw.codemode;
        for (field, text) in self.fields.iter_mut().zip(&raw.values) {
            field.set(text);
        }
        self.baseline = raw;
        if !self.enabled {
            self.selected = 0;
        }
    }
}
pub(super) enum Action {
    Save,
    Review,
    Closed,
    Quit,
    Rebase(RequestOwner),
}
impl Owner {
    pub(super) fn search_on_slash(&self) -> bool {
        self.form
            .as_ref()
            .is_some_and(|form| form.selected == 0 && form.editing.is_none() && !form.close_guard)
    }

    pub(super) fn find(&mut self, query: &str) {
        let Some(form) = &mut self.form else {
            return;
        };
        if query.is_empty() || form.editing.is_some() || form.close_guard {
            return;
        }
        if let Some(row) = [
            "Instructions for every agent",
            "Model attempts",
            "Tool calls",
            "Seconds",
        ]
        .iter()
        .position(|label| label.to_lowercase().contains(query))
        {
            if row == 0 || form.enabled {
                form.selected = row;
            }
        }
    }

    pub(super) fn chrome(&self) -> (usize, usize) {
        self.form.as_ref().map_or((6, 0), |form| {
            let raw = form.raw();
            let base = &form.baseline;
            let instructions_changed = form
                .editing
                .as_ref()
                .map_or(raw.instructions.as_str(), |editor| editor.text())
                != base.instructions;
            (
                6,
                usize::from(instructions_changed)
                    + usize::from(raw.enabled != base.enabled)
                    + usize::from(raw.codemode != base.codemode)
                    + raw
                        .values
                        .iter()
                        .zip(&base.values)
                        .filter(|(a, b)| a != b)
                        .count(),
            )
        })
    }
    pub(in crate::tui::settings) fn config(&self) -> Option<&Configuration> {
        self.form.as_ref()?.base.as_ref()
    }
    pub(in crate::tui::settings) fn observe_config(&mut self, config: Configuration) {
        let Some(form) = &mut self.form else {
            return;
        };
        if form.pending.is_some()
            || form.load.is_some()
            || form
                .base
                .as_ref()
                .is_some_and(|base| base.revision >= config.revision)
        {
            return;
        }
        let raw = RawPolicy::saved(&config);
        if form.dirty() || form.editing.is_some() {
            form.rebase(raw);
        } else {
            form.install(raw);
        }
        form.base = Some(config);
        form.reviewed = None;
        form.status.clear();
    }
    pub(in crate::tui) fn blockers(&self) -> ResourceBlockers {
        ResourceBlockers {
            dirty: self.form.as_ref().is_some_and(Form::dirty),
            live: false,
            pending_effect: self
                .form
                .as_ref()
                .is_some_and(|form| form.pending.is_some()),
        }
    }
    pub(in crate::tui) fn begin(&mut self, owner: RequestOwner) -> Result<Job, ClientError> {
        self.visible = true;
        if self.blockers().dirty || self.blockers().pending_effect {
            return Err(ClientError::Conflict);
        }
        let ticket = owner;
        self.form = Some(Form {
            origin: ticket.clone(),
            base: None,
            fields: Default::default(),
            instructions: String::new(),
            editing: None,
            edit_action: 0,
            enabled: false,
            budget_conflict: None,
            codemode: Codemode::default(),
            baseline: RawPolicy::saved(&Configuration::default()),
            selected: 0,
            load: Some(ticket.clone()),
            pending: None,
            reviewed: None,
            close_guard: false,
            reload_conflict: false,
            retry_read: false,
            read_retried: false,
            status: String::new(),
        });
        Ok(Job {
            ticket,
            request: None,
        })
    }
    pub(in crate::tui) fn invalidate_load(
        &mut self,
        session: &crate::connection::Session,
        selection: u64,
    ) {
        let Some(form) = &mut self.form else {
            return;
        };
        if form.load.as_ref().is_some_and(|load| {
            !load.is_current(load.tab, session, selection, load.request_generation)
        }) {
            form.load = None;
            form.retry_read = false;
        }
    }
    pub(in crate::tui) fn save(&mut self, owner: RequestOwner) -> Result<Job, ClientError> {
        let form = self.form.as_mut().ok_or(ClientError::InvalidRequest)?;
        if !form.source(&owner)
            || form.pending.is_some()
            || form.load.is_some()
            || form.reload_conflict
        {
            return Err(ClientError::StaleContext);
        }
        if form.budget_conflict.is_some() {
            return Err(ClientError::Conflict);
        }
        if !form.dirty() || form.base.is_none() {
            return Err(ClientError::InvalidRequest);
        }
        let raw = form.raw();
        let policy = raw.policy().map_err(|error| {
            form.status = "Use 1 or more.".into();
            error
        })?;
        let mut request = form.base.clone().ok_or(ClientError::InvalidRequest)?;
        if request.revision < 1 {
            return Err(ClientError::InvalidResponse);
        }
        request.set_primary_agent_prompt_text(raw.instructions.clone());
        request.preferences.chat_budget = policy;
        if raw.codemode != request.preferences.model_rules.all.codemode() {
            request.preferences.model_rules.all.codemode = Some(raw.codemode);
        }
        let ticket = owner;
        form.pending = Some(Pending {
            ticket: ticket.clone(),
            request: request.clone(),
            raw,
            unknown: false,
        });
        form.reviewed = None;
        form.status.clear();
        form.retry_read = false;
        Ok(Job {
            ticket,
            request: Some(request),
        })
    }
    pub(in crate::tui) fn review(&mut self, owner: RequestOwner) -> Result<Job, ClientError> {
        let form = self.form.as_mut().ok_or(ClientError::InvalidRequest)?;
        if !form.source(&owner)
            || form.load.is_some()
            || form
                .pending
                .as_ref()
                .is_some_and(|pending| !pending.unknown)
        {
            return Err(ClientError::StaleContext);
        }
        let ticket = owner;
        form.load = Some(ticket.clone());
        form.retry_read = false;
        form.read_retried = false;
        Ok(Job {
            ticket,
            request: None,
        })
    }
    pub(in crate::tui) fn accept(&mut self, outcome: Outcome) -> bool {
        let Some(form) = &mut self.form else {
            return false;
        };
        let expected = if outcome.saving {
            form.pending.as_ref().map(|pending| &pending.ticket)
        } else {
            form.load.as_ref()
        };
        if expected.is_none_or(|ticket| !matches_request(ticket, &outcome.ticket)) {
            return false;
        }
        if outcome.saving {
            let result = outcome.result.and_then(|saved| {
                let pending = form.pending.as_ref().unwrap();
                let mut expected = pending.request.clone();
                expected.revision = expected
                    .revision
                    .checked_add(1)
                    .ok_or(ClientError::InvalidResponse)?;
                if saved != expected {
                    return Err(ClientError::InvalidResponse);
                }
                Ok(saved)
            });
            match result {
                Ok(saved) => {
                    let pending = form.pending.take().unwrap();
                    // Keep the current editors and Undo, including edits made during save.
                    form.baseline = pending.raw;
                    form.base = Some(saved);
                    form.reviewed = None;
                    form.status.clear();
                    true
                }
                Err(ClientError::Conflict) => {
                    form.pending = None;
                    form.reload_conflict = true;
                    form.status.clear();
                    true
                }
                Err(error) if refused(&error) => {
                    form.pending = None;
                    form.status = SAVE_AGAIN.into();
                    true
                }
                Err(_) => {
                    form.pending.as_mut().unwrap().unknown = true;
                    false
                }
            }
        } else {
            form.load = None;
            let saved = outcome.result.ok().filter(|saved| {
                saved.revision > 0
                    && form
                        .base
                        .as_ref()
                        .is_none_or(|base| saved.revision >= base.revision)
                    && form
                        .reviewed
                        .as_ref()
                        .is_none_or(|known| saved.revision >= known.revision)
                    && (!form.reload_conflict
                        || form
                            .base
                            .as_ref()
                            .is_none_or(|base| saved.revision > base.revision))
            });
            if let Some(saved) = saved {
                if form.reload_conflict {
                    form.rebase(RawPolicy::saved(&saved));
                    form.reviewed = Some(saved.clone());
                    form.base = Some(saved);
                    form.reload_conflict = false;
                } else if form.pending.is_none() && !form.dirty() {
                    let raw = RawPolicy::saved(&saved);
                    if form.editing.is_some() {
                        form.rebase(raw);
                    } else {
                        form.install(raw);
                    }
                    if form.base.is_some() {
                        form.reviewed = Some(saved.clone());
                    }
                    form.base = Some(saved);
                } else {
                    if form.pending.as_ref().is_some_and(|pending| {
                        pending.unknown && saved.revision > pending.request.revision
                    }) {
                        form.status = CHECK_SAVED.into();
                    }
                    form.reviewed = Some(saved);
                }
                form.retry_read = false;
                if form.status == LOAD_FAILED {
                    form.status.clear();
                }
            } else {
                form.retry_read = true;
                if form.base.is_none() && form.read_retried {
                    form.status = LOAD_FAILED.into();
                }
            }
            true
        }
    }
    pub(in crate::tui) fn input(&mut self, event: &Event) -> Option<Action> {
        if !self.visible {
            return None;
        }
        let form = self.form.as_mut()?;
        if let Some(editor) = &mut form.editing {
            match event {
                Event::Paste(text)
                    if editor.text().len().saturating_add(text.len()) <= 256 * 1024 =>
                {
                    editor.insert(text);
                }
                Event::Key(key) => {
                    let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
                    match key.code {
                        KeyCode::Char('q') if ctrl => return Some(Action::Quit),
                        KeyCode::Esc => {
                            form.editing = None;
                        }
                        KeyCode::Tab | KeyCode::BackTab => {
                            form.edit_action = if key.code == KeyCode::BackTab {
                                (form.edit_action + 2) % 3
                            } else {
                                (form.edit_action + 1) % 3
                            };
                        }
                        KeyCode::Enter if form.edit_action == 1 => {
                            form.editing = None;
                        }
                        KeyCode::Enter if form.edit_action == 2 => {
                            if form.pending.is_none() && form.load.is_none() {
                                form.instructions = editor.text().to_owned();
                                form.editing = None;
                                if form.dirty() {
                                    return Some(Action::Save);
                                }
                            }
                        }
                        KeyCode::Char('s') if ctrl => {
                            if form.pending.is_none() && form.load.is_none() {
                                form.instructions = editor.text().to_owned();
                                form.editing = None;
                                if form.dirty() {
                                    return Some(Action::Save);
                                }
                            }
                        }
                        KeyCode::Enter
                            if form.edit_action == 0 && editor.text().len() < 256 * 1024 =>
                        {
                            editor.insert("\n")
                        }
                        KeyCode::Up if form.edit_action == 0 => editor.vertical(-1, 60),
                        KeyCode::Down if form.edit_action == 0 => editor.vertical(1, 60),
                        _ if form.edit_action == 0 => {
                            super::input::edit_key(editor, key, 256 * 1024)
                        }
                        _ => {}
                    }
                }
                _ => {}
            }
            return None;
        }
        let Event::Key(key) = event else {
            if let Event::Paste(text) = event {
                if form.base.is_some()
                    && form.load.is_none()
                    && form.selected > 0
                    && form.fields[form.selected - 1]
                        .text()
                        .len()
                        .saturating_add(text.len())
                        <= 128
                {
                    form.fields[form.selected - 1].insert(text);
                }
            }
            return None;
        };
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('q') {
            return Some(Action::Quit);
        }
        if form.close_guard {
            match key.code {
                KeyCode::Esc => form.close_guard = false,
                KeyCode::Char('h') => {
                    self.visible = false;
                    form.close_guard = false;
                    return Some(Action::Closed);
                }
                KeyCode::Char('d') if form.pending.is_none() => {
                    form.install(form.baseline.clone());
                    self.visible = false;
                    form.close_guard = false;
                    return Some(Action::Closed);
                }
                _ => {}
            }
            return None;
        }
        if key.code == KeyCode::Esc {
            if form.dirty() || form.pending.is_some() {
                form.close_guard = true;
            } else {
                self.visible = false;
                return Some(Action::Closed);
            }
            return None;
        }
        if key.code == KeyCode::F(5) {
            return Some(Action::Review);
        }
        if ctrl && key.code == KeyCode::Char('k') {
            let saved = form.reviewed.as_ref()?;
            if form.pending.as_ref().is_some_and(|pending| {
                !pending.unknown || saved.revision <= pending.request.revision
            }) {
                form.status = CHECK_SAVED.into();
                return None;
            }
            let released = form.pending.take().map(|pending| pending.ticket);
            let saved = form.reviewed.take().unwrap();
            // New CAS base includes ALL unrelated latest settings. Keep raw fields.
            let dirty = form.dirty();
            if !dirty {
                form.install(RawPolicy::saved(&saved));
            } else {
                form.rebase(RawPolicy::saved(&saved));
            }
            form.base = Some(saved);
            form.status.clear();
            return released.map(Action::Rebase);
        }
        if form.base.is_none() || form.load.is_some() {
            return None;
        }
        if ctrl && key.code == KeyCode::Char('s') {
            return Some(Action::Save);
        }
        if ctrl && key.code == KeyCode::Char('d') && form.pending.is_none() {
            form.install(form.baseline.clone());
            form.status.clear();
            return None;
        }
        if ctrl && key.code == KeyCode::Char('t') {
            form.codemode = match form.codemode {
                Codemode::Off => Codemode::On,
                Codemode::On => Codemode::Only,
                Codemode::Only => Codemode::Off,
            };
            return None;
        }
        if ctrl && key.code == KeyCode::Char('b') {
            let resolving_conflict = form.budget_conflict.take().is_some();
            form.enabled = !form.enabled;
            form.selected = usize::from(form.enabled);
            if form.enabled && !resolving_conflict {
                for (field, value) in form.fields.iter_mut().zip(["2", "0", "60"]) {
                    if field.is_empty() {
                        field.set(value);
                    }
                }
            }
            return None;
        }
        if matches!(
            key.code,
            KeyCode::Tab | KeyCode::BackTab | KeyCode::Up | KeyCode::Down
        ) {
            form.selected = if !form.enabled {
                0
            } else if matches!(key.code, KeyCode::BackTab | KeyCode::Up) {
                (form.selected + 3) % 4
            } else {
                (form.selected + 1) % 4
            };
            return None;
        }
        if form.selected == 0 {
            if key.code == KeyCode::Enter {
                let mut editor = Editor::default();
                editor.set(&form.instructions);
                form.editing = Some(editor);
                form.edit_action = 0;
            }
            return None;
        }
        let editor = &mut form.fields[form.selected - 1];
        super::input::edit_key(editor, key, 128);
        None
    }
}
