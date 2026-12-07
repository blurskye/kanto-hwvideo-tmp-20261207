//! JavaScript uses the ordinary tool executor, hooks and durable inner events.
tokio::task_local! { static INNER: (); }
pub(crate) fn inner() -> bool {
    INNER.try_with(|_| ()).is_ok()
}
#[cfg(test)]
mod tests;
use crate::credentials::store::CredentialStore;
use crate::resources::RuntimeHandles;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::Database;
use crate::tools::dispatch::{self, authorize};
use crate::tools::invocation;
use crate::tools::presentation::{failed, missing};
use anyhow::ensure;
use kanto_contracts::configuration::Codemode;
use kanto_contracts::providers::wire::{ToolCall, ToolDefinition};
use kanto_contracts::runs::{AgentEvent, RunLifecycleState, ToolOutcome};
use kanto_contracts::tools::ProjectToolResult;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::{
    sync::{
        atomic::{AtomicUsize, Ordering},
        Mutex,
    },
    time::{Duration, Instant},
};

pub(super) const MAX_TIMEOUT_SECONDS: u64 = 3600;
const MAX_CALL_SUMMARY_BYTES: usize = 256 * 1024;

#[derive(Serialize, Deserialize)]
struct Audit<Code, Model, Calls> {
    version: u8,
    code: Code,
    timeout_seconds: u64,
    model: Model,
    calls: Calls,
    #[serde(default)]
    omitted_calls: usize,
    #[serde(default)]
    todos_written: bool,
}

pub(crate) fn inference_output(output: &str) -> Option<String> {
    use serde::de::IgnoredAny;
    let audit: Audit<IgnoredAny, Value, IgnoredAny> = serde_json::from_str(output).ok()?;
    (audit.version == 1).then(|| match audit.model.get("text").and_then(Value::as_str) {
        Some(text) => text.to_owned(),
        None => audit.model.to_string(),
    })
}

pub(crate) fn saved_todos(tool: &str, output: &str, outcome: ToolOutcome) -> bool {
    use serde::de::IgnoredAny;
    match tool {
        "todo_write" => outcome == ToolOutcome::Success,
        "exec" => serde_json::from_str::<Audit<IgnoredAny, IgnoredAny, IgnoredAny>>(output)
            .is_ok_and(|audit| audit.version == 1 && audit.todos_written),
        _ => false,
    }
}

#[derive(Default)]
struct CallSummary {
    calls: Vec<Value>,
    bytes: usize,
    count: usize,
    failed: usize,
    todos_written: bool,
}

impl CallSummary {
    fn push(&mut self, call: Value, ok: bool, todo_saved: bool) -> anyhow::Result<()> {
        self.count += 1;
        self.failed += usize::from(!ok);
        self.todos_written |= todo_saved;
        let bytes = serde_json::to_vec(&call)?.len() + 1;
        if self.bytes + bytes <= MAX_CALL_SUMMARY_BYTES {
            self.bytes += bytes;
            self.calls.push(call);
        }
        Ok(())
    }
}

/// Keep the script and its model result, dropping excess entries in the call index.
/// Individual call results are recorded separately as run events.
#[cfg(target_os = "linux")]
pub(crate) fn trim_audit(output: &str, limit: usize) -> Option<String> {
    let mut audit: Audit<String, Value, Vec<Value>> = serde_json::from_str(output).ok()?;
    if audit.version != 1 {
        return None;
    }
    let calls = std::mem::take(&mut audit.calls);
    let total = audit.omitted_calls + calls.len();
    audit.omitted_calls = total;
    let mut remaining = limit.checked_sub(serde_json::to_vec(&audit).ok()?.len())?;
    for call in calls {
        let comma = if audit.calls.is_empty() { 0 } else { 1 };
        let bytes = serde_json::to_vec(&call).ok()?.len() + comma;
        if bytes > remaining {
            break;
        }
        remaining -= bytes;
        audit.calls.push(call);
    }
    audit.omitted_calls = total - audit.calls.len();
    let output = serde_json::to_string(&audit).ok()?;
    (output.len() <= limit).then_some(output)
}

