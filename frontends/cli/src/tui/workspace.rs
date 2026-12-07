//! Retained workspace owners, input routing and scoped workspace jobs.
use super::*;

#[derive(Default)]
pub(super) struct WorkbenchOwner {
    pub(super) pane: Option<Workbench<NativeConnection>>,
    pub(super) subagents: Option<SubagentsPane<NativeConnection>>,
    pub(super) subagent_scope: Option<Session>,
    pub(super) projectless_subagents_open: bool,
    pub(super) projectless_split: u16,
    /// Explicit backend-observed project binding; never ambient selected/cwd.
    pub(super) scope: Option<Session>,
}
impl WorkbenchOwner {
    pub(super) fn is_open(&self) -> bool {
        self.pane
            .as_ref()
            .is_some_and(|pane| pane.projection().open)
            || self.projectless_subagents_open
    }
    pub(super) fn control_navigation_available(&self) -> bool {
        let section = self.pane.as_ref().map(|pane| pane.projection().section);
        self.pane
            .as_ref()
            .is_none_or(|pane| pane.control_navigation_available())
            && !((section == Some(WorkbenchSection::Subagents) || self.projectless_subagents_open)
                && self
                    .subagents
                    .as_ref()
                    .is_some_and(|agents| agents.input_is_modal()))
    }
    pub(super) fn blockers(&self) -> ResourceBlockers {
        ResourceBlockers {
            dirty: self.pane.as_ref().is_some_and(|pane| !pane.can_retire()),
            live: false,
            pending_effect: self
                .subagents
                .as_ref()
                .is_some_and(|pane| !pane.can_retire()),
        }
    }
    pub(super) fn mount_subagents(
        &mut self,
        session: &Session,
        chat: i64,
    ) -> Result<(), ClientError> {
        if self.subagents.is_none() {
            self.subagents = Some(SubagentsPane::new(session.clone(), chat, None)?);
            self.subagent_scope = Some(session.clone());
            self.projectless_split = 54;
        }
        Ok(())
    }
    pub(super) fn mount(
        &mut self,
        session: &Session,
        chat: i64,
        project: &str,
        tab: TabId,
    ) -> Result<Vec<WorkbenchJob<NativeConnection>>, ClientError> {
        if let Some(pane) = &self.pane {
            if pane.project_id() == project || !pane.can_retire() {
                return Ok(Vec::new());
            }
        }
        if project.is_empty() || chat <= 0 {
            return Err(ClientError::InvalidRequest);
        }
        let mut context = session.context().clone();
        context.project_directory_id = Some(project.to_owned());
        let scope = Session::new(session.connection().clone(), context);
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(|_| ClientError::InvalidRequest)?
            .as_nanos();
        let pane = Workbench::new(scope.clone(), chat, format!("cli-{}-{nonce:x}", tab.0))?;
        self.mount_subagents(session, chat)?;
        let cleanup = self
            .pane
            .replace(pane)
            .map_or_else(Vec::new, |mut old| old.retire_language());
        self.scope = Some(scope);
        if self.projectless_subagents_open {
            self.pane
                .as_mut()
                .unwrap()
                .open(WorkbenchSection::Subagents);
            self.projectless_subagents_open = false;
        }
        Ok(cleanup)
    }
    pub(super) fn geometry(&self, content: Rect) -> workbench::WorkbenchGeometry {
        if let Some(pane) = &self.pane {
            return pane.geometry(content);
        }
        workbench::geometry(
            content,
            self.projectless_subagents_open,
            self.projectless_split,
        )
    }
}

impl TuiApp {
    pub(super) fn workbench_input_owner(&self) -> Option<TabId> {
        let chat = self.selected();
        (chat.transcript.focus == FocusTarget::Workbench
            && !(self.sidebar.visible && self.sidebar.focused)
            && self.close_confirmation.is_none()
            && !self
                .copy_menu
                .as_ref()
                .is_some_and(|menu| menu.belongs_to(chat.id()))
            && !chat.transcript.palette.is_open()
            && !chat.transcript.settings.visible())
        .then_some(chat.id())
    }
    pub(super) fn release_transferred_workbench_prefix(&mut self, previous: Option<TabId>) {
        if previous != self.workbench_input_owner() {
            if let Some(pane) = previous
                .and_then(|id| self.sessions.get_mut(id))
                .and_then(|chat| chat.workbench.pane.as_mut())
            {
                pane.release_terminal_prefix();
            }
        }
    }
    pub(super) fn cursor_style(&self) -> crossterm::cursor::SetCursorStyle {
        if self.workbench_input_owner().is_some() {
            if let Some(style) = self
                .selected()
                .workbench
                .pane
                .as_ref()
                .and_then(|pane| pane.cursor_style())
            {
                return style;
            }
        }
        crossterm::cursor::SetCursorStyle::SteadyBar
    }
    pub(super) fn spawn_workbench(
        &mut self,
        jobs: Vec<WorkbenchJob<NativeConnection>>,
    ) -> anyhow::Result<()> {
        for job in jobs {
            self.spawn_workbench_job(self.selected_id(), job)?;
        }
        Ok(())
    }
    pub(super) fn spawn_workbench_for(
        &mut self,
        tab: TabId,
        jobs: Vec<WorkbenchJob<NativeConnection>>,
    ) -> anyhow::Result<()> {
        for job in jobs {
            self.spawn_workbench_job(tab, job)?;
        }
        Ok(())
    }

