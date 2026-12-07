//! Atomic task, independent conversation, objective and queued attempt admission.
use super::Refused;
use crate::identity::Principal;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::queries::tasks::admission::{self as task_admission, NewTaskExecution};
use crate::storage::unix_timestamp;
use kanto_contracts::{
    runs::AgentRunMode,
    tasks::{SubmitTask, TaskHandle},
};
use sha2::{Digest, Sha256};
mod original_authority;

#[derive(Debug)]
pub struct InvalidInput(pub(crate) String);

impl std::fmt::Display for InvalidInput {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for InvalidInput {}

pub fn validate(input: &SubmitTask) -> anyhow::Result<()> {
    anyhow::ensure!(
        kanto_contracts::operation_id::valid(&input.operation_id),
        Refused("Invalid task operation ID.")
    );
    anyhow::ensure!(
        !input.request.prompt.trim().is_empty() && input.request.prompt.len() <= 8192,
        Refused(
            "Task objective must contain 1–8192 bytes, matching the conversation goal contract."
        )
    );
    anyhow::ensure!(
        input.request.chat_id >= 0,
        Refused("Invalid caller conversation.")
    );
    anyhow::ensure!(
        input.request.mode == AgentRunMode::Build,
        Refused("A task requires an explicit execution request, not planning mode.")
    );
    // Criteria are optional: the objective alone defines the requested work.
    anyhow::ensure!(
        input.acceptance_criteria.len() <= 32
            && input
                .acceptance_criteria
                .iter()
                .all(|s| !s.trim().is_empty() && s.len() <= 4096),
        Refused("Use at most 32 acceptance criteria, each nonempty and up to 4096 bytes.")
    );
    anyhow::ensure!(
        input.limits.model_attempts > 0 && input.limits.elapsed_seconds > 0,
        Refused("Choose positive model-attempt and elapsed-time limits explicitly.")
    );
    Ok(())
}

/// Hash only submitted intent, not caller-forged backend fields or subsequently
/// changing configuration. Attachment ordering and exact pins remain significant.
pub fn intent_hash(input: &SubmitTask) -> anyhow::Result<String> {
    intent_hash_for_workflow(input, None)
}

pub(crate) fn intent_hash_for_workflow(
    input: &SubmitTask,
    workflow: Option<(&kanto_contracts::workflows::Reference, &serde_json::Value)>,
) -> anyhow::Result<String> {
    validate(input).map_err(|error| InvalidInput(error.to_string()))?;
    hash_validated_intent(input, workflow)
}

pub(crate) fn hash_validated_intent(
    input: &SubmitTask,
    workflow: Option<(&kanto_contracts::workflows::Reference, &serde_json::Value)>,
) -> anyhow::Result<String> {
    let r = &input.request;
    crate::runs::admission::validate_intent(r).map_err(InvalidInput)?;
    let bytes = serde_json::to_vec(&(
        r.chat_id,
        &r.bot_id,
        &r.prompt,
        r.mode,
        r.access_scope,
        &r.agent_id,
        &r.project_directory_id,
        &r.preferred_provider_id,
        &r.preferred_model_id,
        &r.preferred_account_id,
        r.thinking_variant,
        r.speed_variant,
        &r.attachment_ids,
        &r.model_selection,
        &input.acceptance_criteria,
        &input.limits,
    ))?;
    let mut hash = Sha256::new();
    hash.update(bytes);
    // Keep the legacy digest for requests that did not specify either choice.
    if r.worktree.is_some() || r.codemode.is_some() {
        hash.update(b"kanto-task-execution-choices-v1");
        hash.update(serde_json::to_vec(&(&r.worktree, r.codemode))?);
    }
    if let Some(workflow) = workflow {
        hash.update(b"kanto-workflow-script-v1");
        hash.update(serde_json::to_vec(&workflow)?);
    }
    Ok(data_encoding::HEXLOWER.encode(&hash.finalize()))
}

/// Accepts a submission with the hash already checked during reconciliation.
/// Current principal, bot and directory access are checked in the writer.
pub(crate) async fn admit(
    context: &crate::runs::coordinator::RunContext<'_>,
    principal: &Principal,
    input: &SubmitTask,
    hash: &str,
    prepared: AdmittedRunRequest,
) -> anyhow::Result<TaskHandle> {
    admit_in(context, principal, input, hash, prepared, None).await
}

/// Only the privately constructed occurrence custody can request scheduled
/// acceptance. Capture is committed with the same ordinary task/run writer.
pub async fn admit_scheduled(
    context: &crate::runs::coordinator::RunContext<'_>,
    principal: &Principal,
    submission: &crate::schedules::admission::ScheduledSubmission,
    prepared: AdmittedRunRequest,
) -> anyhow::Result<TaskHandle> {
    let input = submission.intent();
    let workflow = prepared
        .workflow
        .as_ref()
        .map(crate::workflows::StoredCapture::get)
        .transpose()?;
    let hash = intent_hash_for_workflow(input, workflow.map(|w| (&w.reference, &w.args)))?;
    admit_in(context, principal, input, &hash, prepared, Some(submission)).await
}

async fn admit_in(
    context: &crate::runs::coordinator::RunContext<'_>,
    principal: &Principal,
    input: &SubmitTask,
    hash: &str,
    mut prepared: AdmittedRunRequest,
    schedule: Option<&crate::schedules::admission::ScheduledSubmission>,
) -> anyhow::Result<TaskHandle> {
    let _original_admission =
        original_authority::begin(context, principal, schedule.is_some()).await?;
    let database = context.database;
    anyhow::ensure!(
        principal.is_admin()
            && prepared.execution_principal.as_deref() == Some(principal.user_id()),
        Refused("Task principal mismatch.")
    );
    anyhow::ensure!(
        prepared.configuration.is_some()
            && prepared.instructions.is_some()
            && (prepared.workflow.is_some()
                || (prepared.catalog_revision.is_some()
                    && prepared.preferred_account_id.is_some()
                    && prepared.preferred_model_id.is_some()
                    && prepared.preferred_provider_id.is_some())),
        Refused("Task execution context was not prepared.")
    );
    anyhow::ensure!(
        prepared.mode == AgentRunMode::Build
            && prepared.access_scope == Some(input.request.access_scope)
            && prepared.prompt.trim() == input.request.prompt.trim(),
        Refused("Task assignment changed during preparation.")
    );
    let selected_files = input
        .request
        .attachment_ids
        .iter()
        .map(|id| {
            prepared
                .attachments
                .iter()
                .find(|a| &a.file.id == id)
                .map(|a| a.file.clone())
                .ok_or_else(|| Refused("Task attachment was not authorized."))
        })
        .collect::<Result<Vec<_>, _>>()?;
    anyhow::ensure!(
        prepared.attachment_ids == input.request.attachment_ids,
        Refused("Task attachment selection changed.")
    );
    let attachments = serde_json::to_string(&selected_files)?;
    let target = schedule.and_then(|submission| submission.target_chat());
    let caller = (target.is_none() && input.request.chat_id > 0).then_some(input.request.chat_id);
    let deadline = (unix_timestamp()? as i64)
        .checked_add(i64::from(input.limits.elapsed_seconds))
        .ok_or_else(|| anyhow::anyhow!("Invalid task deadline."))?;
    let title = input
        .request
        .prompt
        .trim()
        .chars()
        .take(80)
        .collect::<String>();
    let criteria = serde_json::to_string(&input.acceptance_criteria)?;
    let limits = serde_json::to_string(&input.limits)?;
    // Preparation may validate a trimmed view, but the accepted task retains
    // submitted text exactly (Unicode, CRLF and final newlines included).
    prepared.prompt = input.request.prompt.clone();
    let instructions = prepared
        .instructions
        .as_mut()
        .ok_or_else(|| anyhow::anyhow!("Task instructions missing."))?;
    if !input.acceptance_criteria.is_empty() {
        instructions.push_str(&format!("\n\nTask acceptance criteria (report evidence; a completed attempt alone is not acceptance):\n{}", input.acceptance_criteria.iter().map(|s| format!("- {s}")).collect::<Vec<_>>().join("\n")));
    }
    let run_id = crate::runs::service::new_run_id();
    // Admission keeps the lock and authority checks in the same transaction as
    // every insert; only the domain decides which outcomes are acceptable.
    let mut tx = context.database.write_transaction().await?;
    if schedule.is_none() {
        crate::runs::admission::original_authority::require_in(context, &mut tx, principal)
            .await
            .map_err(|error| error.context("Task caller changed while waiting to save."))?;
    }
    anyhow::ensure!(
        !context.handles.lifecycle.is_stopping(),
        Refused("Runtime stopped before task acceptance.")
    );
    let enabled = task_admission::principal_enabled(&mut tx, principal.user_id()).await?;
    anyhow::ensure!(enabled, Refused("Task authority is unavailable."));
    let existing =
        task_admission::find_submission(&mut tx, principal.user_id(), &input.operation_id).await?;
    if let Some((task_id, old_hash, chat_id, run_id)) = existing {
        anyhow::ensure!(
            old_hash == hash,
            Refused("Operation ID already belongs to different task intent.")
        );
        if let Some(submission) = schedule {
            submission
                .require_committed_in(&mut tx, principal, &run_id)
                .await?;
        }
        // Observation of an existing operation never re-admits, debits,
        // restarts or attaches the observer's newer caller to the old run.
        tx.rollback().await?;
        return Ok(TaskHandle {
            task_id,
            chat_id,
            run_id,
        });
    }
    // Caller history never becomes task history. The binding is only
    // provenance and must not let an owned bot borrow a foreign thread.
    if let Some(chat) = caller {
        let foreign =
            task_admission::caller_has_foreign_task(&mut tx, chat, principal.user_id()).await?;
        anyhow::ensure!(!foreign, Refused("Caller task is unavailable."));
        let exists = task_admission::chat_exists(&mut tx, chat).await?;
        anyhow::ensure!(exists, Refused("Caller conversation is unavailable."));
        if let Some((bot, owner)) = task_admission::chat_bot(&mut tx, chat).await? {
            anyhow::ensure!(
                owner == principal.user_id() && prepared.bot_id.as_deref() == Some(bot.as_str()),
                Refused("Caller bot authority changed.")
            );
        } else {
            anyhow::ensure!(
                prepared.bot_id.is_none(),
                Refused("Task cannot rebind its caller's identity.")
            );
        }
    }
    if let Some(bot) = &prepared.bot_id {
        let owned = task_admission::bot_owned(&mut tx, bot, principal.user_id()).await?;
        anyhow::ensure!(owned, Refused("Task bot authority is unavailable."));
    }
    let project: Option<i64> = if let Some(directory) = &prepared.project_directory_id {
        let project =
            task_admission::project_for_directory(&mut tx, directory, principal.user_id()).await?;
        anyhow::ensure!(
            crate::storage::db::queries::runs::chat_admission::project_available(
                &mut tx,
                principal.user_id(),
                directory,
                project,
            )
            .await?,
            Refused("Task project grant is unavailable.")
        );
        project
    } else {
        None
    };
    use crate::storage::db::queries::runs::chat_admission;
    let chat_id = if let (Some(chat), Some(submission)) = (target, schedule) {
        anyhow::ensure!(
            chat_admission::lock_chat(&mut tx, chat).await?,
            Refused("Scheduled chat is unavailable.")
        );
        submission
            .require_target_in(&mut tx, principal, chat)
            .await?;
        anyhow::ensure!(
            !chat_admission::active_root_run_exists(&mut tx, chat).await?,
            Refused("The scheduled chat is already running.")
        );
        chat
    } else {
        task_admission::insert_chat(&mut tx, &title, project, prepared.bot_id.as_deref()).await?
    };
    if let Some(directory) = prepared
        .project_directory_id
        .as_ref()
        .filter(|_| target.is_none())
    {
        let attached = crate::storage::db::queries::conversations::chat_tools::attach_scratch(
            &mut tx, directory, chat_id,
        )
        .await?;
        anyhow::ensure!(
            attached == *directory,
            Refused("Task scratch workspace changed before acceptance.")
        );
    }
    prepared.chat_id = chat_id;
    let target_message = if target.is_some() {
        Some(
            chat_admission::insert_user_message(
                &mut tx,
                chat_id,
                &prepared.prompt,
                None,
                &selected_files,
            )
            .await?,
        )
    } else {
        prepared.goal = Some(kanto_contracts::conversations::ChatGoal {
            chat_id,
            revision: 1,
            value: Some(prepared.prompt.clone()),
        });
        task_admission::insert_goal(&mut tx, chat_id, &prepared.prompt).await?;
        let message =
            task_admission::insert_user_message(&mut tx, chat_id, &prepared.prompt, &attachments)
                .await?;
        schedule.is_some().then_some(message)
    };
    if let (None, Some(provider), Some(model)) = (
        target,
        &prepared.preferred_provider_id,
        &prepared.preferred_model_id,
    ) {
        crate::storage::db::queries::conversations::runtime_selections::save_runtime_selection(
            &mut tx,
            chat_id,
            prepared.agent_id.as_deref().unwrap_or(""),
            provider,
            model,
            prepared
                .thinking_variant
                .unwrap_or(crate::providers::ThinkingVariant::Default)
                .label(),
            prepared.model_selection.as_ref(),
        )
        .await?;
        crate::storage::db::queries::runs::chat_admission::save_access_scope(
            &mut tx,
            chat_id,
            crate::policy::access::captured(&prepared)?,
        )
        .await?;
    }
    // A model-free script has no next-send runtime preference. Its accepted
    // access remains in the run snapshot; choosing a model for a later chat
    // turn must establish that turn's preference instead of inventing one here.
    crate::runs::admission::capture_memory_in(&mut tx, principal.user_id(), &mut prepared).await?;
    let provisional = prepared.encode_snapshot()?;
    task_admission::insert_queued_run(&mut tx, &run_id, chat_id, &provisional).await?;
    if let Some(message) = target_message {
        if target.is_some() {
            crate::storage::db::queries::runs::retry::record_user_turn(&mut tx, &run_id, message)
                .await?;
        } else {
            crate::storage::db::queries::conversations::link_run_input(&mut tx, message, &run_id)
                .await?;
        }
    }
    let task_id: i64 = task_admission::insert_note(&mut tx, &title).await?;
    task_admission::insert_execution(
        &mut tx,
        &NewTaskExecution {
            task_id,
            principal_id: principal.user_id(),
            operation_id: &input.operation_id,
            intent_hash: hash,
            objective: &prepared.prompt,
            criteria_json: &criteria,
            caller_chat_id: caller,
            bot_id: prepared.bot_id.as_deref(),
            run_id: &run_id,
            limits_json: &limits,
            model_limit: i64::from(input.limits.model_attempts),
            tool_limit: i64::from(input.limits.tool_calls),
            worker_limit: i64::from(input.limits.parallel_workers),
            deadline,
            chat_id: target.is_none().then_some(chat_id),
        },
    )
    .await?;
    if let Some(workflow) = &prepared.workflow {
        crate::workflows::require_capture_in(&mut tx, principal, workflow.get()?).await?;
        if let Some(caller) = caller {
            crate::storage::db::queries::workflows::require_report_recipient_in(
                &mut tx,
                principal.user_id(),
                caller,
            )
            .await?;
            crate::storage::db::queries::runs::root_reports::expect_in(&mut tx, &run_id, caller)
                .await?;
        }
    }
    // Budget, hooks, tool policy, selected instructions and memory commit with
    // the SAME accepted task. The provisional row is never externally visible.
    crate::runs::admission::freeze_prepared_in(
        &mut tx,
        context,
        principal,
        &run_id,
        &mut prepared,
        false,
    )
    .await?;
    if let Some(submission) = schedule {
        submission
            .freeze(&mut tx, principal, &prepared, &run_id)
            .await?;
    }
    anyhow::ensure!(
        crate::storage::db::queries::runs::chat_admission::freeze_queued_request(
            &mut tx,
            &run_id,
            principal.user_id(),
            &provisional,
            &prepared.encode_snapshot()?,
        )
        .await?,
        Refused("Task snapshot changed before acceptance.")
    );
    if schedule.is_some() {
        crate::runs::admission::original_authority::require_bot_engine_in(&mut tx, &prepared)
            .await?;
        crate::storage::db::queries::runs::original_authority::freeze_scheduled_in(
            &mut tx, &run_id, &prepared,
        )
        .await?;
    } else {
        crate::runs::admission::original_authority::freeze_in(
            context, &mut tx, principal, &run_id, &prepared,
        )
        .await?;
    }
    crate::runs::admission::original_authority::require_accepted_in(
        context, &mut tx, &run_id, &prepared,
    )
    .await?;
    if schedule.is_none() {
        crate::runs::admission::original_authority::require_in(context, &mut tx, principal).await?;
    }
    tx.commit().await?;
    Ok(TaskHandle {
        task_id,
        chat_id,
        run_id,
    })
}
