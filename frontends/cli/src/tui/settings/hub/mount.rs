//! Root glue for the settings window. It starts reads and writes, applies their
//! outcomes, and sends keys and clicks to the window or to an embedded screen.
use super::keys::Action;
use super::rows::{self, Row};
use super::search as search_settings;
use super::*;
use crate::tui::{Completion, FocusTarget, RequestKind, TuiApp};
use crossterm::event::{
    Event, KeyCode, KeyEvent, KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use kanto_contracts::{
    providers::accounts::{ConnectProviderAccountRequest, UpdateProviderAccountRequest},
    tools::policy::{SaveToolPolicy, ToolApproval},
};
use kanto_frontend_shared::presentation::connection_methods::unofficial_warning;
use kanto_frontend_shared::presentation::provider_accounts::{
    default_oauth_flow, new_connection_ready,
};
use ratatui::layout::Rect;

fn inside(rect: Rect, x: u16, y: u16) -> bool {
    x >= rect.x && x < rect.x + rect.width && y >= rect.y && y < rect.y + rect.height
}

impl TuiApp {
    pub(in crate::tui) fn open_settings_hub(&mut self, section: Section) -> anyhow::Result<()> {
        if !self.prepare_settings() {
            return Ok(());
        }
        let hub = &mut self.selected_mut().transcript.settings.hub;
        hub.show(section);
        // A screen that used to open from its own command takes the keys straight away.
        if section.embedded() {
            hub.focus_rows();
        }
        self.hub_enter(section)?;
        self.keep_hub_focus();
        Ok(())
    }

    /// Shows a section's screen and starts whatever it needs to read.
    fn hub_enter(&mut self, section: Section) -> anyhow::Result<()> {
        // A screen with unsaved edits or a save in flight keeps its owner; reading it again would drop them.
        if section == Section::Skills {
            self.show_skills_settings()?;
        } else if section.embedded() && !self.embedded_blocked(section) {
            match section {
                Section::Mcp => self.show_mcp_settings()?,
                Section::Memory => self.show_memory_settings()?,
                Section::Context => self.show_context_settings()?,
                _ => {}
            }
        }
        self.sync_hub_embedded();
        self.sync_leader_row();
        self.hub_load_missing(false)
    }

    fn embedded_blocked(&self, section: Section) -> bool {
        let settings = &self.selected().transcript.settings;
        let blockers = match section {
            Section::Mcp => settings.mcp.blockers(),
            Section::Skills => settings.skills.blockers(),
            Section::Memory => settings.memory.blockers(),
            Section::Context => settings.context.blockers(),
            _ => return false,
        };
        blockers.dirty || blockers.pending_effect
    }

    /// Starts reads for the open section when its data is missing, or all of them on F5.
    fn hub_load_missing(&mut self, force: bool) -> anyhow::Result<()> {
        let tab = self.selected_id();
        let motion = self.terminal_motion.choice;
        let mut refresh_motion = false;
        let mut operations = Vec::new();
        {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            let needed = hub.take_needs_load() || force;
            if !needed {
                return Ok(());
            }
            if !hub.config_writing && !hub.config_checking {
                if let Some(request) = &hub.config_request {
                    operations.push(Operation::CheckConfig(request.reference.clone()));
                }
            }
            if hub.tools_request.is_some() && !hub.tools_writing && !hub.tools_loading {
                operations.push(Operation::LoadTools);
            }
            if !hub.account_checking {
                if let Some((id, _, _)) = hub
                    .accounts_unknown
                    .as_ref()
                    .and_then(|change| change.operation.as_ref())
                {
                    operations.push(Operation::CheckAccount(id.clone()));
                }
            }
            match hub.section() {
                Section::Appearance => {
                    hub.motion = motion;
                    refresh_motion = force;
                }
                Section::Browser => {}
                Section::Machines => {
                    if (force || hub.config.is_none())
                        && !hub.config_loading
                        && !hub.config_writing
                        && (hub.modal.is_none() || hub.config_unknown.is_some())
                    {
                        operations.push(Operation::LoadConfig);
                    }
                    if (force || hub.paired_devices.is_none())
                        && hub.paired_read.is_none()
                        && hub.can_write().is_ok()
                    {
                        operations.push(Operation::LoadPairedDevices(new_operation_id()));
                    }
                }
                Section::Hooks => {
                    if hub.hooks.read.is_none() && hub.hooks.write.is_none() {
                        operations.push(Operation::Hooks(new_operation_id(), HooksOperation::List));
                    }
                }
                Section::Extensions => {
                    if (force || hub.extensions.page.is_none())
                        && hub.extensions.read.is_none()
                        && hub.extensions.write.is_none()
                    {
                        operations.push(Operation::Extension(
                            new_operation_id(),
                            ExtensionAction::List(None),
                        ));
                    }
                }
                Section::Bots => {
                    if !hub.connections_loading && hub.people_write.is_none() {
                        if let Some(people) = &hub.people {
                            if hub.connector_write.is_none()
                                && !people.inspection.reading
                                && people.draft.is_none()
                                && (force
                                    || (people.inspection.tab == ConnectionTab::Activity
                                        && people.inspection.activity.is_none()))
                            {
                                operations.push(Operation::InspectConnector(
                                    people.key.clone(),
                                    people.connection.clone(),
                                    0,
                                    people
                                        .inspection
                                        .submitted
                                        .as_ref()
                                        .map(|r| r.operation_id.clone()),
                                ));
                            }
                            if !people.options_loading && (force || !people.options_loaded) {
                                operations.push(Operation::LoadPeopleOptions(people.key.clone()));
                            }
                            if !people.loading
                                && (force || people.grants.is_none())
                                && people.draft.is_none()
                            {
                                operations.push(Operation::LoadPeople(
                                    people.key.clone(),
                                    connector_revision(&people.connection),
                                    None,
                                ));
                            }
                        } else if force || hub.connections.is_none() {
                            operations.push(Operation::LoadConnections);
                        }
                    }
                }
                Section::Pools => {
                    if (force || hub.pools.is_none())
                        && hub.pools_loading.is_none()
                        && hub.can_write().is_ok()
                    {
                        operations.push(Operation::LoadPools(new_operation_id()));
                    }
                    if force && hub.pool_routes_loading.is_none() {
                        if let Some(editor) = &hub.pool_editor {
                            operations.push(Operation::LoadPoolRoutes(editor.key.clone()));
                        }
                    }
                }
                Section::Diagnostics => {
                    if (force || hub.diagnostics.is_none()) && hub.diagnostics_request.is_none() {
                        operations.push(Operation::LoadDiagnostics(new_operation_id()));
                    }
                }
                Section::Updates => {
                    if (force || hub.installation.is_none()) && hub.update_request.is_none() {
                        operations.push(Operation::LoadInstallation(new_operation_id()));
                    }
                }
                Section::Network => {
                    if (force || hub.network.is_none())
                        && !hub.network_loading
                        && !hub.network_writing
                    {
                        operations.push(Operation::LoadNetwork);
                    }
                    if (force || hub.network_targets.is_none())
                        && hub.network_targets_read.is_none()
                    {
                        operations.push(Operation::LoadNetworkTargets(new_operation_id()));
                    }
                }
                Section::Chat => {
                    if (force || hub.device.is_none()) && !hub.device_loading && !hub.device_writing
                    {
                        if let Some(path) = &hub.device_path {
                            operations.push(Operation::LoadDevice(path.clone()));
                        }
                    }
                }
                Section::General
                | Section::ModelDefaults
                | Section::Agents
                | Section::Editor
                | Section::Search
                | Section::Mcp => {
                    if hub.section() == Section::Agents
                        && hub.tools.is_none()
                        && !hub.tools_loading
                        && hub.tools_request.is_none()
                    {
                        operations.push(Operation::LoadTools);
                    }
                    if hub.section() == Section::ModelDefaults && force {
                        hub.invalidate_catalog();
                        operations.push(Operation::LoadCatalog(new_operation_id()));
                    }
                    if hub.section() == Section::Agents
                        && hub.agent_models_loading.is_none()
                        && (force || !hub.agent_models_ready)
                    {
                        operations.push(Operation::LoadAgentModels(
                            hub.agent_draft
                                .as_ref()
                                .map_or_else(String::new, |d| d.key.clone()),
                        ));
                    }
                    if (force || hub.config().is_none())
                        && !hub.config_loading()
                        && !hub.config_writing()
                    {
                        operations.push(Operation::LoadConfig);
                    }
                }
                Section::Tools => {
                    if (force || hub.tools().is_none())
                        && !hub.tools_loading()
                        && !hub.tools_writing()
                        && hub.tools_request.is_none()
                    {
                        operations.push(Operation::LoadTools);
                    }
                }
                Section::Accounts => {
                    if (force || hub.groups().is_none())
                        && !hub.accounts_loading()
                        && !hub.accounts_writing()
                    {
                        operations.push(Operation::LoadAccounts(
                            inventory()
                                .into_iter()
                                .map(|group| group.provider)
                                .collect(),
                        ));
                    }
                }
                Section::Skills
                | Section::Memory
                | Section::Context
                | Section::Shortcuts
                | Section::Backup => {}
            }
        }
        for operation in operations {
            self.start_hub_job(tab, operation, None)?;
        }
        if refresh_motion {
            self.reload_terminal_motion();
        }
        if self.selected().transcript.settings.hub.section() == Section::Browser {
            self.load_browser_profiles()?;
        }
        Ok(())
    }

    fn reload_terminal_motion(&mut self) {
        if self.terminal_motion.loading
            || self
                .sessions
                .states()
                .any(|chat| chat.transcript.settings.hub.motion_writing)
        {
            return;
        }
        let (Some(path), Some(runtime)) = (&self.terminal_motion.path, &self.state.runtime) else {
            return;
        };
        let path = path.clone();
        let sender = self.sender.clone();
        self.terminal_motion.loading = true;
        runtime.spawn_blocking(move || {
            let choice = read_terminal(&path).ok().map(|record| record.motion());
            let _ = sender.send(Completion::TerminalMotion(choice));
        });
    }

    pub(in crate::tui) fn terminal_motion_reply(&mut self, choice: Option<MotionChoice>) {
        self.terminal_motion.loading = false;
        if let Some(choice) = choice {
            self.set_terminal_motion(choice);
        }
    }

    fn set_terminal_motion(&mut self, choice: MotionChoice) {
        self.terminal_motion.choice = choice;
        self.device.motion = choice;
        let tabs: Vec<_> = self.sessions.states().map(|chat| chat.id()).collect();
        for tab in tabs {
            if let Some(chat) = self.sessions.get_mut(tab) {
                chat.transcript.settings.hub.motion = choice;
            }
        }
    }

    /// Captures a request on the window's tab, records it, and runs it on the runtime.
    fn start_hub_job(
        &mut self,
        tab: crate::tui::events::TabId,
        operation: Operation,
        row: Option<Id>,
    ) -> anyhow::Result<()> {
        let kind = if operation.is_read() {
            RequestKind::View
        } else {
            RequestKind::Mutation
        };
        let owner = self.sessions.capture_request(tab, kind)?;
        let from = owner.selection_generation;
        if let Some(chat) = self.sessions.get_mut(tab) {
            chat.transcript.settings.hub.begin(&operation, row, from);
        }
        let sender = self.sender.clone();
        let job = Job { owner, operation };
        if let Some(runtime) = self.state.runtime.clone() {
            runtime.spawn(async move {
                let _ = sender.send(Completion::Hub(job.execute().await));
            });
        } else {
            let _ = sender.send(Completion::Hub(job.offline()));
        }
        Ok(())
    }

    pub(super) fn sync_hub_embedded(&mut self) {
        let settings = &mut self.selected_mut().transcript.settings;
        let visible = settings.hub.visible;
        let section = settings.hub.section();
        settings.mcp.visible = visible && section == Section::Mcp;
        settings.skills.visible = visible && section == Section::Skills;
        settings.memory.visible = visible && section == Section::Memory;
        settings.context.visible = visible && section == Section::Context;
    }

    fn embedded_open(&self, section: Section) -> bool {
        let settings = &self.selected().transcript.settings;
        match section {
            Section::Mcp => settings.mcp.visible,
            Section::Skills => settings.skills.visible,
            Section::Memory => settings.memory.visible,
            Section::Context => settings.context.visible,
            _ => false,
        }
    }

    /// While the window is open, the chat keeps no focus: keys go to the window.
    fn keep_hub_focus(&mut self) {
        let chat = self.selected_mut();
        if chat.transcript.settings.hub.visible {
            chat.transcript.focus = FocusTarget::Overlay;
        }
    }

    fn restore_chat_focus(&mut self) {
        let chat = self.selected_mut();
        chat.transcript.focus = chat.transcript.restore_focus;
    }

    fn hub_access(&self) -> AccessScope {
        self.selected().next_run_access()
    }

    pub(in crate::tui) fn hub_event(&mut self, event: &Event) -> anyhow::Result<Option<bool>> {
        let hub = &self.selected().transcript.settings.hub;
        if hub.browser.saving()
            && matches!(
                hub.modal(),
                Some(Modal::Text {
                    id: Id::BrowserAdd,
                    ..
                })
            )
        {
            return Ok(Some(false));
        }
        if hub.config_writing
            && matches!(hub.writing_row, Some(Id::DisplayName | Id::MachineName))
            && matches!(
                hub.modal(),
                Some(Modal::Text {
                    id: Id::DisplayName | Id::MachineName,
                    ..
                })
            )
            && !matches!(event, Event::Key(key)
                if key.code == KeyCode::Char('q') && key.modifiers.contains(KeyModifiers::CONTROL))
        {
            return Ok(Some(false));
        }
        if self.leader_editor_event(event) {
            return Ok(Some(false));
        }
        {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.section == Section::Machines
                && hub.can_write().is_err()
                && !matches!(event, Event::Key(key) if key.code == KeyCode::F(5)
                    || (key.code == KeyCode::Esc && !hub.config_writing
                        && matches!(hub.modal, Some(Modal::Text { id: Id::MachineName, .. }))))
            {
                return Ok(Some(false));
            }
            if hub.section == Section::Machines {
                if let Some(Modal::Text {
                    id: Id::MachineName,
                    editor,
                    ..
                }) = &hub.modal
                {
                    let name = editor.text();
                    if hub
                        .machine_name_base
                        .as_ref()
                        .and_then(|base| base.machine_name.as_deref())
                        .unwrap_or("")
                        != name
                    {
                        hub.machine_name_draft = Some(name.to_owned());
                    }
                }
            }
        }
        if self.selected().transcript.settings.hub.needs_load() {
            self.hub_load_missing(false)?;
        }
        if self
            .selected()
            .transcript
            .settings
            .hub
            .people_write
            .is_some()
        {
            return Ok(Some(false));
        }
        {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if let Some(Modal::Text {
                id: Id::ExtensionFile,
                editor,
                ..
            }) = &hub.modal
            {
                hub.extensions.source = editor.text().to_owned();
            }
            if matches!(event, Event::Key(key) if key.code == KeyCode::Esc)
                && matches!(
                    hub.modal,
                    Some(Modal::Text {
                        id: Id::ExtensionFile,
                        ..
                    })
                )
            {
                hub.extensions.read = None;
            }
            if hub.section == Section::Extensions && hub.extensions.write.is_some() {
                return Ok(Some(false));
            }
        }
        {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.section == Section::Hooks && hub.hooks.write.is_some() {
                return Ok(Some(false));
            }
            if let Some(Modal::Text {
                id: Id::HooksJson,
                editor,
                error,
                ..
            }) = hub.modal.as_mut()
            {
                let edited = match event {
                    Event::Paste(text) => {
                        if editor.text().len().saturating_add(text.len()) <= 1024 * 1024 {
                            editor.insert(text);
                        }
                        true
                    }
                    Event::Key(key)
                        if key.code == KeyCode::Enter
                            && key.modifiers.contains(KeyModifiers::SHIFT) =>
                    {
                        if editor.text().len() < 1024 * 1024 {
                            editor.insert("\n");
                        }
                        true
                    }
                    Event::Key(key)
                        if !matches!(
                            key.code,
                            KeyCode::Enter | KeyCode::Esc | KeyCode::PageUp | KeyCode::PageDown
                        ) && !(key.code == KeyCode::Char('q')
                            && key.modifiers.contains(KeyModifiers::CONTROL)) =>
                    {
                        super::super::input::edit_key(editor, key, 1024 * 1024);
                        true
                    }
                    _ => false,
                };
                if hub.hooks.source != editor.text() {
                    hub.hooks.source = editor.text().to_owned();
                    hub.hooks.preview = None;
                }
                if edited {
                    *error = None;
                    hub.clear_error(&Id::HooksPreview);
                    hub.clear_error(&Id::HooksCommit);
                    return Ok(Some(false));
                }
            }
        }
        let settings = &mut self.selected_mut().transcript.settings;
        let section = settings.hub.section();
        let pages = section.pages();
        if settings.hub.modal().is_none()
            && settings.hub.pool_editor.is_none()
            && !settings.hub.filtering
            && !pages.is_empty()
            && matches!(event, Event::Key(key) if key.modifiers == KeyModifiers::ALT
                && matches!(key.code, KeyCode::Left | KeyCode::Right))
        {
            let current = pages
                .iter()
                .position(|(page, _)| *page == section)
                .unwrap_or(0);
            let delta = if matches!(event, Event::Key(key) if key.code == KeyCode::Left) {
                pages.len() - 1
            } else {
                1
            };
            let next = pages[(current + delta) % pages.len()].0;
            settings.hub.select_section(next);
            settings.hub.focus_rows();
            self.hub_enter(next)?;
            self.keep_hub_focus();
            return Ok(Some(false));
        }
        if section.embedded() && settings.hub.filtering {
            if matches!(event, Event::Key(key) if key.code == KeyCode::Enter) {
                let query = settings
                    .hub
                    .filter
                    .as_ref()
                    .map_or(String::new(), |editor| editor.text().trim().to_lowercase());
                match section {
                    Section::Context => settings.context.find(&query),
                    Section::Memory => settings.memory.find(&query),
                    Section::Mcp => settings.mcp.find(&query),
                    Section::Skills => settings.skills.find(&query),
                    _ => {}
                }
                settings.hub.clear_filter();
                return Ok(Some(false));
            }
        } else if !matches!(event, Event::Mouse(_)) && section.embedded() && settings.hub.in_rows()
        {
            let search_on_slash = match section {
                Section::Context => settings.context.search_on_slash(),
                Section::Memory => settings.memory.search_on_slash(),
                Section::Mcp => settings.mcp.search_on_slash(),
                Section::Skills => settings.skills.search_on_slash(),
                _ => false,
            };
            if matches!(event, Event::Key(key) if key.code == KeyCode::Char('/')
                && (key.modifiers.contains(KeyModifiers::CONTROL) || search_on_slash))
            {
                settings.hub.start_filter();
                return Ok(Some(false));
            }
            return self.hub_embedded_event(section, event);
        }
        let access = self.hub_access();
        let action = match event {
            Event::Key(key) => self.hub_key(key, access),
            Event::Mouse(mouse) => self.hub_mouse(*mouse, access),
            Event::Paste(text) => {
                self.selected_mut().transcript.settings.hub.paste(text);
                Action::None
            }
            _ => Action::None,
        };
        let quit = self.hub_act(action)?;
        {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.modal.is_none() {
                hub.network_choice = None;
            }
            if let Some(Modal::Text {
                id: Id::ExtensionFile,
                editor,
                ..
            }) = &hub.modal
            {
                hub.extensions.source = editor.text().to_owned();
            }
        }
        self.sync_hub_embedded();
        self.keep_hub_focus();
        Ok(Some(quit))
    }

    fn hub_key(&mut self, key: &KeyEvent, access: AccessScope) -> Action {
        {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.section == Section::Pools
                && (hub.pool_save.is_some() || hub.pool_retire.is_some())
            {
                return Action::None;
            }
            if hub.section == Section::Pools
                && hub.modal.is_none()
                && !hub.filtering
                && hub.in_rows()
            {
                let rows = hub.visible_rows(access);
                if let Some(Id::PoolRoute(_, alias, index)) =
                    rows.get(hub.cursor).map(|row| &row.id)
                {
                    let (alias, index) = (*alias, *index);
                    if let Some(editor) = &mut hub.pool_editor {
                        let targets = &mut editor.request.draft.aliases[alias].targets;
                        if key.code == KeyCode::Delete {
                            let removed = targets.remove(index);
                            editor.remove_unused_member(&removed.provider_id, &removed.account_id);
                            return Action::None;
                        }
                        if key.modifiers.contains(KeyModifiers::ALT) {
                            let next = match key.code {
                                KeyCode::Up => index.checked_sub(1),
                                KeyCode::Down => {
                                    Some(index + 1).filter(|next| *next < targets.len())
                                }
                                _ => None,
                            };
                            if let Some(next) = next {
                                targets.swap(index, next);
                                for (priority, target) in targets.iter_mut().enumerate() {
                                    target.priority = Some(priority as u16);
                                }
                                hub.cursor =
                                    (hub.cursor as isize + next as isize - index as isize) as usize;
                                return Action::None;
                            }
                        }
                    }
                }
            }
        }
        let max_scroll = if matches!(
            key.code,
            KeyCode::Up | KeyCode::Down | KeyCode::PageUp | KeyCode::PageDown
        ) {
            super::render::geometry(self.viewport)
                .and_then(|geometry| {
                    self.selected()
                        .transcript
                        .settings
                        .hub
                        .modal()
                        .map(|modal| super::render::modal_scroll_max(modal, geometry.pane))
                })
                .unwrap_or(0)
        } else {
            0
        };
        self.selected_mut()
            .transcript
            .settings
            .hub
            .key(key, access, max_scroll)
    }

    /// Keys in an embedded screen go to that screen. It closes back to the section list.
    fn hub_embedded_event(
        &mut self,
        section: Section,
        event: &Event,
    ) -> anyhow::Result<Option<bool>> {
        let was_open = self.embedded_open(section);
        let result = match section {
            Section::Mcp => self.mcp_settings_event(event)?,
            Section::Skills => self.skills_settings_event(event)?,
            Section::Memory => self.memory_settings_event(event)?,
            _ => self.context_settings_event(event)?,
        };
        if was_open && !self.embedded_open(section) {
            self.selected_mut().transcript.settings.hub.focus_sections();
        }
        self.sync_hub_embedded();
        self.keep_hub_focus();
        Ok(result)
    }

    fn hub_mouse(&mut self, mouse: MouseEvent, access: AccessScope) -> Action {
        if self.selected().transcript.settings.hub.modal().is_some() {
            return Action::None;
        }
        let Some(geometry) = super::render::geometry(self.viewport) else {
            return Action::None;
        };
        let (x, y) = (mouse.column, mouse.row);
        let hub = &mut self.selected_mut().transcript.settings.hub;
        match mouse.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                if inside(geometry.search, x, y) {
                    if !hub.filtering {
                        hub.start_filter();
                    }
                    return Action::None;
                }
                if inside(geometry.sections, x, y) {
                    if hub.filtering {
                        return Action::None;
                    }
                    hub.focus_sections();
                    if let Some(section) = super::render::section_at(&geometry, hub.section(), y) {
                        if section != hub.section() {
                            hub.select_section(section);
                            return Action::Section(section);
                        }
                    }
                    return Action::None;
                }
                if hub.pool_editor.is_none() && !hub.filtering {
                    if let Some(section) =
                        super::render::page_at(geometry.pane, hub.section(), x, y)
                    {
                        hub.select_section(section);
                        hub.focus_rows();
                        return Action::Section(section);
                    }
                }
                let pane = super::render::page_body(geometry.pane, hub.section());
                if inside(pane, x, y) && !hub.section().embedded() {
                    let rows = hub.visible_rows(access);
                    let target = super::render::row_at(pane, &rows, hub.cursor(), y, hub.section);
                    if let Some((index, row)) = target
                        .and_then(|index| rows.get(index).map(|row| (index, row)))
                        .filter(|(_, row)| row.selectable())
                    {
                        hub.focus_rows();
                        let clears_filter =
                            matches!(row.id, Id::ThisDevice | Id::AddPool | Id::Pool(_));
                        if index == hub.cursor() && !(hub.filtering && clears_filter) {
                            return Action::Activate {
                                id: row.id.clone(),
                                space: false,
                            };
                        }
                        hub.set_cursor(index);
                    }
                }
                Action::None
            }
            MouseEventKind::ScrollUp | MouseEventKind::ScrollDown => {
                let delta = if mouse.kind == MouseEventKind::ScrollUp {
                    -1
                } else {
                    1
                };
                if inside(geometry.sections, x, y) && !hub.filtering {
                    hub.focus_sections();
                    hub.wheel(delta, access)
                } else if inside(geometry.pane, x, y) && !hub.section().embedded() {
                    hub.focus_rows();
                    hub.wheel(delta, access)
                } else {
                    Action::None
                }
            }
            _ => Action::None,
        }
    }

    fn hub_act(&mut self, action: Action) -> anyhow::Result<bool> {
        match action {
            Action::None => {}
            Action::Close => {
                self.selected_mut().transcript.settings.hub.hide();
                self.sync_hub_embedded();
                self.restore_chat_focus();
            }
            Action::Quit => return Ok(self.guarded_quit()),
            Action::Reload => self.hub_load_missing(true)?,
            Action::Section(section) => self.hub_enter(section)?,
            Action::Activate { id, space } => self.hub_activate(id, space)?,
            Action::Choose { id, value } => self.hub_choose(id, value)?,
            Action::Submit { id, text } => self.hub_submit(id, text)?,
            Action::ListChanged { id, items, cursor } => {
                self.hub_list_changed(id, items, cursor)?
            }
            Action::CombineChanged(model) => self.hub_config_change(
                Id::Search(SearchRow::Combine),
                Change::Search(search_settings::Change::Combine(model)),
            )?,
            Action::Confirm(id) => self.hub_confirm(id)?,
        }
        Ok(false)
    }

    fn hub_hooks_activate(&mut self, id: Id) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.can_write().is_err() {
            return Ok(());
        }
        match id {
            Id::HooksImport | Id::HooksJson => {
                hub.hooks.importing = true;
                if hub.hooks.retry.is_none() {
                    let source = hub.hooks.source.clone();
                    hub.open_text(Id::HooksJson, "Hooks as JSON", &source, false);
                }
            }
            Id::HooksCancel => {
                hub.hooks.importing = false;
                // Going back must not erase the preview needed to reconcile
                // an unconfirmed import. Only explicit discard does that.
                if hub.hooks.retry.is_none() {
                    hub.hooks.source.clear();
                    hub.hooks.preview = None;
                    hub.clear_error(&Id::HooksPreview);
                    hub.clear_error(&Id::HooksCommit);
                }
                hub.cursor = 0;
            }
            Id::HooksDiscard => {
                if hub.hooks.retry.take().is_some() {
                    hub.hooks.source.clear();
                    hub.hooks.preview = None;
                    hub.hooks.importing = false;
                    hub.cursor = 0;
                    hub.clear_error(&Id::HooksCommit);
                    hub.set_status("Import not confirmed. Check the hook list.");
                    return self.start_hub_job(
                        self.selected_id(),
                        Operation::Hooks(new_operation_id(), HooksOperation::List),
                        None,
                    );
                }
            }
            Id::HooksPreview if hub.hooks.retry.is_none() => {
                let parsed = serde_json::from_str::<Vec<HookDraft>>(&hub.hooks.source);
                match parsed {
                    Ok(drafts)
                        if (1..=32).contains(&drafts.len())
                            && drafts.iter().all(|d| {
                                d.schema_version == HOOK_SCHEMA_VERSION
                                    && !d.name.trim().is_empty()
                                    && d.name.len() <= 256
                                    && !d.name.chars().any(char::is_control)
                                    && d.timeout_seconds > 0
                                    && d.timeout_seconds
                                        <= if matches!(d.action, HookAction::Check { .. }) {
                                            300
                                        } else {
                                            30
                                        }
                                    && (d.event.is_gate()
                                        || d.failure_policy == HookFailurePolicy::Warn)
                            }) =>
                    {
                        hub.hooks.preview = Some(drafts);
                        hub.clear_error(&Id::HooksPreview);
                    }
                    Ok(drafts) if drafts.is_empty() || drafts.len() > 32 => {
                        hub.set_error(Id::HooksPreview, "Paste a list of 1–32 hooks.".into());
                    }
                    _ => hub.set_error(
                        Id::HooksPreview,
                        "Check the hooks JSON and try again".into(),
                    ),
                }
            }
            Id::HooksCommit => {
                if let Some(drafts) = hub.hooks.preview.clone() {
                    let source = hub.hooks.source.clone();
                    let retry = hub.hooks.retry.clone();
                    return self.start_hub_job(
                        self.selected_id(),
                        Operation::Hooks(
                            new_operation_id(),
                            HooksOperation::Import(source, drafts, retry),
                        ),
                        Some(id),
                    );
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn hub_extension_activate(&mut self, id: Id) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.can_write().is_err() || hub.extensions.read.is_some() {
            return Ok(());
        }
        let state = &mut hub.extensions;
        let mut operation = None;
        match &id {
            Id::Extension(key) => {
                state.selected = state
                    .page
                    .as_ref()
                    .and_then(|p| p.items.iter().find(|v| &v.reference.id == key))
                    .cloned();
                state.versions = None;
                state.confirmed = None;
                hub.cursor = 0;
            }
            Id::ExtensionFile | Id::ExtensionUpdate => {
                let source = state.source.clone();
                hub.open_text(Id::ExtensionFile, "Extension from file", &source, false);
            }
            Id::ExtensionCancel => {
                state.preview = None;
                state.source.clear();
                state.confirmed = None;
                hub.cursor = 0;
            }
            Id::ExtensionBack => {
                state.selected = None;
                state.versions = None;
                state.confirmed = None;
                hub.cursor = 0;
            }
            Id::ExtensionMore => {
                if let Some(after) = state.page.as_ref().and_then(|p| p.next_after.clone()) {
                    operation = Some(ExtensionAction::List(Some(after)));
                }
            }
            Id::ExtensionVersions | Id::ExtensionOlder => {
                if let Some(view) = &state.selected {
                    let before = if id == Id::ExtensionOlder {
                        state.versions.as_ref().and_then(|p| p.next_before)
                    } else {
                        None
                    };
                    operation = Some(ExtensionAction::Versions(view.reference.clone(), before));
                }
            }
            Id::ExtensionEnabled | Id::ExtensionInstructions | Id::ExtensionTool(_) => {
                if let Some(view) = &state.selected {
                    let mut request = ConfigureExtension {
                        reference: view.reference.clone(),
                        policy_revision: view.policy_revision,
                        enabled: view.enabled,
                        allowed_tools: view.allowed_tools.clone(),
                        instructions_granted: view.instructions_granted,
                    };
                    match &id {
                        Id::ExtensionEnabled => request.enabled = !request.enabled,
                        Id::ExtensionInstructions if view.kind == ExtensionKind::Instructions => {
                            request.instructions_granted = !request.instructions_granted;
                        }
                        Id::ExtensionTool(tool) if view.available_tools.contains(tool) => {
                            if request.allowed_tools.contains(tool) {
                                request.allowed_tools.retain(|granted| granted != tool);
                            } else {
                                request.allowed_tools.push(tool.clone());
                            }
                        }
                        _ => return Ok(()),
                    }
                    operation = Some(ExtensionAction::Configure(request));
                }
            }
            Id::ExtensionAdd => {
                if let Some(preview) = &state.preview {
                    state.confirmed = Some(ExtensionAction::Install(preview.request.clone()));
                    hub.open_confirm(id.clone(), "Add extension?".into());
                }
            }
            Id::ExtensionRestore(revision) => {
                if let Some(view) = &state.selected {
                    state.confirmed = Some(ExtensionAction::Restore(RollbackExtension {
                        reference: view.reference.clone(),
                        version_revision: *revision,
                    }));
                    hub.open_confirm(id.clone(), format!("Restore install {revision}?"));
                }
            }
            Id::ExtensionUninstall => {
                if let Some(view) = &state.selected {
                    state.confirmed = Some(ExtensionAction::Uninstall(view.reference.clone()));
                    hub.open_confirm(id.clone(), "Uninstall this?".into());
                }
            }
            _ => {}
        }
        if let Some(action) = operation {
            self.start_hub_job(
                self.selected_id(),
                Operation::Extension(new_operation_id(), action),
                Some(id),
            )?;
        }
        Ok(())
    }

    /// The row that an activation names, as it is shown now.
    fn hub_row(&self, id: &Id) -> Option<Row> {
        let access = self.hub_access();
        self.selected()
            .transcript
            .settings
            .hub
            .rows(access)
            .into_iter()
            .find(|row| &row.id == id)
    }

    pub(super) fn hub_activate(&mut self, id: Id, space: bool) -> anyhow::Result<()> {
        let Some(row) = self.hub_row(&id) else {
            return Ok(());
        };
        if !row.enabled
            && matches!(
                self.selected().transcript.settings.hub.section(),
                Section::Browser
                    | Section::Backup
                    | Section::Shortcuts
                    | Section::Extensions
                    | Section::Hooks
                    | Section::Machines
                    | Section::General
                    | Section::ModelDefaults
                    | Section::Search
                    | Section::Tools
                    | Section::Editor
            )
        {
            return Ok(());
        }
        if !row.enabled
            && matches!(
                id,
                Id::CheckUpdate
                    | Id::AddService
                    | Id::ServiceRoute(_)
                    | Id::AgentField(..)
                    | Id::Connection(_)
                    | Id::ConnectionField(..)
                    | Id::PeopleBack
                    | Id::AddPerson
                    | Id::Person(_)
                    | Id::MorePeople
                    | Id::PersonField(..)
                    | Id::Attempt(AttemptRow::Check | AttemptRow::Paste)
            )
        {
            return Ok(());
        }
        if !row.enabled {
            self.selected_mut()
                .transcript
                .settings
                .hub
                .set_status(row.hint.clone().unwrap_or_else(|| row.value.clone()));
            return Ok(());
        }
        match &id {
            Id::ThisDevice => return self.open_settings_hub(Section::Machines),
            Id::RetryConfig => {
                let hub = &self.selected().transcript.settings.hub;
                if hub.config_retry_available && !hub.config_writing && !hub.config_checking {
                    if let Some(request) = hub.config_request.clone() {
                        return self.start_hub_job(
                            self.selected_id(),
                            Operation::SaveConfig(request),
                            hub.config_unknown.clone(),
                        );
                    }
                }
            }
            Id::AbandonToolsSave => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.tools_can_abandon && hub.tools_request.is_some() && !hub.tools_loading {
                    hub.tools_request = None;
                    hub.tools_can_abandon = false;
                    if let Some(row) = hub.tools_unknown.take() {
                        hub.clear_error(&row);
                    }
                    hub.set_status("Save not confirmed. Showing the current tools.");
                }
            }
            Id::AbandonAccountWrite => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_abandon_account_write() {
                    hub.accounts_unknown = None;
                    hub.account_can_abandon = false;
                    hub.account_unknown_row = None;
                    hub.clear_save_notice();
                    hub.set_status("Account change not confirmed.");
                }
            }
            Id::DisplayName => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                let name = hub
                    .config()
                    .map(|config| config.preferences.display_name.clone())
                    .unwrap_or_default();
                hub.open_text(id, "Your name", &name, false);
            }
            Id::MachineName => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                let Some(config) = hub.config.clone() else {
                    return Ok(());
                };
                let name = config.machine_name.clone().unwrap_or_default();
                hub.machine_name_base = Some(config);
                hub.open_text(id, "Machine name", &name, false);
                return Ok(());
            }
            Id::PairedDevices => {
                return self.start_hub_job(
                    self.selected_id(),
                    Operation::LoadPairedDevices(new_operation_id()),
                    None,
                );
            }
            Id::RevokeDevice(device_id) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if let Some(device) = hub
                    .paired_devices
                    .as_ref()
                    .and_then(|devices| {
                        devices
                            .iter()
                            .find(|device| &device.id == device_id && device.enabled)
                    })
                    .cloned()
                {
                    let question = format!("Revoke {}?", device.name);
                    hub.confirmed_device = Some(device);
                    hub.open_confirm(id, question);
                }
                return Ok(());
            }
            Id::HooksImport
            | Id::HooksJson
            | Id::HooksPreview
            | Id::HooksCommit
            | Id::HooksCancel
            | Id::HooksDiscard => {
                return self.hub_hooks_activate(id);
            }
            Id::Extension(_)
            | Id::ExtensionFile
            | Id::ExtensionAdd
            | Id::ExtensionBack
            | Id::ExtensionUpdate
            | Id::ExtensionCancel
            | Id::ExtensionMore
            | Id::ExtensionVersions
            | Id::ExtensionOlder
            | Id::ExtensionRestore(_)
            | Id::ExtensionUninstall
            | Id::ExtensionEnabled
            | Id::ExtensionInstructions
            | Id::ExtensionTool(_) => {
                return self.hub_extension_activate(id);
            }
            Id::ConnectionField(key, field) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err() {
                    return Ok(());
                }
                let Some(people) = hub
                    .people
                    .as_mut()
                    .filter(|p| &p.key == key && p.draft.is_none())
                else {
                    return Ok(());
                };
                let inspection = &mut people.inspection;
                let operation = match field {
                    ConnectionField::Tab => {
                        let current = inspection.tab.label();
                        hub.open_choice(id.clone(), &row.label, Some(current));
                        None
                    }
                    ConnectionField::Destination => {
                        hub.open_choice(id.clone(), "Send to", None);
                        None
                    }
                    ConnectionField::Message => {
                        let text = inspection.text.clone();
                        hub.open_text(id.clone(), "Message", &text, false);
                        None
                    }
                    ConnectionField::NewTest => {
                        if inspection.test_finished() && !inspection.reading {
                            inspection.clear_test();
                            hub.cursor = 1;
                        }
                        None
                    }
                    ConnectionField::Cancel => {
                        if inspection.submitted.is_none() {
                            *inspection = Inspection::default();
                        }
                        inspection.tab = ConnectionTab::People;
                        hub.cursor = 1;
                        None
                    }
                    ConnectionField::Check => {
                        inspection.check = None;
                        inspection.check_failed = false;
                        Some(Operation::CheckConnector(
                            key.clone(),
                            people.connection.clone(),
                        ))
                    }
                    ConnectionField::More => inspection
                        .activity
                        .as_ref()
                        .filter(|page| page.has_more && !inspection.reading)
                        .map(|page| {
                            Operation::InspectConnector(
                                key.clone(),
                                people.connection.clone(),
                                page.next,
                                inspection
                                    .submitted
                                    .as_ref()
                                    .map(|r| r.operation_id.clone()),
                            )
                        }),
                    ConnectionField::Send => {
                        let Some(destination) = inspection.destination.clone() else {
                            return Ok(());
                        };
                        inspection.confirmed = Some(TestConnectorMessage {
                            operation_id: new_operation_id(),
                            connection: connector_revision(&people.connection),
                            expected_binding_revision: people.connection.binding.revision,
                            destination,
                            text: inspection.text.clone(),
                        });
                        hub.modal = Some(Modal::Confirm {
                            id: id.clone(),
                            question: "Send a test message?".into(),
                            scroll: 0,
                        });
                        None
                    }
                };
                hub.clear_error(&id);
                if let Some(operation) = operation {
                    self.start_hub_job(self.selected_id(), operation, Some(id.clone()))?;
                }
                return Ok(());
            }
            Id::Connection(_)
            | Id::PeopleBack
            | Id::AddPerson
            | Id::Person(_)
            | Id::MorePeople
            | Id::PersonField(..) => return self.hub_people_activate(id),
            Id::AddAgent | Id::Agent(_) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.agent_draft.is_some() || hub.can_write().is_err() {
                    return Ok(());
                }
                if let Ok(baseline) = hub.config_ready().cloned() {
                    let profile = match &id {
                        Id::Agent(agent) => {
                            baseline.agents.iter().find(|a| &a.id == agent).cloned()
                        }
                        Id::AddAgent if baseline.agents.len() < 128 => Some(StoredAgent {
                            id: new_operation_id(),
                            name: String::new(),
                            is_main_agent: false,
                            is_subagent: true,
                            description: String::new(),
                            icon: String::new(),
                            provider: String::new(),
                            model: String::new(),
                            default_thinking_variant: ThinkingVariant::Default.label().into(),
                            prompt: String::new(),
                            tools: None,
                            tail: None,
                            model_selection: None,
                        }),
                        _ => None,
                    };
                    if let Some(profile) = profile {
                        let key = new_operation_id();
                        hub.agent_draft = Some(AgentDraft {
                            key: key.clone(),
                            tool_mode: rows::agent_tool_mode(&profile),
                            profile,
                            baseline,
                        });
                        hub.set_cursor(2);
                        self.start_hub_job(
                            self.selected_id(),
                            Operation::LoadAgentModels(key),
                            None,
                        )?;
                    }
                }
            }
            Id::AgentField(key, field) => return self.hub_agent_field(key.clone(), *field),
            Id::AddPool
            | Id::Pool(_)
            | Id::PoolName(_)
            | Id::PoolAdd(_)
            | Id::PoolRoute(..)
            | Id::PoolRouting(..)
            | Id::PoolSave
            | Id::PoolCancel
            | Id::PoolDelete => return self.hub_pool_activate(id, space),
            Id::BrowserAdd | Id::BrowserDefault | Id::BrowserAgent | Id::BrowserReload => {
                return self.browser_activate(id);
            }
            Id::LeaderKey => self.open_leader_editor(),
            Id::ImportFile
            | Id::ImportApply
            | Id::ImportDiscard
            | Id::ImportCollision(_)
            | Id::ImportBot => return self.backup_activate(id),
            Id::CheckDiagnostics => {
                if self
                    .selected()
                    .transcript
                    .settings
                    .hub
                    .diagnostics_request
                    .is_none()
                {
                    self.start_hub_job(
                        self.selected_id(),
                        Operation::LoadDiagnostics(new_operation_id()),
                        None,
                    )?;
                }
            }
            Id::ExportDiagnostics => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_ok() && hub.diagnostics_request.is_none() {
                    hub.open_text(Id::ExportDiagnostics, "Export", "", false);
                }
            }
            Id::DiagnosticFact(index) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if let Some((label, value)) = hub.diagnostics_facts().get(*index) {
                    hub.set_modal(Some(Modal::Info {
                        title: "Diagnostics".into(),
                        lines: vec![label.clone(), value.clone()],
                        scroll: 0,
                    }));
                }
            }
            Id::CheckUpdate => {
                if let Some(metadata) = &self.selected().transcript.settings.hub.installation {
                    self.start_hub_job(
                        self.selected_id(),
                        Operation::CheckUpdate(metadata.revision, new_operation_id()),
                        None,
                    )?;
                }
            }
            Id::AddService | Id::ServiceRoute(_) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err() || hub.network_loading || hub.proxy_draft.is_some() {
                    return Ok(());
                }
                hub.network_choice = hub.network.clone();
                hub.open_choice(id.clone(), &row.label, row.choice.as_deref());
            }
            Id::Proxy => {
                self.selected_mut().transcript.settings.hub.open_choice(
                    id.clone(),
                    &row.label,
                    row.choice.as_deref(),
                );
            }
            Id::AddProxy | Id::ProxyEndpoint(_) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err() || hub.network_loading || hub.proxy_draft.is_some() {
                    return Ok(());
                }
                let Some(baseline) = hub.network.clone() else {
                    return Ok(());
                };
                let index = match id {
                    Id::ProxyEndpoint(index) => Some(index),
                    _ => None,
                };
                let endpoint = match index {
                    Some(index) => baseline.configuration.proxies[index].clone(),
                    None => ProxyEndpoint {
                        id: new_operation_id(),
                        label: String::new(),
                        url: String::new(),
                        username: None,
                        password: None,
                        bypass_hosts: Vec::new(),
                    },
                };
                let proxy_id = endpoint.id.clone();
                hub.proxy_draft = Some(ProxyDraft {
                    endpoint,
                    index,
                    baseline,
                });
                hub.proxy_secrets.clear();
                hub.clear_error(&Id::ProxyField(ProxyField::Save));
                hub.clear_error(&Id::ProxyField(ProxyField::Remove));
                hub.set_cursor(1);
                self.start_hub_job(
                    self.selected_id(),
                    Operation::LoadProxySecrets(proxy_id),
                    None,
                )?;
            }
            Id::ProxyField(field) => self.hub_proxy_field(*field)?,
            Id::CheckNetwork => {
                if let Some(saved) = &self.selected().transcript.settings.hub.network {
                    self.start_hub_job(
                        self.selected_id(),
                        Operation::CheckNetwork(saved.revision),
                        Some(id),
                    )?;
                }
            }
            Id::Model => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.catalog().is_some() {
                    hub.open_choice(Id::Model, &row.label, None);
                } else {
                    hub.set_pending_model();
                    if !hub.catalog_loading() {
                        let tab = self.selected_id();
                        self.start_hub_job(tab, Operation::LoadCatalog(new_operation_id()), None)?;
                    }
                }
            }
            Id::Effort
            | Id::EditorChoice
            | Id::Access
            | Id::Codemode
            | Id::Transcript(_)
            | Id::ReduceMotion
            | Id::Search(SearchRow::Mode)
            | Id::Connect { .. } => {
                self.selected_mut().transcript.settings.hub.open_choice(
                    id.clone(),
                    &row.label,
                    row.choice.as_deref(),
                );
            }
            Id::AddToolRule | Id::RuleApproval | Id::RuleTarget(_) => {
                self.selected_mut().transcript.settings.hub.open_choice(
                    id.clone(),
                    &row.label,
                    row.choice.as_deref(),
                );
            }
            Id::ToolRule(tool) => self.hub_edit_rule(tool.clone()),
            Id::RuleCancel => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                hub.rule_draft = None;
                hub.set_cursor(0);
            }
            Id::RuleSave | Id::RuleRemove => {
                let hub = &self.selected().transcript.settings.hub;
                if let Some(draft) = &hub.rule_draft {
                    let mut policy = draft.baseline.policy.clone();
                    policy.rules.retain(|rule| rule.tool != draft.rule.tool);
                    if id == Id::RuleSave {
                        policy.rules.push(draft.rule.clone());
                    }
                    let request = SaveToolPolicy {
                        expected_revision: draft.baseline.revision,
                        policy,
                    };
                    self.start_hub_job(
                        self.selected_id(),
                        Operation::SaveTools(request),
                        Some(id),
                    )?;
                }
            }
            Id::AddLanguage | Id::Language(_) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.language_draft.is_none() && hub.can_write().is_ok() {
                    if let Ok(baseline) = hub.config_ready().cloned() {
                        let index = match id {
                            Id::Language(index) => Some(index),
                            _ => None,
                        };
                        let choice = match index {
                            Some(index) => baseline
                                .preferences
                                .editor
                                .language_servers
                                .get(index)
                                .cloned(),
                            None => Some(kanto_contracts::configuration::LanguageServerChoice {
                                language: String::new(),
                                server_id: None,
                                formatting: true,
                                diagnostics: true,
                            }),
                        };
                        if let Some(choice) = choice {
                            hub.language_draft = Some(LanguageDraft {
                                choice,
                                index,
                                baseline,
                            });
                            hub.set_cursor(1);
                        }
                    }
                }
            }
            Id::EditorCommand | Id::Shell => self.hub_open_program(id == Id::Shell),
            Id::ProgramField(field) => self.hub_program_field(*field)?,
            Id::LanguageField(field) => self.hub_language_field(*field)?,
            Id::Editor(flag) => {
                let current = self
                    .selected()
                    .transcript
                    .settings
                    .hub
                    .config()
                    .map(|config| {
                        let editor = &config.preferences.editor;
                        match flag {
                            EditorFlag::Vim => editor.vim_mode,
                            EditorFlag::CodeTools => editor.code_tools,
                            EditorFlag::FormatAfterEdits => editor.format_after_edits,
                        }
                    });
                if let Some(current) = current {
                    self.hub_config_change(id.clone(), Change::Editor(*flag, !current))?;
                }
            }
            Id::Tool(_) | Id::ToolGroup(_) => {
                if space {
                    let enabled =
                        self.selected()
                            .transcript
                            .settings
                            .hub
                            .tools()
                            .is_none_or(|view| {
                                id.tool_members(view)
                                    .iter()
                                    .all(|tool| Owner::tool_rule(view, tool).approval.is_on())
                            });
                    self.hub_tool_change(id.clone(), Some(!enabled), None)?;
                } else {
                    self.selected_mut().transcript.settings.hub.open_choice(
                        id.clone(),
                        &row.label,
                        None,
                    );
                }
            }
            Id::AddAccount => {
                self.selected_mut().transcript.settings.hub.open_choice(
                    Id::AddAccount,
                    "Add account",
                    None,
                );
            }
            Id::Account { .. } | Id::Connect { .. } => {
                self.selected_mut().transcript.settings.hub.open_choice(
                    id.clone(),
                    &row.label,
                    None,
                );
            }
            Id::Refresh { provider, account } => {
                self.hub_account_action(provider.clone(), account.clone(), "refresh")?;
            }
            Id::Attempt(AttemptRow::Check) => {
                let hub = &self.selected().transcript.settings.hub;
                if let Some(attempt) = hub
                    .attempt()
                    .filter(|_| !hub.accounts_writing && !hub.oauth_checking)
                {
                    let operation = Operation::OAuthStatus(attempt.id.clone());
                    let tab = self.selected_id();
                    self.start_hub_job(tab, operation, Some(id.clone()))?;
                }
            }
            Id::Attempt(AttemptRow::Paste) => {
                self.selected_mut().transcript.settings.hub.open_text(
                    id.clone(),
                    "Paste the redirect URL",
                    "",
                    false,
                );
            }
            Id::Search(SearchRow::Providers) => {
                let Some(saved) = self.selected().transcript.settings.hub.search().cloned() else {
                    return Ok(());
                };
                self.selected_mut().transcript.settings.hub.open_list(
                    id.clone(),
                    &row.label,
                    saved.providers,
                );
            }
            Id::Search(SearchRow::Overrides) => {
                let Some(saved) = self.selected().transcript.settings.hub.search().cloned() else {
                    return Ok(());
                };
                let items = saved
                    .model_overrides
                    .into_iter()
                    .map(|(model, provider)| ListItem::Override { model, provider })
                    .collect();
                self.selected_mut().transcript.settings.hub.open_list_items(
                    id.clone(),
                    &row.label,
                    items,
                );
            }
            Id::Search(SearchRow::Combine) => {
                let Some(saved) = self.selected().transcript.settings.hub.search().cloned() else {
                    return Ok(());
                };
                self.selected_mut()
                    .transcript
                    .settings
                    .hub
                    .open_search_combine(saved.combine_model.as_ref());
            }
            Id::Attempt(AttemptRow::Link) => {
                self.selected_mut().transcript.settings.hub.open_link()
            }
            Id::Note
            | Id::Credential { .. }
            | Id::Rename { .. }
            | Id::ConfirmConnection { .. }
            | Id::ConfirmOAuth { .. } => {}
        }
        Ok(())
    }

    fn hub_people_activate(&mut self, id: Id) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.can_write().is_err() {
            return Ok(());
        }
        let operation = match &id {
            Id::Connection(id) => {
                if hub
                    .people
                    .as_ref()
                    .is_some_and(|p| p.draft.is_some() || p.inspection.dirty())
                {
                    return Ok(());
                }
                let Some(view) = hub
                    .connections
                    .as_ref()
                    .and_then(|items| items.iter().find(|v| &v.definition.id == id))
                    .cloned()
                else {
                    return Ok(());
                };
                let key = new_operation_id();
                let operation = Operation::LoadPeople(key.clone(), connector_revision(&view), None);
                let options = Operation::LoadPeopleOptions(key.clone());
                hub.people = Some(People {
                    key,
                    connection: view,
                    grants: None,
                    inspection: Inspection::default(),
                    loading: false,
                    options_loading: false,
                    options_loaded: false,
                    routes: Vec::new(),
                    projects: Vec::new(),
                    draft: None,
                });
                hub.cursor = 0;
                self.start_hub_job(self.selected_id(), operation, None)?;
                Some(options)
            }
            Id::PeopleBack => {
                if hub
                    .people
                    .as_ref()
                    .is_none_or(|p| p.draft.is_none() && !p.inspection.dirty())
                {
                    hub.people = None;
                    hub.cursor = 0;
                    Some(Operation::LoadConnections)
                } else {
                    None
                }
            }
            Id::MorePeople => hub.people.as_ref().filter(|p| !p.loading).map(|p| {
                Operation::LoadPeople(
                    p.key.clone(),
                    connector_revision(&p.connection),
                    p.grants.as_ref().and_then(|g| g.next_after.clone()),
                )
            }),
            Id::AddPerson | Id::Person(_) => {
                let Some(people) = hub
                    .people
                    .as_mut()
                    .filter(|p| p.draft.is_none() && !p.loading)
                else {
                    return Ok(());
                };
                let grant = match &id {
                    Id::Person(id) => people
                        .grants
                        .as_ref()
                        .and_then(|p| p.items.iter().find(|g| &g.id == id)),
                    _ => None,
                };
                let (grant_id, expected_revision, restrictions) = if let Some(grant) = grant {
                    (
                        Some(grant.id.clone()),
                        Some(grant.revision),
                        grant.restrictions.clone(),
                    )
                } else {
                    let Some(destination) = people
                        .connection
                        .definition
                        .draft
                        .access
                        .destinations
                        .first()
                    else {
                        return Ok(());
                    };
                    (
                        None,
                        None,
                        ConnectorRestrictions {
                            destination: destination.clone(),
                            sender_id: String::new(),
                            project_directory_id: None,
                            inference: ExactInference {
                                provider_id: String::new(),
                                account_id: String::new(),
                                model_id: String::new(),
                            },
                            tools: Default::default(),
                            limits: kanto_contracts::tasks::TaskLimits {
                                model_attempts: 0,
                                tool_calls: 0,
                                elapsed_seconds: 0,
                                parallel_workers: 0,
                            },
                        },
                    )
                };
                people.draft = Some(PersonDraft {
                    key: new_operation_id(),
                    id: grant_id,
                    confirmed: None,
                    request: SaveSenderGrant {
                        connection: connector_revision(&people.connection),
                        expected_revision,
                        restrictions,
                        confirmed: true,
                    },
                });
                hub.cursor = 2;
                None
            }
            Id::PersonField(key, field) => {
                let Some(people) = &mut hub.people else {
                    return Ok(());
                };
                let Some(draft) = people.draft.as_mut().filter(|d| &d.key == key) else {
                    return Ok(());
                };
                let value = &mut draft.request.restrictions;
                match field {
                    PersonField::Cancel => {
                        people.draft = None;
                        hub.cursor = 0;
                    }
                    PersonField::Tool(tool) => {
                        if !value.tools.remove(tool) {
                            value.tools.insert(*tool);
                        }
                    }
                    PersonField::Save => {
                        let access = &people.connection.definition.draft.access;
                        if value.validate().is_err()
                            || !access.destinations.contains(&value.destination)
                            || !access.sender_ids.contains(&value.sender_id)
                        {
                            hub.set_error(id, "Check the person, chat, model and limits.".into());
                            return Ok(());
                        }
                        draft.confirmed = Some(draft.request.clone());
                        hub.open_confirm(id, "Allow this person to start work?".into());
                    }
                    PersonField::Revoke => {
                        draft.confirmed = Some(draft.request.clone());
                        hub.open_confirm(id, "Revoke sender permission?".into());
                    }
                    PersonField::Chat | PersonField::Model | PersonField::Project => {
                        let title = match field {
                            PersonField::Chat => "Chat",
                            PersonField::Model => "Model",
                            _ => "Project",
                        };
                        if !hub.choice_options(&id).is_empty() {
                            hub.open_choice(id, title, None);
                        }
                    }
                    _ => {
                        let (title, initial) = match field {
                            PersonField::Sender => ("User ID", value.sender_id.clone()),
                            PersonField::ModelCalls => {
                                ("Model calls", value.limits.model_attempts.to_string())
                            }
                            PersonField::ToolCalls => {
                                ("Tool calls", value.limits.tool_calls.to_string())
                            }
                            PersonField::Seconds => {
                                ("Time limit", value.limits.elapsed_seconds.to_string())
                            }
                            _ => return Ok(()),
                        };
                        hub.open_text(id, title, &initial, false);
                    }
                }
                None
            }
            _ => None,
        };
        if let Some(operation) = operation {
            self.start_hub_job(self.selected_id(), operation, None)?;
        }
        Ok(())
    }

    fn hub_pool_activate(&mut self, id: Id, space: bool) -> anyhow::Result<()> {
        let tab = self.selected_id();
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.can_write().is_err() {
            return Ok(());
        }
        match id {
            Id::AddPool if hub.pool_editor.is_none() && hub.pool_read.is_none() => {
                let key = new_operation_id();
                hub.pool_editor = Some(PoolEditor {
                    key: key.clone(),
                    default_provider: None,
                    request: SavePool {
                        pool_id: None,
                        expected_revision: 0,
                        draft: PoolDraft::default(),
                    },
                });
                hub.pool_routes.clear();
                hub.cursor = 0;
                hub.filter = None;
                hub.filtering = false;
                self.start_hub_job(tab, Operation::LoadPoolRoutes(key), None)?;
            }
            Id::Pool(id) if hub.pool_editor.is_none() && hub.pool_read.is_none() => {
                self.start_hub_job(tab, Operation::LoadPool(new_operation_id(), id), None)?;
            }
            Id::PoolCancel => {
                hub.pool_editor = None;
                hub.pool_routes.clear();
                hub.pool_routes_loading = None;
                hub.modal = None;
                hub.cursor = 0;
            }
            Id::PoolName(key) => {
                if let Some(editor) = &hub.pool_editor {
                    if editor.key == key {
                        let name = editor.request.draft.label.clone();
                        hub.open_text(Id::PoolName(key), "Name", &name, false);
                    }
                }
            }
            Id::PoolRouting(ref key, field) => {
                let Some(editor) = &hub.pool_editor else {
                    return Ok(());
                };
                if &editor.key != key {
                    return Ok(());
                }
                match field {
                    PoolRouting::Concurrency => {
                        let value = field.value(&editor.request.draft);
                        hub.open_text(id, field.label(), &value, false);
                    }
                    _ => {
                        let options = hub.choice_options(&id);
                        let value = field.value(&editor.request.draft);
                        let cursor = options.iter().position(|o| o.value == value).unwrap_or(0);
                        hub.modal = Some(Modal::Choice {
                            id,
                            title: field.label().into(),
                            options,
                            cursor,
                        });
                    }
                }
            }
            Id::PoolSave => {
                if let Some(editor) = &hub.pool_editor {
                    if !editor.request.draft.label.trim().is_empty() {
                        let operation =
                            Operation::SavePool(editor.key.clone(), editor.request.clone());
                        self.start_hub_job(tab, operation, Some(Id::PoolSave))?;
                    }
                }
            }
            Id::PoolDelete => {
                if hub
                    .pool_editor
                    .as_ref()
                    .is_some_and(|e| e.request.pool_id.is_some())
                {
                    hub.open_confirm(Id::PoolDelete, "Delete this pool?".into());
                }
            }
            Id::PoolRoute(ref key, alias, index) if space => {
                if let Some(editor) = &mut hub.pool_editor {
                    if &editor.key == key {
                        if let Some(target) = editor
                            .request
                            .draft
                            .aliases
                            .get_mut(alias)
                            .and_then(|a| a.targets.get_mut(index))
                        {
                            target.enabled = !target.enabled;
                        }
                    }
                }
            }
            Id::PoolAdd(_) | Id::PoolRoute(..) => {
                let options = hub.pool_route_options(&id);
                if !options.is_empty() {
                    hub.modal = Some(Modal::Choice {
                        id,
                        title: "Add account".into(),
                        options,
                        cursor: 0,
                    });
                }
            }
            _ => {}
        }
        Ok(())
    }

    fn hub_agent_field(&mut self, key: String, field: AgentField) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.can_write().is_err() {
            return Ok(());
        }
        let Some(draft) = hub.agent_draft.as_ref().filter(|d| d.key == key) else {
            return Ok(());
        };
        let id = Id::AgentField(key.clone(), field);
        match field {
            AgentField::Name
            | AgentField::Description
            | AgentField::Instructions
            | AgentField::ReminderPath
            | AgentField::ReminderEvery => {
                let (label, value) = match field {
                    AgentField::Name => ("Name", draft.profile.name.clone()),
                    AgentField::Description => {
                        ("When to use it", draft.profile.description.clone())
                    }
                    AgentField::Instructions => ("Instructions", draft.profile.prompt.clone()),
                    AgentField::ReminderPath => {
                        let Some(tail) = &draft.profile.tail else {
                            return Ok(());
                        };
                        ("Path", tail.path.clone())
                    }
                    AgentField::ReminderEvery => {
                        let Some(tail) = &draft.profile.tail else {
                            return Ok(());
                        };
                        ("Re-read every", tail.every_turns.to_string())
                    }
                    _ => unreachable!(),
                };
                hub.open_text(id, label, &value, false);
            }
            AgentField::Reminder => {
                let tail = &mut hub.agent_draft.as_mut().unwrap().profile.tail;
                *tail = if tail.is_some() {
                    None
                } else {
                    Some(Default::default())
                };
            }
            AgentField::Tools => {
                let current = draft.tool_mode;
                hub.open_choice(id, "Tools", Some(current));
            }
            AgentField::ToolGroup(index) => {
                if draft.tool_mode != "custom" {
                    return Ok(());
                }
                let Some((_, members)) = rows::AGENT_TOOL_GROUPS.get(index) else {
                    return Ok(());
                };
                let Some(view) = &hub.tools else {
                    return Ok(());
                };
                let available: Vec<String> = view
                    .tools
                    .iter()
                    .filter(|tool| members.contains(&tool.as_str()))
                    .cloned()
                    .collect();
                let Some(tools) = &mut hub.agent_draft.as_mut().unwrap().profile.tools else {
                    return Ok(());
                };
                if tools.iter().any(|tool| members.contains(&tool.as_str())) {
                    tools.retain(|tool| !members.contains(&tool.as_str()));
                } else {
                    tools.extend(available);
                }
            }
            AgentField::Duplicate => {
                if draft.baseline.agents.len() >= 128 || draft.profile.name.len() > 507 {
                    return Ok(());
                }
                let draft = hub.agent_draft.as_mut().unwrap();
                draft.key = new_operation_id();
                draft.profile.id = new_operation_id();
                draft.profile.name.push_str(" copy");
                hub.agent_models_loading = None;
                hub.needs_load = true;
                hub.set_cursor(1);
            }
            AgentField::Delete => hub.open_confirm(id, format!("Delete {}?", draft.profile.name)),
            AgentField::Main => hub.agent_draft.as_mut().unwrap().profile.is_main_agent ^= true,
            AgentField::Subagent => {
                let last = draft.profile.is_subagent
                    && !hub.config.as_ref().is_some_and(|config| {
                        config.agents.iter().any(|other| {
                            other.id != draft.profile.id
                                && other.is_subagent
                                && hub.agent_model(other).is_some()
                        })
                    });
                if last {
                    hub.open_confirm(id, "Turn off the last subagent?".into());
                } else {
                    hub.agent_draft.as_mut().unwrap().profile.is_subagent ^= true;
                }
            }
            AgentField::Model | AgentField::Effort => {
                if !draft.profile.is_subagent {
                    return Ok(());
                }
                let current = (field == AgentField::Effort)
                    .then(|| draft.profile.default_thinking_variant.clone());
                hub.open_choice(
                    id,
                    if field == AgentField::Model {
                        "Model"
                    } else {
                        "Reasoning"
                    },
                    current.as_deref(),
                );
            }
            AgentField::Cancel => {
                hub.agent_draft = None;
                hub.agent_models_loading = None;
                hub.set_cursor(0);
            }
            AgentField::Save => {
                let Ok(mut request) = hub.config_ready().cloned() else {
                    return Ok(());
                };
                if request.revision != draft.baseline.revision {
                    hub.set_error(
                        id,
                        "Agents changed elsewhere. Close this and try again.".into(),
                    );
                    return Ok(());
                }
                request = draft.baseline.clone();
                if draft.profile.name.trim().is_empty() {
                    let name = Id::AgentField(key, AgentField::Name);
                    hub.open_text(name, "Name", "", false);
                    return Ok(());
                }
                if let Some(profile) = request.agents.iter_mut().find(|a| a.id == draft.profile.id)
                {
                    *profile = draft.profile.clone();
                } else if request.agents.len() < 128 {
                    request.agents.push(draft.profile.clone());
                } else {
                    return Ok(());
                }
                self.save_hub_config(request, id)?;
            }
        }
        Ok(())
    }

    fn hub_proxy_field(&mut self, field: ProxyField) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.can_write().is_err() {
            return Ok(());
        }
        let Some(draft) = &hub.proxy_draft else {
            return Ok(());
        };
        let id = Id::ProxyField(field);
        match field {
            ProxyField::Name | ProxyField::Address | ProxyField::Username => {
                let value = match field {
                    ProxyField::Name => draft.endpoint.label.clone(),
                    ProxyField::Address => draft.endpoint.url.clone(),
                    _ => draft.endpoint.username.clone().unwrap_or_default(),
                };
                // An address may be pasted with credentials: keep input masked until accepted.
                hub.open_text(id, field.label(), &value, field == ProxyField::Address);
            }
            ProxyField::Password => {
                if !hub.proxy_secrets_loading {
                    let current = draft
                        .endpoint
                        .password
                        .as_ref()
                        .map(|reference| reference.id.clone());
                    hub.open_choice(id, field.label(), current.as_deref());
                }
            }
            ProxyField::Bypass => {
                hub.open_list(id, field.label(), draft.endpoint.bypass_hosts.clone())
            }
            ProxyField::Cancel => {
                hub.proxy_draft = None;
                hub.proxy_secrets.clear();
                hub.set_cursor(0);
            }
            ProxyField::Save | ProxyField::Remove => {
                if hub.network_loading || hub.network.as_ref() != Some(&draft.baseline) {
                    return Ok(());
                }
                let mut configuration = draft.baseline.configuration.clone();
                match (draft.index, field) {
                    (Some(index), ProxyField::Remove) => {
                        let used = |binding: &EgressBinding| {
                            *binding == EgressBinding::Proxy(draft.endpoint.id.clone())
                        };
                        if used(&configuration.default_egress)
                            || configuration
                                .overrides
                                .iter()
                                .any(|route| used(&route.binding))
                        {
                            return Ok(());
                        }
                        configuration.proxies.remove(index);
                    }
                    (Some(index), _) => configuration.proxies[index] = draft.endpoint.clone(),
                    (None, ProxyField::Save) => configuration.proxies.push(draft.endpoint.clone()),
                    _ => return Ok(()),
                }
                let request = SaveNetworkSettingsRequest {
                    expected_revision: draft.baseline.revision,
                    configuration,
                };
                self.start_hub_job(
                    self.selected_id(),
                    Operation::SaveNetwork(request),
                    Some(id),
                )?;
            }
        }
        Ok(())
    }

    fn hub_open_program(&mut self, shell: bool) {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.can_write().is_err() || hub.config_loading || hub.program_draft.is_some() {
            return;
        }
        if let Some(baseline) = hub.config().cloned() {
            let editor = &baseline.preferences.editor;
            let command = if shell {
                &editor.shell
            } else {
                &editor.external_editor
            };
            hub.program_draft = Some(ProgramDraft {
                shell,
                command: command
                    .clone()
                    .unwrap_or(kanto_contracts::configuration::EditorCommand {
                        executable: String::new(),
                        arguments: Vec::new(),
                    }),
                baseline,
            });
            hub.modal = None;
            hub.set_cursor(1);
        }
    }

    fn hub_program_field(&mut self, field: ProgramField) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.can_write().is_err() {
            return Ok(());
        }
        let Some(draft) = &hub.program_draft else {
            return Ok(());
        };
        match field {
            ProgramField::Program | ProgramField::Arguments => {
                let (title, text) = if field == ProgramField::Program {
                    ("Program", draft.command.executable.clone())
                } else {
                    (
                        "Arguments (JSON array)",
                        program_arguments_text(&draft.command.arguments),
                    )
                };
                hub.open_text(Id::ProgramField(field), title, &text, false);
            }
            ProgramField::Cancel => {
                hub.program_draft = None;
                hub.set_cursor(0);
            }
            ProgramField::Save => {
                if hub.config_loading || hub.config.as_ref() != Some(&draft.baseline) {
                    return Ok(());
                }
                let mut request = draft.baseline.clone();
                let command = (!draft.command.executable.is_empty()).then(|| draft.command.clone());
                if command.as_ref().is_some_and(|command| !command.valid())
                    || (command.is_none() && !draft.command.arguments.is_empty())
                {
                    return Ok(());
                }
                if draft.shell {
                    request.preferences.editor.shell = command;
                } else {
                    request.preferences.editor.external_editor = command;
                }
                self.save_hub_config(request, Id::ProgramField(field))?;
            }
        }
        Ok(())
    }

    fn hub_language_field(&mut self, field: LanguageField) -> anyhow::Result<()> {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.can_write().is_err() {
            return Ok(());
        }
        let Some(draft) = &mut hub.language_draft else {
            return Ok(());
        };
        match field {
            LanguageField::Language | LanguageField::Server => {
                let (label, value) = if field == LanguageField::Language {
                    ("Language", draft.choice.language.clone())
                } else {
                    ("Server", draft.choice.server_id.clone().unwrap_or_default())
                };
                hub.open_text(Id::LanguageField(field), label, &value, false);
            }
            LanguageField::Formatting => draft.choice.formatting = !draft.choice.formatting,
            LanguageField::Diagnostics => draft.choice.diagnostics = !draft.choice.diagnostics,
            LanguageField::Cancel => {
                hub.language_draft = None;
                hub.set_cursor(0);
            }
            LanguageField::Save | LanguageField::Remove => {
                if hub.config_loading || hub.config.as_ref() != Some(&draft.baseline) {
                    return Ok(());
                }
                let mut request = draft.baseline.clone();
                let choices = &mut request.preferences.editor.language_servers;
                match (draft.index, field) {
                    (Some(index), LanguageField::Remove) => {
                        choices.remove(index);
                    }
                    (Some(index), _) => choices[index] = draft.choice.clone(),
                    (None, LanguageField::Save) => choices.push(draft.choice.clone()),
                    _ => return Ok(()),
                }
                if request.preferences.editor.valid() {
                    self.save_hub_config(request, Id::LanguageField(field))?;
                }
            }
        }
        Ok(())
    }

    fn hub_edit_rule(&mut self, tool: String) {
        let hub = &mut self.selected_mut().transcript.settings.hub;
        if hub.rule_draft.is_some() || hub.can_write().is_err() {
            return;
        }
        if let Ok(view) = hub.tools_ready() {
            if !view.tools.contains(&tool)
                && !view.policy.rules.iter().any(|rule| rule.tool == tool)
            {
                return;
            }
            let rule = Owner::tool_rule(view, &tool);
            hub.rule_draft = Some(RuleDraft {
                rule,
                baseline: view.clone(),
            });
            hub.set_cursor(1);
        }
    }

    fn hub_choose(&mut self, id: Id, value: String) -> anyhow::Result<()> {
        if matches!(id, Id::BrowserDefault | Id::BrowserAgent) {
            return self.browser_choose(id, value);
        }
        if matches!(id, Id::ImportBot | Id::ImportCollision(_)) {
            return self.backup_choose(id, value);
        }
        if id == Id::ReduceMotion {
            let hub = &self.selected().transcript.settings.hub;
            if hub.can_write().is_err()
                || hub.section() != Section::Appearance
                || self.terminal_motion.loading
            {
                return Ok(());
            }
            if self
                .sessions
                .states()
                .any(|chat| chat.transcript.settings.hub.motion_writing)
            {
                return Ok(());
            }
            let choice = match value.as_str() {
                "System" => MotionChoice::System,
                "On" => MotionChoice::On,
                "Off" => MotionChoice::Off,
                _ => return Ok(()),
            };
            let operation = Operation::SaveMotion(self.terminal_motion.path.clone(), choice);
            return self.start_hub_job(self.selected_id(), operation, Some(id));
        }
        if id == Id::EditorChoice {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err()
                || hub.config_loading
                || hub.program_draft.is_some()
                || !hub
                    .choice_options(&id)
                    .iter()
                    .any(|option| option.value == value)
            {
                return Ok(());
            }
            if value == "custom" {
                self.hub_open_program(false);
            } else if let Some(mut request) = hub.config().cloned() {
                request.preferences.editor.external_editor =
                    (value != "builtin").then(|| kanto_contracts::configuration::EditorCommand {
                        executable: value,
                        arguments: vec!["--wait".into()],
                    });
                self.save_hub_config(request, id)?;
            }
            return Ok(());
        }
        if let Id::ConnectionField(key, field) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err() || !hub.choice_options(&id).iter().any(|o| o.value == value)
            {
                return Ok(());
            }
            let Some(people) = hub
                .people
                .as_mut()
                .filter(|p| &p.key == key && p.draft.is_none())
            else {
                return Ok(());
            };
            match field {
                ConnectionField::Tab => {
                    let Some(tab) = ConnectionTab::ALL
                        .into_iter()
                        .find(|tab| tab.label() == value)
                    else {
                        return Ok(());
                    };
                    people.inspection.tab = tab;
                    hub.cursor = 1;
                    hub.needs_load = true;
                }
                ConnectionField::Destination if !people.inspection.test_locked() => {
                    people.inspection.destination = value
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| {
                            people
                                .connection
                                .definition
                                .draft
                                .access
                                .destinations
                                .get(i)
                        })
                        .cloned();
                    people.inspection.confirmed = None;
                }
                _ => return Ok(()),
            }
            hub.modal = None;
            return self.hub_load_missing(false);
        }
        if let Id::PersonField(key, field) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err() || !hub.choice_options(&id).iter().any(|o| o.value == value)
            {
                return Ok(());
            }
            let Some(people) = &mut hub.people else {
                return Ok(());
            };
            let Some(draft) = people.draft.as_mut().filter(|d| &d.key == key) else {
                return Ok(());
            };
            match field {
                PersonField::Chat => {
                    if let Some(destination) = value.parse::<usize>().ok().and_then(|i| {
                        people
                            .connection
                            .definition
                            .draft
                            .access
                            .destinations
                            .get(i)
                    }) {
                        draft.request.restrictions.destination = destination.clone();
                    }
                }
                PersonField::Model => {
                    if let Ok(inference) = serde_json::from_str::<ExactInference>(&value) {
                        draft.request.restrictions.inference = inference;
                    }
                }
                PersonField::Project => {
                    draft.request.restrictions.project_directory_id =
                        (!value.is_empty()).then_some(value);
                }
                _ => {}
            }
            hub.modal = None;
            return Ok(());
        }
        if let Id::AgentField(key, field) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err()
                || !hub
                    .choice_options(&id)
                    .iter()
                    .any(|option| option.value == value)
                || !hub.agent_draft.as_ref().is_some_and(|d| {
                    &d.key == key && (d.profile.is_subagent || matches!(field, AgentField::Tools))
                })
            {
                return Ok(());
            }
            match field {
                AgentField::Tools => {
                    let Some(view) = &hub.tools else {
                        return Ok(());
                    };
                    let draft = hub.agent_draft.as_mut().unwrap();
                    draft.profile.tools = match value.as_str() {
                        "all" => None,
                        "read" => Some(rows::agent_read_tools()),
                        "custom" => Some(
                            draft
                                .profile
                                .tools
                                .clone()
                                .unwrap_or_else(|| view.tools.clone()),
                        ),
                        _ => return Ok(()),
                    };
                    draft.tool_mode = match value.as_str() {
                        "all" => "all",
                        "read" => "read",
                        _ => "custom",
                    };
                }
                AgentField::Model => {
                    let Some(choice) = value
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| hub.agent_models.get(i))
                    else {
                        return Ok(());
                    };
                    let profile = &mut hub.agent_draft.as_mut().unwrap().profile;
                    match &choice.selection {
                        ModelSelection::Direct {
                            provider_id,
                            model_id,
                            ..
                        } => {
                            profile.provider = provider_id.clone();
                            profile.model = model_id.clone();
                        }
                        ModelSelection::PoolAlias { .. } => {
                            profile.provider.clear();
                            profile.model.clear();
                        }
                    }
                    profile.model_selection = Some(choice.selection.clone());
                    if !choice
                        .efforts
                        .iter()
                        .any(|effort| effort.label() == profile.default_thinking_variant)
                    {
                        profile.default_thinking_variant = ThinkingVariant::Default.label().into();
                    }
                }
                AgentField::Effort => {
                    hub.agent_draft
                        .as_mut()
                        .unwrap()
                        .profile
                        .default_thinking_variant = value
                }
                _ => {}
            }
            return Ok(());
        }
        if let Id::PoolRouting(key, field) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_ok() {
                if let Some(editor) = &mut hub.pool_editor {
                    if &editor.key == key {
                        field.choose(&mut editor.request.draft, &value);
                    }
                }
            }
            return Ok(());
        }
        if matches!(id, Id::PoolAdd(_) | Id::PoolRoute(..)) {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err()
                || !hub.pool_route_options(&id).iter().any(|o| o.value == value)
            {
                return Ok(());
            }
            let Some(choice) = value
                .parse::<usize>()
                .ok()
                .and_then(|i| hub.pool_routes.get(i))
                .cloned()
            else {
                return Ok(());
            };
            let editor = hub.pool_editor.as_mut().unwrap();
            let draft = &mut editor.request.draft;
            let (alias_index, target_index) = match id {
                Id::PoolRoute(_, alias, target) => (alias, Some(target)),
                _ => {
                    if draft.aliases.is_empty() {
                        draft.aliases.push(AliasDraft {
                            id: None,
                            slug: draft.slug.clone(),
                            label: draft.label.clone(),
                            declared_identity: choice.model.clone(),
                            requirements: CapabilityRequirements::default(),
                            targets: Vec::new(),
                        });
                    }
                    let alias = draft
                        .aliases
                        .iter()
                        .position(|a| {
                            a.targets.iter().any(|t| t.model_id == choice.model)
                                || (a.targets.is_empty() && a.declared_identity == choice.model)
                        })
                        .unwrap_or(0);
                    (alias, None)
                }
            };
            if !draft
                .members
                .iter()
                .any(|m| m.provider_id == choice.provider && m.account_id == choice.account)
            {
                draft.members.push(PoolMember {
                    provider_id: choice.provider.clone(),
                    account_id: choice.account.clone(),
                    enabled: true,
                    priority: draft.members.len() as u16,
                    weight: 1,
                });
            }
            let targets = &mut draft.aliases[alias_index].targets;
            let previous = target_index.map(|index| {
                (
                    targets[index].provider_id.clone(),
                    targets[index].account_id.clone(),
                )
            });
            if let Some(index) = target_index {
                let target = &mut targets[index];
                target.provider_id = choice.provider;
                target.account_id = choice.account;
                target.model_id = choice.model;
                target.protocol = choice.protocol;
            } else {
                targets.push(TargetDraft {
                    id: None,
                    provider_id: choice.provider,
                    account_id: choice.account,
                    model_id: choice.model,
                    protocol: choice.protocol,
                    enabled: true,
                    priority: Some(targets.len() as u16),
                    weight: None,
                });
            }
            if let Some((provider, account)) = previous {
                editor.remove_unused_member(&provider, &account);
            }
            return Ok(());
        }
        match &id {
            Id::AddService | Id::ServiceRoute(_) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                let Some(saved) = hub.network_choice.take() else {
                    return Ok(());
                };
                if hub.can_write().is_err()
                    || hub.network_loading
                    || hub.proxy_draft.is_some()
                    || hub.network.as_ref() != Some(&saved)
                    || !hub
                        .choice_options(&id)
                        .iter()
                        .any(|option| option.value == value)
                {
                    return Ok(());
                }
                let mut configuration = saved.configuration.clone();
                match &id {
                    Id::AddService => {
                        let Ok(scope) = serde_json::from_str::<NetworkScope>(&value) else {
                            return Ok(());
                        };
                        configuration.overrides.push(NetworkOverride {
                            scope,
                            binding: EgressBinding::Inherit,
                        });
                    }
                    Id::ServiceRoute(scope) => {
                        let Some(index) = configuration
                            .overrides
                            .iter()
                            .position(|route| &route.scope == scope)
                        else {
                            return Ok(());
                        };
                        if value == "remove" {
                            configuration.overrides.remove(index);
                        } else {
                            configuration.overrides[index].binding = match value.as_str() {
                                "inherit" => EgressBinding::Inherit,
                                "direct" => EgressBinding::Direct,
                                _ => {
                                    let Some(proxy) = value.strip_prefix("proxy:") else {
                                        return Ok(());
                                    };
                                    EgressBinding::Proxy(proxy.to_owned())
                                }
                            };
                        }
                    }
                    _ => unreachable!(),
                }
                if configuration != saved.configuration {
                    self.start_hub_job(
                        self.selected_id(),
                        Operation::SaveNetwork(SaveNetworkSettingsRequest {
                            expected_revision: saved.revision,
                            configuration,
                        }),
                        Some(id),
                    )?;
                }
            }
            Id::Proxy => {
                let hub = &self.selected().transcript.settings.hub;
                if hub.can_write().is_err()
                    || hub.network_loading
                    || hub.proxy_draft.is_some()
                    || !hub
                        .choice_options(&id)
                        .iter()
                        .any(|option| option.value == value)
                {
                    return Ok(());
                }
                let Some(saved) = &hub.network else {
                    return Ok(());
                };
                let mut configuration = saved.configuration.clone();
                configuration.default_egress = match value.as_str() {
                    "inherit" => EgressBinding::Inherit,
                    "direct" => EgressBinding::Direct,
                    _ => {
                        let Some(proxy_id) = value.strip_prefix("proxy:") else {
                            return Ok(());
                        };
                        EgressBinding::Proxy(proxy_id.to_owned())
                    }
                };
                if configuration != saved.configuration {
                    let request = SaveNetworkSettingsRequest {
                        expected_revision: saved.revision,
                        configuration,
                    };
                    self.start_hub_job(
                        self.selected_id(),
                        Operation::SaveNetwork(request),
                        Some(id),
                    )?;
                }
            }
            Id::ProxyField(ProxyField::Password) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err()
                    || !hub
                        .choice_options(&id)
                        .iter()
                        .any(|option| option.value == value)
                {
                    return Ok(());
                }
                let reference = hub
                    .proxy_secrets
                    .iter()
                    .find(|secret| secret.reference.id == value)
                    .map(|secret| secret.reference.clone());
                if let Some(draft) = &mut hub.proxy_draft {
                    draft.endpoint.password = reference;
                }
            }
            Id::AddToolRule => self.hub_edit_rule(value),
            Id::RuleApproval => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_ok() {
                    if let Some(draft) = &mut hub.rule_draft {
                        match value.as_str() {
                            "allow" => draft.rule.set_approval(ToolApproval::Default),
                            "block" => draft.rule.set_approval(ToolApproval::Off),
                            "always_allow" => draft.rule.set_approval(ToolApproval::AlwaysAllow),
                            _ => {}
                        }
                    }
                }
            }
            Id::RuleTarget(target) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err() {
                    return Ok(());
                }
                if let Some(draft) = &mut hub.rule_draft {
                    let values = target.values(&mut draft.rule);
                    if value == "any" {
                        *values = None;
                    } else if value == "only" {
                        let items = values.get_or_insert_with(Vec::new).clone();
                        hub.open_list(id.clone(), target.label(), items);
                    }
                }
            }
            Id::Transcript(row) => {
                let hub = &self.selected().transcript.settings.hub;
                if hub.can_write().is_err() || hub.device_loading {
                    return Ok(());
                }
                if let (Some(path), Some(saved)) = (&hub.device_path, &hub.device) {
                    if let Some(request) = row.change(saved, &value) {
                        let operation = Operation::SaveDevice(path.clone(), request);
                        self.start_hub_job(self.selected_id(), operation, Some(id.clone()))?;
                    }
                }
            }
            Id::Model => {
                if let Ok(index) = value.parse::<usize>() {
                    self.hub_config_change(id.clone(), Change::Model(index))?;
                }
            }
            Id::Effort => {
                if let Some(variant) = rows::effort_from_key(&value) {
                    self.hub_config_change(id.clone(), Change::Effort(variant))?;
                }
            }
            Id::Codemode => {
                if let Some(mode) = rows::codemode_from_key(&value) {
                    self.hub_config_change(id.clone(), Change::Codemode(mode))?;
                }
            }
            Id::Access => match crate::access::parse(&value) {
                // Like /access, the choice applies to the next message. Nothing is saved.
                Ok(scope) => self.selected_mut().context.selected_access = Some(scope),
                Err(error) => self
                    .selected_mut()
                    .transcript
                    .settings
                    .hub
                    .set_status(error),
            },
            Id::Tool(_) | Id::ToolGroup(_) => {
                let choice = match value.as_str() {
                    "block" => ToolApproval::Off,
                    "always_allow" => ToolApproval::AlwaysAllow,
                    _ => ToolApproval::Default,
                };
                self.hub_tool_change(id.clone(), None, Some(choice))?;
            }
            Id::AddAccount => self.hub_sign_in(value, None, None)?,
            Id::Account {
                provider,
                id: account,
            } => {
                let (provider, account) = (provider.clone(), account.clone());
                self.hub_account_action(provider, account, &value)?;
            }
            Id::Search(SearchRow::Mode) => {
                if let Some(mode) = search_settings::mode_from_key(&value) {
                    self.hub_config_change(
                        id.clone(),
                        Change::Search(search_settings::Change::Mode(mode)),
                    )?;
                }
            }
            Id::Connect {
                provider,
                id: account,
            } => {
                let (provider, account) = (provider.clone(), account.clone());
                // A choice is "method" or "method@region".
                let (method, region) = value.split_once('@').unwrap_or((value.as_str(), ""));
                if let Some(warning) = unofficial_warning(&provider, method) {
                    self.selected_mut().transcript.settings.hub.open_confirm(
                        Id::ConfirmConnection {
                            provider,
                            account,
                            method: method.into(),
                            region: region.into(),
                        },
                        warning.into(),
                    );
                } else {
                    self.hub_connect_method(provider, account, method, region)?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub(super) fn hub_submit(&mut self, id: Id, text: String) -> anyhow::Result<()> {
        if id == Id::BrowserAdd {
            return self.add_browser_profile(text);
        }
        if id == Id::ImportFile {
            return self.backup_preview_file(text);
        }
        if id == Id::DisplayName {
            let name = text.trim();
            if name.chars().count() > 64 || name.chars().any(char::is_control) {
                self.selected_mut()
                    .transcript
                    .settings
                    .hub
                    .text_error("Use up to 64 characters.");
                return Ok(());
            }
            return self.hub_config_change(id, Change::DisplayName(name.into()));
        }
        if id == Id::MachineName {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err()
                || !matches!(&hub.modal, Some(Modal::Text { id: Id::MachineName, editor, .. }) if editor.text() == text)
            {
                return Ok(());
            }
            if !kanto_contracts::configuration::valid_machine_name(&text) {
                hub.text_error("Use 1–64 characters.");
                return Ok(());
            }
            let (Some(base), Some(latest)) = (&hub.machine_name_base, &hub.config) else {
                return Ok(());
            };
            let changed = base.machine_name != latest.machine_name;
            let mut request = latest.clone();
            hub.machine_name_draft = Some(text.clone());
            hub.machine_name_base = Some(request.clone());
            if changed {
                let saved = request.machine_name.as_deref().unwrap_or("(not set)");
                hub.text_error(&format!("Saved name: {saved}. Enter again to replace it."));
                return Ok(());
            }
            request.machine_name = Some(text.trim().into());
            return self.save_hub_config(request, id);
        }
        if let Id::ProgramField(field @ (ProgramField::Program | ProgramField::Arguments)) = id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err()
                || !matches!(&hub.modal, Some(Modal::Text { id: current, editor, .. }) if current == &id && editor.text() == text)
            {
                return Ok(());
            }
            let Some(draft) = &mut hub.program_draft else {
                return Ok(());
            };
            if field == ProgramField::Program {
                if text.len() > 4096 || text.chars().any(char::is_control) {
                    return Ok(());
                }
                draft.command.executable = text.trim().into();
            } else {
                let Ok(arguments) = serde_json::from_str::<Vec<String>>(&text) else {
                    hub.text_error("Use a JSON array of argument strings.");
                    return Ok(());
                };
                if arguments.len() > 32
                    || arguments
                        .iter()
                        .any(|arg| arg.len() > 4096 || arg.contains('\0'))
                {
                    hub.text_error("Check the number and length of the arguments.");
                    return Ok(());
                }
                draft.command.arguments = arguments;
            }
            hub.modal = None;
            return Ok(());
        }
        if id == Id::HooksJson {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_ok()
                && hub.hooks.importing
                && hub.hooks.retry.is_none()
                && matches!(&hub.modal, Some(Modal::Text { id: Id::HooksJson, editor, .. }) if editor.text() == text)
            {
                if hub.hooks.source != text {
                    hub.hooks.source = text;
                    hub.hooks.preview = None;
                }
                hub.modal = None;
                hub.focus_rows();
                hub.cursor = 0;
            }
            return Ok(());
        }
        if id == Id::ExtensionFile {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err()
                || hub.extensions.read.is_some()
                || !matches!(&hub.modal, Some(Modal::Text { id: Id::ExtensionFile, editor, .. }) if editor.text() == text)
            {
                return Ok(());
            }
            hub.extensions.source = text.clone();
            let replacing = hub
                .extensions
                .selected
                .as_ref()
                .map(|v| v.reference.clone());
            return self.start_hub_job(
                self.selected_id(),
                Operation::Extension(
                    new_operation_id(),
                    ExtensionAction::Preview(text, replacing),
                ),
                Some(id),
            );
        }
        if let Id::ConnectionField(key, ConnectionField::Message) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err()
                || !matches!(&hub.modal, Some(Modal::Text { id: current, .. }) if current == &id)
            {
                return Ok(());
            }
            let Some(people) = hub
                .people
                .as_mut()
                .filter(|p| &p.key == key && !p.inspection.test_locked())
            else {
                return Ok(());
            };
            if text.chars().count() > people.connection.definition.draft.service.message_limit() {
                hub.text_error("Message is too long.");
                return Ok(());
            }
            people.inspection.text = text;
            people.inspection.confirmed = None;
            hub.modal = None;
            return Ok(());
        }
        if let Id::PersonField(key, field) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err()
                || !matches!(&hub.modal, Some(Modal::Text { id: current, .. }) if current == &id)
            {
                return Ok(());
            }
            let Some(draft) = hub
                .people
                .as_mut()
                .and_then(|p| p.draft.as_mut())
                .filter(|d| &d.key == key)
            else {
                return Ok(());
            };
            let value = &mut draft.request.restrictions;
            match field {
                PersonField::Sender => {
                    value.sender_id = text.trim().into();
                }
                PersonField::ModelCalls | PersonField::ToolCalls | PersonField::Seconds => {
                    let Ok(count) = text.parse::<u32>() else {
                        return Ok(());
                    };
                    match field {
                        PersonField::ModelCalls => value.limits.model_attempts = count,
                        PersonField::ToolCalls => value.limits.tool_calls = count,
                        _ => value.limits.elapsed_seconds = count,
                    }
                }
                _ => return Ok(()),
            }
            hub.modal = None;
            return Ok(());
        }
        match id {
            Id::AgentField(ref key, field) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err()
                    || !matches!(&hub.modal, Some(Modal::Text { id: current, .. }) if current == &id)
                {
                    return Ok(());
                }
                let Some(draft) = hub.agent_draft.as_mut().filter(|d| &d.key == key) else {
                    return Ok(());
                };
                match field {
                    AgentField::Name if !text.trim().is_empty() && text.len() <= 512 => {
                        draft.profile.name = text.trim().into();
                    }
                    AgentField::Description if text.len() <= 8192 => {
                        draft.profile.description = text
                    }
                    AgentField::Instructions if text.len() <= 256 * 1024 => {
                        draft.profile.prompt = text
                    }
                    AgentField::ReminderPath => {
                        let Some(tail) = &mut draft.profile.tail else {
                            return Ok(());
                        };
                        let mut next = tail.clone();
                        next.path = text;
                        if !next.valid() || next.path.starts_with('~') {
                            hub.text_error("Use a file inside the project.");
                            return Ok(());
                        }
                        *tail = next;
                    }
                    AgentField::ReminderEvery => {
                        let Some(every) = text
                            .parse::<u16>()
                            .ok()
                            .filter(|every| (1..=1000).contains(every))
                        else {
                            hub.text_error("Choose every 1 to 1000 turns.");
                            return Ok(());
                        };
                        let Some(tail) = &mut draft.profile.tail else {
                            return Ok(());
                        };
                        tail.every_turns = every;
                    }
                    _ => return Ok(()),
                }
                hub.set_modal(None);
                Ok(())
            }
            Id::PoolRouting(ref key, field) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err()
                    || !matches!(&hub.modal, Some(Modal::Text { id: current, .. }) if current == &id)
                    || !hub
                        .pool_editor
                        .as_ref()
                        .is_some_and(|editor| &editor.key == key)
                {
                    return Ok(());
                }
                let (min, max, message) = match field {
                    PoolRouting::Concurrency => (1, 256, "Enter 1–256"),
                    _ => return Ok(()),
                };
                let Some(value) = text
                    .trim()
                    .parse::<u32>()
                    .ok()
                    .filter(|v| (min..=max).contains(v))
                else {
                    hub.text_error(message);
                    return Ok(());
                };
                let draft = &mut hub.pool_editor.as_mut().unwrap().request.draft;
                match field {
                    PoolRouting::Concurrency => draft.limits.concurrent_operations = value as u16,
                    _ => {}
                }
                hub.modal = None;
                Ok(())
            }
            Id::PoolName(ref key) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err()
                    || !matches!(&hub.modal, Some(Modal::Text { id: current, .. }) if current == &id)
                {
                    return Ok(());
                }
                if let Some(editor) = &mut hub.pool_editor {
                    if &editor.key == key {
                        let draft = &mut editor.request.draft;
                        if draft.slug.is_empty() || draft.slug == pool_slug(&draft.label) {
                            draft.slug = pool_slug(&text);
                        }
                        for alias in draft.aliases.iter_mut().filter(|a| a.id.is_none()) {
                            if alias.label == draft.label {
                                alias.label = text.clone();
                                alias.slug = pool_slug(&text);
                            }
                        }
                        draft.label = text;
                        hub.modal = None;
                    }
                }
                Ok(())
            }
            Id::ExportDiagnostics => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err()
                    || hub.diagnostics_request.is_some()
                    || !matches!(
                        hub.modal(),
                        Some(Modal::Text {
                            id: Id::ExportDiagnostics,
                            ..
                        })
                    )
                {
                    return Ok(());
                }
                let Some(view) = &hub.diagnostics else {
                    return Ok(());
                };
                // A terminal-local, explicitly entered path only. Atomic creation
                // refuses an existing file or symlink; no daemon file is read.
                let result = serde_json::to_vec_pretty(view)
                    .ok()
                    .filter(|_| !text.trim().is_empty())
                    .and_then(|bytes| {
                        kanto_platform::private_file::create_private(
                            std::path::Path::new(&text),
                            &bytes,
                        )
                        .ok()
                    });
                if result.is_some() {
                    hub.set_modal(None);
                } else {
                    hub.text_error("Couldn't save");
                }
                Ok(())
            }
            Id::ProxyField(
                field @ (ProxyField::Name | ProxyField::Address | ProxyField::Username),
            ) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err()
                    || !matches!(hub.modal(), Some(Modal::Text { id: current, .. }) if current == &Id::ProxyField(field))
                {
                    return Ok(());
                }
                let Some(draft) = &mut hub.proxy_draft else {
                    return Ok(());
                };
                let value = text.trim();
                if field == ProxyField::Address
                    && (!(value.starts_with("http://") || value.starts_with("https://"))
                        || value.contains(['@', '?', '#'])
                        || value.chars().any(char::is_control))
                {
                    hub.text_error("Add a name and an http(s) address.");
                    return Ok(());
                }
                match field {
                    ProxyField::Name => draft.endpoint.label = value.to_owned(),
                    ProxyField::Address => draft.endpoint.url = value.to_owned(),
                    _ => draft.endpoint.username = (!value.is_empty()).then(|| value.to_owned()),
                }
                hub.set_modal(None);
                Ok(())
            }
            Id::LanguageField(field @ (LanguageField::Language | LanguageField::Server)) => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.can_write().is_err() {
                    return Ok(());
                }
                let Some(draft) = &mut hub.language_draft else {
                    return Ok(());
                };
                let value = text.trim();
                if value.len() > 80 || value.chars().any(char::is_control) {
                    return Ok(());
                }
                if field == LanguageField::Language {
                    if value.is_empty() {
                        hub.text_error("Choose a language.");
                        return Ok(());
                    }
                    if draft
                        .baseline
                        .preferences
                        .editor
                        .language_servers
                        .iter()
                        .enumerate()
                        .any(|(index, choice)| {
                            Some(index) != draft.index
                                && choice.language.eq_ignore_ascii_case(value)
                        })
                    {
                        hub.text_error("That language is already set up.");
                        return Ok(());
                    }
                    draft.choice.language = value.to_lowercase();
                } else {
                    draft.choice.server_id = (!value.is_empty()).then(|| value.to_owned());
                }
                hub.set_modal(None);
                Ok(())
            }
            Id::Credential { provider, account } => {
                let credential = match self.selected().transcript.settings.hub.modal() {
                    Some(Modal::Custom { fields, .. }) => {
                        if fields[1].is_empty() || fields[2].is_empty() {
                            let message = if fields[1].is_empty() {
                                "Enter the address to continue"
                            } else {
                                "Enter the key to continue"
                            };
                            self.selected_mut()
                                .transcript
                                .settings
                                .hub
                                .text_error(message);
                            return Ok(());
                        }
                        custom_credential(fields[1].text(), fields[2].text())
                    }
                    Some(Modal::Text { editor, .. }) => editor.text().to_owned(),
                    _ => return Ok(()),
                };
                self.hub_connect_key(provider, account, credential)
            }
            Id::Rename { provider, account } => {
                let request = {
                    let hub = &self.selected().transcript.settings.hub;
                    hub.can_write_account().and_then(|()| {
                        let view = hub
                            .accounts_for_provider(&provider)
                            .and_then(|group| group.accounts.as_ref().ok())
                            .and_then(|list| list.iter().find(|view| view.id == account))
                            .ok_or_else(|| "No longer listed. Press F5 to reload".to_owned())?;
                        rename_request(view, &text)
                    })
                };
                match request {
                    Ok(request) => {
                        let tab = self.selected_id();
                        self.start_hub_job(
                            tab,
                            Operation::Update(request),
                            Some(Id::Account {
                                provider,
                                id: account,
                            }),
                        )
                    }
                    Err(error) => {
                        self.selected_mut()
                            .transcript
                            .settings
                            .hub
                            .text_error(&error);
                        Ok(())
                    }
                }
            }
            Id::Attempt(AttemptRow::Paste) => {
                let attempt = self
                    .selected()
                    .transcript
                    .settings
                    .hub
                    .attempt()
                    .map(|attempt| attempt.id.clone());
                let Some(attempt) = attempt else {
                    self.selected_mut().transcript.settings.hub.set_modal(None);
                    return Ok(());
                };
                let hub = &mut self.selected_mut().transcript.settings.hub;
                if hub.oauth_checking {
                    return Ok(());
                }
                if let Err(message) = hub.can_write_account() {
                    hub.text_error(&message);
                    return Ok(());
                }
                hub.set_modal(None);
                let tab = self.selected_id();
                self.start_hub_job(
                    tab,
                    Operation::OAuthRedirect(attempt, text),
                    Some(Id::Attempt(AttemptRow::Paste)),
                )
            }
            _ => Ok(()),
        }
    }

    /// A list edit is one saved change, like a choice: the whole list is written.
    fn hub_list_changed(
        &mut self,
        id: Id,
        items: Vec<ListItem>,
        cursor: usize,
    ) -> anyhow::Result<()> {
        if id == Id::ProxyField(ProxyField::Bypass) {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_ok() {
                if let Some(draft) = &mut hub.proxy_draft {
                    draft.endpoint.bypass_hosts = search_settings::text_items(items);
                }
            }
            return Ok(());
        }
        if let Id::RuleTarget(target) = id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_ok() {
                if let Some(draft) = &mut hub.rule_draft {
                    *target.values(&mut draft.rule) = Some(search_settings::text_items(items));
                }
            }
            return Ok(());
        }
        let tab = self.selected_id();
        let selection = items.get(cursor).cloned();
        let hub = &mut self.selected_mut().transcript.settings.hub;
        let change = match &id {
            Id::Search(SearchRow::Providers) => {
                search_settings::Change::Providers(search_settings::text_items(items))
            }
            Id::Search(SearchRow::Overrides) => search_settings::Change::Overrides(
                items
                    .into_iter()
                    .filter_map(|item| match item {
                        ListItem::Override { model, provider } => Some((model, provider)),
                        ListItem::Text(_) => None,
                    })
                    .collect(),
            ),
            _ => return Ok(()),
        };
        let next = hub.config_change(&Change::Search(change));
        match next {
            Ok(config) => {
                self.save_hub_config(config, id.clone())?;
                if let Some(Modal::List {
                    id: current,
                    adding,
                    pending_edit,
                    error,
                    ..
                }) = self.selected_mut().transcript.settings.hub.modal.as_mut()
                {
                    if *current == id {
                        *pending_edit = Some(SearchListEdit {
                            selection,
                            submitted_text: adding.as_ref().map(|editor| editor.text().to_owned()),
                        });
                        *error = None;
                    }
                }
            }
            Err(error) => hub.search_list_error(&id, error),
        }
        Ok(())
    }

    /// Saves one account's connection method through the account update, keeping its
    /// label, enabled state and revision. A method the account already uses saves nothing.
    fn hub_connect_method(
        &mut self,
        provider: String,
        account: String,
        method: &str,
        region: &str,
    ) -> anyhow::Result<()> {
        let row = Id::Connect {
            provider: provider.clone(),
            id: account.clone(),
        };
        let tab = self.selected_id();
        let request: Result<Option<Operation>, String> = {
            let hub = &self.selected().transcript.settings.hub;
            hub.can_write_account().and_then(|()| {
                let view = hub
                    .accounts_for_provider(&provider)
                    .and_then(|group| group.accounts.as_ref().ok())
                    .and_then(|list| list.iter().find(|view| view.id == account))
                    .ok_or_else(|| "No longer listed. Press F5 to reload".to_owned())?;
                Ok(connection_update(view, method, region)?.map(Operation::Update))
            })
        };
        match request {
            Ok(Some(operation)) => self.start_hub_job(tab, operation, Some(row)),
            Ok(None) => Ok(()),
            Err(message) => {
                self.selected_mut()
                    .transcript
                    .settings
                    .hub
                    .set_error(row, message);
                Ok(())
            }
        }
    }

    fn hub_confirm(&mut self, id: Id) -> anyhow::Result<()> {
        match id {
            Id::ConfirmConnection {
                provider,
                account,
                method,
                region,
            } => {
                return self.hub_connect_method(provider, account, &method, &region);
            }
            Id::ConfirmOAuth {
                provider,
                account,
                method,
            } => {
                return self.hub_sign_in(provider, account, Some(&method));
            }
            _ => {}
        }
        if let Id::RevokeDevice(device_id) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err() {
                return Ok(());
            }
            let Some(captured) = hub.confirmed_device.take() else {
                return Ok(());
            };
            if captured.id != *device_id
                || !captured.enabled
                || !hub
                    .paired_devices
                    .as_ref()
                    .is_some_and(|devices| devices.contains(&captured))
            {
                return Ok(());
            }
            return self.start_hub_job(
                self.selected_id(),
                Operation::RevokeDevice(device_id.clone()),
                Some(id),
            );
        }
        if matches!(
            id,
            Id::ExtensionAdd | Id::ExtensionRestore(_) | Id::ExtensionUninstall
        ) {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err() || hub.extensions.read.is_some() {
                return Ok(());
            }
            let Some(action) = hub.extensions.confirmed.take() else {
                return Ok(());
            };
            let state = &hub.extensions;
            let Some(page) = &state.page else {
                return Ok(());
            };
            let matches = match (&id, &action) {
                (Id::ExtensionAdd, ExtensionAction::Install(request)) => {
                    state
                        .preview
                        .as_ref()
                        .is_some_and(|p| &p.request == request)
                        && page
                            .items
                            .iter()
                            .find(|v| v.reference.id == request.bundle.id())
                            .map(|v| v.reference.revision)
                            == request.expected_revision
                }
                (Id::ExtensionRestore(revision), ExtensionAction::Restore(request)) => {
                    *revision == request.version_revision
                        && state
                            .selected
                            .as_ref()
                            .is_some_and(|v| v.reference == request.reference)
                        && page.items.iter().any(|v| v.reference == request.reference)
                }
                (Id::ExtensionUninstall, ExtensionAction::Uninstall(reference)) => {
                    state
                        .selected
                        .as_ref()
                        .is_some_and(|v| &v.reference == reference)
                        && page.items.iter().any(|v| &v.reference == reference)
                }
                _ => false,
            };
            if matches {
                return self.start_hub_job(
                    self.selected_id(),
                    Operation::Extension(new_operation_id(), action),
                    Some(id),
                );
            }
            hub.set_error(id, "Couldn't save. Check extensions and try again".into());
            return Ok(());
        }
        if let Id::ConnectionField(key, ConnectionField::Send) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err() {
                return Ok(());
            }
            let Some(people) = hub
                .people
                .as_mut()
                .filter(|p| &p.key == key && p.draft.is_none())
            else {
                return Ok(());
            };
            let inspection = &mut people.inspection;
            let Some(request) = inspection.confirmed.clone().filter(|request| {
                !inspection.test_locked()
                    && request.text == inspection.text
                    && Some(&request.destination) == inspection.destination.as_ref()
                    && request.connection == connector_revision(&people.connection)
                    && request.expected_binding_revision == people.connection.binding.revision
            }) else {
                return Ok(());
            };
            inspection.submitted = Some(request.clone());
            hub.modal = None;
            let operation =
                Operation::TestConnector(key.clone(), people.connection.clone(), request);
            return self.start_hub_job(self.selected_id(), operation, Some(id));
        }
        if let Id::PersonField(key, field) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err() {
                return Ok(());
            }
            let Some(people) = &hub.people else {
                return Ok(());
            };
            let Some(draft) = people.draft.as_ref().filter(|d| &d.key == key) else {
                return Ok(());
            };
            if draft.confirmed.as_ref() != Some(&draft.request) {
                return Ok(());
            }
            let operation = match field {
                PersonField::Save => Operation::SavePerson(
                    key.clone(),
                    people.connection.clone(),
                    draft.request.clone(),
                ),
                PersonField::Revoke => {
                    let (Some(grant_id), Some(revision)) =
                        (&draft.id, draft.request.expected_revision)
                    else {
                        return Ok(());
                    };
                    Operation::RevokePerson(
                        key.clone(),
                        people.connection.clone(),
                        RevokeSenderGrant {
                            id: grant_id.clone(),
                            expected_revision: revision,
                            confirmed: true,
                        },
                    )
                }
                _ => return Ok(()),
            };
            hub.modal = None;
            return self.start_hub_job(self.selected_id(), operation, Some(id));
        }
        if let Id::AgentField(key, AgentField::Delete) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_err() {
                return Ok(());
            }
            let Ok(mut request) = hub.config_ready().cloned() else {
                return Ok(());
            };
            let Some(draft) = hub.agent_draft.as_ref().filter(|draft| &draft.key == key) else {
                return Ok(());
            };
            if request.agents != draft.baseline.agents {
                hub.set_error(
                    id,
                    "Agents changed elsewhere. Close this and try again.".into(),
                );
                return Ok(());
            }
            request.agents.retain(|agent| agent.id != draft.profile.id);
            return self.save_hub_config(request, id);
        }
        if let Id::AgentField(key, AgentField::Subagent) = &id {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if hub.can_write().is_ok() {
                if let Some(draft) = hub.agent_draft.as_mut().filter(|d| &d.key == key) {
                    draft.profile.is_subagent = false;
                }
            }
            return Ok(());
        }
        if id == Id::PoolDelete {
            let hub = &self.selected().transcript.settings.hub;
            if hub.can_write().is_err() {
                return Ok(());
            }
            if let Some(editor) = &hub.pool_editor {
                if let Some(pool_id) = &editor.request.pool_id {
                    let operation = Operation::RetirePool(
                        editor.key.clone(),
                        PoolRevision {
                            pool_id: pool_id.clone(),
                            expected_revision: editor.request.expected_revision,
                        },
                    );
                    return self.start_hub_job(self.selected_id(), operation, Some(Id::PoolDelete));
                }
            }
            return Ok(());
        }
        let Id::Account {
            provider,
            id: account,
        } = id
        else {
            return Ok(());
        };
        let tab = self.selected_id();
        let row = Id::Account {
            provider: provider.clone(),
            id: account.clone(),
        };
        if let Err(message) = self.selected().transcript.settings.hub.can_write_account() {
            self.selected_mut()
                .transcript
                .settings
                .hub
                .set_error(row, message);
            return Ok(());
        }
        self.start_hub_job(tab, Operation::Delete(provider, account), Some(row))
    }

    /// Reads again for the open section, after a failed write or on F5.
    fn hub_config_change(&mut self, row: Id, change: Change) -> anyhow::Result<()> {
        let next = self
            .selected()
            .transcript
            .settings
            .hub
            .config_change(&change);
        match next {
            Ok(config) => self.save_hub_config(config, row),
            Err(message) => {
                self.selected_mut()
                    .transcript
                    .settings
                    .hub
                    .set_error(row, message);
                Ok(())
            }
        }
    }

    fn hub_tool_change(
        &mut self,
        row: Id,
        enabled: Option<bool>,
        choice: Option<ToolApproval>,
    ) -> anyhow::Result<()> {
        let tab = self.selected_id();
        let request = {
            let hub = &self.selected().transcript.settings.hub;
            hub.can_write().and_then(|()| {
                hub.tools_ready().map(|view| {
                    let mut policy = view.policy.clone();
                    for tool in row.tool_members(view) {
                        let mut rule = Owner::tool_rule(view, &tool);
                        if let Some(on) = enabled {
                            rule.set_on(on);
                        }
                        if let Some(choice) = choice {
                            rule.set_approval(choice);
                        }
                        match policy.rules.iter_mut().find(|other| other.tool == tool) {
                            Some(existing) => *existing = rule,
                            None => policy.rules.push(rule),
                        }
                    }
                    SaveToolPolicy {
                        expected_revision: view.revision,
                        policy,
                    }
                })
            })
        };
        match request {
            Ok(request) => self.start_hub_job(tab, Operation::SaveTools(request), Some(row)),
            Err(message) => {
                self.selected_mut()
                    .transcript
                    .settings
                    .hub
                    .set_error(row, message);
                Ok(())
            }
        }
    }

    /// Sign in with a key, or start the browser or device-code sign-in.
    fn hub_sign_in(
        &mut self,
        provider: String,
        account: Option<String>,
        confirmed_method: Option<&str>,
    ) -> anyhow::Result<()> {
        if self.selected().transcript.settings.hub.accounts_writing() {
            return Ok(());
        }
        let tab = self.selected_id();
        let group = {
            let hub = &self.selected().transcript.settings.hub;
            hub.groups()
                .and_then(|groups| groups.iter().find(|group| group.provider == provider))
                .map(|group| (group.sign_in, group.label.clone()))
                .or_else(|| {
                    inventory()
                        .into_iter()
                        .find(|group| group.provider == provider)
                        .map(|group| (group.sign_in, group.label))
                })
        };
        let Some((sign_in, label)) = group else {
            return Ok(());
        };
        let row = match &account {
            Some(id) => Id::Account {
                provider: provider.clone(),
                id: id.clone(),
            },
            None => Id::AddAccount,
        };
        // An account signs in the way its own connection does; a new one uses the
        // provider's default connection.
        let method = {
            let hub = &self.selected().transcript.settings.hub;
            account
                .as_ref()
                .and_then(|id| {
                    hub.accounts_for_provider(&provider)
                        .and_then(|group| group.accounts.as_ref().ok())
                        .and_then(|list| list.iter().find(|view| &view.id == id))
                })
                .map(|view| view.method.clone())
                .filter(|method| !method.is_empty())
        };
        let spec = kanto_contracts::providers::inventory::find_provider(&provider);
        let method = method
            .or_else(|| spec.map(|spec| spec.default_method().id.to_owned()))
            .unwrap_or_default();
        if confirmed_method.is_some_and(|confirmed| confirmed != method) {
            return Ok(());
        }
        let sign_in =
            spec.and_then(|spec| spec.method(&method))
                .map_or(sign_in, |found| match found.auth {
                    AuthType::ApiKey { .. } => SignIn::Key,
                    AuthType::OAuth { .. } => SignIn::OAuth,
                });
        match sign_in {
            SignIn::Key => {
                let name = account
                    .as_ref()
                    .map_or_else(|| "Custom".into(), |id| self.account_label(&provider, id));
                let custom = provider == "custom";
                let hub = &mut self.selected_mut().transcript.settings.hub;
                let target = Id::Credential {
                    provider,
                    account: account.unwrap_or_default(),
                };
                if custom {
                    hub.open_custom(target, &name);
                } else {
                    hub.open_text(target, &format!("Key for {label}"), "", true);
                }
            }
            SignIn::OAuth => {
                if let Err(message) = self.selected().transcript.settings.hub.can_write_account() {
                    self.selected_mut()
                        .transcript
                        .settings
                        .hub
                        .set_error(row.clone(), message);
                    return Ok(());
                }
                let flow = default_oauth_flow(&provider, &method);
                if let Some(warning) = unofficial_warning(&provider, &method) {
                    if confirmed_method.is_none() {
                        self.selected_mut().transcript.settings.hub.open_confirm(
                            Id::ConfirmOAuth {
                                provider,
                                account,
                                method,
                            },
                            warning.into(),
                        );
                        return Ok(());
                    }
                }
                let hub = &mut self.selected_mut().transcript.settings.hub;
                let target = match account {
                    Some(id) => {
                        let revision = hub
                            .accounts_for_provider(&provider)
                            .and_then(|group| group.accounts.as_ref().ok())
                            .and_then(|list| list.iter().find(|view| view.id == id))
                            .and_then(|view| view.revision);
                        let Some(expected_revision) = revision else {
                            hub.set_error(
                                row,
                                "Reload the account before signing in again.".into(),
                            );
                            return Ok(());
                        };
                        Some(OAuthTarget {
                            account_id: id,
                            expected_revision,
                        })
                    }
                    None => None,
                };
                let attempt = new_operation_id();
                self.selected_mut().transcript.settings.hub.start_attempt(
                    provider.clone(),
                    attempt.clone(),
                    flow,
                );
                self.start_hub_job(
                    tab,
                    Operation::StartOAuth(OAuthStartIntent {
                        provider_id: provider,
                        method,
                        attempt_id: attempt,
                        flow,
                        target,
                    }),
                    Some(row),
                )?;
            }
        }
        Ok(())
    }

    /// Saves a key as a new account, or as a new key for an existing one.
    fn hub_connect_key(
        &mut self,
        provider: String,
        account: String,
        credential: String,
    ) -> anyhow::Result<()> {
        let tab = self.selected_id();
        if let Err(message) = self.selected().transcript.settings.hub.can_write_account() {
            self.selected_mut()
                .transcript
                .settings
                .hub
                .text_error(&message);
            return Ok(());
        }
        let (mut label, expected_revision, requires, connection) = {
            let hub = &self.selected().transcript.settings.hub;
            let group = hub
                .groups()
                .and_then(|groups| groups.iter().find(|group| group.provider == provider));
            let requires = group.is_some_and(|group| group.requires_credential);
            let existing = group.and_then(|group| group.accounts.as_ref().ok());
            if !account.is_empty() {
                let view = existing.and_then(|list| list.iter().find(|view| view.id == account));
                let label = view.map_or_else(|| "Account".to_owned(), |view| view.label.clone());
                let connection = view.map(|view| (view.method.clone(), view.region.clone()));
                (
                    label,
                    view.and_then(|view| view.revision),
                    requires,
                    connection.unwrap_or_default(),
                )
            } else {
                let base = group.map_or_else(|| provider.clone(), |group| group.label.clone());
                let count = existing.map_or(0, Vec::len);
                let label = if count == 0 {
                    base
                } else {
                    format!("{base} {}", count + 1)
                };
                (label, None, requires, Default::default())
            }
        };
        if let Some(Modal::Custom { fields, .. }) = self.selected().transcript.settings.hub.modal()
        {
            label = custom_name(fields[0].text());
        }
        let (method, region) = connection;
        if !new_connection_ready(&label, &credential, requires) {
            self.selected_mut()
                .transcript
                .settings
                .hub
                .text_error("Enter the key to continue");
            return Ok(());
        }
        let row = if account.is_empty() {
            Id::AddAccount
        } else {
            Id::Account {
                provider: provider.clone(),
                id: account.clone(),
            }
        };
        {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            if matches!(hub.modal, Some(Modal::Text { .. })) {
                hub.pending_credential = hub.modal.take();
            }
        }
        let request = ConnectProviderAccountRequest {
            region,
            method,
            operation_id: new_operation_id(),
            expected_revision,
            id: account,
            provider_id: provider,
            label,
            credential,
        };
        self.start_hub_job(tab, Operation::Connect(request), Some(row))
    }

    fn account_label(&self, provider: &str, account: &str) -> String {
        self.selected()
            .transcript
            .settings
            .hub
            .accounts_for_provider(provider)
            .and_then(|group| group.accounts.as_ref().ok())
            .and_then(|list| list.iter().find(|view| view.id == account))
            .map_or_else(|| "this account".to_owned(), |view| view.label.clone())
    }

    /// Pause, resume, claim, sign in again, or ask before removing an account.
    fn hub_account_action(
        &mut self,
        provider: String,
        account: String,
        action: &str,
    ) -> anyhow::Result<()> {
        let row = Id::Account {
            provider: provider.clone(),
            id: account.clone(),
        };
        if self.selected().transcript.settings.hub.accounts_writing() {
            return Ok(());
        }
        match action {
            "info" => {
                let hub = &mut self.selected_mut().transcript.settings.hub;
                hub.usage_target = Some((provider.clone(), account.clone()));
                hub.usage = None;
                let tab = self.selected_id();
                return self.start_hub_job(
                    tab,
                    Operation::LoadUsage(provider, account, new_operation_id()),
                    None,
                );
            }
            "refresh" => {
                let hub = &self.selected().transcript.settings.hub;
                if hub.can_write_account().is_err() || hub.usage_load.is_some() {
                    return Ok(());
                }
                let Some(revision) = hub
                    .accounts_for_provider(&provider)
                    .and_then(|group| group.accounts.as_ref().ok())
                    .and_then(|list| {
                        list.iter()
                            .find(|view| view.id == account && !view.claim_required)
                    })
                    .and_then(|view| view.revision)
                else {
                    return Ok(());
                };
                let request = RefreshProviderAccountRequest {
                    provider_id: provider,
                    account_id: account,
                    operation_id: new_operation_id(),
                    expected_revision: revision,
                };
                let tab = self.selected_id();
                return self.start_hub_job(tab, Operation::RefreshUsage(request), None);
            }
            "signin" => return self.hub_sign_in(provider, Some(account), None),
            "rename" => {
                let label = self.account_label(&provider, &account);
                self.selected_mut().transcript.settings.hub.open_text(
                    Id::Rename { provider, account },
                    "Rename",
                    &label,
                    false,
                );
                return Ok(());
            }
            "remove" => {
                let question = format!(
                    "Sign out and remove {}?",
                    self.account_label(&provider, &account)
                );
                self.selected_mut()
                    .transcript
                    .settings
                    .hub
                    .open_confirm(row, question);
                return Ok(());
            }
            _ => {}
        }
        let tab = self.selected_id();
        let request = {
            let hub = &self.selected().transcript.settings.hub;
            hub.can_write_account().and_then(|()| {
                let view = hub
                    .accounts_for_provider(&provider)
                    .and_then(|group| group.accounts.as_ref().ok())
                    .and_then(|list| list.iter().find(|view| view.id == account))
                    .ok_or_else(|| "No longer listed. Press F5 to reload".to_owned())?;
                if action == "claim" {
                    return Ok(Operation::Claim(provider.clone(), account.clone()));
                }
                let revision = view.revision.ok_or_else(|| "Claim account".to_owned())?;
                Ok(Operation::Update(UpdateProviderAccountRequest {
                    region: String::new(),
                    method: String::new(),
                    operation_id: new_operation_id(),
                    expected_revision: revision,
                    id: view.id.clone(),
                    provider_id: view.provider_id.clone(),
                    label: view.label.clone(),
                    enabled: action == "resume",
                }))
            })
        };
        match request {
            Ok(operation) => self.start_hub_job(tab, operation, Some(row)),
            Err(message) => {
                self.selected_mut()
                    .transcript
                    .settings
                    .hub
                    .set_error(row, message);
                Ok(())
            }
        }
    }

    fn save_hub_config(&mut self, configuration: Configuration, row: Id) -> anyhow::Result<()> {
        let runtime = self.selected().session().context().runtime_id.clone();
        let reference = kanto_platform::request_identity::opaque_request_id()
            .ok()
            .and_then(|nonce| configuration_reference(runtime, nonce, &configuration).ok());
        let Some(reference) = reference else {
            self.selected_mut()
                .transcript
                .settings
                .hub
                .set_error(row, "Couldn't save settings.".into());
            return Ok(());
        };
        self.start_hub_job(
            self.selected_id(),
            Operation::SaveConfig(SubmitConfigurationOperation {
                reference,
                configuration,
            }),
            Some(row),
        )
    }

    /// Applies a finished read or write. A read that must follow starts here.
    pub(in crate::tui) fn hub_completion(&mut self, outcome: Outcome) {
        let owner = outcome.owner.clone();
        let current_session = owner
            .session
            .reply(Ok(()))
            .into_current(&self.state.connection)
            .is_ok();
        let device_result = matches!(outcome.kind, Kind::LoadDevice | Kind::SaveDevice);
        let provider_result = matches!(
            outcome.kind,
            Kind::AccountWrite
                | Kind::CheckAccount
                | Kind::StartOAuth
                | Kind::OAuthRedirect
                | Kind::OAuthStatus
        );
        let (followup, configuration, device, motion, provider_changed) = self
            .sessions
            .with_request(&owner, |chat| {
                let hub = &mut chat.transcript.settings.hub;
                let before = hub.config().map(|config| config.revision);
                let previous_device = device_result.then(|| hub.device.clone()).flatten();
                let motion = match (&outcome.kind, &outcome.result) {
                    (Kind::SaveMotion, Ok(Data::MotionSaved(choice))) => Some(*choice),
                    _ => None,
                };
                let refreshed = hub.refresh_confirmed(&outcome);
                let followup = hub.accept(outcome);
                // Refresh also reloads the account list after failures.
                let provider_changed = refreshed
                    || (provider_result && matches!(&followup, Some(Operation::LoadAccounts(_))));
                // Only a save the window now holds changes the composer's defaults.
                let configuration = hub
                    .config()
                    .filter(|config| current_session && Some(config.revision) != before)
                    .cloned();
                if let Some(config) = hub.config().cloned() {
                    chat.transcript.settings.context.observe_config(config);
                }
                let device = if device_result && hub.device != previous_device {
                    hub.device.clone()
                } else {
                    None
                };
                (followup, configuration, device, motion, provider_changed)
            })
            .unwrap_or((None, None, None, None, false));
        if provider_changed {
            let tabs: Vec<_> = self
                .sessions
                .states()
                .filter(|chat| {
                    chat.id() != owner.tab
                        && chat.session().context().runtime_id == owner.session.context().runtime_id
                })
                .map(|chat| chat.id())
                .collect();
            for tab in tabs {
                if let Some(chat) = self.sessions.get_mut(tab) {
                    chat.transcript.settings.hub.invalidate_catalog();
                }
            }
        }
        if let Some(choice) = motion {
            self.set_terminal_motion(choice);
        }
        if let Some(device) = device.filter(|saved| saved.revision >= self.device.display.revision)
        {
            self.clipboard_copy = device.chat.clipboard_copy;
            self.device.display = device.clone();
            // Display choices belong to the terminal, including closed retained chats.
            let tabs: Vec<_> = self.sessions.states().map(|chat| chat.id()).collect();
            for tab in tabs {
                if let Some(chat) = self.sessions.get_mut(tab) {
                    let hub = &mut chat.transcript.settings.hub;
                    if hub
                        .device
                        .as_ref()
                        .is_some_and(|known| known.revision > device.revision)
                    {
                        continue;
                    }
                    let saved = &device;
                    hub.device = Some(saved.clone());
                    chat.transcript
                        .transcript
                        .set_tool_calls(saved.chat.tool_calls);
                    chat.transcript.transcript.set_thinking(saved.chat.thinking);
                    chat.transcript
                        .transcript
                        .set_codemode_calls(saved.chat.codemode_calls);
                }
            }
        }
        let _ = self.sessions.finish_request(&owner);
        if let Some(configuration) = configuration {
            self.editor_preferences
                .observe(&self.state.connection, configuration);
            self.apply_editor_preferences();
        }
        if let Some(operation) = followup {
            let _ = self.start_hub_job(owner.tab, operation, None);
        }
    }
}

