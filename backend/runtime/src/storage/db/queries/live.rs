//! Reads that tell a person's connected devices what changed: who owns a run, what
//! state it is in, and who owns a connection. Writers call these beside the change
//! itself; the signal reaches devices only after the change commits.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::{events::AppEvent, runs::RunLifecycleState};

type RunRow = (Option<String>, i64, String, Option<String>, bool);
const RUN_SQL: &str = "select case when json_valid(request_json) then case when json_type(request_json,'$.execution_principal')='text' then json_extract(request_json,'$.execution_principal') end end,chat_id,lifecycle_status,phase,parent_run_id is null from agent_runs where id=$1";
const WORKERS_SQL: &str = "select case when json_valid(root.request_json) then case when json_type(root.request_json,'$.execution_principal')='text' then json_extract(root.request_json,'$.execution_principal') end end,root.chat_id from agent_runs child join agent_runs root on root.id=child.root_run_id where child.id=$1 and root.parent_run_id is null";

fn run_change(
    run_id: &str,
    chat_id: i64,
    status: RunLifecycleState,
    phase: Option<String>,
) -> AppEvent {
    AppEvent::RunChanged {
        run_id: run_id.to_owned(),
        chat_id,
        status,
        step: phase.filter(|_| status.is_active()),
    }
}

async fn worker_change<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    run_id: &str,
) -> anyhow::Result<Option<(String, AppEvent)>> {
    let row: Option<(Option<String>, i64)> = sqlx::query_as(WORKERS_SQL)
        .bind(run_id)
        .fetch_optional(executor)
        .await?;
    Ok(row
        .and_then(|(principal, chat_id)| Some((principal?, AppEvent::WorkersChanged { chat_id }))))
}

/// Queue the run's new state for its owner. A run that ended also queues its
/// settlement and a root ending marks the owner's attention list.
pub(crate) async fn announce_run_in(tx: &mut Transaction<'_>, run_id: &str) -> anyhow::Result<()> {
    publish_run_in(tx, run_id, true).await
}

/// A change to an already-settled run must not publish another settlement.
pub(crate) async fn announce_run_change_in(
    tx: &mut Transaction<'_>,
    run_id: &str,
) -> anyhow::Result<()> {
    publish_run_in(tx, run_id, false).await
}

async fn publish_run_in(
    tx: &mut Transaction<'_>,
    run_id: &str,
    include_settlement: bool,
) -> anyhow::Result<()> {
    let row: Option<RunRow> = sqlx::query_as(RUN_SQL)
        .bind(run_id)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    tx.wake_run(run_id);
    let Some((principal, chat_id, status, phase, is_root)) = row else {
        return Ok(());
    };
    if !is_root {
        if let Some((owner, event)) = worker_change(&mut **tx.transaction_mut(), run_id).await? {
            tx.publish(&owner, event);
        }
    }
    let (Some(principal), Ok(status)) = (principal, status.parse::<RunLifecycleState>()) else {
        return Ok(());
    };
    if is_root {
        tx.publish(&principal, run_change(run_id, chat_id, status, phase));
    }
    if include_settlement && !status.is_active() {
        let schedule_outcome = super::schedules::outcome_for_run_in(tx, run_id).await?;
        tx.publish(
            &principal,
            AppEvent::RunSettled {
                run_id: run_id.to_owned(),
                schedule_outcome,
            },
        );
        if is_root {
            tx.touch(&principal);
        }
    }
    Ok(())
}

/// The same for a write that has already committed on its own.
pub(crate) async fn announce_run(database: &Database, run_id: &str) -> anyhow::Result<()> {
    let row: Option<RunRow> = sqlx::query_as(RUN_SQL)
        .bind(run_id)
        .fetch_optional(database.pool())
        .await?;
    database.signals().wake_run(run_id);
    match row {
        Some((Some(principal), chat_id, status, phase, true)) => {
            if let Ok(status) = status.parse() {
                database
                    .signals()
                    .publish(&principal, run_change(run_id, chat_id, status, phase));
            }
        }
        Some((_, _, _, _, false)) => {
            if let Some((principal, event)) = worker_change(database.pool(), run_id).await? {
                database.signals().publish(&principal, event);
            }
        }
        _ => {}
    }
    Ok(())
}

/// The person a run belongs to, from the request it was accepted with.
pub(crate) async fn run_owner_in(
    tx: &mut Transaction<'_>,
    run_id: &str,
) -> anyhow::Result<Option<String>> {
    let owner: Option<Option<String>> = sqlx::query_scalar("select case when json_valid(request_json) then case when json_type(request_json,'$.execution_principal')='text' then json_extract(request_json,'$.execution_principal') end end from agent_runs where id=$1")
        .bind(run_id)
        .fetch_optional(&mut **tx.transaction_mut())
        .await?;
    Ok(owner.flatten())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runs::lifecycle::mark_running;
    use crate::storage::db::{queries::runs::fixture, test_support::Fixture};
    use tokio::sync::broadcast::error::TryRecvError;

    #[tokio::test]
    async fn worker_changes_reach_only_the_root_chat_owner_after_commit() {
        let fixture = Fixture::sqlite().await;
        let db = &fixture.database;
        let mut events = db.signals().subscribe();
        fixture::insert_agent_run(db, "root", 1, r#"{"execution_principal":"root-owner"}"#)
            .await
            .unwrap();
        assert!(mark_running(db, "root").await.unwrap());
        let root = events.try_recv().unwrap();
        assert_eq!(root.principal, "root-owner");
        assert!(matches!(
            root.event,
            AppEvent::RunChanged {
                chat_id: 1,
                status: RunLifecycleState::Running,
                ..
            }
        ));
        assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));

        let mut tx = db.write_transaction().await.unwrap();
        let chat =
            crate::storage::db::queries::runs::children::insert_chat(&mut tx, "Worker", None)
                .await
                .unwrap();
        assert_ne!(chat, 1);
        crate::storage::db::queries::runs::children::insert_child_run(
            &mut tx,
            "child",
            chat,
            r#"{"execution_principal":"child-owner"}"#,
            "root",
            "root",
            1,
        )
        .await
        .unwrap();
        announce_run_change_in(&mut tx, "child").await.unwrap();
        assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
        tx.commit().await.unwrap();
        for running in [false, true] {
            if running {
                assert!(mark_running(db, "child").await.unwrap());
            }
            let child = events.try_recv().unwrap();
            assert_eq!(child.principal, "root-owner");
            assert_eq!(child.event, AppEvent::WorkersChanged { chat_id: 1 });
            assert!(matches!(events.try_recv(), Err(TryRecvError::Empty)));
        }
    }
}
