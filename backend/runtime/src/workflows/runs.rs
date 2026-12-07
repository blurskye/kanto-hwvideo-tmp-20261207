//! Script admission and observation over ordinary tasks and child runs.
use super::{Failure, PAGE_SIZE};
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    runs::{context::AdmittedRunRequest, coordinator::RunContext},
    storage::db::{
        queries::{runs::observation, workflows as queries},
        Database, Transaction,
    },
};
use kanto_contracts::{
    runs::AgentChatIntent,
    schedules::ScheduledWorkflow,
    tasks::{SubmitTask, TaskHandle},
    workflows::{
        Definition, Reference, StartWorkflow, WorkflowRunCursor, WorkflowRunPage, WorkflowRunView,
        WorkflowView,
    },
};
use serde::{Deserialize, Serialize};

/// Private immutable capture inside the canonical admitted run snapshot. Its
/// containing snapshot carries context, exact default pins and original authority.
#[derive(Clone, PartialEq, Serialize)]
pub(crate) struct Capture {
    pub(crate) reference: Reference,
    pub(crate) definition: Definition,
    pub(crate) args: serde_json::Value,
    pub(crate) worker_limit: Option<i64>,
}

/// A malformed capture still identifies a workflow for cancellation and cleanup,
/// but cannot be written back or used for execution.
#[derive(Clone, PartialEq, Serialize)]
#[serde(untagged)]
pub(crate) enum StoredCapture {
    Valid(Capture),
    #[serde(skip_serializing)]
    Invalid,
}

impl StoredCapture {
    const INVALID: &'static str =
        "The saved workflow is invalid. Save it again before starting a new run.";

    pub(crate) fn invalid_reason(&self) -> Option<&'static str> {
        matches!(self, Self::Invalid).then_some(Self::INVALID)
    }

    pub(crate) fn get(&self) -> Result<&Capture, Failure> {
        match self {
            Self::Valid(capture) => Ok(capture),
            Self::Invalid => Err(Failure::Invalid(Self::INVALID)),
        }
    }
}

impl<'de> Deserialize<'de> for StoredCapture {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        use serde_json::value::RawValue;

        #[derive(Deserialize)]
        struct Fields<'a> {
            reference: Reference,
            #[serde(borrow)]
            definition: &'a RawValue,
            #[serde(borrow)]
            args: &'a RawValue,
            worker_limit: Option<i64>,
        }

        fn decode(raw: &RawValue) -> Option<Capture> {
            let fields: Fields<'_> = serde_json::from_str(raw.get()).ok()?;
            if !super::valid_id(&fields.reference.id)
                || fields.reference.revision < 1
                || fields.worker_limit.is_some_and(|limit| limit < 0)
                || fields.definition.get().len() > super::MAX_DEFINITION_BYTES
                || fields.args.get().len() > MAX_ARGS_BYTES
            {
                return None;
            }
            let definition = serde_json::from_str(fields.definition.get()).ok()?;
            super::validate_fields(&definition).ok()?;
            let args: serde_json::Value = serde_json::from_str(fields.args.get()).ok()?;
            args.is_object().then_some(Capture {
                reference: fields.reference,
                definition,
                args,
                worker_limit: fields.worker_limit,
            })
        }

        let raw = Box::<RawValue>::deserialize(deserializer)?;
        Ok(decode(&raw).map_or(Self::Invalid, Self::Valid))
    }
}

const MAX_ARGS_BYTES: usize = 64 * 1024;

fn validate_args(args: &serde_json::Value) -> Result<(), Failure> {
    const INVALID: Failure = Failure::Invalid("Workflow args must be a JSON object up to 64 KiB.");
    if !args.is_object() || serde_json::to_vec(args).map_err(|_| INVALID)?.len() > MAX_ARGS_BYTES {
        return Err(INVALID);
    }
    Ok(())
}

pub async fn start(
    context: &RunContext<'_>,
    principal: &Principal,
    input: StartWorkflow,
) -> anyhow::Result<TaskHandle> {
    validate_args(&input.args)?;
    crate::tasks::validate(&input.task).map_err(|e| Failure::InvalidTask(e.to_string()))?;
    let hash =
        crate::tasks::intent_hash_for_workflow(&input.task, Some((&input.reference, &input.args)))?;
    let _admission = crate::runs::admission::original_authority::begin(context, principal).await?;
    if let Some(handle) = crate::tasks::reconcile_submission(
        context.database,
        principal,
        &input.task.operation_id,
        &hash,
    )
    .await?
    {
        return Ok(handle);
    }
    let prepared = prepare_capture(
        context,
        principal,
        input.task.request.clone(),
        input.reference,
        input.args,
        Some(i64::from(input.task.limits.parallel_workers)),
    )
    .await?;
    crate::tasks::admit(context, principal, &input.task, &hash, prepared).await
}

