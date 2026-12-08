//! Device-view state only. No execution authority or canonical project writes.
use crate::features::session::OwnerIdentity;
use crate::{features::draft::Edit, models::AppState};
#[cfg(test)]
use kanto_contracts::identity::SessionBinding;
use kanto_contracts::{runs::workers::Worker, tools::project::BackgroundJob};

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Scope {
    pub runtime_id: String,
    pub principal_id: String,
    pub chat_id: i64,
    pub project_directory_id: Option<String>,
    /// Mounted view identity is never restored from a cosmetic layout record.
    #[serde(skip)]
    pub owner: Option<u64>,
}
impl Scope {
    pub(crate) fn capture(app: &AppState) -> Option<Self> {
        let binding = app
            .auth
            .owner_identity()
            .filter(|binding| binding.is_valid())?;
        Some(Self {
            runtime_id: binding.runtime_id.clone(),
            principal_id: binding.principal_id.clone(),
            chat_id: app.chat.selected_chat as i64,
            project_directory_id: app.projects.selected_id.clone(),
            owner: crate::features::chat_sessions::active_owner(app),
        })
    }
    pub(crate) fn current(&self, app: &AppState) -> bool {
        Self::capture(app).as_ref() == Some(self)
    }
    pub(super) fn labels_match(&self, other: &Self) -> bool {
        self.runtime_id == other.runtime_id
            && self.principal_id == other.principal_id
            && self.chat_id == other.chat_id
            && self.project_directory_id == other.project_directory_id
    }
}

/// Labels can return in A -> B -> A. A request must also match the captured
/// session and edit identities; retained view state is not a reply permit.
#[derive(Clone, PartialEq)]
pub(super) struct Stamp {
    scope: Option<Scope>,
    binding: Option<OwnerIdentity>,
    account: Edit,
    runtime: Edit,
    chat_epoch: u64,
}
impl Stamp {
    pub(super) fn capture(app: &AppState) -> Self {
        Self {
            scope: Scope::capture(app),
            binding: app.auth.owner_identity(),
            account: app.auth.selection_epoch.clone(),
            runtime: app.runtime.selection_epoch.clone(),
            chat_epoch: app.chat.attachment_epoch,
        }
    }
    pub(super) fn current(&self, app: &AppState) -> bool {
        *self == Self::capture(app)
    }
}

/// What a workspace tab shows. A Terminal tab starts its shell when first shown; nothing invents
/// a file; Terminal and Editor need an explicitly captured project context.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Tool {
    Terminal,
    Subagents,
    Browser,
    Editor,
    /// The chat's own desktop, started on demand.
    Desktop,
    /// A bot chat's lists of its place: the chats it opened, its projects, its schedules.
    Chats,
    Projects,
    Activity,
}
impl Tool {
    pub(crate) const ALL: [Self; 5] = [
        Self::Browser,
        Self::Terminal,
        Self::Editor,
        Self::Desktop,
        Self::Subagents,
    ];
    /// What a bot chat's + menu adds after the tools, past a divider.
    pub(crate) const PLACES: [Self; 3] = [Self::Chats, Self::Projects, Self::Activity];
    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Subagents => "Subagents",
            Self::Browser => "Browser",
            Self::Editor => "Editor",
            Self::Desktop => "Desktop",
            Self::Chats => "Chats",
            Self::Projects => "Projects",
            Self::Activity => "Activity",
        }
    }
    /// One of a bot's list tabs.
    pub(crate) fn place(self) -> bool {
        Self::PLACES.contains(&self)
    }
    /// Terminal shells, editors and browser pages each open in their own tab.
    pub(crate) fn repeats(self) -> bool {
        matches!(self, Self::Terminal | Self::Editor | Self::Browser)
    }
}