// Terminal/cancelled/missing runs cannot start new host operations. This monitor
// is only raced against interpreter work and explicitly droppable read tools.
async fn wait_for_stop(
    database: &Database,
    run_id: &str,
    handles: &RuntimeHandles,
    deadline: &crate::codemode::Deadline,
) -> anyhow::Result<()> {
    loop {
        if deadline.expired()
            || handles.lifecycle.is_stopping()
            || crate::runs::lifecycle::status(database, run_id).await?
                != Some(RunLifecycleState::Running)
        {
            return Ok(());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

fn require_script_time(deadline: &crate::codemode::Deadline) -> anyhow::Result<()> {
    ensure!(
        !deadline.expired(),
        "Script deadline expired; no new operation started."
    );
    Ok(())
}

fn script_authority(
    deadline: impl Into<crate::codemode::Deadline>,
) -> crate::projects::effect::LiveAuthority {
    let deadline = deadline.into();
    let inherited = crate::tools::dispatch::current_effect_authority();
    std::sync::Arc::new(move || {
        let inherited = inherited.clone();
        let deadline = deadline.clone();
        Box::pin(async move {
            loop {
                deadline.wait_to_dispatch().await?;
                if let Some(check) = &inherited {
                    check().await?;
                }
                ensure!(
                    !deadline.expired(),
                    "Script stopped; no new operation started."
                );
                if !deadline.paused() {
                    return Ok(());
                }
            }
        })
    })
}

pub async fn execute(
    database: &Database,
    data_dir: &Path,
    credential_store: &CredentialStore,
    credentials: &crate::credentials::CredentialCustody,
    handles: &RuntimeHandles,
    request: &AdmittedRunRequest,
    chat_id: i64,
    run_id: &str,
    depth: i64,
    call: &ToolCall,
    budget: &AtomicUsize,
    declared: &[ToolDefinition],
) -> ProjectToolResult {
    if let Err(error) = authorize(database, request, chat_id).await {
        return failed(error.to_string());
    }
    if crate::tools::codemode::scripting(request) == Codemode::Off {
        return failed("Scripting is off or unavailable for this run.");
    }
    if let Err(error) =
        crate::policy::access::require_bound(database, request, run_id, chat_id).await
    {
        return failed(error.to_string());
    }
    if let Err(error) = crate::tools::dispatch::late_effect_authority(
        database, handles, request, run_id, chat_id, call,
    )()
    .await
    {
        return crate::tools::presentation::failed_with_error(error);
    }
    let Some(args) = call.arguments.as_object() else {
        return failed("Script arguments must be an object.");
    };
    let Some(code) = args.get("code").and_then(Value::as_str) else {
        return missing("code");
    };
    if args
        .keys()
        .any(|key| key != "code" && key != "timeout_seconds")
    {
        return failed("JavaScript accepts code and optional timeout_seconds.");
    }
    let script = match crate::codemode::Script::parse(code) {
        Ok(script) => script,
        Err(error) => return failed(error.to_string()),
    };
    let timeout = match args.get("timeout_seconds") {
        None => 1200,
        Some(value) => match value
            .as_u64()
            .filter(|v| (1..=MAX_TIMEOUT_SECONDS).contains(v))
        {
            Some(v) => v,
            None => {
                return failed(format!(
                    "timeout_seconds must be an integer from 1 to {MAX_TIMEOUT_SECONDS}."
                ));
            }
        },
    };
    let deadline =
        crate::codemode::Deadline::from(tokio::time::Instant::now() + Duration::from_secs(timeout));
    // Scripts discover tools with tools.search. Each call keeps normal access checks.
    let mut callable = declared.to_vec();
    match crate::tools::registry::declared_tools(
        database,
        credentials,
        &handles.provider_operations,
        request,
    )
    .await
    {
        Ok(set) => callable.extend(
            set.callable()
                .into_iter()
                .filter(|tool| !declared.iter().any(|t| t.name == tool.name)),
        ),
        Err(error) => return failed(error.to_string()),
    }
    // A command can create a job after this catalog is built.
    for tool in crate::tools::registry::job_tools(request) {
        if !callable.iter().any(|existing| existing.name == tool.name) {
            callable.push(tool);
        }
    }
    let allowed: Vec<String> = callable
        .iter()
        .filter(|t| t.name != "exec")
        .map(|t| t.name.clone())
        .collect();
    let audit = Mutex::new(CallSummary::default());
    let result = crate::codemode::run(
        script,
        &allowed,
        deadline.clone(),
        |name, arguments| {
            let deadline = deadline.clone();
            let audit = &audit;
            let callable = &callable;
            // Keep the nested dispatch state out of the script driver future.
            Box::pin(async move {
                let index = budget
                    .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                        (n < 2048).then(|| n + 1)
                    })
                    .map_err(|_| anyhow::anyhow!("Script run budget exhausted (2048 tool calls)"))?;
                ensure!(
                    name != "exec" && callable.iter().any(|t| t.name == name),
                    "Tool not available: {name}"
                );
                ensure!(!deadline.expired(), "Script deadline expired; no new operation started.");
                ensure!(
                    crate::runs::lifecycle::status(database, run_id).await? == Some(RunLifecycleState::Running),
                    "Script run stopped; no new operation started."
                );
                let nested = ToolCall {
                    id: format!("{}:js:{index}", call.id),
                    name,
                    arguments,
                };
                let hooks = crate::hooks::native::captured(database, handles, request, run_id).await?;
                let permit = invocation::before_tool_permit(hooks.as_ref(), run_id, &nested).await?;
                authorize(database, request, chat_id).await?;
                let (mut presentation, _) =
                    invocation::start_presentation(database, credentials, request, &nested).await?;
                presentation.parent_call_id = Some(call.id.clone());
                presentation.script_method = crate::tools::namespaces::script_name(&nested.name);
                let event = AgentEvent::ToolStarted {
                    call_id: nested.id.clone(),
                    name: nested.name.clone(),
                    target: presentation.target.clone(),
                    presentation_json: Some(serde_json::to_string(&presentation)?),
                };
                crate::runs::events::append_event(database, run_id, &event).await?;
                let started = Instant::now();
                // Recheck after preview/persistence awaits, before a new effect starts.
                let stopped = deadline.expired()
                    || handles.lifecycle.is_stopping()
                    || crate::runs::lifecycle::status(database, run_id).await? != Some(RunLifecycleState::Running);
                let site = invocation::ToolSite {
                    database,
                    data_dir,
                    credential_store,
                    credentials,
                    handles,
                    request,
                    run_id,
                    depth,
                    script_calls: budget,
                    declared: callable,
                    web_fetch_addresses: crate::tools::web_fetch::public_only,
                    tool_run: invocation::current_tool_run().unwrap_or(invocation::ToolRun {
                        model_turn: None,
                        caller: None,
                        dispatched: false,
                    }),
                };
                let result = if stopped {
                    failed("Run stopped before this operation started.")
                } else {
                    let operation = invocation::run_settled_with_stop(
                        &site, &nested, permit, true, wait_for_stop(database, run_id, handles, &deadline),
                    );
                    let stop = deadline.clone();
                    let operation = INNER.scope((), dispatch::scope_effect(script_authority(deadline.clone()), operation));
                    match dispatch::scope_stop_check(move || require_script_time(&stop), operation).await? {
                        crate::execution::ToolCompletion::Settled(result) => result,
                        crate::execution::ToolCompletion::Cancelled => failed("Read cancelled or timed out; no result was returned."),
                    }
                };
                let duration_ms = invocation::elapsed_ms(started);
                let oversized = result.output.len() > 1024 * 1024;
                let output = if oversized {
                    format!(
                        "Tool returned {} bytes; output exceeded the 1 MiB script boundary and was not passed to the program. The tool's actual outcome was {}.",
                        result.output.len(),
                        if result.ok { "successful" } else { "failed" }
                    )
                } else {
                    result.output.clone()
                };
                invocation::finish_presentation(
                    database, credentials, request, run_id, &nested, &mut presentation, &result, duration_ms,
                )
                .await?;
                // No matching provider call for nested tools, but their full inspection
                // output still goes through the common result writer.
                let outcome = invocation::outcome(request, &nested, &result);
                let persisted = crate::runs::events::record_tool_result(
                    database, run_id, chat_id, &nested, &result, &result.output, &presentation, outcome, duration_ms,
                )
                .await;
                let arguments = serde_json::to_string(&presentation.arguments)?;
                let todo_saved = persisted.is_ok() && nested.name == "todo_write" && outcome == ToolOutcome::Success;
                audit.lock().map_err(|_| anyhow::anyhow!("Script history unavailable"))?.push(
                    json!({
                        "call_id": nested.id, "name": nested.name, "method": presentation.script_method,
                        "target": presentation.target, "ok": result.ok, "duration_ms": duration_ms,
                        "outcome": outcome,
                        "arguments_preview": arguments.chars().take(1024).collect::<String>(),
                        "arguments_omitted": arguments.chars().count() > 1024,
                        "output_preview": output.chars().take(2048).collect::<String>(),
                        "output_omitted": oversized || output.chars().count() > 2048,
                        "output_bytes": result.output.len(), "event_recorded": persisted.is_ok(),
                        "details": "Full available output is in the chat transcript and durable run tool event when event_recorded is true."
                    }),
                    result.ok,
                    todo_saved,
                )?;
                persisted.map_err(|_| crate::codemode::Unsettled)?;
                if !invocation::is_project_effect(&nested) {
                    if let Some(hooks) = &hooks {
                        if hooks.observe(crate::hooks::native::after_tool_event(run_id, &nested, outcome)).await.is_err() {
                            tracing::warn!(run_id, "After-tool observation is unconfirmed; original tool result remains committed.");
                        }
                    }
                }
                ensure!(!oversized, "{output}");
                ensure!(result.ok, "{output}");
                Ok(output)
            })
        },
        wait_for_stop(database, run_id, handles, &deadline),
    )
    .await;
    let summary = match audit.into_inner() {
        Ok(summary) => summary,
        Err(_) => return failed("Script history unavailable."),
    };
    let (ok, model) = match result {
        Ok(output) => (
            true,
            json!({"text":crate::codemode::text(output),"host_calls":summary.count,"failed_calls":summary.failed}),
        ),
        Err(error) => (
            false,
            json!({"error":format!("{error:#}").chars().take(4096).collect::<String>(),"host_calls":summary.count,"failed_calls":summary.failed,"completed_work_retained":true}),
        ),
    };
    match serde_json::to_string(&Audit {
        version: 1,
        code,
        timeout_seconds: timeout,
        model,
        omitted_calls: summary.count - summary.calls.len(),
        calls: summary.calls,
        todos_written: summary.todos_written,
    }) {
        Ok(output) => ProjectToolResult {
            ok,
            output,
            sources: None,
            project_details: None,
        },
        Err(_) => failed("Script history could not be serialized."),
    }
}
