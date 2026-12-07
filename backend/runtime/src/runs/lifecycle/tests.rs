//! Table-driven lifecycle transition, cancellation-race, legacy-derivation and
//! terminal/task-result atomicity tests on disposable SQLite databases.
use super::*;
use crate::storage::db::{queries::runs as repo, test_support, test_support::Fixture};
use kanto_contracts::runs::RunLifecycleState;

/// Mirror of the documented derived legacy column. Production writes must
/// satisfy it; nothing in the domain reads the legacy column as authority.
fn derived_legacy(state: RunLifecycleState) -> &'static str {
    match state {
        RunLifecycleState::Queued => "queued",
        RunLifecycleState::Running | RunLifecycleState::Cancelling => "running",
        RunLifecycleState::Completed => "completed",
        RunLifecycleState::Failed
        | RunLifecycleState::Cancelled
        | RunLifecycleState::Interrupted => "failed",
    }
}

async fn run_in_state(database: &Database, id: &str, state: RunLifecycleState) {
    repo::submissions::fixture::insert_agent_run(database, id, 1, "{}")
        .await
        .unwrap();
    match state {
        RunLifecycleState::Queued => {}
        RunLifecycleState::Running => {
            mark_running(database, id).await.unwrap();
        }
        RunLifecycleState::Cancelling => {
            mark_running(database, id).await.unwrap();
            crate::runs::cancellation::request_cancellation(database, id)
                .await
                .unwrap();
        }
        terminal => {
            mark_running(database, id).await.unwrap();
            settle(
                database,
                id,
                terminal_status(terminal).unwrap(),
                Some("fixture"),
            )
            .await
            .unwrap();
        }
    }
    assert_eq!(status(database, id).await.unwrap(), Some(state));
}

#[tokio::test]
async fn goal_completion_commits_only_with_winning_success() {
    for (id, terminal, cancel, changed) in [
        ("goal-success", TerminalStatus::Completed, false, false),
        ("goal-failed", TerminalStatus::Failed, false, false),
        ("goal-cancelled", TerminalStatus::Completed, true, false),
        ("goal-edited", TerminalStatus::Completed, false, true),
    ] {
        let f = Fixture::sqlite().await;
        let db = &f.database;
        use crate::storage::db::queries::conversations::goals::save_chat_goal;

        let mut tx = db.write_transaction().await.unwrap();
        let goal = save_chat_goal(&mut tx, 1, 0, Some("Finish the parser"))
            .await
            .unwrap()
            .unwrap();
        tx.commit().await.unwrap();
        run_in_state(db, id, RunLifecycleState::Running).await;
        if cancel {
            crate::runs::cancellation::request_cancellation(db, id)
                .await
                .unwrap();
        }
        if changed {
            let mut tx = db.write_transaction().await.unwrap();
            save_chat_goal(&mut tx, 1, goal.revision, Some("New goal"))
                .await
                .unwrap()
                .unwrap();
            tx.commit().await.unwrap();
        }
        assert!(settle_with_goal(db, id, terminal, None, Some(&goal))
            .await
            .unwrap());
        let complete = terminal == TerminalStatus::Completed && !cancel && !changed;
        let saved = crate::conversations::goals::load_chat_goal(db, 1)
            .await
            .unwrap();
        assert_eq!(saved.value.is_none(), complete);
        let notes: i64 = sqlx::query_scalar(
            "select count(*) from messages where content like 'Goal complete:%'",
        )
        .fetch_one(db.sqlite_pool().unwrap())
        .await
        .unwrap();
        assert_eq!(notes, i64::from(complete));
        let events = crate::runs::events::events_after(db, id, 0).await.unwrap();
        if complete {
            let note = events.iter().position(|(_, event)| matches!(event, AgentEvent::AssistantDelta { text } if text.starts_with("Goal complete:"))).unwrap();
            let done = events
                .iter()
                .position(|(_, event)| matches!(event, AgentEvent::Done))
                .unwrap();
            assert!(note < done);
        }
    }
}

