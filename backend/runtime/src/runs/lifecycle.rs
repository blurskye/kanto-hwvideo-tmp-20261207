//! The single owner of attempt lifecycle decisions: which durable state a
//! transition may overwrite, cancellation precedence, terminal phase and the
//! events committed with settlement. Execution, recovery, cancellation and DB
//! queries consume these typed decisions; storage only applies them atomically.
use crate::storage::db::{queries::runs as repo, Database, Transaction};
/// Re-exported so storage queries, execution and recovery keep one typed phase
/// owner in the shared contracts instead of a runtime-local enum.
pub use kanto_contracts::runs::RunPhase;
use kanto_contracts::runs::{AgentEvent, RunLifecycleState, RunStop};

#[cfg(test)]
mod tests;

/// Durable states in which a run still has work to do.
pub const ACTIVE_STATES: [RunLifecycleState; 3] = [
    RunLifecycleState::Queued,
    RunLifecycleState::Running,
    RunLifecycleState::Cancelling,
];

/// Ordinary progress must not overwrite a durable cancellation phase.
pub(crate) const PROGRESS_STATES: [RunLifecycleState; 2] =
    [RunLifecycleState::Queued, RunLifecycleState::Running];

/// Non-terminal transition targets. A terminal write always goes through
/// [`TerminalStatus`], so execution cannot accidentally settle here.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ActiveStatus {
    Queued,
    Running,
    Cancelling,
}

impl ActiveStatus {
    pub const fn state(self) -> RunLifecycleState {
        match self {
            Self::Queued => RunLifecycleState::Queued,
            Self::Running => RunLifecycleState::Running,
            Self::Cancelling => RunLifecycleState::Cancelling,
        }
    }

    /// Derived legacy column value; `lifecycle_status` remains authoritative.
    pub const fn legacy(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Running | Self::Cancelling => "running",
        }
    }

    /// Durable states this write may overwrite. Only a queued run starts, so a
    /// started run never restarts or returns to queued. Cancelling cannot be
    /// demoted back to running by a racing worker.
    pub const fn sources(self) -> &'static [RunLifecycleState] {
        match self {
            Self::Queued | Self::Running => &[RunLifecycleState::Queued],
            Self::Cancelling => &ACTIVE_STATES,
        }
    }
}

/// Terminal outcomes. The status, phase, derived legacy column and event set
/// are decided here, not by callers or storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminalStatus {
    Completed,
    Failed,
    Cancelled,
    Interrupted,
}

impl TerminalStatus {
    pub const fn state(self) -> RunLifecycleState {
        match self {
            Self::Completed => RunLifecycleState::Completed,
            Self::Failed => RunLifecycleState::Failed,
            Self::Cancelled => RunLifecycleState::Cancelled,
            Self::Interrupted => RunLifecycleState::Interrupted,
        }
    }

    /// Derived legacy column value; `lifecycle_status` remains authoritative.
    pub const fn legacy(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed | Self::Cancelled | Self::Interrupted => "failed",
        }
    }

    /// Durable states this terminal write may overwrite. A durable cancellation
    /// request outranks every competing terminal settlement: an interruption
    /// cannot erase `Cancelling`, it re-settles through
    /// [`Self::under_cancellation`]. Success/failure likewise cannot erase a
    /// cancellation request.
    pub const fn sources(self) -> &'static [RunLifecycleState] {
        match self {
            Self::Completed | Self::Failed | Self::Interrupted => {
                &[RunLifecycleState::Queued, RunLifecycleState::Running]
            }
            Self::Cancelled => &ACTIVE_STATES,
        }
    }

    /// Events committed atomically with the terminal status. Interrupted work
    /// is ambiguous failure, so it surfaces one error plus the interruption.
    pub fn events(self, message: &str) -> Vec<AgentEvent> {
        match self {
            Self::Completed => vec![AgentEvent::RunCompleted, AgentEvent::Done],
            Self::Failed => vec![
                AgentEvent::Error {
                    message: message.to_owned(),
                },
                AgentEvent::RunFailed {
                    message: message.to_owned(),
                    stop: None,
                    user_started: false,
                },
                AgentEvent::Done,
            ],
            Self::Cancelled => vec![
                AgentEvent::RunCancelled {
                    message: message.to_owned(),
                },
                AgentEvent::Done,
            ],
            Self::Interrupted => vec![
                AgentEvent::Error {
                    message: message.to_owned(),
                },
                AgentEvent::RunInterrupted {
                    message: message.to_owned(),
                },
                AgentEvent::Done,
            ],
        }
    }

    /// A cancellation request wins a settlement race with success, failure or
    /// interruption. Parent loss without a durable cancellation stays
    /// interrupted because `Queued`/`Running` never reach this fallback.
    pub const fn under_cancellation(self) -> Option<Self> {
        match self {
            Self::Completed | Self::Failed | Self::Interrupted => Some(Self::Cancelled),
            Self::Cancelled => None,
        }
    }
}

