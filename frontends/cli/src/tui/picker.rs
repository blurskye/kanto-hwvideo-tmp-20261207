//! Picker context, asynchronous catalog requests and deliberate selections.
use super::*;
use kanto_contracts::projects::ProjectTarget;

const PROJECT_CHANGE_FAILED: &str = "Couldn't switch the project.";
const PROJECT_CHANGE_UNCONFIRMED: &str = "Couldn't confirm the project change.";

pub(super) enum ProjectReply {
    Opened(ProjectSelection),
    Refused,
    // No trustworthy readback, or the current binding (which can be empty).
    Unconfirmed(Option<Option<ProjectSelection>>),
}

#[derive(Clone, Copy)]
pub(super) enum ProjectSurface {
    Picker,
    Folder,
}

pub(super) struct FolderForm {
    origin: RequestOwner,
    path: editor::Editor,
    pending: Option<RequestOwner>,
    error: &'static str,
    button: usize,
}

impl Chat {
    pub(super) fn select_model(&mut self, provider: String, model: String, pin: Option<ModelPin>) {
        if self.context.provider.as_ref() != Some(&provider) {
            self.context.account = None;
        }
        self.context.provider = Some(provider);
        self.context.model = Some(model);
        self.context.thinking = Some(ThinkingVariant::Default);
        if let Some(pin) = &pin {
            self.context.account = Some(pin.account_id.clone());
        }
        self.transcript.model_pin = pin;
        if self.transcript.status == settings::NO_MODEL_STATUS {
            self.transcript.status.clear();
        }
    }
}

