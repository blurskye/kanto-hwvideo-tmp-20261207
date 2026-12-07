//! Native workers: frozen delegation, independent durable history and the shared loop.
use super::{
    cancellation::{self, RunCancelled},
    coordinator::{self, RunContext},
    events, lifecycle, service,
};
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::{queries::runs as repository, Database};
use kanto_contracts::runs::{AgentEvent, AgentRunMode, RunLifecycleState};
use std::sync::Arc;
use std::{future::Future, pin::Pin};

mod admission;
#[cfg(test)]
mod allocation_tests;
#[cfg(test)]
mod child_execution_tests;
#[cfg(all(test, unix))]
mod project_agent_tests;
#[cfg(test)]
mod tests;
pub(crate) mod worktree;

pub const MAX_SUBAGENT_DEPTH: i64 = 2;

pub fn child_run_depth(parent_depth: i64) -> anyhow::Result<i64> {
    anyhow::ensure!(parent_depth >= 0, "Subagent depth is invalid.");
    let depth = parent_depth
        .checked_add(1)
        .ok_or_else(|| anyhow::anyhow!("Subagent depth is invalid."))?;
    anyhow::ensure!(
        depth <= MAX_SUBAGENT_DEPTH,
        "Subagent depth limit ({MAX_SUBAGENT_DEPTH}) reached."
    );
    Ok(depth)
}

/// A background worker's result arrives automatically.
#[derive(Debug, serde::Serialize)]
pub struct WorkerHandle {
    pub run_id: String,
    pub agent_id: String,
    pub status: &'static str,
    pub delivery: &'static str,
}

/// Who a delegating agent starts: a configured subagent, or the memory agent.
#[derive(Clone, Copy)]
pub enum Delegate<'a> {
    Subagent(&'a str),
    Memory,
    #[doc(hidden)]
    ProjectAgent(super::project_agent::ProjectAgentDelegation<'a>),
    #[doc(hidden)]
    Workflow(WorkflowDelegation<'a>),
}

/// Opaque internal script assignment. Public only because Delegate is used by
/// downstream integration fixtures; ingress cannot construct a workflow capture.
#[doc(hidden)]
#[derive(Clone, Copy)]
pub struct WorkflowDelegation<'a> {
    capture: &'a crate::workflows::Capture,
}
impl<'a> Delegate<'a> {
    pub(crate) fn workflow(capture: &'a crate::workflows::Capture) -> Self {
        Self::Workflow(WorkflowDelegation { capture })
    }
}

/// A worker admitted under its parent and running on its own owned task.
pub(crate) struct Launched {
    pub(crate) child_id: String,
    pub(crate) agent_id: String,
    task: tokio::task::JoinHandle<anyhow::Result<String>>,
    chat_id: i64,
}

#[derive(Debug)]
pub(crate) struct JoinedChild {
    pub(crate) run_id: String,
    pub(crate) agent_id: String,
    pub(crate) state: RunLifecycleState,
    pub(crate) result: anyhow::Result<String>,
}

#[derive(Debug)]
pub(crate) struct UnconfirmedChild {
    run_id: String,
    error: Option<anyhow::Error>,
}

impl std::fmt::Display for UnconfirmedChild {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Couldn't confirm worker {} finished. Inspect its run before continuing.",
            self.run_id
        )
    }
}

impl std::error::Error for UnconfirmedChild {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.error.as_ref().map(|error| error.root_cause())
    }
}

impl Launched {
    pub(crate) async fn join(
        self,
        context: &RunContext<'_>,
    ) -> Result<JoinedChild, UnconfirmedChild> {
        let Self {
            child_id,
            agent_id,
            task,
            ..
        } = self;
        let unconfirmed = |error| UnconfirmedChild {
            run_id: child_id.clone(),
            error,
        };
        let (result, recovery_message) = match task.await {
            Ok(result) => (result, "Worker failed; work was not replayed."),
            Err(_) => {
                let message = "Worker task terminated unexpectedly; inspect retained artifacts before continuing.";
                (Err(anyhow::anyhow!(message)), message)
            }
        };
        if result.is_err() {
            recover_child(context, &child_id, recovery_message)
                .await
                .map_err(|error| unconfirmed(Some(error)))?;
        }
        let state = lifecycle::status(context.database, &child_id)
            .await
            .map_err(|error| unconfirmed(Some(error)))?
            .filter(|state| lifecycle::is_terminal(*state))
            .ok_or_else(|| unconfirmed(None))?;
        Ok(JoinedChild {
            run_id: child_id,
            agent_id,
            state,
            result,
        })
    }
}