/// A scheduled occurrence pins one saved version. The task writer rechecks it
/// with `require_capture_in` in the same acceptance transaction as the run.
pub(crate) async fn prepare_scheduled(
    context: &RunContext<'_>,
    principal: &Principal,
    intent: &SubmitTask,
    pin: &ScheduledWorkflow,
) -> anyhow::Result<AdmittedRunRequest> {
    crate::runs::admission::validate_intent(&intent.request).map_err(crate::tasks::InvalidInput)?;
    validate_args(&pin.args)?;
    prepare_capture(
        context,
        principal,
        intent.request.clone(),
        pin.reference.clone(),
        pin.args.clone(),
        Some(i64::from(intent.limits.parallel_workers)),
    )
    .await
}

/// Saving a schedule checks its pin now. Retirement or a later script problem is
/// checked again at each occurrence and blocks that occurrence visibly.
pub(crate) async fn validate_pin(
    database: &Database,
    principal: &Principal,
    pin: &ScheduledWorkflow,
) -> anyhow::Result<()> {
    validate_args(&pin.args)?;
    load_runnable(database, principal, pin.reference.clone()).await?;
    Ok(())
}

async fn load_runnable(
    database: &Database,
    principal: &Principal,
    reference: Reference,
) -> anyhow::Result<WorkflowView> {
    let saved = super::load(database, principal, reference).await?;
    anyhow::ensure!(
        !saved.retired,
        "This workflow is retired. Choose a current saved workflow."
    );
    Ok(saved)
}

async fn prepare_capture(
    context: &RunContext<'_>,
    principal: &Principal,
    request: AgentChatIntent,
    reference: Reference,
    args: serde_json::Value,
    worker_limit: Option<i64>,
) -> anyhow::Result<AdmittedRunRequest> {
    let saved = super::find_version(context.database, principal, reference)
        .await?
        .filter(|saved| !saved.retired)
        .ok_or(Failure::Conflict)?;
    super::validate(&saved.definition)?;
    let mut prepared = crate::runs::admission::prepare_workflow(context, principal, request)
        .await?
        .request;
    prepared.workflow = Some(StoredCapture::Valid(Capture {
        reference: saved.reference,
        definition: saved.definition,
        args,
        worker_limit,
    }));
    Ok(prepared)
}

/// Recheck version and retirement in the SAME admission writer, including child
/// launch. A concurrent retirement may not race acceptance into a new run.
pub(crate) async fn require_capture_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    capture: &Capture,
) -> anyhow::Result<()> {
    super::authorize(tx, principal).await?;
    let saved =
        crate::storage::db::queries::workflows::load(tx, principal.user_id(), &capture.reference)
            .await?
            .ok_or(Failure::Conflict)?;
    anyhow::ensure!(
        !saved.retired && saved.definition == capture.definition,
        Failure::Conflict
    );
    Ok(())
}

pub async fn inspect(
    database: &Database,
    principal: &Principal,
    run: &str,
) -> anyhow::Result<WorkflowRunView> {
    crate::tasks::authorize_run(database, principal, run)
        .await
        .map_err(|error| {
            if error.is::<crate::tasks::RunNotVisible>() {
                Failure::NotFound.into()
            } else {
                error
            }
        })?;
    let (status, request, _, _, _) = crate::runs::service::load_execution(database, run)
        .await?
        .ok_or(Failure::NotFound)?;
    let capture = match request.workflow {
        Some(StoredCapture::Valid(capture)) => capture,
        Some(StoredCapture::Invalid) => return Err(Failure::Invalid(StoredCapture::INVALID).into()),
        None => anyhow::bail!("This is not a workflow run."),
    };
    let error = crate::storage::db::queries::workflows::run_error(database, run).await?;
    // A pause only means something while the run is active; a finished run never reports it.
    let paused = status.is_active()
        && crate::storage::db::queries::workflows::run_paused(database, run).await?;
    let result = crate::storage::db::queries::workflows::run_result(database, run)
        .await?
        .map(|text| serde_json::from_str(&text))
        .transpose()?;
    Ok(WorkflowRunView {
        run_id: run.into(),
        chat_id: request.chat_id,
        reference: capture.reference,
        definition: capture.definition,
        args: capture.args,
        status,
        paused,
        error,
        result,
    })
}