#[test]
fn lifecycle_states_round_trip_and_unknown_values_fail_explicitly() {
    for state in RunLifecycleState::ALL {
        assert_eq!(parse_status(state.as_str()).unwrap(), state);
        assert_eq!(state.as_str().parse::<RunLifecycleState>().unwrap(), state);
    }
    for unknown in ["", "COMPLETED", "done", "succeeded", "cancelled "] {
        assert!(parse_status(unknown).is_err(), "{unknown} must not parse");
    }
}

#[test]
fn terminal_and_replay_meanings_are_explicit() {
    let expected_terminal = [
        (RunLifecycleState::Queued, false),
        (RunLifecycleState::Running, false),
        (RunLifecycleState::Cancelling, false),
        (RunLifecycleState::Completed, true),
        (RunLifecycleState::Failed, true),
        (RunLifecycleState::Cancelled, true),
        (RunLifecycleState::Interrupted, true),
    ];
    for (state, terminal) in expected_terminal {
        assert_eq!(is_terminal(state), terminal, "{state:?}");
        assert_eq!(
            can_replay_after_restart(state),
            state == RunLifecycleState::Queued
        );
        assert_eq!(terminal_status(state).is_some(), terminal);
    }
    for status in [
        TerminalStatus::Completed,
        TerminalStatus::Failed,
        TerminalStatus::Interrupted,
    ] {
        assert_eq!(
            status.sources(),
            &[RunLifecycleState::Queued, RunLifecycleState::Running][..],
            "{status:?} must not overwrite a durable cancellation request"
        );
        assert_eq!(status.under_cancellation(), Some(TerminalStatus::Cancelled));
    }
    assert_eq!(TerminalStatus::Cancelled.sources(), &ACTIVE_STATES[..]);
    assert_eq!(TerminalStatus::Cancelled.under_cancellation(), None);
}

#[test]
fn terminal_events_are_decided_by_the_lifecycle_owner() {
    let cases = [
        (TerminalStatus::Completed, vec!["run_completed", "done"]),
        (TerminalStatus::Failed, vec!["error", "run_failed", "done"]),
        (TerminalStatus::Cancelled, vec!["run_cancelled", "done"]),
        (
            TerminalStatus::Interrupted,
            vec!["error", "run_interrupted", "done"],
        ),
    ];
    for (status, expected) in cases {
        let events = status.events("fixture message");
        let actual = events
            .iter()
            .map(|event| match event {
                AgentEvent::RunCompleted => "run_completed",
                AgentEvent::RunFailed { .. } => "run_failed",
                AgentEvent::RunCancelled { .. } => "run_cancelled",
                AgentEvent::RunInterrupted { .. } => "run_interrupted",
                AgentEvent::Error { .. } => "error",
                AgentEvent::Done => "done",
                _ => unreachable!("terminal settlement only emits terminal framing"),
            })
            .collect::<Vec<_>>();
        assert_eq!(actual, expected, "{status:?}");
    }
}

#[test]
fn run_ids_are_unique_and_scoped_to_the_process() {
    let first = crate::runs::service::new_run_id();
    let second = crate::runs::service::new_run_id();
    assert_ne!(first, second);
    assert!(first.starts_with("run-") && second.starts_with("run-"));
}

async fn transition_matrix(fixture: &Fixture) {
    let database = &fixture.database;
    let active_targets = [
        ActiveStatus::Queued,
        ActiveStatus::Running,
        ActiveStatus::Cancelling,
    ];
    for source in RunLifecycleState::ALL {
        for target in active_targets {
            let id = format!("active-{}-{}", source.as_str(), target.state().as_str());
            run_in_state(database, &id, source).await;
            let allowed = target.sources().contains(&source);
            let changed = update_status(database, &id, target, None).await.unwrap();
            assert_eq!(changed, allowed, "{source:?} -> {target:?}");
            let expected = if allowed { target.state() } else { source };
            assert_eq!(status(database, &id).await.unwrap(), Some(expected));
            assert_eq!(
                test_support::legacy_status(database, &id).await.as_deref(),
                Some(derived_legacy(expected)),
                "legacy status must be derived for {expected:?}"
            );
        }
    }
    let terminal_targets = [
        TerminalStatus::Completed,
        TerminalStatus::Failed,
        TerminalStatus::Cancelled,
        TerminalStatus::Interrupted,
    ];
    for source in RunLifecycleState::ALL {
        for target in terminal_targets {
            let id = format!("terminal-{}-{}", source.as_str(), target.state().as_str());
            run_in_state(database, &id, source).await;
            let allowed = target.sources().contains(&source);
            let cancelled_race =
                source == RunLifecycleState::Cancelling && target.under_cancellation().is_some();
            let before_phase = crate::runs::service::inspect(database, &id)
                .await
                .unwrap()
                .unwrap()
                .phase;
            let changed = settle(database, &id, target, Some("fixture message"))
                .await
                .unwrap();
            let expected = if allowed {
                (true, target.state())
            } else if cancelled_race {
                (true, RunLifecycleState::Cancelled)
            } else {
                (false, source)
            };
            assert_eq!(
                (changed, status(database, &id).await.unwrap().unwrap()),
                expected
            );
            assert_eq!(
                test_support::legacy_status(database, &id).await.as_deref(),
                Some(derived_legacy(expected.1))
            );
            let inspection = crate::runs::service::inspect(database, &id)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(
                inspection.phase,
                if changed {
                    RunPhase::Terminal
                } else {
                    before_phase
                },
                "settlement owns the terminal phase for {source:?} -> {target:?}"
            );
        }
    }
}