impl Launched {
    /// A script can stop before its run does. Cancel this child, not the
    /// enclosing run, and let the child's owner finish recording its outcome.
    pub(crate) async fn wait_foreground(
        &mut self,
        database: &Database,
    ) -> Result<anyhow::Result<String>, tokio::task::JoinError> {
        tokio::select! {
            biased;
            result = &mut self.task => result,
            _ = crate::codemode::wait_for_script_end() => {
                if let Err(error) = cancellation::request_cancellation(database, &self.child_id).await {
                    tracing::warn!(run_id = %self.child_id, %error, "Could not cancel worker after its script stopped");
                }
                (&mut self.task).await
            }
        }
    }
}

/// Capacity was accepted even though the worker could not be started.
/// Callers must retain this identity and never describe it as an admission refusal.
#[derive(Debug)]
pub(crate) struct AdmittedLaunchFailure {
    pub(crate) run_id: String,
    pub(crate) agent_id: String,
    pub(crate) detail: String,
    pub(crate) uncertain: bool,
}
impl std::fmt::Display for AdmittedLaunchFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Worker {} was admitted but did not start: {}",
            self.run_id, self.detail
        )
    }
}
impl std::error::Error for AdmittedLaunchFailure {}

/// Workers have their own conversation and task, whether the parent waits or not.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn launch(
    context: &RunContext<'_>,
    parent_run_id: &str,
    parent_chat: i64,
    parent_depth: i64,
    delegate: Delegate<'_>,
    assignment: &str,
    background: bool,
    isolation: bool,
    previous: Option<&str>,
    tool_call_id: Option<&str>,
) -> anyhow::Result<Launched> {
    let depth = child_run_depth(parent_depth)?;
    anyhow::ensure!(
        !assignment.trim().is_empty() && assignment.len() <= 64 * 1024,
        "A delegated assignment must contain 1–65536 bytes."
    );
    cancellation::ensure_not_cancelled(context.database, parent_run_id, &context.handles.lifecycle)
        .await?;
    let (status, parent_json, _, root_id, stored_depth) =
        repository::agent_run_execution(context.database, parent_run_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Parent run was not found."))?;
    let status = lifecycle::parse_status(&status)?;
    let mut parent = AdmittedRunRequest::decode_stored_snapshot(&parent_json)?;
    anyhow::ensure!(
        status == RunLifecycleState::Running
            && stored_depth == parent_depth
            && parent.chat_id == parent_chat,
        "Delegation does not match a running parent."
    );
    anyhow::ensure!(
        parent.mode != AgentRunMode::Plan,
        "Planning mode cannot delegate execution."
    );
    anyhow::ensure!(
        parent.instructions.is_some(),
        "Parent has no frozen instructions."
    );
    anyhow::ensure!(parent.connector_delegation.is_none(),
        "Connector sender-scoped child execution is unavailable; no owner worker authority was acquired.");
    crate::tools::dispatch::authorize(context.database, &parent, parent_chat).await?;
    crate::policy::access::require_bound(context.database, &parent, parent_run_id, parent_chat)
        .await?;
    if isolation {
        crate::policy::access::require_effect(
            crate::policy::access::captured(&parent)?,
            crate::policy::access::Effect::HostCommand,
        )?;
        // Worktree git runs on this computer, and repository config can turn git into
        // programs. Only a run on this computer may isolate a worker this way.
        if parent.bot_id().is_some() {
            anyhow::ensure!(
                matches!(
                    parent.engine(),
                    Some(kanto_contracts::bots::EngineConfig::Host)
                ),
                "Worktree isolation runs on this computer, so this bot's engine cannot use it. No worker started."
            );
        }
        worktree::require_full_access(&parent)?;
        worktree::require_live_project(context.database, &parent).await?;
    }
    if previous.is_none() && !matches!(delegate, Delegate::Memory | Delegate::ProjectAgent(_)) {
        anyhow::ensure!(
            !parent.project_context.missing_skill_capture(),
            "This run has no saved skill list. Send a new message before delegating."
        );
        if let Some((live_run, live)) = &context.delegating_skills {
            anyhow::ensure!(
                live_run == parent_run_id && *live == parent.project_context,
                "Live instructions do not match the saved parent."
            );
            parent.project_context = live.clone();
        } else {
            parent.project_context.reopen_skills().await?;
        }
    }
    let mut request = match delegate {
        Delegate::Subagent(agent_id) => {
            let profile = crate::runs::admission::worker_profile(&parent, agent_id)?;
            if let Some(previous) = previous {
                let mut worker =
                    super::workers::require_descendant(context.database, parent_run_id, previous)
                        .await?;
                let (_, _, _, _, previous_depth) =
                    repository::agent_run_execution(context.database, previous)
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("Worker is unavailable."))?;
                anyhow::ensure!(
                    previous_depth == depth,
                    "Continue this worker from the run one level above it."
                );
                crate::policy::access::require_child(&parent, &worker)?;
                anyhow::ensure!(
                    !worker.project_context.missing_skill_capture(),
                    "This worker has no saved skill list. Start a new worker."
                );
                worker.project_context.reopen_skills().await?;
                let names = crate::tools::registry::grantable_names(
                    context.database,
                    &context.credentials,
                    &context.handles.provider_operations,
                    &parent,
                )
                .await?;
                let names = names
                    .into_iter()
                    .filter(|name| crate::policy::access::permits_agent_tool(&worker, name))
                    .collect();
                worker.allowed_tools = Some(names);
                worker.prompt = assignment.to_owned();
                worker.attachment_ids.clear();
                worker
            } else {
                Box::pin(crate::runs::admission::prepare_worker(
                    context.database,
                    &context.data_dir,
                    &context.credential_store,
                    &context.credentials,
                    &context.handles,
                    &parent,
                    profile,
                    assignment,
                ))
                .await?
            }
        }
        Delegate::ProjectAgent(target) => {
            anyhow::ensure!(
                background && !isolation && previous.is_none(),
                "A project message must start a background run without a worktree."
            );
            #[cfg(unix)]
            {
                Box::pin(target.prepare(context, &parent, parent_run_id, tool_call_id, assignment))
                    .await?
            }
            #[cfg(not(unix))]
            {
                let _ = target;
                anyhow::bail!("Project messages are unavailable on this runtime.")
            }
        }
        Delegate::Workflow(script) => {
            crate::workflows::prepare_child(context, &parent, script.capture).await?
        }
        Delegate::Memory => {
            Box::pin(crate::runs::admission::prepare_memory_worker(
                context.database,
                &context.data_dir,
                &context.credential_store,
                &context.credentials,
                &context.handles,
                &parent,
                assignment,
            ))
            .await?
        }
    };
    let checkout_base = if isolation && previous.is_some() {
        // Keep isolation in the queued snapshot until the new checkout is attached.
        let tree = request.worktree.as_ref().ok_or_else(|| {
            anyhow::anyhow!("The previous worker has no recorded checkout to restore.")
        })?;
        anyhow::ensure!(
            (tree.base.len() == 40 || tree.base.len() == 64)
                && tree.base.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "The previous worker has no recorded base commit to restore."
        );
        Some(tree.base.clone())
    } else {
        None
    };
    let worker_agent = request.agent_id().unwrap_or_default().to_owned();
    let child_id = service::new_run_id();
    // Register before insertion so the dispatcher cannot interrupt a new worker.
    let claim = claim_child(context, &child_id)?
        .ok_or_else(|| anyhow::Error::new(coordinator::RunOwnedElsewhere))?;
    if !isolation {
        if let Some(tree) = request
            .worktree
            .as_mut()
            .filter(|tree| Some(tree.owner.as_str()) == previous)
        {
            tree.owner = child_id.clone();
        }
    }
    if let Some(gate) = crate::tools::dispatch::current_effect_authority() {
        gate().await?;
    }
    let mut request = loop {
        match Box::pin(admission::create(
            context,
            parent_run_id,
            &parent_json,
            &root_id,
            &child_id,
            depth,
            background,
            previous,
            isolation,
            tool_call_id,
            match delegate {
                Delegate::ProjectAgent(target) => Some(target),
                _ => None,
            },
            request.clone(),
        ))
        .await
        {
            Ok(admitted) => break admitted,
            Err(error) if error.is::<crate::workflows::DispatchPaused>() => {
                crate::workflows::check_dispatch(context, &parent, parent_run_id).await?;
                if let Some(gate) = crate::tools::dispatch::current_effect_authority() {
                    gate().await?;
                }
            }
            Err(error) => return Err(error),
        }
    };
    if isolation {
        let mut created = None;
        let mut checkout_started = false;
        let prepared: anyhow::Result<()> = async {
            if let Some(gate) = crate::tools::dispatch::current_effect_authority() {
                gate().await?;
            }
            cancellation::ensure_not_cancelled(
                context.database,
                &child_id,
                &context.handles.lifecycle,
            )
            .await?;
            checkout_started = true;
            let tree = worktree::create(
                context,
                &parent,
                parent_run_id,
                &child_id,
                &worker_agent,
                checkout_base.as_deref(),
            )
            .await?;
            created = Some(tree.clone());
            let mut isolated = request.clone();
            isolated.worktree = Some(tree);
            admission::attach_worktree(context, &child_id, &request, &isolated).await?;
            request = isolated;
            Ok(())
        }
        .await;
        if let Err(mut error) = prepared {
            if let Some(tree) = &created {
                let note = match worktree::finish(context, &parent, tree).await {
                    Ok(note) => note,
                    Err(cleanup) => format!("Worktree kept at {} on branch {} for child {} (cleanup failed: {cleanup:#}).", tree.path, tree.branch, child_id),
                };
                if !note.is_empty() {
                    error = error.context(note);
                }
            }
            let mut message = format!("Worker {child_id} checkout launch failed: {error:#}");
            // Git filters may have run even when checkout failed.
            let mut uncertain =
                checkout_started || error.chain().any(crate::storage::db::is_driver_fault);
            if let Err(settlement) = lifecycle::settle(
                context.database,
                &child_id,
                coordinator::terminal_for_run_error(&error),
                Some(&message),
            )
            .await
            {
                uncertain = true;
                message.push_str(&format!(" Could not save worker failure: {settlement:#}."));
            }
            return Err(AdmittedLaunchFailure {
                run_id: child_id,
                agent_id: worker_agent,
                detail: message,
                uncertain,
            }
            .into());
        }
    }
    // A separate task prevents recursive delegation from overflowing the stack.
    let child_chat = request.chat_id;
    let database = context.database.clone();
    let data_dir = context.data_dir.clone();
    let credential_store = context.credential_store.clone();
    let credentials = context.credentials.clone();
    let handles = context.handles.clone();
    let hook_dependencies = context.hook_dependencies();
    let engine_caller = context.engine_caller.clone();
    let dispatched = context.dispatched;
    let clocks = if background {
        Vec::new()
    } else {
        crate::codemode::script_deadlines()
    };
    let owned_id = child_id.clone();
    let owned_parent = parent_run_id.to_owned();
    let Some(task) = context.handles.lifecycle.spawn(
        crate::resources::OwnedWork::Execution,
        Some(child_id.clone()),
        Box::pin(async move {
            let mut context = RunContext::new(
                &database,
                &data_dir,
                &credential_store,
                &credentials,
                handles,
            )
            .with_hook_dependencies(hook_dependencies);
            context.engine_caller = engine_caller;
            context.dispatched = dispatched;
            crate::codemode::with_script_deadlines(
                clocks,
                run_worker(&context, claim, &owned_id, &owned_parent, depth, &request),
            )
            .await
        }),
    ) else {
        return Err(AdmittedLaunchFailure {
            run_id: child_id,
            agent_id: worker_agent,
            detail: cancellation::RuntimeStopping.to_string(),
            uncertain: true,
        }
        .into());
    };
    Ok(Launched {
        child_id,
        agent_id: worker_agent,
        task,
        chat_id: child_chat,
    })
}

