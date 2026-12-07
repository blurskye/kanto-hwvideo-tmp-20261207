//! Retained chat view state, history loading and transcript/tool inspection.
use super::*;

pub(super) const SNAPSHOT_FAILED: &str = "Couldn't load the chat. Use /reconcile to try again.";

/// One view owner per retained session, not another application/client world.
pub(super) struct ChatView {
    pub(super) transcript: Transcript,
    pub(super) palette: Palette,
    pub(super) picker_owner: Option<RequestOwner>,
    pub(super) folder: Option<picker::FolderForm>,
    pub(super) settings: settings::SettingsOwner,
    pub(super) model_pin: Option<ModelPin>,
    pub(super) status: String,
    /// The failure notice in `status`: its kind and the request generation that set it.
    pub(super) failure: Option<(&'static str, u64)>,
    pub(super) running: bool,
    /// When this terminal first saw the current run active; drives the spinner clock.
    pub(super) running_since: Option<std::time::Instant>,
    pub(super) cancel_requested: bool,
    pub(super) goal_pending: bool,
    pub(super) goal_context: Option<(ComposerContext, Option<ModelPin>)>,
    pub(super) unknown_goal: Option<RequestOwner>,
    pub(super) focus: FocusTarget,
    pub(super) restore_focus: FocusTarget,
    pub(super) scroll_rows: isize,
    pub(super) editor_width: u16,
    pub(super) chat_group: ChatGroup,
    pub(super) dismissed_slash: Option<u64>,
    recalled_prompt: Option<(u64, BlockId)>,
    pub(super) command_draft: Option<(u64, u64)>,
    pub(super) next_before: Option<i64>,
    pub(super) through: i64,
    pub(super) content: BTreeMap<i64, BlockId>,
    pub(super) content_pending: bool,
    pub(super) block_copy: Option<(super::transcript::BlockTarget, &'static str)>,
    pub(super) content_error: bool,
    pub(super) history_pending: bool,
    pub(super) history_paging: bool,
    pub(super) history_refresh_queued: bool,
    pub(super) content_errors: BTreeMap<i64, u32>,
    pub(super) snapshot_failed: bool,
    /// Captured read generation and attempt; at most two quiet retries per read.
    pub(super) history_read: (u64, u8),
    pub(super) content_read: (u64, u8),
    pub(super) read_surface: Option<(Vec<SourceLine>, ReadingPosition)>,
    pub(super) focused_tool: Option<BlockId>,
    /// Where the transcript was last painted and the block on each row, for mouse clicks.
    pub(super) painted: (ratatui::layout::Rect, Vec<Option<SourceAnchor>>),
    pub(super) painted_copy: Vec<(ratatui::layout::Rect, SourceAnchor)>,
    pub(super) inspector: Option<(ToolTarget, ToolSource, Vec<SourceLine>, ReadingPosition)>,
    pub(super) inspection_read: Option<(u64, ToolTarget, ToolSource)>,
    pub(super) search: Option<String>,
    pub(super) history_visible: bool,
}
impl ChatView {
    pub(super) fn new(
        session: &Session,
        no_color: bool,
        device: &device_preferences::DeviceSettings,
    ) -> Self {
        let mut transcript = Transcript::new(no_color);
        transcript.set_tool_calls(device.display.chat.tool_calls);
        transcript.set_thinking(device.display.chat.thinking);
        transcript.set_codemode_calls(device.display.chat.codemode_calls);
        transcript
            .bind_origin(session)
            .expect("new immutable transcript origin");
        Self {
            transcript,
            palette: Palette::with_favorites(device.favorites.clone()),
            picker_owner: None,
            folder: None,
            settings: settings::SettingsOwner::with_device(device),
            model_pin: None,
            status: "idle".into(),
            failure: None,
            running: false,
            running_since: None,
            cancel_requested: false,
            goal_pending: false,
            goal_context: None,
            unknown_goal: None,
            focus: FocusTarget::Composer,
            restore_focus: FocusTarget::Composer,
            scroll_rows: 0,
            editor_width: 80,
            chat_group: ChatGroup::All,
            dismissed_slash: None,
            recalled_prompt: None,
            command_draft: None,
            next_before: None,
            through: i64::MAX,
            content: BTreeMap::new(),
            content_pending: false,
            block_copy: None,
            content_error: false,
            history_pending: false,
            history_paging: false,
            history_refresh_queued: false,
            content_errors: BTreeMap::new(),
            snapshot_failed: false,
            history_read: (0, 0),
            content_read: (0, 0),
            read_surface: None,
            focused_tool: None,
            painted: Default::default(),
            painted_copy: Vec::new(),
            inspector: None,
            inspection_read: None,
            search: None,
            history_visible: true,
        }
    }
}

impl Chat {
    pub(super) fn can_stop_run(&self) -> bool {
        self.transcript.running || self.run().is_some_and(|run| run.unresolved())
    }

    /// OpenCode's component/prompt/index.tsx (MIT) treats a recalled prompt
    /// differently from a draft the user has edited. Kanto reads only this chat.
    pub(super) fn recall_prompt(&mut self, older: bool) -> Option<bool> {
        let recalled = self
            .transcript
            .recalled_prompt
            .filter(|(revision, _)| *revision == self.editor.revision())
            .map(|(_, block)| block);
        if recalled.is_none() && (!older || !self.editor.is_empty()) {
            return None;
        }

        let prompts = self.transcript.transcript.prompts();
        let next = if older {
            let mut newest = prompts.rev();
            if let Some(block) = recalled {
                newest.find(|(id, _)| *id == block);
            }
            let Some(next) = newest.next() else {
                return Some(false);
            };
            Some(next)
        } else {
            let mut oldest = prompts;
            oldest.find(|(id, _)| Some(*id) == recalled);
            oldest.next()
        };
        let text = next.map_or("", |(_, text)| text);
        self.editor.replace_range(0..self.editor.text().len(), text);
        self.transcript.recalled_prompt = next.map(|(id, _)| (self.editor.revision(), id));
        Some(true)
    }
}

impl ChatView {
    /// The block painted under a terminal cell, when the cell is inside the transcript.
    pub(super) fn painted_source_at(&self, x: u16, y: u16) -> Option<SourceAnchor> {
        let (area, blocks) = &self.painted;
        if x < area.x || x >= area.right() || y < area.y || y >= area.bottom() {
            return None;
        }
        let row = usize::from(y - area.y);
        blocks.get(row).copied().flatten()
    }
}

impl ChatView {
    /// Shows a failure notice and remembers the request that set it. A notice from a newer
    /// request is never replaced by one from an older request that finishes later.
    pub(super) fn fail(&mut self, kind: &'static str, generation: u64, notice: String) {
        if self.failure.is_some_and(|(_, since)| since > generation) {
            return;
        }
        self.status = notice;
        self.failure = Some((kind, generation));
    }
    /// A success clears only a failure of its kind that an older request set.
    pub(super) fn succeed(&mut self, kind: &'static str, generation: u64) {
        if self
            .failure
            .is_some_and(|(failed, since)| failed == kind && since < generation)
            && self.status.starts_with(kind)
        {
            self.status.clear();
            self.failure = None;
        }
    }
}

impl TuiApp {
    pub(super) fn ensure_selected(&mut self, previous: TabId) -> anyhow::Result<()> {
        if self.sessions.selected(&self.state.connection).is_none() {
            let session = self.state.connection.clone();
            let no_color = self.state.no_color;
            self.sessions.fresh_draft(
                &session,
                (
                    ChatView::new(&session, no_color, &self.device),
                    WorkbenchOwner::default(),
                ),
            )?;
        }
        if self.selected_id() != previous {
            self.refresh_chat()?;
        }
        Ok(())
    }
    pub(super) fn refresh_chat(&mut self) -> anyhow::Result<()> {
        self.refresh_active_browser_profiles()?;
        self.close_picker();
        let id = self.selected_id();
        let chat = self.selected_mut();
        chat.transcript.history_pending = false;
        chat.transcript.history_refresh_queued = false;
        if !chat.has_view_request(chat.transcript.content_read.0) {
            chat.transcript.content_pending = false;
            chat.transcript.block_copy = None;
        }
        if chat.transcript.focus == FocusTarget::Overlay {
            chat.transcript.focus = chat.transcript.restore_focus;
        }
        if chat.pending().is_none() {
            if chat.workbench.pane.is_none() {
                self.load_binding(id)?;
            }
            self.load_initial_history(id)?;
        } else if chat.pending().is_some_and(|send| send.uncertain) {
            self.inspect_original(id)?;
        }
        self.prefetch_content(id)?;
        self.refresh_subagent_bar()?;
        self.refresh_sidebar()
    }
    pub(super) fn handle_transcript(&mut self, event: &Event) -> anyhow::Result<bool> {
        let Event::Key(key) = event else {
            return Ok(true);
        };
        if key.modifiers.contains(KeyModifiers::CONTROL)
            && matches!(key.code, KeyCode::Char('p' | 'k' | 't' | 'o' | 'r'))
        {
            return Ok(false); // app shortcuts still work while reading
        }
        let chat = self.selected_mut();
        if chat.transcript.read_surface.is_some() || chat.transcript.inspector.is_some() {
            match key.code {
                KeyCode::Up | KeyCode::Down => {
                    chat.transcript.scroll_rows += if key.code == KeyCode::Down { 1 } else { -1 };
                    return Ok(true);
                }
                KeyCode::PageUp | KeyCode::PageDown | KeyCode::End => return Ok(false),
                KeyCode::Char('c' | 'i' | 'a' | 'b' | 'n')
                    if chat.transcript.read_surface.is_none() => {}
                _ => return Ok(true),
            }
        }
        let selectable = if chat.transcript.inspector.is_some() {
            Vec::new()
        } else {
            chat.transcript
                .transcript
                .reading_targets(chat.transcript.running)
        };
        let targets = selectable
            .iter()
            .filter_map(|&id| chat.transcript.transcript.tool_target(id))
            .collect::<Vec<_>>();
        match key.code {
            KeyCode::Up | KeyCode::Down => {
                if !selectable.is_empty() {
                    let current = selectable
                        .iter()
                        .position(|&target| Some(target) == chat.transcript.focused_tool);
                    let index = current.map_or(
                        if key.code == KeyCode::Down {
                            0
                        } else {
                            selectable.len() - 1
                        },
                        |index| {
                            if key.code == KeyCode::Down {
                                (index + 1) % selectable.len()
                            } else {
                                (index + selectable.len() - 1) % selectable.len()
                            }
                        },
                    );
                    let target = selectable[index];
                    chat.transcript.focused_tool = Some(target);
                    let tool = chat.transcript.transcript.tool_target(target);
                    let thought = chat.transcript.transcript.reasoning_target(target);
                    chat.transcript.transcript.focus_tool(tool.as_ref());
                    chat.transcript.transcript.focus_reasoning(thought.as_ref());
                    chat.transcript.transcript.focus_activity(Some(target));
                    chat.reading = ReadingPosition::Anchored {
                        source: SourceAnchor {
                            block: target.0,
                            line: usize::MAX,
                            byte: 0,
                        },
                        viewport_row: 0,
                    };
                }
            }
            KeyCode::Enter => {
                if chat.transcript.focused_tool.is_some_and(|id| {
                    chat.transcript
                        .transcript
                        .toggle_activity(id, chat.transcript.running)
                }) {
                    return Ok(true);
                }
                if let Some(target) = targets
                    .iter()
                    .find(|target| Some(target.block) == chat.transcript.focused_tool)
                {
                    chat.transcript.transcript.toggle_tool_expanded(target);
                } else if let Some(target) = chat
                    .transcript
                    .focused_tool
                    .and_then(|id| chat.transcript.transcript.reasoning_target(id))
                {
                    chat.transcript.transcript.toggle_thought(&target);
                }
            }
            KeyCode::Char('o') if key.modifiers.is_empty() => {
                if let Some(target) = targets
                    .iter()
                    .find(|target| Some(target.block) == chat.transcript.focused_tool)
                {
                    chat.transcript.transcript.toggle_script_output(target);
                }
            }
            KeyCode::Char('c') if key.modifiers.is_empty() => {
                let reasoning = chat
                    .transcript
                    .focused_tool
                    .filter(|_| chat.transcript.inspector.is_none())
                    .and_then(|id| chat.transcript.transcript.reasoning_target(id));
                if let Some(target) = reasoning {
                    self.copy_block(target, "Copy reasoning")?;
                    return Ok(true);
                }
                let inspected = chat
                    .transcript
                    .inspector
                    .as_ref()
                    .map(|(target, source, _, _)| (target.clone(), Some(*source)));
                let selected = targets
                    .iter()
                    .find(|target| Some(target.block) == chat.transcript.focused_tool)
                    .cloned()
                    .map(|target| (target, None));
                if let Some((target, preferred)) = inspected.or(selected) {
                    self.open_tool_copy(target, preferred)?;
                } else {
                    self.status("Select a tool with ↑/↓ before copying");
                }
            }
            KeyCode::Char('i' | 'a' | 'b' | 'n') => {
                let target = chat
                    .transcript
                    .inspector
                    .as_ref()
                    .map(|(target, _, _, _)| target.clone())
                    .or_else(|| {
                        targets
                            .iter()
                            .find(|target| Some(target.block) == chat.transcript.focused_tool)
                            .cloned()
                    });
                if let Some(target) = target {
                    let source = match key.code {
                        KeyCode::Char('a') => ToolSource::Arguments,
                        KeyCode::Char('b') => ToolSource::Before,
                        KeyCode::Char('n') => ToolSource::After,
                        _ => ToolSource::Output,
                    };
                    self.inspect_tool(target, source);
                }
            }
            // Surface and question dismissal already had first refusal. Let
            // the shared app shortcut stop a run without moving reading focus.
            KeyCode::Esc if chat.transcript.running && key.modifiers.is_empty() => {
                return Ok(false);
            }
            KeyCode::Esc => {
                chat.transcript.focus = FocusTarget::Composer;
            }
            KeyCode::PageUp | KeyCode::PageDown | KeyCode::End => return Ok(false),
            _ => {}
        }
        Ok(true)
    }
    /// Keep inspection failures inside the inspector, never in the chat notice.
    pub(super) fn inspect_tool(&mut self, target: ToolTarget, source: ToolSource) {
        self.selected_mut().transcript.inspection_read = None;
        if self.open_tool_inspection(target.clone(), source).is_err() {
            inspection_failed(&mut self.selected_mut().transcript, target, source);
        }
    }
    fn open_tool_inspection(
        &mut self,
        target: ToolTarget,
        source: ToolSource,
    ) -> anyhow::Result<()> {
        let id = self.selected_id();
        let inspection = self
            .selected()
            .transcript
            .transcript
            .action(TranscriptAction::InspectTool(target.clone()))?;
        let ActionResult::Inspect(inspection) = inspection else {
            return Ok(());
        };
        if inspection.presentation_deferred && source != ToolSource::Output {
            // Keep the last valid source and reading position while the read recovers.
            if self.selected().transcript.inspector.is_none() {
                let lines = inspector_lines(
                    &self.selected().transcript.transcript,
                    &target,
                    ToolSource::Output,
                )?;
                self.selected_mut().transcript.inspector = Some((
                    target.clone(),
                    ToolSource::Output,
                    lines,
                    ReadingPosition::FollowLatest,
                ));
            }
            self.selected_mut().transcript.focus = FocusTarget::Transcript;
            let owner = self.sessions.capture_request(id, RequestKind::View)?;
            self.selected_mut().transcript.inspection_read =
                Some((owner.request_generation, target.clone(), source));
            if !self.read_tool_presentation(owner.clone(), target, source, 0) {
                self.selected_mut().transcript.inspection_read = None;
                let _ = self.sessions.finish_request(&owner);
            }
            return Ok(());
        }
        let lines = inspector_lines(&self.selected().transcript.transcript, &target, source)?;
        let reading = self
            .selected()
            .transcript
            .inspector
            .as_ref()
            .filter(|(old, selected, _, _)| old.block == target.block && *selected == source)
            .map_or(ReadingPosition::FollowLatest, |(_, _, _, reading)| *reading);
        self.selected_mut().transcript.inspector = Some((target.clone(), source, lines, reading));
        self.selected_mut().transcript.focus = FocusTarget::Transcript;
        if matches!(
            source,
            ToolSource::Before
                | ToolSource::After
                | ToolSource::FileBefore(_)
                | ToolSource::FileAfter(_)
        ) {
            if let Some(runtime) = self.state.runtime.clone() {
                let ActionResult::Copy(raw) =
                    self.selected()
                        .transcript
                        .transcript
                        .action(TranscriptAction::CopyTool {
                            target: target.clone(),
                            source,
                        })?
                else {
                    return Ok(());
                };
                let mut end = raw
                    .len()
                    .min(kanto_contracts::conversations::captured_syntax::MAX_QUERY_BYTES as usize);
                while !raw.is_char_boundary(end) {
                    end -= 1;
                }
                let owner = self.sessions.capture_request(id, RequestKind::View)?;
                let ticket = self.selected().transcript.transcript.syntax_ticket(
                    &owner.session,
                    &target,
                    source,
                    kanto_contracts::projects::language::ByteRange {
                        start: 0,
                        end: end as u32,
                    },
                    format!("cli-{}-{}", id.0, owner.request_generation),
                );
                match ticket {
                    Ok(ticket) => {
                        let sender = self.sender.clone();
                        runtime.spawn(async move {
                            let reply = transcript::read_captured_syntax(&ticket).await;
                            let _ = sender.send(Completion::Syntax(owner, ticket, source, reply));
                        });
                    }
                    Err(_) => {
                        let _ = self.sessions.finish_request(&owner);
                    } // exact source stays honestly plain
                }
            }
        }
        Ok(())
    }
    pub(super) fn open_chat(&mut self, chat_id: i64) -> anyhow::Result<()> {
        self.close_picker();
        let session = self.state.connection.clone();
        let no_color = self.state.no_color;
        self.sessions.open_chat(&session, chat_id, || {
            (
                ChatView::new(&session, no_color, &self.device),
                WorkbenchOwner::default(),
            )
        })?;
        self.refresh_chat()
    }

    pub(super) fn load_initial_history(&mut self, id: TabId) -> anyhow::Result<()> {
        let chat = self
            .sessions
            .get(id)
            .ok_or(sessions::SessionError::MissingTab)?;
        if chat.is_closed()
            || chat.chat_id() <= 0
            || chat.pending().is_some()
            || chat.run().is_some_and(|run| run.unresolved())
            || chat.transcript.history_pending
            || chat.transcript.transcript.retry_pending()
        {
            return Ok(());
        }
        if self.state.runtime.is_none() {
            return Ok(());
        }
        let owner = self.sessions.capture_request(id, RequestKind::View)?;
        if !self.read_chat_snapshot(owner.clone(), 0) {
            let _ = self.sessions.finish_request(&owner);
        }
        Ok(())
    }
    pub(super) fn refresh_run_history(&mut self, id: TabId) -> anyhow::Result<()> {
        let chat = self.sessions.get_mut(id).unwrap();
        if chat.transcript.history_pending {
            chat.transcript.history_refresh_queued = true;
            return Ok(());
        }
        self.load_initial_history(id)
    }

    pub(super) fn flush_run_history_refresh(&mut self, id: TabId) -> anyhow::Result<()> {
        let Some(chat) = self.sessions.get_mut(id) else {
            return Ok(());
        };
        if !chat.transcript.history_pending
            && std::mem::take(&mut chat.transcript.history_refresh_queued)
        {
            self.load_initial_history(id)?;
        }
        Ok(())
    }

    pub(super) fn load_binding(&mut self, id: TabId) -> anyhow::Result<()> {
        let Some(runtime) = self.state.runtime.clone() else {
            return Ok(());
        };
        let Some(chat) = self.sessions.get(id) else {
            return Ok(());
        };
        if chat.chat_id() <= 0 || chat.is_closed() {
            return Ok(());
        }
        let chat_id = chat.chat_id();
        let owner = self.sessions.capture_request(id, RequestKind::View)?;
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let result = owner
                .session
                .connection()
                .transcript_page(TranscriptRequest {
                    chat_id,
                    before: None,
                    through: 0,
                    limit: 1,
                })
                .await
                .map(|page| page.project);
            let _ = sender.send(Completion::Binding(owner, result));
        });
        Ok(())
    }
    pub(super) fn load_older(&mut self) -> anyhow::Result<()> {
        let chat = self.selected();
        let Some(before) = chat.transcript.next_before else {
            return Ok(());
        };
        if chat.transcript.history_pending {
            return Ok(());
        }
        if self.state.runtime.is_none() {
            return Ok(());
        }
        let request = TranscriptRequest {
            chat_id: chat.chat_id(),
            before: Some(before),
            through: chat.transcript.through,
            limit: PAGE_SIZE,
        };
        let id = chat.id();
        let owner = self.sessions.capture_request(id, RequestKind::View)?;
        self.read_history_page(owner, request, 0);
        Ok(())
    }
    pub(super) fn prefetch_content(&mut self, id: TabId) -> anyhow::Result<()> {
        if self.state.runtime.is_none() {
            return Ok(());
        }
        let Some(chat) = self.sessions.get(id) else {
            return Ok(());
        };
        if chat.is_closed() || chat.transcript.content_pending {
            return Ok(());
        }
        let request = chat
            .transcript
            .content
            .values()
            .filter_map(|block| chat.transcript.transcript.next_content_request(*block))
            .find(|request| {
                chat.transcript.content_errors.get(&request.message_id) != Some(&request.offset)
            });
        let Some(request) = request else {
            return Ok(());
        };
        let owner = self.sessions.capture_request(id, RequestKind::View)?;
        self.read_message_content(owner, request, 0);
        Ok(())
    }

