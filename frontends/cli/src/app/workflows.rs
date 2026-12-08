//! `kanto workflows` through the selected daemon.
use crate::{cli::WorkflowCommand, connection::Session};
use anyhow::Context;
use kanto_client::{
    connection::ClientError, tasks::TaskControlConnection, workflows::WorkflowsConnection,
};
use kanto_contracts::{
    runs::{access::AccessScope, AgentChatIntent, AgentRunMode},
    tasks::{SubmitTask, TaskLimits},
    workflows::{
        Definition, Reference, SaveWorkflow, StartWorkflow, WorkflowRunCursor, WorkflowRunSummary,
        WorkflowRunView,
    },
};
use std::{
    io::{Read, Write},
    path::Path,
};

/// Definitions and args are small JSON documents; the daemon enforces its own bounds.
const MAX_JSON_BYTES: u64 = 512 * 1024;

pub(super) async fn run(
    session: &Session,
    command: WorkflowCommand,
    access: Option<AccessScope>,
    input: &mut impl Read,
    output: &mut impl Write,
    error: &mut impl Write,
) -> anyhow::Result<()> {
    let connection = session.connection();
    match command {
        WorkflowCommand::List { after } => {
            let page = connection.list_workflow_definitions(after).await?;
            for view in &page.workflows {
                let retired = if view.retired { " · retired" } else { "" };
                writeln!(
                    output,
                    "{} · revision {} · {}{retired}",
                    super::run_output::one_line(&view.reference.id, usize::MAX),
                    view.reference.revision,
                    super::run_output::one_line(&view.definition.title, usize::MAX)
                )?;
            }
            if let Some(next) = page.next_after {
                writeln!(output, "more: kanto workflows list --after {next}")?;
            }
        }
        WorkflowCommand::Load { id, revision } => {
            let view = connection
                .load_workflow_definition(Reference { id, revision })
                .await?;
            print_json(output, &view)?;
        }
        WorkflowCommand::Save {
            id,
            expected_revision,
            file,
        } => {
            let definition: Definition = read_json(&file, input)?;
            let next = expected_revision.saturating_add(1);
            let saved = connection
                .save_workflow_definition(SaveWorkflow {
                    id: id.clone(),
                    expected_revision,
                    definition,
                })
                .await
                .map_err(|error| {
                    uncertain(
                        error,
                        &format!("run `kanto workflows load {id} --revision {next}` to see whether it saved"),
                    )
                })?;
            writeln!(
                output,
                "saved {} revision {}",
                saved.reference.id, saved.reference.revision
            )?;
        }
        WorkflowCommand::Retire { id, revision } => {
            let retired = connection
                .retire_workflow_definition(Reference {
                    id: id.clone(),
                    revision,
                })
                .await
                .map_err(|error| {
                    uncertain(
                        error,
                        &format!("run `kanto workflows load {id} --revision {revision}` to see whether it was removed"),
                    )
                })?;
            writeln!(
                output,
                "retired {} revision {}",
                retired.reference.id, retired.reference.revision
            )?;
        }
        WorkflowCommand::Start {
            id,
            revision,
            operation_id,
            args_file,
            objective,
            criteria,
            model_attempts,
            tool_calls,
            parallel_workers,
            elapsed_seconds,
        } => {
            let access = access.context(
                "Choose --access readonly, workspace-write, auto-review or full-access.",
            )?;
            let args: serde_json::Value = read_json(&args_file, input)?;
            anyhow::ensure!(args.is_object(), "Workflow args must be a JSON object.");
            // An omitted identity is issued once, printed before submission, and never
            // replaced by this command: a lost reply is reconciled with the printed value.
            let operation_id = match operation_id {
                Some(id) => id,
                None => {
                    let issued = connection.task_operation_id().await?;
                    writeln!(
                        error,
                        "operation id {issued} (rerun with --operation-id {issued} if the reply is lost)"
                    )?;
                    issued
                }
            };
            let request = StartWorkflow {
                reference: Reference { id, revision },
                args,
                task: SubmitTask {
                    operation_id: operation_id.clone(),
                    request: AgentChatIntent {
                        codemode: None,
                        model_selection: None,
                        project_directory_id: session.context().project_directory_id.clone(),
                        preferred_account_id: None,
                        chat_id: 0,
                        bot_id: None,
                        mode: AgentRunMode::Build,
                        access_scope: access,
                        prompt: objective,
                        agent_id: None,
                        preferred_provider_id: None,
                        preferred_model_id: None,
                        thinking_variant: None,
                        speed_variant: None,
                        attachment_ids: Vec::new(),
                        worktree: None,
                    },
                    acceptance_criteria: criteria,
                    limits: TaskLimits {
                        model_attempts,
                        tool_calls,
                        parallel_workers,
                        elapsed_seconds,
                    },
                },
            };
            let handle = connection.start_workflow(request).await.map_err(|error| {
                uncertain(
                    error,
                    &format!("rerun this identical command with the same --operation-id {operation_id}; it won't start a second run"),
                )
            })?;
            writeln!(
                output,
                "task {} · chat {} · run {}",
                handle.task_id, handle.chat_id, handle.run_id
            )?;
        }
        WorkflowCommand::Runs { before } => {
            let before = before.as_deref().map(parse_cursor).transpose()?;
            let page = connection.list_workflow_runs(before).await?;
            for run in &page.runs {
                print_run(output, run)?;
            }
            if let Some(next) = page.next_before {
                writeln!(
                    output,
                    "more: kanto workflows runs --before {}:{}",
                    next.created_at, next.run_id
                )?;
            }
        }
        WorkflowCommand::Inspect { run } => {
            let view = connection.inspect_workflow_run(run).await?;
            print_json(output, &view)?;
        }
        command @ (WorkflowCommand::Pause { .. } | WorkflowCommand::Resume { .. }) => {
            let (run, paused) = match command {
                WorkflowCommand::Pause { run } => (run, true),
                WorkflowCommand::Resume { run } => (run, false),
                _ => unreachable!(),
            };
            let view = connection
                .pause_workflow_run(run.clone(), paused)
                .await
                .map_err(|error| {
                    uncertain(
                        error,
                        &format!("run `kanto workflows inspect {run}` before retrying"),
                    )
                })?;
            print_state(output, &view)?;
        }
        WorkflowCommand::Stop { run } => {
            let view = connection
                .stop_workflow_run(run.clone())
                .await
                .map_err(|error| {
                    uncertain(
                        error,
                        &format!(
                            "run `kanto workflows inspect {run}`; the stop may still be finishing"
                        ),
                    )
                })?;
            print_state(output, &view)?;
        }
    }
    Ok(())
}

