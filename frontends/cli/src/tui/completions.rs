//! Typed asynchronous replies and their application to captured TUI owners.
use super::*;

/// Typed completions preserve origin BEFORE awaiting, including errors/EOF.
pub(super) enum Completion {
    Runtime(RuntimeEnvelope),
    Occurrence(
        RequestOwner,
        String,
        String,
        Result<kanto_contracts::schedules::OccurrencePage, ClientError>,
    ),
    Retry(RequestOwner, retry::Reply),
    UsageLimit(RequestOwner, BlockId, usage_limit::Reply),
    RunChanged(crate::connection::Session, i64, String),
    RunTodos {
        owner: RequestOwner,
        ticket: RunTicket,
        through: i64,
        todos: Vec<kanto_contracts::todos::Todo>,
    },
    BotAskAnswer(RequestOwner, String, Result<(), ClientError>),
    QuestionAnswer(
        RequestOwner,
        String,
        &'static str,
        Result<kanto_contracts::runs::questions::PendingQuestion, ClientError>,
    ),
    Picker(PickerReply),
    Sidebar(
        PickerReply,
        Option<kanto_contracts::attention::AttentionFeed>,
    ),
    RowStatuses(
        crate::connection::Session,
        Option<Vec<kanto_contracts::conversations::sessions::StoredChatSummary>>,
        Option<kanto_contracts::attention::AttentionFeed>,
        Option<kanto_contracts::runs::history::RunPage>,
    ),
    Seen(sidebar::SeenReply),
    Agents(Result<Vec<kanto_contracts::configuration::StoredAgent>, ClientError>),
    SidebarBot(RequestOwner, u64, Result<Option<i64>, ClientError>),
    Hub(settings::hub::Outcome),
    TerminalMotion(Option<device_preferences::MotionChoice>),
    LeaderSaved(TabId, leader::SaveResult),
    Backup(RequestOwner, settings::hub::backup::Reply),
    BrowserProfiles(RequestOwner, settings::hub::browser::Reply),
    ContextSettings(settings::context::Outcome),
    McpSettings(settings::mcp::Outcome),
    SkillsSettings(settings::skills::Outcome),
    MemorySettings(settings::memory::Outcome),
    EditorPreferences(editor_preferences::Outcome),
    Snapshot(
        RequestOwner,
        Result<sessions::ValidatedChatSnapshot, ClientError>,
    ),
    Project(RequestOwner, picker::ProjectReply),
    Folder(RequestOwner, picker::ProjectReply),
    Binding(RequestOwner, Result<Option<ProjectSelection>, ClientError>),
    BindingRetry(
        RequestOwner,
        u8,
        Result<Option<ProjectSelection>, ClientError>,
    ),
    History(
        RequestOwner,
        TranscriptRequest,
        Result<TranscriptPage, ClientError>,
    ),
    Content(
        RequestOwner,
        ContentRequest,
        Result<ContentPage, ClientError>,
    ),
    Presentation(
        RequestOwner,
        ToolTarget,
        ToolSource,
        u8,
        Result<Option<String>, ClientError>,
    ),
    Syntax(
        RequestOwner,
        transcript::SyntaxTicket,
        ToolSource,
        kanto_client::connection::Reply<
            kanto_contracts::conversations::captured_syntax::CapturedSyntaxView,
        >,
    ),
    Workbench(RequestOwner, WorkbenchOutcome<NativeConnection>),
    Machine(machines::Reply),
    MachineCheck(machines::Check),
    ChatTitles(
        crate::connection::Session,
        Result<Vec<kanto_contracts::conversations::sessions::StoredChatSummary>, ClientError>,
    ),
    WorkersChanged(crate::connection::Session, Option<i64>),
    Subagents(RequestOwner, SubagentCompletion<RunEvents>),
    SubagentFeedEnded(
        RequestOwner,
        subagents::RunFeed<RunEvents, NativeConnection>,
    ),
    SubagentUpdate(
        RequestOwner,
        subagents::RunUpdate,
        subagents::RunFeed<RunEvents, NativeConnection>,
    ),
}

/// Failure notices these completions set. The same request's success clears its notice.