impl TuiApp {
    pub(super) fn spawn_picker(&self, request: Option<PickerRequest>) {
        if let Some(request) = request {
            let sender = self.sender.clone();
            if let Some(runtime) = self.state.runtime.clone() {
                runtime.spawn(async move {
                    let _ = sender.send(Completion::Picker(request.load().await));
                });
            } else {
                let _ = sender.send(Completion::Picker(PickerReply {
                    ticket: request.ticket,
                    result: Err(ClientError::Offline),
                }));
            }
        }
    }
    pub(super) fn close_picker(&mut self) {
        let chat = self.selected_mut();
        chat.transcript.palette.close();
        let owner = chat.transcript.picker_owner.take();
        if let Some(owner) = owner {
            let _ = self.sessions.finish_request(&owner);
        }
    }
    pub(super) fn picker_context(&self, navigation: bool) -> PickerContext {
        use kanto_contracts::providers::pools::ModelSelection;

        let chat = self.selected();
        let saved = chat.saved_runtime.as_ref();
        let defaults = self.default_runtime();
        let agent = chat
            .context
            .agent
            .as_deref()
            .or_else(|| saved.map(|runtime| runtime.agent_id.as_str()))
            .or_else(|| defaults.map(|runtime| runtime.agent_id.as_str()))
            .filter(|id| !id.is_empty())
            .or_else(|| {
                kanto_contracts::configuration::default_main_agent_id(
                    self.agents
                        .iter()
                        .map(|agent| (agent.id.as_str(), agent.is_main_agent)),
                )
            });
        let profile = self
            .agents
            .iter()
            .find(|profile| Some(profile.id.as_str()) == agent);
        // Match next-send inheritance: an explicit profile does not inherit a
        // saved chat/global model. Never guess an account from a model label.
        let inherited = match (chat.context.agent.is_some(), saved, defaults) {
            (true, _, _) | (false, None, None) => {
                profile.and_then(|profile| profile.model_selection.as_ref())
            }
            (false, Some(runtime), _) => runtime.model_selection.as_ref(),
            (false, None, Some(runtime)) => runtime.model_selection.as_ref(),
        };
        let direct = match (
            chat.context.provider.as_ref(),
            chat.context.account.as_ref(),
            chat.context.model.as_ref(),
        ) {
            (Some(provider), Some(account), Some(model)) => Some((provider, account, model)),
            (None, None, None) => match inherited {
                Some(ModelSelection::Direct {
                    provider_id,
                    account_id,
                    model_id,
                    ..
                }) => Some((provider_id, account_id, model_id)),
                _ => None,
            },
            _ => None,
        };
        let effort = chat
            .context
            .thinking
            .or_else(|| {
                if chat.context.agent.is_some() {
                    profile.and_then(|profile| {
                        ThinkingVariant::from_wire(&profile.default_thinking_variant)
                    })
                } else {
                    saved
                        .map(|runtime| runtime.thinking_variant)
                        .or_else(|| defaults.map(|runtime| runtime.thinking_variant))
                }
            })
            .filter(|effort| *effort != ThinkingVariant::Default);
        PickerContext {
            project: chat.effective_project(),
            chat_group: chat.transcript.chat_group.clone(),
            provider_ids: kanto_contracts::providers::inventory::all_providers()
                .iter()
                .map(|provider| provider.id.to_owned())
                .collect(),
            model: chat.transcript.model_pin.clone(),
            selected_model: direct.map(|(provider, account, model)| {
                device_preferences::ModelFavorite {
                    machine: chat.session().context().runtime_id.clone(),
                    provider: provider.clone(),
                    account: account.clone(),
                    model: model.clone(),
                }
            }),
            agent: agent.map(str::to_owned),
            effort,
            navigation,
            run_active: chat.can_stop_run(),
            available_commands: palette::mounted_shortcuts(),
            machine: self.paired_machine.clone(),
            unreachable: self.unreachable.clone(),
            open_elsewhere: self.machines_with_open_tabs(),
        }
    }
    pub(super) fn open_picker(
        &mut self,
        scope: PickerScope,
        navigation: bool,
    ) -> anyhow::Result<()> {
        if navigation {
            return self.open_sidebar(Some(scope));
        }
        self.close_picker();
        let id = self.selected_id();
        let owner = self.sessions.capture_request(id, RequestKind::View)?;
        let context = self.picker_context(navigation);
        let chat = self.selected_mut();
        if chat.transcript.focus != FocusTarget::Overlay {
            chat.transcript.restore_focus = chat.transcript.focus;
        }
        chat.transcript.focus = FocusTarget::Overlay;
        let request = chat.transcript.palette.open(scope, owner.clone(), context);
        chat.transcript.picker_owner = Some(owner);
        self.spawn_picker(request);
        Ok(())
    }
    pub(super) fn apply_pick(&mut self, pick: CapturedPick) -> anyhow::Result<()> {
        let owner = pick.ticket.owner;
        let chat = self.selected_mut();
        chat.transcript.focus = chat.transcript.restore_focus;
        match pick.action {
            PaletteAction::Intent(intent) => self.dispatch_intent(intent)?,
            PaletteAction::Shortcut(action) => self.handle_shortcut(action)?,
            PaletteAction::SelectAccess(access) => chat.context.selected_access = access.requested,
            PaletteAction::SelectAgent(id) => chat.context.agent = Some(id),
            PaletteAction::SelectModel(pin) => {
                chat.select_model(pin.provider_id.clone(), pin.model_id.clone(), Some(pin));
            }
            PaletteAction::SelectEffort { model, effort } => {
                if chat.transcript.model_pin.as_ref() != Some(&model) {
                    return Err(ClientError::StaleContext.into());
                }
                chat.context.thinking = Some(effort);
            }
            PaletteAction::Attach(attachment) => {
                if !chat.context.attachments.contains(&attachment.file.id) {
                    chat.context.attachments.push(attachment.file.id);
                }
            }
            PaletteAction::CompleteSlash {
                name,
                source_revision,
            } => {
                prompt::complete_slash(&mut chat.editor, name, source_revision);
            }
            PaletteAction::BrowseChats(group) => {
                self.sidebar.group = group;
                self.open_sidebar(Some(PickerKind::Chats.into()))?;
            }
            PaletteAction::OpenBot(id) => {
                self.open_sidebar(Some(PickerScope::Bots))?;
                self.open_bot_chat(id)?;
            }
            PaletteAction::SelectMachine(target) => self.switch_machine(target),
            PaletteAction::OpenFolder => {
                chat.transcript.folder = Some(FolderForm {
                    origin: owner,
                    path: Default::default(),
                    pending: None,
                    error: "",
                    button: 0,
                });
                chat.transcript.focus = FocusTarget::Overlay;
            }
            PaletteAction::SelectProject(target) => {
                chat.transcript.focus = FocusTarget::Overlay;
                // Closing the picker doesn't end a project change or its readback.
                if chat.blockers(ResourceBlockers::default()).pending_effect {
                    return Ok(());
                }
                // Context changes never silently rebase dirty/live file/terminal owners.
                if chat.workbench.pane.is_some()
                    || chat.workbench.blockers().dirty
                    || chat.workbench.blockers().pending_effect
                    || chat.pending().is_some()
                    || chat
                        .run()
                        .is_some_and(|run| run.ending.is_none_or(|ending| !ending.is_durable()))
                {
                    self.status("Close the workspace to change projects");
                    return Ok(());
                }
                let request = self
                    .sessions
                    .capture_request(owner.tab, RequestKind::Mutation)?;
                self.selected_mut()
                    .transcript
                    .palette
                    .begin_project_change(request.request_generation);
                self.spawn_project_change(request, target, ProjectSurface::Picker);
            }
        }
        Ok(())
    }
}