/// The window width from which a chat's panel opens on its tabs by itself.
pub(crate) const AUTO_OPEN_WIDTH: f64 = 1200.0;

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tab {
    /// Never reused within a pane: terminal sessions and editor views are
    /// keyed by it, so a new tab cannot pick up a closed tab's state.
    pub id: u64,
    pub tool: Tool,
    /// "Terminal 2"; the lowest number no open tab of the tool uses.
    pub number: u32,
    /// A tool mounts when its tab is first shown, so a restored layout starts nothing.
    pub visited: bool,
    pub browser: super::web_tabs::Page,
    pub(crate) page_text: Option<PageDraft>,
}
impl Tab {
    pub(crate) fn label(&self) -> String {
        if self.tool == Tool::Browser {
            return self.browser.label();
        }
        if self.number > 1 {
            format!("{} {}", self.tool.label(), self.number)
        } else {
            self.tool.label().into()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PageDraft {
    pub target: super::web_tabs::Binding,
    pub url: String,
    pub text: String,
}

#[derive(Clone, PartialEq)]
pub(super) enum VisibleTab {
    Tool(u64),
    Worker(String),
    /// A background command's output, by job id.
    Command(String),
}

#[derive(Clone, PartialEq)]
pub(crate) struct Entry {
    pub id: u64,
    pub scope: Scope,
    pub open: bool,
    pub tabs: Vec<Tab>,
    /// Id of the selected tab.
    pub active: u64,
    pub(super) worker: Option<Worker>,
    pub(super) worker_tabs: Vec<Worker>,
    pub(super) phone_worker: Option<Worker>,
    /// Background commands opened from the agent bar; closing one never stops it.
    pub(super) command_tabs: Vec<BackgroundJob>,
    /// The command tab shown, by job id.
    pub(super) command: Option<String>,
    next_tab: u64,
    /// Unclamped user preference. A temporary narrow viewport cannot erase it.
    pub width: Option<f64>,
    /// Last completed resize, excluding a captured drag preview.
    pub committed_width: Option<f64>,
    pub layout_revision: u64,
    pub browser_closed: Vec<super::web_tabs::Binding>,
    pub browser_sessions: Vec<super::web_tabs::Session>,
    /// The Terminal tab shown last. The terminal below the Editor is this one.
    pub last_terminal: Option<u64>,
    /// The last Terminal tab is shown below the Editor.
    pub terminal_below: bool,
    /// Opening or closing the panel yourself is remembered; until then it opens on its tabs.
    pub chosen: Option<bool>,
    /// The shell asked for the + menu (the New tab shortcut).
    pub new_menu: bool,
    /// In a group bot chat: whose place the list tabs show, once you pick a face.
    pub who: Option<String>,
}
impl Entry {
    fn new(id: u64, scope: Scope) -> Self {
        Self {
            id,
            scope,
            open: false,
            tabs: Vec::new(),
            active: 0,
            worker: None,
            worker_tabs: Vec::new(),
            phone_worker: None,
            command_tabs: Vec::new(),
            command: None,
            next_tab: 0,
            width: None,
            committed_width: None,
            layout_revision: 0,
            browser_closed: Vec::new(),
            browser_sessions: Vec::new(),
            last_terminal: None,
            terminal_below: false,
            chosen: None,
            new_menu: false,
            who: None,
        }
    }
    pub(crate) fn tab(&self, id: u64) -> Option<&Tab> {
        self.tabs.iter().find(|tab| tab.id == id)
    }
    /// The selected tab's tool; `None` while the panel has no tabs.
    pub(crate) fn tool(&self) -> Option<Tool> {
        self.tab(self.active).map(|tab| tab.tool)
    }
    /// The Terminal tab shown last, else the first one.
    pub(crate) fn terminal_tab(&self) -> Option<u64> {
        self.last_terminal
            .filter(|id| self.tab(*id).is_some_and(|tab| tab.tool == Tool::Terminal))
            .or_else(|| {
                self.tabs
                    .iter()
                    .find(|tab| tab.tool == Tool::Terminal)
                    .map(|tab| tab.id)
            })
    }
    /// The Terminal tab on screen: the selected one, or the one shown below the Editor.
    pub(crate) fn shown_terminal(&self) -> Option<u64> {
        match self.tool() {
            Some(Tool::Terminal) => Some(self.active),
            Some(Tool::Editor) if self.terminal_below => self.terminal_tab(),
            _ => None,
        }
    }
    /// Shows the last Terminal tab below the Editor, opening one when there is none.
    pub(crate) fn show_terminal_below(&mut self) -> u64 {
        let id = self
            .terminal_tab()
            .unwrap_or_else(|| self.push(Tool::Terminal));
        if let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) {
            tab.visited = true;
        }
        self.last_terminal = Some(id);
        self.terminal_below = true;
        id
    }
    pub(super) fn cosmetic(&self) -> bool {
        self.scope.owner.is_none()
            && !self.open
            && self.untouched()
            && !self.keeps_browser()
            && !self.has_page_text()
            && self.worker_tabs.is_empty()
            && self.command_tabs.is_empty()
    }
    pub(super) fn has_page_text(&self) -> bool {
        self.tabs.iter().any(|tab| tab.page_text.is_some())
    }
    pub(super) fn untouched(&self) -> bool {
        !self.tabs.iter().any(|tab| tab.visited)
    }
    pub(crate) fn select(&mut self, id: u64) {
        let Some(tab) = self.tabs.iter_mut().find(|tab| tab.id == id) else {
            return;
        };
        tab.visited = true;
        if tab.tool == Tool::Terminal {
            self.last_terminal = Some(id);
        }
        self.active = id;
        self.worker = None;
        self.command = None;
    }
    fn tab_for(&mut self, tool: Tool) -> Tab {
        let id = self.next_tab;
        self.next_tab = id.checked_add(1).expect("workspace tab identity exhausted");
        let number = (1..)
            .find(|n| !self.tabs.iter().any(|t| t.tool == tool && t.number == *n))
            .unwrap();
        Tab {
            id,
            tool,
            number,
            visited: false,
            browser: Default::default(),
            page_text: None,
        }
    }
    /// Append a tool tab without selecting it. Also used to restore a layout.
    pub(super) fn push(&mut self, tool: Tool) -> u64 {
        let tab = self.tab_for(tool);
        let id = tab.id;
        self.tabs.push(tab);
        id
    }
    pub(super) fn visible_tabs(&self) -> Vec<VisibleTab> {
        self.tabs
            .iter()
            .map(|tab| VisibleTab::Tool(tab.id))
            .chain(
                self.worker_tabs
                    .iter()
                    .map(|worker| VisibleTab::Worker(worker.run_id.clone())),
            )
            .chain(
                self.command_tabs
                    .iter()
                    .map(|job| VisibleTab::Command(job.id.clone())),
            )
            .collect()
    }
    pub(super) fn selected_tab(&self) -> VisibleTab {
        if let Some(job) = self.shown_command() {
            return VisibleTab::Command(job.id.clone());
        }
        self.desktop_worker()
            .map_or(VisibleTab::Tool(self.active), |worker| {
                VisibleTab::Worker(worker.run_id.clone())
            })
    }
    pub(super) fn select_visible(&mut self, tab: &VisibleTab) {
        match tab {
            VisibleTab::Tool(id) => self.select(*id),
            VisibleTab::Worker(run) => {
                if let Some(worker) = self.worker_tabs.iter().find(|tab| tab.run_id == *run) {
                    self.worker = Some(worker.clone());
                    self.command = None;
                }
            }
            VisibleTab::Command(id) => {
                if self.command_tabs.iter().any(|job| job.id == *id) {
                    self.command = Some(id.clone());
                    self.worker = None;
                }
            }
        }
    }
    /// The command tab on screen.
    pub(super) fn shown_command(&self) -> Option<&BackgroundJob> {
        let id = self.command.as_ref()?;
        self.command_tabs.iter().find(|job| job.id == *id)
    }
    /// Opens a command's output in its tab (one per command) and shows it.
    pub(super) fn open_command(&mut self, job: BackgroundJob) {
        self.command = Some(job.id.clone());
        self.worker = None;
        if !self.command_tabs.iter().any(|tab| tab.id == job.id) {
            self.command_tabs.push(job);
        }
    }
    /// Closes a command's tab; the command keeps running.
    pub(super) fn close_command(&mut self, id: &str) -> bool {
        let Some(index) = self.command_tabs.iter().position(|job| job.id == id) else {
            return false;
        };
        self.command_tabs.remove(index);
        if self.command.as_deref() == Some(id) {
            self.command = None;
        }
        true
    }
    pub(super) fn close_worker(&mut self, run: &str) -> bool {
        let Some(index) = self
            .worker_tabs
            .iter()
            .position(|worker| worker.run_id == run)
        else {
            return false;
        };
        self.worker_tabs.remove(index);
        if self
            .worker
            .as_ref()
            .is_some_and(|worker| worker.run_id == run)
        {
            self.worker = None;
        }
        true
    }
    pub(super) fn desktop_worker(&self) -> Option<&Worker> {
        self.worker.as_ref().filter(|worker| {
            self.worker_tabs
                .iter()
                .any(|tab| tab.run_id == worker.run_id)
        })
    }
    pub(super) fn open_worker(&mut self, worker: Worker, phone: bool) -> bool {
        if phone {
            let list = self
                .tabs
                .iter()
                .find(|tab| tab.tool == Tool::Subagents)
                .map(|tab| tab.id);
            let Some(tab) = list.or_else(|| self.add(Tool::Subagents)) else {
                return false;
            };
            self.select(tab);
            self.phone_worker = Some(worker);
            return true;
        }
        self.worker = Some(worker.clone());
        if let Some(existing) = self
            .worker_tabs
            .iter_mut()
            .find(|tab| tab.run_id == worker.run_id)
        {
            *existing = worker;
        } else {
            self.worker_tabs.push(worker);
        }
        true
    }
    /// The runtime keeps a bounded set of browser pages; nothing else limits tabs.
    pub(super) fn add_blocker(&self, tool: Tool) -> Option<&'static str> {
        (tool == Tool::Browser
            && self.tabs.iter().filter(|tab| tab.tool == tool).count()
                >= kanto_contracts::browser::MAX_TABS)
            .then_some("Close a browser tab first")
    }
    /// Open a tool in a new tab (Subagents: its one tab) and select it.
    pub(crate) fn add(&mut self, tool: Tool) -> Option<u64> {
        if self.add_blocker(tool).is_some() {
            return None;
        }
        let existing = (!tool.repeats())
            .then(|| self.tabs.iter().find(|tab| tab.tool == tool))
            .flatten()
            .map(|tab| tab.id);
        let id = existing.unwrap_or_else(|| self.push(tool));
        self.select(id);
        Some(id)
    }
    /// Remove a tab and select its neighbour. The last tab closes the panel.
    pub(crate) fn close_tab(&mut self, id: u64) -> Option<Tab> {
        let index = self
            .tabs
            .iter()
            .position(|tab| tab.id == id && tab.page_text.is_none())?;
        // Closing the terminal shown below the Editor puts the Editor back to full height.
        if self.terminal_tab() == Some(id) {
            self.terminal_below = false;
        }
        let removed = self.tabs.remove(index);
        if removed.tool == Tool::Subagents {
            self.phone_worker = None;
        }
        if let Some(binding) = &removed.browser.binding {
            self.browser_closed.push(binding.clone());
        }
        if self.last_terminal == Some(id) {
            self.last_terminal = None;
        }
        if self.tabs.is_empty() {
            self.active = 0;
            self.worker = None;
            self.terminal_below = false;
            if self.worker_tabs.is_empty() && self.command_tabs.is_empty() {
                self.open = false;
                self.chosen = Some(false);
            }
        } else if self.active == id {
            let next = self.tabs[index.min(self.tabs.len() - 1)].id;
            let worker = self.worker.take();
            let command = self.command.take();
            self.select(next);
            self.worker = worker;
            self.command = command;
        }
        Some(removed)
    }
}

/// Mounted for this application session, not restored as open on reload.
/// Only detached cosmetic layouts are evicted here; tool owners may hold dirty buffers.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct State {
    pub entries: Vec<Entry>,
    next: u64,
    pub layout_revision: u64,
}
impl State {
    pub(crate) fn get(&self, scope: &Scope) -> Option<&Entry> {
        self.entries
            .iter()
            .find(|entry| entry.scope == *scope)
            .or_else(|| {
                self.entries
                    .iter()
                    .find(|entry| entry.cosmetic() && entry.scope.labels_match(scope))
            })
    }
    pub(crate) fn get_mut(&mut self, scope: &Scope) -> Option<&mut Entry> {
        let index = self
            .entries
            .iter()
            .position(|entry| entry.scope == *scope)
            .or_else(|| {
                self.entries
                    .iter()
                    .position(|entry| entry.cosmetic() && entry.scope.labels_match(scope))
            })?;
        self.entries.get_mut(index)
    }
    pub(crate) fn id(&self, scope: &Scope) -> u64 {
        self.get(scope).map(|entry| entry.id).unwrap_or(self.next)
    }
    pub(super) fn ensure(&mut self, scope: Scope) -> &mut Entry {
        if self.get(&scope).is_none() {
            let id = self.next;
            self.next = self
                .next
                .checked_add(1)
                .expect("workspace view identity exhausted");
            self.entries.push(Entry::new(id, scope.clone()));
        }
        let entry = self.get_mut(&scope).unwrap();
        // Only untouched closed cosmetic layouts may adopt a fresh numeric owner.
        entry.scope = scope;
        entry
    }
    pub(crate) fn chat_has_page_text(&self, runtime: &str, principal: &str, chat: i64) -> bool {
        self.entries.iter().any(|entry| {
            entry.scope.runtime_id == runtime
                && entry.scope.principal_id == principal
                && entry.scope.chat_id == chat
                && entry.has_page_text()
        })
    }
    pub(crate) fn retains_tools(&self, owner: u64) -> bool {
        self.entries.iter().any(|entry| {
            entry.scope.owner == Some(owner)
                && (!entry.untouched()
                    || entry.keeps_browser()
                    || entry.has_page_text()
                    || !entry.worker_tabs.is_empty()
                    || !entry.command_tabs.is_empty())
        })
    }
    pub(crate) fn forget_owners(&mut self, owners: &[u64]) {
        if owners.is_empty() {
            return;
        }
        // Reclamation already checked for retained tools. Keep only durable
        // chat layouts, without any uncommitted width preview.
        self.entries.retain_mut(|entry| {
            if entry
                .scope
                .owner
                .is_none_or(|owner| !owners.contains(&owner))
            {
                return true;
            }
            if entry.scope.chat_id <= 0 {
                return false;
            }
            if entry.tabs.is_empty() && entry.committed_width.is_none() {
                return false;
            }
            if entry.tab(entry.active).is_none() {
                entry.active = entry.tabs.first().map_or(0, |tab| tab.id);
            }
            entry.scope.owner = None;
            entry.open = false;
            entry.width = entry.committed_width;
            true
        });
        self.trim_cosmetic_layouts();
    }