#[derive(Debug)]
pub struct Delegated {
    pub run_id: String,
    pub chat_id: i64,
    pub output: String,
}

/// Admit a worker, then either wait for its result or return its handle at once.
/// Background workers report back to the root automatically. A `previous` worker
/// continues its own conversation as a new linked attempt.
#[allow(clippy::too_many_arguments)]
pub fn delegate<'a, 'db: 'a>(
    context: &'a RunContext<'db>,
    parent: &'a str,
    chat: i64,
    depth: i64,
    delegate: Delegate<'a>,
    task: &'a str,
    background: bool,
    isolation: bool,
    previous: Option<&'a str>,
) -> Pin<Box<dyn Future<Output = anyhow::Result<Delegated>> + Send + 'a>> {
    delegate_with_tool_call(
        context, parent, chat, depth, delegate, task, background, isolation, previous, None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn delegate_with_tool_call<'a, 'db: 'a>(
    context: &'a RunContext<'db>,
    parent: &'a str,
    chat: i64,
    depth: i64,
    delegate: Delegate<'a>,
    task: &'a str,
    background: bool,
    isolation: bool,
    previous: Option<&'a str>,
    tool_call_id: Option<&'a str>,
) -> Pin<Box<dyn Future<Output = anyhow::Result<Delegated>> + Send + 'a>> {
    Box::pin(async move {
        let mut launched = Box::pin(launch(
            context,
            parent,
            chat,
            depth,
            delegate,
            task,
            background,
            isolation,
            previous,
            tool_call_id,
        ))
        .await?;
        if background {
            let output = serde_json::to_string(&WorkerHandle {
                run_id: launched.child_id.clone(),
                agent_id: launched.agent_id,
                status: "running",
                delivery: "The final report reaches you automatically.",
            })?;
            return Ok(Delegated {
                run_id: launched.child_id,
                chat_id: launched.chat_id,
                output,
            });
        }
        let chat_id = launched.chat_id;
        let JoinedChild { run_id, result, .. } = launched.join(context).await?;
        result.map(|output| Delegated {
            run_id,
            chat_id,
            output,
        })
    })
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn continue_worker(
    context: &RunContext<'_>,
    parent: &str,
    chat: i64,
    depth: i64,
    previous: &str,
    message: &str,
    background: bool,
) -> anyhow::Result<String> {
    let worker = super::workers::require_descendant(context.database, parent, previous).await?;
    anyhow::ensure!(worker.workflow.is_none(), "Workflow replay is unsupported. Inspect retained children and explicitly start a new script operation.");
    let isolation = if let Some(tree) = &worker.worktree {
        !worktree::exists(context, &worker, tree).await?
    } else {
        false
    };
    delegate(
        context,
        parent,
        chat,
        depth,
        Delegate::Subagent(worker.agent_id.as_deref().unwrap_or_default()),
        message,
        background,
        isolation,
        Some(previous),
    )
    .await
    .map(|delegated| delegated.output)
}

