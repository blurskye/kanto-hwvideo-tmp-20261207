//! Search/pick state only. Shell draws borrowed rows; root executes captured intents.
mod catalog;
mod query;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(super) use tests::scene_models;

use super::device_preferences::{ModelFavorite, ModelFavorites};
use super::events::{RequestOwner, TabId};
use super::projection::{OverlayProjection, OverlayRow, PickerKind};
use crate::connection::Session;
pub(super) use catalog::{mounted_shortcuts, slash_command, slash_needs_input};
pub(crate) use catalog::{AccountModels, ModelData, ModelPin, PaletteAction, PickerData};
use crossterm::event::{Event, KeyCode, KeyEventKind, KeyModifiers};
use kanto_contracts::conversations::browse::ChatGroup;
use kanto_frontend_shared::commands::shortcuts::ShortcutAction;
pub(crate) use query::{PickerQuery, PickerReply, PickerRequest};
use std::{cell::RefCell, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

const QUERY_BYTES: usize = 512;
const MAX_VISIBLE: usize = 17;
const PROJECT_LOAD_FAILED: &str = "Couldn't load the projects.";
const MACHINE_LOAD_FAILED: &str = "Couldn't load the machines.";
const SEARCH_SCOPES: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickerScope {
    Picker(PickerKind),
    Bots,
    Shortcuts,
}
impl From<PickerKind> for PickerScope {
    fn from(kind: PickerKind) -> Self {
        Self::Picker(kind)
    }
}
impl PickerScope {
    fn load_failure(self, searching: bool) -> &'static str {
        match self {
            Self::Picker(PickerKind::Chats) if searching => "Couldn't load the results.",
            Self::Picker(PickerKind::Chats) => "Couldn't load the chats.",
            Self::Picker(PickerKind::Projects) => PROJECT_LOAD_FAILED,
            Self::Picker(PickerKind::Models) => "Couldn't load the models.",
            Self::Picker(PickerKind::Agents) => "Couldn't load the agents.",
            Self::Picker(PickerKind::Effort) => "Couldn't load the effort options.",
            Self::Picker(PickerKind::Attachments) => "Couldn't load the files.",
            Self::Picker(PickerKind::Machines) => MACHINE_LOAD_FAILED,
            Self::Bots => "Couldn't load the bots.",
            Self::Picker(PickerKind::Commands) => "Couldn't load the commands.",
            Self::Picker(PickerKind::Access) => "Couldn't load the access levels.",
            Self::Shortcuts => "Couldn't load the shortcuts.",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Picker(PickerKind::Commands) => "Commands",
            Self::Picker(PickerKind::Chats) => "Chats",
            Self::Picker(PickerKind::Projects) => "Projects",
            Self::Picker(PickerKind::Models) => "Select model",
            Self::Picker(PickerKind::Agents) => "Select Main agent",
            Self::Picker(PickerKind::Effort) => "Select effort",
            Self::Picker(PickerKind::Access) => "Next-send access",
            Self::Picker(PickerKind::Attachments) => "Attachments · Saved",
            Self::Picker(PickerKind::Machines) => "Machines",
            Self::Bots => "Bots",
            Self::Shortcuts => "All shortcuts",
        }
    }
}

#[derive(Clone, Default)]
pub(crate) struct PickerContext {
    pub project: Option<String>,
    pub chat_group: ChatGroup,
    pub provider_ids: Vec<String>,
    pub model: Option<ModelPin>,
    pub selected_model: Option<ModelFavorite>,
    pub agent: Option<String>,
    pub effort: Option<kanto_contracts::providers::ThinkingVariant>,
    /// Navigation projects browse chat groups; composer projects bind next-run
    /// context instead. A navigation pick must never retarget a dirty draft.
    pub navigation: bool,
    /// Only operations actually mounted by the root. Never capability-by-label.
    pub available_commands: Vec<ShortcutAction>,
    pub run_active: bool,
    /// The paired machine this terminal is attached to; `None` is this computer.
    pub machine: Option<String>,
    /// Machines whose last connection or check failed.
    pub unreachable: Vec<Option<String>>,
    /// Other machines whose drafts or running work are still open here.
    pub open_elsewhere: Vec<Option<String>>,
}

#[derive(Clone)]
pub(super) enum PickerCursor {
    Chats(kanto_contracts::conversations::browse::ChatCursor),
    Attachments(String),
}

#[derive(Clone)]
pub(crate) struct PickerTicket {
    pub owner: RequestOwner,
    pub scope: PickerScope,
    pub query: u64,
    pub project: Option<String>,
}
impl PickerTicket {
    fn matches(&self, other: &Self) -> bool {
        self.query == other.query
            && self.scope == other.scope
            && self.project == other.project
            && self.owner.request_generation == other.owner.request_generation
    }

    pub(crate) fn is_current(
        &self,
        tab: TabId,
        current: &Session,
        selection_generation: u64,
        chat_id: i64,
    ) -> bool {
        self.owner.source_chat == chat_id
            && self.owner.is_current(
                tab,
                current,
                selection_generation,
                self.owner.request_generation,
            )
    }
}

/// Identity of the rows actually painted, not an unscoped visible row number.
#[derive(Clone)]
pub(crate) struct PaletteStamp {
    ticket: PickerTicket,
    paint_generation: u64,
}

pub(crate) struct CapturedPick {
    pub ticket: PickerTicket,
    /// Display metadata captured with the exact validated choice, never authority.
    pub label: String,
    pub action: PaletteAction,
}
impl CapturedPick {
    pub(crate) fn is_current(
        &self,
        tab: TabId,
        current: &Session,
        selection_generation: u64,
        chat_id: i64,
    ) -> bool {
        self.ticket
            .is_current(tab, current, selection_generation, chat_id)
    }
}

