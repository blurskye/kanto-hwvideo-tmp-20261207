//! Conditional lifecycle writes, runtime-selection update and terminal
//! settlement. The domain types supplied here (`ActiveStatus`, `TerminalStatus`,
//! `RunPhase`) carry the transition decision; these functions bind it into the
//! conditional SQL and commit events and the task-result outbox atomically.
use crate::runs::lifecycle::{
    ActiveStatus, RunPhase, TerminalStatus, ACTIVE_STATES, PROGRESS_STATES,
};
use crate::storage::db::{Database, Transaction};
use crate::storage::unix_timestamp;
use kanto_contracts::runs::RunLifecycleState;

/// Fixed bind slots keep SQL literal while the domain owns the source set.
/// Repeating an allowed state preserves IN membership without adding a state.
pub(super) fn state_slots(states: &[RunLifecycleState]) -> anyhow::Result<[RunLifecycleState; 3]> {
    anyhow::ensure!(
        !states.is_empty() && states.len() <= 3,
        "Invalid lifecycle source set."
    );
    Ok(std::array::from_fn(|index| {
        states.get(index).copied().unwrap_or(states[0])
    }))
}

/// Raw stored `lifecycle_status`; the domain parses it explicitly so unknown
/// values become errors instead of defaulted outcomes.
pub async fn agent_run_status(database: &Database, run_id: &str) -> anyhow::Result<Option<String>> {
    let q = "select lifecycle_status from agent_runs where id=$1";
    Ok({
        let p = database.pool();
        sqlx::query_scalar(q).bind(run_id).fetch_optional(p).await?
    })
}

pub(crate) async fn running_in(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from agent_runs where id=$1 and lifecycle_status='running' and cancel_requested_at is null)")
        .bind(run).fetch_one(&mut **tx.transaction_mut()).await?)
}