impl TuiApp {
    pub(super) fn folder_event(&mut self, event: &Event) -> anyhow::Result<bool> {
        let chat = self.selected_mut();
        let Some(form) = &mut chat.transcript.folder else {
            return Ok(false);
        };
        if form.pending.is_some() {
            return Ok(true);
        }
        let revision = form.path.revision();
        let mut submit = false;
        let mut cancel = false;
        match event {
            Event::Key(key) if key.kind != crossterm::event::KeyEventKind::Release => {
                match key.code {
                    KeyCode::Esc => cancel = true,
                    KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                        cancel = true
                    }
                    KeyCode::Tab => form.button = (form.button + 1) % 3,
                    KeyCode::BackTab => form.button = (form.button + 2) % 3,
                    KeyCode::Enter if form.button == 1 => cancel = true,
                    KeyCode::Enter => submit = true,
                    KeyCode::Backspace if form.button == 0 => form.path.backspace(),
                    KeyCode::Delete if form.button == 0 => form.path.delete(),
                    KeyCode::Left if form.button == 0 => form.path.left(),
                    KeyCode::Right if form.button == 0 => form.path.right(),
                    KeyCode::Home if form.button == 0 => form.path.home(),
                    KeyCode::End if form.button == 0 => form.path.end(),
                    KeyCode::Char(c)
                        if form.button == 0
                            && !key.modifiers.intersects(
                                KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER,
                            ) =>
                    {
                        form.path.insert(&c.to_string())
                    }
                    _ => {}
                }
            }
            Event::Paste(text) if form.button == 0 => form.path.insert(text),
            _ => {}
        }
        if form.path.revision() != revision {
            form.error = "";
        }
        if cancel {
            chat.transcript.folder = None;
            chat.transcript.focus = chat.transcript.restore_focus;
            return Ok(true);
        }
        if !submit {
            return Ok(true);
        }
        let form = self.selected().transcript.folder.as_ref().unwrap();
        let origin = form.origin.clone();
        let path = form.path.text().trim().to_owned();
        if path.is_empty() {
            return Ok(true);
        }
        if !(path.starts_with('/') || path.starts_with("~/")) || path.chars().any(char::is_control)
        {
            self.selected_mut()
                .transcript
                .folder
                .as_mut()
                .unwrap()
                .error = "Enter a full folder path, or one starting with ~/.";
            return Ok(true);
        }
        let chat = self.selected();
        if origin.source_chat != chat.chat_id()
            || !origin.is_current(
                chat.id(),
                chat.session(),
                chat.selection_generation(),
                origin.request_generation,
            )
            || chat.blockers(ResourceBlockers::default()).pending_effect
            || chat.workbench.pane.is_some()
            || chat.workbench.blockers().dirty
            || chat.workbench.blockers().pending_effect
            || chat.pending().is_some()
            || chat
                .run()
                .is_some_and(|run| run.ending.is_none_or(|ending| !ending.is_durable()))
        {
            return Ok(true);
        }
        let request = self
            .sessions
            .capture_request(origin.tab, RequestKind::Mutation)?;
        let form = self.selected_mut().transcript.folder.as_mut().unwrap();
        form.pending = Some(request.clone());
        form.error = "";
        self.spawn_project_change(
            request,
            ProjectTarget::Directory(path),
            ProjectSurface::Folder,
        );
        Ok(true)
    }

    fn spawn_project_change(
        &mut self,
        owner: RequestOwner,
        target: ProjectTarget,
        surface: ProjectSurface,
    ) {
        let Some(runtime) = self.state.runtime.clone() else {
            self.project_completion(owner, ProjectReply::Refused, surface);
            return;
        };
        let sender = self.sender.clone();
        runtime.spawn(async move {
            let result = owner
                .session
                .connection()
                .open_project(
                    target.clone(),
                    (owner.source_chat > 0).then_some(owner.source_chat),
                )
                .await;
            let reply = match result {
                Ok(project) => ProjectReply::Opened(project),
                Err(error) if error.definitely_rejected() => ProjectReply::Refused,
                Err(_) => {
                    let binding = tokio::time::timeout(
                        std::time::Duration::from_secs(8),
                        read_project_binding(&owner),
                    )
                    .await
                    .ok()
                    .and_then(Result::ok)
                    // The runtime setting isn't this draft's binding. Don't
                    // adopt another tab's choice after an ambiguous write.
                    .filter(|binding| {
                        owner.source_chat > 0
                            || binding
                                .as_ref()
                                .is_some_and(|binding| matches_draft_target(&target, binding))
                    });
                    ProjectReply::Unconfirmed(binding)
                }
            };
            let _ = sender.send(match surface {
                ProjectSurface::Picker => Completion::Project(owner, reply),
                ProjectSurface::Folder => Completion::Folder(owner, reply),
            });
        });
    }

    pub(super) fn project_completion(
        &mut self,
        owner: RequestOwner,
        reply: ProjectReply,
        surface: ProjectSurface,
    ) {
        let mut picker_owner = None;
        let toast = self.sessions.with_request(&owner, |chat| {
            if chat.chat_id() != owner.source_chat {
                return None;
            }
            if matches!(surface, ProjectSurface::Folder)
                && chat
                    .transcript
                    .folder
                    .as_ref()
                    .and_then(|form| form.pending.as_ref())
                    .is_none_or(|pending| pending.request_generation != owner.request_generation)
            {
                return None;
            }
            let (binding, error) = match reply {
                ProjectReply::Opened(project) => (Some(Some(project)), None),
                ProjectReply::Refused => (None, Some(PROJECT_CHANGE_FAILED)),
                ProjectReply::Unconfirmed(binding) => (binding, Some(PROJECT_CHANGE_UNCONFIRMED)),
            };
            if let Some(binding) = binding {
                chat.context.project = binding
                    .as_ref()
                    .and_then(|project| project.directory.as_ref())
                    .map_or(ContextPin::Auto, |directory| {
                        ContextPin::Pinned(directory.id.clone())
                    });
                chat.chat_project = binding;
            }
            match surface {
                ProjectSurface::Picker => {
                    if chat
                        .transcript
                        .palette
                        .finish_project_change(owner.request_generation, error)
                    {
                        if error.is_none() {
                            chat.transcript.focus = chat.transcript.restore_focus;
                            picker_owner = chat.transcript.picker_owner.take();
                        }
                        return None;
                    }
                }
                ProjectSurface::Folder => {
                    if let Some(error) = error {
                        let form = chat
                            .transcript
                            .folder
                            .as_mut()
                            .expect("matched folder form");
                        form.pending = None;
                        form.error = error;
                    } else {
                        chat.transcript.folder = None;
                        chat.transcript.focus = chat.transcript.restore_focus;
                    }
                    return None;
                }
            }
            error
        });
        // A bounded readback can report what is saved now, not whether the
        // original request committed. Don't replay it or keep the UI locked.
        let _ = self.sessions.finish_request(&owner);
        if let Some(picker_owner) = picker_owner {
            let _ = self.sessions.finish_request(&picker_owner);
        }
        if let Some(message) = toast.flatten() {
            terminal::action_toast(
                self,
                owner.tab,
                message,
                theme::RED,
                std::time::Instant::now(),
            );
        }
    }
}