    pub(super) fn retry_chat_snapshot(&mut self, owner: RequestOwner) {
        let attempt = self
            .sessions
            .with_request(&owner, |chat| {
                if chat.transcript.history_read.0 != owner.request_generation {
                    return None;
                }
                chat.transcript.history_pending = false;
                Some(chat.transcript.history_read.1 + 1)
            })
            .flatten();
        if attempt.is_some_and(|attempt| self.read_chat_snapshot(owner.clone(), attempt)) {
            return;
        }
        if attempt.is_some_and(|attempt| attempt > 2) {
            self.sessions.with_request(&owner, |chat| {
                chat.transcript.snapshot_failed = true;
                chat.transcript.status = SNAPSHOT_FAILED.into();
            });
        }
        let _ = self.sessions.finish_request(&owner);
    }

    pub(super) fn read_tool_presentation(
        &mut self,
        owner: RequestOwner,
        target: ToolTarget,
        source: ToolSource,
        attempt: u8,
    ) -> bool {
        let (Some(runtime), Some(message)) = (self.state.runtime.clone(), target.message_id) else {
            return false;
        };
        if attempt > 2
            || self.sessions.with_request(&owner, |chat| {
                chat.transcript.inspector.is_some()
                    && chat.transcript.inspection_read.as_ref()
                        == Some(&(owner.request_generation, target.clone(), source))
                    && chat
                        .transcript
                        .transcript
                        .tool_target(target.block)
                        .as_ref()
                        == Some(&target)
            }) != Some(true)
        {
            return false;
        }
        let sender = self.sender.clone();
        runtime.spawn(async move {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(250 * u64::from(attempt)))
                    .await;
            }
            let result = owner
                .session
                .connection()
                .tool_presentation(target.chat_id, message)
                .await;
            let _ = sender.send(Completion::Presentation(
                owner, target, source, attempt, result,
            ));
        });
        true
    }

    pub(super) fn read_chat_snapshot(&mut self, owner: RequestOwner, attempt: u8) -> bool {
        let Some(runtime) = self.state.runtime.clone() else {
            return false;
        };
        if attempt > 2
            || self.sessions.with_request(&owner, |chat| {
                if chat.pending().is_some()
                    || chat.run().is_some_and(|run| run.unresolved())
                    || (attempt > 0 && chat.transcript.history_read.0 != owner.request_generation)
                {
                    return false;
                }
                chat.transcript.history_read = (owner.request_generation, attempt);
                chat.transcript.history_pending = true;
                chat.transcript.history_paging = false;
                true
            }) != Some(true)
        {
            return false;
        }
        let sender = self.sender.clone();
        runtime.spawn(async move {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(250 * u64::from(attempt)))
                    .await;
            }
            let result = sessions::load_chat_snapshot(owner.clone()).await;
            let _ = sender.send(Completion::Snapshot(owner, result));
        });
        true
    }

    pub(super) fn read_history_page(
        &mut self,
        owner: RequestOwner,
        request: TranscriptRequest,
        attempt: u8,
    ) -> bool {
        let Some(runtime) = self.state.runtime.clone() else {
            return false;
        };
        if attempt > 2
            || self.sessions.with_request(&owner, |chat| {
                if request.chat_id != chat.chat_id()
                    || request.through != chat.transcript.through
                    || request.before != chat.transcript.next_before
                    || (attempt > 0 && chat.transcript.history_read.0 != owner.request_generation)
                {
                    return false;
                }
                chat.transcript.history_read = (owner.request_generation, attempt);
                chat.transcript.history_pending = true;
                chat.transcript.history_paging = true;
                true
            }) != Some(true)
        {
            return false;
        }
        let sender = self.sender.clone();
        runtime.spawn(async move {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(250 * u64::from(attempt)))
                    .await;
            }
            let result = owner
                .session
                .connection()
                .transcript_page(request.clone())
                .await;
            let _ = sender.send(Completion::History(owner, request, result));
        });
        true
    }

    pub(super) fn read_message_content(
        &mut self,
        owner: RequestOwner,
        request: ContentRequest,
        attempt: u8,
    ) -> bool {
        let Some(runtime) = self.state.runtime.clone() else {
            return false;
        };
        if attempt > 2
            || self.sessions.with_request(&owner, |chat| {
                let view = &mut chat.transcript;
                if view
                    .content
                    .get(&request.message_id)
                    .and_then(|block| view.transcript.next_content_request(*block))
                    .as_ref()
                    != Some(&request)
                    || (attempt > 0 && view.content_read.0 != owner.request_generation)
                {
                    return false;
                }
                chat.transcript.content_read = (owner.request_generation, attempt);
                chat.transcript.content_pending = true;
                true
            }) != Some(true)
        {
            return false;
        }
        let sender = self.sender.clone();
        runtime.spawn(async move {
            if attempt > 0 {
                tokio::time::sleep(std::time::Duration::from_millis(250 * u64::from(attempt)))
                    .await;
            }
            let result = owner
                .session
                .connection()
                .content_page(request.clone())
                .await;
            let _ = sender.send(Completion::Content(owner, request, result));
        });
        true
    }
}

