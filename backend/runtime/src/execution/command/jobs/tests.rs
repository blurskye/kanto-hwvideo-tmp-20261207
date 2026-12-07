//! Exercise the actual background-job owner; no subprocess or provider is started.
use super::*;
use crate::runs::lifecycle::{self, TerminalStatus};
use crate::storage::db::{queries::runs, test_support};
use kanto_contracts::tools::project::CommandOutcome;

#[tokio::test]
async fn completion_retries_a_failed_database_write_without_rerunning_command() {
    let fixture = test_support::Fixture::sqlite().await;
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;
    runs::submissions::fixture::insert_agent_run(database, "run", 1, "{}")
        .await
        .unwrap();
    let store = crate::storage::installed::DurableStore::from_test_database(
        database.clone(),
        fixture.root.clone(),
    );
    let resources = crate::resources::RuntimeResources::from_store(store, &fixture.root).unwrap();
    let pool = database.sqlite_pool().unwrap();
    let failed = Arc::new(tokio::sync::Notify::new());
    let mut connections = Vec::new();
    // Register the observer on each pool connection, regardless of which
    // connection is selected for the finish transaction.
    for _ in 0..pool.options().get_max_connections() {
        let mut connection = pool.acquire().await.unwrap();
        {
            let mut handle = connection.lock_handle().await.unwrap();
            // SAFETY: SQLx grants exclusive access through the handle; the
            // non-owning rusqlite wrapper does not close the connection.
            let sqlite = unsafe {
                rusqlite::Connection::from_handle(handle.as_raw_handle().as_ptr().cast())
            }
            .unwrap();
            let failed = failed.clone();
            sqlite
                .create_scalar_function(
                    "observe_failed_finish",
                    0,
                    rusqlite::functions::FunctionFlags::SQLITE_UTF8,
                    move |_| {
                        failed.notify_one();
                        Ok(0)
                    },
                )
                .unwrap();
        }
        connections.push(connection);
    }
    drop(connections);
    sqlx::query("create trigger fail_finish before update of status on background_jobs begin select observe_failed_finish(); select raise(abort, 'temporary failure'); end")
        .execute(pool).await.unwrap();
    let id = start(
        database,
        &resources.handles,
        1,
        "run",
        "owner",
        &RunCommand {
            command: "finished fixture".into(),
            cwd: ".".into(),
            background: true,
            timeout_seconds: Some(30),
            notify: None,
        },
        |_| async {
            Ok(CommandResult {
                outcome: CommandOutcome {
                    scope: "fixture".into(),
                    status: CommandStatus::Exited,
                    exit_code: Some(0),
                    signal: None,
                    stdout_bytes: 0,
                    stderr_bytes: 0,
                    output_lossy: false,
                    output_truncated: false,
                    cleanup_confirmed: true,
                },
                stdout: String::new(),
                stderr: String::new(),
                detail: None,
            })
        },
    )
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), failed.notified())
        .await
        .expect("the real finish write should hit the failure trigger");
    let active = resources
        .handles
        .jobs
        .running
        .lock()
        .unwrap()
        .get(&id)
        .unwrap()
        .clone();
    assert!(!*active.finished.borrow());
    assert_eq!(
        queries::get(database, 1, &id).await.unwrap().job.status,
        "running"
    );
    sqlx::query("drop trigger fail_finish")
        .execute(database.sqlite_pool().unwrap())
        .await
        .unwrap();
    tokio::time::timeout(
        Duration::from_secs(5),
        active.finished.subscribe().wait_for(|done| *done),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(
        queries::get(database, 1, &id).await.unwrap().job.status,
        "exited"
    );
    let reports: i64 = sqlx::query_scalar("select count(*) from root_reports where job_id=$1")
        .bind(&id)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(reports, 1);
    assert!(resources
        .shutdown_owned_work(Duration::from_secs(3))
        .await
        .clean());
}