#[tokio::test]
async fn transition_matrix_and_derived_legacy_status_on_sqlite() {
    transition_matrix(&Fixture::sqlite().await).await;
}

#[tokio::test]
async fn a_started_run_refuses_a_second_start_or_a_requeue_on_sqlite() {
    let fixture = Fixture::sqlite().await;
    let database = &fixture.database;
    run_in_state(database, "started", RunLifecycleState::Running).await;
    assert!(!mark_running(database, "started").await.unwrap());
    assert!(
        !update_status(database, "started", ActiveStatus::Queued, None)
            .await
            .unwrap()
    );
    assert_eq!(
        status(database, "started").await.unwrap(),
        Some(RunLifecycleState::Running)
    );
}

/// The legacy `status` column never decides a transition: the conditional
/// writes key on `lifecycle_status`, and every write re-derives legacy data.
async fn legacy_column_is_derived_not_authority(fixture: &Fixture) {
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;
    let provisional = r#"{"execution_principal":"owner","chat_id":1}"#;
    let captured = r#"{"execution_principal":"owner","chat_id":1,"mode":"build"}"#;
    repo::submissions::fixture::insert_agent_run(database, "legacy", 1, provisional)
        .await
        .unwrap();
    test_support::force_legacy_status(database, "legacy", "completed").await;
    let mut tx = database.write_transaction().await.unwrap();
    assert!(repo::chat_admission::freeze_queued_request(
        &mut tx,
        "legacy",
        "owner",
        provisional,
        captured,
    )
    .await
    .unwrap());
    tx.commit().await.unwrap();
    assert_eq!(
        status(database, "legacy").await.unwrap(),
        Some(RunLifecycleState::Queued),
        "a legacy terminal claim cannot promote a queued run"
    );
    assert!(mark_running(database, "legacy").await.unwrap());
    assert_eq!(
        test_support::legacy_status(database, "legacy")
            .await
            .as_deref(),
        Some("running")
    );
    test_support::force_legacy_status(database, "legacy", "completed").await;
    assert!(
        settle(database, "legacy", TerminalStatus::Failed, Some("fixture"))
            .await
            .unwrap()
    );
    assert_eq!(
        status(database, "legacy").await.unwrap(),
        Some(RunLifecycleState::Failed)
    );
    assert_eq!(
        test_support::legacy_status(database, "legacy")
            .await
            .as_deref(),
        Some("failed")
    );
}

#[tokio::test]
async fn legacy_column_is_derived_not_authority_on_sqlite() {
    legacy_column_is_derived_not_authority(&Fixture::sqlite().await).await;
}

/// Unknown stored lifecycle values are errors, never defaulted outcomes.
async fn unknown_stored_state_is_an_error(fixture: &Fixture) {
    let database = &fixture.database;
    repo::submissions::fixture::insert_agent_run(database, "unknown", 1, "{}")
        .await
        .unwrap();
    test_support::force_lifecycle_status(database, "unknown", "succeeded").await;
    assert!(status(database, "unknown").await.is_err());
    assert!(crate::runs::service::inspect(database, "unknown")
        .await
        .is_err());
}

