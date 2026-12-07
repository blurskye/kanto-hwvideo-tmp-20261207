//! The settings window: a rail of 23 pages in five groups beside the inset page panel, as the
//! desktop web draws it. App pages use this device; the others follow the chosen machine.

mod about;
mod agents;
pub(crate) mod appearance;
mod backup;
pub(crate) mod bot_place;
pub(crate) mod bots;
pub(crate) mod browser;
pub mod catalog;
mod chat_input;
mod connectors;
mod context_memory;
pub(crate) mod detail;
mod diagnostics;
mod editor_terminal;
mod extensions_mcp;
mod general;
pub(crate) mod hooks;
mod language_servers;
pub(crate) mod layout;
mod machines;
mod media;
pub(crate) mod modal;
mod model_rule;
mod models;
mod notifications;
mod permissions;
mod pick;
mod pools;
pub mod prefs;
mod projects;
mod prompt_stack;
mod prompts;
mod providers;
mod quota_usage;
pub(crate) mod schedules;
mod secret_spaces;
mod secrets;
mod secrets_editor;
pub(crate) mod setup;
mod shortcuts;
mod skills;
mod storage;

/// Allow the disposable screenshot build to exercise rejected actions. Release builds never
/// read either capture flag, even if both flags were set.
fn capture_settings_failures() -> bool {
    #[cfg(debug_assertions)]
    {
        option_env!("KANTO_BUILD_SETTINGS_FAILURE_CAPTURE").is_some()
            && std::env::var_os("KANTO_CAPTURE_SETTINGS_FAILURES").is_some()
    }
    #[cfg(not(debug_assertions))]
    {
        false
    }
}
#[cfg(test)]
mod tests;

use crate::composer::input::{InputEvent, TextInput};
use crate::icons;
use crate::live::{Live, MachineKey};
use crate::session::Session;
use crate::single_line::SingleLine;
use crate::theme::{px, Theme, RADIUS, RADIUS_PANEL, TEXT_BASE, TEXT_SMALL};
use about::AboutPage;
pub(crate) use about::PendingUpdate;
use agents::AgentsPage;
use backup::BackupPage;
use bots::BotsPage;
use catalog::{hits, Page, GROUPS};
use connectors::ConnectorsPage;
pub(crate) use connectors::TestMessages;
use context_memory::ContextMemoryPage;
use detail::{Trail, TrailEvent};
use diagnostics::DiagnosticsPage;
use editor_terminal::EditorTerminalPage;
use extensions_mcp::ExtensionsMcpPage;
use general::GeneralPage;
use gpui::{
    div, prelude::*, svg, AnyElement, ClickEvent, Context, Entity, EventEmitter, FocusHandle,
    Focusable, FontWeight, KeyDownEvent, Render, SharedString, Subscription, Window,
};
use hooks::{HooksPage, PendingHookTests};
use machines::{MachinesPage, OpenMachineSettings, ShowMachine};
use media::MediaPage;
use permissions::PermissionsPage;
use pools::PoolsPage;
use projects::{ProjectsEvent, ProjectsPage};
use prompt_stack::OpenPrompt;
use prompts::PromptsPage;
pub(crate) use providers::{provider_name, ProvidersPage};
use quota_usage::QuotaUsagePage;
use secrets::SecretsPage;
use shortcuts::ShortcutsPage;
pub(crate) use shortcuts::{resolve as resolve_shortcut, resolve_sequence, shortcut_label};
use skills::SkillsPage;
use storage::StoragePage;

/// The rail's width, beside the page panel.
const RAIL: f32 = 280.;
/// The one reading column every page shares, and the least room beside it.
pub(crate) const PAGE: f32 = 820.;
pub(crate) const PAGE_PAD: f32 = 40.;
/// The settings window over the app: at most 1200x880, 40px in from the window's edges (16px in a
/// window under 1000px wide).
const DIALOG_WIDTH: f32 = 1200.;
const DIALOG_HEIGHT: f32 = 880.;

/// The settings window's width and height for this window.
pub(crate) fn dialog_size(window: &Window) -> (f32, f32) {
    let viewport = window.viewport_size();
    let (width, height) = (viewport.width / px(1.), viewport.height / px(1.));
    let margin = if width < 1000. { 16. } else { 40. };
    (
        (width - 2. * margin).clamp(0., DIALOG_WIDTH),
        (height - 2. * margin).clamp(0., DIALOG_HEIGHT),
    )
}

/// What the settings window tells its owner.
pub enum SettingsEvent {
    /// The close button, Escape or a click outside the window.
    Close,
    /// A verified machine is ready to open.
    Machine(MachineKey),
    /// A machine was just paired: show it in the app.
    Open(MachineKey),
    /// "Add project": the sidebar's Add project palette, on this machine.
    NewProject,
    /// A project's chat, on this machine.
    OpenChat(i64),
    /// Scheduled on this machine, with one schedule open when it names one.
    Scheduled(Option<String>),
    /// A project was renamed or removed.
    ProjectsChanged,
    /// General › Startup › "Run setup again".
    RunSetup,
}

/// A dropdown Settings itself draws, on the Appearance and Notifications pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Menu {
    /// The header's machine picker.
    Machine,
    Scale,
    CodeSize,
    QuietFrom,
    QuietUntil,
}