#[derive(Default)]
pub(crate) struct PaletteInput {
    pub consumed: bool,
    pub request: Option<PickerRequest>,
    pub pick: Option<CapturedPick>,
    pub closed: bool,
}

struct Choice {
    label: String,
    detail: String,
    search: String,
    action: Option<PaletteAction>,
    provider: Option<String>,
    group: String,
    trailing: String,
    stale: bool,
}
impl Choice {
    fn checked(&self, context: &PickerContext, machine: &str) -> bool {
        match &self.action {
            Some(PaletteAction::SelectModel(_)) => self
                .favorite(machine)
                .is_some_and(|identity| context.selected_model.as_ref() == Some(&identity)),
            Some(PaletteAction::SelectAgent(id)) => context.agent.as_ref() == Some(id),
            Some(PaletteAction::SelectEffort { effort, .. }) => context.effort == Some(*effort),
            _ => false,
        }
    }

    fn favorite(&self, machine: &str) -> Option<ModelFavorite> {
        let Some(PaletteAction::SelectModel(pin)) = &self.action else {
            return None;
        };
        Some(ModelFavorite {
            machine: machine.to_owned(),
            provider: pin.provider_id.clone(),
            account: pin.account_id.clone(),
            model: pin.model_id.clone(),
        })
    }

    fn new(
        label: impl Into<String>,
        detail: impl Into<String>,
        action: Option<PaletteAction>,
    ) -> Self {
        let label = display_text(&label.into());
        let detail = display_text(&detail.into());
        let search = format!("{label} {detail}").to_lowercase();
        Self {
            label,
            detail,
            search,
            action,
            provider: None,
            group: String::new(),
            trailing: String::new(),
            stale: false,
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
struct SearchKey {
    scope: PickerScope,
    chat_group: ChatGroup,
    model: Option<ModelPin>,
    navigation: bool,
}
impl SearchKey {
    fn new(scope: PickerScope, context: &PickerContext) -> Self {
        Self {
            scope,
            chat_group: if scope == PickerKind::Chats.into() {
                context.chat_group.clone()
            } else {
                ChatGroup::All
            },
            model: if scope == PickerKind::Effort.into() {
                context.model.clone()
            } else {
                None
            },
            navigation: context.navigation,
        }
    }
}

#[derive(Default)]
struct SearchState {
    provider: Option<String>,
    query: String,
    selected: usize,
    first: usize,
}
struct Active {
    ticket: PickerTicket,
    context: PickerContext,
    choices: Vec<Choice>,
    filtered: Vec<usize>,
    loading: bool,
    error: Option<String>,
    next: Option<PickerCursor>,
    chat_after: Option<kanto_contracts::conversations::browse::ChatCursor>,
    page: usize,
    /// Slash suggestions observe a captured draft, never own its editing history.
    slash_revision: Option<u64>,
    project_change: Option<u64>,
    action_error: Option<String>,
    effort_unavailable: Option<catalog::EffortUnavailable>,
    retry_pending: bool,
    retried: bool,
}

impl Active {
    fn visible_error(&self) -> Option<&str> {
        self.action_error
            .as_deref()
            .or_else(|| {
                self.effort_unavailable
                    .as_ref()
                    .map(catalog::EffortUnavailable::message)
            })
            .or_else(|| self.load_error())
    }

    fn load_error(&self) -> Option<&str> {
        self.error.as_deref().filter(|message| {
            *message == self.ticket.scope.load_failure(false)
                || *message == self.ticket.scope.load_failure(true)
        })
    }
}

pub(crate) struct Palette {
    active: Option<Active>,
    issued_pick: Option<PickerTicket>,
    searches: Vec<(SearchKey, SearchState)>,
    session: Option<Session>,
    model_labels: Vec<catalog::ModelLabel>,
    query: u64,
    visible_rows: usize,
    paint_generation: u64,
    hint: String,
    folder_selected: bool,
    numbered_labels: Vec<(String, String)>,
    favorites: Rc<RefCell<ModelFavorites>>,
}
impl Default for Palette {
    fn default() -> Self {
        Self {
            active: None,
            issued_pick: None,
            searches: Vec::new(),
            session: None,
            model_labels: Vec::new(),
            query: 0,
            visible_rows: MAX_VISIBLE,
            paint_generation: 0,
            hint: String::new(),
            folder_selected: false,
            numbered_labels: Vec::new(),
            favorites: Default::default(),
        }
    }
}
impl Palette {
    pub(super) fn with_favorites(favorites: Rc<RefCell<ModelFavorites>>) -> Self {
        Self {
            favorites,
            ..Default::default()
        }
    }

    pub(super) fn model_label<'a>(
        &'a self,
        current: &Session,
        provider: Option<&str>,
        account: Option<&str>,
        id: &'a str,
    ) -> &'a str {
        if !self
            .session
            .as_ref()
            .is_some_and(|session| session.reply(Ok(())).into_current(current).is_ok())
        {
            return id;
        }
        let mut labels = self.model_labels.iter().filter(|model| {
            model.id == id
                && provider.is_none_or(|provider| provider == model.provider)
                && account.is_none_or(|account| account == model.account)
        });
        let Some(first) = labels.next() else {
            return id;
        };
        if labels.all(|other| other.label == first.label) {
            &first.label
        } else {
            id
        }
    }

    pub(crate) fn is_open(&self) -> bool {
        self.active.is_some()
    }
    pub(crate) fn stamp(&self) -> Option<PaletteStamp> {
        Some(PaletteStamp {
            ticket: self.active.as_ref()?.ticket.clone(),
            paint_generation: self.paint_generation,
        })
    }
    pub(crate) fn matches_stamp(
        &self,
        stamp: &PaletteStamp,
        tab: TabId,
        current: &Session,
        selection: u64,
        chat: i64,
    ) -> bool {
        self.active.as_ref().is_some_and(|active| {
            stamp.ticket.is_current(tab, current, selection, chat)
                && active.ticket.is_current(tab, current, selection, chat)
                && stamp.ticket.matches(&active.ticket)
                && stamp.paint_generation == self.paint_generation
        })
    }
    pub(crate) fn click_row(
        &mut self,
        stamp: &PaletteStamp,
        row: usize,
        tab: TabId,
        current: &Session,
        selection: u64,
        chat: i64,
    ) -> PaletteInput {
        if !self.matches_stamp(stamp, tab, current, selection, chat) || row >= self.rows().len() {
            return PaletteInput {
                consumed: true,
                ..Default::default()
            };
        }
        if let Some(state) = self.state_mut() {
            state.selected = state.first + row;
        }
        self.handle_event(
            &Event::Key(crossterm::event::KeyEvent::new(
                KeyCode::Enter,
                KeyModifiers::NONE,
            )),
            tab,
            current,
            selection,
            chat,
        )
    }
    /// An empty list without a search is not a failed search.
    fn empty_text(&self) -> &'static str {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.ticket.scope == PickerKind::Models.into())
            && self
                .state()
                .is_some_and(|state| state.provider.is_none() && state.query.trim().is_empty())
        {
            "No favorites yet. Press Ctrl+D on a model to add it."
        } else if self.state().is_some_and(|state| !state.query.is_empty()) {
            "No matching results"
        } else {
            "Nothing here yet"
        }
    }
    pub(crate) fn has_next(&self) -> bool {
        self.active
            .as_ref()
            .is_some_and(|active| active.next.is_some())
    }
    pub(crate) fn status(&self) -> &str {
        if let Some(active) = &self.active {
            if let Some(error) = active.visible_error() {
                return error;
            }
            if matches!(
                active.ticket.scope,
                PickerScope::Picker(PickerKind::Models | PickerKind::Effort)
            ) && (active.loading || active.choices.is_empty())
            {
                return "";
            }
            if active.loading {
                return "Loading…";
            }
            if let Some(error) = &active.error {
                return error;
            }
            if active.filtered.is_empty() {
                return self.empty_text();
            }
            if let Some(choice) = self
                .state()
                .and_then(|state| active.filtered.get(state.selected))
                .map(|index| &active.choices[*index])
            {
                if choice.action.is_none() && active.ticket.scope != PickerScope::Shortcuts {
                    return &choice.detail;
                }
            }
        }
        ""
    }