pub(super) fn inspector_lines(
    transcript: &Transcript,
    target: &ToolTarget,
    source: ToolSource,
) -> anyhow::Result<Vec<SourceLine>> {
    let ActionResult::Inspect(inspection) =
        transcript.action(TranscriptAction::InspectTool(target.clone()))?
    else {
        return Ok(Vec::new());
    };
    let label = match source {
        ToolSource::Output => "Output",
        ToolSource::Arguments => "Arguments",
        ToolSource::Before | ToolSource::FileBefore(_) => "Before",
        ToolSource::After | ToolSource::FileAfter(_) => "After",
    };
    let mut lines = transcript.tool_source_lines(target, source)?;
    lines.insert(
        0,
        SourceLine {
            anchor: SourceAnchor {
                block: target.block.0,
                line: usize::MAX,
                byte: 0,
            },
            line: ratatui::text::Line::from(format!("{} · {label}", inspection.title)),
            layout: projection::SourceLayout::Plain,
        },
    );
    Ok(lines)
}

pub(super) fn inspection_failed(view: &mut ChatView, target: ToolTarget, source: ToolSource) {
    let (_, _, lines, _) = view.inspector.get_or_insert_with(|| {
        (
            target.clone(),
            source,
            Vec::new(),
            ReadingPosition::FollowLatest,
        )
    });
    if !lines.iter().any(|line| line.anchor.line == usize::MAX - 1) {
        lines.push(SourceLine {
            anchor: SourceAnchor {
                block: target.block.0,
                line: usize::MAX - 1,
                byte: 0,
            },
            line: ratatui::text::Line::from("Couldn't open details."),
            layout: projection::SourceLayout::Plain,
        });
    }
    view.focus = FocusTarget::Transcript;
}