#[cfg(test)]
mod motion_tests {
    use super::*;
    use crate::tui::{rendering, TuiState};
    use ratatui::{backend::TestBackend, Terminal};

    fn app() -> TuiApp {
        TuiApp::new(TuiState {
            connection: crate::tui::settings::tests::session(),
            runtime: None,
            no_color: false,
            access: None,
            codemode: kanto_contracts::configuration::Codemode::Only,
        })
    }

    #[test]
    fn motion_choice_dispatch_round_trips_and_survives_chat_display_save() {
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        let dir = std::env::temp_dir().join(format!("kanto-motion-{}", new_operation_id()));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir).unwrap();
        let dir = TempDir(dir);
        let path = dir.0.join("terminal-preferences.json");
        std::fs::write(&path, r#"{"chat":{"thinking":"compact"}}"#).unwrap();
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut app = app();
        app.state.runtime = Some(runtime.handle().clone());
        app.terminal_motion.path = Some(path.clone());
        app.open_settings_hub(Section::Appearance).unwrap();
        crate::tui::settings::root_tests::pump(&mut app, |app| !app.terminal_motion.loading);
        for choice in [MotionChoice::On, MotionChoice::Off, MotionChoice::System] {
            for _ in 0..if choice == MotionChoice::On { 2 } else { 1 } {
                app.handle_event(Event::Key(KeyEvent::new(
                    KeyCode::Right,
                    KeyModifiers::NONE,
                )))
                .unwrap();
                crate::tui::settings::root_tests::pump(&mut app, |app| {
                    !app.selected().transcript.settings.hub.motion_writing
                });
            }
            assert_eq!(app.terminal_motion.choice, choice);
            assert_eq!(app.selected().transcript.settings.hub.motion, choice);
            assert_eq!(read_terminal(&path).unwrap().motion(), choice);
            let saved = read_terminal_preferences(&path).unwrap();
            assert_eq!(saved.chat.thinking, ThinkingView::Compact);
            save_terminal_preferences(&path, saved).unwrap();
            assert_eq!(read_terminal(&path).unwrap().motion(), choice);
        }
        app.selected_mut().transcript.settings.hub.device_writing = true;
        app.hub_choose(Id::ReduceMotion, "Off".into()).unwrap();
        assert!(app.terminal_motion.reduced());
    }

