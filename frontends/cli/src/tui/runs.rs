//! Chat submission, cancellation, reconnect and observed run updates.
use super::sessions::SessionError;
use super::*;
use crate::access::NextRunAccess;
use crate::app::original::{submit_once, SubmitError};
use kanto_contracts::runs::{AgentEvent, ToolOutcome};

pub(super) const STOP_UNCONFIRMED: &str = "Couldn't confirm the stop. Press Stop to try again.";
pub(super) const GOAL_UNCONFIRMED: &str =
    "Couldn't confirm the goal was saved. Use /goal to check.";

pub(super) const GOAL_CREATE_UNCONFIRMED: &str =
    "Couldn't confirm the goal was saved. Check Chats or use /goal --forget.";
pub(super) const GOAL_PLAN_UNCONFIRMED: &str = "Goal saved, but planning couldn't start.";
pub(super) const SEND_FAILED: &str = "Couldn't send the message.";
pub(super) const OBSERVATION_LOST: &str = "Lost the run's updates. Use /reconcile to reconnect.";

pub(super) struct RunPipe {
    pub(super) owner: RequestOwner,
    pub(super) receiver: Receiver<RuntimeEvent>,
    pub(super) failure_reported: bool,
    // Shared budget across replacement readers, reset only by explicit reconnect.
    retry_attempt: u8,
    // Dropping observation never cancels submission or backend execution.
    _observation: tokio::sync::oneshot::Sender<()>,
}