pub const fn terminal_status(state: RunLifecycleState) -> Option<TerminalStatus> {
    match state {
        RunLifecycleState::Completed => Some(TerminalStatus::Completed),
        RunLifecycleState::Failed => Some(TerminalStatus::Failed),
        RunLifecycleState::Cancelled => Some(TerminalStatus::Cancelled),
        RunLifecycleState::Interrupted => Some(TerminalStatus::Interrupted),
        RunLifecycleState::Queued | RunLifecycleState::Running | RunLifecycleState::Cancelling => {
            None
        }
    }
}

pub const fn is_terminal(state: RunLifecycleState) -> bool {
    matches!(
        state,
        RunLifecycleState::Completed
            | RunLifecycleState::Failed
            | RunLifecycleState::Cancelled
            | RunLifecycleState::Interrupted
    )
}

/// Only a never-started run may replay after a restart; a running attempt's
/// provider or tool outcome may already be ambiguous.
pub const fn can_replay_after_restart(state: RunLifecycleState) -> bool {
    matches!(state, RunLifecycleState::Queued)
}

pub fn parse_status(raw: &str) -> anyhow::Result<RunLifecycleState> {
    raw.parse()
        .map_err(|_| anyhow::anyhow!("Unknown attempt lifecycle state: {raw}"))
}

pub async fn status(
    database: &Database,
    run_id: &str,
) -> anyhow::Result<Option<RunLifecycleState>> {
    repo::agent_run_status(database, run_id)
        .await?
        .map(|raw| parse_status(&raw))
        .transpose()
}

/// Apply one non-terminal state write. Returns whether the conditional update
/// matched the durable source state.
pub async fn update_status(
    database: &Database,
    run_id: &str,
    status: ActiveStatus,
    error: Option<&str>,
) -> anyhow::Result<bool> {
    Ok(repo::update_agent_run_status(database, run_id, status, error).await? > 0)
}

pub async fn mark_running(database: &Database, run_id: &str) -> anyhow::Result<bool> {
    update_status(database, run_id, ActiveStatus::Running, None).await
}

/// MCP calls can overlap; derive activity from accepted calls in the same writer.
pub(crate) async fn update_mcp_phase_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    run: &str,
) -> anyhow::Result<()> {
    repo::lifecycle::update_mcp_phase_in(tx, run).await
}

