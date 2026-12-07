//! Terminal input, shared shortcuts and top-level UI intent dispatch.
use super::*;

pub(super) const QUIT_UNFINISHED: &str =
    "Finish or discard unfinished work before quitting (including closed tabs).";
pub(super) const QUIT_OTHER_MACHINE: &str =
    "Finish work on the other machine before quitting. Alt+M switches machines.";

impl TuiApp {
    pub(crate) fn dispatch_intent(&mut self, intent: UiIntent) -> anyhow::Result<()> {
        let previous = self.workbench_input_owner();
        let previous_tab = self.selected_id();
        let result = self.dispatch_intent_inner(intent);
        self.release_transferred_workbench_prefix(previous);
        self.release_usage_limit_menu(previous_tab);
        self.release_transferred_subagent_prefix();
        result
    }
    fn dispatch_intent_inner(&mut self, intent: UiIntent) -> anyhow::Result<()> {
        match intent {
            UiIntent::OpenPicker(kind) => self.open_picker(kind.into(), false)?,
            UiIntent::CloseSurface => {
                self.close_confirmation = None;
                self.close_picker();
                let chat = self.selected_mut();
                chat.transcript.focus = chat.transcript.restore_focus;
            }
            UiIntent::Send => {
                self.send_message()?;
            }
            UiIntent::Stop => self.request_cancel()?,
            UiIntent::NewDraft => {
                self.close_picker();
                let session = self.state.connection.clone();
                let no_color = self.state.no_color;
                self.sessions.new_draft(&session, || {
                    (
                        ChatView::new(&session, no_color, &self.device),
                        WorkbenchOwner::default(),
                    )
                })?;
                self.close_picker();
                self.selected_mut().transcript.focus = FocusTarget::Composer;
                self.sidebar.focused = false;
                self.refresh_active_browser_profiles()?;
                self.refresh_sidebar()?;
            }
            UiIntent::ActivateTab(id) => {
                self.close_picker();
                self.sessions.activate(id, &self.state.connection)?;
                self.refresh_chat()?;
            }
            UiIntent::CloseTab(id) => {
                let previous = self.selected_id();
                let retained = self
                    .sessions
                    .get(id)
                    .ok_or(sessions::SessionError::MissingTab)?;
                let resources = settings::resources(&retained.transcript, &retained.workbench);
                match self.sessions.close(id, CloseResolution::IfSafe, resources) {
                    Ok(()) => self.ensure_selected(previous)?,
                    Err(sessions::SessionError::Guarded(_)) => self.close_confirmation = Some(id),
                    Err(error) => return Err(error.into()),
                }
            }
            UiIntent::ReopenTab => {
                self.close_picker();
                self.sessions.reopen_last(&self.state.connection)?;
                self.refresh_chat()?;
            }
            UiIntent::OpenChat(chat) => self.open_chat(chat)?,
            UiIntent::OpenWorkbench(section) => {
                if self.sidebar.visible {
                    self.sidebar_prompt_focus();
                }
                let chat = self.selected_mut();
                if section == WorkbenchSection::Subagents
                    && chat.chat_id() > 0
                    && chat.workbench.pane.is_none()
                {
                    let session = chat.session().clone();
                    let chat_id = chat.chat_id();
                    chat.workbench.mount_subagents(&session, chat_id)?;
                    chat.workbench.projectless_subagents_open = true;
                    chat.transcript.focus = FocusTarget::Workbench;
                    return Ok(());
                }
                if let Some(pane) = &mut chat.workbench.pane {
                    pane.open(section);
                    chat.transcript.focus = FocusTarget::Workbench;
                } else {
                    chat.transcript.status =
                        "Send a message in a project chat to use the workspace".into();
                }
            }
            UiIntent::CloseWorkbench => {
                self.sidebar_prompt_focus();
                let chat = self.selected_mut();
                if let Some(pane) = &mut chat.workbench.pane {
                    pane.close_view();
                }
                chat.workbench.projectless_subagents_open = false;
                chat.transcript.focus = FocusTarget::Composer;
            }
            UiIntent::SaveBuffer => {
                let job = self
                    .selected_mut()
                    .workbench
                    .pane
                    .as_mut()
                    .ok_or(ClientError::InvalidRequest)?
                    .save_buffer()?;
                self.spawn_workbench(vec![job])?;
            }
            UiIntent::InspectTool(call) => {
                let chat = self.selected();
                let target = chat.transcript.transcript.lines().iter().find_map(|line| {
                    chat.transcript
                        .transcript
                        .tool_target(BlockId(line.anchor.block))
                        .filter(|target| target.call_id == call)
                });
                if let Some(target) = target {
                    self.inspect_tool(target, ToolSource::Output);
                } else {
                    self.status("This tool call isn't available");
                }
            }
        }
        Ok(())
    }
    pub(super) fn guarded_quit(&mut self) -> bool {
        let blocked = |chat: &&Chat| {
            chat.blockers(settings::resources(&chat.transcript, &chat.workbench))
                .any()
        };
        let current = self.state.connection.context().clone();
        let mut waiting = self.sessions.states().filter(blocked);
        let Some(first) = waiting.next() else {
            return true;
        };
        let elsewhere = std::iter::once(first)
            .chain(waiting)
            .all(|chat| chat.session().context() != &current);
        let message = if elsewhere {
            QUIT_OTHER_MACHINE
        } else {
            QUIT_UNFINISHED
        };
        terminal::action_toast(
            self,
            self.selected_id(),
            message,
            theme::RED,
            std::time::Instant::now(),
        );
        false
    }
    pub(super) fn handle_key(&mut self, key: KeyEvent) -> anyhow::Result<bool> {
        self.handle_event(Event::Key(key))
    }
    pub(super) fn handle_paste(&mut self, text: String) -> anyhow::Result<()> {
        self.handle_event(Event::Paste(text)).map(|_| ())
    }
    pub(super) fn handle_event(&mut self, event: Event) -> anyhow::Result<bool> {
        let previous = self.workbench_input_owner();
        let previous_tab = self.selected_id();
        let result = self.handle_event_inner(event);
        self.release_transferred_workbench_prefix(previous);
        self.release_usage_limit_menu(previous_tab);
        self.release_transferred_subagent_prefix();
        let chat = self.selected_mut();
        let target = if chat.transcript.focus == FocusTarget::Transcript {
            chat.transcript
                .focused_tool
                .and_then(|id| chat.transcript.transcript.tool_target(id))
        } else {
            None
        };
        chat.transcript.transcript.focus_tool(target.as_ref());
        let reasoning = if chat.transcript.focus == FocusTarget::Transcript {
            chat.transcript
                .focused_tool
                .and_then(|id| chat.transcript.transcript.reasoning_target(id))
        } else {
            None
        };
        chat.transcript
            .transcript
            .focus_reasoning(reasoning.as_ref());
        let activity = if chat.transcript.focus == FocusTarget::Transcript {
            chat.transcript.focused_tool
        } else {
            None
        };
        chat.transcript.transcript.focus_activity(activity);
        result
    }
    pub(super) fn handle_event_inner(&mut self, event: Event) -> anyhow::Result<bool> {
        if let Event::Key(key) = &event {
            if key.kind == crossterm::event::KeyEventKind::Release {
                return Ok(false);
            }
        }
        if self.leader_event(&event)? {
            return Ok(false);
        }
        if !matches!(&event, Event::Resize(..)) && self.subagent_prefix_event(&event)? {
            return Ok(false);
        }
        if let Event::Resize(width, height) = &event {
            self.viewport = Rect::new(self.viewport.x, self.viewport.y, *width, *height);
            self.sidebar.painted = None;
            self.agent_numbers = 0;
            return Ok(false);
        }
        if let Some(id) = self.close_confirmation {
            if let Event::Key(key) = &event {
                if key.code == KeyCode::Esc {
                    self.close_confirmation = None;
                }
                if key.code == KeyCode::Char('r') {
                    let previous = self.selected_id();
                    let retained = self.sessions.get(id).unwrap();
                    let resources = settings::resources(&retained.transcript, &retained.workbench);
                    self.sessions
                        .close(id, CloseResolution::Retain, resources)?;
                    self.close_confirmation = None;
                    self.ensure_selected(previous)?;
                }
            }
            return Ok(false);
        }
        if self.folder_event(&event)? {
            return Ok(false);
        }
        if self.tool_copy_event(&event)? {
            return Ok(false);
        }
        if let Some(quit) = self.settings_event(&event)? {
            return Ok(quit);
        }
        // A modal picker owns pointer events too: clicks behind its surface
        // cannot toggle or choose navigation, even though Palette is key-first.
        if self.selected().transcript.palette.is_open() && matches!(&event, Event::Mouse(_)) {
            return Ok(false);
        }
        let slash_revision = self.selected().transcript.palette.slash_revision();
        if slash_revision.is_some() {
            // The search row mirrors the composer. The picker only owns choosing
            // and dismissing; all edits still go through the composer.
            let owns = matches!(&event, Event::Key(key)
                if key.modifiers.is_empty()
                    && matches!(key.code, KeyCode::Up | KeyCode::Down | KeyCode::Tab | KeyCode::Esc | KeyCode::Enter));
            if !owns {
                self.close_picker();
                self.selected_mut().transcript.focus = FocusTarget::Composer;
            }
        }
        let id = self.selected_id();
        let current = self.selected().session().clone();
        let generation = self.selected().selection_generation();
        let chat_id = self.selected().chat_id();
        let overlay = self
            .selected_mut()
            .transcript
            .palette
            .handle_event(&event, id, &current, generation, chat_id);
        if overlay.consumed {
            let closing_owner = if overlay.closed {
                self.selected_mut().transcript.picker_owner.take()
            } else {
                None
            };
            self.spawn_picker(overlay.request);
            if let Some(pick) = overlay.pick {
                let pick = self
                    .selected_mut()
                    .transcript
                    .palette
                    .take_pick(pick, id, &current, generation, chat_id);
                if let Some(pick) = pick {
                    if let Some(revision) = slash_revision {
                        let chat = self.selected_mut();
                        chat.transcript.focus = FocusTarget::Composer;
                        let enter = matches!(&event, Event::Key(key) if key.code == KeyCode::Enter);
                        if prompt::complete_slash(&mut chat.editor, &pick.label, revision)
                            && enter
                            && !palette::slash_needs_input(&pick.label)
                        {
                            self.dispatch_intent(UiIntent::Send)?;
                        }
                    } else {
                        self.apply_pick(pick)?;
                    }
                }
            } else if overlay.closed {
                let chat = self.selected_mut();
                chat.transcript.dismissed_slash = Some(chat.editor.revision());
                chat.transcript.focus = chat.transcript.restore_focus;
            }
            if let Some(owner) = closing_owner {
                let _ = self.sessions.finish_request(&owner);
            }
            return Ok(false);
        }
        if self.selected().transcript.read_surface.is_some() {
            if matches!(&event, Event::Key(key) if key.code == KeyCode::Esc) {
                self.selected_mut().transcript.read_surface = None;
                self.selected_mut().transcript.focus = FocusTarget::Composer;
                return Ok(false);
            }
        }
        if self.selected().transcript.inspector.is_some() {
            if matches!(&event, Event::Key(key) if key.code == KeyCode::Esc) {
                self.selected_mut().transcript.inspector = None;
                return Ok(false);
            }
        }
        if let Event::Key(key) = &event {
            if self.navigation_event(*key) {
                return Ok(false);
            }
        }
        if self.composer_question_event(&event)? || self.usage_limit_event(&event)? {
            return Ok(false);
        }
        if let Event::Key(key) = &event {
            let allow = match (key.code, key.modifiers) {
                (KeyCode::Char('a'), KeyModifiers::ALT) => Some(true),
                (KeyCode::Char('d'), KeyModifiers::ALT) => Some(false),
                _ => None,
            };
            if let Some(allow) =
                allow.filter(|_| self.selected().transcript.focus != FocusTarget::Workbench)
            {
                let chat = self.selected();
                if key.kind == crossterm::event::KeyEventKind::Press
                    && chat.chat_id() > 0
                    && !self.sidebar.geometry(self.viewport).narrow
                    && chat.transcript.inspector.is_none()
                    && chat.transcript.read_surface.is_none()
                {
                    if let Some(id) = chat
                        .transcript
                        .transcript
                        .pending_bot_ask()
                        .map(str::to_owned)
                    {
                        self.submit_bot_ask(id, allow);
                    }
                }
                return Ok(false);
            }
        }
        if self.sidebar_event(&event)? {
            return Ok(false);
        }
        // Only top-tab/focus keys escape a focused terminal. Ctrl+C, Esc,
        // Enter, paste and all other section keys stay with the workspace.
        if let Event::Key(key) = &event {
            if key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::ALT)
                && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
            {
                self.sessions
                    .move_selected(&self.state.connection, key.code == KeyCode::PageDown);
                return Ok(false);
            }
            if key.modifiers == KeyModifiers::CONTROL
                && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown)
            {
                let tabs = self
                    .sessions
                    .tabs(&self.state.connection, settings::resources);
                let index = tabs.iter().position(|tab| tab.selected).unwrap_or(0);
                let next = if key.code == KeyCode::PageDown {
                    (index + 1) % tabs.len()
                } else {
                    (index + tabs.len() - 1) % tabs.len()
                };
                let target = tabs[next].id;
                self.dispatch_intent(UiIntent::ActivateTab(target))?;
                return Ok(false);
            }
            if key.code == KeyCode::F(11)
                && self.selected().transcript.focus != FocusTarget::Workbench
            {
                let chat = self.selected_mut();
                chat.transcript.focus = FocusTarget::Transcript;
                let transcript = &chat.transcript.transcript;
                let targets = transcript.reading_targets(chat.transcript.running);
                let selected = chat
                    .transcript
                    .focused_tool
                    .filter(|id| targets.contains(id))
                    .or_else(|| {
                        targets
                            .iter()
                            .copied()
                            .find(|&id| transcript.tool_target(id).is_some())
                    })
                    .or_else(|| targets.first().copied());
                if let Some(target) = selected {
                    chat.transcript.focused_tool = Some(target);
                    chat.reading = ReadingPosition::Anchored {
                        source: SourceAnchor {
                            block: target.0,
                            line: usize::MAX,
                            byte: 0,
                        },
                        viewport_row: 0,
                    };
                }
                return Ok(false);
            }
            if key.code == KeyCode::F(10) {
                let chat = self.selected_mut();
                chat.transcript.focus = if chat.transcript.focus == FocusTarget::Workbench {
                    FocusTarget::Composer
                } else if chat.workbench.is_open() {
                    FocusTarget::Workbench
                } else {
                    FocusTarget::Composer
                };
                return Ok(false);
            }
        }
        if self.retry_key(&event)? {
            return Ok(false);
        }
        if self.selected().transcript.focus == FocusTarget::Workbench {
            self.handle_workbench(&event)?;
            return Ok(false);
        }
        if let Event::Key(key) = &event {
            if key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
                && matches!(key.code, KeyCode::Char('c' | 'C'))
            {
                self.handle_shortcut(ShortcutAction::CopyLastResponse)?;
                return Ok(false);
            }
        }
        if self.selected().transcript.focus == FocusTarget::Transcript {
            if self.handle_transcript(&event)? {
                return Ok(false);
            }
        }
        if let Event::Key(key) = &event {
            let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
            if ctrl && key.code == KeyCode::Char('p') {
                self.open_picker(PickerKind::Commands.into(), false)?;
                return Ok(false);
            }
            if ctrl && key.code == KeyCode::Char('r') {
                self.reconnect_run()?;
                return Ok(false);
            }
            if key.code == KeyCode::F(2) {
                self.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))?;
                return Ok(false);
            }
            if key.modifiers.contains(KeyModifiers::ALT) && key.code == KeyCode::Char('w') {
                self.dispatch_intent(UiIntent::CloseTab(id))?;
                return Ok(false);
            }
            if key.modifiers.contains(KeyModifiers::ALT) && key.code == KeyCode::Char('r') {
                self.dispatch_intent(UiIntent::ReopenTab)?;
                return Ok(false);
            }
            if key.modifiers.contains(KeyModifiers::ALT) && key.code == KeyCode::Char('m') {
                self.open_picker(PickerKind::Machines.into(), false)?;
                return Ok(false);
            }
            if let Some((name, shift)) = terminal_shortcut_key(key) {
                if let Some(action) = resolve_shortcut(
                    ShortcutSurface::Tui,
                    tui_shortcut_platform(),
                    ShortcutContext {
                        editable: false,
                        surface_open: false,
                        run_active: self.selected().can_stop_run(),
                    },
                    &name,
                    ctrl,
                    key.modifiers.contains(KeyModifiers::SUPER),
                    key.modifiers.contains(KeyModifiers::ALT),
                    shift,
                ) {
                    self.handle_shortcut(action)?;
                    return Ok(false);
                }
            }
            match key.code {
                KeyCode::Esc | KeyCode::Char('d') if key.code == KeyCode::Esc || ctrl => {
                    return Ok(self.guarded_quit());
                }
                KeyCode::Char('?') if !ctrl && self.selected().editor.is_empty() => {
                    self.handle_shortcut(ShortcutAction::ShowShortcuts)?;
                    return Ok(false);
                }
                KeyCode::Char('c') if ctrl => {
                    self.selected_mut().editor.clear();
                    return Ok(false);
                }
                KeyCode::PageUp => {
                    self.selected_mut().transcript.scroll_rows -= 10;
                    self.load_older()?;
                    return Ok(false);
                }
                KeyCode::PageDown => {
                    self.selected_mut().transcript.scroll_rows += 10;
                    return Ok(false);
                }
                KeyCode::End => {
                    self.selected_mut().reading = ReadingPosition::FollowLatest;
                    return Ok(false);
                }
                KeyCode::Tab if prompt::slash_suggestion(&self.selected().editor).is_some() => {
                    self.suggest_slash()?;
                    return Ok(false);
                }
                _ => {}
            }
        }
        if self.selected().transcript.focus == FocusTarget::Composer {
            if let Event::Key(key) = &event {
                if key.modifiers.is_empty() && matches!(key.code, KeyCode::Up | KeyCode::Down) {
                    match self.selected_mut().recall_prompt(key.code == KeyCode::Up) {
                        Some(true) => return Ok(false),
                        Some(false) if key.code == KeyCode::Up => {
                            self.load_older()?;
                            return Ok(false);
                        }
                        _ => {}
                    }
                }
            }
        }
        let chat = self.selected_mut();
        let result = prompt::handle_event(
            &mut chat.editor,
            &event,
            chat.transcript.editor_width,
            !chat.context.attachments.is_empty(),
        );
        if let Some(intent) = result.intent {
            self.dispatch_intent(intent)?;
        } else if result.edited && self.selected().transcript.focus == FocusTarget::Composer {
            self.suggest_slash()?;
        }
        Ok(false)
    }

    fn suggest_slash(&mut self) -> anyhow::Result<()> {
        let chat = self.selected();
        let revision = chat.editor.revision();
        if chat.transcript.dismissed_slash == Some(revision) {
            return Ok(());
        }
        let Some(token) = prompt::slash_suggestion(&chat.editor).map(str::to_owned) else {
            return Ok(());
        };
        let context = self.picker_context(false);
        let owner = self
            .sessions
            .capture_request(self.selected_id(), RequestKind::View)?;
        let chat = self.selected_mut();
        chat.transcript
            .palette
            .open_slash(owner.clone(), context, &token, revision);
        chat.transcript.picker_owner = Some(owner);
        if chat.transcript.palette.rows().is_empty() {
            self.close_picker();
        } else {
            chat.transcript.restore_focus = FocusTarget::Composer;
            chat.transcript.focus = FocusTarget::Overlay;
        }
        Ok(())
    }

    fn composer_owns_subagent_keys(&self) -> bool {
        let chat = self.selected();
        chat.transcript.focus == FocusTarget::Composer
            && !self.sidebar.focused
            && self.close_confirmation.is_none()
            && self.copy_menu.is_none()
            && !self.machine_switch_pending
    }

    /// Shared capture/intent entry points for the composer and leader commands.
    /// No request, run control or draft mutation is involved in choosing a chat.
    pub(super) fn capture_subagent_pick(&self) -> Option<(TabId, prompt::AgentPick)> {
        self.composer_agents().map(|(tab, pick, _)| (tab, pick))
    }

    fn release_transferred_subagent_prefix(&mut self) {
        if self.sessions.states().all(|owner| {
            owner
                .workbench
                .subagents
                .as_ref()
                .is_none_or(|pane| pane.composer_prefix.is_none())
        }) {
            return;
        }
        let current = self
            .composer_owns_subagent_keys()
            .then(|| self.capture_subagent_pick())
            .flatten();
        let stale: Vec<_> = self
            .sessions
            .states()
            .filter_map(|owner| {
                let pane = owner.workbench.subagents.as_ref()?;
                let prefix = pane.composer_prefix.as_ref()?;
                (!current
                    .as_ref()
                    .is_some_and(|(tab, pick)| *tab == owner.id() && pick == prefix))
                .then_some(owner.id())
            })
            .collect();
        for id in stale {
            self.sessions
                .get_mut(id)
                .unwrap()
                .workbench
                .subagents
                .as_mut()
                .unwrap()
                .composer_prefix = None;
        }
    }

    fn subagent_prefix_event(&mut self, event: &Event) -> anyhow::Result<bool> {
        self.release_transferred_subagent_prefix();
        let pending = self.sessions.states().find_map(|owner| {
            owner
                .workbench
                .subagents
                .as_ref()?
                .composer_prefix
                .as_ref()?;
            Some(owner.id())
        });
        if let Some(owner) = pending {
            let prefix = self
                .sessions
                .get_mut(owner)
                .unwrap()
                .workbench
                .subagents
                .as_mut()
                .unwrap()
                .composer_prefix
                .take()
                .unwrap();
            if let Event::Key(key) = event {
                if key.modifiers.is_empty() {
                    let movement = match key.code {
                        KeyCode::Down | KeyCode::Right => Some(prompt::AgentMove::Next),
                        KeyCode::Left => Some(prompt::AgentMove::Previous),
                        KeyCode::Up => Some(prompt::AgentMove::Main),
                        KeyCode::Char(number @ '1'..='9') => {
                            let index = number as usize - '1' as usize;
                            (index < self.agent_numbers).then_some(prompt::AgentMove::Child(index))
                        }
                        _ => None,
                    };
                    if let Some(intent) = movement
                        .and_then(|movement| prefix.intent(movement, self.selected().chat_id()))
                    {
                        self.dispatch_intent(intent)?;
                        self.selected_mut().transcript.focus = FocusTarget::Composer;
                    }
                    // Esc and incompatible typed keys cancel, not quit/edit/send.
                    // Function/focus keys still reach their existing owners.
                    return Ok(matches!(
                        key.code,
                        KeyCode::Esc
                            | KeyCode::Char(_)
                            | KeyCode::Up
                            | KeyCode::Down
                            | KeyCode::Left
                            | KeyCode::Right
                    ));
                }
            }
            // Focus/tab/machine shortcuts, pointer and paste keep their owners.
            return Ok(false);
        }
        if self.composer_owns_subagent_keys()
            && matches!(event, Event::Key(key) if key.code == KeyCode::Char('x')
                && key.modifiers == KeyModifiers::CONTROL)
        {
            if let Some((owner, prefix)) = self.capture_subagent_pick() {
                self.agent_numbers = 0;
                self.sessions
                    .get_mut(owner)
                    .unwrap()
                    .workbench
                    .subagents
                    .as_mut()
                    .unwrap()
                    .composer_prefix = Some(prefix);
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub(super) fn handle_shortcut(&mut self, action: ShortcutAction) -> anyhow::Result<()> {
        match action {
            ShortcutAction::CommandPalette => {
                self.open_picker(PickerKind::Commands.into(), false)?
            }
            ShortcutAction::NewChat => self.dispatch_intent(UiIntent::NewDraft)?,
            ShortcutAction::SearchChats => self.open_picker(PickerKind::Chats.into(), true)?,
            ShortcutAction::SearchProjects => {
                self.open_picker(PickerKind::Projects.into(), true)?
            }
            ShortcutAction::SelectModel => self.open_picker(PickerKind::Models.into(), false)?,
            ShortcutAction::SelectMainAgent => {
                self.open_picker(PickerKind::Agents.into(), false)?
            }
            ShortcutAction::SelectThinking => self.open_picker(PickerKind::Effort.into(), false)?,
            ShortcutAction::OpenSettings => {
                self.open_settings_hub(settings::hub::Section::General)?
            }
            ShortcutAction::ToggleSidebar => self.toggle_sidebar()?,
            ShortcutAction::FocusComposer => self.sidebar_prompt_focus(),
            ShortcutAction::RunStop => self.request_cancel()?,
            ShortcutAction::CopyLastResponse => {
                if let Some(target) = self.selected().transcript.transcript.last_response() {
                    self.copy_block(target, "Copy last response")?;
                }
            }
            ShortcutAction::SurfaceClose => self.dispatch_intent(UiIntent::CloseSurface)?,
            // The toggles show their effect on screen; a status line would stay behind.
            ShortcutAction::ToggleTools => {
                let transcript = &mut self.selected_mut().transcript.transcript;
                use kanto_contracts::device_preferences::ToolCallView;
                transcript.set_tool_calls(match transcript.tool_calls() {
                    ToolCallView::Full => ToolCallView::Minimal,
                    ToolCallView::Minimal => ToolCallView::Compressed,
                    ToolCallView::Compressed => ToolCallView::Full,
                });
            }
            ShortcutAction::ToggleReasoning => {
                if self
                    .selected_mut()
                    .transcript
                    .transcript
                    .toggle_reasoning()
                    .is_none()
                {
                    self.status("No thinking content in this chat");
                }
            }
            ShortcutAction::ShowShortcuts => self.open_picker(PickerScope::Shortcuts, false)?,
            _ => {}
        }
        Ok(())
    }
}

pub(super) fn tui_shortcut_platform() -> ShortcutPlatform {
    if cfg!(target_os = "macos") {
        ShortcutPlatform::MacOs
    } else {
        ShortcutPlatform::WindowsLinux
    }
}
pub(super) fn terminal_shortcut_key(key: &KeyEvent) -> Option<(String, bool)> {
    Some((
        match key.code {
            KeyCode::Esc => "Escape".into(),
            KeyCode::Enter => "Enter".into(),
            KeyCode::Backspace => "Backspace".into(),
            KeyCode::Delete => "Delete".into(),
            KeyCode::Insert => "Insert".into(),
            KeyCode::Home => "Home".into(),
            KeyCode::End => "End".into(),
            KeyCode::PageUp => "PageUp".into(),
            KeyCode::PageDown => "PageDown".into(),
            KeyCode::Up => "ArrowUp".into(),
            KeyCode::Down => "ArrowDown".into(),
            KeyCode::Left => "ArrowLeft".into(),
            KeyCode::Right => "ArrowRight".into(),
            KeyCode::Tab | KeyCode::BackTab => "Tab".into(),
            KeyCode::Char(c) => c.to_lowercase().collect(),
            KeyCode::F(number) => format!("F{number}"),
            _ => return None,
        },
        key.modifiers.contains(KeyModifiers::SHIFT) || key.code == KeyCode::BackTab,
    ))
}