#[tokio::test]
async fn unknown_stored_state_is_an_error_on_sqlite() {
    unknown_stored_state_is_an_error(&Fixture::sqlite().await).await;
}

/// Phase moves with execution progress and settlement owns the terminal phase;
/// a terminal run cannot be returned to an active phase.
async fn phase_progress_and_terminal_ownership(fixture: &Fixture) {
    let database = &fixture.database;
    repo::submissions::fixture::insert_agent_run(database, "phase", 1, "{}")
        .await
        .unwrap();
    update_phase(database, "phase", RunPhase::Provider, 1)
        .await
        .unwrap();
    assert_eq!(
        crate::runs::service::inspect(database, "phase")
            .await
            .unwrap()
            .unwrap()
            .phase,
        RunPhase::Provider
    );
    mark_running(database, "phase").await.unwrap();
    update_phase(database, "phase", RunPhase::Tool, 2)
        .await
        .unwrap();
    assert_eq!(
        crate::runs::service::inspect(database, "phase")
            .await
            .unwrap()
            .unwrap()
            .phase,
        RunPhase::Tool
    );
    assert!(settle(database, "phase", TerminalStatus::Completed, None)
        .await
        .unwrap());
    update_phase(database, "phase", RunPhase::Provider, 3)
        .await
        .unwrap();
    let inspection = crate::runs::service::inspect(database, "phase")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(inspection.phase, RunPhase::Terminal);
    assert_eq!(
        inspection.attempt, 2,
        "terminal settlement cannot rewrite the attempt"
    );
}

#[tokio::test]
async fn cancellation_phase_outranks_stale_execution_progress() {
    let fixture = Fixture::sqlite().await;
    let database = &fixture.database;
    run_in_state(database, "stopped-phase", RunLifecycleState::Cancelling).await;
    for phase in [
        RunPhase::Provider,
        RunPhase::Tool,
        RunPhase::Checks,
        RunPhase::Compaction,
    ] {
        update_phase(database, "stopped-phase", phase, 9)
            .await
            .unwrap();
        let inspection = crate::runs::service::inspect(database, "stopped-phase")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(inspection.status, RunLifecycleState::Cancelling);
        assert_eq!(inspection.phase, RunPhase::Cancelling);
        assert_ne!(inspection.attempt, 9);
    }
}

#[tokio::test]
async fn phase_progress_and_terminal_ownership_on_sqlite() {
    phase_progress_and_terminal_ownership(&Fixture::sqlite().await).await;
}

/// Terminal framing counts in commit order: completed, cancelled, interrupted,
/// done. Exactly one `done` and one outcome framing must exist per run.
fn terminal_framings(events: &[(i64, AgentEvent)]) -> (usize, usize, usize, usize) {
    let completed = events
        .iter()
        .filter(|(_, event)| matches!(event, AgentEvent::RunCompleted))
        .count();
    let cancelled = events
        .iter()
        .filter(|(_, event)| matches!(event, AgentEvent::RunCancelled { .. }))
        .count();
    let interrupted = events
        .iter()
        .filter(|(_, event)| matches!(event, AgentEvent::RunInterrupted { .. }))
        .count();
    let done = events
        .iter()
        .filter(|(_, event)| matches!(event, AgentEvent::Done))
        .count();
    (completed, cancelled, interrupted, done)
}