/// The same stored status, read inside the caller's write transaction.
pub async fn agent_run_status_in(
    tx: &mut Transaction<'_>,
    run_id: &str,
) -> anyhow::Result<Option<String>> {
    Ok(
        sqlx::query_scalar("select lifecycle_status from agent_runs where id=$1")
            .bind(run_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?,
    )
}

pub async fn update_agent_run_status(
    database: &Database,
    run_id: &str,
    state: ActiveStatus,
    error: Option<&str>,
) -> anyhow::Result<u64> {
    let now = unix_timestamp()?.to_string();
    let sources = state_slots(state.sources())?;
    let q = "update agent_runs set status=$2,lifecycle_status=$3,error=$4,updated_at=$5 where id=$1 and lifecycle_status in ($6,$7,$8)";
    let changed = {
        let p = database.pool();
        let mut query = sqlx::query(q)
            .bind(run_id)
            .bind(state.legacy())
            .bind(state.state().as_str())
            .bind(error)
            .bind(&now);
        for source in sources {
            query = query.bind(source.as_str());
        }
        query.execute(p).await?.rows_affected()
    };
    if changed > 0 {
        if let Err(error) = crate::storage::db::queries::live::announce_run(database, run_id).await
        {
            tracing::debug!(%error, "A run change was not announced.");
        }
    }
    Ok(changed)
}

pub(crate) async fn update_mcp_phase_in(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<()> {
    let child: Option<bool> = sqlx::query_scalar(
        "with wanted(phase) as (
            select case when exists(select 1 from engine_mcp_calls where run_id=$1 and state='accepted')
                        then 'tool' else 'provider' end
        )
        update agent_runs set phase=(select phase from wanted)
        where id=$1 and lifecycle_status='running' and cancel_requested_at is null
        and phase<>(select phase from wanted) returning parent_run_id is not null",
    )
    .bind(run)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    if child == Some(true) {
        super::super::live::announce_run_change_in(tx, run).await?;
    }
    Ok(())
}

pub(crate) async fn seal_steering_in(tx: &mut Transaction<'_>, run: &str) -> anyhow::Result<()> {
    sqlx::query("update agent_runs set phase=$2 where id=$1 and lifecycle_status='running'")
        .bind(run)
        .bind(RunPhase::Settling.as_str())
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

pub async fn update_agent_run_phase(
    database: &Database,
    run_id: &str,
    phase: RunPhase,
    attempt: i64,
) -> anyhow::Result<()> {
    let now = unix_timestamp()?.to_string();
    let mut tx = database.write_transaction().await?;
    let phase_changed: bool = sqlx::query_scalar(
        "select exists(select 1 from agent_runs where id=$1 and parent_run_id is not null and phase<>$2)",
    )
    .bind(run_id)
    .bind(phase.as_str())
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    let q = "update agent_runs set phase=$2,attempt=$3,updated_at=$4 where id=$1 and lifecycle_status in ($5,$6)";
    let mut query = sqlx::query(q)
        .bind(run_id)
        .bind(phase.as_str())
        .bind(attempt)
        .bind(&now);
    for source in PROGRESS_STATES {
        query = query.bind(source.as_str());
    }
    let changed = query
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed > 0 && phase_changed {
        super::super::live::announce_run_change_in(&mut tx, run_id).await?;
    }
    tx.commit().await
}

/// Bare terminal write for test fixtures. Production settles a root run through
/// `runs::lifecycle::settle`, which commits the same row with its project-work triggers.
#[cfg(test)]
pub async fn finish_agent_run(
    database: &Database,
    run_id: &str,
    status: TerminalStatus,
    error: Option<&str>,
    event_json: &[String],
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let changed =
        finish_agent_run_in_transaction(&mut tx, run_id, status, error, event_json, None, None)
            .await?;
    if !changed {
        tx.rollback().await?;
        return Ok(false);
    }
    tx.commit().await?;
    Ok(true)
}

/// The transactional core of a root or child terminal write: transition the run
/// to its terminal state, append its own terminal events and settle its task-result
/// row and background-worker report, all in the caller's transaction. Returns false
/// without writing when another owner already won the transition.
pub(crate) async fn finish_agent_run_in_transaction(
    tx: &mut Transaction<'_>,
    run_id: &str,
    status: TerminalStatus,
    error: Option<&str>,
    event_json: &[String],
    goal: Option<&kanto_contracts::conversations::ChatGoal>,
    transcript_error: Option<&str>,
) -> anyhow::Result<bool> {
    let now = unix_timestamp()?.to_string();
    let sources = state_slots(status.sources())?;
    let update = "update agent_runs set status=$2,lifecycle_status=$3,phase=$4,error=$5,updated_at=$6 where id=$1 and lifecycle_status in ($7,$8,$9)";
    let mut query = sqlx::query(update)
        .bind(run_id)
        .bind(status.legacy())
        .bind(status.state().as_str())
        .bind(RunPhase::Terminal.as_str())
        .bind(error)
        .bind(&now);
    for source in sources {
        query = query.bind(source.as_str());
    }
    let changed = query
        .execute(&mut **tx.transaction_mut())
        .await?
        .rows_affected();
    if changed == 0 {
        return Ok(false);
    }
    if status == TerminalStatus::Interrupted {
        sqlx::query("insert into messages(chat_id,role,content) select chat_id,'error',$2 from agent_runs where id=$1 and parent_run_id is null")
            .bind(run_id).bind(error.unwrap_or("Run interrupted.")).execute(&mut **tx.transaction_mut()).await?;
    }
    if status == TerminalStatus::Completed {
        if let Some(goal) = goal {
            complete_goal_in(tx, run_id, goal).await?;
        }
    }
    // Capture this run's boundary before another turn can add messages.
    sqlx::query("update agent_runs set settled_through=(select max(m.id) from messages m where m.chat_id=agent_runs.chat_id) where id=$1")
        .bind(run_id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    for event in event_json {
        super::events::append_serialized_in(tx, run_id, event).await?;
    }
    if let Some(message) = transcript_error {
        persist_terminal_error_in(tx, run_id, message).await?;
    }
    crate::storage::db::queries::tasks::delivery::settle(
        tx.transaction_mut(),
        run_id,
        unix_timestamp()? as i64,
    )
    .await?;
    // The same winning terminal owes a background worker's report to the
    // agent that can still read it.
    super::root_reports::publish_in(tx, run_id, unix_timestamp()? as i64).await?;
    crate::runs::lifecycle::settle_schedule_in(tx, run_id, status).await?;
    // Only the winning durable terminal creates attention, in this SAME writer.
    // Legacy missing recipients and cancellation never fabricate failure.
    crate::storage::db::queries::device_notifications::publish_run_settlement(tx, run_id).await?;
    // Devices hear of the end only if this same transaction commits.
    crate::storage::db::queries::live::announce_run_in(tx, run_id).await?;
    Ok(true)
}

/// Link the root's terminal error row in the same transaction as settlement.
async fn persist_terminal_error_in(
    tx: &mut Transaction<'_>,
    run_id: &str,
    message: &str,
) -> anyhow::Result<()> {
    let chat_id: Option<i64> =
        sqlx::query_scalar("select chat_id from agent_runs where id=$1 and parent_run_id is null")
            .bind(run_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if let Some(chat_id) = chat_id {
        let message_id: i64 = sqlx::query_scalar(
            "insert into messages(chat_id,role,content) values($1,'error',$2) returning id",
        )
        .bind(chat_id)
        .bind(message)
        .fetch_one(&mut **tx.transaction_mut())
        .await?;
        sqlx::query("update agent_runs set terminal_message_id=$2,settled_through=$2 where id=$1")
            .bind(run_id)
            .bind(message_id)
            .execute(&mut **tx.transaction_mut())
            .await?;
        sqlx::query("update chats set updated_at=current_timestamp where id=$1")
            .bind(chat_id)
            .execute(&mut **tx.transaction_mut())
            .await?;
        super::super::conversations::sidebar::publish_chat_change(tx, chat_id).await?;
    }
    Ok(())
}

/// Clear only the goal this successful answer completed, with its visible note.
pub(crate) async fn complete_goal_in(
    tx: &mut Transaction<'_>,
    run_id: &str,
    goal: &kanto_contracts::conversations::ChatGoal,
) -> anyhow::Result<()> {
    let changed = sqlx::query("update chat_goals set value=null,revision=revision+1 where chat_id=$1 and revision=$2 and value=$3 and exists(select 1 from agent_runs where id=$4 and chat_id=$1 and depth=0 and lifecycle_status='completed')")
        .bind(goal.chat_id).bind(i64::try_from(goal.revision)?).bind(&goal.value).bind(run_id)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 0 {
        return Ok(());
    }
    let text = format!(
        "Goal complete: {}",
        goal.value.as_deref().unwrap_or_default()
    );
    sqlx::query("insert into messages(chat_id,role,content) values($1,'assistant',$2)")
        .bind(goal.chat_id)
        .bind(&text)
        .execute(&mut **tx.transaction_mut())
        .await?;
    for event in [
        kanto_contracts::runs::AgentEvent::AssistantDelta { text },
        kanto_contracts::runs::AgentEvent::AssistantMessageCompleted,
    ] {
        super::events::append_in(tx, run_id, event).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_sql_slots_preserve_the_exact_domain_source_set() {
        for states in [
            &[RunLifecycleState::Queued][..],
            &[RunLifecycleState::Queued, RunLifecycleState::Running][..],
            &ACTIVE_STATES[..],
        ] {
            let expected: std::collections::BTreeSet<_> =
                states.iter().map(|state| state.as_str()).collect();
            let slots = state_slots(states).unwrap();
            let actual: std::collections::BTreeSet<_> =
                slots.iter().map(|state| state.as_str()).collect();
            assert_eq!(actual, expected);
        }
        assert!(state_slots(&[]).is_err());
        assert!(state_slots(&[RunLifecycleState::Queued; 4]).is_err());
    }
}