    fn spawn_workbench_job(
        &mut self,
        tab: TabId,
        job: WorkbenchJob<NativeConnection>,
    ) -> anyhow::Result<()> {
        let Some(runtime) = self.state.runtime.clone() else {
            if let Some(pane) = self
                .sessions
                .get_mut(tab)
                .and_then(|chat| chat.workbench.pane.as_mut())
            {
                pane.reject_unsent_save(job);
            }
            return Ok(());
        };
        if job.is_language_close() {
            self.close_retired_language([job]);
            return Ok(());
        }
        let kind = if job.is_terminal_read() {
            RequestKind::RetainedRead
        } else {
            RequestKind::Mutation
        };
        let owner = self.sessions.capture_request(tab, kind)?;
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let result = job.execute().await;
            let _ = sender.send(Completion::Workbench(owner, result));
        });
        Ok(())
    }
    pub(super) fn poll_workbench_cleanup(&mut self) -> anyhow::Result<()> {
        if self.state.runtime.is_none() {
            return Ok(());
        }
        let tabs: Vec<_> = self
            .sessions
            .states()
            .filter(|chat| chat.workbench.pane.is_some())
            .map(|chat| chat.id())
            .collect();
        for tab in tabs {
            let chat = self.sessions.get_mut(tab).unwrap();
            if let Some(job) = chat
                .workbench
                .pane
                .as_mut()
                .and_then(Workbench::poll_terminal_cleanup)
            {
                self.spawn_workbench_job(tab, job)?;
            }
        }
        Ok(())
    }
    pub(super) fn close_retired_language(
        &self,
        jobs: impl IntoIterator<Item = WorkbenchJob<NativeConnection>>,
    ) {
        if let Some(runtime) = &self.state.runtime {
            for job in jobs {
                runtime.spawn(async move {
                    // Cleanup owns the captured session and version even if the
                    // pane is gone. It must not keep a clean chat open.
                    let mut job = job;
                    let mut delay = std::time::Duration::from_millis(250);
                    while let Some(retry) = job.execute().await.retired_language() {
                        tokio::time::sleep(delay).await;
                        delay = (delay * 2).min(std::time::Duration::from_secs(30));
                        job = retry;
                    }
                });
            }
        }
    }

    pub(super) fn handle_workbench(&mut self, event: &Event) -> anyhow::Result<()> {
        let chat = self.selected_mut();
        let Some(pane) = &mut chat.workbench.pane else {
            if chat.workbench.projectless_subagents_open {
                if let Event::Key(key) = event {
                    let control = (!chat.workbench.subagents.as_ref().unwrap().input_is_modal())
                        .then(|| navigation_key(*key))
                        .flatten();
                    match control {
                        Some(NavigationKey::Resize(delta)) => {
                            chat.workbench.projectless_split =
                                (chat.workbench.projectless_split as i16 + delta).clamp(35, 75)
                                    as u16;
                        }
                        Some(NavigationKey::Focus(_) | NavigationKey::Section(_)) => {} // only Subagents is available without a project
                        None => {
                            if let Some(intent) =
                                chat.workbench.subagents.as_mut().unwrap().handle_key(*key)
                            {
                                self.dispatch_subagent(intent)?;
                            }
                        }
                    }
                }
            } else {
                chat.transcript.focus = FocusTarget::Composer;
            }
            return Ok(());
        };
        let section = pane.projection().section;
        let modal = section == WorkbenchSection::Subagents
            && chat
                .workbench
                .subagents
                .as_ref()
                .is_some_and(|agents| agents.input_is_modal());
        let global = matches!(event, Event::Key(key) if pane.handles_navigation(*key) && !modal);
        if !global && section == WorkbenchSection::Subagents {
            if let Event::Key(key) = event {
                if let Some(intent) = chat.workbench.subagents.as_mut().unwrap().handle_key(*key) {
                    self.dispatch_subagent(intent)?;
                }
            }
            return Ok(());
        }
        let result = pane.handle_input(event);
        if !pane.projection().open {
            chat.transcript.focus = FocusTarget::Composer;
        }
        if let Some(text) = result.copy {
            self.request_workspace_copy(text, "Selected editor source");
        }
        self.spawn_workbench(result.jobs)?;
        Ok(())
    }
    pub(super) fn request_workspace_copy(&mut self, text: String, label: &str) {
        if text.len() > 1024 * 1024 {
            self.status("Too large to copy (over 1 MiB)");
            return;
        }
        // The focused owner captured exact bytes synchronously on explicit input.
        // The terminal driver consumes this immutable request before another key.
        self.clipboard_request = Some(tool_copy::ClipboardRequest {
            text,
            label: label.into(),
        });
    }
    pub(super) fn refresh_subagent_bar(&mut self) -> anyhow::Result<()> {
        let selected = self.selected();
        if selected.chat_id() <= 0 || self.capture_subagent_pick().is_some() {
            return Ok(());
        }
        self.refresh_subagents(selected.id())
    }

    pub(super) fn refresh_changed_workers(
        &mut self,
        session: &Session,
        chat_id: Option<i64>,
    ) -> anyhow::Result<()> {
        let selected = self.selected_id();
        let tabs: Vec<_> = self
            .sessions
            .states()
            .filter(|chat| {
                session.reply(Ok(())).into_current(chat.session()).is_ok()
                    && match chat_id {
                        Some(chat_id) => {
                            (chat.chat_id() == chat_id && chat.id() == selected)
                                || chat
                                    .workbench
                                    .subagents
                                    .as_ref()
                                    .is_some_and(|pane| pane.observes_chat(chat_id))
                        }
                        None => chat.workbench.subagents.is_some(),
                    }
            })
            .map(|chat| chat.id())
            .collect();
        for tab in tabs {
            self.refresh_subagents(tab)?;
        }
        Ok(())
    }

    fn refresh_subagents(&mut self, tab: TabId) -> anyhow::Result<()> {
        if self.state.runtime.is_none() {
            return Ok(());
        }
        let chat = self.sessions.get_mut(tab).unwrap();
        let session = chat.session().clone();
        let chat_id = chat.chat_id();
        chat.workbench.mount_subagents(&session, chat_id)?;
        let request = chat.workbench.subagents.as_mut().unwrap().begin_refresh();
        self.spawn_subagent(tab, RequestKind::RetainedRead, request)
    }

    fn spawn_subagent(
        &mut self,
        tab: TabId,
        kind: RequestKind,
        request: subagents::SubagentRequest<NativeConnection>,
    ) -> anyhow::Result<()> {
        let Some(runtime) = self.state.runtime.clone() else {
            return Ok(());
        };
        let owner = self.sessions.capture_request(tab, kind)?;
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let outcome = subagents::execute(request).await;
            let _ = sender.send(Completion::Subagents(owner, outcome));
        });
        Ok(())
    }

    pub(super) fn dispatch_subagent(&mut self, intent: SubagentIntent) -> anyhow::Result<()> {
        if let SubagentIntent::Copy(text) = intent {
            self.request_workspace_copy(text, "Worker details");
            return Ok(());
        }
        if self.state.runtime.is_none() {
            if let Some(pane) = self.selected_mut().workbench.subagents.as_mut() {
                if let Some(message) = match intent {
                    SubagentIntent::Inspect(_) => Some("Couldn't open the worker."),
                    SubagentIntent::Stop(_) => Some("Couldn't stop the worker."),
                    SubagentIntent::Refresh => Some("Couldn't load workers. Press r to retry."),
                    SubagentIntent::Updates(_) => {
                        Some("Couldn't follow the worker. Press u to retry.")
                    }
                    _ => None,
                } {
                    pane.error = Some(message.into());
                }
            }
            return Ok(());
        }
        let kind = if matches!(&intent, SubagentIntent::Stop(_)) {
            RequestKind::Mutation
        } else {
            RequestKind::RetainedRead
        };
        let pane = self.selected_mut().workbench.subagents.as_mut().unwrap();
        let request = match intent {
            SubagentIntent::Refresh => Some(pane.begin_refresh()),
            SubagentIntent::Inspect(id) => pane.begin_inspect(&id)?,
            SubagentIntent::Updates(id) => Some(pane.begin_updates(&id)?),
            SubagentIntent::Stop(id) => Some(pane.begin_stop(&id)?),
            SubagentIntent::OpenChat(id) => {
                self.open_chat(id)?;
                None
            }
            SubagentIntent::Copy(_) => unreachable!("copy is handled without a connection"),
        };
        if let Some(request) = request {
            self.spawn_subagent(self.selected_id(), kind, request)?;
        }
        Ok(())
    }
}