/// Cancellation cannot be erased by a racing success/failure settlement, and
/// the task result outbox agrees with the durable lifecycle fact.
async fn cancellation_settlement_race(fixture: &Fixture) {
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;

    // Deterministic fallback: cancellation is durable before settlement.
    repo::submissions::fixture::insert_agent_run(database, "race", 1, "{}")
        .await
        .unwrap();
    mark_running(database, "race").await.unwrap();
    crate::runs::cancellation::request_cancellation(database, "race")
        .await
        .unwrap();
    assert!(settle(database, "race", TerminalStatus::Completed, None)
        .await
        .unwrap());
    assert_eq!(
        status(database, "race").await.unwrap(),
        Some(RunLifecycleState::Cancelled)
    );
    assert!(!settle(database, "race", TerminalStatus::Completed, None)
        .await
        .unwrap());
    let events = crate::runs::events::events_after(database, "race", 0)
        .await
        .unwrap();
    assert_eq!(terminal_framings(&events), (0, 1, 0, 1));

    // Genuine concurrency: request and settlement interleave under the driver's
    // row/write serialization. The winner must leave one consistent outcome.
    for index in 0..8i64 {
        let run = format!("race-{index}");
        let task = 100 + index;
        let execution_chat = 100 + index;
        test_support::seed_chat(database, execution_chat).await;
        test_support::seed_task(database, task, "fixture").await;
        repo::submissions::fixture::insert_agent_run(database, &run, 1, "{}")
            .await
            .unwrap();
        mark_running(database, &run).await.unwrap();
        test_support::attach_task_execution(
            database,
            task,
            &format!("op-{index}"),
            &run,
            execution_chat,
        )
        .await;
        let (settled, cancelled) = tokio::join!(
            settle(database, &run, TerminalStatus::Completed, None),
            crate::runs::cancellation::request_cancellation(database, &run),
        );
        let settled = settled.unwrap();
        let cancelled = cancelled.unwrap();
        let state = status(database, &run).await.unwrap().unwrap();
        let events = crate::runs::events::events_after(database, &run, 0)
            .await
            .unwrap();
        let (completed, cancelled_events, interrupted_events, done) = terminal_framings(&events);
        assert_eq!(
            done, 1,
            "a race must commit exactly one terminal framing: {events:?}"
        );
        assert_eq!(
            interrupted_events, 0,
            "completion is not an interruption: {events:?}"
        );
        match state {
            RunLifecycleState::Completed => {
                assert!(
                    settled && !cancelled,
                    "completion won without a cancellation request: {events:?}"
                );
                assert_eq!((completed, cancelled_events), (1, 0));
                let (result_status, committed) = test_support::task_result(database, task, &run)
                    .await
                    .expect("completed settlement must commit its task result");
                assert_eq!(result_status, "completed");
                assert!(committed > 0);
            }
            RunLifecycleState::Cancelled => {
                assert!(cancelled);
                assert_eq!((completed, cancelled_events), (0, 1));
                let (result_status, committed) = test_support::task_result(database, task, &run)
                    .await
                    .expect("cancelled settlement must commit its task result");
                assert_eq!(result_status, "cancelled");
                assert!(committed > 0);
            }
            other => panic!("race settled outside completion/cancellation: {other:?}"),
        }
    }
}

#[tokio::test]
async fn cancellation_settlement_race_on_sqlite() {
    cancellation_settlement_race(&Fixture::sqlite().await).await;
}

