//! Accepted-run startup, restart recovery and terminal error/project-scope handling.

use super::output::bounded_error;
use super::ownership::{run_has_external_owner, try_acquire_run_owner, RunOwner};
#[cfg(test)]
use super::recovery_hooks;
use super::{close_out, notify_committed, persist_message, run, RunContext};
use crate::runs::cancellation::RunCancelled;
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::queries::runs::provider_sessions;
use kanto_contracts::runs::{AgentEvent, RunLifecycleState};
use std::{future::Future, pin::Pin, sync::Arc};

/// Daemon's `StartAccepted` callback. This is the SAME coordinator/claim/loop,
/// with owned accepted custody rather than an outer lease that spawn discards.
pub fn start_accepted_connector(
    accepted: crate::runs::admission::delegated_connectors::AcceptedConnectorRun,
) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'static>> {
    Box::pin(async move {
        let accepted = Arc::new(accepted);
        let context = accepted
            .context()
            .with_accepted_connector(Arc::clone(&accepted));
        ensure_run_started(&context, accepted.run_id()).await
    })
}

pub fn ensure_run_started<'run, 'db: 'run>(
    context: &'run RunContext<'db>,
    run_id: &'run str,
) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'run>> {
    Box::pin(ensure_run_started_inner(context, run_id))
}