fn print_json(output: &mut impl Write, value: &impl serde::Serialize) -> anyhow::Result<()> {
    writeln!(output, "{}", serde_json::to_string_pretty(value)?)?;
    Ok(())
}

fn print_run(output: &mut impl Write, run: &WorkflowRunSummary) -> anyhow::Result<()> {
    let paused = if run.paused { " · paused" } else { "" };
    writeln!(
        output,
        "{} · {}{paused} · chat {} · {} ({} r{}) · created {}",
        run.run_id,
        run.status.as_str(),
        run.chat_id,
        super::run_output::one_line(&run.title, usize::MAX),
        super::run_output::one_line(&run.reference.id, usize::MAX),
        run.reference.revision,
        run.created_at
    )?;
    Ok(())
}

fn print_state(output: &mut impl Write, run: &WorkflowRunView) -> anyhow::Result<()> {
    let paused = if run.paused { " · paused" } else { "" };
    writeln!(
        output,
        "run {} · {}{paused}",
        run.run_id,
        run.status.as_str()
    )?;
    Ok(())
}

/// Reads a bounded JSON document from `path`, or from the input stream for `-`.
fn read_json<T: serde::de::DeserializeOwned>(
    path: &Path,
    input: &mut impl Read,
) -> anyhow::Result<T> {
    let mut bytes = Vec::new();
    if path == Path::new("-") {
        input
            .by_ref()
            .take(MAX_JSON_BYTES + 1)
            .read_to_end(&mut bytes)?;
    } else {
        kanto_platform::native_files::open_regular_file(path)
            .with_context(|| format!("Open {}", path.display()))?
            .take(MAX_JSON_BYTES + 1)
            .read_to_end(&mut bytes)?;
    }
    anyhow::ensure!(
        (bytes.len() as u64) <= MAX_JSON_BYTES,
        "JSON input is larger than 512 KiB."
    );
    serde_json::from_slice(&bytes).context("Input is not the JSON this command expects.")
}

/// Accepts the `CREATED_AT:RUN_ID` cursor printed after a runs page.
fn parse_cursor(value: &str) -> anyhow::Result<WorkflowRunCursor> {
    let (created_at, run_id) = value
        .split_once(':')
        .context("Use the cursor printed after a runs page: CREATED_AT:RUN_ID.")?;
    Ok(WorkflowRunCursor {
        created_at: created_at
            .parse::<i64>()
            .context("Cursor CREATED_AT must be whole seconds.")?,
        run_id: run_id.to_owned(),
    })
}

/// A request that got no definite answer may still have been accepted, so the
/// message names the command that reconciles it. Refusals are reported as they are.
fn uncertain(error: ClientError, reconcile: &str) -> anyhow::Error {
    if matches!(
        error,
        ClientError::Offline | ClientError::InvalidResponse | ClientError::ResponseTooLarge
    ) {
        anyhow::anyhow!("{error} Couldn't confirm it; {reconcile}.")
    } else {
        error.into()
    }
}
