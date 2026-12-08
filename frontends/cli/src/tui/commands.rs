//! Slash command dispatch and scoped, read-only command output.
use super::settings::hub::Section;
use super::*;
use kanto_client::schedules::SchedulesConnection;
use kanto_contracts::tools::project::BACKGROUND_JOB_HISTORY_PAGE_SIZE;

pub(super) const JOB_STOP_UNCONFIRMED: &str = "The command may not have stopped. Check /jobs.";
pub(super) fn is_forget_new_goal(text: &str) -> bool {
    text.trim()
        .strip_prefix("/goal")
        .is_some_and(|tail| tail.starts_with(char::is_whitespace) && tail.trim() == "--forget")
}

pub(super) fn consume_command(chat: &mut Chat, revision: u64) {
    if chat.editor.revision() == revision {
        chat.editor.replace_range(0..chat.editor.text().len(), "");
    }
}

pub(super) fn command_finished(chat: &mut Chat, generation: u64, success: bool) {
    if let Some((request, revision)) = chat.transcript.command_draft {
        if request == generation {
            chat.transcript.command_draft = None;
            if success {
                consume_command(chat, revision);
            }
        }
    }
}

impl TuiApp {
    pub(super) fn remember_command(&mut self, owner: &RequestOwner, text: &str) {
        let chat = self.sessions.get_mut(owner.tab).unwrap();
        if chat.editor.text().trim() == text {
            chat.transcript.command_draft =
                Some((owner.request_generation, chat.editor.revision()));
        }
    }
    pub(super) fn read_command(&mut self, text: String) -> anyhow::Result<()> {
        let stopping = text.starts_with("/jobs stop ");
        let notice = if stopping {
            "Couldn't stop the command."
        } else if text == "/jobs" || text.starts_with("/jobs before ") {
            "Couldn't load the commands."
        } else if text.starts_with("/memory ") {
            "Couldn't load the memories."
        } else if text.starts_with("/accounts ") {
            "Couldn't load the accounts."
        } else if text.starts_with("/models ") {
            "Couldn't load the models."
        } else {
            "Couldn't run the command."
        };
        let Some(runtime) = self.state.runtime.clone() else {
            self.status(notice);
            return Ok(());
        };
        let owner = self.sessions.capture_request(
            self.selected_id(),
            if stopping {
                RequestKind::Mutation
            } else {
                RequestKind::View
            },
        )?;
        self.remember_command(&owner, &text);
        if let Some(args) = text.strip_prefix("/schedules ") {
            let mut parts = args.split_whitespace();
            if let (Some(schedule), Some(occurrence), None) =
                (parts.next(), parts.next(), parts.next())
            {
                if schedule != "--after" && occurrence != "--before" {
                    self.read_occurrence(owner, schedule.into(), occurrence.into(), None);
                    return Ok(());
                }
            }
        }
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let result = async {
                let connection = owner.session.connection();
                if text == "/schedules" || text.starts_with("/schedules --after ") {
                    let after = text.strip_prefix("/schedules --after ").map(str::trim);
                    if after.is_some_and(|after| after.split_whitespace().count() != 1) {
                        return Err(ClientError::InvalidRequest);
                    }
                    let page = connection.list_schedules(after.map(str::to_owned)).await?;
                    let unavailable = page
                        .unavailable
                        .iter()
                        .filter(|row| !row.retired)
                        .map(|row| format!("{} · {}\n  /schedules {}", row.id, row.reason, row.id));
                    let mut rows = page
                        .schedules
                        .iter()
                        .filter(|row| !row.retired)
                        .map(|row| {
                            format!(
                                "{} · {}\n  /schedules {}",
                                row.definition.name,
                                row.last.as_ref().map_or("No runs yet", |run| run.label()),
                                row.id
                            )
                        })
                        .chain(unavailable)
                        .collect::<Vec<_>>();
                    if let Some(after) = page.next_after {
                        rows.push(format!("Next page: /schedules --after {after}"));
                    }
                    return Ok(if rows.is_empty() {
                        if after.is_some() {
                            "No schedules on this page.".into()
                        } else {
                            "No schedules.".into()
                        }
                    } else {
                        rows.join("\n")
                    });
                }
                if let Some(args) = text.strip_prefix("/schedules ") {
                    let mut parts = args.split_whitespace();
                    let schedule = parts.next().ok_or(ClientError::InvalidRequest)?;
                    let before = match (parts.next(), parts.next(), parts.next()) {
                        (None, None, None) => None,
                        (Some("--before"), Some(before), None) => Some(
                            before
                                .parse::<i64>()
                                .ok()
                                .filter(|before| *before > 0)
                                .ok_or(ClientError::InvalidRequest)?,
                        ),
                        _ => return Err(ClientError::InvalidRequest),
                    };
                    let page = connection
                        .schedule_activity(schedule.into(), before)
                        .await?;
                    let mut rows = page
                        .occurrences
                        .iter()
                        .map(|row| {
                            format!(
                                "{} · {}{}\n  /schedules {schedule} {}",
                                row.due_at,
                                row.label(),
                                if row.manual { " · Test run" } else { "" },
                                row.id
                            )
                        })
                        .collect::<Vec<_>>();
                    if let Some(before) = page.next_before {
                        rows.push(format!(
                            "Next page: /schedules {schedule} --before {before}"
                        ));
                    }
                    return Ok(if rows.is_empty() {
                        if before.is_some() {
                            "History\nNo runs on this page.".into()
                        } else {
                            "History\nNo runs yet.".into()
                        }
                    } else {
                        format!("History\n{}", rows.join("\n"))
                    });
                }
                if let Some(query) = text.strip_prefix("/memory ") {
                    if owner.source_chat <= 0 {
                        return Ok("Open a saved chat to see its memories.".into());
                    }
                    let page = connection
                        .inspect_context_memories(owner.source_chat, query.into(), None)
                        .await?;
                    let more = if page.more {
                        "\n\nMore memories match; narrow the search."
                    } else {
                        ""
                    };
                    return Ok(format!(
                        "{}{more}",
                        crate::app::format_memories(&page.records)
                    ));
                }
                let before = text.strip_prefix("/jobs before ").map(str::trim);
                if text == "/jobs" || before.is_some() {
                    if owner.source_chat <= 0 {
                        return Ok("Send a message first to create a chat.".into());
                    }
                    let jobs = connection
                        .background_jobs(owner.source_chat, before)
                        .await?;
                    if jobs.is_empty() {
                        return Ok(if before.is_some() {
                            "No older background commands.".into()
                        } else {
                            "No background commands.".into()
                        });
                    }
                    let mut listing = jobs
                        .iter()
                        .map(|job| {
                            format!(
                                "{} · {} · {}\n  {}",
                                job.id,
                                job.status,
                                job.exit_code.map_or("—".into(), |code| code.to_string()),
                                job.command
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n");
                    let mut finished = jobs.iter().filter(|job| job.status != "running");
                    if let Some(last) = finished.nth(BACKGROUND_JOB_HISTORY_PAGE_SIZE - 1) {
                        listing.push_str(&format!("\n\nOlder commands: /jobs before {}", last.id));
                    }
                    return Ok(listing);
                }
                if let Some(id) = text.strip_prefix("/jobs stop ") {
                    let result = connection
                        .stop_background_job(owner.source_chat, id.trim())
                        .await?;
                    return Ok(format!(
                        "{} · {}\n{}",
                        result.job_id, result.status, result.output
                    ));
                }
                if let Some(provider) = text.strip_prefix("/accounts ") {
                    return connection
                        .list_provider_accounts(provider.trim().into())
                        .await
                        .map(|rows| {
                            rows.into_iter()
                                .map(|row| {
                                    format!(
                                        "{} · {} · {}",
                                        row.id,
                                        row.label,
                                        if row.claim_required {
                                            "Claim required"
                                        } else if row.enabled {
                                            "Enabled"
                                        } else {
                                            "Disabled"
                                        }
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        });
                }
                if let Some(args) = text.strip_prefix("/models ") {
                    let (provider, account) = args
                        .trim()
                        .split_once(' ')
                        .ok_or(ClientError::InvalidRequest)?;
                    return connection
                        .list_provider_models(provider.into(), account.trim().into())
                        .await
                        .map(|catalog| {
                            catalog
                                .models
                                .into_iter()
                                .map(|model| {
                                    format!(
                                        "{} · {}{}",
                                        model.id,
                                        model.label,
                                        model
                                            .selection_notice
                                            .map_or(String::new(), |notice| format!(" · {notice}"))
                                    )
                                })
                                .collect::<Vec<_>>()
                                .join("\n")
                        });
                }
                Err(ClientError::InvalidRequest)
            }
            .await
            .map_err(|error| {
                log::debug!("{error} (running a chat command)");
                if stopping && !error.definitely_rejected() {
                    JOB_STOP_UNCONFIRMED.into()
                } else {
                    notice.into()
                }
            });
            let payload = RuntimeEvent::CommandResult(owner.request_generation, result);
            let _ = sender.send(Completion::Runtime(RuntimeEnvelope { owner, payload }));
        });
        Ok(())
    }
    fn read_occurrence(
        &self,
        owner: RequestOwner,
        schedule: String,
        occurrence: String,
        before: Option<i64>,
    ) {
        let Some(runtime) = &self.state.runtime else {
            return;
        };
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let result = owner
                .session
                .connection()
                .schedule_activity(schedule.clone(), before)
                .await;
            let _ = sender.send(Completion::Occurrence(owner, schedule, occurrence, result));
        });
    }

    pub(super) fn occurrence_completion(
        &mut self,
        owner: RequestOwner,
        schedule: String,
        occurrence: String,
        result: Result<kanto_contracts::schedules::OccurrencePage, ClientError>,
    ) -> anyhow::Result<()> {
        if self.sessions.with_request(&owner, |_| ()).is_none() {
            return Ok(());
        }
        let result = match result {
            Ok(page) => {
                if let Some(row) = page
                    .occurrences
                    .into_iter()
                    .find(|row| row.id == occurrence)
                {
                    let mut detail = format!(
                        "Run detail · {}\nDelivery: {}",
                        row.label(),
                        row.delivery.label()
                    );
                    if row.manual {
                        detail.push_str("\nTest run");
                    }
                    if let Some(reason) = row.reason {
                        detail.push_str(&format!("\n{reason}"));
                    }
                    if let Some(work) = row.work {
                        detail.push_str(&format!("\nOpen run: /resume {}", work.chat_id));
                    }
                    Ok(detail)
                } else if let Some(before) = page.next_before {
                    self.read_occurrence(owner, schedule, occurrence, Some(before));
                    return Ok(());
                } else {
                    Ok("Run not found.".into())
                }
            }
            Err(_) => Err("Couldn't run the command.".into()),
        };
        let payload = RuntimeEvent::CommandResult(owner.request_generation, result);
        self.apply_runtime_envelope(RuntimeEnvelope { owner, payload })
    }

    pub(super) fn handle_command(&mut self, text: &str) -> anyhow::Result<bool> {
        if text.starts_with("/memory ")
            || text == "/jobs"
            || text.starts_with("/jobs stop ")
            || text.starts_with("/jobs before ")
            || text == "/schedules"
            || text.starts_with("/schedules ")
        {
            self.read_command(text.into())?;
            return Ok(true);
        }
        if is_forget_new_goal(text) {
            let chat = self.selected();
            let unknown = chat.transcript.unknown_goal.clone();
            if let Some(owner) = unknown.filter(|_| chat.chat_id() == 0) {
                self.sessions.finish_request(&owner)?;
                let chat = self.selected_mut();
                chat.transcript.goal_pending = false;
                chat.transcript.unknown_goal = None;
                chat.transcript.goal_context = None;
                if chat.editor.text().trim() == text {
                    let revision = chat.editor.revision();
                    consume_command(chat, revision);
                }
                self.status("Goal may have been saved. Check Chats before trying again.");
            } else {
                self.status("No unconfirmed new goal to forget.");
            }
            return Ok(true);
        }
        if let Some(command) = kanto_frontend_shared::commands::goal::parse(text) {
            let Some(runtime) = self.state.runtime.clone() else {
                self.status("Not connected; goal unchanged");
                return Ok(true);
            };
            let reconcile = matches!(
                command,
                kanto_frontend_shared::commands::goal::GoalCommand::Show
            ) && self.selected().chat_id() > 0
                && self.selected().transcript.unknown_goal.is_some();
            if (self.selected().transcript.goal_pending && !reconcile)
                || self.selected().pending().is_some()
            {
                if self.selected().chat_id() == 0
                    && self.selected().transcript.unknown_goal.is_some()
                {
                    self.status(runs::GOAL_CREATE_UNCONFIRMED);
                } else {
                    self.status("The earlier goal change is still in progress");
                }
                return Ok(true);
            }
            let plan_after = match &command {
                kanto_frontend_shared::commands::goal::GoalCommand::Set(value) => {
                    Some(value.clone())
                }
                _ => None,
            };
            let id = self.selected_id();
            // Only a write can leave an unknown effect behind; a read blocks nothing.
            let write = !matches!(
                command,
                kanto_frontend_shared::commands::goal::GoalCommand::Show
            );
            let chat = self.selected();
            if write && (chat.transcript.running || chat.run().is_some_and(|run| run.unresolved()))
            {
                return Ok(true);
            }
            let owner = if reconcile {
                self.selected().transcript.unknown_goal.clone().unwrap()
            } else {
                self.sessions.capture_request(
                    id,
                    if write {
                        RequestKind::Mutation
                    } else {
                        RequestKind::View
                    },
                )?
            };
            if write {
                let chat = self.selected_mut();
                chat.transcript.goal_pending = true;
                chat.transcript.goal_context =
                    Some((chat.context.clone(), chat.transcript.model_pin.clone()));
            }
            self.remember_command(&owner, text);
            let sender = self.sender.clone();
            runtime.spawn(async move {
                let result = owner
                    .session
                    .apply_goal(owner.source_chat, command, None)
                    .await
                    .into_current(&owner.session)
                    .map_err(|error| {
                        (
                            error.definitely_rejected()
                                || matches!(error, kanto_client::connection::ClientError::Conflict),
                            error.to_string(),
                        )
                    });
                let payload = RuntimeEvent::GoalResult {
                    generation: owner.request_generation,
                    source_chat: owner.source_chat,
                    write,
                    result,
                    plan_after,
                };
                let _ = sender.send(Completion::Runtime(RuntimeEnvelope { owner, payload }));
            });
            return Ok(true);
        }
        let tab = self.selected_id();
        let source = (self.selected().editor.text().trim() == text)
            .then_some(self.selected().editor.revision());
        let mut ran = true;
        let settings_blocked = self.selected().transcript.settings.blockers();
        match text {
            "/new" => self.dispatch_intent(UiIntent::NewDraft)?,
            "/commands" => self.open_picker(PickerKind::Commands.into(), false)?,
            "/sidebar" => self.toggle_sidebar()?,
            "/bots" => self.open_sidebar(Some(PickerScope::Bots))?,
            "/chats" => self.open_picker(PickerKind::Chats.into(), true)?,
            "/projects" => self.open_picker(PickerKind::Projects.into(), true)?,
            "/project" => self.open_picker(PickerKind::Projects.into(), false)?,
            "/agents" => self.open_picker(PickerKind::Agents.into(), false)?,
            "/models" => self.open_picker(PickerKind::Models.into(), false)?,
            "/effort" => self.open_picker(PickerKind::Effort.into(), false)?,
            "/mcp" => self.open_settings_hub(Section::Mcp)?,
            "/skills" => self.open_settings_hub(Section::Skills)?,
            "/memory" => self.open_settings_hub(Section::Memory)?,
            "/reconcile" => self.reconnect_run()?,
            "/settings" => self.open_settings_hub(Section::General)?,
            "/context-settings" => self.open_settings_hub(Section::Context)?,
            "/account" => self.open_settings_hub(Section::Accounts)?,
            "/access" => self.open_picker(PickerKind::Access.into(), false)?,
            "/attachments" => self.open_picker(PickerKind::Attachments.into(), false)?,
            "/remote" => self.open_picker(PickerKind::Machines.into(), false)?,
            "/editor" => self.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Editor))?,
            "/editor-settings" => self.open_settings_hub(Section::Editor)?,
            "/editor-vim on" => {
                self.load_editor_preferences(Some(editor_preferences::Toggle::Vim(true)))?
            }
            "/editor-vim off" => {
                self.load_editor_preferences(Some(editor_preferences::Toggle::Vim(false)))?
            }
            "/code-tools on" => {
                self.load_editor_preferences(Some(editor_preferences::Toggle::CodeTools(true)))?
            }
            "/code-tools off" => {
                self.load_editor_preferences(Some(editor_preferences::Toggle::CodeTools(false)))?
            }
            "/format-edits on" => self.load_editor_preferences(Some(
                editor_preferences::Toggle::FormatAfterEdits(true),
            ))?,
            "/format-edits off" => self.load_editor_preferences(Some(
                editor_preferences::Toggle::FormatAfterEdits(false),
            ))?,
            "/editor-external" => self.request_external_editor()?,
            "/terminal" => {
                self.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Terminal))?
            }
            "/subagents" => {
                self.dispatch_intent(UiIntent::OpenWorkbench(WorkbenchSection::Subagents))?
            }
            "/stop" => {
                self.request_cancel()?;
                return Ok(true);
            }
            "/help" | "/shortcuts" => self.handle_shortcut(ShortcutAction::ShowShortcuts)?,
            value if value.starts_with("/resume ") => match value[8..].trim().parse::<i64>() {
                Ok(id) if id > 0 => self.open_chat(id)?,
                _ => {
                    self.status("Use /resume CHAT_ID");
                    ran = false;
                }
            },
            value if value.starts_with("/access ") => match crate::access::parse(value[8..].trim())
            {
                Ok(scope) => self.selected_mut().context.selected_access = Some(scope),
                Err(error) => {
                    self.status(error);
                    ran = false;
                }
            },
            value if value.starts_with("/agent ") => {
                self.selected_mut().context.agent = Some(value[7..].trim().to_owned())
            }
            value if value.starts_with("/account ") => {
                let chat = self.selected_mut();
                chat.context.account = Some(value[9..].trim().to_owned());
                chat.transcript.model_pin = None;
            }
            value if value.starts_with("/model ") => match value[7..].trim().split_once('/') {
                Some((provider, model)) if !provider.is_empty() && !model.is_empty() => {
                    let chat = self.selected_mut();
                    chat.select_model(provider.into(), model.into(), None);
                }
                _ => {
                    self.status("Use /model PROVIDER/MODEL");
                    ran = false;
                }
            },
            value if value.starts_with("/thinking ") => {
                match ThinkingVariant::from_wire(value[10..].trim()).or_else(|| {
                    (value[10..].trim() == "default").then_some(ThinkingVariant::Default)
                }) {
                    Some(effort) => self.selected_mut().context.thinking = Some(effort),
                    None => {
                        self.status("Unknown thinking variant");
                        ran = false;
                    }
                }
            }
            value if value.starts_with("/attach ") => {
                let id = value[8..].trim();
                if !id.is_empty()
                    && id.len() <= 80
                    && !self
                        .selected()
                        .context
                        .attachments
                        .iter()
                        .any(|pin| pin == id)
                {
                    self.selected_mut().context.attachments.push(id.into());
                } else {
                    ran = false;
                }
            }
            value if value.starts_with("/detach ") => self
                .selected_mut()
                .context
                .attachments
                .retain(|pin| pin != value[8..].trim()),
            value if value.starts_with("/accounts ") || value.starts_with("/models ") => {
                self.read_command(value.into())?;
                return Ok(true);
            }
            "/clear" => {
                self.selected_mut().transcript.history_visible = false;
                self.status("History hidden; /show brings it back. Nothing was deleted");
            }
            "/show" => self.selected_mut().transcript.history_visible = true,
            "/reload-content" => {
                self.selected_mut().transcript.content_errors.clear();
                self.prefetch_content(self.selected_id())?;
            }
            "/search" => self.selected_mut().transcript.search = None,
            value if value.starts_with("/search ") => {
                self.selected_mut().transcript.search = Some(value[8..].trim().to_lowercase())
            }
            "/runtime" | "/status" => self.status(self.machine_label.clone()),
            value if value.starts_with('/') => {
                self.status(format!("Unknown command: {value}"));
                ran = false;
            }
            _ => return Ok(false),
        }
        let settings_command = matches!(
            text,
            "/settings"
                | "/mcp"
                | "/skills"
                | "/memory"
                | "/context-settings"
                | "/account"
                | "/editor-settings"
        );
        if settings_command
            && (settings_blocked.dirty
                || settings_blocked.pending_effect
                || !self
                    .sessions
                    .get(tab)
                    .unwrap()
                    .transcript
                    .settings
                    .visible())
        {
            ran = false;
        }
        let workbench_section = match text {
            "/editor" => Some(WorkbenchSection::Editor),
            "/terminal" => Some(WorkbenchSection::Terminal),
            "/subagents" => Some(WorkbenchSection::Subagents),
            _ => None,
        };
        if let Some(section) = workbench_section {
            let workbench = &self.sessions.get(tab).unwrap().workbench;
            ran = workbench.pane.as_ref().is_some_and(|pane| {
                let projection = pane.projection();
                projection.open && projection.section == section
            }) || (section == WorkbenchSection::Subagents
                && workbench.projectless_subagents_open);
        }
        // Preference writes are consumed only when their save is acknowledged.
        if text.starts_with("/editor-vim ")
            || text.starts_with("/code-tools ")
            || text.starts_with("/format-edits ")
        {
            ran = false;
        }
        if ran {
            if let Some(revision) = source {
                consume_command(self.sessions.get_mut(tab).unwrap(), revision);
            }
        }
        Ok(true)
    }
}
