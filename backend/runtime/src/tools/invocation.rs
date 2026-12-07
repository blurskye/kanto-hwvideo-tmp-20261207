//! The shared steps of one accepted tool call for native and MCP origins: the
//! before-tool gate, the engine caller that workers inherit, orchestrator dispatch,
//! cancellation settlement and presentation completion. Each origin keeps its own
//! transcript, persistence and authority scopes around these steps.
use crate::credentials::scrub::Scrubber;
use crate::credentials::store::CredentialStore;
use crate::credentials::CredentialCustody;
use crate::execution::{settle_tool, ToolCompletion};
use crate::hooks::native::{NativeEffectPermit, NativeHooks};
use crate::identity::caller::AuthenticatedCaller;
use crate::resources::RuntimeHandles;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::queries::runs::questions;
use crate::storage::db::Database;
use crate::tools::orchestrator;
use crate::tools::presentation::failed;
use kanto_contracts::hooks::HookEventKind;
use kanto_contracts::providers::wire::{ToolCall, ToolDefinition};
use kanto_contracts::runs::ToolOutcome;
use kanto_contracts::tools::{
    project::{ProjectToolDetails, ToolRefusal},
    ProjectToolResult, ToolPresentation,
};
use std::path::Path;
use std::sync::atomic::AtomicUsize;
use std::time::Instant;

/// Where one tool call runs. Each origin fills it from the owners it already
/// holds, so the shared steps read the same inputs for native and MCP calls.
pub(crate) struct ToolSite<'a> {
    pub(crate) database: &'a Database,
    pub(crate) data_dir: &'a Path,
    pub(crate) credential_store: &'a CredentialStore,
    pub(crate) credentials: &'a CredentialCustody,
    pub(crate) handles: &'a RuntimeHandles,
    pub(crate) request: &'a AdmittedRunRequest,
    pub(crate) run_id: &'a str,
    pub(crate) depth: i64,
    pub(crate) script_calls: &'a AtomicUsize,
    pub(crate) declared: &'a [ToolDefinition],
    pub(crate) web_fetch_addresses: fn(std::net::IpAddr) -> bool,
    pub(crate) tool_run: ToolRun,
}

/// The run a tool call belongs to. Its workers inherit the caller that may register
/// their engine route and whether the runtime started that run, which `dispatched` records.
#[derive(Clone)]
pub(crate) struct ToolRun {
    pub(crate) model_turn: Option<usize>,
    pub(crate) caller: Option<AuthenticatedCaller>,
    pub(crate) dispatched: bool,
}
tokio::task_local! { static TOOL_RUN: ToolRun; }

/// The run of the tool call this task is executing, when a tool started the current run.
pub(crate) fn current_tool_run() -> Option<ToolRun> {
    TOOL_RUN.try_with(Clone::clone).ok()
}

/// Project file edits and project commands. Their owner gates the exact target before
/// the project lease. A rename is a file edit too, so its file owner emits the file hooks.
pub(crate) fn is_project_effect(call: &ToolCall) -> bool {
    matches!(
        call.name.as_str(),
        "file_patch" | "file_write" | "command_run"
    ) || crate::policy::access::is_rename(call)
}

/// Only calls known not to target a project file can skip a targetless file gate.
pub(crate) fn has_no_file_target(call: &ToolCall) -> bool {
    matches!(
        call.name.as_str(),
        "ask_user"
            | "show"
            | "todo_write"
            | "tool_search"
            | "list_projects"
            | "subagent_list"
            | "subagent_stop"
            | "subagent_message"
            | "propose_plan"
    )
}

/// The BeforeTool permit for a call that is not a project effect. A saved gate that
/// observes the tool must pass before the call starts; a failed required gate stops it.
pub(crate) async fn before_tool_permit(
    hooks: Option<&NativeHooks>,
    run_id: &str,
    call: &ToolCall,
) -> anyhow::Result<Option<NativeEffectPermit>> {
    if is_project_effect(call) {
        return Ok(None);
    }
    match hooks {
        Some(hooks) if hooks.observes_tool(&call.name) => Ok(Some(
            hooks
                .gate(crate::hooks::native::fingerprint_event(
                    crate::hooks::native::event(
                        run_id,
                        HookEventKind::BeforeTool,
                        &call.id,
                        Some(&call.name),
                        None,
                        None,
                        has_no_file_target(call),
                        None,
                    ),
                    call,
                )?)
                .await?,
        )),
        _ => Ok(None),
    }
}

/// Runs an accepted call under its permit, through the run's engine caller and the
/// orchestrator. The cancellation policy decides whether an interrupted call is
/// dropped or settled first.
pub(crate) async fn run_settled(
    site: &ToolSite<'_>,
    call: &ToolCall,
    permit: Option<NativeEffectPermit>,
) -> anyhow::Result<ToolCompletion<ProjectToolResult>> {
    run_settled_with_stop(
        site,
        call,
        permit,
        false,
        crate::runs::cancellation::wait_for_cancellation(
            site.database,
            site.run_id,
            &site.handles.lifecycle,
        ),
    )
    .await
}

