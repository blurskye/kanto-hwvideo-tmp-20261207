//! TUI shell projection, workspace composition and render feedback.
use super::*;

impl TuiApp {
    pub(crate) fn feedback(&mut self, feedback: RenderFeedback) {
        self.agent_numbers = feedback.agent_numbers;
        let chat = self.selected_mut();
        chat.transcript
            .transcript
            .question_painted(feedback.question_view);
        chat.transcript.editor_width = feedback.editor_width.max(1);
        if let Some((_, reading)) = &mut chat.transcript.read_surface {
            *reading = feedback.reading;
            chat.transcript.painted = Default::default();
            chat.transcript.painted_copy.clear();
        } else if let Some((_, _, _, reading)) = &mut chat.transcript.inspector {
            *reading = feedback.reading;
            chat.transcript.painted = Default::default();
            chat.transcript.painted_copy.clear();
        } else {
            chat.reading = feedback.reading;
            chat.transcript.transcript.set_reading(feedback.reading);
            chat.transcript
                .transcript
                .bot_ask_answer_painted(&feedback.blocks);
            chat.transcript.painted = (feedback.geometry.transcript, feedback.blocks);
            chat.transcript.painted_copy = feedback.copy_hits;
        }
        chat.transcript.scroll_rows = 0;
        chat.transcript
            .palette
            .set_visible_rows(feedback.overlay_rows);
    }
}

pub(super) const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
/// A name that is present: an empty one counts as none.
fn nonempty(name: Option<&str>) -> Option<&str> {
    name.filter(|name| !name.is_empty())
}
/// The name for an agent id: the listed name, or the id itself until the list has it.
fn agent_label<'a>(
    agents: &'a [kanto_contracts::configuration::StoredAgent],
    id: &'a str,
) -> &'a str {
    agents
        .iter()
        .find(|agent| agent.id == id)
        .map(|agent| agent.name.as_str())
        .filter(|name| !name.is_empty())
        .unwrap_or(id)
}
fn elapsed_label(seconds: u64) -> String {
    if seconds < 60 {
        format!("{seconds}s")
    } else {
        format!("{}m {:02}s", seconds / 60, seconds % 60)
    }
}

pub(super) fn render(frame: &mut Frame<'_>, app: &TuiApp) -> RenderFeedback {
    render_at(frame, app, std::time::Instant::now())
}

