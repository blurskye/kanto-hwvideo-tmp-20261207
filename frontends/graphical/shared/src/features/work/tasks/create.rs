//! Independent task draft; never consumes or clears the conversation composer.
use super::*;
use crate::primitives::controls::{Input, Textarea};
use kanto_client::tasks::TaskControlConnection;
use kanto_contracts::{
    runs::AgentChatIntent,
    tasks::{SubmitTask, TaskHandle, TaskLimits},
};

#[derive(Clone)]
struct Draft {
    source: crate::features::run_view::Source,
    request: AgentChatIntent,
    criteria: String,
    project_label: String,
    model: String,
    tools: String,
    workers: String,
    seconds: String,
    operation: Option<SubmitTask>,
    accepted: Option<TaskHandle>,
    notice: Option<String>,
}
impl Draft {
    fn capture(app: Signal<AppState>) -> Result<Self, String> {
        let state = app.peek();
        if state.chat.loading_chat
            || state.chat.conversation_pending
            || state.projects.pending.is_some()
            || !crate::features::projects::selection_ready(&state)
        {
            return Err("Finish selecting the conversation and project first.".into());
        }
        let mut request = AgentChatIntent {
            codemode: None,
            access_scope: Default::default(),
            chat_id: state.chat.selected_chat as i64,
            bot_id: state.bots.pending_chat_bot.clone(),
            prompt: String::new(),
            model_selection: state.runtime.model_selection.clone(),
            mode: kanto_contracts::runs::AgentRunMode::Build,
            agent_id: Some(state.effective_agent_id()),
            preferred_provider_id: Some(state.effective_provider()),
            preferred_model_id: Some(state.effective_model()),
            preferred_account_id: state.auth.active_account_id.clone(),
            thinking_variant: Some(state.effective_thinking()),
            speed_variant: Some(state.effective_speed()),
            project_directory_id: state.projects.selected_id.clone(),
            attachment_ids: vec![],
            worktree: None,
        };
        kanto_frontend_shared::commands::model_selection::bind(
            &mut request,
            state.runtime.model_selection.clone(),
        );
        // Immutable task draft scope, captured before task operation-ID/network
        // awaits. Pending/failed chat access persistence rejects this constructor.
        crate::features::conversations::composer::access::bind_intent(app, &mut request)?;
        Ok(Self {
            project_label: crate::features::projects::selected_label(&state),
            source: crate::features::run_view::capture(app),
            request,
            criteria: String::new(),
            model: String::new(),
            tools: String::new(),
            workers: String::new(),
            seconds: String::new(),
            operation: None,
            accepted: None,
            notice: None,
        })
    }
    fn input(&self) -> Result<SubmitTask, String> {
        if let Some(input) = &self.operation {
            return Ok(input.clone());
        }
        let parse = |s: &str| {
            s.parse::<u32>()
                .map_err(|_| "Enter each limit as a whole number.".to_owned())
        };
        let limits = TaskLimits {
            model_attempts: parse(&self.model)?,
            tool_calls: parse(&self.tools)?,
            parallel_workers: self
                .workers
                .parse()
                .map_err(|_| "Choose a worker limit from 0 to 65535.".to_owned())?,
            elapsed_seconds: parse(&self.seconds)?,
        };
        let criteria = self
            .criteria
            .lines()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect::<Vec<_>>();
        if self.request.prompt.trim().is_empty()
            || limits.model_attempts == 0
            || limits.elapsed_seconds == 0
        {
            return Err("Enter a goal and limits above zero.".into());
        }
        if self.request.prompt.len() > 8192 {
            return Err("The objective must be no more than 8192 bytes.".into());
        }
        Ok(SubmitTask {
            operation_id: String::new(),
            request: self.request.clone(),
            acceptance_criteria: criteria,
            limits,
        })
    }
}
#[component]
pub(super) fn Create(app: Signal<AppState>, on_created: EventHandler<i64>) -> Element {
    let mut draft = use_signal(|| None::<Draft>);
    let mut pending = use_signal(|| false);
    let mut error = use_signal(|| None::<String>);
    let value = draft();
    rsx! {
        Div { class: "border-b border-kanto-border py-2",
            if value.is_none() {
                Button { class: "min-h-9 px-2 text-xs underline", onclick:move |_|match Draft::capture(app){Ok(value)=>{draft.set(Some(value));error.set(None);},Err(e)=>error.set(Some(e))}, "New background task" }
            }
            if let Some(error)=error() { p { role:"alert",class:"text-xs text-kanto-danger","{error}" } }
            if let Some(value)=value {
                if !value.source.runtime_current() {
                    p { role:"status",class:"text-xs text-kanto-muted","This task draft is on another machine or account." }
                } else {
                    p { class:"text-xs text-kanto-muted", "Separate task · from chat {value.request.chat_id} · {value.request.preferred_provider_id.clone().unwrap_or_default()} / {value.request.preferred_model_id.clone().unwrap_or_default()}" }
                    p { class:"text-xs text-kanto-muted", "Project: {value.project_label}" }
                    Textarea { class:"kanto-field w-full min-h-20",aria_label:"Task objective",placeholder:"Objective",value:"{value.request.prompt}",disabled:pending() || value.operation.is_some(),oninput:move |e:FormEvent|draft.with_mut(|d|if let Some(d)=d{d.request.prompt=e.value()}) }
                    Textarea { class:"kanto-field w-full min-h-16",aria_label:"Task acceptance criteria",placeholder:"Acceptance criteria, one per line",value:"{value.criteria}",disabled:pending() || value.operation.is_some(),oninput:move |e:FormEvent|draft.with_mut(|d|if let Some(d)=d{d.criteria=e.value()}) }
                    Div { class:"grid grid-cols-2 gap-2 text-xs",
                        label { "Model attempts", Input { class:"kanto-field w-full",inputmode:"numeric",aria_label:"Task model attempt limit",value:"{value.model}",disabled:pending() || value.operation.is_some(),oninput:move |e:FormEvent|draft.with_mut(|d|if let Some(d)=d{d.model=e.value()}) } }
                        label { "Tool operations", Input { class:"kanto-field w-full",inputmode:"numeric",aria_label:"Task tool operation limit",value:"{value.tools}",disabled:pending() || value.operation.is_some(),oninput:move |e:FormEvent|draft.with_mut(|d|if let Some(d)=d{d.tools=e.value()}) } }
                        label { "Parallel workers", Input { class:"kanto-field w-full",inputmode:"numeric",aria_label:"Task worker limit",value:"{value.workers}",disabled:pending() || value.operation.is_some(),oninput:move |e:FormEvent|draft.with_mut(|d|if let Some(d)=d{d.workers=e.value()}) } }
                        label { "Elapsed seconds", Input { class:"kanto-field w-full",inputmode:"numeric",aria_label:"Task elapsed time limit",value:"{value.seconds}",disabled:pending() || value.operation.is_some(),oninput:move |e:FormEvent|draft.with_mut(|d|if let Some(d)=d{d.seconds=e.value()}) } }
                    }
                    if let Some(message)=value.notice { p {role:"status",class:"text-xs text-kanto-secondary","{message}"} }
                    Div { class:"flex flex-wrap gap-2 text-xs",
                        if value.accepted.is_none() {
                            Button {class:"min-h-9 px-2 underline",disabled:pending(),onclick:move |_|send(draft,pending,on_created),if pending(){"Submitting…"}else if value.operation.is_some(){"Check submission"}else{"Start separate task"}}
                        }
                        Button {class:"min-h-9 px-2",disabled:pending(),onclick:move |_|draft.set(None),if value.operation.is_some() && value.accepted.is_none(){"Discard draft"}else{"Close draft"}}
                    }
                }
            }
        }
    }
}
fn send(
    mut draft: Signal<Option<Draft>>,
    mut pending: Signal<bool>,
    on_created: EventHandler<i64>,
) {
    let Some(value) = draft.peek().clone() else {
        return;
    };
    if pending() || !value.source.runtime_current() {
        return;
    }
    let mut input = match value.input() {
        Ok(v) => v,
        Err(e) => {
            draft.with_mut(|d| {
                if let Some(d) = d {
                    d.notice = Some(e)
                }
            });
            return;
        }
    };
    let retry = value.operation.is_some();
    pending.set(true);
    spawn(async move {
        let result = async {
            let endpoint = value
                .source
                .connection
                .endpoint
                .as_ref()
                .map_err(Clone::clone)?;
            if input.operation_id.is_empty() {
                input.operation_id = endpoint.task_operation_id().await?;
            }
            if !value.source.runtime_current() {
                return Err(ClientError::StaleContext);
            }
            draft.with_mut(|d| {
                if let Some(d) = d {
                    d.operation = Some(input.clone())
                }
            });
            endpoint.submit_task(input).await
        }
        .await;
        pending.set(false);
        let created = draft.with_mut(|d| {
            let d = d.as_mut()?;
            match result {
                Ok(handle) => {
                    let id = handle.task_id;
                    d.notice = Some(format!("Task {id} started."));
                    d.accepted = Some(handle);
                    Some(id)
                }
                Err(error) if !retry && (d.operation.is_none() || error.definitely_rejected()) => {
                    d.operation = None;
                    d.notice = Some(format!("Couldn't start the task: {error}"));
                    None
                }
                Err(error) => {
                    d.notice = Some(format!(
                        "Couldn't confirm the task started: {error} Check before creating a new one."
                    ));
                    None
                }
            }
        });
        if let Some(id) = created.filter(|_| value.source.runtime_current()) {
            on_created.call(id);
        }
    });
}