/// A competing interruption cannot erase a durable cancellation request: the
/// run, phase, terminal events, task result and shared lifecycle projection all
/// agree on cancelled. An interruption that wins stays interrupted.
async fn interruption_settlement_race(fixture: &Fixture) {
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;

    // Deterministic fallback: cancellation is durable before the interruption.
    test_support::seed_chat(database, 90).await;
    test_support::seed_task(database, 90, "interruption fallback").await;
    repo::submissions::fixture::insert_agent_run(database, "interrupt-fallback", 90, "{}")
        .await
        .unwrap();
    mark_running(database, "interrupt-fallback").await.unwrap();
    test_support::attach_task_execution(
        database,
        90,
        "interrupt-fallback",
        "interrupt-fallback",
        90,
    )
    .await;
    crate::runs::cancellation::request_cancellation(database, "interrupt-fallback")
        .await
        .unwrap();
    assert!(settle(
        database,
        "interrupt-fallback",
        TerminalStatus::Interrupted,
        Some("parent lost")
    )
    .await
    .unwrap());
    assert_eq!(
        status(database, "interrupt-fallback").await.unwrap(),
        Some(RunLifecycleState::Cancelled)
    );
    let inspection = crate::runs::service::inspect(database, "interrupt-fallback")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(inspection.status, RunLifecycleState::Cancelled);
    assert_eq!(inspection.phase, RunPhase::Terminal);
    assert_eq!(
        kanto_contracts::tasks::TaskExecutionStatus::from(inspection.status),
        kanto_contracts::tasks::TaskExecutionStatus::Cancelled
    );
    let (result_status, committed) = test_support::task_result(database, 90, "interrupt-fallback")
        .await
        .expect("cancelled settlement must commit its task result");
    assert_eq!(result_status, "cancelled");
    assert!(committed > 0);
    let events = crate::runs::events::events_after(database, "interrupt-fallback", 0)
        .await
        .unwrap();
    assert_eq!(terminal_framings(&events), (0, 1, 0, 1));
    assert!(!settle(
        database,
        "interrupt-fallback",
        TerminalStatus::Interrupted,
        Some("parent lost")
    )
    .await
    .unwrap());
    assert_eq!(
        crate::runs::events::events_after(database, "interrupt-fallback", 0)
            .await
            .unwrap()
            .len(),
        events.len(),
        "a terminal settlement race commits exactly once"
    );

    // Genuine concurrency: interruption and cancellation interleave under the
    // driver's write serialization. The winner leaves one consistent outcome.
    for index in 0..8i64 {
        let run = format!("interrupt-race-{index}");
        let task = 300 + index;
        let execution_chat = 300 + index;
        test_support::seed_chat(database, execution_chat).await;
        test_support::seed_task(database, task, "fixture").await;
        repo::submissions::fixture::insert_agent_run(database, &run, 1, "{}")
            .await
            .unwrap();
        mark_running(database, &run).await.unwrap();
        test_support::attach_task_execution(
            database,
            task,
            &format!("interrupt-op-{index}"),
            &run,
            execution_chat,
        )
        .await;
        let (settled, cancel_changed) = tokio::join!(
            settle(
                database,
                &run,
                TerminalStatus::Interrupted,
                Some("parent lost")
            ),
            crate::runs::cancellation::request_cancellation(database, &run),
        );
        assert!(
            settled.unwrap(),
            "settlement must commit interruption or cancellation"
        );
        let cancel_changed = cancel_changed.unwrap();
        let state = status(database, &run).await.unwrap().unwrap();
        let events = crate::runs::events::events_after(database, &run, 0)
            .await
            .unwrap();
        let (completed, cancelled_events, interrupted_events, done) = terminal_framings(&events);
        assert_eq!(
            done, 1,
            "a race must commit exactly one terminal framing: {events:?}"
        );
        let (result_status, committed) = test_support::task_result(database, task, &run)
            .await
            .expect("terminal settlement must commit its task result");
        assert!(committed > 0);
        let inspection = crate::runs::service::inspect(database, &run)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            inspection.status, state,
            "inspection must project the committed lifecycle"
        );
        assert_eq!(inspection.phase, RunPhase::Terminal);
        match state {
            RunLifecycleState::Interrupted => {
                assert!(
                    !cancel_changed,
                    "interruption won without a durable cancellation request: {events:?}"
                );
                assert_eq!((completed, cancelled_events, interrupted_events), (0, 0, 1));
                assert_eq!(result_status, "interrupted");
            }
            RunLifecycleState::Cancelled => {
                assert!(
                    cancel_changed,
                    "cancellation must be durable when it wins: {events:?}"
                );
                assert_eq!((completed, cancelled_events, interrupted_events), (0, 1, 0));
                assert_eq!(result_status, "cancelled");
            }
            other => panic!("race settled outside interruption/cancellation: {other:?}"),
        }
    }
}

#[tokio::test]
async fn interruption_settlement_race_on_sqlite() {
    interruption_settlement_race(&Fixture::sqlite().await).await;
}