    pub(crate) fn open(
        &mut self,
        scope: PickerScope,
        owner: RequestOwner,
        context: PickerContext,
    ) -> Option<PickerRequest> {
        if self
            .session
            .as_ref()
            .is_none_or(|previous| previous.reply(Ok(())).into_current(&owner.session).is_err())
        {
            self.searches.clear();
            self.model_labels.clear();
        }
        self.session = Some(owner.session.clone());
        self.folder_selected = false;
        self.issued_pick = None;
        self.next_query_generation();
        let search_key = SearchKey::new(scope, &context);
        if let Some(index) = self
            .searches
            .iter()
            .position(|(stored, _)| *stored == search_key)
        {
            let retained = self.searches.remove(index);
            self.searches.push(retained);
        } else {
            if self.searches.len() == SEARCH_SCOPES {
                self.searches.remove(0);
            }
            self.searches.push((
                search_key,
                SearchState {
                    provider: if scope == PickerKind::Models.into() {
                        context.model.as_ref().map(|pin| pin.provider_id.clone())
                    } else {
                        None
                    },
                    ..Default::default()
                },
            ));
        }
        self.active = Some(Active {
            ticket: PickerTicket {
                owner,
                scope,
                query: self.query,
                project: context.project.clone(),
            },
            context,
            choices: Vec::new(),
            filtered: Vec::new(),
            loading: false,
            error: None,
            next: None,
            chat_after: None,
            page: 1,
            slash_revision: None,
            project_change: None,
            action_error: None,
            effort_unavailable: None,
            retry_pending: false,
            retried: false,
        });
        let request = self.refresh(None);
        self.update_hint();
        request
    }

    pub(crate) fn open_slash(
        &mut self,
        owner: RequestOwner,
        context: PickerContext,
        token: &str,
        source_revision: u64,
    ) {
        // Command completion is local; no HTTP effects before deliberate selection.
        self.open(PickerKind::Commands.into(), owner, context);
        let state = self.state_mut().expect("opened commands");
        state.query = bounded_query(token);
        state.selected = 0;
        state.first = 0;
        if let Some(active) = &mut self.active {
            active.slash_revision = Some(source_revision);
            active.choices = catalog::slash_choices(&active.context, source_revision);
        }
        self.filter();
        self.update_hint();
    }

    pub(crate) fn slash_revision(&self) -> Option<u64> {
        self.active.as_ref()?.slash_revision
    }