fn matches_draft_target(target: &ProjectTarget, binding: &ProjectSelection) -> bool {
    match target {
        ProjectTarget::Default => binding.directory.is_none() && binding.record.is_none(),
        ProjectTarget::Registered(id) => binding
            .directory
            .as_ref()
            .is_some_and(|directory| &directory.id == id),
        ProjectTarget::Saved(id) => binding
            .record
            .as_ref()
            .is_some_and(|record| record.id == *id),
        // The path belongs to the captured machine. Don't guess how it resolved
        // a tilde or symlink when the original acknowledgement was lost.
        ProjectTarget::Directory(path) => binding
            .directory
            .as_ref()
            .is_some_and(|directory| &directory.path == path),
        ProjectTarget::Create { .. } => false,
    }
}

async fn read_project_binding(
    owner: &RequestOwner,
) -> Result<Option<ProjectSelection>, ClientError> {
    let connection = owner.session.connection();
    if owner.source_chat > 0 {
        return connection
            .transcript_page(TranscriptRequest {
                chat_id: owner.source_chat,
                before: None,
                through: 0,
                limit: 1,
            })
            .await
            .map(|page| page.project);
    }

    // A draft has no saved chat binding. Its write changes the runtime's
    // selected project, so read that setting on the captured session instead.
    let Some(id) = connection.selected_project().await? else {
        return Ok(Some(ProjectSelection {
            record: None,
            directory: None,
        }));
    };
    let directory = connection
        .projects()
        .await?
        .into_iter()
        .find(|directory| directory.id == id)
        .ok_or(ClientError::InvalidResponse)?;
    let record = match directory.record_id {
        Some(id) => Some(
            connection
                .list_projects()
                .await?
                .into_iter()
                .find(|record| record.id == id)
                .ok_or(ClientError::InvalidResponse)?,
        ),
        None => None,
    };
    Ok(Some(ProjectSelection {
        record,
        directory: Some(directory),
    }))
}

