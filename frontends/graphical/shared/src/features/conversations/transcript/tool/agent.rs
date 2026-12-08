//! Wide row for a `subagent_start` call, opening
//! the agent in the Subagents panel.
use crate::features::conversations::state::{ToolCallDisplay, ToolStatus};
use crate::features::conversations::subagent_bar::AgentLead;
use crate::features::tool_message::{parse_tool_presentation, tool_status_label};
use crate::models::AppState;
use crate::primitives::controls::{Button, Div};
use dioxus::prelude::*;

use kanto_client::connection::{ClientError, RuntimeConnection};
use kanto_contracts::runs::workers::Worker;
use kanto_frontend_shared::{
    conversations::run_projection::{child_run_label, UNKNOWN_CHILD_NAME},
    presentation::tool_views::{self, clock, SpawnedAgent as Spawn},
};

#[derive(Clone, Copy)]
struct Workers(Signal<Option<(crate::features::run_view::Source, Vec<Worker>)>>);

/// One worker-tree read for the transcript, refreshed by the existing run events.
pub(in super::super) fn provide_workers(app: Signal<AppState>, has_calls: bool) {
    let enabled = use_memo(use_reactive!(|has_calls| has_calls));
    let live = try_consume_context::<crate::features::attention::Live>();
    let mut workers = use_signal(|| None);
    use_context_provider(|| Workers(workers));
    use_resource(move || {
        let enabled = enabled();
        if let Some(live) = live {
            let _ = (live.runs)();
        }
        let _ = app.read().chat.attachment_epoch;
        let source = crate::features::run_view::capture(app);
        async move {
            if !enabled || source.chat_id <= 0 {
                return;
            }
            let result = async {
                source.revalidate().await?;
                let tree = source.endpoint()?.workers(source.chat_id).await?;
                source.revalidate().await?;
                Ok::<_, ClientError>(tree.workers)
            }
            .await;
            if source.current() {
                match result {
                    Ok(tree) => workers.set(Some((source, tree))),
                    Err(ClientError::Unauthorized | ClientError::Forbidden) => workers.set(None),
                    Err(_) => {}
                }
            }
        }
    });
}

fn worker_label(app: Signal<AppState>, spawn: &Spawn) -> (String, bool) {
    let workers = try_consume_context::<Workers>();
    let workers = workers.as_ref().map(|Workers(workers)| workers.read());
    let worker = workers
        .as_deref()
        .and_then(Option::as_ref)
        .filter(|(source, _)| source.current())
        .and_then(|(_, workers)| crate::features::workspace::spawned_worker(spawn, workers));
    let state = app.read();
    let name = worker
        .map(|worker| worker.name.as_str())
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            state
                .agents
                .items
                .iter()
                .find(|agent| agent.id == spawn.agent)
                .map(|agent| agent.name.as_str())
        })
        .unwrap_or(UNKNOWN_CHILD_NAME);
    let task = worker.map_or(spawn.task.as_str(), |worker| worker.assignment.as_str());
    let first = task
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or_default();
    let purpose = first
        .split_once(". ")
        .map_or(first, |(sentence, _)| sentence);
    let mut short: String = purpose.chars().take(90).collect();
    if purpose.chars().count() > 90 {
        short.push('…');
    }
    let label = child_run_label(Some(name), Some(&short));
    (
        label,
        worker.is_some_and(|worker| worker.status.is_active()),
    )
}

#[component]
pub(super) fn SpawnedAgent(tool: ToolCallDisplay, minimal: bool) -> Element {
    let app = use_context::<Signal<AppState>>();
    let spawn = tool_views::spawned_agent(&tool);
    let (label, active) = worker_label(app, &spawn);
    let agent = spawn.agent.clone();
    let presentation = parse_tool_presentation(&tool);
    let running = active || tool.status.is_running();
    let failed = matches!(
        tool.status,
        ToolStatus::Failed | ToolStatus::Interrupted | ToolStatus::Cancelled | ToolStatus::Unknown
    );
    let status = tool_status_label(tool.status);
    let elapsed = tool
        .duration_ms
        .or_else(|| presentation.as_ref().and_then(|p| p.duration_ms))
        .map(clock);
    // An agent that never started has nothing to open; the row says why instead.
    let openable = spawn.run_id.is_some() || (!failed && !agent.is_empty());
    let note = (failed && !tool.details.trim().is_empty()).then(|| {
        tool.details
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default()
            .to_owned()
    });
    let summary = format!("{label}, {status}");
    rsx! {
        article { class: if minimal { "tool transcript-tool work-card minimal" } else { "tool transcript-tool work-card" }, aria_label: "{summary}", "data-agent-working": running.to_string(),
            if openable {
                Button { class: "tool-head spawned-agent-open", title: "Open this agent’s conversation in the workspace",
                    onclick: move |_| crate::features::workspace::open_subagent(app, spawn.clone()),
                    Face { label, minimal, running, failed, status, elapsed, openable }
                }
            } else {
                Div { class: "tool-head", Face { label, minimal, running, failed, status, elapsed, openable } }
            }
            if let Some(note) = note { p { class: "work-note", "{note}" } }
        }
    }
}

#[component]
fn Face(
    label: String,
    minimal: bool,
    running: bool,
    failed: bool,
    status: &'static str,
    elapsed: Option<String>,
    openable: bool,
) -> Element {
    rsx! {
        AgentLead { working: running }
        span { class: "tool-summary", title: "{label}",
            if let Some((role, task)) = label.split_once(" · ") {
                span { class: "agent-transcript-role", "{role}" }
                span { class: "tool-dim", " · {task}" }
            } else { span { class: "agent-transcript-role", "{label}" } }
        }
        if failed { span { class: "tool-status tool-failed", "{status}" } }
        if !minimal { if let Some(elapsed) = elapsed { span { class: "tool-duration", "{elapsed}" } } }
        if openable { span { class: "tool-open", aria_hidden: "true" } }
    }
}