pub(in crate::tui) fn render_at(
    frame: &mut Frame<'_>,
    app: &TuiApp,
    now: std::time::Instant,
) -> RenderFeedback {
    let chat = app.selected();
    let reduced_motion = app.terminal_motion.reduced();
    let tabs = app
        .sessions
        .tabs(&app.state.connection, settings::resources);
    let view = &chat.transcript;
    let saved = chat.saved_runtime.as_ref();
    let default = app.default_runtime();
    let effort = chat
        .context
        .thinking
        .or_else(|| saved.map(|runtime| runtime.thinking_variant))
        .or_else(|| default.map(|runtime| runtime.thinking_variant))
        .filter(|value| *value != ThinkingVariant::Default)
        .map(|value| value.label());
    // The agent a send would use: an explicit pick, else the chat's saved agent, else the
    // default runtime's, else the main agent from the agent list. Empty names count as none.
    let agent = match nonempty(chat.context.agent.as_deref())
        .or_else(|| nonempty(saved.map(|runtime| runtime.agent_id.as_str())))
        .or_else(|| nonempty(default.map(|runtime| runtime.agent_id.as_str())))
    {
        Some(id) => Some(agent_label(&app.agents, id)),
        None => app
            .agents
            .iter()
            .find(|agent| agent.is_main_agent && !agent.name.is_empty())
            .map(|agent| agent.name.as_str()),
    };
    use kanto_contracts::providers::pools::ModelSelection;
    let model = nonempty(chat.context.model.as_deref())
        .map(|id| {
            (
                chat.context.provider.as_deref(),
                chat.context.account.as_deref(),
                id,
            )
        })
        .or_else(|| {
            let (provider, id, selection) = saved
                .filter(|runtime| !runtime.model_id.is_empty())
                .map(|runtime| {
                    (
                        &runtime.provider_id,
                        &runtime.model_id,
                        &runtime.model_selection,
                    )
                })
                .or_else(|| {
                    default
                        .filter(|runtime| !runtime.model_id.is_empty())
                        .map(|runtime| {
                            (
                                &runtime.provider_id,
                                &runtime.model_id,
                                &runtime.model_selection,
                            )
                        })
                })?;
            let account = match selection {
                Some(ModelSelection::Direct {
                    account_id,
                    model_id,
                    provider_id,
                    ..
                }) if model_id == id && provider_id == provider => Some(account_id.as_str()),
                _ => None,
            };
            Some((nonempty(Some(provider)), account, id.as_str()))
        })
        .map_or("Select model", |(provider, account, id)| {
            view.palette
                .model_label(chat.session(), provider, account, id)
        });
    // The access a send would use: an explicit pick, else the chat's saved access, else the default.
    let access = match chat.next_run_access() {
        kanto_contracts::runs::access::AccessScope::ReadOnly => "Read only",
        kanto_contracts::runs::access::AccessScope::WorkspaceWrite => "Workspace write",
        kanto_contracts::runs::access::AccessScope::AutoReview => "Auto-review",
        kanto_contracts::runs::access::AccessScope::FullAccess => "Full access",
    };
    let observed_project = chat
        .chat_project
        .as_ref()
        .and_then(|project| project.directory.as_ref());
    let selected_project = observed_project.filter(|directory| match &chat.context.project {
        ContextPin::Auto => true,
        ContextPin::Pinned(id) => &directory.id == id,
    });
    let (machine, _) = app.machine_footer();
    let machine = if machine.is_empty() {
        &app.machine_label
    } else {
        &machine
    };
    let project_name = |directory: &kanto_contracts::projects::ProjectDirectory| {
        chat.chat_project
            .as_ref()
            .and_then(|selection| selection.record.as_ref())
            .map(|record| record.title.as_str())
            .filter(|title| !title.is_empty())
            .or_else(|| (!directory.label.is_empty()).then_some(directory.label.as_str()))
            .or_else(|| (!directory.path.is_empty()).then_some(directory.path.as_str()))
            .unwrap_or("Workspace")
            .to_owned()
    };
    let project_label = selected_project.map(project_name).unwrap_or_default();
    let usage = view
        .transcript
        .run_projection()
        .and_then(|run| run.context_usage.as_ref())
        .and_then(|usage| {
            usage
                .context_window
                .filter(|size| *size > 0)
                .map(|size| (usage.input_tokens, size))
        });
    let status_mode = if view.settings.visible() {
        "SETTINGS"
    } else if view.focus == FocusTarget::Workbench {
        match chat
            .workbench
            .pane
            .as_ref()
            .map(|pane| pane.projection().section)
        {
            Some(WorkbenchSection::Editor) => "EDIT",
            Some(WorkbenchSection::Terminal) => "TERM",
            _ => "CHAT",
        }
    } else {
        "CHAT"
    };
    let running_count = tabs
        .iter()
        .filter(|tab| matches!(tab.indicator, "live" | "starting"))
        .count();
    let rows = view.palette.rows();
    let overlay = view.palette.projection(&rows);
    let copy = app
        .copy_menu
        .as_ref()
        .filter(|menu| menu.belongs_to(chat.id()));
    let copy_rows = copy.map(|menu| menu.rows()).unwrap_or_default();
    let copy_overlay = copy.map(|menu| OverlayProjection {
        title: &menu.title,
        query: "",
        searchable: false,
        rows: &copy_rows,
        selected: menu.selected,
        placeholder: "",
        count: None,
        empty: None,
        action_error: menu.action_error,
        hints: &[("↑↓ move", 1), ("Enter copy", 0), ("Esc close", 0)],
        footer: None,
    });
    let overlay = copy_overlay.or(overlay);
    let spinner = if reduced_motion {
        "•"
    } else {
        let elapsed = view
            .running_since
            .map(|since| now.saturating_duration_since(since))
            .unwrap_or_default();
        SPINNER[(elapsed.as_millis() / 80) as usize % SPINNER.len()]
    };
    let transcript_rows;
    let mut filtered = Vec::new();
    let source = if let Some((lines, _)) = &view.read_surface {
        lines.as_slice()
    } else if let Some((_, _, lines, _)) = &view.inspector {
        lines.as_slice()
    } else {
        transcript_rows = view.transcript.display_rows(
            spinner,
            app.clipboard_copy,
            view.running,
            app.usage_limit_has_focus()
                && !view.running
                && !view.history_pending
                && chat.pending().is_none(),
        );
        transcript_rows.as_slice()
    };
    let source = if let Some(query) = &view.search {
        let matches = source
            .iter()
            .filter(|line| line.searchable_text().to_lowercase().contains(query))
            .map(|line| line.anchor.block)
            .collect::<std::collections::HashSet<_>>();
        filtered.extend(
            source
                .iter()
                .filter(|line| matches.contains(&line.anchor.block))
                .cloned(),
        );
        filtered.as_slice()
    } else {
        source
    };
    let source = if view.history_visible || view.inspector.is_some() || view.read_surface.is_some()
    {
        source
    } else {
        &[]
    };
    let pinned = view.transcript.todos();
    let question = view.transcript.question_band(now);
    let disconnected = chat
        .run()
        .is_some_and(|run| run.unresolved() && run.transport_error.is_some());
    let activity = if view.running && !disconnected && question.is_none() {
        let elapsed = view
            .running_since
            .map_or(std::time::Duration::ZERO, |since| {
                now.saturating_duration_since(since)
            });
        let frame = if reduced_motion {
            "•"
        } else {
            SPINNER[(elapsed.as_millis() / 80) as usize % SPINNER.len()]
        };
        format!(
            "{frame} Working · {} · Esc Esc to stop",
            elapsed_label(elapsed.as_secs())
        )
    } else {
        String::new()
    };
    // New items glow for about a second: bright, then dim, then gone.
    let fresh = view
        .transcript
        .arrivals(if reduced_motion {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_millis(1200)
        })
        .into_iter()
        .map(|(block, age)| (block, age.as_millis() < 600))
        .collect::<Vec<_>>();
    let status = if disconnected {
        runs::OBSERVATION_LOST
    } else if view.status.starts_with("failed:") || question.is_some() {
        // The band replaces the run notice while a question is pending or briefly held after answering.
        ""
    } else {
        view.status.as_str()
    };
    let p = ShellProjection {
        // An open help, command or inspector surface is content even on a fresh tab.
        mode: if chat.chat_id() == 0
            && view.transcript.lines().is_empty()
            && !view.running
            && view.read_surface.is_none()
            && view.inspector.is_none()
        {
            ShellMode::Home
        } else {
            ShellMode::Active
        },
        focus: if app.close_confirmation.is_some() {
            FocusTarget::Overlay
        } else if app.sidebar.visible && app.sidebar.focused {
            FocusTarget::Sidebar
        } else {
            view.focus
        },
        no_color: app.state.no_color,
        tabs: &tabs,
        editor: &chat.editor,
        question,
        transcript: source,
        reading: view.read_surface.as_ref().map_or_else(
            || {
                view.inspector
                    .as_ref()
                    .map_or(chat.reading, |(_, _, _, reading)| *reading)
            },
            |(_, reading)| *reading,
        ),
        scroll_rows: view.scroll_rows,
        status,
        agent,
        model,
        effort,
        title: chat.title(),
        project: &project_label,
        usage,
        status_mode,
        running_count,
        access,
        machine,
        attachments: chat.context.attachments.len(),
        activity: &activity,
        fresh: &fresh,
        overlay: overlay.as_ref(),
        pinned: &pinned,
    };
    let area = frame.area();
    views::shell::draw_canvas(frame, area, app.state.no_color);
    let navigation = app.sidebar.geometry(area);
    frame.render_widget(
        ratatui::widgets::Block::new().style(theme::style(
            p.no_color,
            theme::MUTED,
            theme::TAB_STRIP,
        )),
        Rect::new(area.x, area.y, area.width, navigation.tabs.height),
    );
    views::shell::draw_navigation_toggle(
        frame,
        navigation.toggle,
        app.sidebar.visible,
        app.state.no_color,
    );
    views::shell::draw_tabs(
        frame,
        navigation.tabs,
        &p,
        p.focus == FocusTarget::Sidebar && app.sidebar.action_focused == Some(1),
        |id| {
            let chat = app.sessions.get(id)?;
            (chat.chat_id() > 0).then(|| {
                let status = app.sidebar.status_for(chat.chat_id());
                (status, app.sidebar.glyph(status))
            })
        },
    );
    let content = navigation.remaining;
    let geometry = app.workbench_geometry(content);
    let pane_area = geometry.pane;
    let chat_area = geometry.chat;
    // Lay out the actual picker before painting the transcript underneath.
    let centered = ShellGeometry::calculate(area, p.mode).overlay;
    let bar = (!view.settings.visible()
        && app.close_confirmation.is_none()
        && view.folder.is_none()
        && p.overlay.is_none())
    .then(|| app.composer_agents().map(|(_, _, bar)| bar))
    .flatten();
    let (mut shell, bar_area) = views::shell::shell_geometry_with_bar(
        chat_area,
        &p,
        false,
        bar.as_ref().map_or(0, |bar| bar.height()),
    );
    let picker = p.overlay.filter(|_| {
        !view.settings.visible() && app.close_confirmation.is_none() && view.folder.is_none()
    });
    let (overlay_area, overlay_rows) = picker.map_or((centered, 0), |picker| {
        if copy.is_some() {
            let parent = if chat_area.is_empty() {
                area
            } else {
                chat_area
            };
            let width = parent.width.min(56);
            let height = parent
                .height
                .min((picker.rows.len() + 3 + usize::from(picker.action_error.is_some())) as u16);
            (
                Rect::new(
                    parent.x + (parent.width - width) / 2,
                    parent.y + (parent.height - height) / 2,
                    width,
                    height,
                ),
                widgets::picker_budget(height, false, false),
            )
        } else {
            views::shell::place_picker(shell, chat_area, centered, picker)
        }
    });
    shell.overlay = if picker.is_some() {
        overlay_area
    } else {
        Rect::default()
    };
    let mut feedback = views::shell::draw_body(frame, shell, &p);
    if let Some(bar) = &bar {
        let bar_spinner = if reduced_motion {
            "•"
        } else {
            let clock = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default();
            SPINNER[(clock.as_millis() / 80) as usize % SPINNER.len()]
        };
        feedback.agent_numbers =
            views::subagent_bar::draw(frame, bar_area, bar, bar_spinner, p.no_color);
    }
    feedback.geometry.overlay = overlay_area;
    feedback.overlay_rows = overlay_rows;
    if chat_area.width == 0 {
        feedback.editor_width = view.editor_width;
    }
    if let (Some(pane), Some(area)) = (&chat.workbench.pane, pane_area) {
        let mut projection = pane.projection();
        let workspace_project = observed_project
            .filter(|directory| directory.id == pane.project_id())
            .map(project_name)
            .unwrap_or_default();
        let workspace_label: String = workspace_project
            .chars()
            .filter(|c| !c.is_control())
            .collect();
        projection.context_label = Some(&workspace_label);
        projection.focused = p.focus == FocusTarget::Workbench
            && overlay.is_none()
            && app.close_confirmation.is_none()
            && !view.settings.visible();
        projection.no_color = app.state.no_color;
        workbench::draw_with(frame, area, &projection, |section, frame, rect| {
            match section {
                WorkbenchSection::Subagents => {
                    if let Some(pane) = &chat.workbench.subagents {
                        subagents::render(frame, rect, pane, reduced_motion, projection.no_color);
                        return true;
                    }
                }
                _ => {}
            }
            false
        });
    }
    if chat.workbench.pane.is_none() && chat.workbench.projectless_subagents_open {
        if let (Some(pane), Some(area)) = (&chat.workbench.subagents, pane_area) {
            let focused = p.focus == FocusTarget::Workbench
                && overlay.is_none()
                && app.close_confirmation.is_none()
                && !view.settings.visible();
            let border = crate::tui::widgets::pane(
                area.width,
                "Subagents",
                None,
                focused,
                app.state.no_color,
            );
            let inner = border.inner(area);
            frame.render_widget(border, area);
            subagents::render(frame, inner, pane, reduced_motion, app.state.no_color);
        }
    }
    if let Some(rail) = navigation.rail {
        views::sidebar::draw(
            frame,
            rail,
            &app.sidebar,
            app.state.no_color,
            app.sidebar.focused
                && overlay.is_none()
                && app.close_confirmation.is_none()
                && !view.settings.visible(),
        );
    }
    views::shell::draw_status(frame, navigation.status, &p, app.sidebar.draw_time);
    if let Some(picker) = picker {
        views::shell::draw_overlay(frame, overlay_area, picker, p.no_color);
    }
    if app.close_confirmation.is_some() {
        let height = centered.height.min(3);
        let modal = Rect::new(
            centered.x,
            centered.y + (centered.height - height) / 2,
            centered.width,
            height,
        );
        let behind = if modal.intersection(shell.transcript) == modal {
            shell.transcript
        } else {
            content
        };
        views::shell::clear_behind_modal(frame, behind, modal, p.no_color);
        widgets::confirmation(
            frame,
            modal,
            "This tab has unsaved changes",
            None,
            ("Keep draft and close", "  r "),
            "Esc ",
            false,
            p.no_color,
        );
    }
    if app.close_confirmation.is_none() {
        let access = chat.next_run_access();
        settings::draw(frame, area, &view.settings, access, app.state.no_color);
    }
    if let Some(form) = &view.folder {
        picker::draw_folder(frame, feedback.geometry.overlay, form, app.state.no_color);
    }
    let composer = feedback.geometry.composer;
    let toasts = app
        .toasts
        .iter()
        .rev()
        .filter(|toast| toast.tab == chat.id() && now < toast.expires);
    let painted = if app.close_confirmation.is_none() && view.folder.is_none() {
        let toast_area = if view.settings.visible() {
            area
        } else {
            chat_area
        };
        let bottom = if view.settings.visible() {
            area.bottom().saturating_sub(1)
        } else if overlay.is_some()
            && feedback.geometry.overlay.right() >= chat_area.right().saturating_sub(4)
        {
            feedback.geometry.overlay.y
        } else {
            composer.y
        };
        widgets::toast_stack(
            frame,
            Rect::new(
                toast_area.x,
                toast_area.y,
                toast_area.width,
                bottom.saturating_sub(toast_area.y),
            ),
            toasts.clone().map(|toast| (toast.message, toast.tone)),
            p.no_color,
        )
    } else {
        0
    };
    if let Some((_, toast)) = toasts
        .enumerate()
        .find(|(_, toast)| {
            matches!(
                toast.message,
                input::QUIT_UNFINISHED | input::QUIT_OTHER_MACHINE
            )
        })
        .filter(|(index, _)| *index >= painted)
    {
        use ratatui::widgets::{Clear, Paragraph};
        let line = if navigation.status.is_empty() {
            shell.notice
        } else {
            navigation.status
        };
        if !line.is_empty() {
            frame.render_widget(Clear, line);
            frame.render_widget(
                Paragraph::new(toast.message).style(theme::style(
                    p.no_color,
                    toast.tone,
                    theme::TAB_STRIP,
                )),
                line,
            );
        }
    }
    feedback
}