impl TuiApp {
    fn binding_completion(
        &mut self,
        owner: RequestOwner,
        attempt: u8,
        result: Result<Option<ProjectSelection>, ClientError>,
    ) {
        let mut cleanup = Vec::new();
        let retry = self.sessions.with_request(&owner, |chat| {
            let project = match result {
                Ok(Some(project)) => project,
                Ok(None) => return false,
                Err(_) => return true,
            };
            if let Some(directory) = &project.directory {
                if directory.id.is_empty() {
                    return true;
                }
                let session = chat.session().clone();
                let chat_id = chat.chat_id();
                match chat
                    .workbench
                    .mount(&session, chat_id, &directory.id, owner.tab)
                {
                    Ok(jobs) => cleanup = jobs,
                    Err(_) => return true,
                }
            }
            chat.chat_project = Some(project);
            false
        });
        self.close_retired_language(cleanup);
        if retry == Some(true) && attempt < 2 {
            if let Some(runtime) = self.state.runtime.clone() {
                let sender = self.sender.clone();
                runtime.spawn(async move {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        250 * u64::from(attempt + 1),
                    ))
                    .await;
                    let result = owner
                        .session
                        .connection()
                        .transcript_page(TranscriptRequest {
                            chat_id: owner.source_chat,
                            before: None,
                            through: 0,
                            limit: 1,
                        })
                        .await
                        .map(|page| page.project);
                    let _ = sender.send(Completion::BindingRetry(owner, attempt + 1, result));
                });
                return;
            }
        }
        let _ = self.sessions.finish_request(&owner);
    }

    /// Reads the agent list once when the terminal starts, so the status line can name the main agent.
    pub(super) fn load_agents(&self) {
        let Some(runtime) = self.state.runtime.clone() else {
            return;
        };
        let session = self.state.connection.clone();
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let result = session.connection().list_agents().await;
            let _ = sender.send(Completion::Agents(result));
        });
    }
}

