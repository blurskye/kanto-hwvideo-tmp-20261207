//! One daemon-owned occurrence timer; only the supplied installed common task
//! admission may accept work. No reconstructed uninstalled context/agent loop.
use super::{
    admission::{ScheduleAdmission, ScheduledSubmission},
    calendar::{iana::IanaCalendar, Calendar},
    claim_due, q, Failure,
};
use crate::{
    identity::{IdentityService, Principal},
    resources::{DispatchLoop, OwnedWork, RuntimeLifecycle},
    runs::coordinator::RunContext,
    storage::{db::Database, unix_timestamp},
};
use kanto_contracts::schedules::{OccurrenceState, ScheduleOutcome, ScheduleSelection};
use std::{sync::Arc, time::Duration};
#[cfg(test)]
mod tests;
pub struct Dispatcher {
    task: DispatchLoop,
}
impl Dispatcher {
    /// Admission closure retains daemon's installed hooks/tool policy/resources.
    /// Caller must call ScheduledSubmission::freeze in the task acceptance writer.
    pub fn start(context: &RunContext<'_>, admission: ScheduleAdmission) -> Self {
        Self::start_with_calendar(context, Arc::new(IanaCalendar), admission)
    }
    pub fn start_with_calendar(
        context: &RunContext<'_>,
        calendar: Arc<dyn Calendar>,
        admission: ScheduleAdmission,
    ) -> Self {
        let database = context.database.clone();
        let resume_context = context.capture_provider_context();
        let lifecycle = context.handles.lifecycle.clone();
        let owner = lifecycle.clone();
        let task = owner.spawn(OwnedWork::Effect, None, async move {
            let due = async {
                let online_since = match unix_timestamp() {
                    Ok(now) => now as i64,
                    Err(error) => {
                        tracing::warn!(%error, "Schedule startup clock could not be read");
                        return;
                    }
                };
                let mut after = String::new();
                while !lifecycle.is_stopping() {
                    let result = async {
                        observe_due_at(
                            &database,
                            &lifecycle,
                            calendar.as_ref(),
                            &after,
                            unix_timestamp()? as i64,
                            online_since,
                        )
                        .await
                    }
                    .await;
                    match result {
                        Ok(next) => after = next,
                        Err(error) => {
                            tracing::warn!(%error, "Schedule due discovery could not be confirmed");
                            after.clear();
                        }
                    }
                    if !wait_for_tick(&lifecycle).await {
                        break;
                    }
                }
            };
            let ready = async {
                let mut after = 0;
                let mut receipt_after = 0;
                let mut resume_after = 0;
                while !lifecycle.is_stopping() {
                    // Only this loop may reconcile absent tasks, and only
                    // between admission attempts.
                    match q::recover(&database, receipt_after).await {
                        Ok(next) => receipt_after = next,
                        Err(error) => {
                            tracing::warn!(%error, "Schedule reconciliation could not be confirmed");
                        }
                    }
                    if let Err(error) = q::resolve_absent_after_restart(&database).await {
                        tracing::warn!(%error, "Absent schedule admissions could not be resolved");
                    }
                    match admit_ready(&database, &lifecycle, &admission, after).await {
                        Ok(next) => after = next,
                        Err(error) => {
                            tracing::warn!(%error, "Schedule admission discovery could not be confirmed");
                            after = 0;
                        }
                    }
                    let resume = async {
                        crate::runs::admission::resume::tick_at(
                            &resume_context.borrowed(),
                            unix_timestamp()? as i64,
                            &mut resume_after,
                        )
                        .await
                    };
                    if resume.await.is_err() {
                        tracing::debug!("Reset continuation discovery could not be confirmed");
                    }
                    if !wait_for_tick(&lifecycle).await {
                        break;
                    }
                }
            };
            tokio::join!(due, ready);
        });
        Self {
            task: DispatchLoop::new("Schedule dispatcher", task),
        }
    }

    pub async fn stop(self, bound: Duration) -> bool {
        self.task.stop(bound).await
    }
}
async fn wait_for_tick(lifecycle: &RuntimeLifecycle) -> bool {
    tokio::select! {
        _ = tokio::time::sleep(Duration::from_secs(1)) => true,
        _ = lifecycle.wait_for_stop() => false,
    }
}

