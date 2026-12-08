//! Durable run records and execution lookup. Lifecycle transitions live in
//! [`crate::runs::lifecycle`]; the run loop itself lives with the coordinator.
//! In-process owner bookkeeping and the owned execution task registry live on
//! `RuntimeHandles` per runtime instance; durable lifecycle and the run-owner
//! file lock remain the admission authority.
use crate::runs::{context::AdmittedRunRequest, lifecycle};
mod original_authority;
use crate::storage::db::{queries::runs as repo, Database};
use kanto_contracts::runs::{ActiveAgentRun, AgentRunInspection, RunLifecycleState};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// `(status, request, parent_run_id, root_run_id, depth)`.
pub type RunExecution = (
    RunLifecycleState,
    AdmittedRunRequest,
    Option<String>,
    String,
    i64,
);

pub(crate) async fn load_execution(
    database: &Database,
    run_id: &str,
) -> anyhow::Result<Option<RunExecution>> {
    repo::agent_run_execution(database, run_id)
        .await?
        .map(|(status, raw, parent, root, depth)| {
            Ok((
                lifecycle::parse_status(&status)?,
                AdmittedRunRequest::decode_stored_snapshot(&raw)
                    .map_err(|_| anyhow::anyhow!("Stored run request is unreadable."))?,
                parent,
                root,
                depth,
            ))
        })
        .transpose()
}

pub async fn latest_active(
    database: &Database,
    chat_id: i64,
) -> anyhow::Result<Option<ActiveAgentRun>> {
    let mut tx = database.transaction().await?;
    let Some((run_id, status)) = repo::inspection::latest_active_run_in(&mut tx, chat_id).await?
    else {
        return Ok(None);
    };
    let status = lifecycle::parse_status(&status)?;
    Ok(Some(
        super::observation::snapshot_in(&mut tx, &run_id, status).await?,
    ))
}

pub async fn inspect(
    database: &Database,
    run_id: &str,
) -> anyhow::Result<Option<AgentRunInspection>> {
    repo::inspect_agent_run(database, run_id)
        .await?
        .map(
            |repo::inspection::RunInspectionRow {
                 run_id,
                 chat_id,
                 status,
                 phase,
                 parent_run_id,
                 root_run_id,
                 depth,
                 attempt,
                 last_sequence,
                 settled_through,
                 latest_continuation_run_id,
                 bot_id,
                 stop,
                 can_resume,
                 resume_at_reset,
                 resumed_at,
                 resumed_account_label,
                 resumed_trigger,
                 elapsed_seconds,
             }|
             -> anyhow::Result<AgentRunInspection> {
                let status = lifecycle::parse_status(&status)?;
                let elapsed_ms = if status.is_active() {
                    bounded_live_elapsed(elapsed_seconds)
                } else {
                    None
                };
                Ok(AgentRunInspection {
                    run_id,
                    chat_id,
                    status,
                    elapsed_ms,
                    phase: <kanto_contracts::runs::RunPhase as std::str::FromStr>::from_str(
                        &phase,
                    )?,
                    parent_run_id,
                    root_run_id,
                    depth,
                    attempt,
                    last_sequence,
                    settled_through,
                    latest_continuation_run_id,
                    usage_limit: stop
                        .as_deref()
                        .map(|raw| {
                            repo::resume::state(
                                raw,
                                can_resume,
                                resume_at_reset,
                                resumed_at,
                                resumed_account_label,
                                resumed_trigger.as_deref(),
                            )
                        })
                        .transpose()?,
                    bot_id,
                })
            },
        )
        .transpose()
}

fn bounded_live_elapsed(seconds: Option<i64>) -> Option<u64> {
    let elapsed = u64::try_from(seconds?).ok()?.saturating_mul(1_000);
    (elapsed <= kanto_contracts::runs::MAX_LIVE_ELAPSED_MS).then_some(elapsed)
}

#[cfg(test)]
#[test]
fn live_elapsed_only_projects_bounded_server_samples() {
    assert_eq!(bounded_live_elapsed(Some(12)), Some(12_000));
    for unavailable in [None, Some(-1), Some(i64::MAX)] {
        assert_eq!(bounded_live_elapsed(unavailable), None);
    }
}