/// Scripts keep their own deadline and call ids, but use the same dispatch and settlement.
pub(crate) fn run_settled_with_stop<'a>(
    site: &'a ToolSite<'a>,
    call: &'a ToolCall,
    permit: Option<NativeEffectPermit>,
    nested: bool,
    stopped: impl std::future::Future<Output = anyhow::Result<()>> + Send + 'a,
) -> futures_util::future::BoxFuture<'a, anyhow::Result<ToolCompletion<ProjectToolResult>>> {
    Box::pin(async move {
        let cancellation = crate::policy::cancellation_policy(call).await;
        // This is the shared dynamic dispatch boundary. Erase its future as well as
        // boxing it: MCP/hook/cancellation wrappers must not carry every provider's
        // HTTP future through their Send proof or debug poll stack.
        let dispatch: futures_util::future::BoxFuture<'_, ProjectToolResult> = if nested {
            Box::pin(orchestrator::execute_in_store(
                site.database,
                site.data_dir,
                site.credential_store,
                site.credentials,
                site.handles,
                site.request,
                site.request.chat_id(),
                site.run_id,
                site.depth,
                call,
                site.declared,
                site.web_fetch_addresses,
            ))
        } else {
            Box::pin(orchestrator::execute(
                site.database,
                site.data_dir,
                site.credential_store,
                site.credentials,
                site.handles,
                site.request,
                site.request.chat_id(),
                site.run_id,
                site.depth,
                call,
                site.script_calls,
                site.declared,
                site.web_fetch_addresses,
            ))
        };
        let operation = TOOL_RUN.scope(site.tool_run.clone(), dispatch);
        let completion = crate::hooks::native::scope_effect(
            permit,
            settle_tool(cancellation, operation, stopped),
        )
        .await?;
        Ok(match completion {
            ToolCompletion::Settled(result) => {
                // Built-in workflow read tools redact decoded fields before
                // paging and sizing their JSON. Do not rewrite that JSON afterward.
                let paged_workflow = result.ok
                    && matches!(call.name.as_str(), "list_workflows" | "load_workflow")
                    && !site
                        .request
                        .installed_tools
                        .iter()
                        .any(|binding| binding.definition().name == call.name);
                ToolCompletion::Settled(if paged_workflow {
                    result
                } else {
                    finalize_result(site.database, &call.name, result).await
                })
            }
            ToolCompletion::Cancelled => ToolCompletion::Cancelled,
        })
    })
}

/// The ONE place a finished tool result is cleaned before the transcript, the
/// provider replay and the model see it. Every saved credential
/// becomes `[secret NAME]`, including values written to files and read back. If
/// those values cannot be read, the result is withheld instead of shown raw.
async fn finalize_result(
    database: &Database,
    tool_name: &str,
    mut result: ProjectToolResult,
) -> ProjectToolResult {
    let Ok(values) = Scrubber::load(database).await else {
        return withheld_result(result.project_details == Some(ProjectToolDetails::UnknownOutcome));
    };
    if tool_name == "todo_write" && result.ok {
        // The successful output is also the saved list. Redact only its text,
        // not the JSON fields or statuses needed to read and replay it.
        match crate::todos::redact_output(&values, &result.output) {
            Ok(output) => {
                result.output = output;
                result
            }
            Err(_) => failed(WITHHELD_RESULT),
        }
    } else {
        redact_result(&values, result)
    }
}

pub(crate) const WITHHELD_RESULT: &str = "Saved-secret check failed, so this result was withheld.";

fn withheld_result(unknown: bool) -> ProjectToolResult {
    if unknown {
        crate::tools::presentation::unknown(WITHHELD_RESULT)
    } else {
        failed(WITHHELD_RESULT)
    }
}