    pub(super) fn trim_cosmetic_layouts(&mut self) {
        let mut layouts: Vec<_> = self
            .entries
            .iter()
            .filter(|entry| entry.cosmetic())
            .map(|entry| (entry.layout_revision, entry.id))
            .collect();
        layouts.sort_unstable();
        let expired = &layouts[..layouts
            .len()
            .saturating_sub(super::preferences::MAX_ENTRIES)];
        self.entries
            .retain(|entry| !expired.contains(&(entry.layout_revision, entry.id)));
    }
    pub(super) fn changed(&mut self, scope: &Scope) {
        self.layout_revision = self
            .layout_revision
            .checked_add(1)
            .expect("workspace layout revision exhausted");
        let revision = self.layout_revision;
        if let Some(entry) = self.get_mut(scope) {
            entry.layout_revision = revision;
        }
    }
    pub(crate) fn toggle(&mut self, scope: Scope) {
        if self.get(&scope).is_some_and(|entry| entry.open) {
            self.close(&scope);
        } else {
            self.reveal(&scope);
        }
    }
    /// Opens the panel on its selected tab; with no tabs it lists what to open.
    pub(super) fn reveal(&mut self, scope: &Scope) {
        let entry = self.ensure(scope.clone());
        entry.chosen = Some(true);
        if entry.open {
            return;
        }
        entry.open = true;
        let id = entry
            .tab(entry.active)
            .or(entry.tabs.first())
            .map(|tab| tab.id);
        if let (Some(id), None) = (id, &entry.worker) {
            entry.select(id);
        }
        self.changed(scope);
    }
    /// Each time a desktop chat with tabs is shown, its panel is as you left it;
    /// before you chose, it opens on its tabs when the window is wide enough.
    pub(super) fn settle(&mut self, scope: &Scope, window_width: f64) {
        let Some(entry) = self.get_mut(scope) else {
            return;
        };
        let open = entry
            .chosen
            .unwrap_or(!entry.tabs.is_empty() && window_width >= AUTO_OPEN_WIDTH);
        if !open {
            entry.open = false;
        } else if !entry.open {
            entry.open = true;
            let id = entry
                .tab(entry.active)
                .or(entry.tabs.first())
                .map(|tab| tab.id);
            if let (Some(id), None) = (id, &entry.worker) {
                entry.select(id);
            }
        }
    }
    pub(super) fn select(&mut self, scope: &Scope, tab: u64) {
        if let Some(entry) = self.get_mut(scope) {
            entry.select(tab);
            self.changed(scope);
        }
    }
    pub(crate) fn add(&mut self, scope: &Scope, tool: Tool) -> Option<u64> {
        let id = self.get_mut(scope)?.add(tool)?;
        self.changed(scope);
        Some(id)
    }
    pub(super) fn close_tab(&mut self, scope: &Scope, tab: u64) -> Option<Tab> {
        let removed = self.get_mut(scope)?.close_tab(tab);
        self.changed(scope);
        removed
    }
    pub(super) fn commit_width(&mut self, scope: &Scope, width: Option<f64>) {
        if let Some(entry) = self.get_mut(scope) {
            entry.width = width;
            entry.committed_width = width;
            self.changed(scope);
        }
    }
    pub(crate) fn close(&mut self, scope: &Scope) {
        if let Some(entry) = self.get_mut(scope) {
            entry.open = false;
            entry.chosen = Some(false);
        }
        self.changed(scope);
    }
    /// Matching backend admission can materialize the one unsent chat and/or
    /// resolve its unassigned project. Keep the mounted pane's numeric owner.
    /// A manual pin, existing destination or another principal is never merged.
    pub(crate) fn accepted(&mut self, old: &Scope, new: Scope) -> bool {
        if old == &new {
            return self.get(old).is_some();
        }
        if old.runtime_id != new.runtime_id
            || old.principal_id != new.principal_id
            || old.owner != new.owner
            || new.chat_id <= 0
            || (old.chat_id != 0 && old.chat_id != new.chat_id)
            || (old.project_directory_id.is_some()
                && old.project_directory_id != new.project_directory_id)
            || self.get(&new).is_some()
        {
            return false;
        }
        let Some(entry) = self.get_mut(old) else {
            return false;
        };
        entry.scope = new.clone();
        self.changed(&new);
        true
    }
}