async fn ensure_run_started_inner<'run, 'db: 'run>(
    context: &'run RunContext<'db>,
    run_id: &'run str,
) -> anyhow::Result<()> {
    {
        let running = context
            .handles
            .running_runs
            .lock()
            .map_err(|_| anyhow::anyhow!("Agent run registry is unavailable."))?;
        if running.contains(run_id) {
            return Ok(());
        }
    }
    // Protected recovery: revalidate the stored principal and its applicable
    // task/project/bot grants before any provider or tool effect. Cleanup paths
    // (terminal, cancellation, parent loss, ambiguous restart) run first so a
    // revoked principal can still be settled or cancelled, never executed.
    let recovered =
        crate::runs::service::load_recovered_execution(context.database, run_id).await?;
    let Some(recovered) = recovered else {
        anyhow::bail!("Agent run was not found.");
    };
    if crate::runs::lifecycle::is_terminal(recovered.execution.0)
        && !provider_sessions::has_active_binding(context.database, run_id).await?
    {
        return Ok(());
    }
    // Stop is a refusal to start, not a crash-recovery outcome for work that
    // has not begun. Preserve its original queued intent without a claim or
    // synthetic segment receipt; non-queued cleanup below remains available.
    if recovered.execution.0 == RunLifecycleState::Queued && context.handles.lifecycle.is_stopping()
    {
        return Ok(());
    }
    // Test-only scheduling boundary: pause after the cheap fast-path reads and
    // before the owner claim so a fixture can prove a recovery caller that
    // loses this window cannot project over the live owner that claimed it.
    #[cfg(test)]
    recovery_hooks::pause_before_claim(run_id).await;
    // Genuine shared exclusion before any recovery read or write. This is the
    // same owner primitive live execution holds: an active owner (this process
    // or another) keeps recovery and settlement authority, and this caller
    // returns without scanning or materializing over its live segment.
    let Some(owner) = try_acquire_run_owner(&context.data_dir, run_id)? else {
        return Ok(());
    };
    // Re-read the durable lifecycle under the claim. A previous owner may have
    // completed, cancelled or failed the run while this caller raced for the
    // lock; that earlier snapshot must not drive a replay or second settlement.
    let recovered =
        crate::runs::service::load_recovered_execution(context.database, run_id).await?;
    let Some(recovered) = recovered else {
        anyhow::bail!("Agent run was not found.");
    };
    let (status, mut request, parent_run_id, _, depth) = recovered.execution;
    let denial = recovered.denial;
    if status != RunLifecycleState::Queued {
        provider_sessions::interrupt_abandoned(context.database, run_id).await?;
    }
    if crate::runs::lifecycle::is_terminal(status) {
        return Ok(());
    }
    // The owner claim may have waited; the SAME stop boundary still precedes
    // queued materialization/settlement. No new authority or replay is granted.
    if status == RunLifecycleState::Queued && context.handles.lifecycle.is_stopping() {
        return Ok(());
    }
    // Crash/restart recovery: received public reasoning must reach the
    // transcript before any terminal settlement or replayed turn. A failed
    // materialization propagates so the run stays active and the next recovery
    // retries it; terminalizing first would permanently lose the retry.
    super::recover_received(context.database, run_id).await?;
    // Durable cancellation outranks parent-loss interruption and restart
    // ambiguity: a cancelling run settles cancelled even when its parent
    // worker is gone. The precedence itself lives in `lifecycle::settle`.
    if status == RunLifecycleState::Cancelling {
        // Cancellation changes terminal intent, not accepted tool evidence.
        // Recover under this SAME physical owner before the terminal fast path
        // can hide an unresolved receipt; failed cleanup remains retryable.
        if request.workflow.is_some() {
            crate::workflows::cleanup(context, run_id, request.chat_id).await?;
        }
        close_out(
            context.database,
            &context.data_dir,
            run_id,
            request.chat_id,
            crate::runs::lifecycle::TerminalStatus::Cancelled,
            &if parent_run_id.is_some() {
                format!(
                    "Run cancelled.{}",
                    crate::runs::children::worktree::interrupted_checkout(
                        context.database,
                        &request,
                        run_id
                    )
                    .await?
                )
            } else {
                "Run cancelled.".into()
            },
        )
        .await?;
        return Ok(());
    }
    if let Some(parent_run_id) = parent_run_id {
        let parent_is_running = context
            .handles
            .running_runs
            .lock()
            .map_err(|_| anyhow::anyhow!("Agent run registry is unavailable."))?
            .contains(&parent_run_id);
        if parent_is_running || run_has_external_owner(&context.data_dir, &parent_run_id)? {
            return Ok(());
        }
        let message = format!("Child run interrupted because its parent backend worker is no longer active; ambiguous work was not replayed.{}",
            crate::runs::children::worktree::interrupted_checkout(context.database, &request, run_id).await?);
        if request.workflow.is_some() {
            crate::workflows::cleanup(context, run_id, request.chat_id).await?;
        }
        close_out(
            context.database,
            &context.data_dir,
            run_id,
            request.chat_id,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            &message,
        )
        .await?;
        return Ok(());
    }
    if !crate::runs::lifecycle::can_replay_after_restart(status) {
        let message = "Run interrupted by a backend restart; the last provider or tool outcome may be ambiguous and was not replayed.";
        if request.workflow.is_some() {
            crate::workflows::cleanup(context, run_id, request.chat_id).await?;
        }
        close_out(
            context.database,
            &context.data_dir,
            run_id,
            request.chat_id,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            message,
        )
        .await?;
        return Ok(());
    }

    let denial = denial.or_else(|| {
        (request.connector_delegation.is_none() && request.project_context.missing_skill_capture())
            .then_some("This run has no saved skill list. Send a new message or submit a new task.")
    });
    if let Some(reason) = denial {
        // Denied recovered work reaches durable terminal settlement/outbox with
        // no RunStarted, provider call or tool effect. Root transcript errors
        // are committed with the terminal events and task result.
        crate::runs::lifecycle::settle(
            context.database,
            run_id,
            crate::runs::lifecycle::TerminalStatus::Failed,
            Some(reason),
        )
        .await?;
        return Ok(());
    }

    // Queued connector recovery cannot borrow owner context or replace its
    // protected roots. Cleanup above remains possible without replay authority.
    if request.connector_delegation.is_some() {
        context.accepted_connector.as_ref().ok_or_else(|| anyhow::anyhow!(
            "Queued connector work requires DelegatedConnectorAdmission::start_accepted with the installed protected roots; ordinary recovery cannot start it."
        ))?.require_context(context, &request, run_id)?;
    } else {
        anyhow::ensure!(
            context.accepted_connector.is_none(),
            "Connector custody cannot start an unrelated ordinary run."
        );
        request.project_context.reopen_skills().await?;
    }

    // The admission gate covers owner acquisition and task registration: once
    // this runtime starts shutting down, no new accepted attempt begins. Queued
    // durable work stays admitted for the next owner to replay.
    let Some(_admission) = context.handles.lifecycle.try_admit() else {
        return Ok(());
    };
    let claim = super::RunRegistration::new(context, run_id, owner)?;
    // The provider cleanup this execution will own shares the same physical
    // owner: an aborted execution future drops its own claim, but the file lock
    // stays held until the last provider-cleanup clone is done with it.
    let run_owner = Some(claim.owner.clone());
    let run_id = run_id.to_owned();
    let chat_id = request.chat_id;
    let database = context.database.clone();
    let data_dir = context.data_dir.clone();
    let credential_store = context.credential_store.clone();
    let credentials = context.credentials.clone();
    let handles = context.handles.clone();
    let hook_runtime = context.hook_runtime.clone();
    let chat_budget_policy = context.chat_budget_policy.clone();
    let accepted_connector = context.accepted_connector.clone();
    // A provider session's MCP route needs the request's live caller for as long
    // as the session runs; a parent hands it to the workers it starts.
    // A sender's connector run never registers one.
    let engine_caller = context
        .admission_caller
        .clone()
        .filter(|_| request.connector_delegation.is_none());
    // Started without a live caller: the dispatcher or the scheduler. Such a run's
    // MCP route gets a grant for its frozen principal instead.
    let dispatched = engine_caller.is_none() && request.connector_delegation.is_none();
    let web_fetch_addresses = context.web_fetch_addresses;
    let Some(_owned_task) = context.handles.lifecycle.spawn(
        crate::resources::OwnedWork::Execution,
        Some(run_id.clone()),
        Box::pin(async move {
            let context = RunContext::new(&database, &data_dir, &credential_store, &credentials, handles)
                .with_run_owner(run_owner);
            let mut context = context;
            context.hook_runtime = hook_runtime;
            context.chat_budget_policy = chat_budget_policy;
            context.accepted_connector = accepted_connector;
            context.dispatched = dispatched;
            context.engine_caller = engine_caller;
            context.web_fetch_addresses = web_fetch_addresses;
            let hook_request = request.clone();
            let started = async {
                anyhow::ensure!(crate::runs::lifecycle::mark_running(context.database, &run_id).await?,
                    "Accepted run is no longer queued; no provider/tool work was replayed.");
                crate::runs::events::append_event(
                    context.database,
                    &run_id,
                    &AgentEvent::RunStarted {
                        parent_run_id: None,
                        depth,
                    },
                )
                .await?;
                if !crate::schedules::admission::ask_to_post(&context, &request, &run_id).await? {
                    return Ok(None);
                }
                Ok(Some(crate::tasks::deadline::watch(context.database, &run_id).await?))
            }
            .await;
            let (_deadline, result) = match started {
                Ok(None) => {
                    if let Err(error) = crate::runs::lifecycle::settle(
                        context.database, &run_id, crate::runs::lifecycle::TerminalStatus::Cancelled, None,
                    ).await {
                        tracing::error!(%error, "Scheduled run could not be settled");
                    }
                    return;
                }
                Ok(Some(deadline)) => {
                    let frozen = request.clone();
                    (
                        deadline,
                        run_in_project_scope(
                            &context,
                            &frozen,
                            run(&context, request, &run_id, depth),
                        )
                        .await,
                    )
                }
                Err(error) => (None, Err(error)),
            };
            let result = match result {
                Ok(output) => {
                    crate::runs::cancellation::ensure_not_cancelled(
                        context.database,
                        &run_id,
                        &context.handles.lifecycle,
                    )
                    .await.map(|()| output)
                }
                error => error,
            };
            match result {
                Ok(output) => {
                    if let Err(error) = crate::runs::lifecycle::settle_with_goal(
                        context.database,
                        &run_id,
                        crate::runs::lifecycle::TerminalStatus::Completed,
                        None,
                        output.completed_goal.as_ref(),
                    )
                    .await
                    {
                        tracing::error!(%error, "Completed run could not be settled; recovery will interrupt it");
                    }
                }
                Err(error) => {
                    if error.downcast_ref::<crate::runs::execution::stream::CleanupPending>().is_some() {
                        tracing::warn!(%run_id, "Provider cleanup remains active; leaving run for recovery");
                        drop(claim);
                        return;
                    }
                    let status = terminal_for_run_error(&error);
                    let stop = error.downcast_ref::<kanto_contracts::runs::RunStop>();
                    let message = terminal_for_run_error_message(status, &error);
                    if hook_request.workflow.is_some() {
                        if let Err(error) = crate::workflows::cleanup(&context, &run_id, chat_id).await {
                            tracing::error!(%run_id, %error, "Workflow cleanup remains active; attempt retained for recovery");
                            drop(claim);
                            return;
                        }
                    }
                    // Output projection must finish before terminal settlement.
                    // Recovery retries durable text without repeating inference.
                    let materialized = crate::runs::events::materialize_received_text(
                        context.database,
                        &run_id,
                        status != crate::runs::lifecycle::TerminalStatus::Failed,
                    )
                    .await;
                    if let Err(materialize_error) = materialized {
                        tracing::error!(%materialize_error, "Received output needs recovery; leaving run active");
                        drop(claim);
                        return;
                    }
                    // A failed provider settlement must remain discoverable. Its
                    // cleanup may still own the physical lock; recovery releases
                    // abandoned capacity only after acquiring that same lock.
                    match crate::storage::db::queries::providers::pools::has_active_run_reservations(context.database, &run_id).await {
                        Ok(false) => {}
                        result => {
                            tracing::error!(?result, %run_id, "Provider accounting needs recovery; leaving run active");
                            drop(claim);
                            return;
                        }
                    }
                    // Descendants cannot outlive a stopped runtime; any other
                    // failure leaves them to their own owners. A failed close-out
                    // keeps the run nonterminal so recovery retries it.
                    let closed = if status == crate::runs::lifecycle::TerminalStatus::Interrupted {
                        close_out(context.database, &context.data_dir, &run_id, chat_id, status, &message).await
                    } else {
                        async {
                            crate::runs::events::persist_unfinished_tools(context.database, chat_id, &run_id, status, &message).await?;
                            crate::runs::lifecycle::settle_with_stop(context.database, &run_id, status, Some(&message), None, stop).await
                        }
                        .await
                    };
                    match closed {
                        Ok(true) if status == crate::runs::lifecycle::TerminalStatus::Cancelled => {
                            if let Err(error) =
                                persist_message(context.database, chat_id, "error", &message, None).await
                            {
                                tracing::error!(%error, "Run failure note could not be saved");
                            }
                        }
                        Ok(_) => {}
                        Err(error) => {
                            tracing::error!(%error, "Run cleanup failed; leaving the attempt nonterminal for recovery");
                            drop(claim);
                            return;
                        }
                    }
                }
            }
            // Observe only the winning committed lifecycle. Stable event IDs make
            // duplicate terminal observers share the same invocation receipts. A
            // failed observation never rewrites the committed outcome, but it is
            // never silent either.
            if let Err(error) = notify_committed(&context, &hook_request, &run_id).await {
                tracing::warn!(
                    %run_id,
                    %error,
                    "Final hook observation failed; the committed run outcome is unchanged"
                );
            }
            // Dropping the claim removes the in-process registration and the
            // stale run-owner file while the lock is still held; aborting the
            // task performs the same cleanup.
            drop(claim);
        }),
    ) else {
        // The gate closed between admission and registration. The dropped
        // future released the claim, and the durable queued attempt stays for
        // the next runtime owner to replay.
        return Ok(());
    };
    Ok(())
}

