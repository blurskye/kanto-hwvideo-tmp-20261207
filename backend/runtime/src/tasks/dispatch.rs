//! Host-owned discovery of committed task attempts and of background worker
//! reports waiting for an idle root. Reuses the existing native execution owner
//! and its queued-only replay rule; never introduces a model loop.
//! The owning daemon joins the loop after closing the runtime's shutdown gate.
use crate::{
    resources::{DispatchLoop, OwnedWork},
    runs::coordinator::{ensure_run_started, RunContext},
    storage::unix_timestamp,
};
use std::time::Duration;

const DISCOVERY_INTERVAL: Duration = Duration::from_millis(250);

pub struct Dispatcher {
    task: DispatchLoop,
}

impl Dispatcher {
    pub fn start(context: &RunContext<'_>) -> Self {
        let capture = context.capture_provider_context();
        let lifecycle = context.handles.lifecycle.clone();
        let task = lifecycle
            .clone()
            .spawn(OwnedWork::Effect, None, async move {
                let context = capture.borrowed();
                let mut after = 0;
                let mut run_after = 0;
                let mut worker_after = 0;
                let mut bot_after = 0;
                loop {
                    match expire_tasks(&context, after).await {
                        Ok(next) => after = next,
                        Err(error) => {
                            tracing::warn!(%error, "Task dispatch reconciliation failed");
                            after = 0;
                        }
                    }
                    match reconcile_runs(&context, run_after).await {
                        Ok(next) => run_after = next,
                        Err(error) => {
                            tracing::warn!(%error, "Accepted run recovery failed");
                            run_after = 0;
                        }
                    }
                    reconcile_follow_ups(&context, &mut worker_after, &mut bot_after).await;
                    tokio::select! {
                        _ = tokio::time::sleep(DISCOVERY_INTERVAL) => {}
                        _ = lifecycle.wait_for_stop() => break,
                    }
                }
            });
        Self {
            task: DispatchLoop::new("Task dispatcher", task),
        }
    }

    pub async fn stop(self, bound: Duration) -> bool {
        self.task.stop(bound).await
    }
}

async fn reconcile_runs(context: &RunContext<'_>, after: i64) -> anyhow::Result<i64> {
    let runs =
        crate::storage::db::queries::runs::root_reports::active_runs_page(context.database, after)
            .await?;
    for (_, run) in &runs {
        if let Err(error) = ensure_run_started(context, run).await {
            tracing::warn!(%run, %error, "Accepted run could not be recovered");
        }
    }
    Ok(runs.last().map_or(0, |(row, _)| *row))
}

/// Run one pass and retain the independent deadline, run and worker cursors.
pub async fn tick(
    context: &RunContext<'_>,
    task_after: i64,
    run_after: i64,
    worker_after: &mut i64,
    bot_after: &mut i64,
) -> anyhow::Result<(i64, i64)> {
    let task_after = expire_tasks(context, task_after).await?;
    let run_after = reconcile_runs(context, run_after).await?;
    reconcile_follow_ups(context, worker_after, bot_after).await;
    Ok((task_after, run_after))
}

async fn expire_tasks(context: &RunContext<'_>, after: i64) -> anyhow::Result<i64> {
    let page = crate::storage::db::queries::tasks::active_page(context.database, after).await?;
    let now = unix_timestamp()? as i64;
    for (task, run, deadline) in &page {
        if *deadline <= now && super::limits::expire(context.database, *task).await? {
            crate::runs::cancellation::request_cancellation(context.database, run).await?;
        }
    }
    Ok(page.last().map_or(0, |row| row.0))
}

async fn reconcile_follow_ups(
    context: &RunContext<'_>,
    worker_after: &mut i64,
    bot_after: &mut i64,
) {
    // Background workers report to a root that may be idle by now: settle a
    // lost worker, wake a root with reports waiting. Not a second executor.
    crate::runs::root_reports::reconcile(context, worker_after).await;
    // Bots a group message named after the first one answer in their turn.
    *bot_after = crate::runs::admission::bot_turns::reconcile(context, *bot_after).await;
}