/// Close steering at the final application boundary in the same writer.
pub(crate) async fn seal_steering_in(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<()> {
    repo::lifecycle::seal_steering_in(tx, run).await
}

pub async fn update_phase(
    database: &Database,
    run_id: &str,
    phase: RunPhase,
    attempt: i64,
) -> anyhow::Result<()> {
    repo::update_agent_run_phase(database, run_id, phase, attempt).await
}

/// Settle a run exactly once. A lost settlement race against a cancellation
/// request settles as cancelled instead of leaving the run stuck in
/// `cancelling`. The terminal row, its events and any project-work trigger commit
/// in one writer, and a trigger only ever sees the outcome that persisted.
pub async fn settle(
    database: &Database,
    run_id: &str,
    status: TerminalStatus,
    error: Option<&str>,
) -> anyhow::Result<bool> {
    settle_with_goal(database, run_id, status, error, None).await
}

pub(crate) async fn settle_with_goal(
    database: &Database,
    run_id: &str,
    status: TerminalStatus,
    error: Option<&str>,
    goal: Option<&kanto_contracts::conversations::ChatGoal>,
) -> anyhow::Result<bool> {
    settle_with_stop(database, run_id, status, error, goal, None).await
}

pub(crate) async fn settle_with_stop(
    database: &Database,
    run_id: &str,
    status: TerminalStatus,
    error: Option<&str>,
    goal: Option<&kanto_contracts::conversations::ChatGoal>,
    stop: Option<&RunStop>,
) -> anyhow::Result<bool> {
    let stop = stop.filter(|_| status == TerminalStatus::Failed);
    let user_started = stop.is_some()
        && repo::history::user_started(database, run_id)
            .await
            .unwrap_or(false);
    let mut tx = database.write_transaction().await?;
    if !settle_in(
        &mut tx,
        run_id,
        status,
        error,
        goal,
        stop.map(|stop| (stop, user_started)),
    )
    .await?
    {
        tx.rollback().await?;
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

pub(super) async fn settle_in(
    tx: &mut Transaction<'_>,
    run_id: &str,
    status: TerminalStatus,
    error: Option<&str>,
    goal: Option<&kanto_contracts::conversations::ChatGoal>,
    stop: Option<(&RunStop, bool)>,
) -> anyhow::Result<bool> {
    let message = terminal_message(status, error);
    let events = match stop {
        Some((stop, user_started)) => encode_events(&[
            AgentEvent::RunFailed {
                message: if user_started {
                    stop.message().into()
                } else {
                    String::new()
                },
                stop: Some(stop.clone()),
                user_started,
            },
            AgentEvent::Done,
        ])?,
        None => encode_events(&status.events(&message))?,
    };
    let transcript_error = match stop {
        Some((stop, true)) => Some(stop.message()),
        None if status == TerminalStatus::Failed => Some(message.as_str()),
        _ => None,
    };
    if repo::lifecycle::finish_agent_run_in_transaction(
        tx,
        run_id,
        status,
        error,
        &events,
        goal,
        transcript_error,
    )
    .await?
    {
        return Ok(true);
    }
    Ok(settle_cancelled_in(tx, run_id, status).await?.is_some())
}

/// A settlement that lost to a durable cancellation request settles as cancelled.
/// Returns the outcome that persisted, or None when this run was not cancelling.
async fn settle_cancelled_in(
    tx: &mut Transaction<'_>,
    run_id: &str,
    status: TerminalStatus,
) -> anyhow::Result<Option<TerminalStatus>> {
    let Some(cancelled) = status.under_cancellation() else {
        return Ok(None);
    };
    let current = repo::lifecycle::agent_run_status_in(tx, run_id)
        .await?
        .map(|raw| parse_status(&raw))
        .transpose()?;
    if current != Some(RunLifecycleState::Cancelling) {
        return Ok(None);
    }
    let message = "Run cancelled.";
    let events = encode_events(&cancelled.events(message))?;
    let won = repo::lifecycle::finish_agent_run_in_transaction(
        tx,
        run_id,
        cancelled,
        Some(message),
        &events,
        None,
        None,
    )
    .await?;
    Ok(won.then_some(cancelled))
}

pub(crate) async fn settle_schedule_in(
    tx: &mut Transaction<'_>,
    run: &str,
    status: TerminalStatus,
) -> anyhow::Result<()> {
    use crate::storage::db::queries::schedules;
    use kanto_contracts::schedules::ScheduleOutcome;
    let Some(facts) = schedules::settlement_facts_in(tx, run).await? else {
        return Ok(());
    };
    let outcome = if status == TerminalStatus::Completed && !facts.error {
        if facts.reported_no_change {
            ScheduleOutcome::NothingChanged
        } else {
            ScheduleOutcome::Done
        }
    } else {
        ScheduleOutcome::Failed
    };
    schedules::save_outcome_in(tx, &facts.id, outcome).await
}

fn terminal_message(status: TerminalStatus, error: Option<&str>) -> String {
    match (status, error) {
        (_, Some(error)) => error.to_owned(),
        (TerminalStatus::Cancelled, None) => "Run cancelled.".to_owned(),
        (TerminalStatus::Interrupted, None) => "Run interrupted.".to_owned(),
        (TerminalStatus::Failed, None) => "Run failed.".to_owned(),
        (TerminalStatus::Completed, None) => String::new(),
    }
}

fn encode_events(events: &[AgentEvent]) -> anyhow::Result<Vec<String>> {
    Ok(events
        .iter()
        .map(serde_json::to_string)
        .collect::<Result<Vec<_>, _>>()?)
}