pub(super) fn draw_folder(
    frame: &mut Frame<'_>,
    mut area: Rect,
    form: &FolderForm,
    no_color: bool,
) {
    use ratatui::{
        text::Line,
        widgets::{Block, Borders, Clear, Paragraph},
    };
    let base = theme::style(no_color, theme::TEXT, theme::PANEL);
    area.y += area.height.saturating_sub(13) / 2;
    area.height = area.height.min(13);
    frame.render_widget(Clear, area);
    let block = Block::default()
        .title(" Open directory ")
        .borders(Borders::ALL)
        .style(base)
        .border_style(theme::style(no_color, theme::LINE, theme::PANEL));
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.width < 4 || inner.height < 8 {
        return;
    }
    let x = inner.x + 1;
    let width = inner.width.saturating_sub(2);
    frame.render_widget(
        Paragraph::new("On the selected machine").style(theme::style(
            no_color,
            theme::MUTED,
            theme::PANEL,
        )),
        Rect::new(x, inner.y, width, 1),
    );
    frame.render_widget(
        Paragraph::new("Folder").style(base),
        Rect::new(x, inner.y + 2, width, 1),
    );
    let input = Rect::new(x, inner.y + 3, width, 3);
    let block = Block::default()
        .borders(Borders::ALL)
        .style(theme::style(no_color, theme::TEXT, theme::RAISED))
        .border_style(theme::style(no_color, theme::LINE, theme::RAISED));
    let text = block.inner(input);
    frame.render_widget(block, input);
    let viewport = form.path.viewport(text.width, 1);
    frame.render_widget(
        Paragraph::new(if form.path.is_empty() {
            "~/projects/kanto"
        } else {
            viewport.lines.first().map_or("", String::as_str)
        })
        .style(base),
        text,
    );
    if form.button == 0 && form.pending.is_none() {
        frame.set_cursor_position((text.x + viewport.cursor_column as u16, text.y));
    }
    frame.render_widget(
        Paragraph::new(form.error).style(theme::style(no_color, theme::RED, theme::PANEL)),
        Rect::new(x, inner.y + 6, width, 1),
    );
    let y = inner.bottom() - 1;
    let open = Rect::new(inner.right().saturating_sub(8), y, 7, 1);
    let cancel = Rect::new(open.x.saturating_sub(10), y, 9, 1);
    for (rect, label, selected) in [
        (cancel, "Cancel", form.button == 1),
        (open, "Open", form.button == 2),
    ] {
        frame.render_widget(
            Paragraph::new(Line::from(label)).style(if selected {
                theme::selected(no_color)
            } else {
                base
            }),
            rect,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::connection::ResourceContext;
    use kanto_contracts::{
        conversations::sessions::DefaultRuntimeSelection,
        providers::{catalog::ModelProtocol, pools::ModelSelection},
    };

    #[test]
    fn picker_projects_inherited_and_explicit_choices_on_their_own_machine() {
        let mut app = TuiApp::new(TuiState {
            connection: Session::new(
                HttpConnection::new("http://127.0.0.1:1", "fixture")
                    .unwrap()
                    .into(),
                ResourceContext {
                    runtime_id: "fixture".into(),
                    principal_id: "user".into(),
                    project_directory_id: None,
                },
            ),
            runtime: None,
            no_color: false,
            access: None,
            codemode: kanto_contracts::configuration::Codemode::Only,
        });
        let default = DefaultRuntimeSelection {
            agent_id: "saved-agent".into(),
            provider_id: "provider".into(),
            model_id: "real".into(),
            thinking_variant: ThinkingVariant::Low,
            model_selection: Some(ModelSelection::Direct {
                provider_id: "provider".into(),
                account_id: "account".into(),
                model_id: "real".into(),
                protocol: ModelProtocol::OpenAiResponses,
            }),
        };
        app.editor_preferences.observe(
            &app.state.connection,
            kanto_contracts::configuration::Configuration {
                revision: 1,
                default_runtime: Some(default),
                ..Default::default()
            },
        );
        let context = app.picker_context(false);
        assert_eq!(context.agent.as_deref(), Some("saved-agent"));
        assert_eq!(context.effort, Some(ThinkingVariant::Low));
        assert_eq!(context.selected_model.unwrap().machine, "fixture");
        app.selected_mut().context.agent = Some("explicit-agent".into());
        let context = app.picker_context(false);
        assert_eq!(context.agent.as_deref(), Some("explicit-agent"));
        assert!(context.selected_model.is_none() && context.effort.is_none());
    }
}