/// The settings window and the page it shows.
pub struct Settings {
    session: Session,
    page: Page,
    page_opened: std::time::Instant,
    /// When the window last opened, for its entrance.
    shown_at: std::time::Instant,
    /// The page list's scroll, moved so the open page's row shows.
    nav_scroll: gpui::ScrollHandle,
    focus: FocusHandle,
    focus_pending: bool,
    /// The highlighted search result, moved with Up and Down.
    hit: usize,
    search: Entity<TextInput>,
    _search_changes: Subscription,
    trail: Entity<Trail>,
    _trail_changes: Subscription,
    pool_trail: Entity<Trail>,
    _pool_trail_changes: Subscription,
    _trail_navigation: Subscription,
    _pool_navigation: Subscription,
    /// The machines the header can switch between, and the one these pages read.
    machines: Option<(Entity<Live>, MachineKey, Subscription)>,
    leaving: Option<SettingsEvent>,
    general: Entity<GeneralPage>,
    agents: Entity<AgentsPage>,
    tools: Entity<PermissionsPage>,
    browser: Entity<browser::BrowserPage>,
    pools: Entity<PoolsPage>,
    usage: Entity<QuotaUsagePage>,
    context_memory: Entity<ContextMemoryPage>,
    editor_terminal: Entity<EditorTerminalPage>,
    skills_page: Entity<SkillsPage>,
    extensions_mcp: Entity<ExtensionsMcpPage>,
    bots_page: Entity<BotsPage>,
    prompts: Entity<PromptsPage>,
    _prompt_navigation: Vec<Subscription>,
    _bot_navigation: Vec<Subscription>,
    connectors_page: Entity<ConnectorsPage>,
    hooks_page: Entity<HooksPage>,
    machines_page: Entity<MachinesPage>,
    _machine_navigation: Vec<Subscription>,
    projects_page: Entity<ProjectsPage>,
    _project_navigation: Subscription,
    secrets_page: Entity<SecretsPage>,
    diagnostics_page: Entity<DiagnosticsPage>,
    storage_page: Entity<StoragePage>,
    media_page: Entity<MediaPage>,
    backup_page: Entity<BackupPage>,
    about_page: Entity<AboutPage>,
    providers: Entity<ProvidersPage>,
    shortcuts: Entity<ShortcutsPage>,
    models: Entity<models::ModelsPage>,
    menu: Option<Menu>,
    notification_request_pending: bool,
    background_upload: Option<gpui::Task<()>>,
    background_saving: bool,
    background_pending: Option<(appearance::background::Action, std::time::Instant)>,
}

impl EventEmitter<SettingsEvent> for Settings {}

