//! Read-only committed run facts under the original authenticated request.
//! No admission, startup, recovery, cancellation, budget or execution effects.
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    storage::db::{queries::runs::observation as queries, Transaction},
};
use kanto_contracts::runs::{ActiveAgentRun, RunLifecycleState, SequencedAgentEvent};

pub struct Observation {
    pub status: RunLifecycleState,
    pub event: Option<SequencedAgentEvent>,
}

async fn scoped_state(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    run: &str,
    tx: &mut Transaction<'_>,
) -> anyhow::Result<RunLifecycleState> {
    anyhow::ensure!(
        caller.runtime_matches(resources) && caller.principal().is_admin(),
        "Run observation caller belongs to another runtime."
    );
    let state = queries::scoped_state_in(tx, caller.principal().user_id(), run)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Run is unavailable to the current owner."))?;
    crate::runs::lifecycle::parse_status(&state)
}
async fn authorized_state(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    run: &str,
    tx: &mut Transaction<'_>,
) -> anyhow::Result<RunLifecycleState> {
    anyhow::ensure!(
        caller.runtime_matches(resources),
        "Run observation caller belongs to another runtime."
    );
    caller.verify_in_transaction(tx).await?;
    scoped_state(resources, caller, run, tx).await
}

/// Backend-only, non-cloneable original stream custody. It can be created only
/// while admission is open, is bound to one exact run, and retains the original
/// physical resources/caller through terminal drain. No Debug/serde/grant view.
pub struct RetainedReader {
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    run: String,
}
pub async fn retain(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    run: &str,
) -> anyhow::Result<RetainedReader> {
    let mut tx = resources.store.database.transaction().await?;
    authorized_state(resources, caller, run, &mut tx).await?;
    drop(tx);
    let mut current = resources.store.database.transaction().await?;
    authorized_state(resources, caller, run, &mut current).await?;
    Ok(RetainedReader {
        resources: resources.clone(),
        caller: caller.clone(),
        run: run.into(),
    })
}
impl RetainedReader {
    /// Stopping new work does not discard the owned subscription's committed
    /// terminal facts. Revocation/expiry/owner ABA still deny every pull, both
    /// before and after its bounded row read. No latest-run or caller fallback.
    pub async fn next(&self, after: i64) -> anyhow::Result<Observation> {
        anyhow::ensure!(after >= 0, "Invalid run observation cursor.");
        let mut tx = self.resources.store.database.transaction().await?;
        self.caller
            .verify_retained_observation_in_transaction(&mut tx)
            .await?;
        let status = scoped_state(&self.resources, &self.caller, &self.run, &mut tx).await?;
        let event = decoded_event(&mut tx, &self.run, after).await?;
        // Do not mistake an older SQLite read snapshot for today's authority
        // after the row await. Preserve event/status from their SAME snapshot,
        // then independently recheck original custody and ownership before
        // publishing; this cannot mint a reader or substitute another run.
        drop(tx);
        let mut current = self.resources.store.database.transaction().await?;
        self.caller
            .verify_retained_observation_in_transaction(&mut current)
            .await?;
        scoped_state(&self.resources, &self.caller, &self.run, &mut current).await?;
        Ok(Observation { status, event })
    }
}
async fn decoded_event(
    tx: &mut Transaction<'_>,
    run: &str,
    after: i64,
) -> anyhow::Result<Option<SequencedAgentEvent>> {
    queries::next_event_in(tx, run, after)
        .await?
        .map(|(sequence, raw)| {
            anyhow::ensure!(
                sequence > after,
                "Run observation sequence did not advance."
            );
            Ok(SequencedAgentEvent {
                sequence,
                event: serde_json::from_str(&raw)?,
            })
        })
        .transpose()
}

/// Exact accepted run only, including terminal runs. Never performs latest-run
/// substitution or startup. Transcript/replay cursors share the authorized read.
pub async fn snapshot(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    run: &str,
) -> anyhow::Result<ActiveAgentRun> {
    let mut tx = resources.store.database.transaction().await?;
    let status = authorized_state(resources, caller, run, &mut tx).await?;
    let snapshot = snapshot_in(&mut tx, run, status).await?;
    drop(tx);
    let mut current = resources.store.database.transaction().await?;
    authorized_state(resources, caller, run, &mut current).await?;
    Ok(snapshot)
}

pub(super) async fn snapshot_in(
    tx: &mut Transaction<'_>,
    run: &str,
    status: RunLifecycleState,
) -> anyhow::Result<ActiveAgentRun> {
    let (chat_id, snapshot_sequence, transcript_message_id, replay_after, mode) =
        queries::snapshot_in(tx, run)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Run snapshot is unavailable."))?;
    let snapshot = kanto_contracts::runs::ActiveAgentRun {
        run_id: run.into(),
        chat_id,
        status,
        mode: serde_json::from_value(serde_json::Value::String(mode))?,
        snapshot_sequence,
        transcript_message_id,
        replay_after,
        pending_questions: crate::storage::db::queries::runs::questions::pending_in(tx, run)
            .await?,
    };
    anyhow::ensure!(snapshot.has_valid_bounds(), "Invalid run snapshot.");
    Ok(snapshot)
}

#[cfg(test)]
mod tests;