/// A terminal settlement and its task result commit or roll back together; a
/// rejected task-result insert must leave the run, events and outbox untouched.
async fn terminal_and_task_result_rollback(fixture: &Fixture) {
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;

    test_support::seed_task(database, 1, "commit").await;
    repo::submissions::fixture::insert_agent_run(database, "task-run", 1, "{}")
        .await
        .unwrap();
    test_support::attach_task_execution(database, 1, "op-commit", "task-run", 1).await;
    assert!(
        settle(database, "task-run", TerminalStatus::Completed, None)
            .await
            .unwrap()
    );
    let (status_value, committed) = test_support::task_result(database, 1, "task-run")
        .await
        .expect("committed settlement writes the result");
    assert_eq!(status_value, "completed");
    assert!(committed > 0);

    test_support::seed_chat(database, 2).await;
    test_support::seed_task(database, 2, "rollback").await;
    repo::submissions::fixture::insert_agent_run(database, "rollback", 1, "{}")
        .await
        .unwrap();
    test_support::attach_task_execution(database, 2, "op-rollback", "rollback", 2).await;
    test_support::reject_task_results(database).await;
    assert!(
        settle(database, "rollback", TerminalStatus::Completed, None)
            .await
            .is_err()
    );
    assert_eq!(
        status(database, "rollback").await.unwrap(),
        Some(RunLifecycleState::Queued),
        "a failed result insert must roll the lifecycle write back"
    );
    assert_eq!(
        test_support::legacy_status(database, "rollback")
            .await
            .as_deref(),
        Some("queued")
    );
    assert!(crate::runs::events::events_after(database, "rollback", 0)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(
        test_support::task_result_count(database, "rollback").await,
        0
    );
    assert!(test_support::task_result(database, 2, "rollback")
        .await
        .is_none());
}

#[tokio::test]
async fn terminal_and_task_result_rollback_on_sqlite() {
    terminal_and_task_result_rollback(&Fixture::sqlite().await).await;
}

async fn child_reports(
    database: &Database,
    parent_run_id: &str,
    child_run_id: &str,
) -> Vec<(bool, String)> {
    crate::runs::events::events_after(database, parent_run_id, 0)
        .await
        .unwrap()
        .into_iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ChildRunCompleted {
                run_id,
                ok,
                summary,
                ..
            } if run_id == child_run_id => Some((ok, summary)),
            _ => None,
        })
        .collect()
}

/// The child settlement wrapper keeps the cancellation-winner fallback and
/// commits the matching parent report in the same transaction: a durable
/// cancellation request outranks a computed completion, the committed report
/// is the cancelled one, and the losing retry appends no second report. A
/// clean completion commits its own answer summary exactly once.
async fn child_settlement_preserves_cancellation_fallback(fixture: &Fixture) {
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;
    repo::submissions::fixture::insert_agent_run(database, "child-parent", 1, "{}")
        .await
        .unwrap();
    mark_running(database, "child-parent").await.unwrap();
    repo::submissions::fixture::insert_agent_run_with_parent(
        database,
        "child-cancel",
        1,
        "{\"agent_id\":\"agent\"}",
        Some("child-parent"),
        "child-parent",
        1,
    )
    .await
    .unwrap();
    mark_running(database, "child-cancel").await.unwrap();
    crate::runs::cancellation::request_cancellation(database, "child-cancel")
        .await
        .unwrap();

    assert!(
        settle(database, "child-cancel", TerminalStatus::Completed, None)
            .await
            .unwrap()
    );
    assert_eq!(
        status(database, "child-cancel").await.unwrap(),
        Some(RunLifecycleState::Cancelled)
    );
    assert_eq!(
        child_reports(database, "child-parent", "child-cancel").await,
        vec![(false, "Run cancelled.".to_owned())],
        "the committed parent report is the cancelled outcome"
    );
    assert!(
        !settle(database, "child-cancel", TerminalStatus::Completed, None)
            .await
            .unwrap()
    );
    assert_eq!(
        child_reports(database, "child-parent", "child-cancel")
            .await
            .len(),
        1,
        "a terminal child loses without a second report"
    );

    repo::submissions::fixture::insert_agent_run_with_parent(
        database,
        "child-ok",
        1,
        "{\"agent_id\":\"agent\"}",
        Some("child-parent"),
        "child-parent",
        1,
    )
    .await
    .unwrap();
    mark_running(database, "child-ok").await.unwrap();
    repo::children::save_result(database, "child-ok", "the answer")
        .await
        .unwrap();
    assert!(
        settle(database, "child-ok", TerminalStatus::Completed, None)
            .await
            .unwrap()
    );
    assert_eq!(
        status(database, "child-ok").await.unwrap(),
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(
        child_reports(database, "child-parent", "child-ok").await,
        vec![(true, "the answer".to_owned())],
        "a clean completion reports its answer summary once"
    );
}

#[tokio::test]
async fn child_settlement_preserves_cancellation_fallback_on_sqlite() {
    child_settlement_preserves_cancellation_fallback(&Fixture::sqlite().await).await;
}