pub(crate) fn blocked(app: &AppState) -> bool {
    app.chat.loading_chat
        || app.chat.draft_activity.composing
        || app.ui.active_modal.is_some()
        || app.runtime.picker.is_some()
        || app.ui.sidebar_open
}

#[cfg(test)]
mod tests {
    use super::*;
    fn app() -> AppState {
        let mut app = AppState::default();
        app.auth.binding = Some(SessionBinding {
            runtime_id: "a".repeat(32),
            principal_id: "owner".into(),
            session_id: "b".repeat(64),
        });
        app.chat.selected_chat = 7;
        app
    }
    #[test]
    fn explicit_toggle_retains_tabs_width_visits_and_never_opens_on_reload() {
        let scope = Scope::capture(&app()).unwrap();
        let mut state = State::default();
        assert!(state.get(&scope).is_none());
        state.toggle(scope.clone());
        let entry = state.get_mut(&scope).unwrap();
        assert!(entry.open);
        assert!(entry.tabs.is_empty(), "an empty panel lists what to open");
        assert_eq!(entry.tool(), None);
        let browser = entry.add(Tool::Browser).unwrap();
        assert_eq!(entry.tabs.len(), 1);
        entry.width = Some(712.0);
        let subagents = entry.add(Tool::Subagents).unwrap();
        state.close(&scope);
        state.toggle(scope.clone());
        let entry = state.get(&scope).unwrap();
        assert!(entry.open);
        assert_eq!(entry.tool(), Some(Tool::Subagents));
        assert_eq!(entry.width, Some(712.0));
        assert!(entry.tab(browser).unwrap().visited);
        assert!(entry.tab(subagents).unwrap().visited);
        assert!(!entry.tabs.iter().any(|tab| tab.tool == Tool::Terminal));
        assert!(
            State::default().entries.is_empty(),
            "reload has no auto-open state"
        );
    }
    #[test]
    fn a_wide_window_opens_a_chat_on_its_tabs_until_you_choose() {
        let scope = Scope::capture(&app()).unwrap();
        let mut state = State::default();
        state.ensure(scope.clone()).push(Tool::Editor);
        state.settle(&scope, AUTO_OPEN_WIDTH - 1.0);
        assert!(
            !state.get(&scope).unwrap().open,
            "a narrow window stays on the chat"
        );
        state.settle(&scope, AUTO_OPEN_WIDTH);
        let entry = state.get(&scope).unwrap();
        assert!(entry.open);
        assert!(
            entry.tab(entry.active).unwrap().visited,
            "an open panel is never blank"
        );
        state.settle(&scope, AUTO_OPEN_WIDTH - 1.0);
        assert!(
            !state.get(&scope).unwrap().open,
            "shown again in a narrow window, it waits"
        );
        state.reveal(&scope);
        state.settle(&scope, AUTO_OPEN_WIDTH - 1.0);
        assert!(
            state.get(&scope).unwrap().open,
            "opening it yourself keeps it open"
        );
        state.close(&scope);
        state.settle(&scope, 1600.0);
        assert!(
            !state.get(&scope).unwrap().open,
            "closing it yourself keeps it closed"
        );

        let other = Scope {
            chat_id: 8,
            ..scope.clone()
        };
        state.ensure(other.clone());
        state.settle(&other, 1600.0);
        assert!(
            !state.get(&other).unwrap().open,
            "a chat without tabs stays closed"
        );
    }
    #[test]
    fn the_terminal_below_the_editor_is_the_last_terminal_shown() {
        let scope = Scope::capture(&app()).unwrap();
        let mut state = State::default();
        state.toggle(scope.clone());
        let entry = state.get_mut(&scope).unwrap();
        let editor = entry.add(Tool::Editor).unwrap();
        let first = entry.show_terminal_below();
        assert_eq!(
            entry.tab(first).unwrap().tool,
            Tool::Terminal,
            "one opens when there is none"
        );
        assert_eq!(entry.active, editor);
        assert_eq!(entry.shown_terminal(), Some(first));
        let second = entry.add(Tool::Terminal).unwrap();
        entry.select(editor);
        assert_eq!(
            entry.shown_terminal(),
            Some(second),
            "the terminal used last moves below"
        );
        // Closing the terminal shown below hides the terminal below, as in the mock.
        entry.close_tab(second);
        assert!(!entry.terminal_below);
        assert_eq!(entry.shown_terminal(), None);
        assert_eq!(
            entry.show_terminal_below(),
            first,
            "the one left moves below"
        );
        assert_eq!(entry.shown_terminal(), Some(first));
    }
    #[test]
    fn a_command_tab_covers_the_tools_and_closing_it_keeps_them() {
        let scope = Scope::capture(&app()).unwrap();
        let mut state = State::default();
        state.toggle(scope.clone());
        let entry = state.get_mut(&scope).unwrap();
        let terminal = entry.add(Tool::Terminal).unwrap();
        let job = BackgroundJob {
            id: format!("job-{}", "c".repeat(32)),
            chat_id: 7,
            started_by_run_id: "run".into(),
            command: "cargo test".into(),
            cwd: "/work".into(),
            notify: Default::default(),
            status: "running".into(),
            exit_code: None,
            started_at: 1,
            ended_at: None,
        };
        entry.open_command(job.clone());
        entry.open_command(job.clone());
        assert_eq!(entry.command_tabs.len(), 1, "one tab per command");
        assert!(entry.selected_tab() == VisibleTab::Command(job.id.clone()));
        entry.select(terminal);
        assert!(entry.shown_command().is_none());
        entry.select_visible(&VisibleTab::Command(job.id.clone()));
        assert_eq!(entry.shown_command(), Some(&job));
        // The last tool tab goes; the command tab keeps the panel open.
        entry.close_tab(terminal);
        assert!(entry.open);
        assert!(entry.close_command(&job.id));
        assert!(entry.command_tabs.is_empty() && entry.shown_command().is_none());
        assert!(!entry.close_command(&job.id));
    }
    #[test]
    fn terminal_editor_and_browser_open_in_many_tabs_and_subagents_in_one() {
        let scope = Scope::capture(&app()).unwrap();
        let mut state = State::default();
        state.toggle(scope.clone());
        let entry = state.get_mut(&scope).unwrap();
        let one = entry.add(Tool::Terminal).unwrap();
        let two = entry.add(Tool::Terminal).unwrap();
        let browser = entry.add(Tool::Browser).unwrap();
        let subagents = entry.add(Tool::Subagents).unwrap();
        assert_eq!(entry.add(Tool::Subagents), Some(subagents));
        let editor = entry.add(Tool::Editor).unwrap();
        let editor_two = entry.add(Tool::Editor).unwrap();
        assert_ne!(editor, editor_two);
        let labels: Vec<_> = entry.tabs.iter().map(Tab::label).collect();
        assert_eq!(
            labels,
            [
                "Terminal",
                "Terminal 2",
                "Browser",
                "Subagents",
                "Editor",
                "Editor 2"
            ]
        );
        // Closing selects the neighbour. A new tab reuses the free number, not the id.
        entry.select(two);
        assert_eq!(entry.close_tab(two).unwrap().id, two);
        assert_eq!(entry.active, browser);
        let three = entry.add(Tool::Terminal).unwrap();
        assert_ne!(three, two);
        assert_eq!(entry.tab(three).unwrap().label(), "Terminal 2");
        assert_eq!(entry.tab(one).unwrap().label(), "Terminal");
        while entry.tabs.len() < 40 {
            entry.add(Tool::Terminal).unwrap();
        }
        assert!(entry.add(Tool::Editor).is_some(), "tabs have no cap");
        for id in entry.tabs.iter().map(|tab| tab.id).collect::<Vec<_>>() {
            entry.close_tab(id);
        }
        assert!(entry.tabs.is_empty());
        assert!(!entry.open, "closing the last tab closes the panel");
        assert_eq!(entry.chosen, Some(false));
        assert_eq!(entry.tool(), None);
    }
    #[test]
    fn matching_materialization_keeps_the_pane_owner_and_never_merges_other_scopes() {
        let mut app = app();
        app.chat.selected_chat = 0;
        let old = Scope::capture(&app).unwrap();
        let mut state = State::default();
        state.toggle(old.clone());
        state.get_mut(&old).unwrap().width = Some(712.0);
        let id = state.get(&old).unwrap().id;
        app.chat.selected_chat = 19;
        app.projects.selected_id = Some("resolved-grant".into());
        let new = Scope::capture(&app).unwrap();
        let mut wrong = new.clone();
        wrong.principal_id = "other".into();
        assert!(!state.accepted(&old, wrong));
        assert!(state.accepted(&old, new.clone()));
        assert!(state.get(&old).is_none());
        assert_eq!(state.get(&new).unwrap().id, id);
        assert_eq!(state.get(&new).unwrap().width, Some(712.0));
        assert!(state.get(&new).unwrap().open);
        assert!(!state.accepted(
            &new,
            Scope {
                project_directory_id: Some("different-pin".into()),
                ..new.clone()
            }
        ));
        state.toggle(old.clone());
        assert!(
            !state.accepted(&old, new),
            "existing pane identities are never overwritten"
        );
    }
    #[test]
    fn retention_is_separate_for_chat_machine_principal_and_project() {
        let mut app = app();
        let original = Scope::capture(&app).unwrap();
        let mut state = State::default();
        state.toggle(original.clone());
        state.get_mut(&original).unwrap().width = Some(680.0);
        let mut scopes = vec![original.clone()];
        app.chat.selected_chat += 1;
        scopes.push(Scope::capture(&app).unwrap());
        app.auth.binding.as_mut().unwrap().runtime_id = "c".repeat(32);
        scopes.push(Scope::capture(&app).unwrap());
        app.auth.binding.as_mut().unwrap().principal_id = "other".into();
        scopes.push(Scope::capture(&app).unwrap());
        app.projects.selected_id = Some("grant".into());
        scopes.push(Scope::capture(&app).unwrap());
        for scope in scopes.iter().skip(1) {
            assert!(state.get(scope).is_none());
            state.toggle(scope.clone());
            assert_eq!(state.get(scope).unwrap().width, None);
        }
        assert_eq!(state.entries.len(), 5);
        assert_eq!(state.get(&original).unwrap().width, Some(680.0));
    }
    #[test]
    fn a_b_a_and_reauthentication_reject_old_replies_not_retained_views() {
        let mut app = app();
        let scope = Scope::capture(&app).unwrap();
        let stamp = Stamp::capture(&app);
        app.chat.selected_chat = 8;
        app.chat.attachment_epoch += 1;
        assert!(!stamp.current(&app));
        app.chat.selected_chat = 7;
        assert!(scope.current(&app));
        assert!(!stamp.current(&app));
        let stamp = Stamp::capture(&app);
        app.runtime.selection_epoch = Edit::default();
        assert!(!stamp.current(&app));
        let stamp = Stamp::capture(&app);
        app.auth.binding.as_mut().unwrap().session_id = "d".repeat(64);
        assert!(scope.current(&app));
        assert!(!stamp.current(&app));
        app.auth.binding = None;
        assert!(!scope.current(&app));
    }
}