impl TuiApp {
    pub(super) fn send_message(&mut self) -> anyhow::Result<bool> {
        let text = self.selected().editor.text().to_owned();
        if text.trim().is_empty() && self.selected().context.attachments.is_empty() {
            return Ok(false);
        }
        let plan = kanto_contracts::plan_command::parse(&text).map(str::to_owned);
        if plan.is_none() && self.handle_command(text.trim())? {
            return Ok(false);
        }
        if self.selected().transcript.goal_pending {
            if self.selected().chat_id() == 0 && self.selected().transcript.unknown_goal.is_some() {
                self.status(GOAL_CREATE_UNCONFIRMED);
            } else {
                self.status("Waiting for the goal change; use /goal to read the saved goal");
            }
            return Ok(false);
        }
        let chat = self.selected();
        if chat.transcript.running || chat.pending().is_some() {
            return Ok(false);
        }
        let (prompt, mode) = match plan {
            Some(prompt) if !prompt.trim().is_empty() => (prompt, AgentRunMode::Plan),
            Some(_) => {
                self.status("/plan requires a request");
                return Ok(false);
            }
            None => (text.clone(), AgentRunMode::Build),
        };
        self.submit(prompt, text, mode)
    }
    pub(super) fn submit(
        &mut self,
        prompt: String,
        display: String,
        mode: AgentRunMode,
    ) -> anyhow::Result<bool> {
        self.submit_to(self.selected_id(), prompt, display, mode, None)
    }
    pub(super) fn submit_to(
        &mut self,
        id: TabId,
        prompt: String,
        display: String,
        mode: AgentRunMode,
        followup: Option<(ComposerContext, Option<ModelPin>)>,
    ) -> anyhow::Result<bool> {
        let chat = self.sessions.get(id).unwrap();
        if chat.transcript.transcript.retry_pending() {
            return Ok(false);
        }
        if chat.transcript.transcript.limit_pending() {
            self.retry_usage_limit(id)?;
            return Ok(false);
        }
        if followup.is_none()
            && chat.chat_id() > 0
            && !chat.snapshot_loaded()
            && chat.run().is_none()
            && chat.pending().is_none()
        {
            if chat.transcript.snapshot_failed {
                self.sessions.get_mut(id).unwrap().transcript.status = chat::SNAPSHOT_FAILED.into();
            } else {
                self.load_initial_history(id)?;
                let chat = self.sessions.get_mut(id).unwrap();
                // Keep a real notice during the wait, but no default status.
                if chat.transcript.status == "idle" {
                    chat.transcript.status.clear();
                }
            }
            return Ok(false);
        }
        if followup.is_none()
            && (chat.transcript.history_refresh_queued
                || (chat.transcript.history_pending && !chat.transcript.history_paging))
        {
            return Ok(false);
        }
        let Some(runtime) = self.state.runtime.clone() else {
            let message =
                if chat.pending().is_some() || chat.run().is_some_and(|run| run.unresolved()) {
                    "Check the chat before sending again."
                } else {
                    SEND_FAILED
                };
            self.sessions.get_mut(id).unwrap().transcript.status = message.into();
            return Ok(false);
        };
        let (begun, model_pin) = match followup {
            Some((context, model_pin)) => (
                self.sessions.begin_followup(id, display, context),
                model_pin,
            ),
            None => {
                let model_pin = chat.transcript.model_pin.clone();
                (self.sessions.begin_submission(id, display), model_pin)
            }
        };
        let owner = match begun {
            Ok(owner) => owner,
            Err(error) => {
                if !matches!(
                    error,
                    SessionError::StaleOwner | SessionError::InvalidSnapshot
                ) {
                    self.sessions.get_mut(id).unwrap().transcript.status = match error {
                        SessionError::SubmissionUnresolved | SessionError::RunUnresolved => {
                            "Check the chat before sending again."
                        }
                        _ => {
                            log::debug!("{error} (starting a message)");
                            SEND_FAILED
                        }
                    }
                    .into();
                }
                return Ok(false);
            }
        };
        let preparation = self.sessions.capture_preparation(&owner)?;
        let chat = self.sessions.get(id).unwrap();
        let chat_project = match &chat.chat_project {
            Some(project) => project
                .directory
                .as_ref()
                .map(|directory| directory.id.clone()),
            None if chat.chat_id() == 0 => chat.session().context().project_directory_id.clone(),
            None => None,
        };
        self.sessions.get_mut(id).unwrap().transcript.status = "starting agent".into();
        self.sessions.get_mut(id).unwrap().transcript.running = true;
        self.sessions
            .get_mut(id)
            .unwrap()
            .transcript
            .cancel_requested = false;
        let (sender, receiver) = mpsc::sync_channel(256);
        let (observation, mut closed) = tokio::sync::oneshot::channel();
        self.pipes.push(RunPipe {
            owner: owner.clone(),
            receiver,
            failure_reported: false,
            retry_attempt: 0,
            _observation: observation,
        });
        let codemode = self.state.codemode;
        runtime.spawn(async move {
            let session = &preparation.owner().session;
            let pins = preparation.context();
            let result = async {
                let chat_id = preparation.owner().source_chat;
                let saved_runtime = if chat_id > 0 {
                    session
                        .connection()
                        .load_chat_runtime(chat_id)
                        .await
                        .map_err(send_preparation_failed)?
                } else {
                    None
                };
                let worktree = saved_runtime.as_ref().and_then(|saved| saved.worktree.clone());
                let defaults = match saved_runtime {
                    Some(saved) => Some(
                        kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
                            agent_id: saved.agent_id,
                            provider_id: saved.provider_id,
                            model_id: saved.model_id,
                            thinking_variant: saved.thinking_variant,
                            model_selection: saved.model_selection,
                        },
                    ),
                    None => session
                        .connection()
                        .load_default_runtime()
                        .await
                        .map_err(send_preparation_failed)?,
                };
                let project = match &pins.project {
                    ContextPin::Pinned(id) => Some(id.clone()),
                    ContextPin::Auto => chat_project,
                };
                // Auto unresolved is backend intent, never prompt regex or CWD registration.
                let model_selection = model_pin.map(|pin| {
                    kanto_contracts::providers::pools::ModelSelection::Direct {
                        provider_id: pin.provider_id,
                        account_id: pin.account_id,
                        model_id: pin.model_id,
                        protocol: pin.protocol,
                    }
                });
                let mut intent = AgentChatIntent {
                    model_selection: None,
                    project_directory_id: project,
                    chat_id,
                    bot_id: pins.bot.clone(),
                    mode,
                    access_scope: preparation.access(),
                    prompt,
                    agent_id: pins.agent.clone(),
                    preferred_provider_id: pins.provider.clone(),
                    preferred_account_id: pins.account.clone(),
                    preferred_model_id: pins.model.clone(),
                    thinking_variant: pins.thinking,
                    speed_variant: pins.speed,
                    attachment_ids: pins.attachments.clone(),
                    worktree,
                    codemode: Some(codemode),
                };
                kanto_frontend_shared::commands::model_selection::bind(
                    &mut intent,
                    model_selection,
                );
                kanto_frontend_shared::commands::model_selection::apply_defaults(
                    &mut intent,
                    defaults.as_ref(),
                );
                if preparation.owner().source_chat > 0 && pins.selected_access.is_none() {
                    let current = NextRunAccess {
                        chat_id: preparation.owner().source_chat,
                        requested: None,
                    }
                    .prepare(session)
                    .await
                    .map_err(send_preparation_failed)?;
                    if current != preparation.access() {
                        let _ = sender.try_send(RuntimeEvent::SubmissionAccessChanged {
                            generation: owner.request_generation,
                            access: current,
                        });
                        return Ok(None);
                    }
                }
                preparation
                    .freeze_intent(intent)
                    .map_err(send_preparation_failed)?;
                let submitted = preparation
                    .submitted()
                    .ok_or_else(|| {
                        log::debug!("Prepared message missing");
                        (true, SEND_FAILED.to_owned())
                    })?;
                submit_once(session, submitted)
                    .await
                    .map(Some)
                    .map_err(|error| match error {
                        SubmitError::Refused(error) => {
                            log::debug!("{error} (sending the message)");
                            (true, SEND_FAILED.to_owned())
                        }
                        SubmitError::Unconfirmed(error) => {
                            log::debug!("{error} (sending the message)");
                            (false, "Check the chat before sending again.".to_owned())
                        }
                    })
            }
            .await;
            let generation = owner.request_generation;
            match result {
                Ok(None) => {}
                Ok(Some(admission)) => {
                    let ticket = RunTicket {
                        run_id: admission.receipt.run.run_id.clone(),
                        chat_id: admission.receipt.run.chat_id,
                        accepted_sequence: 0,
                    };
                    let _ = sender.try_send(RuntimeEvent::OriginalAccepted {
                        generation,
                        receipt: admission.receipt,
                        startup: admission.startup,
                    });
                    let result = tokio::select! {
                        _ = &mut closed => return,
                        result = stream::forward_stream(session, &sender, generation, ticket, 0) => result,
                    };
                    if let Err(error) = result {
                        let _ =
                            stream::publish(&sender, RuntimeEvent::Failed(generation, error.to_string())).await;
                        // Keep the failed reader's budget until the reducer replaces it.
                        let _ = closed.await;
                    }
                }
                Err((definite, message)) => {
                    let _ = sender.try_send(RuntimeEvent::SubmissionFailed {
                        generation,
                        definite,
                        message,
                    });
                }
            }
        });
        Ok(true)
    }
    pub(super) fn request_cancel(&mut self) -> anyhow::Result<()> {
        if self.state.runtime.is_none() {
            self.status("Not connected; stop wasn't sent");
            return Ok(());
        }
        let chat = self.selected_mut();
        if chat.transcript.cancel_requested {
            return Ok(());
        }
        if !chat.transcript.running
            && chat.pending().is_none()
            && chat
                .run()
                .is_none_or(|run| run.ending.is_some_and(RunEnding::is_durable))
        {
            return Ok(());
        }
        chat.transcript.cancel_requested = true;
        chat.transcript.status = "stopping…".into();
        let id = chat.id();
        if let Some(run) = chat.run() {
            let run_id = run.ticket.run_id.clone();
            self.spawn_cancel(id, run_id)?;
        }
        Ok(())
    }
    pub(super) fn spawn_cancel(&mut self, id: TabId, run_id: String) -> anyhow::Result<()> {
        let Some(runtime) = self.state.runtime.clone() else {
            return Ok(());
        };
        let owner = self.sessions.capture_request(id, RequestKind::Mutation)?;
        self.remember_command(&owner, "/stop");
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let result = owner
                .session
                .cancel_run(&run_id)
                .await
                .into_current(&owner.session)
                .map_err(|error| error.to_string());
            let payload = RuntimeEvent::CancellationResult(owner.request_generation, result);
            let _ = sender.send(Completion::Runtime(RuntimeEnvelope { owner, payload }));
        });
        Ok(())
    }
    pub(super) fn subscribe(&mut self, id: TabId) -> anyhow::Result<()> {
        self.subscribe_attempt(id, 0)
    }
    fn subscribe_attempt(&mut self, id: TabId, retry_attempt: u8) -> anyhow::Result<()> {
        let Some(runtime) = self.state.runtime.clone() else {
            return Ok(());
        };
        let (ticket, cursor) = self
            .sessions
            .get(id)
            .and_then(|chat| chat.run())
            .map(|run| (run.ticket.clone(), run.cursor))
            .ok_or(ClientError::InvalidRequest)?;
        let owner = self.sessions.capture_request(id, RequestKind::Run)?;
        // Drop the replaced observation transport, not the accepted execution.
        // Closing the pipe also drops a transport waiting for a quiet run.
        self.pipes.retain(|pipe| pipe.owner.tab != id);
        let (sender, receiver) = mpsc::sync_channel(256);
        let (observation, mut closed) = tokio::sync::oneshot::channel();
        self.pipes.push(RunPipe {
            owner: owner.clone(),
            receiver,
            failure_reported: false,
            retry_attempt,
            _observation: observation,
        });
        runtime.spawn(async move {
            if retry_attempt > 0 {
                tokio::select! {
                    _ = &mut closed => return,
                    _ = tokio::time::sleep(std::time::Duration::from_millis(250 << (retry_attempt - 1))) => {}
                }
            }
            let result = tokio::select! {
                _ = &mut closed => return,
                result = stream::forward_stream(&owner.session, &sender, owner.request_generation, ticket, cursor) => result,
            };
            if let Err(error) = result {
                let _ = stream::publish(&sender, RuntimeEvent::Failed(
                    owner.request_generation,
                    error.to_string(),
                )).await;
                let _ = closed.await;
            }
        });
        Ok(())
    }
    fn recover_observation(&mut self, owner: &RequestOwner, error: String) -> anyhow::Result<()> {
        if !self
            .sessions
            .with_request(owner, |chat| {
                chat.pending().is_none() && chat.run().is_some_and(|run| run.unresolved())
            })
            .unwrap_or(false)
        {
            return Ok(());
        }
        let Some(attempt) = self.pipes.iter().find_map(|pipe| {
            (pipe.owner.tab == owner.tab
                && pipe.owner.request_generation == owner.request_generation)
                .then_some(pipe.retry_attempt)
        }) else {
            return Ok(());
        };
        if attempt < 3 && self.state.runtime.is_some() {
            self.subscribe_attempt(owner.tab, attempt + 1)?;
        } else {
            let envelope = RuntimeEnvelope {
                owner: owner.clone(),
                payload: RuntimeEvent::Failed(owner.request_generation, error),
            };
            self.sessions
                .reconcile(&envelope, &self.state.connection, |chat, _| {
                    chat.transcript.running = false;
                    chat.transcript.status = OBSERVATION_LOST.into();
                    Ok(())
                })?;
            self.pipes.retain(|pipe| {
                pipe.owner.tab != owner.tab
                    || pipe.owner.request_generation != owner.request_generation
            });
        }
        Ok(())
    }
    pub(super) fn inspect_original(&mut self, id: TabId) -> anyhow::Result<()> {
        let Some(runtime) = self.state.runtime.clone() else {
            return Ok(());
        };
        let (owner, submitted) = match self.sessions.begin_original_read(id) {
            Ok(capture) => capture,
            Err(_) => return Ok(()),
        };
        let (sender, receiver) = mpsc::sync_channel(256);
        let (observation, mut closed) = tokio::sync::oneshot::channel();
        self.pipes.push(RunPipe {
            owner: owner.clone(),
            receiver,
            failure_reported: false,
            retry_attempt: 0,
            _observation: observation,
        });
        runtime.spawn(async move {
            let status =
                crate::app::original::observe_bounded(&owner.session, &submitted.reference)
                    .await
                    .map_err(|error| error.to_string());
            let run = match &status {
                Ok(kanto_contracts::runs::submissions::ComposerSubmissionStatus::Accepted(
                    receipt,
                )) if kanto_client::runs::submissions::receipt_matches(&submitted, receipt) => {
                    Some(RunTicket {
                        run_id: receipt.run.run_id.clone(),
                        chat_id: receipt.run.chat_id,
                        accepted_sequence: 0,
                    })
                }
                _ => None,
            };
            let _ = sender.try_send(RuntimeEvent::OriginalObserved {
                generation: owner.request_generation,
                status,
            });
            if let Some(run) = run {
                let result = tokio::select! {
                    _ = &mut closed => return,
                    result = stream::forward_stream(&owner.session, &sender, owner.request_generation, run, 0) => result,
                };
                if let Err(error) = result {
                    let _ = stream::publish(&sender, RuntimeEvent::Failed(
                        owner.request_generation,
                        error.to_string(),
                    )).await;
                    let _ = closed.await;
                }
            }
        });
        Ok(())
    }
    pub(super) fn reconnect_run(&mut self) -> anyhow::Result<()> {
        let id = self.selected_id();
        if self.selected().pending().is_some() {
            return self.inspect_original(id);
        }
        if self.selected().run().is_some_and(|run| run.unresolved()) {
            return self.subscribe(id);
        }
        self.load_initial_history(id)
    }
    pub(crate) fn apply_runtime_envelope(
        &mut self,
        envelope: RuntimeEnvelope,
    ) -> anyhow::Result<()> {
        if matches!(&envelope.payload, RuntimeEvent::RunSnapshot { .. }) {
            let RuntimeEvent::RunSnapshot {
                generation,
                snapshot,
                installed,
            } = envelope.payload
            else {
                unreachable!()
            };
            let retained_status = self
                .pipes
                .iter()
                .any(|pipe| {
                    pipe.owner.tab == envelope.owner.tab
                        && pipe.owner.request_generation == generation
                        && pipe.retry_attempt > 0
                })
                .then(|| {
                    self.sessions
                        .get(envelope.owner.tab)
                        .map(|chat| chat.transcript.status.clone())
                })
                .flatten();
            let result = if generation != envelope.owner.request_generation {
                Err("This view is out of date.".into())
            } else {
                self.install_run_observation(&envelope.owner, snapshot)
                    .map_err(|error| error.to_string())
            };
            if result.is_ok() {
                if let Some(status) = retained_status {
                    self.sessions
                        .with_request(&envelope.owner, |chat| chat.transcript.status = status);
                }
            }
            let accepted = result.is_ok();
            let _ = installed.send(result);
            if accepted {
                self.prefetch_content(envelope.owner.tab)?;
            }
            return Ok(());
        }
        let owner = envelope.owner.clone();
        match &envelope.payload {
            RuntimeEvent::OriginalObserved { generation, status } => {
                if *generation != owner.request_generation {
                    return Ok(());
                }
                if self.sessions.finish_original_read(&owner).is_err() {
                    return Ok(());
                }
                match status {
                    Ok(kanto_contracts::runs::submissions::ComposerSubmissionStatus::Accepted(
                        receipt,
                    )) => {
                        return self.apply_runtime_envelope(RuntimeEnvelope { owner: owner.clone(), payload: RuntimeEvent::OriginalAccepted {
                            generation: owner.request_generation, receipt: receipt.clone(),
                            startup: kanto_contracts::runs::submissions::ComposerStartup::NotAttemptedForObservedAcceptance,
                        } });
                    }
                    // A result check never sends again or replaces the action notice.
                    Ok(
                        kanto_contracts::runs::submissions::ComposerSubmissionStatus::NotObserved,
                    )
                    | Err(_) => {}
                }
            }
            RuntimeEvent::OriginalAccepted { .. } | RuntimeEvent::Started { .. } => {
                let (run_id, chat_id, result) = match &envelope.payload {
                    RuntimeEvent::OriginalAccepted {
                        generation,
                        receipt,
                        ..
                    } if *generation == owner.request_generation => (
                        &receipt.run.run_id,
                        &receipt.run.chat_id,
                        self.sessions.admit_original(&owner, receipt),
                    ),
                    RuntimeEvent::Started {
                        run_id, chat_id, ..
                    } => (run_id, chat_id, self.sessions.admit_started(&envelope, 0)),
                    _ => return Ok(()),
                };
                let admission = match result {
                    Ok(admission) => admission,
                    Err(_) => {
                        if matches!(&envelope.payload, RuntimeEvent::OriginalAccepted { .. }) {
                            let already_uncertain = self
                                .sessions
                                .get(owner.tab)
                                .and_then(|chat| chat.pending())
                                .is_some_and(|pending| pending.uncertain);
                            let message = "Check the chat before sending again.".to_owned();
                            if self
                                .sessions
                                .submission_failed(&owner, false, message.clone())
                                .is_ok()
                                && !already_uncertain
                            {
                                self.sessions.get_mut(owner.tab).unwrap().transcript.status =
                                    message;
                            }
                        }
                        return Ok(());
                    }
                };
                if let Some(existing) = admission.existing_tab {
                    self.pipes.retain(|pipe| {
                        pipe.owner.tab != owner.tab
                            || pipe.owner.request_generation != owner.request_generation
                    });
                    let chat = self.sessions.get_mut(owner.tab).unwrap();
                    chat.transcript.running = false;
                    chat.transcript.status = if chat.transcript.cancel_requested {
                        "Message sent. Use Stop in the open chat."
                    } else {
                        "Message sent to the open chat."
                    }
                    .into();
                    chat.transcript.cancel_requested = false;
                    let existing = self.sessions.get(existing).unwrap();
                    if owner.tab == self.selected_id()
                        && existing
                            .session()
                            .reply(Ok(()))
                            .into_current(&self.state.connection)
                            .is_ok()
                    {
                        self.open_chat(*chat_id)?;
                    } else if !existing.is_closed() {
                        self.refresh_run_history(existing.id())?;
                    }
                    return Ok(());
                }
                let chat = self.sessions.get_mut(owner.tab).unwrap();
                match &envelope.payload {
                    RuntimeEvent::OriginalAccepted { receipt, .. } if owner.source_chat == 0 => {
                        chat.set_title(receipt.run.title.clone());
                    }
                    RuntimeEvent::Started { .. } if owner.source_chat == 0 => {
                        let title = admission
                            .receipt
                            .display
                            .lines()
                            .find(|line| !line.trim().is_empty())
                            .map(|line| line.graphemes(true).take(48).collect::<String>())
                            .unwrap_or_else(|| format!("Chat {chat_id}"));
                        chat.set_title(title);
                    }
                    _ => {}
                }
                chat.transcript.running = true;
                chat.transcript.status = if matches!(
                    &envelope.payload,
                    RuntimeEvent::OriginalAccepted {
                        startup:
                            kanto_contracts::runs::submissions::ComposerStartup::BoundaryFailed,
                        ..
                    }
                ) {
                    "Check the chat before sending again.".into()
                } else {
                    "Starting…".into()
                };
                let message_id = match &envelope.payload {
                    RuntimeEvent::OriginalAccepted { receipt, .. } => Some(receipt.user_message_id),
                    _ => None,
                };
                chat.transcript.transcript.sent_message(
                    *chat_id,
                    message_id,
                    admission.receipt.display,
                );
                chat.saved_next_access = Some(admission.receipt.access);
                let session = chat.session().clone();
                chat.workbench.mount_subagents(&session, *chat_id)?;
                let cancel = chat.transcript.cancel_requested;
                // A requested project is not an observed admitted binding. Read
                // the actual public chat-project projection before file/PTY mount.
                self.load_binding(owner.tab)?;
                if cancel {
                    let run = run_id.clone();
                    self.spawn_cancel(owner.tab, run)?;
                }
            }
            RuntimeEvent::SubmissionAccessChanged { generation, access } => {
                let message = "Saved access changed. Review it before sending.";
                if *generation == owner.request_generation
                    && self
                        .sessions
                        .submission_failed(&owner, true, message.into())
                        .is_ok()
                {
                    let chat = self.sessions.get_mut(owner.tab).unwrap();
                    chat.saved_next_access = Some(*access);
                    chat.transcript.running = false;
                    chat.transcript.status = message.into();
                }
            }
            RuntimeEvent::SubmissionFailed {
                generation,
                definite,
                ..
            } => {
                if *generation != owner.request_generation {
                    return Ok(());
                }
                let already_uncertain = self
                    .sessions
                    .get(owner.tab)
                    .and_then(|chat| chat.pending())
                    .is_some_and(|pending| pending.uncertain);
                let message = if *definite {
                    SEND_FAILED
                } else {
                    "Check the chat before sending again."
                };
                if self
                    .sessions
                    .submission_failed(&owner, *definite, message.into())
                    .is_ok()
                {
                    let chat = self.sessions.get_mut(owner.tab).unwrap();
                    chat.transcript.running = false;
                    if !already_uncertain {
                        chat.transcript.status = message.into();
                    }
                    if *definite {
                        self.flush_run_history_refresh(owner.tab)?;
                    }
                }
            }
            RuntimeEvent::Failed(generation, error) => {
                if *generation == owner.request_generation {
                    self.recover_observation(&owner, error.clone())?;
                }
            }
            _ => {
                let mut acknowledged_effect = false;
                let mut run_ended = false;
                let mut goal_plan = None;
                let mut plan_todos = None;
                let mut action_notice = None;
                let observation = matches!(&envelope.payload, RuntimeEvent::SequencedAgent(..));
                let reconciled =
                    self.sessions
                        .reconcile(&envelope, &self.state.connection, |chat, payload| {
                            match payload {
                                RuntimeEvent::SequencedAgent(_, ticket, event) => {
                                    if let Some(ending) = chat
                                        .run()
                                        .and_then(|run| run.ending)
                                        .filter(|ending| ending.is_durable())
                                    {
                                        // Reattachment may project original sparse facts
                                        // under the acknowledged floor, never a new live
                                        // continuation or contradictory terminal state.
                                        if event.sequence > ticket.accepted_sequence
                                            || ending_from_event(&event.event)
                                                .is_some_and(|observed| observed != ending)
                                        {
                                            return Err(ClientError::InvalidResponse);
                                        }
                                    }
                                    chat.transcript
                                        .transcript
                                        .bind_run(ticket.clone())
                                        .map_err(|_| ClientError::InvalidResponse)?;
                                    match chat.transcript.transcript.apply(ticket, event) {
                                        ApplyResult::Applied => {
                                            if event.sequence > ticket.accepted_sequence
                                                && matches!(
                                                    &event.event,
                                                    AgentEvent::ToolResult {
                                                        name,
                                                        ok: true,
                                                        outcome: None | Some(ToolOutcome::Success),
                                                        ..
                                                    } if name == "propose_plan"
                                                )
                                            {
                                                plan_todos = Some((ticket.clone(), event.sequence));
                                            }
                                            apply_run_metadata(chat);
                                            run_ended = ending_from_event(&event.event)
                                                .is_some_and(RunEnding::is_durable);
                                            refresh_inspector(&mut chat.transcript);
                                        }
                                        ApplyResult::Duplicate => {}
                                        ApplyResult::Gap { .. } => {
                                            return Err(ClientError::InvalidResponse);
                                        }
                                        ApplyResult::WrongRun => {
                                            return Err(ClientError::StaleContext);
                                        }
                                    }
                                }
                                RuntimeEvent::CancellationResult(generation, result) => {
                                    commands::command_finished(chat, *generation, result.is_ok());
                                    acknowledged_effect = true;
                                    let notice = match result {
                                        Ok(()) => {
                                            chat.run().is_none_or(|run| run.unresolved()).then_some(
                                                ("Waiting for the run to stop…", theme::MUTED),
                                            )
                                        }
                                        // The stop RPC finished, so its request is released and Stop can be
                                        // pressed again; the run's own ending still decides what happened.
                                        Err(error) => {
                                            chat.transcript.cancel_requested = false;
                                            log::debug!("{error} (stopping the run)");
                                            Some((STOP_UNCONFIRMED, theme::ORANGE))
                                        }
                                    };
                                    if let Some((message, tone)) = notice {
                                        chat.transcript.status = message.into();
                                        // The reconnect notice hides the run status in this case.
                                        if chat.run().is_some_and(|run| {
                                            run.unresolved() && run.transport_error.is_some()
                                        }) {
                                            action_notice = Some((message, tone));
                                        }
                                    }
                                }
                                RuntimeEvent::GoalResult {
                                    result,
                                    plan_after,
                                    write,
                                    ..
                                } => {
                                    commands::command_finished(
                                        chat,
                                        payload.generation(),
                                        result.is_ok(),
                                    );
                                    let checking_write = !*write
                                        && chat.transcript.unknown_goal.as_ref().is_some_and(
                                            |unknown| {
                                                unknown.request_generation
                                                    == owner.request_generation
                                            },
                                        );
                                    match result {
                                        Ok(goal) => {
                                            acknowledged_effect = true;
                                            if *write || checking_write {
                                                chat.transcript.goal_pending = false;
                                                chat.transcript.unknown_goal = None;
                                                let context = chat.transcript.goal_context.take();
                                                if *write {
                                                    goal_plan = Some((
                                                        goal.chat_id,
                                                        plan_after.clone(),
                                                        context,
                                                    ));
                                                }
                                            }
                                            if *write {
                                                chat.transcript.status = if goal.value.is_some() {
                                                    "Goal saved.".into()
                                                } else {
                                                    "Goal cleared.".into()
                                                };
                                            } else {
                                                show_read_surface(
                                                    chat,
                                                    &crate::commands::goal::render(goal),
                                                );
                                                chat.transcript.status = "Goal loaded.".into();
                                            }
                                        }
                                        Err((refused, error)) if !*write || *refused => {
                                            // A read changed nothing, and a refused write never started.
                                            if *write {
                                                chat.transcript.goal_pending = false;
                                                chat.transcript.goal_context = None;
                                            }
                                            acknowledged_effect = !checking_write;
                                            log::debug!("{error} (reading or saving the goal)");
                                            chat.transcript.status = if *write {
                                                "Couldn't save the goal."
                                            } else {
                                                "Couldn't read the goal."
                                            }
                                            .into();
                                        }
                                        Err((_, error)) => {
                                            // The write may have applied. Keep the original goal capture and block duplicate writes.
                                            chat.transcript.goal_pending = true;
                                            chat.transcript.unknown_goal = Some(owner.clone());
                                            log::debug!("{error} (saving the goal)");
                                            chat.transcript.status = if owner.source_chat == 0 {
                                                GOAL_CREATE_UNCONFIRMED
                                            } else {
                                                GOAL_UNCONFIRMED
                                            }
                                            .into();
                                        }
                                    }
                                }
                                RuntimeEvent::CommandResult(generation, result) => {
                                    commands::command_finished(chat, *generation, result.is_ok());
                                    match result {
                                        Ok(output) => show_read_surface(chat, output),
                                        Err(error) => {
                                            if error == commands::JOB_STOP_UNCONFIRMED {
                                                action_notice = Some((
                                                    commands::JOB_STOP_UNCONFIRMED,
                                                    theme::ORANGE,
                                                ));
                                            }
                                            chat.transcript.status = error.clone();
                                        }
                                    }
                                    acknowledged_effect = true; // this is a completed read, including a read error
                                }
                                _ => {}
                            }
                            Ok(())
                        });
                if let Err(error) = reconciled {
                    if observation {
                        self.recover_observation(&owner, error.to_string())?;
                    } else {
                        log::debug!("{error} (applying the chat update)");
                        let notice = match &envelope.payload {
                            RuntimeEvent::CancellationResult(..) => Some(STOP_UNCONFIRMED),
                            RuntimeEvent::GoalResult { write: true, .. } => Some(GOAL_UNCONFIRMED),
                            RuntimeEvent::GoalResult { write: false, .. } => {
                                Some("Couldn't read the goal.")
                            }
                            _ => None,
                        };
                        if let Some(notice) = notice {
                            let _ = self.sessions.with_request(&owner, |chat| {
                                chat.transcript.status = notice.into();
                            });
                        }
                    }
                }
                if let Some((ticket, sequence)) = plan_todos {
                    // A successful plan can leave unfinished todos untouched.
                    self.refresh_run_todos(&owner, &ticket, sequence);
                }
                if let Some((chat_id, plan, context)) = goal_plan {
                    let binding = self.sessions.bind_goal(&owner, chat_id);
                    let _ = self.sessions.finish_request(&owner);
                    match binding {
                        Ok(()) => {
                            if let Some(prompt) = plan {
                                if let Some(context) = context {
                                    self.submit_to(
                                        owner.tab,
                                        prompt.clone(),
                                        format!("/plan {prompt}"),
                                        AgentRunMode::Plan,
                                        Some(context),
                                    )?;
                                } else {
                                    self.sessions.get_mut(owner.tab).unwrap().transcript.status =
                                        "Goal saved".into();
                                }
                            }
                        }
                        Err(error) => {
                            log::debug!("{error} (opening the chat for planning)");
                            self.sessions.get_mut(owner.tab).unwrap().transcript.status =
                                match error {
                                    SessionError::ChatAlreadyRetained => {
                                        "Goal saved. Find the chat in Chats."
                                    }
                                    _ => GOAL_PLAN_UNCONFIRMED,
                                }
                                .into();
                        }
                    }
                } else if acknowledged_effect {
                    let _ = self.sessions.finish_request(&owner);
                }
                if let Some((message, tone)) = action_notice {
                    terminal::action_toast(
                        self,
                        owner.tab,
                        message,
                        tone,
                        std::time::Instant::now(),
                    );
                }
                if run_ended {
                    self.flush_run_history_refresh(owner.tab)?;
                    // A new chat is named as its first run ends; reload the visible list.
                    if !self.sidebar.focused {
                        self.refresh_sidebar()?;
                    }
                }
            }
        }
        Ok(())
    }
}

fn send_preparation_failed(error: impl std::fmt::Display) -> (bool, String) {
    log::debug!("{error} (preparing the message)");
    (true, SEND_FAILED.to_owned())
}

pub(super) fn apply_run_metadata(chat: &mut Chat) {
    let Some(run) = chat.transcript.transcript.run_projection() else {
        return;
    };
    chat.transcript.cancel_requested |= run.cancellation_requested;
    if let Some(ending) = run.ending {
        use kanto_frontend_shared::conversations::ending::RunEnding;
        chat.transcript.running = false;
        if ending.is_durable() {
            chat.transcript.cancel_requested = false;
        }
        if ending == RunEnding::Completed {
            chat.transcript.status = "completed".into();
        } else {
            chat.transcript.status.clear();
        }
    } else if let Some(activity) = &run.activity {
        chat.transcript.status = activity.to_lowercase();
    } else if run.error.is_some() {
        chat.transcript.running = false;
        chat.transcript.status.clear();
    }
}
