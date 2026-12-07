//! Root application state composition.
//!
//! `AppState` is the coordination root: session identity, navigation and shared
//! chrome. Feature-owned state lives beside its feature (conversations,
//! projects, agents, bots, providers, extensions, settings); behavior that
//! mutates those stores lives in the owning feature module. Hot in-flight
//! streaming text stays in `features::live_run::LiveRun`.
use crate::features::agents::state::AgentStore;
use crate::features::bots::state::BotStore;
use crate::features::conversations::state::ChatState;
use crate::features::projects::state::ProjectState;
use crate::features::provider_catalog::state::{
    AuthStore, PersistedRuntimeSelection, RuntimeState,
};

#[derive(Clone, PartialEq)]
pub(crate) struct AppState {
    pub(crate) configuration: Option<kanto_contracts::configuration::Configuration>,
    pub(crate) machine_name: String,
    pub(crate) attachment_state: crate::features::attachments::State,
    pub(crate) configuration_pending: bool,
    pub(crate) configuration_edit: crate::features::draft::Activity,
    pub(crate) configuration_status: String,
    pub(crate) persisted_selection: PersistedRuntimeSelection,
    pub(crate) account_catalogs: std::collections::BTreeMap<
        (String, String),
        kanto_contracts::providers::catalog::AccountCatalog,
    >,
    pub(crate) chat: ChatState,
    pub(crate) subagent_view: std::collections::HashMap<usize, usize>,
    pub(crate) chat_sessions: crate::features::chat_sessions::State,
    pub(crate) projects: ProjectState,
    pub(crate) agents: AgentStore,
    pub(crate) bots: BotStore,
    pub(crate) runtime: RuntimeState,
    pub(crate) empty_runtime:
        Option<kanto_contracts::conversations::sessions::DefaultRuntimeSelection>,
    pub(crate) default_runtime_edit: crate::features::draft::Edit,
    pub(crate) preferences: kanto_contracts::configuration::AppPreferences,
    pub(crate) auth: AuthStore,
    pub(crate) settings: crate::features::configuration::state::SettingsState,
    pub(crate) ui: UiState,
    pub(crate) workspace: crate::features::workspace::State,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            configuration: None,
            machine_name: String::new(),
            attachment_state: Default::default(),
            configuration_pending: false,
            configuration_edit: Default::default(),
            configuration_status: String::new(),
            persisted_selection: PersistedRuntimeSelection::Loading,
            account_catalogs: std::collections::BTreeMap::new(),
            chat: ChatState::default(),
            chat_sessions: Default::default(),
            subagent_view: Default::default(),
            projects: ProjectState::default(),
            agents: AgentStore::default(),
            bots: BotStore::default(),
            runtime: RuntimeState::default(),
            empty_runtime: None,
            default_runtime_edit: Default::default(),
            preferences: kanto_contracts::configuration::AppPreferences::default(),
            auth: AuthStore::default(),
            settings: Default::default(),
            ui: UiState::default(),
            workspace: Default::default(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum SidebarMode {
    Bots,
    Projects,
    #[default]
    Chats,
}

impl SidebarMode {
    pub(crate) const ALL: [SidebarMode; 3] = [Self::Bots, Self::Projects, Self::Chats];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Bots => "Bots",
            Self::Projects => "Projects",
            Self::Chats => "Chats",
        }
    }

    pub(crate) const fn index(self) -> usize {
        match self {
            Self::Bots => 0,
            Self::Projects => 1,
            Self::Chats => 2,
        }
    }
}

/// Root-owned chrome/navigation state. Feature state (composer behavior,
/// transcript tool view, provider picker, settings errors) belongs to its
/// feature module.
#[derive(Clone, PartialEq)]
pub(crate) struct UiState {
    pub(crate) bootstrap_loading: bool,
    pub(crate) active_modal: Option<ModalView>,
    pub(crate) project_selection_view: crate::features::draft::Edit,
    pub(crate) command_surface: Option<CommandSurface>,
    pub(crate) command_query: String,
    pub(crate) sidebar_open: bool,
    pub(crate) sidebar_mode: SidebarMode,
    pub(crate) desktop_sidebar_collapsed: bool,
    pub(crate) desktop_scheduled: bool,
    pub(crate) dashboard_tab: Option<crate::features::workspace::tabs::DashboardTab>,
    /// The Scheduled tab's place in the strip, while it is open.
    pub(crate) scheduled_tab: Option<usize>,
    pub(crate) developer_mode: bool,
    /// The one toast (wide) or top banner (phone) a failed action shows.
    pub(crate) notice: crate::features::notice::Notice,
    pub(crate) project_load_error: Option<String>,
    /// Bumped when a recovered draft is restored or discarded.
    pub(crate) recovered_revision: u64,
    /// Bumped when Media & voice is saved, so the mic reads it again.
    pub(crate) media_revision: u64,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            bootstrap_loading: false,
            active_modal: None,
            project_selection_view: Default::default(),
            command_surface: None,
            command_query: String::new(),
            sidebar_open: false,
            sidebar_mode: SidebarMode::default(),
            desktop_sidebar_collapsed: false,
            desktop_scheduled: false,
            dashboard_tab: None,
            scheduled_tab: None,
            developer_mode: false,
            notice: Default::default(),
            project_load_error: None,
            recovered_revision: 0,
            media_revision: 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CommandSurface {
    Palette,
    Shortcuts,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ModalView {
    CreateBot,
    Search,
    CreateProject,
    OpenDirectory,
    Settings,
    RecoveredDrafts,
}