impl Settings {
    pub(crate) fn new(
        session: Session,
        test_messages: Entity<TestMessages>,
        pending_update: PendingUpdate,
        hook_tests: Entity<PendingHookTests>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| TextInput::new(cx, "Search settings", false, false));
        let search_changes =
            cx.subscribe(&search, |this: &mut Self, input, event: &InputEvent, cx| {
                let query = input.read(cx).text().to_owned();
                let found = hits(&query);
                match event {
                    InputEvent::Changed => this.hit = 0,
                    InputEvent::Up | InputEvent::Down if !found.is_empty() => {
                        let step = if matches!(event, InputEvent::Down) {
                            1
                        } else {
                            found.len() - 1
                        };
                        this.hit = (this.hit + step) % found.len();
                    }
                    InputEvent::Submit => {
                        if let Some(page) = found.get(this.hit).copied() {
                            this.show(page, cx);
                            this.focus_pending = true;
                        }
                    }
                    _ => {}
                }
                cx.notify();
            });
        let trail = cx.new(|_| Trail::default());
        let bots_page = cx.new(|cx| BotsPage::new(session.clone(), trail.clone(), cx));
        let trail_changes = cx.observe(&trail, |_, _, cx| cx.notify());
        let pool_trail = cx.new(|_| Trail::default());
        let pool_trail_changes = cx.observe(&pool_trail, |_, _, cx| cx.notify());
        let trail_navigation = cx.subscribe(&trail, |this, _, event: &TrailEvent, cx| {
            if let TrailEvent::Navigate(page) = event {
                this.show_page(*page, cx);
            }
        });
        let pool_navigation = cx.subscribe(&pool_trail, |this, _, event: &TrailEvent, cx| {
            if let TrailEvent::Navigate(page) = event {
                this.show_page(*page, cx);
            }
        });
        let general = cx.new(|cx| GeneralPage::new(session.clone(), cx));
        let agents = cx.new(|cx| AgentsPage::new(session.clone(), trail.clone(), cx));
        let tools = cx.new(|cx| PermissionsPage::new(session.clone(), trail.clone(), cx));
        let browser = cx.new(|cx| browser::BrowserPage::new(session.clone(), trail.clone(), cx));
        let pools = cx.new(|cx| PoolsPage::new(session.clone(), pool_trail.clone(), cx));
        let usage = cx.new(|cx| QuotaUsagePage::new(session.clone(), cx));
        let context_memory = cx.new(|cx| ContextMemoryPage::new(session.clone(), cx));
        let editor_terminal = cx.new(|cx| EditorTerminalPage::new(session.clone(), cx));
        let skills_page = cx.new(|cx| SkillsPage::new(session.clone(), cx));
        let extensions_mcp = cx.new(|cx| ExtensionsMcpPage::new(session.clone(), cx));
        let bot_navigation = vec![
            cx.subscribe(&bots_page, |this, _, _: &bots::OpenHooks, cx| {
                this.show(Page::Hooks, cx);
            }),
            cx.subscribe(&bots_page, |this, _, _: &bots::OpenMemory, cx| {
                this.show(Page::Memory, cx);
            }),
            cx.subscribe(&bots_page, |this, _, event: &bots::OpenChat, cx| {
                this.request_leave(SettingsEvent::OpenChat(event.0), cx);
            }),
            cx.subscribe(&bots_page, |this, _, event: &bots::OpenSchedule, cx| {
                this.request_leave(SettingsEvent::Scheduled(Some(event.0.clone())), cx);
            }),
            cx.subscribe(&bots_page, |_, _, _: &bots::ProjectsChanged, cx| {
                cx.emit(SettingsEvent::ProjectsChanged);
            }),
            cx.subscribe(&bots_page, |this, _, event: &bots::OpenProject, cx| {
                this.open_project(event.0.clone(), cx);
            }),
        ];
        let prompts = cx.new(|cx| PromptsPage::new(session.clone(), trail.clone(), cx));
        let mut prompt_navigation = vec![
            cx.subscribe(&general, |this, _, _: &general::RunSetup, cx| {
                this.request_leave(SettingsEvent::RunSetup, cx);
            }),
            cx.subscribe(&prompts, |this, _, _: &prompts::OpenExtensions, cx| {
                this.show(Page::Extensions, cx);
            }),
            cx.subscribe(&agents, |this, _, event: &OpenPrompt, cx| {
                this.open_prompt(event, cx)
            }),
            cx.subscribe(&agents, |this, _, _: &prompt_stack::OpenMemory, cx| {
                this.show(Page::Memory, cx);
            }),
            cx.subscribe(&bots_page, |this, _, event: &OpenPrompt, cx| {
                this.open_prompt(event, cx)
            }),
            cx.subscribe(&tools, |this, _, _: &permissions::OpenBrowser, cx| {
                this.show(Page::Browser, cx);
            }),
            cx.subscribe(&tools, |this, _, _: &permissions::OpenProviders, cx| {
                this.show(Page::Providers, cx);
            }),
        ];
        let connectors_page =
            cx.new(|cx| ConnectorsPage::new(session.clone(), test_messages.clone(), cx));
        // The bot page's Integrations tab: its own page, so a bot's list never filters this one.
        let bot_integrations = cx.new(|cx| ConnectorsPage::new(session.clone(), test_messages, cx));
        bots_page.update(cx, |page, _| page.set_integrations(bot_integrations));
        let hooks_page = cx.new(|cx| HooksPage::new(session.clone(), hook_tests, cx));
        let machines_page = cx.new(|cx| MachinesPage::new(session.clone(), trail.clone(), cx));
        let machine_navigation = vec![
            cx.subscribe(
                &machines_page,
                |this, _, event: &OpenMachineSettings, cx| this.switch_machine(event.0.clone(), cx),
            ),
            cx.subscribe(&machines_page, |this, _, event: &ShowMachine, cx| {
                this.request_leave(SettingsEvent::Open(event.0.clone()), cx)
            }),
        ];
        let projects_page = cx.new(|cx| ProjectsPage::new(session.clone(), trail.clone(), cx));
        let project_navigation = cx.subscribe(&projects_page, Self::project_event);
        let secrets_page = cx.new(|cx| SecretsPage::new(session.clone(), trail.clone(), cx));
        let diagnostics_page = cx.new(|cx| DiagnosticsPage::new(session.clone(), cx));
        let storage_page = cx.new(|cx| StoragePage::new(session.clone(), cx));
        let media_page = cx.new(|cx| MediaPage::new(session.clone(), cx));
        let backup_page = cx.new(|cx| BackupPage::new(session.clone(), cx));
        let about_page = cx.new(|cx| AboutPage::new(session.clone(), pending_update, cx));
        let models = cx.new(|cx| {
            let mut models = models::ModelsPage::new(session.clone(), pool_trail.clone(), cx);
            models.set_pools(pools.clone());
            models
        });
        prompt_navigation.extend([
            cx.subscribe(&models, |this, _, event: &OpenPrompt, cx| {
                this.open_prompt(event, cx)
            }),
            cx.subscribe(&models, |this, _, _: &models::OpenAgents, cx| {
                this.show(Page::Agents, cx)
            }),
        ]);
        let providers = cx.new(|cx| ProvidersPage::new(session.clone(), cx));
        let shortcuts = cx.new(ShortcutsPage::new);
        Self {
            session,
            page: Page::General,
            page_opened: std::time::Instant::now(),
            shown_at: std::time::Instant::now(),
            nav_scroll: gpui::ScrollHandle::new(),
            focus: cx.focus_handle(),
            focus_pending: true,
            hit: 0,
            search,
            _search_changes: search_changes,
            trail,
            _trail_changes: trail_changes,
            pool_trail,
            _pool_trail_changes: pool_trail_changes,
            _trail_navigation: trail_navigation,
            _pool_navigation: pool_navigation,
            machines: None,
            leaving: None,
            general,
            agents,
            tools,
            browser,
            pools,
            usage,
            context_memory,
            editor_terminal,
            skills_page,
            extensions_mcp,
            bots_page,
            _bot_navigation: bot_navigation,
            prompts,
            _prompt_navigation: prompt_navigation,
            connectors_page,
            hooks_page,
            machines_page,
            _machine_navigation: machine_navigation,
            projects_page,
            _project_navigation: project_navigation,
            secrets_page,
            diagnostics_page,
            storage_page,
            media_page,
            backup_page,
            about_page,
            providers,
            shortcuts,
            models,
            menu: None,
            notification_request_pending: false,
            background_upload: None,
            background_saving: false,
            background_pending: None,
        }
    }

    /// A retained view can only use the connection that was just verified.
    pub(crate) fn matches_pairing(&self, session: &Session) -> bool {
        self.session.runtime_id == session.runtime_id
            && self
                .session
                .connection
                .same_authenticated_connection(&session.connection)
    }

    /// The machines the header switches between on machine pages, and the one shown.
    pub(crate) fn set_machines(
        &mut self,
        live: Entity<Live>,
        current: MachineKey,
        cx: &mut Context<Self>,
    ) {
        let changes = cx.observe(&live, |_, _, cx| cx.notify());
        self.machines_page
            .update(cx, |page, cx| page.set_live(live.clone(), cx));
        self.bots_page.update(cx, |page, cx| {
            page.set_live(live.clone(), current.clone(), cx)
        });
        self.machines = Some((live, current, changes));
        cx.notify();
    }

    /// The details open over the pages, for the pages that open one.
    pub(crate) fn trail(&self) -> Entity<Trail> {
        if self.page == Page::Models {
            self.pool_trail.clone()
        } else {
            self.trail.clone()
        }
    }

    fn request_leave(&mut self, event: SettingsEvent, cx: &mut Context<Self>) {
        // Tool rules save as they change; typing still waiting saves now.
        self.tools.update(cx, |page, cx| page.flush(cx));
        if self.dirty_page(cx).is_some() {
            self.leaving = Some(event);
            cx.notify();
        } else {
            cx.emit(event);
        }
    }

    fn dirty_page(&self, cx: &gpui::App) -> Option<Page> {
        [
            (Page::Prompts, self.prompts.read(cx).dirty(cx)),
            (Page::Media, self.media_page.read(cx).dirty(cx)),
            (Page::Models, self.pools.read(cx).dirty(cx)),
        ]
        .into_iter()
        .find_map(|(page, dirty)| dirty.then_some(page))
    }

    fn cancel_leave(&mut self, cx: &mut Context<Self>) {
        self.leaving = None;
        cx.notify();
    }

    fn switch_machine(&mut self, machine: MachineKey, cx: &mut Context<Self>) {
        if self
            .machines
            .as_ref()
            .is_some_and(|(_, current, _)| *current != machine)
        {
            self.request_leave(SettingsEvent::Machine(machine), cx);
        }
    }

    pub(crate) fn resume(
        &mut self,
        page: Option<Page>,
        chat_id: Option<i64>,
        cx: &mut Context<Self>,
    ) {
        self.focus_pending = true;
        self.shown_at = std::time::Instant::now();
        self.context_memory
            .update(cx, |page, _| page.set_chat_context(chat_id));
        if let Some(page) = page {
            self.show_page(page, cx);
        } else if self.page == Page::Bots {
            self.bots_page.update(cx, |bots, cx| bots.on_open(cx));
        }
        cx.notify();
    }

    pub(crate) fn suspend(&mut self, cx: &mut Context<Self>) {
        self.bots_page.update(cx, |bots, _| bots.on_close());
        self.prompts.update(cx, |prompts, cx| prompts.flush(cx));
    }

    /// The machine these settings belong to.
    pub(crate) fn session(&self) -> &Session {
        &self.session
    }

    pub(crate) fn page(&self) -> Page {
        self.page
    }

    pub(crate) fn edit_bot(&mut self, id: String, cx: &mut Context<Self>) {
        self.bots_page
            .update(cx, |page, cx| page.request_edit(id, cx));
    }

    /// A project's page, by its folder.
    pub(crate) fn open_project(&mut self, folder: String, cx: &mut Context<Self>) {
        self.show(Page::Projects, cx);
        if self.page == Page::Projects {
            self.projects_page
                .update(cx, |page, cx| page.open_folder(folder, cx));
        }
    }

    pub(crate) fn new_bot(&mut self, cx: &mut Context<Self>) {
        self.bots_page.update(cx, |page, cx| page.request_new(cx));
    }

    /// Opens a page. A page that reads the daemon reloads its data first, and keeps unsaved edits.
    /// Where a project's page sends the person: its chats, bots, secrets and schedules.
    fn project_event(
        &mut self,
        _: Entity<ProjectsPage>,
        event: &ProjectsEvent,
        cx: &mut Context<Self>,
    ) {
        match event {
            ProjectsEvent::NewProject => self.request_leave(SettingsEvent::NewProject, cx),
            ProjectsEvent::OpenChat(id) => self.request_leave(SettingsEvent::OpenChat(*id), cx),
            ProjectsEvent::OpenBot(id) => {
                self.show(Page::Bots, cx);
                self.edit_bot(id.clone(), cx);
            }
            ProjectsEvent::Show(page) => self.show(*page, cx),
            ProjectsEvent::Schedules => self.request_leave(SettingsEvent::Scheduled(None), cx),
            ProjectsEvent::Changed => cx.emit(SettingsEvent::ProjectsChanged),
        }
    }

    /// "Edit in library" from an agent's or bot's Instructions.
    fn open_prompt(&mut self, event: &OpenPrompt, cx: &mut Context<Self>) {
        let id = event.0.clone();
        self.prompts.update(cx, |page, _| page.open_prompt(id));
        self.show(Page::Prompts, cx);
    }

    /// Providers, at the account whose sign-in ran out (a chat's "Sign in again"), where its
    /// "Edit / reconnect" is. Without a known account it starts adding one for the provider.
    pub(crate) fn sign_in_again(
        &mut self,
        provider_id: String,
        account_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.show(Page::Providers, cx);
        self.providers.update(cx, |page, cx| match account_id {
            Some(id) => page.open_account(id, cx),
            None => page.start_add(&provider_id, None, cx),
        });
    }

    pub(crate) fn show(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page != page {
            self.back_to(0, Some(page), cx);
            if self.trail().read(cx).on(self.page).next().is_some() {
                return;
            }
        }
        self.show_page(page, cx);
    }

    fn show_page(&mut self, page: Page, cx: &mut Context<Self>) {
        if self.page != page {
            if self.page == Page::Bots {
                self.suspend(cx);
            }
            self.page_opened = std::time::Instant::now();
            self.menu = None;
        }
        self.page = page;
        self.reveal_nav_row();
        match page {
            Page::General => self.general.update(cx, |p, cx| p.on_open(cx)),
            Page::Providers => self.providers.update(cx, |p, cx| p.on_open(cx)),
            Page::Models => {
                self.pools.update(cx, |p, cx| p.on_open(cx));
                self.models.update(cx, |p, cx| p.on_open(cx));
            }
            Page::Agents => self.agents.update(cx, |p, cx| p.on_open(cx)),
            Page::Bots => self.bots_page.update(cx, |p, cx| p.on_open(cx)),
            Page::Prompts => self.prompts.update(cx, |p, cx| p.on_open(cx)),
            Page::Connectors => self.connectors_page.update(cx, |p, cx| p.on_open(cx)),
            Page::Memory => self.context_memory.update(cx, |p, cx| p.on_open(cx)),
            Page::Media => self.media_page.update(cx, |p, cx| p.on_open(cx)),
            Page::Usage => self.usage.update(cx, |p, cx| p.on_open(cx)),
            Page::Tools => self.tools.update(cx, |p, cx| p.on_open(cx)),
            Page::Browser => self.browser.update(cx, |p, cx| p.on_open(cx)),
            Page::Extensions => self.extensions_mcp.update(cx, |p, cx| p.on_open(cx)),
            Page::Skills => self.skills_page.update(cx, |p, cx| p.on_open(cx)),
            Page::Hooks => self.hooks_page.update(cx, |p, cx| p.on_open(cx)),
            Page::EditorTerminal => self.editor_terminal.update(cx, |p, cx| p.on_open(cx)),
            Page::Machines => self.machines_page.update(cx, |p, cx| p.on_open(cx)),
            Page::Projects => self.projects_page.update(cx, |p, cx| p.on_open(cx)),
            Page::Secrets => self.secrets_page.update(cx, |p, cx| p.on_open(cx)),
            Page::Data => {
                self.storage_page.update(cx, |p, cx| p.on_open(cx));
                self.backup_page.update(cx, |p, cx| p.on_open(cx));
                self.about_page.update(cx, |p, cx| p.on_open(cx));
                self.diagnostics_page.update(cx, |p, cx| p.on_open(cx));
            }
            Page::Notifications | Page::Chat | Page::Appearance | Page::Shortcuts => {}
        }
        cx.notify();
    }

    fn back_to(&mut self, depth: usize, destination: Option<Page>, cx: &mut Context<Self>) {
        if self.trail().read(cx).on(self.page).count() <= depth {
            return;
        }
        match self.page {
            Page::Agents => self
                .agents
                .update(cx, |page, cx| page.request_close(destination, cx)),
            Page::Bots => self
                .bots_page
                .update(cx, |page, cx| page.request_close(destination, cx)),
            Page::Models if self.models.read(cx).rule.is_some() => {
                self.models.update(cx, |page, cx| page.close_rule(cx))
            }
            Page::Models => self
                .pools
                .update(cx, |page, cx| page.request_close(destination, cx)),
            Page::Prompts => self
                .prompts
                .update(cx, |page, cx| page.request_close(destination, cx)),
            _ => {
                self.trail
                    .update(cx, |trail, cx| trail.back_to(self.page, depth, cx));
            }
        }
    }

    fn query(&self, cx: &Context<Self>) -> String {
        self.search.read(cx).text().trim().to_owned()
    }

    /// Scrolls the page list so the open page's row shows with 12px to spare, like the mock's
    /// scroll padding. Rows are 32px; a group's label 28px and its gap 14px.
    fn reveal_nav_row(&self) {
        let pad = px(12.);
        let viewport = self.nav_scroll.bounds().size.height;
        if viewport <= px(0.) {
            return;
        }
        let mut top = px(0.);
        for group in GROUPS {
            if group.labelled() {
                top = top + px(28.);
            }
            if let Some(index) = group.pages.iter().position(|entry| entry.page == self.page) {
                top = top + px(32. * index as f32);
                let bottom = top + px(32.);
                let mut offset = self.nav_scroll.offset();
                let shown = -offset.y;
                if top - pad < shown {
                    offset.y = if top > pad { pad - top } else { px(0.) };
                } else if bottom + pad > shown + viewport {
                    offset.y = viewport - bottom - pad;
                } else {
                    return;
                }
                self.nav_scroll.set_offset(offset);
                return;
            }
            top = top + px(32. * group.pages.len() as f32 + 14.);
        }
    }

    fn navigation(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let query = self.query(cx);
        let mut list = div()
            .id("settings-navigation")
            .track_scroll(&self.nav_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .pb(px(16.))
            .flex()
            .flex_col();
        if query.is_empty() {
            for group in GROUPS {
                let mut block = div().flex().flex_col().mb(px(14.));
                if group.labelled() {
                    block = block.child(
                        div()
                            .h(px(28.))
                            .px(px(10.))
                            .text_size(px(TEXT_SMALL))
                            .line_height(px(28.))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.muted)
                            .child(group.label),
                    );
                }
                for entry in group.pages {
                    let page = entry.page;
                    block = block.child(
                        nav_row(
                            entry.slug.into(),
                            entry.icon,
                            entry.title,
                            page == self.page,
                            false,
                            theme,
                        )
                        .on_click(
                            cx.listener(move |this, _: &ClickEvent, _, cx| this.show(page, cx)),
                        ),
                    );
                }
                list = list.child(block);
            }
        } else {
            let found = hits(&query);
            if found.is_empty() {
                let message = format!("No results for {query}");
                list = list.child(
                    div()
                        .p(px(8.))
                        .text_size(px(TEXT_SMALL))
                        .text_color(theme.muted)
                        .child(
                            div()
                                .child(message.clone())
                                .debug_selector(move || message.clone()),
                        ),
                );
            }
            for (index, page) in found.into_iter().enumerate() {
                let title = catalog::matching_row(page, &query).unwrap_or_else(|| page.title());
                list = list.child(
                    nav_row(
                        SharedString::from(format!("hit-{}", page.slug())),
                        page.icon(),
                        title,
                        page == self.page,
                        index == self.hit,
                        theme,
                    )
                    .debug_selector(move || format!("Settings result: {title}"))
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered && this.hit != index {
                            this.hit = index;
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| this.show(page, cx))),
                );
            }
        }
        // The mock's SearchField: 32px, a hairline border and a 14px glyph.
        let search = div()
            .h(px(32.))
            .mb(px(10.))
            .px(px(10.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(8.))
            .rounded(px(RADIUS))
            .border_1()
            .border_color(theme.line_strong)
            .bg(theme.input)
            .text_size(px(TEXT_BASE))
            .child(icons::icon(icons::KIT_SEARCH, px(14.), theme.muted))
            .child(div().flex_1().min_w_0().child(self.search.clone()));
        div()
            .w(px(RAIL))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .pl(px(10.))
            .pr(px(8.))
            .pb(px(8.))
            .bg(theme.chrome)
            .child(
                div()
                    .h(px(56.))
                    .flex_none()
                    .pl(px(8.))
                    .flex()
                    .flex_row()
                    .items_center()
                    .child(
                        div()
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Settings"),
                    ),
            )
            .child(search)
            .child(list)
    }

    /// The header: the breadcrumb while a detail is open, then the machine picker on machine
    /// pages when there is more than one machine, and the close button. The page's title is the
    /// body's first line.
    fn header(&self, theme: Theme, inset: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let crumbs: Vec<_> = self.trail().read(cx).on(self.page).cloned().collect();
        let mut row = div()
            .w_full()
            .min_w_0()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(12.));
        if !crumbs.is_empty() {
            let mut trail = div()
                .min_w_0()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .text_size(px(14.));
            let last = crumbs.len();
            let labels = std::iter::once(SharedString::from(self.page.title()))
                .chain(crumbs.iter().map(|crumb| crumb.label.clone()));
            for (depth, label) in labels.enumerate() {
                if depth == last {
                    // The bar names where you are in small text; the detail's own title is big.
                    trail = trail.child(
                        div()
                            .min_w_0()
                            .single_line()
                            .text_size(px(TEXT_BASE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.secondary)
                            .child(label),
                    );
                } else {
                    trail = trail
                        .child(
                            div()
                                .id(("settings-crumb", depth))
                                .debug_selector(move || format!("settings-crumb-{depth}"))
                                .h(px(24.))
                                .mx(px(-6.))
                                .px(px(6.))
                                .flex()
                                .items_center()
                                .rounded(px(4.))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.muted)
                                .whitespace_nowrap()
                                .hover(move |s| s.bg(theme.hover).text_color(theme.text))
                                .cursor_pointer()
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.back_to(depth, None, cx);
                                }))
                                .child(label),
                        )
                        .child(div().text_color(theme.muted).opacity(0.6).child("/"));
                }
            }
            row = row.child(trail);
        }
        row = row.child(div().flex_1());
        if self.page.machine() {
            if let Some(picker) = self.machine_picker(theme, cx) {
                row = row.child(picker);
            }
        }
        div()
            .relative()
            .h(px(44.))
            .flex_none()
            .pl(px(inset))
            .pr(px(52.))
            .flex()
            .items_center()
            .child(row)
            .child(
                div()
                    .absolute()
                    .top(px(7.))
                    .right(px(14.))
                    .child(close_button(theme, cx)),
            )
    }

    /// "workshop ⌄": a ghost trigger sized to its text, like the composer's branch picker, that
    /// opens the machine menu. An offline machine is listed, quiet, and can't be picked.
    fn machine_picker(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (live, current, _) = self.machines.as_ref()?;
        let machines: Vec<(MachineKey, String, bool)> = live
            .read(cx)
            .machines()
            .iter()
            .map(|machine| {
                (
                    machine.key.clone(),
                    machine.label.clone(),
                    machine.online == Some(false),
                )
            })
            .collect();
        if machines.len() < 2 {
            return None;
        }
        let label = machines
            .iter()
            .find(|(key, _, _)| key == current)
            .map(|(_, label, _)| label.clone())
            .unwrap_or_default();
        let open = self.menu == Some(Menu::Machine);
        let trigger = crate::motion::feedback(
            div()
                .id("settings-machine")
                .h(px(28.))
                .pl(px(8.))
                .pr(px(6.))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(4.))
                .rounded(px(RADIUS))
                .text_size(px(TEXT_BASE))
                .whitespace_nowrap()
                .cursor_pointer(),
            if open {
                theme.hover
            } else {
                gpui::transparent_black()
            },
            theme.hover,
            theme.hover,
            theme.motion,
        )
        .foreground(
            if open { theme.text } else { theme.secondary },
            theme.text,
            theme.text,
        )
        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.toggle_menu(Menu::Machine, !open, cx);
        }))
        .child(label)
        .child(icons::icon(icons::KIT_CHEVRON, px(14.), theme.muted));
        let menu = open.then(|| {
            let mut menu = crate::dropdown::surface(theme).min_w(px(180.));
            for (index, (key, label, offline)) in machines.into_iter().enumerate() {
                let on = key == *current;
                let hint = offline.then(|| SharedString::from("Offline"));
                if offline && !on {
                    menu = menu.child(
                        crate::dropdown::item(theme)
                            .opacity(0.6)
                            .cursor_default()
                            .child(crate::dropdown::label(label, hint, theme)),
                    );
                    continue;
                }
                let mut row = crate::dropdown::row(("settings-machine-option", index), theme)
                    .child(crate::dropdown::label(label, hint, theme))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.toggle_menu(Menu::Machine, false, cx);
                        this.switch_machine(key.clone(), cx);
                    }));
                if on {
                    row = row.child(crate::dropdown::row_check(theme));
                }
                menu = menu.child(row);
            }
            menu.into_any_element()
        });
        Some(crate::dropdown::floating(
            trigger,
            menu,
            crate::dropdown::Placement::Below { end: true },
            px(4.),
            cx.listener(|this, _, _, cx| this.toggle_menu(Menu::Machine, false, cx)),
        ))
    }

    fn page_body(&self, theme: Theme, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let stack = |parts: Vec<AnyElement>| {
            let mut stack = div().flex().flex_col().gap(px(32.));
            for part in parts {
                stack = stack.child(part);
            }
            stack.into_any_element()
        };
        match self.page {
            Page::General => self.general.clone().into_any_element(),
            Page::Chat => chat_input::render(theme, cx).into_any_element(),
            Page::Appearance => appearance::render(self, theme, cx).into_any_element(),
            Page::Notifications => notifications::render(self, theme, cx).into_any_element(),
            Page::Shortcuts => self.shortcuts.clone().into_any_element(),
            Page::Providers => self.providers.clone().into_any_element(),
            Page::Models if self.models.read(cx).rule.is_some() => {
                self.models.clone().into_any_element()
            }
            Page::Models if self.pool_trail.read(cx).on(Page::Models).next().is_some() => {
                self.pools.clone().into_any_element()
            }
            Page::Models => stack(vec![
                self.pools.read(cx).defaults_section().into_any_element(),
                self.pools.clone().into_any_element(),
                self.models.clone().into_any_element(),
            ]),
            Page::Agents => self.agents.clone().into_any_element(),
            Page::Bots => self.bots_page.clone().into_any_element(),
            Page::Prompts => self.prompts.clone().into_any_element(),
            Page::Connectors => self.connectors_page.clone().into_any_element(),
            Page::Memory => self.context_memory.clone().into_any_element(),
            Page::Media => self.media_page.clone().into_any_element(),
            Page::Usage => self.usage.clone().into_any_element(),
            Page::Tools => self.tools.clone().into_any_element(),
            Page::Browser => self.browser.clone().into_any_element(),
            Page::Extensions => self.extensions_mcp.clone().into_any_element(),
            Page::Skills => self.skills_page.clone().into_any_element(),
            Page::Hooks => self.hooks_page.clone().into_any_element(),
            Page::EditorTerminal => self.editor_terminal.clone().into_any_element(),
            Page::Machines => self.machines_page.clone().into_any_element(),
            Page::Projects => self.projects_page.clone().into_any_element(),
            Page::Secrets => self.secrets_page.clone().into_any_element(),
            Page::Data => stack(vec![
                self.storage_page.clone().into_any_element(),
                self.backup_page.clone().into_any_element(),
                self.about_page.clone().into_any_element(),
                self.diagnostics_page.clone().into_any_element(),
            ]),
        }
    }

    fn page_view(
        &self,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        // The title and every page share one 820px reading column, 40px in at the least.
        let panel = dialog_size(window).0 - 2. - RAIL - 8. - 2.;
        let inset = ((panel - PAGE) / 2.).max(PAGE_PAD);
        let detail = self.trail().read(cx).on(self.page).next().is_some();
        let body = self.page_body(theme, window, cx);
        let progress = self.page_opened.elapsed().as_secs_f32() / 0.120;
        if theme.motion && progress < 1. {
            let settings = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = settings.update(cx, |_, cx| cx.notify());
            });
        }
        let opacity = if theme.motion {
            crate::motion::ease_out(progress)
        } else {
            1.
        };
        let content: AnyElement = if detail {
            // An open detail draws its own scrolling column and footer over the list.
            div()
                .flex_1()
                .min_h_0()
                .opacity(opacity)
                .child(body)
                .into_any_element()
        } else {
            div()
                .id(("settings-page", self.page as usize))
                .opacity(opacity)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .pt(px(20.))
                .px(px(PAGE_PAD))
                .pb(px(32.))
                .child(
                    div()
                        .w_full()
                        .max_w(px(PAGE))
                        .mx_auto()
                        .child(
                            div()
                                .mb(px(24.))
                                .text_size(px(20.))
                                .line_height(px(28.))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(theme.text)
                                .child(self.page.title()),
                        )
                        .child(body),
                )
                .into_any_element()
        };
        div()
            .flex_1()
            .min_w_0()
            .mt(px(8.))
            .mr(px(8.))
            .mb(px(8.))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(RADIUS_PANEL))
            .border_1()
            .border_color(theme.line)
            .bg(theme.bg)
            .child(self.header(theme, inset, cx))
            .child(content)
    }

    /// The shell's focus: keys sent while it, or anything inside it, has focus reach Settings.
    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    /// Settings asked whether to leave unsaved changes.
    #[cfg(test)]
    pub(crate) fn is_leaving(&self) -> bool {
        self.leaving.is_some()
    }

    /// Escape: clear the search, close the innermost detail, then the page's dialog, then Settings.
    pub(crate) fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.leaving.is_some() {
            self.cancel_leave(cx);
            return;
        }
        let searching = self.search.read(cx).focus_handle(cx).is_focused(window);
        if searching && !self.search.read(cx).text().is_empty() {
            self.search.update(cx, |input, cx| input.set_text("", cx));
            self.hit = 0;
            cx.notify();
            return;
        }
        if self.page == Page::Agents && self.agents.update(cx, |p, cx| p.dismiss_dialog(cx)) {
            return;
        }
        if self.page == Page::Prompts && self.prompts.update(cx, |p, cx| p.dismiss_dialog(cx)) {
            return;
        }
        if self.page == Page::Bots && self.bots_page.update(cx, |p, cx| p.dismiss_dialog(cx)) {
            return;
        }
        if self.page == Page::Browser && self.browser.update(cx, |p, cx| p.dismiss_dialog(cx)) {
            return;
        }
        if self.page == Page::Secrets && self.secrets_page.update(cx, |p, cx| p.dismiss_dialog(cx))
        {
            return;
        }
        if self.page == Page::Machines
            && self.machines_page.update(cx, |p, cx| p.dismiss_dialog(cx))
        {
            return;
        }
        if self.page == Page::Projects
            && self.projects_page.update(cx, |p, cx| p.dismiss_dialog(cx))
        {
            return;
        }
        if self.page == Page::Models && self.models.update(cx, |p, cx| p.dismiss_dialog(cx)) {
            return;
        }
        if self.page == Page::Tools && self.tools.update(cx, |p, cx| p.dismiss_dialog(cx)) {
            return;
        }
        let open = self.trail().read(cx).on(self.page).count();
        if open > 0 {
            self.back_to(open - 1, None, cx);
            return;
        }
        if self.menu.take().is_some() {
            cx.notify();
            return;
        }
        let dismissed = match self.page {
            Page::Shortcuts => self.shortcuts.update(cx, |p, cx| p.dismiss_dialog(cx)),
            Page::General => self.general.update(cx, |p, cx| p.dismiss_dialog(cx)),
            Page::Providers => self.providers.update(cx, |p, cx| p.dismiss_dialog(cx)),
            Page::Media => self.media_page.update(cx, |p, cx| p.dismiss_dialog(cx)),
            Page::Memory => self.context_memory.update(cx, |p, cx| p.dismiss_dialog(cx)),
            Page::Skills => self.skills_page.update(cx, |p, cx| p.dismiss_dialog(cx)),
            _ => false,
        };
        if !dismissed {
            self.request_leave(SettingsEvent::Close, cx);
        }
    }

    fn save_preference(
        &mut self,
        error: &'static str,
        change: impl FnOnce(&mut prefs::Prefs) + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        general::save(error, change, cx);
    }

    /// Opens or closes one of the dropdowns Settings draws.
    pub(crate) fn toggle_menu(&mut self, menu: Menu, open: bool, cx: &mut Context<Self>) {
        self.menu = open.then_some(menu);
        cx.notify();
    }
}