/// Protected control entry: reload a frozen execution by stored run identity after
/// rechecking the caller's current enabled administrator grant, the task owner and
/// that the caller admitted the run. The stored pins are returned exactly as
/// frozen; this never substitutes today's defaults or accepts caller-supplied JSON.
pub async fn load_authorized_execution(
    database: &Database,
    principal: &crate::identity::Principal,
    run_id: &str,
) -> anyhow::Result<Option<RunExecution>> {
    anyhow::ensure!(principal.is_admin(), "Run access is not authorized.");
    anyhow::ensure!(
        crate::storage::db::queries::identity::role(database, principal.user_id())
            .await?
            .as_deref()
            == Some("admin"),
        "Run access is not authorized."
    );
    crate::tasks::authorize_run(database, principal, run_id).await?;
    let Some(execution) = load_execution(database, run_id).await? else {
        return Ok(None);
    };
    // Only task rows name an owner in `authorize_run`. Every other run, ordinary chat
    // included, belongs to the principal that admitted it, as observation requires.
    anyhow::ensure!(
        execution.1.execution_principal.as_deref() == Some(principal.user_id()),
        "Run access is not authorized."
    );
    Ok(Some(execution))
}

/// Fixture-only access to the unprotected stored-snapshot loader for
/// downstream test crates. Production ingress and background owners must use
/// [`load_authorized_execution`] or [`load_recovered_execution`].
#[cfg(any(test, feature = "test-support"))]
pub async fn load_execution_fixture(
    database: &Database,
    run_id: &str,
) -> anyhow::Result<Option<RunExecution>> {
    load_execution(database, run_id).await
}

/// Result of protected background recovery. `denial` is `None` only when the
/// stored principal's current grants still allow new effects; otherwise the
/// caller settles the attempt durably with that reason and starts nothing.
pub struct RecoveredExecution {
    pub execution: RunExecution,
    pub denial: Option<&'static str>,
}

/// Protected background recovery: reload a frozen attempt by stored run
/// identity and revalidate the *stored* principal's current enabled grant plus
/// applicable task, project and bot grants. Work does not depend on an open
/// view/transport or retaining the caller object, but its ORIGINAL accepted
/// session/device authority must remain current; actual revocation denies effects.
/// Frozen pins/provenance are returned exactly as stored; recovery never
/// re-resolves provider, model, account, agent, bot or project selections.
///
/// Database failures propagate so a transient read error cannot turn into a
/// permanent denial; only a definite current-authority denial sets `denial`.
pub async fn load_recovered_execution(
    database: &Database,
    run_id: &str,
) -> anyhow::Result<Option<RecoveredExecution>> {
    let Some(execution) = load_execution(database, run_id).await? else {
        return Ok(None);
    };
    let denial = current_authority_denial(database, run_id, &execution.1).await?;
    Ok(Some(RecoveredExecution { execution, denial }))
}

/// A frozen snapshot is only admitted authority when every field needed to
/// execute carries stored provenance. Missing provider/model/account pins,
/// instructions, catalog revision or configuration must fail closed instead of
/// resolving today's defaults or minting new authority.
pub(crate) fn incomplete_snapshot_reason(request: &AdmittedRunRequest) -> Option<&'static str> {
    const INCOMPLETE: &str = "This run's saved settings are incomplete. Send a new message.";
    if request
        .execution_principal
        .as_deref()
        .is_none_or(str::is_empty)
        || request.configuration.is_none()
    {
        return Some(INCOMPLETE);
    }
    if request.access_scope.is_none() {
        return Some(crate::policy::access::UNKNOWN_SCOPE);
    }
    if let Some(workflow) = &request.workflow {
        return workflow
            .invalid_reason()
            .or_else(|| request.instructions.is_none().then_some(INCOMPLETE));
    }
    if request.instructions.is_none()
        || request.catalog_revision.is_none()
        || request.preferred_provider_id.is_none()
        || request.preferred_model_id.is_none()
        || request.preferred_account_id.is_none()
    {
        return Some(INCOMPLETE);
    }
    None
}

