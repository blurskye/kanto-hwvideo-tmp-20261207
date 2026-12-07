//! UI-independent projection of one run's public events. Surfaces map the
//! incremental changes to their own rows; received text stays in this model.

use super::ending::{ending_from_event, RunEnding};
use crate::presentation::tools::{
    command_details, decode_presentation, project_tool_outcome, ToolResultOutcome, COMMAND_RUN,
};
use kanto_contracts::conversations::sessions::ChatContextUsage;
use kanto_contracts::providers::ProviderFailureReason;
use kanto_contracts::runs::questions::{PendingQuestion, QuestionStatus};
use kanto_contracts::runs::{AgentEvent, RunStop, ToolOutcome};
use kanto_contracts::tools::{project::ProjectToolDetails, ToolPresentation};
use std::collections::HashMap;

pub const RUN_FAILED_TEXT: &str = "Couldn't finish the reply.";

pub fn retry_activity(event: &AgentEvent) -> Option<String> {
    let AgentEvent::RetryScheduled {
        attempt,
        max,
        delay_ms,
        reason: ProviderFailureReason::RateLimit,
        user_started: true,
        ..
    } = event
    else {
        return None;
    };
    let seconds = delay_ms.div_ceil(1000);
    Some(format!(
        "Rate limited · retrying in {seconds}s ({attempt}/{max})"
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageRole {
    Thinking,
    Assistant,
    Tool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunMessage {
    pub role: MessageRole,
    pub content: String,
    pub tool: Option<ToolCall>,
    pub persisted: bool,
    pub streaming: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub title: String,
    pub target: Option<String>,
    pub presentation_json: Option<String>,
    pub arguments_json: String,
    pub details: String,
    pub status: ToolStatus,
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolStatus {
    Pending,
    Running,
    Succeeded,
    Failed,
    Interrupted,
    Cancelled,
    Unknown,
}
impl ToolStatus {
    pub fn is_running(self) -> bool {
        matches!(self, Self::Pending | Self::Running)
    }

    pub fn command_result(ok: bool, presentation: Option<&str>) -> Self {
        Self::from_result(
            COMMAND_RUN,
            Some(ok),
            "",
            command_details(presentation).as_ref(),
            None,
        )
    }

    /// Live and historical results share classification; missing observations
    /// and explicit uncertainty cannot establish success or failure.
    pub fn from_result(
        name: &str,
        ok: Option<bool>,
        output: &str,
        details: Option<&ProjectToolDetails>,
        outcome: Option<ToolOutcome>,
    ) -> Self {
        match outcome {
            Some(ToolOutcome::Unknown) => return Self::Unknown,
            Some(ToolOutcome::Failure)
                if name != COMMAND_RUN
                    && !matches!(details, Some(ProjectToolDetails::Command(_))) =>
            {
                return Self::Failed;
            }
            _ => {}
        }
        ok.map_or(Self::Unknown, |ok| {
            Self::from(project_tool_outcome(ok, output, details))
        })
    }
}
impl From<ToolResultOutcome> for ToolStatus {
    fn from(outcome: ToolResultOutcome) -> Self {
        match outcome {
            ToolResultOutcome::Succeeded => Self::Succeeded,
            ToolResultOutcome::Failed => Self::Failed,
            ToolResultOutcome::Interrupted => Self::Interrupted,
            ToolResultOutcome::Cancelled => Self::Cancelled,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChildStatus {
    Working,
    Progress(String),
    Completed { ok: bool },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChildRun {
    pub run_id: String,
    pub agent_name: String,
    pub status: ChildStatus,
    pub detail: String,
}

pub const UNKNOWN_CHILD_NAME: &str = "Agent";

pub fn child_display_name(name: &str) -> &str {
    if name.is_empty() {
        UNKNOWN_CHILD_NAME
    } else {
        name
    }
}

pub fn child_run_label(agent_name: Option<&str>, task: Option<&str>) -> String {
    let name = child_display_name(agent_name.unwrap_or_default());
    match task.filter(|task| !task.is_empty()) {
        Some(task) => format!("{name} · {task}"),
        None => name.to_owned(),
    }
}

/// Indices are stable for the lifetime of a projection. Appended text identifies
/// only the new UTF-8 range, avoiding a full-message copy on every token.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MessageChange {
    Added { index: usize, content: String },
    Appended { index: usize, offset: usize },
    Completed(usize),
    Paused(usize),
    Promoted(usize),
    ToolChanged(usize),
    Flush,
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunProgress {
    ToolStarted(usize),
    ToolResult(usize),
    Retry(String),
    Child(usize),
}

#[derive(Default, Debug)]
pub struct RunUpdate {
    pub messages: Vec<MessageChange>,
    /// Row added by an application event, not by assistant text.
    pub notice: Option<usize>,
    pub activity_changed: bool,
    pub chat_created: Option<(i64, String)>,
    /// The model (provider, model) this run could not use anymore.
    pub model_unavailable: Option<(String, String)>,
    pub context_usage_changed: bool,
    pub inspection_changed: bool,
    pub project_changed: bool,
    pub clear_pending: bool,
    pub progress: Option<RunProgress>,
    pub ending: Option<RunEnding>,
}

#[derive(Clone, Debug)]
pub struct RunProjection {
    chat_id: i64,
    pub messages: Vec<RunMessage>,
    pub children: Vec<ChildRun>,
    pub activity: Option<String>,
    pub cancellation_requested: bool,
    /// The latest compaction marker: false while compacting, true on completion.
    pub compaction: Option<bool>,
    pub context_usage: Option<ChatContextUsage>,
    pub ending: Option<RunEnding>,
    pub terminal_message: Option<String>,
    pub stop: Option<RunStop>,
    pub error: Option<String>,
    retrying: bool,
    thinking: Option<usize>,
    answer: Option<usize>,
    calls: HashMap<String, usize>,
}
impl RunProjection {
    pub fn new(chat_id: i64) -> Self {
        Self {
            chat_id,
            messages: Vec::new(),
            children: Vec::new(),
            activity: None,
            cancellation_requested: false,
            compaction: None,
            context_usage: None,
            ending: None,
            terminal_message: None,
            stop: None,
            error: None,
            retrying: false,
            thinking: None,
            answer: None,
            calls: HashMap::new(),
        }
    }

    /// A text block replaced by canonical history is no longer an append or
    /// promotion target. Keep stable message/tool indices for the live tail.
    pub fn retire_text(&mut self, index: usize) {
        if self.thinking == Some(index) {
            self.thinking = None;
        }
        if self.answer == Some(index) {
            self.answer = None;
        }
    }

    /// Bind already displayed tool rows before replay so results update the same
    /// call and absent metadata retains the previous target/presentation.
    pub fn restore_tool(&mut self, tool: ToolCall, content: String, persisted: bool) -> usize {
        if let Some(&index) = self.calls.get(&tool.id) {
            return index;
        }
        let index = self.messages.len();
        self.calls.insert(tool.id.clone(), index);
        self.messages.push(RunMessage {
            role: MessageRole::Tool,
            content,
            tool: Some(tool),
            persisted,
            streaming: false,
        });
        index
    }

    /// The run's closing answer: the last assistant text and any assistant
    /// text that follows it without a tool call in between, such as a goal's closing note.
    pub fn latest_answer(&self) -> String {
        let spoken = |message: &RunMessage| {
            message.role == MessageRole::Assistant
                && message.persisted
                && !message.content.trim().is_empty()
        };
        let mut parts: Vec<&str> = self
            .messages
            .iter()
            .rev()
            .skip_while(|message| !spoken(message))
            .take_while(|message| message.role == MessageRole::Assistant)
            .filter(|message| spoken(message))
            .map(|message| message.content.as_str())
            .collect();
        parts.reverse();
        parts.join("\n\n")
    }

    /// The reasoning row that is still visually streaming, if any.
    pub fn streaming_thought(&self) -> Option<usize> {
        self.thinking
            .filter(|&index| self.messages[index].streaming)
    }

    pub fn apply(&mut self, event: &AgentEvent) -> RunUpdate {
        let mut update = RunUpdate::default();
        // Readers stop at the first durable ending; replay cannot re-settle it.
        if self.ending.is_some() {
            return update;
        }
        if let Some(ending) = ending_from_event(event) {
            let message = match event {
                AgentEvent::RunCancelled { message } | AgentEvent::RunInterrupted { message } => {
                    Some(message.clone())
                }
                AgentEvent::RunFailed {
                    stop: Some(stop),
                    user_started,
                    ..
                } => {
                    self.stop = Some(stop.clone());
                    user_started.then(|| stop.message().to_owned())
                }
                AgentEvent::RunFailed { .. } => Some(RUN_FAILED_TEXT.into()),
                _ => None,
            };
            self.flush(&mut update);
            let status = match ending {
                RunEnding::Cancelled => Some(ToolStatus::Cancelled),
                RunEnding::Interrupted => Some(ToolStatus::Interrupted),
                RunEnding::Failed => Some(ToolStatus::Failed),
                RunEnding::Completed | RunEnding::Disconnected => None,
            };
            if let Some(status) = status {
                self.mark_running_tools(status, message.as_deref(), &mut update);
            }
            if ending == RunEnding::Cancelled || (self.stop.is_some() && message.is_some()) {
                update.notice = Some(self.add_message(
                    MessageRole::Assistant,
                    message.clone().unwrap_or_default(),
                    &mut update,
                ));
            }
            self.ending = Some(ending);
            self.terminal_message = message;
            self.activity = None;
            update.clear_pending = true;
            update.ending = Some(ending);
            return update;
        }
        match event {
            AgentEvent::ChatCreated { chat_id, title } => {
                if *chat_id == self.chat_id {
                    update.chat_created = Some((*chat_id, title.clone()));
                }
            }
            // Execution metadata never replaces the user's next selection.
            AgentEvent::RuntimeSelected { .. } => {}
            AgentEvent::ModelUnavailable {
                provider_id,
                model_id,
            } => update.model_unavailable = Some((provider_id.clone(), model_id.clone())),
            AgentEvent::ThinkingDelta { text } => {
                self.set_activity("Thinking".into(), &mut update);
                if text.is_empty() {
                    return update;
                }
                let index = self.thinking.unwrap_or_else(|| {
                    let index = self.add_message(MessageRole::Thinking, String::new(), &mut update);
                    self.thinking = Some(index);
                    index
                });
                self.append(index, text, &mut update);
            }
            AgentEvent::ThinkingCompleted => {
                if let Some(index) = self.thinking.take() {
                    self.complete(index, &mut update);
                }
            }
            AgentEvent::ThinkingPromotedToAnswer => {
                if let Some(index) = self.thinking.take() {
                    self.messages[index].role = MessageRole::Assistant;
                    self.answer = Some(index);
                    update.messages.push(MessageChange::Promoted(index));
                }
            }
            AgentEvent::AssistantDelta { text } => {
                self.set_activity("Generating".into(), &mut update);
                if let Some(index) = self.thinking {
                    if self.messages[index].streaming {
                        self.messages[index].streaming = false;
                        update.messages.push(MessageChange::Paused(index));
                    }
                }
                let index = self.answer.unwrap_or_else(|| {
                    let index =
                        self.add_message(MessageRole::Assistant, String::new(), &mut update);
                    self.answer = Some(index);
                    index
                });
                self.append(index, text, &mut update);
            }
            AgentEvent::AssistantMessageCompleted => {
                if let Some(index) = self.answer.take() {
                    self.complete(index, &mut update);
                }
            }
            AgentEvent::ContextCompaction { completed } => {
                self.compaction = Some(*completed);
                self.set_activity(
                    if *completed {
                        "Thinking"
                    } else {
                        "Compacting context"
                    }
                    .into(),
                    &mut update,
                );
            }
            AgentEvent::ContextUsage {
                provider_id,
                model_id,
                input_tokens,
                output_tokens,
                context_window,
                input_cost,
                output_cost,
                cache_read_cost,
                cache_write_cost,
                ..
            } => {
                self.context_usage = Some(ChatContextUsage {
                    chat_id: self.chat_id,
                    provider_id: provider_id.clone(),
                    model_id: model_id.clone(),
                    input_tokens: *input_tokens,
                    output_tokens: *output_tokens,
                    context_window: *context_window,
                    input_cost: *input_cost,
                    output_cost: *output_cost,
                    cache_read_cost: *cache_read_cost,
                    cache_write_cost: *cache_write_cost,
                });
                update.context_usage_changed = true;
            }
            AgentEvent::QuestionUpdated { question } => {
                if question.chat_id != self.chat_id || question.validate_definition().is_err() {
                    return update;
                }
                let (index, _) = self.ensure_tool(&question.tool_call_id, "ask_user", &mut update);
                let tool = self.messages[index].tool.as_mut().unwrap();
                let mut presentation = tool
                    .presentation_json
                    .as_deref()
                    .and_then(|raw| crate::presentation::tools::decode_presentation(raw).ok())
                    .unwrap_or_default();
                if !accepts_question(presentation.question.as_ref(), question) {
                    return update;
                }
                if presentation.title.trim().is_empty() {
                    presentation.title = "Ask user".into();
                }
                presentation.question = Some(question.clone());
                tool.presentation_json = serde_json::to_string(&presentation).ok();
                if question.status == QuestionStatus::Pending {
                    self.set_activity("Waiting for your answer".into(), &mut update);
                }
                update.messages.push(MessageChange::ToolChanged(index));
            }
            AgentEvent::BotAskUpdated { ask, waiting, .. } => {
                if waiting.is_some() {
                    self.set_activity(ask.lead().into(), &mut update);
                } else if self.activity.as_deref() == Some("Waiting for your OK") {
                    self.set_activity(ask.lead().into(), &mut update);
                }
                let call_id = ask.call_id.as_deref().unwrap_or(&ask.id);
                let (index, _) = self.ensure_tool(call_id, "bot_ask", &mut update);
                let tool = self.messages[index].tool.as_mut().unwrap();
                let mut presentation = tool
                    .presentation_json
                    .as_deref()
                    .and_then(|raw| decode_presentation(raw).ok())
                    .unwrap_or_default();
                if let Some(old) = presentation
                    .bot_asks
                    .iter_mut()
                    .find(|old| old.id == ask.id)
                {
                    *old = ask.clone();
                } else {
                    presentation.bot_asks.push(ask.clone());
                }
                if ask.call_id.is_none() {
                    tool.status = match ask.answer {
                        None => ToolStatus::Pending,
                        Some(kanto_contracts::bots::BotAskAnswer::Allowed) => ToolStatus::Succeeded,
                        Some(kanto_contracts::bots::BotAskAnswer::DeniedByYou) => {
                            ToolStatus::Failed
                        }
                        Some(kanto_contracts::bots::BotAskAnswer::Stopped) => {
                            ToolStatus::Interrupted
                        }
                    };
                }
                tool.presentation_json = serde_json::to_string(&presentation).ok();
                tool.title = ask.lead().into();
                update.messages.push(MessageChange::ToolChanged(index));
            }
            AgentEvent::ToolStarted {
                call_id,
                name,
                target,
                presentation_json,
            } => {
                self.set_activity("Running tool".into(), &mut update);
                let (index, added) = self.ensure_tool(call_id, name, &mut update);
                let tool = self.messages[index].tool.as_mut().unwrap();
                merge_tool_metadata(tool, self.chat_id, name, target, presentation_json);
                tool.status = if added {
                    ToolStatus::Pending
                } else {
                    ToolStatus::Running
                };
                update.messages.push(MessageChange::ToolChanged(index));
                // Admission adds the worker link to an existing row; this
                // isn't a second tool launch to report in the CLI.
                let worker_link =
                    !added && worker_start_refresh(name, presentation_json.as_deref());
                if !worker_link {
                    update.progress = Some(RunProgress::ToolStarted(index));
                }
            }
            AgentEvent::ToolArgumentsDelta { call_id, delta } => {
                if let Some(&index) = self.calls.get(call_id) {
                    let tool = self.messages[index].tool.as_mut().unwrap();
                    tool.arguments_json.push_str(delta);
                    tool.status = ToolStatus::Running;
                    update.messages.push(MessageChange::ToolChanged(index));
                }
            }
            AgentEvent::ToolResult {
                call_id,
                name,
                target,
                presentation_json,
                output,
                ok,
                outcome,
                duration_ms,
            } => {
                let (index, _) = self.ensure_tool(call_id, name, &mut update);
                let message = &mut self.messages[index];
                let tool = message.tool.as_mut().unwrap();
                let presentation =
                    merge_tool_metadata(tool, self.chat_id, name, target, presentation_json);
                tool.details = output.clone();
                tool.status = ToolStatus::from_result(
                    name,
                    Some(*ok),
                    output,
                    presentation
                        .as_ref()
                        .and_then(|p| p.project_details.as_ref()),
                    *outcome,
                );
                tool.duration_ms = presentation
                    .and_then(|p| p.duration_ms)
                    .or(*duration_ms)
                    .or(tool.duration_ms);
                message.content = output.clone();
                message.persisted = true;
                update.messages.push(MessageChange::ToolChanged(index));
                update.progress = Some(RunProgress::ToolResult(index));
                update.project_changed =
                    *ok && *outcome != Some(ToolOutcome::Unknown) && name == "set_chat_project";
            }
            AgentEvent::TurnStarted { .. } => {
                self.set_activity("Thinking".into(), &mut update);
                update.inspection_changed = true;
            }
            AgentEvent::RunStarted { .. } | AgentEvent::TurnCompleted { .. } => {
                update.inspection_changed = true
            }
            AgentEvent::RetryScheduled { .. } => {
                if let Some(activity) = retry_activity(event) {
                    self.set_activity(activity.clone(), &mut update);
                    self.retrying = true;
                    update.progress = Some(RunProgress::Retry(activity));
                } else if self.retrying {
                    self.set_activity("Thinking".into(), &mut update);
                }
            }
            AgentEvent::CancellationRequested => {
                self.cancellation_requested = true;
                self.set_activity("Stopping".into(), &mut update);
            }
            AgentEvent::ChildRunStarted {
                run_id,
                agent_name,
                task,
                ..
            } => {
                let name = child_display_name(agent_name);
                self.set_activity(child_run_label(Some(name), Some(task)), &mut update);
                self.delegation_progress(&format!("{name} is working…"), &mut update);
                self.child(
                    run_id,
                    name.to_owned(),
                    ChildStatus::Working,
                    String::new(),
                    &mut update,
                );
            }
            AgentEvent::ChildRunProgress {
                run_id,
                status,
                detail,
                ..
            } => {
                let name = self.child_name(run_id).to_owned();
                self.set_activity(format!("{name} · {status}"), &mut update);
                self.delegation_progress(&format!("{name} · {detail}"), &mut update);
                self.child(
                    run_id,
                    name,
                    ChildStatus::Progress(status.clone()),
                    detail.clone(),
                    &mut update,
                );
            }
            AgentEvent::ChildRunCompleted {
                run_id,
                ok,
                summary,
                ..
            } => {
                let name = self.child_name(run_id).to_owned();
                self.set_activity("Resuming".into(), &mut update);
                self.delegation_progress(&format!("{name} · {summary}"), &mut update);
                self.child(
                    run_id,
                    name,
                    ChildStatus::Completed { ok: *ok },
                    summary.clone(),
                    &mut update,
                );
            }
            AgentEvent::Error { message } => {
                self.error = Some(message.clone());
            }
            // Framing cannot establish terminal success.
            AgentEvent::Done => {}
            AgentEvent::RunCompleted
            | AgentEvent::RunCancelled { .. }
            | AgentEvent::RunFailed { .. }
            | AgentEvent::RunInterrupted { .. } => unreachable!("terminal handled above"),
        }
        update
    }

    fn add_message(&mut self, role: MessageRole, content: String, update: &mut RunUpdate) -> usize {
        let index = self.messages.len();
        self.messages.push(RunMessage {
            role,
            content: content.clone(),
            tool: None,
            persisted: false,
            streaming: false,
        });
        update
            .messages
            .push(MessageChange::Added { index, content });
        index
    }
    fn append(&mut self, index: usize, text: &str, update: &mut RunUpdate) {
        let offset = self.messages[index].content.len();
        self.messages[index].content.push_str(text);
        self.messages[index].streaming = true;
        update
            .messages
            .push(MessageChange::Appended { index, offset });
    }
    fn complete(&mut self, index: usize, update: &mut RunUpdate) {
        let message = &mut self.messages[index];
        if !message.persisted || message.streaming {
            message.persisted = true;
            message.streaming = false;
            update.messages.push(MessageChange::Completed(index));
        }
    }
    fn flush(&mut self, update: &mut RunUpdate) {
        for message in &mut self.messages {
            message.streaming = false;
        }
        update.messages.push(MessageChange::Flush);
    }
    fn set_activity(&mut self, activity: String, update: &mut RunUpdate) {
        self.retrying = false;
        if self.activity.as_ref() != Some(&activity) {
            self.activity = Some(activity);
            update.activity_changed = true;
        }
    }
    fn ensure_tool(&mut self, call_id: &str, name: &str, update: &mut RunUpdate) -> (usize, bool) {
        if let Some(&index) = self.calls.get(call_id) {
            return (index, false);
        }
        let index = self.restore_tool(
            ToolCall {
                id: call_id.into(),
                name: name.into(),
                title: name.replace('_', " "),
                target: None,
                presentation_json: None,
                arguments_json: String::new(),
                details: String::new(),
                status: ToolStatus::Pending,
                duration_ms: None,
            },
            String::new(),
            false,
        );
        update.messages.push(MessageChange::Added {
            index,
            content: String::new(),
        });
        (index, true)
    }
    fn mark_running_tools(
        &mut self,
        status: ToolStatus,
        detail: Option<&str>,
        update: &mut RunUpdate,
    ) {
        for (index, message) in self.messages.iter_mut().enumerate() {
            let Some(tool) = message
                .tool
                .as_mut()
                .filter(|tool| tool.status.is_running())
            else {
                continue;
            };
            tool.status = status;
            if tool.details.is_empty() {
                tool.details = detail
                    .unwrap_or("The connection ended before this tool reported a result.")
                    .into();
            }
            update.messages.push(MessageChange::ToolChanged(index));
        }
    }
    fn delegation_progress(&mut self, detail: &str, update: &mut RunUpdate) {
        if let Some((index, tool)) = self
            .messages
            .iter_mut()
            .enumerate()
            .rev()
            .filter_map(|(index, message)| message.tool.as_mut().map(|tool| (index, tool)))
            .find(|(_, tool)| tool.name == "subagent_start" && tool.status.is_running())
        {
            tool.details = detail.into();
            tool.status = ToolStatus::Running;
            update.messages.push(MessageChange::ToolChanged(index));
        }
    }
    fn child_name(&self, run_id: &str) -> &str {
        self.children
            .iter()
            .find(|child| child.run_id == run_id)
            .map_or(UNKNOWN_CHILD_NAME, |child| child.agent_name.as_str())
    }
    fn child(
        &mut self,
        run_id: &str,
        agent_name: String,
        status: ChildStatus,
        detail: String,
        update: &mut RunUpdate,
    ) {
        let child = ChildRun {
            run_id: run_id.into(),
            agent_name,
            status,
            detail,
        };
        let index = if let Some(index) = self
            .children
            .iter()
            .position(|child| child.run_id == run_id)
        {
            self.children[index] = child;
            index
        } else {
            self.children.push(child);
            self.children.len() - 1
        };
        update.progress = Some(RunProgress::Child(index));
    }
}

pub(super) fn presentation_title(presentation: &ToolPresentation) -> &str {
    presentation
        .bot_asks
        .last()
        .map_or(presentation.title.as_str(), |ask| ask.lead())
}

fn accepts_question(previous: Option<&PendingQuestion>, incoming: &PendingQuestion) -> bool {
    previous.is_none_or(|previous| {
        previous.same_definition(incoming)
            && (previous.status == QuestionStatus::Pending || previous.status == incoming.status)
    })
}

fn merge_tool_metadata(
    tool: &mut ToolCall,
    chat_id: i64,
    name: &str,
    target: &Option<String>,
    presentation_json: &Option<String>,
) -> Option<ToolPresentation> {
    tool.name = name.into();
    if target.is_some() {
        tool.target = target.clone();
    }
    let scoped = |question: &PendingQuestion| {
        question.chat_id == chat_id && question.tool_call_id == tool.id
    };
    let previous = tool
        .presentation_json
        .as_deref()
        .and_then(|raw| crate::presentation::tools::decode_presentation(raw).ok())
        .and_then(|presentation| presentation.question)
        .filter(scoped);
    if let Some(raw) = presentation_json {
        match decode_presentation(raw) {
            Ok(mut incoming) => {
                let keep_question = match &incoming.question {
                    Some(question) => {
                        !scoped(question) || !accepts_question(previous.as_ref(), question)
                    }
                    None => previous.is_some(),
                };
                if keep_question {
                    incoming.question = previous;
                    if let Ok(merged) = serde_json::to_string(&incoming) {
                        tool.presentation_json = Some(merged);
                    }
                } else {
                    tool.presentation_json = Some(raw.clone());
                }
            }
            // An unreadable envelope must not hide the question we already know.
            Err(_) if previous.is_none() => tool.presentation_json = Some(raw.clone()),
            Err(_) => {}
        }
    }
    let presentation = tool
        .presentation_json
        .as_deref()
        .and_then(|raw| decode_presentation(raw).ok());
    tool.title = presentation
        .as_ref()
        .map(presentation_title)
        .filter(|title| !title.trim().is_empty())
        .map_or_else(|| name.replace('_', " "), str::to_owned);
    presentation
}

#[cfg(test)]
mod tests;

/// True for an admission update that supplies an existing spawn card's worker link.
pub fn worker_start_refresh(name: &str, presentation: Option<&str>) -> bool {
    name == "subagent_start"
        && presentation
            .and_then(|raw| crate::presentation::tools::decode_presentation(raw).ok())
            .is_some_and(|view| {
                matches!(
                    view.project_details,
                    Some(kanto_contracts::tools::project::ProjectToolDetails::StartedWorker { .. })
                )
            })
}