/// One rail row, the app sidebar's: 32px high, 14px text and a 16px icon.
fn nav_row(
    id: SharedString,
    icon: &'static str,
    title: &'static str,
    current: bool,
    hit: bool,
    theme: Theme,
) -> crate::motion::Feedback {
    let lit = current || hit;
    let copy = div().min_w_0().single_line().child(title);
    let fill = if current { theme.selected } else { theme.hover };
    crate::motion::feedback(
        div()
            .id(id)
            .flex_none()
            .h(px(32.))
            .px(px(10.))
            .flex()
            .flex_row()
            .items_center()
            .gap(px(10.))
            .rounded(px(8.))
            .text_size(px(14.))
            .line_height(px(20.))
            .cursor_pointer(),
        if lit { fill } else { gpui::transparent_black() },
        fill,
        fill,
        theme.motion,
    )
    .focus_hover()
    .foreground(
        if lit { theme.text } else { theme.secondary },
        theme.text,
        theme.text,
    )
    .colored_child(
        if lit { theme.text } else { theme.muted },
        theme.text,
        theme.text,
        move |color| {
            svg()
                .path(icon)
                .size(px(16.))
                .flex_none()
                .text_color(color)
                .into_any_element()
        },
    )
    .child(copy)
}

/// The window's close button: a 30px ghost square with a 16px X, at the header's right edge.
fn close_button(theme: Theme, cx: &mut Context<Settings>) -> impl IntoElement {
    crate::motion::feedback(
        div()
            .id("settings-close")
            .tooltip(|_, cx| {
                cx.new(|_| crate::chat::transcript::CopyTooltip("Close (Esc)"))
                    .into()
            })
            .size(px(30.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(8.))
            .cursor_pointer(),
        gpui::transparent_black(),
        theme.hover,
        theme.hover,
        theme.motion,
    )
    .colored_child(theme.muted, theme.text, theme.text, |color| {
        icons::icon(icons::KIT_X, px(16.), color).into_any_element()
    })
    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
        this.request_leave(SettingsEvent::Close, cx);
    }))
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if std::mem::take(&mut self.focus_pending) {
            window.focus(&self.focus);
        }
        let (width, height) = dialog_size(window);
        // Opening: the scrim fades in over 200ms and the window settles in over 220ms.
        let shown = self.shown_at.elapsed().as_secs_f32();
        let (scrim, surface) = if theme.motion {
            (
                (shown / 0.200).min(1.),
                crate::motion::ease_out((shown / 0.220).min(1.)),
            )
        } else {
            (1., 1.)
        };
        if surface < 1. {
            let settings = cx.entity().downgrade();
            window.on_next_frame(move |_, cx| {
                let _ = settings.update(cx, |_, cx| cx.notify());
            });
        }
        let dark = theme.bg.l < 0.5;
        let dialog = div()
            .id("settings-window")
            .occlude()
            .w(px(width))
            .h(px(height))
            .flex()
            .flex_row()
            .overflow_hidden()
            .rounded(px(14.))
            .border_1()
            .border_color(theme.line_strong)
            .bg(theme.chrome)
            .text_color(theme.text)
            .shadow(vec![gpui::BoxShadow {
                color: gpui::hsla(0., 0., 0., 0.4),
                offset: gpui::point(px(0.), px(24.)),
                blur_radius: px(80.),
                spread_radius: px(0.),
            }])
            .opacity(surface)
            .child(self.navigation(theme, cx))
            .child(self.page_view(theme, window, cx));
        let mut shell = div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "tab" {
                    if event.keystroke.modifiers.shift {
                        window.focus_prev();
                    } else {
                        window.focus_next();
                    }
                    cx.stop_propagation();
                } else if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.escape(window, cx);
                }
            }))
            .absolute()
            .top(px(0.))
            .left(px(0.))
            .size_full()
            // Settings takes every click: nothing behind it may open a menu. A click on the
            // scrim, outside the window, closes it.
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("settings-scrim")
                    .absolute()
                    .top(px(0.))
                    .left(px(0.))
                    .size_full()
                    .bg(gpui::hsla(0., 0., 0., if dark { 0.5 } else { 0.28 }))
                    .opacity(scrim)
                    .on_mouse_down(
                        gpui::MouseButton::Left,
                        cx.listener(|this, _, _, cx| this.request_leave(SettingsEvent::Close, cx)),
                    ),
            )
            .child(dialog);
        if self.leaving.is_some() {
            let footer = div()
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(
                    layout::outline_button("settings-keep-editing", "Keep editing", theme)
                        .focus_hover()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.cancel_leave(cx);
                            if let Some(page) = this.dirty_page(cx) {
                                this.show(page, cx);
                            }
                        })),
                )
                .child(
                    layout::outline_button("settings-discard-and-leave", "Discard", theme)
                        .focus_hover()
                        .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                            if let Some(event) = this.leaving.take() {
                                cx.emit(event);
                            }
                        })),
                );
            shell = shell.child(modal::confirm(
                "Discard unsaved settings?",
                footer,
                theme,
                window,
                cx,
                Self::cancel_leave,
            ));
        }
        shell
    }
}