/// Redact result content without changing typed metadata or runtime identities.
pub(crate) fn redact_result(values: &Scrubber, mut result: ProjectToolResult) -> ProjectToolResult {
    if values.is_empty() {
        return result;
    }
    let redact = |text: &mut String| *text = values.redact_named_output(text);
    if let Some(sources) = &mut result.sources {
        for link in &mut sources.links {
            redact(&mut link.title);
            redact(&mut link.url);
            if let Some(excerpt) = &mut link.excerpt {
                redact(excerpt);
            }
        }
    }
    match &mut result.project_details {
        Some(ProjectToolDetails::Refused {
            refusal: ToolRefusal::Reviewer { reason },
        }) => redact(reason),
        Some(ProjectToolDetails::FileEdits { files, .. }) => {
            for file in files {
                redact(&mut file.path);
                redact(&mut file.before);
                redact(&mut file.after);
            }
        }
        Some(ProjectToolDetails::Attachments { files }) => {
            for file in files {
                redact(&mut file.name);
                redact(&mut file.content_type);
            }
        }
        Some(ProjectToolDetails::Command(outcome)) => {
            // Keep the rendered header and typed outcome in agreement when masking
            // changes stream lengths. Malformed or partial output remains raw.
            if let Some((note, stdout, stderr)) = outcome.rendered_streams(&result.output) {
                let note = values.redact_named_output(note);
                let stdout = values.redact_named_output(stdout);
                let stderr = values.redact_named_output(stderr);
                outcome.stdout_bytes = stdout.len() as u64;
                outcome.stderr_bytes = stderr.len() as u64;
                result.output = outcome.render_streams(&note, &stdout, &stderr);
                return result;
            }
        }
        Some(ProjectToolDetails::Refused {
            refusal: ToolRefusal::BwrapMissing | ToolRefusal::SandboxUnavailable,
        })
        | Some(
            ProjectToolDetails::BlockedByRule
            | ProjectToolDetails::UnknownOutcome
            | ProjectToolDetails::StartedWorker { .. },
        )
        | None => {}
    }
    redact(&mut result.output);
    result
}

/// The outcome recorded for a finished call. An installed external tool may already
/// have acted when it fails, so its failure is unknown rather than a plain failure.
pub(crate) fn outcome(
    request: &AdmittedRunRequest,
    call: &ToolCall,
    result: &ProjectToolResult,
) -> ToolOutcome {
    if result.project_details == Some(ProjectToolDetails::BlockedByRule) {
        return ToolOutcome::BlockedByRule;
    }
    if !result.ok
        && request
            .installed_tools
            .iter()
            .any(|binding| binding.definition().name == call.name && binding.is_external())
    {
        ToolOutcome::Unknown
    } else {
        crate::tools::presentation::outcome(result)
    }
}

/// Prepare the public view before publishing a start. The original call is
/// kept separately for authorization and dispatch.
pub(crate) async fn start_presentation(
    database: &Database,
    _credentials: &CredentialCustody,
    request: &AdmittedRunRequest,
    call: &ToolCall,
) -> anyhow::Result<(ToolPresentation, serde_json::Value)> {
    let values = Scrubber::load(database)
        .await
        .map_err(|_| anyhow::anyhow!("Saved-secret check failed; tool input was withheld."))?;
    anyhow::ensure!(
        !values.contains(&call.id) && !values.contains(&call.name),
        "Tool identity contains a saved secret."
    );
    let mut public_call = call.clone();
    // Clean before the builder truncates command labels or selects a preview.
    values.redact_named_json(&mut public_call.arguments)?;
    let mut presentation = crate::tools::presentation::for_request(&public_call, request).await;
    if !values.is_empty() {
        presentation.title = values.redact_named_output(&presentation.title);
        for text in [
            &mut presentation.target,
            &mut presentation.after,
            &mut presentation.search_query,
        ]
        .into_iter()
        .flatten()
        {
            *text = values.redact_named_output(text);
        }
    }
    Ok((presentation, public_call.arguments))
}

/// Completes a finished call's presentation: its duration, the saved answer of a
/// question tool (`ask_user` and `show` both ask), and the result summary.
pub(crate) async fn finish_presentation(
    database: &Database,
    _credentials: &CredentialCustody,
    _request: &AdmittedRunRequest,
    run_id: &str,
    call: &ToolCall,
    presentation: &mut ToolPresentation,
    result: &ProjectToolResult,
    duration_ms: u64,
) -> anyhow::Result<()> {
    presentation.duration_ms = Some(duration_ms);
    if matches!(call.name.as_str(), "ask_user" | "show") {
        presentation.question = None;
        if let Some(mut question) = questions::for_call(database, run_id, &call.id).await? {
            // Answers are already safe. If we cannot check the prompt text, omit
            // this optional copy without withholding settlement of the tool result.
            if let Ok(values) = Scrubber::load(database).await {
                if !values.is_empty() {
                    let redact = |text: &mut String| *text = values.redact_named_output(text);
                    for item in &mut question.questions {
                        redact(&mut item.question);
                        if let Some(header) = &mut item.header {
                            redact(header);
                        }
                        for option in &mut item.options {
                            redact(&mut option.label);
                            if let Some(description) = &mut option.description {
                                redact(description);
                            }
                        }
                    }
                }
                presentation.question = Some(question);
            }
        }
    }
    crate::tools::presentation::complete_presentation(presentation, result);
    Ok(())
}

/// Milliseconds since `started`, saturated to the `u64` the presentation stores.
pub(crate) fn elapsed_ms(started: Instant) -> u64 {
    started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64
}