    pub(crate) fn close(&mut self) {
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.slash_revision.is_some())
        {
            *self.state_mut().expect("open slash search") = SearchState::default();
        }
        self.active = None;
        self.folder_selected = false;
        self.issued_pick = None;
        self.hint.clear();
    }

    /// Consume once immediately before root execution. A queued selection from
    /// a closed/reopened overlay is stale even in the same tab/session epoch.
    pub(crate) fn take_pick(
        &mut self,
        pick: CapturedPick,
        tab: TabId,
        current: &Session,
        selection_generation: u64,
        chat_id: i64,
    ) -> Option<CapturedPick> {
        let issued = self.issued_pick.as_ref()?;
        if !pick.is_current(tab, current, selection_generation, chat_id)
            || !pick.ticket.matches(issued)
        {
            return None;
        }
        self.issued_pick = None;
        Some(pick)
    }

    pub(crate) fn begin_project_change(&mut self, generation: u64) {
        if let Some(active) = &mut self.active {
            active.project_change = Some(generation);
            active.action_error = None;
            active.error = None;
        }
        self.update_hint();
    }

    pub(crate) fn finish_project_change(
        &mut self,
        generation: u64,
        error: Option<&'static str>,
    ) -> bool {
        let Some(active) = &mut self.active else {
            return false;
        };
        if active.project_change != Some(generation) {
            return false;
        }
        if let Some(error) = error {
            active.project_change = None;
            active.action_error = Some(error.into());
            self.update_hint();
        } else {
            self.close();
        }
        true
    }

    fn state(&self) -> Option<&SearchState> {
        self.active.as_ref()?;
        self.searches.last().map(|(_, state)| state)
    }
    fn state_mut(&mut self) -> Option<&mut SearchState> {
        self.active.as_ref()?;
        self.searches.last_mut().map(|(_, state)| state)
    }

    fn refresh(&mut self, after: Option<PickerCursor>) -> Option<PickerRequest> {
        let query_text = self.state()?.query.clone();
        let active = self.active.as_mut()?;
        active.error = None;
        active.effort_unavailable = None;
        active.next = None;
        let query = match active.ticket.scope {
            PickerScope::Picker(PickerKind::Commands) => {
                active.choices = catalog::command_choices(&active.context);
                self.filter();
                return None;
            }
            PickerScope::Shortcuts => {
                active.choices = catalog::reference_choices(&active.context);
                self.filter();
                return None;
            }
            PickerScope::Picker(PickerKind::Access) => {
                active.choices = catalog::access_choices(active.ticket.owner.source_chat);
                self.filter();
                return None;
            }
            PickerScope::Picker(PickerKind::Machines) => {
                let machines = catalog::machine_choices(&active.context);
                match machines {
                    Ok(choices) => active.choices = choices,
                    Err(error) => {
                        active.choices.clear();
                        log::debug!("{error} (reading the machine list)");
                        active.error = Some(MACHINE_LOAD_FAILED.into());
                    }
                }
                self.filter();
                return None;
            }
            PickerScope::Picker(PickerKind::Chats) => {
                active.chat_after = match after {
                    Some(PickerCursor::Chats(cursor)) => Some(cursor),
                    _ => None,
                };
                PickerQuery::Chats(kanto_contracts::conversations::browse::ChatPageRequest {
                    group: active.context.chat_group.clone(),
                    query: query_text,
                    after: active.chat_after.clone(),
                    limit: 10,
                })
            }
            PickerScope::Picker(PickerKind::Projects) => {
                if active.context.navigation {
                    PickerQuery::ProjectRecords
                } else {
                    PickerQuery::Projects
                }
            }
            PickerScope::Picker(PickerKind::Agents) => PickerQuery::Agents,
            PickerScope::Picker(PickerKind::Models) => PickerQuery::Models {
                provider_ids: active.context.provider_ids.clone(),
            },
            PickerScope::Picker(PickerKind::Effort) => match &active.context.model {
                Some(pin) => PickerQuery::Effort(pin.clone()),
                None => {
                    active.effort_unavailable = Some(catalog::EffortUnavailable::NoModel);
                    return None;
                }
            },
            PickerScope::Picker(PickerKind::Attachments) => match active.ticket.project.clone() {
                Some(project) => PickerQuery::Attachments {
                    project,
                    after: match after {
                        Some(PickerCursor::Attachments(id)) => Some(id),
                        _ => None,
                    },
                },
                None => {
                    active.error = Some("Choose a project to browse saved files.".into());
                    self.update_hint();
                    return None;
                }
            },
            PickerScope::Bots if active.context.navigation => {
                active.chat_after = match after {
                    Some(PickerCursor::Chats(cursor)) => Some(cursor),
                    _ => None,
                };
                PickerQuery::SidebarBots(active.chat_after.clone())
            }
            PickerScope::Bots => PickerQuery::Bots,
        };
        if matches!(
            active.ticket.scope,
            PickerScope::Picker(PickerKind::Models | PickerKind::Effort)
        ) {
            for choice in &mut active.choices {
                choice.stale = true;
            }
        } else {
            active.choices.clear();
            active.filtered.clear();
        }
        active.loading = true;
        Some(PickerRequest {
            ticket: active.ticket.clone(),
            query,
        })
    }

    pub(crate) fn apply(
        &mut self,
        reply: PickerReply,
        tab: TabId,
        current: &Session,
        selection_generation: u64,
        chat_id: i64,
    ) -> bool {
        let Some(active) = &self.active else {
            return false;
        };
        if !active
            .ticket
            .is_current(tab, current, selection_generation, chat_id)
            || !reply
                .ticket
                .is_current(tab, current, selection_generation, chat_id)
            || !reply.ticket.matches(&active.ticket)
        {
            return false;
        }
        let searching = self
            .state()
            .is_some_and(|state| !state.query.trim().is_empty());
        let active = self.active.as_mut().expect("matched open overlay");
        active.loading = false;
        let quiet = matches!(
            active.ticket.scope,
            PickerScope::Picker(PickerKind::Models | PickerKind::Effort)
        );
        let mut failed_accounts = Vec::new();
        let mut failed_providers = Vec::new();
        let mut read_blocked = false;
        if let Ok(PickerData::Models(data)) = &reply.result {
            for (provider, error) in &data.errors {
                log::debug!("{error} (reading the model list for {provider})");
                failed_providers.push(provider.clone());
            }
            for row in &data.accounts {
                if let Err(error) = &row.catalog {
                    if catalog::account_reason(&row.account).is_none() {
                        log::debug!("{error} (reading the account's models)");
                        failed_accounts
                            .push((row.account.provider_id.clone(), row.account.id.clone()));
                    }
                }
            }
            read_blocked = data.accounts.iter().all(|row| row.catalog.is_err());
        }
        active.retry_pending = !failed_accounts.is_empty() || !failed_providers.is_empty();
        let failure = active.ticket.scope.load_failure(searching);
        match reply.result.and_then(|data| {
            let loaded = match &data {
                PickerData::Models(data) => Some(data.display_labels()),
                _ => None,
            };
            let unavailable = match &data {
                PickerData::Effort { data, .. } => catalog::account_reason(&data.account)
                    .map(|reason| catalog::EffortUnavailable::Account(reason.to_owned())),
                _ => None,
            };
            let choices = catalog::choices(data, active.ticket.scope, &active.context)?;
            active.effort_unavailable = unavailable;
            if let Some(mut loaded) = loaded {
                // A partial read keeps names from the accounts it couldn't refresh.
                loaded.extend(self.model_labels.drain(..).filter(|model| {
                    failed_providers.contains(&model.provider)
                        || failed_accounts
                            .contains(&(model.provider.clone(), model.account.clone()))
                }));
                self.model_labels = loaded;
            }
            Ok(choices)
        }) {
            Ok((mut choices, next)) => {
                // Keep only choices belonging to failed reads, never rows removed
                // by a successful response. Their old pins remain unselectable.
                for mut choice in active.choices.drain(..) {
                    if let Some(PaletteAction::SelectModel(pin)) = &choice.action {
                        if failed_providers.contains(&pin.provider_id)
                            || failed_accounts
                                .contains(&(pin.provider_id.clone(), pin.account_id.clone()))
                        {
                            choice.stale = true;
                            choices.push(choice);
                        }
                    }
                }
                active.choices = choices;
                active.next = next;
                active.error = (active.retried
                    && active.retry_pending
                    && read_blocked
                    && active.choices.is_empty())
                .then(|| failure.into());
            }
            Err(error) => {
                log::debug!("{error} (reading the {:?} picker)", active.ticket.scope);
                active.next = None;
                if quiet {
                    for choice in &mut active.choices {
                        choice.stale = true;
                    }
                    active.error =
                        (active.retried && active.choices.is_empty()).then(|| failure.into());
                    active.retry_pending = true;
                } else {
                    active.choices.clear();
                    active.error = Some(failure.into());
                }
            }
        }
        if active.ticket.scope == PickerKind::Models.into() {
            let providers = self.model_providers();
            let retained = self.state().and_then(|state| state.provider.clone());
            let provider = retained.filter(|id| providers.contains(&Some(id.clone())));
            self.state_mut().expect("open models").provider = provider;
        }
        self.filter();
        self.update_hint();
        true
    }

    pub(crate) fn take_read_retry(&mut self) -> Option<PickerRequest> {
        let active = self.active.as_mut()?;
        if !active.retry_pending || active.retried {
            return None;
        }
        active.retried = true;
        self.refresh(None)
    }

    fn model_providers(&self) -> Vec<Option<String>> {
        // None is this terminal's Favorites group, before every real provider.
        let mut providers = vec![None];
        if let Some(active) = &self.active {
            for choice in &active.choices {
                if let Some(provider) = &choice.provider {
                    if !providers.contains(&Some(provider.clone())) {
                        providers.push(Some(provider.clone()));
                    }
                }
            }
        }
        providers
    }

    fn move_provider(&mut self, step: isize, wrap: bool) {
        let providers = self.model_providers();
        let Some(at) = self
            .state()
            .and_then(|state| providers.iter().position(|id| id == &state.provider))
        else {
            return;
        };
        let next = at as isize + step;
        if !wrap && !(0..providers.len() as isize).contains(&next) {
            return;
        }
        let next = next.rem_euclid(providers.len() as isize) as usize;
        let state = self.state_mut().expect("open models");
        state.provider = providers[next].clone();
        state.query.clear();
        state.selected = 0;
        state.first = 0;
        // Only the local view changed; the pending catalog read is still current.
        self.issued_pick = None;
        self.filter();
    }

    fn toggle_favorite(&mut self) {
        let Some(active) = &self.active else {
            return;
        };
        if active.loading {
            return;
        }
        let Some(favorite) = self
            .state()
            .and_then(|state| active.filtered.get(state.selected))
            .and_then(|index| {
                active.choices[*index].favorite(&active.ticket.owner.session.context().runtime_id)
            })
        else {
            return;
        };
        if self.favorites.borrow_mut().toggle(favorite).is_err() {
            self.active.as_mut().expect("open models").action_error =
                Some("Couldn't save the favorite.".into());
            return;
        }
        self.active.as_mut().expect("open models").action_error = None;
        self.next_query_generation();
        self.filter();
    }

    fn filter(&mut self) {
        let Some(query) = self.state().map(|state| state.query.to_lowercase()) else {
            return;
        };
        let provider = self.state().and_then(|state| state.provider.clone());
        let Some(active) = &mut self.active else {
            return;
        };
        // Server chat search owns ordering/matches. Do not hide a valid server hit
        // whose match was in message content rather than its title.
        let server_search = active.ticket.scope == PickerKind::Chats.into();
        active.filtered = active
            .choices
            .iter()
            .enumerate()
            .filter(|(_, choice)| {
                (active.ticket.scope != PickerKind::Models.into()
                    || !query.trim().is_empty()
                    || if let Some(provider) = &provider {
                        choice.provider.as_ref() == Some(provider)
                    } else {
                        choice
                            .favorite(&active.ticket.owner.session.context().runtime_id)
                            .is_some_and(|favorite| self.favorites.borrow().contains(&favorite))
                    })
                    && (if active.slash_revision.is_some() {
                        choice.label.to_lowercase().starts_with(&query)
                    } else {
                        server_search
                            || query
                                .split_whitespace()
                                .all(|word| choice.search.contains(word))
                    })
            })
            .map(|(index, _)| index)
            .collect();
        self.clamp_selection();
    }
    fn clamp_selection(&mut self) {
        // A pending scoped reread has no catalog yet. Drawing/loading must not
        // erase this section's retained selection before the real rows arrive.
        if self.active.as_ref().is_some_and(|active| active.loading) {
            return;
        }
        let Some(active) = &self.active else { return };
        let count = active.filtered.len();
        let visible = self.visible_rows.max(1);
        let Some(state) = self.state() else { return };
        let selected = state.selected.min(count.saturating_sub(1));
        let mut first = state.first.min(count.saturating_sub(visible)).min(selected);
        while first < selected && first + Self::window_len(active, first, visible) <= selected {
            first += 1;
        }
        if let Some(state) = self.state_mut() {
            state.selected = selected;
            state.first = first;
        }
    }

    fn window_len(active: &Active, first: usize, budget: usize) -> usize {
        let mut previous = "";
        let mut used = 0;
        active
            .filtered
            .iter()
            .skip(first)
            .take_while(|index| {
                let group = active.choices[**index].group.as_str();
                used += 1 + usize::from(budget > 1 && !group.is_empty() && group != previous);
                previous = group;
                used <= budget
            })
            .count()
    }

    pub(crate) fn set_visible_rows(&mut self, rows: usize) {
        self.visible_rows = rows.clamp(1, MAX_VISIBLE);
        self.clamp_selection();
        self.update_hint();
    }

    pub(crate) fn rows(&self) -> Vec<OverlayRow<'_>> {
        let Some(active) = &self.active else {
            return Vec::new();
        };
        let first = self.state().map_or(0, |state| state.first);
        active
            .filtered
            .iter()
            .skip(first)
            .take(Self::window_len(active, first, self.visible_rows))
            .enumerate()
            .map(|(row, index)| {
                let choice = &active.choices[*index];
                OverlayRow {
                    label: self
                        .numbered_labels
                        .get(row)
                        .map_or(&choice.label, |(label, _)| label),
                    group: &choice.group,
                    trailing: self
                        .numbered_labels
                        .get(row)
                        .map_or(&choice.trailing, |(_, trailing)| trailing),
                    detail: &choice.detail,
                    available: !choice.stale
                        && (choice.action.is_some()
                            || active.ticket.scope == PickerScope::Shortcuts),
                }
            })
            .collect()
    }
    fn has_folder_action(&self) -> bool {
        self.active.as_ref().is_some_and(|active| {
            active.ticket.scope == PickerKind::Projects.into() && !active.context.navigation
        })
    }

    pub(crate) fn projection<'a>(
        &'a self,
        rows: &'a [OverlayRow<'a>],
    ) -> Option<OverlayProjection<'a>> {
        let active = self.active.as_ref()?;
        let state = self.state()?;
        let hints: &[(&str, u8)] = match active.ticket.scope {
            _ if active.slash_revision.is_some() => {
                let needs_input = active
                    .filtered
                    .get(state.selected)
                    .is_some_and(|index| slash_needs_input(&active.choices[*index].label));
                if needs_input {
                    &[
                        ("↑↓ move", 3),
                        ("Enter select", 0),
                        ("Tab complete", 1),
                        ("Esc close", 2),
                    ]
                } else {
                    &[
                        ("↑↓ move", 3),
                        ("Enter run", 0),
                        ("Tab complete", 1),
                        ("Esc close", 2),
                    ]
                }
            }
            PickerScope::Picker(PickerKind::Models) => &[
                ("↑↓ move", 1),
                ("Tab group", 0),
                ("Ctrl+D favorite", 0),
                ("Enter choose", 0),
                ("Esc close", 0),
            ],
            _ if active.effort_unavailable.is_some() => &[("Esc close", 0)],
            PickerScope::Shortcuts => &[("↑↓ move", 1), ("Esc close", 0)],
            _ if self.has_folder_action() => &[
                ("↑↓ move", 1),
                ("Tab folder", 0),
                ("Enter choose", 0),
                ("Esc close", 0),
            ],
            _ if active.next.is_some() => &[
                ("↑↓ move", 1),
                ("Tab next page", 0),
                ("Enter choose", 0),
                ("Esc close", 0),
            ],
            _ => &[("↑↓ move", 1), ("Enter choose", 0), ("Esc close", 0)],
        };
        Some(OverlayProjection {
            title: if active.slash_revision.is_some() {
                "Slash commands"
            } else {
                active.ticket.scope.title()
            },
            query: &state.query,
            searchable: true,
            rows,
            selected: state.selected.saturating_sub(state.first),
            placeholder: match active.ticket.scope {
                PickerScope::Picker(PickerKind::Models) => "Search models…",
                PickerScope::Picker(PickerKind::Projects) => "Search projects…",
                PickerScope::Shortcuts => "Search keybindings",
                _ => "Search…",
            },
            count: Some((active.filtered.len(), active.choices.len())),
            hints,
            action_error: active.visible_error(),
            empty: if active.ticket.scope == PickerKind::Models.into()
                && active.filtered.is_empty()
                && !active.choices.is_empty()
                && state.provider.is_none()
                && state.query.trim().is_empty()
            {
                Some(self.empty_text())
            } else {
                None
            },
            footer: self
                .has_folder_action()
                .then_some(("Open folder…", self.folder_selected)),
        })
    }

    pub(crate) fn handle_event(
        &mut self,
        event: &Event,
        tab: TabId,
        current: &Session,
        selection_generation: u64,
        chat_id: i64,
    ) -> PaletteInput {
        let Some(active) = &self.active else {
            return PaletteInput::default();
        };
        if !active
            .ticket
            .is_current(tab, current, selection_generation, chat_id)
        {
            self.close();
            return PaletteInput {
                consumed: true,
                closed: true,
                ..Default::default()
            };
        }
        let mut result = PaletteInput {
            consumed: matches!(event, Event::Key(_) | Event::Paste(_)),
            ..Default::default()
        };
        let mut query_changed = false;
        match event {
            Event::Key(key) if key.kind != KeyEventKind::Release => {
                let control = key.modifiers.contains(KeyModifiers::CONTROL);
                if key.code == KeyCode::Esc || (control && key.code == KeyCode::Char('c')) {
                    self.close();
                    result.closed = true;
                    return result;
                }
                let models = active.ticket.scope == PickerKind::Models.into();
                match key.code {
                    KeyCode::Char('d') if models && control => self.toggle_favorite(),
                    KeyCode::Tab | KeyCode::BackTab if models => {
                        let backward = key.code == KeyCode::BackTab
                            || key.modifiers.contains(KeyModifiers::SHIFT);
                        self.move_provider(if backward { -1 } else { 1 }, true);
                    }
                    KeyCode::Left | KeyCode::Right
                        if models && self.state().is_some_and(|s| s.query.is_empty()) =>
                    {
                        self.move_provider(if key.code == KeyCode::Left { -1 } else { 1 }, false);
                    }
                    KeyCode::Char(c @ '1'..='9') if models && control => {
                        let row = (c as u8 - b'1') as usize;
                        if row < self.rows().len() {
                            let state = self.state_mut().expect("open models");
                            state.selected = state.first + row;
                            result.pick = self.pick_selected();
                        }
                    }
                    KeyCode::Up => self.move_selection(-1),
                    KeyCode::Down => self.move_selection(1),
                    KeyCode::PageUp => self.move_selection(-(self.visible_rows as isize)),
                    KeyCode::PageDown => self.move_selection(self.visible_rows as isize),
                    KeyCode::Home => self.move_selection(isize::MIN),
                    KeyCode::End => self.move_selection(isize::MAX),
                    KeyCode::Enter => result.pick = self.pick_selected(),
                    KeyCode::Tab
                        if self
                            .active
                            .as_ref()
                            .is_some_and(|a| a.slash_revision.is_some()) =>
                    {
                        result.pick = self.pick_selected();
                    }
                    KeyCode::Tab if self.has_folder_action() => {
                        self.folder_selected = !self.folder_selected;
                    }
                    KeyCode::Tab => {
                        if let Some(next) = self.active.as_ref().and_then(|a| a.next.clone()) {
                            self.next_query_generation();
                            if let Some(active) = &mut self.active {
                                active.page += 1;
                            }
                            if let Some(state) = self.state_mut() {
                                state.selected = 0;
                                state.first = 0;
                            }
                            result.request = self.refresh(Some(next));
                        }
                    }
                    KeyCode::Backspace => {
                        if let Some(state) = self.state_mut() {
                            let start = state
                                .query
                                .grapheme_indices(true)
                                .next_back()
                                .map(|(start, _)| start);
                            if let Some(start) = start {
                                state.query.truncate(start);
                                query_changed = true;
                            }
                        }
                    }
                    KeyCode::Char('u') if control => {
                        if let Some(state) = self.state_mut() {
                            query_changed = !state.query.is_empty();
                            state.query.clear();
                        }
                    }
                    KeyCode::Char(c)
                        if !key.modifiers.intersects(
                            KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                        ) =>
                    {
                        query_changed = self.append_query(&c.to_string());
                    }
                    _ => {}
                }
            }
            Event::Paste(text) => query_changed = self.append_query(text),
            _ => {}
        }
        if query_changed {
            self.folder_selected = false;
            if let Some(state) = self.state_mut() {
                state.selected = 0;
                state.first = 0;
            }
            // Even local filters invalidate painted/queued picks. If a catalog
            // read is still loading, explicitly recapture it for this query;
            // otherwise keep the authorized catalog and filter it locally.
            let reload = self.active.as_ref().is_some_and(|a| {
                a.ticket.scope == PickerKind::Chats.into() || a.loading || a.load_error().is_some()
            });
            self.next_query_generation();
            if reload {
                if let Some(active) = &mut self.active {
                    active.page = 1;
                }
                result.request = self.refresh(None);
            } else {
                self.filter();
            }
        }
        if let Some(pick) = &result.pick {
            if !matches!(
                pick.action,
                PaletteAction::SelectProject(_) | PaletteAction::SelectMachine(_)
            ) {
                self.close();
                result.closed = true;
            }
            self.issued_pick = Some(pick.ticket.clone());
        } else {
            self.update_hint();
        }
        result
    }
    fn next_query_generation(&mut self) {
        self.query = self.query.checked_add(1).expect("picker query exhausted");
        if let Some(active) = &mut self.active {
            active.ticket.query = self.query;
        }
    }
    fn append_query(&mut self, text: &str) -> bool {
        let Some(state) = self.state_mut() else {
            return false;
        };
        let addition = bounded_query(text);
        let next = bounded_query(&format!("{}{}", state.query, addition));
        let changed = next != state.query;
        state.query = next;
        changed
    }
    fn move_selection(&mut self, delta: isize) {
        let count = self.active.as_ref().map_or(0, |a| a.filtered.len());
        if self.has_folder_action() {
            if self.folder_selected {
                if delta < 0 {
                    self.folder_selected = false;
                    if let Some(state) = self.state_mut() {
                        state.selected = count.saturating_sub(1);
                    }
                }
                return;
            }
            if delta == 1
                && self
                    .state()
                    .is_some_and(|state| state.selected.saturating_add_signed(delta) >= count)
            {
                self.folder_selected = true;
                return;
            }
        }
        if let Some(state) = self.state_mut() {
            state.selected = state
                .selected
                .saturating_add_signed(delta)
                .min(count.saturating_sub(1));
        }
        self.clamp_selection();
    }
    fn pick_selected(&mut self) -> Option<CapturedPick> {
        let state = self.state()?;
        let active = self.active.as_ref()?;
        if active.loading
            || active.project_change.is_some()
            || active.ticket.scope == PickerScope::Shortcuts
        {
            return None;
        }
        if self.has_folder_action() && self.folder_selected {
            return Some(CapturedPick {
                ticket: active.ticket.clone(),
                label: "Open folder…".into(),
                action: PaletteAction::OpenFolder,
            });
        }
        let choice = active.choices.get(*active.filtered.get(state.selected)?)?;
        if choice.stale {
            return None;
        }
        match &choice.action {
            Some(action) => Some(CapturedPick {
                ticket: active.ticket.clone(),
                label: choice.label.clone(),
                action: action.clone(),
            }),
            None => {
                self.hint = format!("Unavailable: {} · Esc back", choice.detail);
                None
            }
        }
    }
    fn update_hint(&mut self) {
        self.numbered_labels.clear();
        if let Some(active) = &self.active {
            let first = self.state().map_or(0, |state| state.first);
            self.numbered_labels = active
                .filtered
                .iter()
                .skip(first)
                .take(Self::window_len(active, first, self.visible_rows))
                .enumerate()
                .map(|(row, index)| {
                    let choice = &active.choices[*index];
                    // Keep the saved choice visible even when a long label is clipped.
                    // Cursor movement only changes the row's existing highlight style.
                    let check = if choice.checked(
                        &active.context,
                        &active.ticket.owner.session.context().runtime_id,
                    ) {
                        "✓ "
                    } else {
                        ""
                    };
                    let star = if choice
                        .favorite(&active.ticket.owner.session.context().runtime_id)
                        .is_some_and(|identity| self.favorites.borrow().contains(&identity))
                    {
                        "★ "
                    } else {
                        ""
                    };
                    let trailing = if active.ticket.scope == PickerKind::Models.into() && row < 9 {
                        let key = format!("Ctrl+{}", row + 1);
                        if choice.trailing.is_empty() {
                            key
                        } else {
                            format!("{}  {key}", choice.trailing)
                        }
                    } else {
                        choice.trailing.clone()
                    };
                    (format!("{check}{star}{}", choice.label), trailing)
                })
                .collect();
        }
        self.paint_generation = self
            .paint_generation
            .checked_add(1)
            .expect("palette paint generation exhausted");
        let Some(active) = &self.active else {
            return;
        };
        let state = self.state().expect("open search state");
        if let Some(error) = active.visible_error() {
            self.hint = error.to_owned();
            return;
        }
        let status = if self.folder_selected {
            String::new()
        } else if matches!(
            active.ticket.scope,
            PickerScope::Picker(PickerKind::Models | PickerKind::Effort)
        ) && (active.loading
            || active.choices.is_empty()
            || active
                .filtered
                .get(state.selected)
                .is_some_and(|index| active.choices[*index].stale))
        {
            String::new()
        } else if active.loading {
            "Loading…".to_owned()
        } else if let Some(error) = &active.error {
            error.clone()
        } else if active.filtered.is_empty() {
            self.empty_text().to_owned()
        } else {
            let choice = &active.choices[active.filtered[state.selected]];
            if choice.action.is_none() && active.ticket.scope != PickerScope::Shortcuts {
                format!("Unavailable: {}", choice.detail)
            } else {
                format!(
                    "{} / {} · page {}",
                    state.selected + 1,
                    active.filtered.len(),
                    active.page
                )
            }
        };
        if active.ticket.scope == PickerKind::Models.into()
            && active.filtered.is_empty()
            && state.provider.is_none()
            && state.query.trim().is_empty()
        {
            self.hint = status;
            return;
        }
        if active.ticket.scope == PickerScope::Shortcuts {
            self.hint.clear();
            return;
        }
        if matches!(
            active.ticket.scope,
            PickerScope::Picker(PickerKind::Models | PickerKind::Effort)
        ) && status.is_empty()
        {
            self.hint = "↑↓ select · Enter choose · Esc back".into();
            return;
        }
        let search_hint = if active.ticket.scope == PickerKind::Attachments.into() {
            " · filters this Saved page"
        } else {
            ""
        };
        self.hint = format!(
            "{status}{search_hint} · ↑↓ select · Enter choose{} · Esc back",
            if active.next.is_some() {
                " · Tab next page"
            } else {
                ""
            }
        );
    }
}

fn bounded_query(text: &str) -> String {
    let mut result = String::new();
    for grapheme in text.graphemes(true) {
        if grapheme.len() > QUERY_BYTES {
            break;
        }
        let clean: String = grapheme
            .chars()
            .filter_map(|c| {
                if matches!(c, '\n' | '\r' | '\t') {
                    Some(' ')
                } else if c.is_control() {
                    None
                } else {
                    Some(c)
                }
            })
            .collect();
        if result.len().saturating_add(clean.len()) > QUERY_BYTES {
            break;
        }
        result.push_str(&clean);
    }
    result
}
fn display_text(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}