    #[test]
    fn reduced_motion_frames_keep_live_source_activity_elapsed_and_neutral_colors() {
        use crate::tui::events::RunTicket;
        use kanto_contracts::runs::{AgentEvent, SequencedAgentEvent};
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut app = app();
        app.state.runtime = Some(runtime.handle().clone());
        let ticket = RunTicket {
            run_id: "motion-test".into(),
            chat_id: 7,
            accepted_sequence: 0,
        };
        let origin = app.state.connection.clone();
        let since = std::time::Instant::now() - std::time::Duration::from_secs(3);
        let now = since + std::time::Duration::from_millis(3200);
        let view = &mut app.selected_mut().transcript;
        view.running = true;
        view.running_since = Some(since);
        view.transcript.bind_origin(&origin).unwrap();
        view.transcript.bind_run(ticket.clone()).unwrap();
        view.transcript.apply(
            &ticket,
            &SequencedAgentEvent {
                sequence: 1,
                event: AgentEvent::ThinkingDelta {
                    text: "Check the sources".into(),
                },
            },
        );
        let source = format!("{:?}", app.selected().transcript.transcript.lines());
        let activity = app
            .selected()
            .transcript
            .transcript
            .run_projection()
            .unwrap()
            .activity
            .clone();
        for no_color in [false, true] {
            app.state.no_color = no_color;
            for (width, height) in [(80, 24), (120, 36), (160, 48)] {
                let mut frames = Vec::new();
                for choice in ["Off", "On"] {
                    app.open_settings_hub(Section::Appearance).unwrap();
                    app.hub_choose(Id::ReduceMotion, choice.into()).unwrap();
                    crate::tui::settings::root_tests::pump(&mut app, |app| {
                        !app.selected().transcript.settings.hub.motion_writing
                    });
                    let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
                    terminal
                        .draw(|frame| {
                            rendering::render_at(frame, &app, now);
                        })
                        .unwrap();
                    println!(
                        "MOTION SETTINGS {width}x{height} NO_COLOR={no_color} {choice}\n{:?}",
                        terminal.backend().buffer()
                    );
                    app.selected_mut().transcript.settings.hub.hide();
                    let first = terminal
                        .draw(|frame| {
                            rendering::render_at(frame, &app, now);
                        })
                        .unwrap()
                        .buffer
                        .clone();
                    let second = terminal
                        .draw(|frame| {
                            rendering::render_at(
                                frame,
                                &app,
                                now + std::time::Duration::from_millis(80),
                            );
                        })
                        .unwrap()
                        .buffer
                        .clone();
                    let text: String = first.content.iter().map(|cell| cell.symbol()).collect();
                    assert!(text.contains("Check the sources") && text.contains("3s"));
                    assert_eq!(first == second, choice == "On");
                    assert_eq!(
                        text.chars().skip(width as usize).any(|cell| cell == '▎'),
                        choice == "Off" && !no_color
                    );
                    if no_color {
                        assert!(first
                            .content
                            .iter()
                            .all(|cell| cell.fg == ratatui::style::Color::Reset
                                && cell.bg == ratatui::style::Color::Reset));
                    }
                    println!(
                        "MOTION CHAT {width}x{height} NO_COLOR={no_color} {choice}\n{first:?}"
                    );
                    frames.push(first);
                }
                assert_ne!(frames[0], frames[1]);
            }
        }
        assert_eq!(
            source,
            format!("{:?}", app.selected().transcript.transcript.lines())
        );
        assert_eq!(
            activity,
            app.selected()
                .transcript
                .transcript
                .run_projection()
                .unwrap()
                .activity
        );
        app.selected_mut().transcript.transcript.apply(
            &ticket,
            &SequencedAgentEvent {
                sequence: 2,
                event: AgentEvent::ThinkingDelta {
                    text: " and tests".into(),
                },
            },
        );
        assert!(
            format!("{:?}", app.selected().transcript.transcript.lines()).contains("and tests")
        );
    }
}

/// The update that saves an account's method and region. A connection it already uses saves nothing.
pub(super) fn connection_update(
    view: &ProviderAccountView,
    method: &str,
    region: &str,
) -> Result<Option<UpdateProviderAccountRequest>, String> {
    if view.method == method && view.region == region {
        return Ok(None);
    }
    let revision = view.revision.ok_or_else(|| "Claim account".to_owned())?;
    Ok(Some(UpdateProviderAccountRequest {
        region: region.to_owned(),
        method: method.to_owned(),
        operation_id: new_operation_id(),
        expected_revision: revision,
        id: view.id.clone(),
        provider_id: view.provider_id.clone(),
        label: view.label.clone(),
        enabled: view.enabled,
    }))
}