#[tokio::test]
async fn subtree_stop_waits_for_command_cleanup_after_starting_worker_completed() {
    stop_waits_for_cleanup(false).await;
}

#[tokio::test]
async fn continuation_stop_waits_for_a_predecessor_workers_command_cleanup() {
    stop_waits_for_cleanup(true).await;
}

async fn stop_waits_for_cleanup(continued: bool) {
    let fixture = test_support::Fixture::sqlite().await;
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;
    runs::submissions::fixture::insert_agent_run(database, "script", 1, "{}")
        .await
        .unwrap();
    test_support::seed_chat(database, 2).await;
    runs::submissions::fixture::insert_agent_run_with_parent(
        database,
        "worker",
        2,
        "{}",
        Some("script"),
        "script",
        1,
    )
    .await
    .unwrap();
    for id in ["script", "worker"] {
        lifecycle::mark_running(database, id).await.unwrap();
    }
    let store = crate::storage::installed::DurableStore::from_test_database(
        database.clone(),
        fixture.root.clone(),
    );
    let resources = crate::resources::RuntimeResources::from_store(store, &fixture.root).unwrap();
    let stopped = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let saw_stop = stopped.clone();
    let cleanup = release.clone();
    let id = start(
        database,
        &resources.handles,
        2,
        "worker",
        "owner",
        &RunCommand {
            command: "owned fixture".into(),
            cwd: ".".into(),
            background: true,
            timeout_seconds: Some(30),
            notify: None,
        },
        move |mut stop| async move {
            stop.wait_for(|stopped| *stopped).await?;
            saw_stop.notify_one();
            cleanup.notified().await;
            Ok(CommandResult {
                outcome: CommandOutcome {
                    scope: "fixture".into(),
                    status: CommandStatus::Cancelled,
                    exit_code: None,
                    signal: None,
                    stdout_bytes: 0,
                    stderr_bytes: 0,
                    output_lossy: false,
                    output_truncated: false,
                    cleanup_confirmed: true,
                },
                stdout: String::new(),
                stderr: String::new(),
                detail: None,
            })
        },
    )
    .await
    .unwrap();
    lifecycle::settle(database, "worker", TerminalStatus::Completed, None)
        .await
        .unwrap();
    let root = if continued {
        lifecycle::settle(database, "script", TerminalStatus::Completed, None)
            .await
            .unwrap();
        let mut tx = database.write_transaction().await.unwrap();
        runs::root_reports::insert_continuation_in(&mut tx, "continued", 1, "{}", "script")
            .await
            .unwrap();
        tx.commit().await.unwrap();
        lifecycle::mark_running(database, "continued")
            .await
            .unwrap();
        "continued"
    } else {
        "script"
    };
    let settlement = settle_subtree(database, &resources.handles, root, true);
    tokio::pin!(settlement);
    let stop_observed = tokio::time::timeout(Duration::from_secs(3), async {
        tokio::select! {
            result = &mut settlement => Err(result),
            _ = stopped.notified() => Ok(()),
        }
    })
    .await;
    if !matches!(&stop_observed, Ok(Ok(()))) {
        let active = resources
            .handles
            .jobs
            .running
            .lock()
            .unwrap()
            .get(&id)
            .cloned();
        if let Some(active) = active {
            active.stop.send_replace(true);
        }
        release.notify_one();
        panic!("settlement must signal stop and wait for cleanup: {stop_observed:?}");
    }
    let stored = queries::get(database, 2, &id).await;
    release.notify_one();
    assert_eq!(stored.unwrap().job.status, "running");
    tokio::time::timeout(Duration::from_secs(3), &mut settlement)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        queries::get(database, 2, &id).await.unwrap().job.status,
        "stopped"
    );
    assert!(resources
        .shutdown_owned_work(Duration::from_secs(3))
        .await
        .clean());
    std::fs::remove_dir_all(fixture.root).unwrap();
}