/// One typed terminal decision for an execution error. Cancellation and runtime
/// interruption stay distinct from an ordinary failure; both are owned by
/// [`crate::runs::lifecycle`].
pub(crate) fn terminal_for_run_error(
    error: &anyhow::Error,
) -> crate::runs::lifecycle::TerminalStatus {
    if error.downcast_ref::<RunCancelled>().is_some() {
        crate::runs::lifecycle::TerminalStatus::Cancelled
    } else if error
        .downcast_ref::<crate::runs::cancellation::RuntimeStopping>()
        .is_some()
    {
        crate::runs::lifecycle::TerminalStatus::Interrupted
    } else {
        crate::runs::lifecycle::TerminalStatus::Failed
    }
}

fn terminal_for_run_error_message(
    status: crate::runs::lifecycle::TerminalStatus,
    error: &anyhow::Error,
) -> String {
    if status == crate::runs::lifecycle::TerminalStatus::Cancelled {
        "Run cancelled.".to_owned()
    } else {
        bounded_error(&error.to_string())
    }
}

/// Freeze the run's project directory for the duration of the loop.
#[cfg(unix)]
pub(in crate::runs) fn run_in_project_scope<'run, 'db: 'run, T: Send + 'run>(
    context: &'run RunContext<'db>,
    request: &'run AdmittedRunRequest,
    future: impl Future<Output = anyhow::Result<T>> + Send + 'run,
) -> Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'run>> {
    Box::pin(async move {
        let directory = if request.connector_delegation.is_some() {
            let accepted = context.accepted_connector.as_ref().ok_or_else(|| anyhow::anyhow!(
            "Connector project scope requires its accepted protected Directory; no ordinary reopen is permitted."
        ))?;
            accepted.require_context(context, request, accepted.run_id())?;
            accepted.guarded_project()
        } else {
            match (&request.execution_principal, &request.project_directory_id) {
                (Some(principal), Some(id)) => Some((
                    id.clone(),
                    std::sync::Arc::new(
                        crate::bots::grants::frozen_directory(
                            context.database,
                            &context.data_dir,
                            principal,
                            request,
                            id,
                        )
                        .await?,
                    ),
                )),
                #[cfg(target_os = "linux")]
                (Some(_), None)
                    if matches!(
                        request.engine(),
                        Some(kanto_contracts::bots::EngineConfig::Container { .. })
                    ) =>
                {
                    use crate::execution::engine::podman::{home_directory, HOME_PROJECT};
                    Some((
                        HOME_PROJECT.to_owned(),
                        std::sync::Arc::new(home_directory(&context.data_dir, request)?),
                    ))
                }
                (_, None) => None,
                _ => anyhow::bail!("This run has no project."),
            }
        };
        let directory = match (directory, request.worktree.as_ref()) {
            (Some((id, directory)), Some(tree)) => {
                Some((id, std::sync::Arc::new(tree.open_in(&directory)?)))
            }
            (directory, None) => directory,
            (None, Some(_)) => anyhow::bail!("Isolated worker lost its project binding."),
        };
        crate::projects::lease::scope_run_owner(
            context.run_owner(),
            crate::projects::lease::scope(directory, future),
        )
        .await
    })
}

/// No project folder opens here, so only runs without one start.
#[cfg(not(unix))]
pub(in crate::runs) fn run_in_project_scope<'run, 'db: 'run, T: Send + 'run>(
    context: &'run RunContext<'db>,
    request: &'run AdmittedRunRequest,
    future: impl Future<Output = anyhow::Result<T>> + Send + 'run,
) -> Pin<Box<dyn Future<Output = anyhow::Result<T>> + Send + 'run>> {
    Box::pin(async move {
        if request.connector_delegation.is_some() {
            let accepted = context.accepted_connector.as_ref().ok_or_else(|| anyhow::anyhow!(
            "Connector project scope requires its accepted protected Directory; no ordinary reopen is permitted."
        ))?;
            accepted.require_context(context, request, accepted.run_id())?;
        }
        anyhow::ensure!(
            request.project_directory_id.is_none() && request.worktree.is_none(),
            crate::projects::FILES_UNAVAILABLE
        );
        future.await
    })
}