/// Newest-first captured runs this principal may observe now. One sentinel row
/// past the page reports whether an older cursor exists.
pub async fn list_runs(
    database: &Database,
    principal: &Principal,
    before: Option<WorkflowRunCursor>,
) -> Result<WorkflowRunPage, Failure> {
    if before.as_ref().is_some_and(|cursor| {
        cursor.created_at < 0 || cursor.run_id.is_empty() || cursor.run_id.len() > 128
    }) {
        return Err(Failure::Invalid("Invalid workflow run cursor."));
    }
    let mut tx = database
        .transaction()
        .await
        .map_err(|_| Failure::Unavailable)?;
    super::authorize(&mut tx, principal).await?;
    let mut runs = crate::storage::db::queries::workflows::list_runs(
        &mut tx,
        principal.user_id(),
        before.as_ref(),
        PAGE_SIZE + 1,
    )
    .await
    .map_err(|_| Failure::Unavailable)?;
    tx.commit().await.map_err(|_| Failure::Unavailable)?;
    let more = runs.len() > PAGE_SIZE;
    runs.truncate(PAGE_SIZE);
    let next_before = more.then(|| {
        let last = runs.last().expect("nonempty page");
        WorkflowRunCursor {
            created_at: last.created_at,
            run_id: last.run_id.clone(),
        }
    });
    Ok(WorkflowRunPage { runs, next_before })
}

async fn require_workflow_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    run: &str,
) -> anyhow::Result<()> {
    anyhow::ensure!(principal.is_admin(), "Workflow run is unavailable.");
    anyhow::ensure!(
        observation::scoped_workflow_state_in(tx, principal.user_id(), run)
            .await?
            .is_some(),
        "Workflow run is unavailable."
    );
    Ok(())
}

/// Pause blocks only new host calls. Running children finish under their own
/// owners, the deadline keeps running and resume clears the persisted flag.
pub async fn set_paused(
    caller: &crate::identity::caller::AuthenticatedCaller,
    run: &str,
    paused: bool,
) -> anyhow::Result<WorkflowRunView> {
    let principal = caller.principal();
    let database = &caller.resources().store.database;
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    require_workflow_in(&mut tx, principal, run).await?;
    anyhow::ensure!(
        queries::set_run_paused_in(&mut tx, run, paused).await?,
        "Only an active workflow run can be paused."
    );
    tx.commit().await?;
    super::CHANGED.notify_waiters();
    inspect(database, principal, run).await
}

/// Returns terminal state only after every owned descendant released its physical
/// claim. On timeout the stop remains requested and the caller sees an error.
pub async fn stop(
    caller: &crate::identity::caller::AuthenticatedCaller,
    run: &str,
) -> anyhow::Result<WorkflowRunView> {
    let principal = caller.principal();
    let context = caller.resources().run_context();
    let mut tx = context.database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    require_workflow_in(&mut tx, principal, run).await?;
    crate::runs::cancellation::request_cancellation_in(&mut tx, run).await?;
    tx.commit().await?;
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            crate::execution::settle_command_jobs(context.database, &context.handles, run, true)
                .await?;
            if workers_finished(&context, run, true).await? {
                return anyhow::Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("Stop requested; workflow cleanup is still running."))??;
    inspect(context.database, principal, run).await
}

