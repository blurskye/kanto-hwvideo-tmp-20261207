//! Maps shared run changes to graphical rows and the isolated streaming signal.

use super::*;
use kanto_frontend_shared::conversations::run_projection::{
    MessageChange, MessageRole as ProjectedRole, RunProgress, RunProjection,
};
use std::collections::HashMap;

pub(super) struct Projection {
    run: RunProjection,
    pub(super) rows: HashMap<usize, usize>,
}
impl Projection {
    pub(super) fn new(app: Signal<AppState>, chat_id: i64) -> Self {
        let mut run = RunProjection::new(chat_id);
        let mut rows = HashMap::new();
        for message in &app.peek().chat.messages {
            if let Some(tool) = &message.tool {
                let index =
                    run.restore_tool(tool.clone(), message.content.clone(), message.persisted);
                rows.entry(index).or_insert(message.id);
            }
        }
        Self { run, rows }
    }
}

pub(super) fn apply_agent_event(
    mut app: Signal<AppState>,
    live: Option<Signal<LiveRun>>,
    chat_id: i64,
    event: AgentEvent,
    projection: &mut Projection,
) -> bool {
    let update = projection.run.apply(&event);
    if let (
        Some(RunProgress::Retry(_)),
        AgentEvent::RetryScheduled {
            attempt, delay_ms, ..
        },
    ) = (&update.progress, &event)
    {
        let retry = super::super::transcript::run_notice::Retry::new(*attempt, *delay_ms);
        app.write().chat.activity_retry = Some((chat_id, retry));
    } else if (update.activity_changed || update.progress.is_some() || update.ending.is_some())
        && app.peek().chat.activity_retry.is_some()
    {
        app.write().chat.activity_retry = None;
    }
    if let Some(model) = update.model_unavailable {
        app.with_mut(|state| state.chat.model_unavailable = Some(model));
    }
    if let Some((chat_id, title)) = update.chat_created {
        app.with_mut(|state| {
            crate::features::projects::state::invalidate_chat_list_epoch(state);
            if !state
                .projects
                .chats
                .iter()
                .any(|chat| chat.id == chat_id as usize)
            {
                state.projects.chats.insert(
                    0,
                    SidebarChat {
                        id: chat_id as usize,
                        title,
                        project_id: state.chat.pinned_project_id,
                    },
                );
            }
        });
    }
    if update.activity_changed {
        if let Some(activity) = &projection.run.activity {
            set_run_activity(app, activity);
        }
    }
    for change in update.messages {
        match change {
            MessageChange::Added { index, content } => {
                let message = &projection.run.messages[index];
                let role = if update.notice == Some(index) {
                    if update.ending == Some(RunEnding::Cancelled) {
                        MessageRole::Stopped
                    } else {
                        MessageRole::Error
                    }
                } else {
                    role(message.role)
                };
                let id = push_message(app, role, content, message.tool.clone());
                projection.rows.insert(index, id);
            }
            MessageChange::Appended { index, offset } => {
                let message = &projection.run.messages[index];
                append_to_message(
                    app,
                    live,
                    chat_id,
                    projection.rows[&index],
                    role(message.role),
                    &message.content[offset..],
                );
            }
            MessageChange::Completed(index) => {
                mark_message_completed(app, live, projection.rows[&index])
            }
            MessageChange::Paused(_) => flush_live(app, live),
            MessageChange::Promoted(index) => {
                promote_thinking_message(app, live, projection.rows[&index])
            }
            MessageChange::ToolChanged(index) => {
                let projected = &projection.run.messages[index];
                let id = projection.rows[&index];
                app.with_mut(|state| {
                    state.chat.settle_tool_question(projected.tool.as_ref());
                    if let Some(message) = state
                        .chat
                        .messages
                        .iter_mut()
                        .find(|message| message.id == id)
                    {
                        message.tool = projected.tool.clone();
                        message.content = projected.content.clone();
                        message.persisted = projected.persisted;
                    }
                });
            }
            MessageChange::Flush => flush_live(app, live),
        }
    }
    let streaming_thought = projection
        .run
        .streaming_thought()
        .map(|index| projection.rows[&index]);
    if app.peek().chat.streaming_thought != streaming_thought {
        app.write().chat.streaming_thought = streaming_thought;
    }
    if update.context_usage_changed {
        app.with_mut(|state| state.chat.context_usage = projection.run.context_usage.clone());
    }
    if update.inspection_changed {
        app.with_mut(|state| {
            state.chat.developer_revision = state.chat.developer_revision.wrapping_add(1)
        });
    }
    if update.project_changed {
        crate::features::projects::refresh_chat_project(app);
    }
    if let Some(ending) = update.ending {
        if matches!(
            event,
            AgentEvent::RunFailed { stop: None, .. } | AgentEvent::RunInterrupted { .. }
        ) {
            push_message(
                app,
                MessageRole::Assistant,
                kanto_frontend_shared::conversations::run_projection::RUN_FAILED_TEXT.into(),
                None,
            );
        }
        record_run_ending(app, chat_id, ending);
    }
    if update.clear_pending {
        clear_pending_run(app, chat_id);
    }
    update.ending.is_some()
}

fn role(role: ProjectedRole) -> MessageRole {
    match role {
        ProjectedRole::Thinking => MessageRole::Thinking,
        ProjectedRole::Assistant => MessageRole::Assistant,
        ProjectedRole::Tool => MessageRole::Tool,
    }
}