/// Queue a memory worker; its terminal report confirms storage or failure.
pub fn tell_memory<'a, 'db: 'a>(
    context: &'a RunContext<'db>,
    parent_run_id: &'a str,
    parent_chat: i64,
    parent_depth: i64,
    note: &'a str,
) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'a>> {
    Box::pin(async move {
        let _detached = Box::pin(launch(
            context,
            parent_run_id,
            parent_chat,
            parent_depth,
            Delegate::Memory,
            note,
            true,
            false,
            None,
            None,
        ))
        .await?;
        Ok(())
    })
}

/// Interrupt an abandoned worker without replaying its tools or provider request.
pub(crate) async fn settle_orphaned_child_report(
    context: &RunContext<'_>,
    child_id: &str,
    owner: Arc<coordinator::RunOwner>,
    message: &str,
) -> anyhow::Result<bool> {
    let _owner = owner;
    settle_unowned_child(context.database, child_id, message).await
}

/// Caller holds the physical claim and has confirmed no live execution owns the child.
pub(super) async fn settle_unowned_child(
    database: &crate::storage::db::Database,
    child_id: &str,
    message: &str,
) -> anyhow::Result<bool> {
    let Some((status, chat_id, raw)) =
        repository::children::recovery_snapshot(database, child_id).await?
    else {
        return Ok(false);
    };
    let status = lifecycle::parse_status(&status)?;
    if lifecycle::is_terminal(status) {
        return Ok(false);
    }
    coordinator::recover_received(database, child_id).await?;
    // A snapshot that cannot be used for execution can still be settled.
    let checkout = match AdmittedRunRequest::decode_stored_snapshot(&raw) {
        Ok(request) => worktree::interrupted_checkout(database, &request, child_id).await?,
        Err(_) => String::new(),
    };
    let unfinished = events::UnfinishedTools::load(database, child_id).await?;
    let mut tx = database.write_transaction().await?;
    // A durable stop and recovery address the same writer. Whichever wins
    // determines both the tool results and the terminal state below.
    let current = repository::lifecycle::agent_run_status_in(&mut tx, child_id)
        .await?
        .map(|raw| lifecycle::parse_status(&raw))
        .transpose()?;
    let (terminal, message) = match current {
        Some(RunLifecycleState::Cancelling) => {
            (lifecycle::TerminalStatus::Cancelled, "Run cancelled.")
        }
        Some(RunLifecycleState::Queued | RunLifecycleState::Running) => {
            (lifecycle::TerminalStatus::Interrupted, message)
        }
        _ => {
            tx.rollback().await?;
            return Ok(false);
        }
    };
    let message = format!("{message}{checkout}");
    unfinished
        .persist_in(&mut tx, chat_id, child_id, terminal, &message)
        .await?;
    if !lifecycle::settle_in(&mut tx, child_id, terminal, Some(&message), None, None).await? {
        tx.rollback().await?;
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

pub(crate) async fn recover_child(
    context: &RunContext<'_>,
    child_id: &str,
    message: &str,
) -> anyhow::Result<()> {
    if let Some(claim) = claim_child_after_provider_cleanup(context, child_id).await? {
        settle_orphaned_child_report(context, child_id, Arc::clone(&claim.owner), message).await?;
    }
    Ok(())
}

fn claim_child(
    context: &RunContext<'_>,
    child_id: &str,
) -> anyhow::Result<Option<coordinator::RunRegistration>> {
    coordinator::RunRegistration::try_acquire(context, child_id)
}

/// Let an aborted provider stream finish saving its output before recovery.
async fn claim_child_after_provider_cleanup(
    context: &RunContext<'_>,
    child_id: &str,
) -> anyhow::Result<Option<coordinator::RunRegistration>> {
    const CLEANUP_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
    if let Some(claim) = claim_child(context, child_id)? {
        return Ok(Some(claim));
    }
    if !context.handles.lifecycle.owns_provider_stream(child_id) {
        return Ok(None);
    }
    let deadline = std::time::Instant::now() + CLEANUP_WAIT;
    loop {
        if std::time::Instant::now() >= deadline {
            tracing::warn!(
                run_id = child_id,
                "Child provider cleanup did not finish within the abort bound; leaving the child nonterminal for the next recovery"
            );
            return Ok(None);
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        if let Some(claim) = claim_child(context, child_id)? {
            return Ok(Some(claim));
        }
        if !context.handles.lifecycle.owns_provider_stream(child_id) {
            return claim_child(context, child_id);
        }
    }
}

/// Run a registered worker and save its result.
fn run_worker<'run, 'db: 'run>(
    context: &'run RunContext<'db>,
    claim: coordinator::RunRegistration,
    child_id: &'run str,
    parent_run_id: &'run str,
    depth: i64,
    request: &'run AdmittedRunRequest,
) -> Pin<Box<dyn Future<Output = anyhow::Result<String>> + Send + 'run>> {
    Box::pin(async move {
        let context = context.with_owner_ref(Some(Arc::clone(&claim.owner)));
        let context = &context;
        let child = service::inspect(context.database, child_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Child run disappeared during settlement."))?;
        if lifecycle::is_terminal(child.status) {
            return Err(anyhow::Error::new(coordinator::RunOwnedElsewhere));
        }
        // Never replay a provider request or tool from an interrupted attempt.
        if child.status == RunLifecycleState::Running {
            return reconcile_running_child(context, child_id).await;
        }
        let chat_id = child.chat_id;
        let mut result = Box::pin(execute(context, child_id, parent_run_id, depth, request)).await;
        if result
            .as_ref()
            .err()
            .and_then(|error| error.downcast_ref::<coordinator::RunOwnedElsewhere>())
            .is_some()
        {
            return Err(anyhow::Error::new(coordinator::RunOwnedElsewhere));
        }
        if result.as_ref().err().is_some_and(|error| {
            error
                .downcast_ref::<crate::runs::execution::stream::CleanupPending>()
                .is_some()
        }) {
            return result;
        }
        if repository::children::workflow_ancestor(context.database, child_id)
            .await?
            .is_some()
        {
            if result.is_ok() {
                if let Err(error) = crate::workflows::settle_owned(context, child_id).await {
                    result = Err(error);
                }
            }
            if result.is_err() {
                crate::workflows::cleanup(context, child_id, chat_id).await?;
            }
        }
        anyhow::ensure!(
            !crate::storage::db::queries::providers::pools::has_active_run_reservations(
                context.database,
                child_id,
            )
            .await?,
            "Worker provider accounting still needs recovery."
        );
        // A failed stream's partial answer is not a completed response.
        let keep_answer = result.as_ref().err().is_none_or(|error| {
            coordinator::terminal_for_run_error(error)
                != crate::runs::lifecycle::TerminalStatus::Failed
        });
        // Leave projection failures nonterminal, including cancellation, so
        // recovery can save the received prefix without repeating provider work.
        crate::runs::events::materialize_received_text(context.database, child_id, keep_answer)
            .await?;
        if let Some(tree) = request
            .worktree
            .as_ref()
            .filter(|tree| tree.owner == child_id)
        {
            let note = match worktree::finish(context, request, tree).await {
                Ok(note) => note,
                Err(error) => format!(
                    "Worktree kept at {} on branch {} (cleanup failed: {error}).",
                    tree.path, tree.branch
                ),
            };
            if !note.is_empty() {
                // Put the retained path before the potentially truncated answer.
                result = match result {
                    Ok(answer) => Ok(format!("{note}\n\n{answer}")),
                    Err(error) => Err(error.context(note)),
                };
            }
        }
        if let Ok(answer) = &result {
            repository::children::save_result(context.database, child_id, answer).await?;
        }
        let terminal = result
            .as_ref()
            .err()
            .map(coordinator::terminal_for_run_error)
            .unwrap_or(lifecycle::TerminalStatus::Completed);
        let error = match &result {
            Ok(_) => None,
            Err(error) => {
                let message = if terminal == lifecycle::TerminalStatus::Cancelled {
                    format!("Subagent run cancelled. {error:#}")
                } else {
                    coordinator::bounded_error(&format!("{error:#}"))
                };
                Some(message)
            }
        };
        if let Some(message) = error.as_deref() {
            crate::runs::events::persist_unfinished_tools(
                context.database,
                chat_id,
                child_id,
                terminal,
                message,
            )
            .await?;
        }
        let settled =
            lifecycle::settle(context.database, child_id, terminal, error.as_deref()).await?;
        if settled {
            if let Err(error) = coordinator::notify_committed(context, request, child_id).await {
                tracing::warn!(
                    run_id = child_id,
                    %error,
                    "Final hook observation failed; the committed child outcome is unchanged"
                );
            }
        }
        // A racing stop must not return a successful answer.
        let completed = settled
            && lifecycle::status(context.database, child_id).await?
                == Some(RunLifecycleState::Completed);
        match result {
            Ok(answer) if completed => Ok(answer),
            Ok(_) if settled => Err(RunCancelled.into()),
            Ok(_) => Err(anyhow::Error::new(coordinator::RunOwnedElsewhere)),
            Err(error) => Err(error),
        }
    })
}

async fn reconcile_running_child(
    context: &RunContext<'_>,
    child_id: &str,
) -> anyhow::Result<String> {
    let message = "Child run was already started; work was not replayed.";
    let owner = context
        .run_owner()
        .ok_or_else(|| anyhow::anyhow!("Worker has no owner."))?;
    settle_orphaned_child_report(context, child_id, owner, message).await?;
    Err(anyhow::anyhow!(message))
}

fn refused_child_start(state: Option<RunLifecycleState>) -> anyhow::Error {
    match state {
        Some(RunLifecycleState::Cancelling) => cancellation::RunCancelled.into(),
        Some(state) if lifecycle::is_terminal(state) => {
            anyhow::Error::new(coordinator::RunOwnedElsewhere)
        }
        Some(state) => {
            anyhow::anyhow!("Child run is not executable from durable state {state:?}.")
        }
        None => anyhow::anyhow!("Child run disappeared during execution transition."),
    }
}

async fn execute<'run, 'db: 'run>(
    context: &'run RunContext<'db>,
    id: &'run str,
    parent: &'run str,
    depth: i64,
    request: &'run AdmittedRunRequest,
) -> anyhow::Result<String> {
    cancellation::ensure_not_cancelled(context.database, id, &context.handles.lifecycle).await?;
    if !lifecycle::mark_running(context.database, id).await? {
        return Err(refused_child_start(
            lifecycle::status(context.database, id).await?,
        ));
    }
    events::append_event(
        context.database,
        id,
        &AgentEvent::RunStarted {
            parent_run_id: Some(parent.into()),
            depth,
        },
    )
    .await?;
    let _deadline = crate::tasks::deadline::watch(context.database, id).await?;
    let answer = coordinator::run_in_project_scope(
        context,
        request,
        Box::pin(coordinator::run(context, request.clone(), id, depth)),
    )
    .await?;
    cancellation::ensure_not_cancelled(context.database, id, &context.handles.lifecycle).await?;
    Ok(answer.answer)
}