/// Tool launches are children, so they cannot acquire another budget. The
/// accepted Task/Chat ledger is resolved by its existing shared budget owner.
pub(crate) async fn launch_from_tool(
    context: &RunContext<'_>,
    parent_id: &str,
    reference: Reference,
    args: serde_json::Value,
) -> anyhow::Result<String> {
    validate_args(&args)?;
    let (_, parent, _, _, depth) =
        crate::runs::service::load_execution(context.database, parent_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Calling run is unavailable."))?;
    anyhow::ensure!(
        parent.workflow.is_none() && depth == 0,
        "Launch a workflow from the chat or task root; nested scripts are unsupported."
    );
    let limits =
        crate::storage::db::queries::tasks::accepted_work_limits(context.database, parent_id)
            .await?;
    crate::storage::db::queries::tasks::require_dispatch(context.database, parent_id).await?;
    let role = crate::identity::IdentityService::new(context.database.clone())
        .user_role(parent.execution_principal.as_deref().unwrap_or_default())
        .await?
        .ok_or_else(|| anyhow::anyhow!("Workflow authority unavailable."))?;
    let principal =
        Principal::verified(parent.execution_principal.clone().unwrap_or_default(), role);
    let saved = load_runnable(context.database, &principal, reference).await?;
    let capture = Capture {
        reference: saved.reference,
        definition: saved.definition,
        args,
        worker_limit: limits.worker_limit,
    };
    crate::runs::children::delegate(
        context,
        parent_id,
        parent.chat_id,
        depth,
        crate::runs::children::Delegate::workflow(&capture),
        &capture.definition.title,
        true,
        false,
        None,
    )
    .await
    .map(|delegated| delegated.output)
}

pub(crate) async fn prepare_child(
    context: &RunContext<'_>,
    parent: &AdmittedRunRequest,
    capture: &Capture,
) -> anyhow::Result<AdmittedRunRequest> {
    let mut request = parent.clone();
    request.workflow = Some(StoredCapture::Valid(capture.clone()));
    request.allowed_tools = Some(
        crate::tools::registry::grantable_names(
            context.database,
            &context.credentials,
            &context.handles.provider_operations,
            parent,
        )
        .await?,
    );
    request.agent_id = None;
    request.bot_id = None;
    request.chat_id = 0;
    request.prompt = capture.definition.title.clone();
    request.attachment_ids.clear();
    Ok(request)
}

/// Stop descendants and wait for their owners to finish.
pub(crate) async fn cleanup(context: &RunContext<'_>, run: &str, chat: i64) -> anyhow::Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(30), async {
        loop {
            // A worker may have admitted its own child just before its stop
            // transaction. Observe the fresh subtree, not the initial snapshot.
            let children = crate::storage::db::queries::runs::descendant_agent_runs(context.database, run).await?;
            for child in &children {
                crate::runs::cancellation::request_cancellation(context.database, child).await?;
            }
            crate::runs::cancellation::interrupt_descendants(context.database, &context.data_dir, run, chat,
                "Workflow stopped; completed results are retained and uncertain actions were not replayed.").await?;
            crate::execution::settle_command_jobs(context.database, &context.handles, run, true).await?;
            if workers_finished(context, run, false).await? { return anyhow::Ok(()); }
            tokio::time::sleep(std::time::Duration::from_millis(75)).await;
        }
    }).await.map_err(|_| anyhow::anyhow!("Workflow workers are still stopping."))?
}

async fn workers_finished(
    context: &RunContext<'_>,
    run: &str,
    include_run: bool,
) -> anyhow::Result<bool> {
    let mut runs =
        crate::storage::db::queries::runs::descendant_agent_runs(context.database, run).await?;
    if include_run {
        runs.push(run.into());
    }
    for id in runs {
        if crate::runs::lifecycle::status(context.database, &id)
            .await?
            .is_some_and(|s| !crate::runs::lifecycle::is_terminal(s))
            || crate::runs::coordinator::try_acquire_run_owner(&context.data_dir, &id)?.is_none()
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Success waits for all worker and command owners too.
pub(crate) async fn settle_owned(context: &RunContext<'_>, run: &str) -> anyhow::Result<()> {
    loop {
        crate::runs::cancellation::ensure_not_cancelled(
            context.database,
            run,
            &context.handles.lifecycle,
        )
        .await?;
        let limits =
            crate::storage::db::queries::tasks::accepted_work_limits(context.database, run).await?;
        anyhow::ensure!(
            limits.deadline > crate::storage::unix_timestamp()? as i64,
            "Workflow deadline expired while settling owned work."
        );
        if workers_finished(context, run, false).await? {
            let remaining = limits
                .deadline
                .saturating_sub(crate::storage::unix_timestamp()? as i64)
                .max(0) as u64;
            tokio::select! {
                _ = tokio::time::sleep(std::time::Duration::from_secs(remaining)) => anyhow::bail!("Workflow deadline expired while settling background commands."),
                result = crate::execution::settle_command_jobs(context.database, &context.handles, run, false) => result?,
                result = crate::runs::cancellation::wait_for_cancellation(context.database, run, &context.handles.lifecycle) => { result?; }
            }
            return Ok(());
        }
        tokio::time::sleep(std::time::Duration::from_millis(75)).await;
    }
}