async fn observe_due_at(
    database: &Database,
    lifecycle: &RuntimeLifecycle,
    calendar: &dyn Calendar,
    after: &str,
    now: i64,
    online_since: i64,
) -> anyhow::Result<String> {
    let mut next = String::new();
    for (id, row) in q::due_page(database, now, after).await? {
        if lifecycle.is_stopping() {
            break;
        }
        next = id;
        match row {
            Ok(row) => {
                if let Err(error) = claim_due(database, calendar, &row, now, online_since).await {
                    tracing::warn!(schedule_id=%next, %error, "Schedule due calculation/claim could not be confirmed");
                }
            }
            Err(error) => {
                tracing::warn!(schedule_id=%next, %error, "Ignoring an unreadable due schedule");
            }
        }
    }
    Ok(next)
}

async fn admit_ready(
    database: &Database,
    lifecycle: &Arc<RuntimeLifecycle>,
    admission: &ScheduleAdmission,
    after: i64,
) -> anyhow::Result<i64> {
    let mut next = 0;
    for (sequence, id, occurrence) in q::ready_page(database, after).await? {
        if lifecycle.is_stopping() {
            break;
        }
        next = sequence;
        let result = match occurrence {
            Ok(occurrence) => admit_occurrence(database, lifecycle, admission, &occurrence).await,
            Err(error) => {
                tracing::warn!(occurrence_id=%id, %error, "Ignoring an unreadable queued occurrence");
                async {
                    let Some(_admission) = lifecycle.try_admit() else {
                        return Ok(());
                    };
                    let mut tx = database.write_transaction().await?;
                    block_unreadable_occurrence(&mut tx, &id).await?;
                    tx.commit().await
                }
                .await
            }
        };
        if let Err(error) = result {
            tracing::warn!(occurrence_id=%id, %error, "Schedule admission reconciliation could not be confirmed");
        }
    }
    Ok(next)
}

async fn block_unreadable_occurrence(
    tx: &mut crate::storage::db::Transaction<'_>,
    id: &str,
) -> anyhow::Result<()> {
    q::mark(
        tx,
        id,
        OccurrenceState::Queued,
        OccurrenceState::Blocked,
        Some("Saved schedule data could not be read."),
    )
    .await?;
    Ok(())
}

async fn admit_occurrence(
    database: &Database,
    lifecycle: &Arc<RuntimeLifecycle>,
    admission: &ScheduleAdmission,
    occurrence: &q::Occurrence,
) -> anyhow::Result<()> {
    let Some(_admission) = lifecycle.try_admit() else {
        return Ok(());
    };
    let mut tx = database.write_transaction().await?;
    let current =
        match q::find_occurrence(&mut tx, &occurrence.principal, &occurrence.view.id).await {
            Err(error) if error.is::<q::InvalidDefinition>() => {
                block_unreadable_occurrence(&mut tx, &occurrence.view.id).await?;
                return tx.commit().await;
            }
            result => result?.ok_or(Failure::Unavailable)?,
        };
    if current.view.state != OccurrenceState::Queued {
        return Ok(());
    }
    if !q::enabled(&mut tx, &current.principal).await? {
        q::mark(
            &mut tx,
            &current.view.id,
            OccurrenceState::Queued,
            OccurrenceState::Blocked,
            Some("Schedule owner was revoked before normal admission."),
        )
        .await?;
        tx.commit().await?;
        return Ok(());
    }
    let schedule = match q::load(&mut tx, &current.principal, &current.view.schedule_id).await {
        Err(error) if error.is::<q::InvalidDefinition>() => {
            block_unreadable_occurrence(&mut tx, &current.view.id).await?;
            return tx.commit().await;
        }
        result => result?,
    };
    if schedule.as_ref().is_none_or(|s| {
        s.retired
            || s.revision != current.view.schedule_revision
            || (s.definition.paused && !current.view.manual)
    }) {
        q::mark(
            &mut tx,
            &current.view.id,
            OccurrenceState::Queued,
            OccurrenceState::Skipped,
            Some("Schedule changed or was paused before admission."),
        )
        .await?;
        tx.commit().await?;
        return Ok(());
    }
    if q::active(&mut tx, &current.view.schedule_id).await? {
        return Ok(());
    }
    let submission = match ScheduledSubmission::capture(&mut tx, current.clone()).await {
        Ok(s) => s,
        Err(_) => {
            q::mark(
                &mut tx,
                &current.view.id,
                OccurrenceState::Queued,
                OccurrenceState::Blocked,
                None,
            )
            .await?;
            tx.commit().await?;
            return Ok(());
        }
    };
    if !q::begin_admission(&mut tx, &current).await? {
        return Ok(());
    }
    tx.commit().await?;
    let role = IdentityService::new(database.clone())
        .user_role(&current.principal)
        .await?;
    let Some(role) = role.filter(|r| r == "admin") else {
        mark(
            database,
            &current.view.id,
            OccurrenceState::Blocked,
            "Schedule owner was revoked before normal admission.",
        )
        .await?;
        return Ok(());
    };
    // Saved schedule owner authenticated by current runtime identity, NOT an
    // external connector sender and NOT a caller-asserted administrator label.
    let principal = Principal::verified(current.principal.clone(), role);
    if needs_sign_in(database, &principal, &current.definition.selection).await? {
        mark(
            database,
            &current.view.id,
            OccurrenceState::Blocked,
            "Sign in to the provider.",
        )
        .await?;
        return Ok(());
    }
    if let Err(error) = super::check_run(database, &principal, &current.definition).await {
        if let Some(Failure::Unsupported(reason) | Failure::Invalid(reason)) =
            error.downcast_ref::<Failure>()
        {
            mark(database, &current.view.id, OccurrenceState::Blocked, reason).await?;
        } else {
            settle_failed_admission(database, &current, &principal).await?;
        }
        return Ok(());
    }
    if lifecycle.is_stopping() {
        mark(
            database,
            &current.view.id,
            OccurrenceState::Queued,
            "Runtime stopped before common admission; safe queued intent retained.",
        )
        .await?;
        return Ok(());
    }
    match admission(principal.clone(), submission).await {
        Ok(handle) => q::bind_work(database, &current.view.id, &handle).await?,
        Err(_) => settle_failed_admission(database, &current, &principal).await?,
    }
    Ok(())
}