impl TuiApp {
    pub(super) fn apply_completion(&mut self, completion: Completion) -> anyhow::Result<()> {
        let previous = self.workbench_input_owner();
        let result = self.apply_completion_inner(completion);
        self.release_transferred_workbench_prefix(previous);
        result
    }
    pub(super) fn apply_completion_inner(&mut self, completion: Completion) -> anyhow::Result<()> {
        match completion {
            Completion::Runtime(frame) => self.apply_runtime_envelope(frame)?,
            Completion::Retry(owner, reply) => self.retry_reply(owner, reply)?,
            Completion::BotAskAnswer(owner, id, result) => {
                if result.is_err() {
                    self.sessions.with_request(&owner, |chat| {
                        chat.transcript.transcript.bot_ask_answer_failed(id);
                    });
                }
                let _ = self.sessions.finish_request(&owner);
            }
            Completion::QuestionAnswer(owner, id, failure, result) => {
                self.sessions.with_request(&owner, |chat| match result {
                    Ok(question) => {
                        if let Err(error) = chat.transcript.transcript.question_answered(&question)
                        {
                            log::debug!("{error} (showing the answer)");
                        }
                    }
                    Err(error) => {
                        log::debug!("{error} (resolving the question)");
                        chat.transcript
                            .transcript
                            .question_submitting(&id, false, Some(failure));
                    }
                });
                let _ = self.sessions.finish_request(&owner);
            }
            Completion::Hub(outcome) => self.hub_completion(outcome),
            Completion::TerminalMotion(choice) => self.terminal_motion_reply(choice),
            Completion::LeaderSaved(tab, result) => self.leader_saved(tab, result),
            Completion::Backup(owner, reply) => self.backup_reply(owner, reply),
            Completion::BrowserProfiles(owner, reply) => self.browser_profiles_reply(owner, reply),
            Completion::ContextSettings(outcome) => self.context_settings_completion(outcome),
            Completion::McpSettings(outcome) => self.mcp_settings_completion(outcome),
            Completion::SkillsSettings(outcome) => self.skills_settings_completion(outcome),
            Completion::MemorySettings(outcome) => self.memory_settings_completion(outcome),
            Completion::EditorPreferences(outcome) => self.editor_preferences_completion(outcome),
            Completion::Sidebar(reply, feed) => self.sidebar_completion(reply, feed),
            Completion::RunTodos {
                owner,
                ticket,
                through,
                todos,
            } => self.run_todos_reply(&owner, &ticket, through, todos),
            Completion::RowStatuses(session, chats, feed, runs) => {
                self.row_status_reply(session, chats, feed, runs)
            }
            Completion::Seen(reply) => self.seen_reply(reply),
            Completion::Machine(reply) => self.machine_completion(reply)?,
            Completion::MachineCheck(check) => self.machine_check_completion(check),
            Completion::ChatTitles(session, Ok(chats)) => {
                // Only tabs on the machine the list came from; a failed read
                // keeps the current titles.
                let ids = self
                    .sessions
                    .states()
                    .filter(|s| s.session().context() == session.context())
                    .map(|s| (s.id(), s.chat_id()))
                    .collect::<Vec<_>>();
                for (id, chat_id) in ids {
                    let Some(chat) = chats.iter().find(|c| c.id == chat_id && chat_id != 0) else {
                        continue;
                    };
                    let tab = self.sessions.get_mut(id).unwrap();
                    if tab.title() != chat.title && !chat.title.trim().is_empty() {
                        tab.set_title(chat.title.clone());
                    }
                }
            }
            Completion::ChatTitles(_, Err(_)) => {}
            Completion::SidebarBot(owner, generation, result) => {
                self.sidebar_bot_completion(owner, generation, result)?
            }
            Completion::Agents(result) => {
                if let Ok(agents) = result {
                    self.agents = agents;
                }
            }
            Completion::Picker(reply) => {
                let owner = reply.ticket.owner.clone();
                let retry = self.sessions.with_request(&owner, |chat| {
                    let id = chat.id();
                    let session = chat.session().clone();
                    let selection = chat.selection_generation();
                    let chat_id = chat.chat_id();
                    let palette = &mut chat.transcript.palette;
                    if palette.apply(reply, id, &session, selection, chat_id) {
                        palette.take_read_retry()
                    } else {
                        None
                    }
                });
                self.spawn_picker(retry.flatten());
                // Query/page refresh uses this same captured picker owner until
                // overlay close. Finishing after page one would reject page two.
            }
            Completion::UsageLimit(owner, block, reply) => {
                self.usage_limit_reply(owner, block, reply)?
            }
            Completion::Occurrence(owner, schedule, occurrence, result) => {
                self.occurrence_completion(owner, schedule, occurrence, result)?;
            }
            Completion::RunChanged(session, chat_id, run) => {
                self.refresh_changed_workers(&session, Some(chat_id))?;
                let chat = self.selected();
                if chat.chat_id() == chat_id
                    && session.reply(Ok(())).into_current(chat.session()).is_ok()
                    && chat
                        .run()
                        .is_none_or(|current| !current.unresolved() && current.ticket.run_id != run)
                {
                    let id = chat.id();
                    if chat.transcript.transcript.current_limit_block().is_some() {
                        self.read_usage_limit(id, true)?;
                    }
                    self.refresh_run_history(id)?;
                }
            }
            Completion::Snapshot(owner, result) => {
                if self.sessions.with_request(&owner, |chat| {
                    if chat.transcript.history_read.0 > owner.request_generation {
                        return false;
                    }
                    if chat.transcript.transcript.retry_pending() {
                        // Canonical history can replace the failed turn the retry reply needs.
                        chat.transcript.history_pending = false;
                        chat.transcript.history_refresh_queued = true;
                        return false;
                    }
                    true
                }) != Some(true)
                {
                    let _ = self.sessions.finish_request(&owner);
                    return Ok(());
                }
                match result {
                    Ok(validated) => {
                        let snapshot = validated.snapshot();
                        let project = snapshot
                            .history()
                            .project
                            .as_ref()
                            .and_then(|project| project.directory.as_ref())
                            .map(|directory| directory.id.clone());
                        let through = snapshot
                            .active()
                            .map_or(i64::MAX, |run| run.transcript_message_id);
                        let settled = self.sessions.get(owner.tab).and_then(|chat| {
                            chat.run()
                                .filter(|run| !run.unresolved())
                                .map(|run| run.ticket.run_id.clone())
                        });
                        let preflight = self.sessions.with_request(&owner, |chat| {
                            chat.transcript.transcript.validate_settled_chat_page(
                                snapshot.history(),
                                through,
                                settled.as_deref(),
                            )
                        });
                        match preflight {
                            Some(Ok(())) => {}
                            Some(Err(_)) => {
                                self.retry_chat_snapshot(owner.clone());
                                self.flush_run_history_refresh(owner.tab)?;
                                return Ok(());
                            }
                            None => return Ok(()),
                        }
                        let mut rejected = false;
                        if self
                            .sessions
                            .install_snapshot(validated, |view, snapshot| {
                                view.history_pending = false;
                                if view.snapshot_failed && view.status == chat::SNAPSHOT_FAILED {
                                    view.status.clear();
                                }
                                view.snapshot_failed = false;
                                view.cancel_requested = false;
                                let mut limit = view
                                    .transcript
                                    .retire_settled_run(settled.as_deref(), snapshot.history());
                                view.through = through;
                                view.next_before = snapshot.history().next_before;
                                view.transcript.load_todos(snapshot.todos().to_vec());
                                for entry in &snapshot.history().entries {
                                    match view.transcript.upsert_entry(entry.clone()) {
                                        Ok(id) => {
                                            view.content.insert(entry.message.id, id);
                                            if limit.as_ref().is_some_and(|(message, _)| {
                                                *message == entry.message.id
                                            }) {
                                                let (_, notice) = limit.take().unwrap();
                                                view.transcript.usage_limits.insert(id, notice);
                                            }
                                        }
                                        Err(_) => {
                                            rejected = true;
                                            break;
                                        }
                                    }
                                }
                                refresh_inspector(view);
                            })
                            .is_err()
                        {
                            self.retry_chat_snapshot(owner.clone());
                            self.flush_run_history_refresh(owner.tab)?;
                            return Ok(());
                        }
                        // Preflight checks every retained entry before any upsert.
                        debug_assert!(!rejected);
                        let chat = self.sessions.get_mut(owner.tab).unwrap();
                        let cleanup = if let Some(project) = project {
                            let session = chat.session().clone();
                            let chat_id = chat.chat_id();
                            chat.workbench
                                .mount(&session, chat_id, &project, owner.tab)?
                        } else {
                            Vec::new()
                        };
                        let checked_limit = Self::usage_limit_snapshot(
                            &mut chat.transcript.transcript,
                            owner.request_generation,
                        );
                        let active = chat.run().is_some();
                        if active {
                            chat.transcript.running = true;
                        }
                        self.close_retired_language(cleanup);
                        if active {
                            self.subscribe(owner.tab)?;
                        }
                        self.prefetch_content(owner.tab)?;
                        if !active && !checked_limit {
                            self.read_usage_limit(owner.tab, false)?;
                        }
                    }
                    Err(_) => self.retry_chat_snapshot(owner.clone()),
                }
                self.flush_run_history_refresh(owner.tab)?;
            }
            Completion::Binding(owner, result) => self.binding_completion(owner, 0, result),
            Completion::BindingRetry(owner, attempt, result) => {
                self.binding_completion(owner, attempt, result)
            }
            Completion::Folder(owner, reply) => {
                self.project_completion(owner, reply, picker::ProjectSurface::Folder);
            }
            Completion::Project(owner, reply) => {
                self.project_completion(owner, reply, picker::ProjectSurface::Picker);
            }
            Completion::History(owner, request, result) => {
                let mut loaded = false;
                let attempt = self
                    .sessions
                    .with_request(&owner, |chat| {
                        if chat.transcript.history_read.0 > owner.request_generation {
                            return None;
                        }
                        chat.transcript.history_pending = false;
                        if let Ok(page) = result {
                            if request.chat_id == chat.chat_id()
                                && request.through == chat.transcript.through
                                && request.before == chat.transcript.next_before
                                && sessions::valid_transcript_page(&request, &page)
                                && chat
                                    .transcript
                                    .transcript
                                    .validate_canonical_page(&page, request.through)
                                    .is_ok()
                            {
                                let next_before = page.next_before;
                                loaded = true;
                                for entry in page.entries {
                                    let message = entry.message.id;
                                    match chat.transcript.transcript.upsert_entry(entry) {
                                        Ok(id) => {
                                            chat.transcript.content.insert(message, id);
                                        }
                                        Err(_) => {
                                            loaded = false;
                                            break;
                                        }
                                    }
                                }
                                if loaded {
                                    chat.transcript.next_before = next_before;
                                }
                            }
                        }
                        Some(chat.transcript.history_read.1 + 1)
                    })
                    .flatten();
                if !loaded
                    && attempt.is_some_and(|attempt| {
                        self.read_history_page(owner.clone(), request, attempt)
                    })
                {
                    return Ok(());
                }
                let _ = self.sessions.finish_request(&owner);
                self.prefetch_content(owner.tab)?;
                self.flush_run_history_refresh(owner.tab)?;
            }
            Completion::Content(owner, request, result) => {
                let menu = self
                    .copy_menu
                    .as_ref()
                    .and_then(|menu| menu.capture(owner.tab));
                let mut refreshed_menu = None;
                let mut more = false;
                let mut copy_for_page = false;
                let attempt = self
                    .sessions
                    .with_request(&owner, |chat| {
                        if chat.transcript.content_read.0 > owner.request_generation {
                            return None;
                        }
                        chat.transcript.content_pending = false;
                        chat.transcript.content_error = false;
                        let transcript = &mut chat.transcript.transcript;
                        let copy = chat.transcript.block_copy.as_mut();
                        if let Some((target, _)) = copy.as_ref() {
                            copy_for_page = transcript.block_target(target.block).as_ref()
                                == Some(target)
                                && transcript.next_content_request(target.block).as_ref()
                                    == Some(&request);
                        }
                        if let Ok(page) = result {
                            let captured = menu.filter(|(target, _)| {
                                transcript.tool_target(target.block).as_ref() == Some(target)
                            });
                            if transcript.append_content(&request, page).is_ok() {
                                more = true;
                                if let Some((target, _)) = copy.filter(|_| copy_for_page) {
                                    *target = transcript.block_target(target.block).unwrap();
                                }
                                if let Some((target, source)) = captured {
                                    refreshed_menu = transcript
                                        .tool_target(target.block)
                                        .filter(|new| new != &target)
                                        .map(|new| (new, source));
                                }
                                refresh_inspector(&mut chat.transcript);
                            }
                        }
                        Some(chat.transcript.content_read.1 + 1)
                    })
                    .flatten();
                if !more
                    && attempt.is_some_and(|attempt| {
                        self.read_message_content(owner.clone(), request.clone(), attempt)
                    })
                {
                    return Ok(());
                }
                if !more && attempt.is_some_and(|attempt| attempt > 2) {
                    self.sessions.with_request(&owner, |chat| {
                        chat.transcript
                            .content_errors
                            .insert(request.message_id, request.offset);
                    });
                }
                let copy = attempt.and_then(|_| {
                    self.sessions
                        .get_mut(owner.tab)?
                        .transcript
                        .block_copy
                        .take()
                });
                let _ = self.sessions.finish_request(&owner);
                if owner.tab == self.selected_id() {
                    if let Some((target, label)) = copy {
                        if copy_for_page && !more {
                            self.block_copy_failed(owner.tab, tool_copy::COPY_PARTIAL);
                        } else {
                            self.copy_block(target, label)?;
                        }
                    }
                    if let Some((target, source)) = refreshed_menu {
                        self.open_tool_copy(target, Some(source))?;
                    }
                }
                if attempt.is_some() {
                    self.prefetch_content(owner.tab)?;
                }
            }
            Completion::Syntax(owner, ticket, source, reply) => {
                self.sessions.with_request(&owner, |chat| {
                    let session = chat.session().clone();
                    if chat
                        .transcript
                        .transcript
                        .accept_captured_syntax(&session, &ticket, reply)
                    {
                        if let Some((target, selected_source, lines, _)) =
                            &mut chat.transcript.inspector
                        {
                            if *target == ticket.target && *selected_source == source {
                                if let Ok(styled) = chat::inspector_lines(
                                    &chat.transcript.transcript,
                                    target,
                                    source,
                                ) {
                                    *lines = styled;
                                }
                            }
                        }
                    }
                });
                let _ = self.sessions.finish_request(&owner);
            }
            Completion::Presentation(owner, target, source, attempt, result) => {
                let mut inspect = None;
                let mut retry = false;
                self.sessions.with_request(&owner, |chat| {
                    let view = &mut chat.transcript;
                    if view.inspector.is_none()
                        || view.inspection_read.as_ref()
                            != Some(&(owner.request_generation, target.clone(), source))
                        || view.transcript.tool_target(target.block).as_ref() != Some(&target)
                    {
                        return;
                    }
                    match result {
                        Ok(Some(raw)) => match view.transcript.apply_presentation(&target, raw) {
                            Ok(()) => inspect = view.transcript.tool_target(target.block),
                            Err(_) if attempt < 2 => retry = true,
                            Err(_) => chat::inspection_failed(view, target.clone(), source),
                        },
                        Ok(None) => chat::inspection_failed(view, target.clone(), source),
                        Err(error) if error.definitely_rejected() => {
                            chat::inspection_failed(view, target.clone(), source);
                        }
                        // A lost read is not a user failure, even after the quiet retries.
                        Err(_) => retry = attempt < 2,
                    }
                    if !retry {
                        view.inspection_read = None;
                    }
                });
                if retry && self.read_tool_presentation(owner.clone(), target, source, attempt + 1)
                {
                    return Ok(());
                }
                let _ = self.sessions.finish_request(&owner);
                if let Some(target) = inspect {
                    self.inspect_tool(target, source);
                }
            }
            Completion::Workbench(owner, outcome) => {
                let mut outcome = Some(outcome);
                self.sessions.with_request(&owner, |chat| {
                    if let (Some(scope), Some(pane)) =
                        (&chat.workbench.scope, &mut chat.workbench.pane)
                    {
                        if pane.owns_outcome(outcome.as_ref().unwrap(), scope) {
                            let _ = pane.apply(outcome.take().unwrap(), scope);
                        }
                    }
                });
                // A document may have opened or changed just as its pane retired.
                self.close_retired_language(outcome.and_then(WorkbenchOutcome::retired_language));
                // The leaf retains uncertain mutation custody independently.
                let _ = self.sessions.finish_request(&owner);
            }
            Completion::WorkersChanged(session, chat_id) => {
                self.refresh_changed_workers(&session, chat_id)?;
            }
            Completion::Subagents(owner, outcome) => {
                let feed = self.sessions.with_request(&owner, |chat| {
                    chat.workbench
                        .subagents
                        .as_mut()
                        .unwrap()
                        .accept(chat.workbench.subagent_scope.as_ref().unwrap(), outcome)
                });
                if let Some(Ok(Some(mut feed))) = feed {
                    if let Some(runtime) = self.state.runtime.clone() {
                        let sender = self.sender.clone();
                        runtime.spawn(async move {
                            let update = feed.next().await;
                            let _ = sender.send(Completion::SubagentUpdate(owner, update, feed));
                        });
                    }
                } else {
                    let _ = self.sessions.finish_request(&owner);
                }
            }
            Completion::SubagentUpdate(owner, update, mut feed) => {
                let result = self.sessions.with_request(&owner, |chat| {
                    let pane = chat.workbench.subagents.as_mut().unwrap();
                    let result =
                        pane.accept_update(chat.workbench.subagent_scope.as_ref().unwrap(), update);
                    let retry = match &result {
                        Ok(false) | Err(ClientError::InvalidResponse | ClientError::Offline) => {
                            pane.retry_cursor(feed.run_id())
                        }
                        _ => None,
                    };
                    if !matches!(result, Ok(true)) && retry.is_none() {
                        let failed = matches!(
                            &result,
                            Err(error)
                                if !matches!(error, ClientError::Offline | ClientError::StaleContext)
                        );
                        pane.end_feed(&feed, failed);
                    }
                    (result, retry)
                });
                let advance = matches!(result, Some((Ok(true), _)));
                let retry = result.and_then(|(_, retry)| retry);
                if advance || retry.is_some() {
                    if let Some(runtime) = self.state.runtime.clone() {
                        let sender = self.sender.clone();
                        runtime.spawn(async move {
                            if advance {
                                feed.recovered();
                            }
                            if let Some(cursor) = retry {
                                if !feed.reconnect(cursor).await {
                                    let _ = sender.send(Completion::SubagentFeedEnded(owner, feed));
                                    return;
                                }
                            }
                            let update = feed.next().await;
                            let _ = sender.send(Completion::SubagentUpdate(owner, update, feed));
                        });
                    }
                } else {
                    let _ = self.sessions.finish_request(&owner);
                }
            }
            Completion::SubagentFeedEnded(owner, feed) => {
                self.sessions.with_request(&owner, |chat| {
                    chat.workbench
                        .subagents
                        .as_mut()
                        .unwrap()
                        .end_feed(&feed, true);
                });
                let _ = self.sessions.finish_request(&owner);
            }
        }
        Ok(())
    }
}