/// Current-grant predicate for a stored execution. Returns the honest denial
/// reason when new effects must not start. The stored principal must still be
/// an enabled administrator, and the attempt's task owner, project directory
/// and bot must still belong to that same stored principal. Original accepted
/// authority and epochs must remain current. Nothing reads today's defaults,
/// a replacement observer's login or an ambient selection.
///
/// Recovery and running effects share this predicate: a revocation observed
/// while a run is alive must deny the next provider, compaction or tool effect
/// exactly like it denies a restarted attempt.
pub(crate) async fn current_authority_denial(
    database: &Database,
    run_id: &str,
    request: &AdmittedRunRequest,
) -> anyhow::Result<Option<&'static str>> {
    const REVOKED: &str =
        "Run authority was revoked before execution; the attempt was not started.";
    const TASK: &str = "Run task authority is no longer valid; the attempt was not started.";
    const PROJECT: &str = "Run project authority is no longer valid; the attempt was not started.";
    const BOT: &str = "Run bot authority is no longer valid; the attempt was not started.";
    if let Some(reason) = incomplete_snapshot_reason(request) {
        return Ok(Some(reason));
    }
    if request.connector_delegation.is_some() {
        // A sealed sender grant is not a login principal. Branch before any
        // owner Principal construction; ordinary checks below remain unchanged.
        return Box::pin(
            crate::policy::connector_delegation::current_authority_denial(
                database, run_id, request,
            ),
        )
        .await;
    }
    // Retain the original denial before inspecting current resources for an
    // actionable diagnostic. Even a fresh equal grant cannot erase it.
    let original_denial = Box::pin(original_authority::denial(database, run_id, request)).await?;
    if original_denial.is_some()
        && !matches!(
            crate::runs::lifecycle::status(database, run_id).await?,
            Some(
                kanto_contracts::runs::RunLifecycleState::Running
                    | kanto_contracts::runs::RunLifecycleState::Cancelling
            )
        )
    {
        // Queued/restart reconciliation keeps its exact original-epoch denial.
        // Running effects may name the actually revoked resource below, but
        // never discard this original refusal if today's resources look equal.
        return Ok(original_denial);
    }
    let Some(principal_id) = request.execution_principal() else {
        return Ok(Some(REVOKED));
    };
    let role = crate::storage::db::queries::identity::role(database, principal_id).await?;
    let Some(role) = role.filter(|role| role == "admin") else {
        return Ok(Some(REVOKED));
    };
    let principal = crate::identity::Principal::verified(principal_id.to_owned(), role);
    let task_owner =
        crate::storage::db::queries::tasks::task_owner_for_run(database, run_id).await?;
    if task_owner
        .as_deref()
        .is_some_and(|owner| owner != principal_id)
    {
        return Ok(Some(TASK));
    }
    if let Some(project) = request.project_directory_id() {
        let authorized = crate::storage::db::queries::projects::workspace_identity(
            database,
            principal_id,
            project,
        )
        .await?;
        if authorized.is_none() {
            return Ok(Some(PROJECT));
        }
    }
    if let Some(bot) = request.bot_id() {
        if crate::bots::by_id(database, &principal, bot)
            .await?
            .is_none()
        {
            return Ok(Some(BOT));
        }
    }
    Ok(original_denial)
}

/// Effect-time gate: reload the stored snapshot by run identity and reject the
/// next provider/compaction effect when the stored principal or its task,
/// project or bot grant was revoked. This is intentionally a read outside any
/// transaction so no database lock spans provider network work; DB failures
/// propagate rather than turning into a permanent denial.
pub(crate) async fn require_current_authority(
    database: &Database,
    run_id: &str,
) -> anyhow::Result<()> {
    let Some(execution) = load_execution(database, run_id).await? else {
        anyhow::bail!("Agent run was not found; no new effect was started.");
    };
    if let Some(reason) = current_authority_denial(database, run_id, &execution.1).await? {
        anyhow::bail!("{reason}");
    }
    Ok(())
}

pub fn new_run_id() -> String {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    format!(
        "run-{now:x}-{:x}-{:x}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}