/// A missing credential or an account awaiting claim is a human prerequisite,
/// not a failed provider request. Do not diagnose another owner's account.
async fn needs_sign_in(
    database: &Database,
    principal: &Principal,
    selection: &ScheduleSelection,
) -> anyhow::Result<bool> {
    use crate::storage::db::queries::providers;
    let ScheduleSelection::Direct {
        provider_id,
        account_id,
        ..
    } = selection
    else {
        return Ok(false);
    };
    let Some(account) = providers::account(database, provider_id, account_id).await? else {
        return Ok(false);
    };
    let owner = providers::account_owner(database, account_id).await?;
    Ok(match owner.as_deref() {
        None => true,
        Some(owner) if owner == principal.user_id() => {
            !crate::providers::accounts::service::account_view(account).credential_present
        }
        _ => false,
    })
}

/// A failed admission may still have committed its task before it failed. The
/// task is looked up by the occurrence's operation ID: found means accepted, and
/// absent means nothing was accepted, so the occurrence fails instead of
/// waiting for a restart.
async fn settle_failed_admission(
    database: &Database,
    occurrence: &q::Occurrence,
    principal: &Principal,
) -> anyhow::Result<()> {
    // Same identity as the task writer, including any pinned workflow version.
    let found = match super::request_hash(&occurrence.definition) {
        Ok(hash) => {
            crate::tasks::reconcile_submission(database, principal, &occurrence.operation, &hash)
                .await
        }
        Err(error) => Err(error),
    };
    match found {
        Ok(Some(handle)) => q::bind_work(database, &occurrence.view.id, &handle).await,
        Ok(None) => {
            let mut tx = database.write_transaction().await?;
            let paused = !occurrence.view.manual
                && q::load(&mut tx, &occurrence.principal, &occurrence.view.schedule_id)
                    .await?
                    .is_some_and(|schedule| schedule.definition.paused);
            if paused {
                q::mark(&mut tx, &occurrence.view.id, OccurrenceState::Admitting,
                    OccurrenceState::Skipped, Some("Schedule paused before the run could start.")).await?;
            } else {
                tracing::debug!(occurrence_id=%occurrence.view.id, "Scheduled admission failed");
                if q::mark(&mut tx, &occurrence.view.id, OccurrenceState::Admitting,
                    OccurrenceState::Blocked, Some("The run could not start.")).await? {
                    q::save_outcome_in(&mut tx, &occurrence.view.id, ScheduleOutcome::Failed).await?;
                }
            }
            tx.commit().await
        }
        Err(_) => {
            mark(database, &occurrence.view.id, OccurrenceState::CheckingAdmission, "Common acceptance outcome is unconfirmed. Reconcile the same occurrence/task identity; no prompt was replayed.").await
        }
    }
}
async fn mark(
    database: &Database,
    id: &str,
    to: OccurrenceState,
    reason: &str,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    q::mark(&mut tx, id, OccurrenceState::Admitting, to, Some(reason)).await?;
    tx.commit().await
}