pub(super) fn refresh_inspector(view: &mut ChatView) {
    let Some((target, source, lines, _)) = &mut view.inspector else {
        return;
    };
    let Some(current) = view.transcript.tool_target(target.block).filter(|current| {
        current.chat_id == target.chat_id
            && current.message_id == target.message_id
            && current.run_id == target.run_id
            && current.call_id == target.call_id
    }) else {
        view.inspector = None;
        view.inspection_read = None;
        return;
    };
    if let Ok(mut updated) = inspector_lines(&view.transcript, &current, *source) {
        if let Some(failure) = lines.iter().find(|line| line.anchor.line == usize::MAX - 1) {
            updated.push(failure.clone());
        }
        *target = current;
        *lines = updated;
    }
}
pub(super) fn show_read_surface(chat: &mut Chat, text: &str) {
    let lines = text
        .lines()
        .enumerate()
        .map(|(line, text)| SourceLine {
            anchor: SourceAnchor {
                block: u64::MAX,
                line,
                byte: 0,
            },
            line: ratatui::text::Line::from(crate::render::display_text(text)),
            layout: projection::SourceLayout::Plain,
        })
        .collect();
    chat.transcript.read_surface = Some((lines, ReadingPosition::FollowLatest));
    chat.transcript.focus = FocusTarget::Transcript;
}
