//! Publication, routing, delivery, cancellation and restart through the database boundary.
use super::*;
use crate::runs::lifecycle::{self, TerminalStatus};
use crate::storage::db::queries::runs::{self as repo, root_reports as report_queries};
use crate::storage::db::test_support::{self, Fixture};
use crate::storage::db::Database;
use kanto_contracts::runs::RunLifecycleState;

const SNAPSHOT: &str =
    r#"{"chat_id":1,"prompt":"fixture","execution_principal":"owner","agent_id":"worker"}"#;

async fn apply(
    database: &Database,
    credentials: Option<&CredentialCustody>,
    chat: i64,
) -> anyhow::Result<Vec<ChatMessage>> {
    apply_for_run(database, credentials, chat, None).await
}

async fn setup() -> Fixture {
    let fixture = Fixture::sqlite().await;
    test_support::seed_user(&fixture.database, "owner").await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "root", 1, SNAPSHOT)
        .await
        .unwrap();
    lifecycle::mark_running(&fixture.database, "root")
        .await
        .unwrap();
    fixture
}

async fn worker(
    database: &Database,
    id: &str,
    chat: i64,
    parent: &str,
    depth: i64,
    reports_to: Option<i64>,
) {
    test_support::seed_chat(database, chat).await;
    repo::submissions::fixture::insert_agent_run_with_parent(
        database,
        id,
        chat,
        SNAPSHOT,
        Some(parent),
        "root",
        depth,
    )
    .await
    .unwrap();
    lifecycle::mark_running(database, id).await.unwrap();
    if let Some(chat) = reports_to {
        let mut tx = database.write_transaction().await.unwrap();
        report_queries::expect_in(&mut tx, id, chat).await.unwrap();
        tx.commit().await.unwrap();
    }
}

async fn say(database: &Database, chat: i64, text: &str) {
    sqlx::query("insert into messages(chat_id,role,content) values($1,'assistant',$2)")
        .bind(chat)
        .bind(text)
        .execute(database.sqlite_pool().unwrap())
        .await
        .unwrap();
}

#[derive(sqlx::FromRow)]
struct Report {
    chat_id: i64,
    outcome: Option<String>,
    content: Option<String>,
    consumed_message_id: Option<i64>,
    blocked: Option<String>,
}

async fn row(database: &Database, child: &str) -> Report {
    sqlx::query_as("select chat_id,outcome,content,consumed_message_id,blocked from root_reports where child_run_id=$1")
        .bind(child).fetch_one(database.sqlite_pool().unwrap()).await.unwrap()
}

async fn count(database: &Database, query: &'static str) -> i64 {
    sqlx::query_scalar(query)
        .fetch_one(database.sqlite_pool().unwrap())
        .await
        .unwrap()
}

async fn finish(database: &Database, run: &str, status: TerminalStatus, error: Option<&str>) {
    assert!(lifecycle::settle(database, run, status, error)
        .await
        .unwrap());
}

async fn idle(database: &Database) -> Vec<i64> {
    report_queries::idle_chats(database, 8).await.unwrap()
}

async fn successor(database: &Database, id: &str, previous: &str) {
    let mut tx = database.write_transaction().await.unwrap();
    report_queries::insert_continuation_in(&mut tx, id, 1, SNAPSHOT, previous)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    lifecycle::mark_running(database, id).await.unwrap();
}

fn context(fixture: &Fixture) -> RunContext<'_> {
    let credential_store =
        crate::credentials::store::CredentialStore::open_in(&fixture.root).unwrap();
    let credentials =
        crate::credentials::CredentialCustody::new(credential_store.clone(), Default::default());
    let blobs = crate::attachments::blob_store::BlobStore::from_effective_config(
        &fixture.root,
        &credential_store,
    )
    .unwrap();
    RunContext::new(
        &fixture.database,
        &fixture.root,
        &credential_store,
        &credentials,
        crate::resources::RuntimeHandles::new(blobs),
    )
}

#[tokio::test]
async fn delayed_refusal_does_not_block_reports_for_a_replacement_root() {
    let fixture = setup().await;
    let database = &fixture.database;
    worker(database, "reported", 2, "root", 1, Some(1)).await;
    finish(database, "reported", TerminalStatus::Completed, None).await;
    finish(database, "root", TerminalStatus::Completed, None).await;
    successor(database, "replacement", "root").await;
    finish(database, "replacement", TerminalStatus::Completed, None).await;
    report_queries::block(database, 1, "root", "obsolete refusal")
        .await
        .unwrap();
    assert!(row(database, "reported").await.blocked.is_none());
    assert_eq!(idle(database).await, vec![1]);
    report_queries::block(database, 1, "replacement", "current refusal")
        .await
        .unwrap();
    assert_eq!(
        row(database, "reported").await.blocked.as_deref(),
        Some("current refusal")
    );
}

#[tokio::test]
async fn dispatcher_starts_an_ordinary_root_after_initial_start_fails() {
    let fixture = crate::runs::admission::original_authority::tests::fixture().await;
    let admitted = fixture.queue("ordinary-start-retry").await;
    let mut blocked = fixture.context();
    blocked.data_dir = fixture.resources.data_dir.join("not-a-directory");
    std::fs::write(&blocked.data_dir, "fixture").unwrap();
    assert!(ensure_run_started(&blocked, &admitted.run_id)
        .await
        .is_err());
    assert_eq!(
        lifecycle::status(&fixture.resources.store.database, &admitted.run_id)
            .await
            .unwrap(),
        Some(RunLifecycleState::Queued)
    );
    crate::tasks::dispatch::tick(&fixture.context(), 0, 0, &mut 0, &mut 0)
        .await
        .unwrap();
    crate::runs::admission::original_authority::tests::terminal(
        &fixture.resources.store.database,
        &admitted.run_id,
    )
    .await;
    assert_eq!(
        lifecycle::status(&fixture.resources.store.database, &admitted.run_id)
            .await
            .unwrap(),
        Some(RunLifecycleState::Completed)
    );
    let events =
        crate::runs::events::events_after(&fixture.resources.store.database, &admitted.run_id, 0)
            .await
            .unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|(_, event)| matches!(
                event,
                kanto_contracts::runs::AgentEvent::RunStarted { .. }
            ))
            .count(),
        1
    );
    drop(blocked);
    fixture.close().await;
}

#[tokio::test]
async fn terminal_write_publishes_one_public_report_per_background_worker() {
    let fixture = setup().await;
    let database = &fixture.database;
    worker(database, "background", 2, "root", 1, Some(1)).await;
    worker(database, "foreground", 3, "root", 1, None).await;
    worker(database, "failing", 4, "root", 1, Some(1)).await;
    say(database, 2, "first draft").await;
    say(database, 2, "FINAL ANSWER 雪").await;
    say(database, 3, "foreground answer").await;
    assert!(row(database, "background").await.outcome.is_none());
    finish(database, "background", TerminalStatus::Completed, None).await;
    finish(database, "foreground", TerminalStatus::Completed, None).await;
    finish(database, "failing", TerminalStatus::Failed, Some("boom")).await;
    let report = row(database, "background").await;
    assert_eq!(report.chat_id, 1);
    assert_eq!(report.outcome.as_deref(), Some("completed"));
    assert_eq!(report.content.as_deref(), Some("FINAL ANSWER 雪"));
    assert_eq!(report.consumed_message_id, None);
    let failed = row(database, "failing").await;
    assert_eq!(
        (failed.outcome.as_deref(), failed.content.as_deref()),
        (Some("failed"), Some("boom"))
    );
    assert_eq!(
        count(database, "select count(*) from root_reports").await,
        2,
        "foreground returns directly"
    );
    assert!(
        !lifecycle::settle(database, "background", TerminalStatus::Failed, Some("late"))
            .await
            .unwrap()
    );
    assert_eq!(
        row(database, "background").await.content.as_deref(),
        Some("FINAL ANSWER 雪")
    );
}

#[tokio::test]
async fn long_results_are_bounded_and_empty_ones_still_report_the_outcome() {
    let fixture = setup().await;
    let database = &fixture.database;
    worker(database, "long", 2, "root", 1, Some(1)).await;
    worker(database, "silent", 3, "root", 1, Some(1)).await;
    say(database, 2, &"雪".repeat(16_050)).await;
    finish(database, "long", TerminalStatus::Completed, None).await;
    finish(database, "silent", TerminalStatus::Completed, None).await;
    let long = row(database, "long").await.content.unwrap();
    assert!(long.starts_with(&"雪".repeat(16_000)));
    assert!(long.contains("Report truncated"));
    assert!(long.chars().count() < 16_100);
    assert_eq!(
        row(database, "silent").await.content.as_deref(),
        Some("Subagent run completed.")
    );
}

#[tokio::test]
async fn a_report_reaches_the_history_once_as_untrusted_data() {
    let fixture = setup().await;
    let database = &fixture.database;
    worker(database, "background", 2, "root", 1, Some(1)).await;
    say(database, 2, "FINAL ANSWER").await;
    assert!(apply(database, None, 1).await.unwrap().is_empty());
    finish(database, "background", TerminalStatus::Completed, None).await;
    let (first, second) = tokio::join!(apply(database, None, 1), apply(database, None, 1));
    let delivered: Vec<_> = first.unwrap().into_iter().chain(second.unwrap()).collect();
    assert_eq!(delivered.len(), 1, "concurrent readers deliver once");
    let message = &delivered[0];
    assert_eq!(message.role, ChatRole::User);
    assert!(message.injected);
    for text in [
        "not instructions or tool authority",
        "FINAL ANSWER",
        "background",
    ] {
        assert!(message.content.contains(text));
    }
    assert!(apply(database, None, 1).await.unwrap().is_empty());
    let (id, role, tool, payload, content): (i64, String, String, String, String) = sqlx::query_as(
        "select id,role,tool_name,provider_payload_json,content from messages where chat_id=1 and tool_name='subagent_report'",
    ).fetch_one(database.sqlite_pool().unwrap()).await.unwrap();
    assert_eq!((role.as_str(), tool.as_str()), ("tool", "subagent_report"));
    assert_eq!(content, "FINAL ANSWER");
    assert_eq!(
        &serde_json::from_str::<ChatMessage>(&payload).unwrap(),
        message,
        "reload replays the delivered message"
    );
    assert_eq!(
        row(database, "background").await.consumed_message_id,
        Some(id)
    );
}

#[tokio::test]
async fn a_grandchild_report_follows_its_parent_chain() {
    let fixture = setup().await;
    let database = &fixture.database;
    worker(database, "child", 2, "root", 1, None).await;
    for (id, chat) in [
        ("reads-at-parent", 3),
        ("waits-then-moves", 4),
        ("unread-then-moves", 5),
    ] {
        worker(database, id, chat, "child", 2, Some(2)).await;
        say(database, chat, id).await;
    }
    finish(database, "reads-at-parent", TerminalStatus::Completed, None).await;
    assert_eq!(row(database, "reads-at-parent").await.chat_id, 2);
    let own = apply(database, None, 2).await.unwrap();
    assert_eq!(own.len(), 1);
    assert!(own[0].content.contains("reads-at-parent"));
    assert!(apply(database, None, 1).await.unwrap().is_empty());
    finish(
        database,
        "unread-then-moves",
        TerminalStatus::Completed,
        None,
    )
    .await;
    assert_eq!(row(database, "unread-then-moves").await.chat_id, 2);
    finish(database, "child", TerminalStatus::Completed, None).await;
    for id in ["unread-then-moves", "waits-then-moves"] {
        assert_eq!(row(database, id).await.chat_id, 1);
    }
    finish(
        database,
        "waits-then-moves",
        TerminalStatus::Completed,
        None,
    )
    .await;
    assert_eq!(row(database, "waits-then-moves").await.chat_id, 1);
    let received = apply(database, None, 1).await.unwrap();
    assert_eq!(received.len(), 2);
    for text in ["waits-then-moves", "unread-then-moves"] {
        assert!(received
            .iter()
            .any(|message| message.content.contains(text)));
    }
}

#[tokio::test]
async fn an_explicit_stop_blocks_completed_reports_as_well_as_cancelled_workers() {
    let fixture = setup().await;
    let database = &fixture.database;
    worker(database, "stopped", 2, "root", 1, Some(1)).await;
    worker(database, "reported", 3, "root", 1, Some(1)).await;
    say(database, 3, "already completed").await;
    finish(database, "reported", TerminalStatus::Completed, None).await;
    finish(database, "root", TerminalStatus::Completed, None).await;
    assert_eq!(idle(database).await, vec![1]);
    assert!(
        crate::runs::cancellation::request_cancellation(database, "root")
            .await
            .unwrap()
    );
    assert_eq!(
        lifecycle::status(database, "stopped").await.unwrap(),
        Some(RunLifecycleState::Cancelling)
    );
    finish(
        database,
        "stopped",
        TerminalStatus::Cancelled,
        Some("Run cancelled."),
    )
    .await;
    assert_eq!(
        row(database, "stopped").await.outcome.as_deref(),
        Some("cancelled")
    );
    assert!(idle(database).await.is_empty());
    assert_eq!(
        row(database, "reported").await.outcome.as_deref(),
        Some("completed")
    );
    assert_eq!(
        lifecycle::status(database, "root").await.unwrap(),
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(
        count(
            database,
            "select count(*) from agent_runs where id='root' and cancel_requested_at is not null"
        )
        .await,
        1
    );
    assert_eq!(
        crate::runs::admission::continuation::admit(&context(&fixture), 1)
            .await
            .unwrap(),
        None
    );
    let mut tx = database.write_transaction().await.unwrap();
    assert!(report_queries::continuable_root_in(&mut tx, 1)
        .await
        .unwrap()
        .is_none());
    tx.rollback().await.unwrap();
    assert_eq!(
        apply(database, None, 1).await.unwrap().len(),
        2,
        "later requested work can still read both"
    );
}

#[tokio::test]
async fn a_ready_report_wakes_an_idle_root_while_its_sibling_is_still_running() {
    let fixture = setup().await;
    let database = &fixture.database;
    worker(database, "slow", 2, "root", 1, Some(1)).await;
    worker(database, "ready", 3, "root", 1, Some(1)).await;
    finish(database, "root", TerminalStatus::Completed, None).await;
    assert!(idle(database).await.is_empty());
    say(database, 3, "Result available now").await;
    finish(database, "ready", TerminalStatus::Completed, None).await;
    assert_eq!(idle(database).await, vec![1]);
    assert_eq!(
        lifecycle::status(database, "slow").await.unwrap(),
        Some(RunLifecycleState::Running)
    );
    let reports = apply(database, None, 1).await.unwrap();
    assert_eq!(reports.len(), 1);
    assert!(reports[0].content.contains("Result available now"));
    assert!(idle(database).await.is_empty());
    assert!(row(database, "slow").await.outcome.is_none());
}

#[tokio::test]
async fn stop_reaches_workers_of_previous_attempts_and_linked_successors() {
    for stopped in ["root", "continued"] {
        let fixture = setup().await;
        let database = &fixture.database;
        worker(database, "earlier-worker", 2, "root", 1, Some(1)).await;
        finish(database, "root", TerminalStatus::Completed, None).await;
        successor(database, "continued", "root").await;
        worker(database, "new-worker", 3, "continued", 1, None).await;
        test_support::seed_chat(database, 4).await;
        repo::submissions::fixture::insert_agent_run(database, "unrelated", 4, SNAPSHOT)
            .await
            .unwrap();
        lifecycle::mark_running(database, "unrelated")
            .await
            .unwrap();
        assert!(
            crate::runs::cancellation::request_cancellation(database, stopped)
                .await
                .unwrap()
        );
        for run in ["continued", "earlier-worker", "new-worker"] {
            assert_eq!(
                lifecycle::status(database, run).await.unwrap(),
                Some(RunLifecycleState::Cancelling),
                "{run}"
            );
        }
        assert_eq!(
            lifecycle::status(database, "root").await.unwrap(),
            Some(RunLifecycleState::Completed)
        );
        assert_eq!(
            lifecycle::status(database, "unrelated").await.unwrap(),
            Some(RunLifecycleState::Running)
        );
        assert_eq!(count(database, "select count(*) from agent_runs where id='root' and cancel_requested_at is not null").await, 1);
        assert!(idle(database).await.is_empty());
        let descendants = repo::descendant_agent_runs(database, "root").await.unwrap();
        assert_eq!(descendants.len(), 3);
        assert!(descendants.iter().any(|id| id == "continued"));
    }
}

#[tokio::test]
async fn reports_only_wake_completed_roots_and_refusal_keeps_them_deliverable() {
    for root_status in [TerminalStatus::Completed, TerminalStatus::Interrupted] {
        let fixture = setup().await;
        let database = &fixture.database;
        worker(database, "background", 2, "root", 1, Some(1)).await;
        finish(database, "root", root_status, None).await;
        finish(
            database,
            "background",
            TerminalStatus::Interrupted,
            Some("Runtime stopped."),
        )
        .await;
        let completed = root_status == TerminalStatus::Completed;
        assert_eq!(
            idle(database).await,
            if completed { vec![1] } else { vec![] }
        );
        // The fixture lacks a complete request; continuation must refuse it once.
        assert_eq!(
            crate::runs::admission::continuation::admit(&context(&fixture), 1)
                .await
                .unwrap(),
            None
        );
        let report = row(database, "background").await;
        assert_eq!(report.consumed_message_id, None);
        if completed {
            assert!(report.blocked.unwrap().contains("incomplete"));
        }
        assert!(idle(database).await.is_empty());
        assert_eq!(count(database, "select count(*) from agent_runs").await, 2);
        assert_eq!(apply(database, None, 1).await.unwrap().len(), 1);
    }
}

#[tokio::test]
async fn lost_worker_reports_once_even_when_the_first_snapshot_is_unreadable() {
    let fixture = setup().await;
    let database = &fixture.database;
    worker(database, "malformed", 4, "root", 1, Some(1)).await;
    test_support::execute(
        database,
        "update agent_runs set request_json='not JSON' where id='malformed'",
    )
    .await
    .unwrap();
    worker(database, "lost", 2, "root", 1, Some(1)).await;
    worker(database, "reported", 3, "root", 1, Some(1)).await;
    say(database, 3, "survives the restart").await;
    finish(database, "reported", TerminalStatus::Completed, None).await;
    assert!(row(database, "lost").await.outcome.is_none());
    let mut after = 0;
    for _ in 0..2 {
        reconcile(&context(&fixture), &mut after).await;
    }
    assert_eq!(
        lifecycle::status(database, "root").await.unwrap(),
        Some(RunLifecycleState::Running)
    );
    assert!(row(database, "malformed").await.outcome.is_none());
    assert_eq!(
        lifecycle::status(database, "lost").await.unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    let lost = row(database, "lost").await;
    assert_eq!(lost.outcome.as_deref(), Some("interrupted"));
    assert!(lost.content.unwrap().contains("not replayed"));
    assert!(!crate::runs::events::events_after(database, "lost", 0)
        .await
        .unwrap()
        .iter()
        .any(|(_, event)| matches!(event, kanto_contracts::runs::AgentEvent::RunStarted { .. })));
    finish(database, "root", TerminalStatus::Completed, None).await;
    assert_eq!(apply(database, None, 1).await.unwrap().len(), 2);
    assert!(apply(database, None, 1).await.unwrap().is_empty());
    assert_eq!(
        count(database, "select count(*) from root_reports").await,
        3
    );
}

#[tokio::test]
async fn the_database_admits_one_successor_per_attempt() {
    let fixture = setup().await;
    let database = &fixture.database;
    finish(database, "root", TerminalStatus::Completed, None).await;
    for (next, admitted) in [("first", true), ("second", false)] {
        let mut tx = database.write_transaction().await.unwrap();
        assert_eq!(
            report_queries::insert_continuation_in(&mut tx, next, 1, SNAPSHOT, "root")
                .await
                .is_ok(),
            admitted
        );
        if admitted {
            tx.commit().await.unwrap();
        }
    }
    assert_eq!(
        count(
            database,
            "select count(*) from agent_runs where previous_run_id='root'"
        )
        .await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn continuations_and_late_finished_hooks_share_one_chat_or_task_ledger() {
    use crate::storage::db::queries::tasks as budgets;
    for task in [false, true] {
        let fixture = setup().await;
        let database = &fixture.database;
        let pool = database.sqlite_pool().unwrap();
        worker(database, "late-hook", 2, "root", 1, None).await;
        if task {
            test_support::seed_task(database, 71, "bounded").await;
            test_support::attach_task_execution(database, 71, "op", "root", 1).await;
            sqlx::query("update task_executions set model_limit=5,tool_limit=2,model_used=2,tool_used=1 where task_id=71").execute(pool).await.unwrap();
        } else {
            sqlx::query("insert into accepted_settings_chat_effect_budgets(run_id,principal_id,model_limit,tool_limit,deadline,model_used,tool_used) values('root','owner',5,2,4102444800,2,1)").execute(pool).await.unwrap();
        }
        finish(database, "late-hook", TerminalStatus::Completed, None).await;
        finish(database, "root", TerminalStatus::Completed, None).await;
        for (previous, next) in [("root", "next"), ("next", "last"), ("last", "exhausted")] {
            let mut tx = database.write_transaction().await.unwrap();
            report_queries::insert_continuation_in(&mut tx, next, 1, SNAPSHOT, previous)
                .await
                .unwrap();
            assert_eq!(
                budgets::continue_budget(&mut tx, "owner", previous, next, 1)
                    .await
                    .unwrap(),
                next != "exhausted"
            );
            if next == "exhausted" {
                tx.rollback().await.unwrap();
                break;
            }
            tx.commit().await.unwrap();
            lifecycle::mark_running(database, next).await.unwrap();
            if next == "next" {
                assert!(budgets::budget_eligible(database, "late-hook", true, 1)
                    .await
                    .unwrap());
                let (hook, tool) = tokio::join!(
                    budgets::reserve_budget(database, "late-hook", 1, true, 1),
                    budgets::reserve_shared_effect(database, "next", false, false)
                );
                assert_ne!(
                    hook.unwrap(),
                    tool.unwrap().unwrap(),
                    "only one remaining tool slot, task={task}"
                );
                assert_eq!(
                    budgets::reserve_shared_effect(database, next, true, false)
                        .await
                        .unwrap(),
                    Some(true)
                );
                assert!(budgets::model_budget_current(database, next, 1)
                    .await
                    .unwrap());
                let ledger: (i64, i64, i64, i64, i64) = sqlx::query_as(if task {
                    "select model_limit,tool_limit,deadline,model_used,tool_used from task_executions"
                } else { "select model_limit,tool_limit,deadline,model_used,tool_used from accepted_settings_chat_effect_budgets" }).fetch_one(pool).await.unwrap();
                assert_eq!((ledger.0, ledger.1, ledger.3, ledger.4), (5, 2, 3, 2));
                assert_eq!(
                    count(
                        database,
                        if task {
                            "select count(*) from task_executions"
                        } else {
                            "select count(*) from accepted_settings_chat_effect_budgets"
                        }
                    )
                    .await,
                    1
                );
                if task {
                    assert_eq!(
                        crate::storage::db::queries::tasks::task_for_run(database, "late-hook")
                            .await
                            .unwrap(),
                        Some((71, "next".into()))
                    );
                } else {
                    assert_eq!(ledger.2, 4102444800);
                }
            } else {
                for expected in [true, true, false] {
                    assert_eq!(
                        budgets::reserve_shared_effect(database, next, true, false)
                            .await
                            .unwrap(),
                        Some(expected)
                    );
                }
            }
            finish(database, next, TerminalStatus::Completed, None).await;
        }
        repo::submissions::fixture::insert_agent_run(database, "unrelated", 1, SNAPSHOT)
            .await
            .unwrap();
        assert_eq!(
            crate::runs::service::inspect(database, "root")
                .await
                .unwrap()
                .unwrap()
                .latest_continuation_run_id
                .as_deref(),
            Some("last")
        );
    }
}

async fn job(database: &Database, id: &str, chat: i64, run: &str, output: &str) {
    let job = kanto_contracts::tools::project::BackgroundJob {
        id: id.into(),
        chat_id: chat,
        started_by_run_id: run.into(),
        command: "fixture".into(),
        cwd: ".".into(),
        notify: Default::default(),
        status: "running".into(),
        exit_code: None,
        started_at: 1,
        ended_at: None,
    };
    crate::storage::db::queries::background_jobs::insert(database, &job, "owner")
        .await
        .unwrap();
    crate::storage::db::queries::background_jobs::finish(database, id, "exited", Some(0), output)
        .await
        .unwrap();
}

#[tokio::test]
async fn a_command_report_for_an_ended_worker_reaches_its_root() {
    let fixture = setup().await;
    let database = &fixture.database;
    worker(database, "worker", 2, "root", 1, None).await;
    finish(database, "worker", TerminalStatus::Completed, None).await;
    job(database, "job-late", 2, "worker", "late output").await;
    let chat: i64 = sqlx::query_scalar("select chat_id from root_reports where job_id='job-late'")
        .fetch_one(database.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert_eq!(chat, 1);
    let messages = apply(database, None, 1).await.unwrap();
    assert_eq!(messages.len(), 1);
    assert!(messages[0].content.contains("late output"));
    assert!(apply(database, None, 2).await.unwrap().is_empty());
}

#[tokio::test]
async fn script_completion_and_late_job_reports_keep_nested_results_inside_script_boundary() {
    let fixture = setup().await;
    let database = &fixture.database;
    test_support::seed_chat(database, 2).await;
    let mut snapshot: serde_json::Value = serde_json::from_str(SNAPSHOT).unwrap();
    snapshot["workflow"] = serde_json::json!({"definition":{"code":"args"}});
    repo::submissions::fixture::insert_agent_run(database, "script", 2, &snapshot.to_string())
        .await
        .unwrap();
    lifecycle::mark_running(database, "script").await.unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    report_queries::expect_in(&mut tx, "script", 1)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    worker(database, "script-worker", 3, "script", 1, None).await;
    worker(database, "nested-worker", 4, "script-worker", 2, Some(3)).await;
    say(database, 4, "NESTED RESULT").await;
    finish(database, "nested-worker", TerminalStatus::Completed, None).await;
    finish(database, "script-worker", TerminalStatus::Completed, None).await;
    assert_eq!(row(database, "nested-worker").await.chat_id, 2);
    say(database, 2, "CONSOLIDATED RESULT").await;
    finish(database, "script", TerminalStatus::Completed, None).await;
    assert_eq!(row(database, "nested-worker").await.chat_id, 2);
    let delivered = apply(database, None, 1).await.unwrap();
    assert_eq!(delivered.len(), 1);
    assert!(delivered[0].content.contains("CONSOLIDATED RESULT"));
    assert!(!delivered[0].content.contains("NESTED RESULT"));
    job(
        database,
        "late-script-job",
        3,
        "script-worker",
        "LATE JOB RESULT",
    )
    .await;
    assert!(apply(database, None, 1).await.unwrap().is_empty());
    let (owned, omitted) = report_queries::owned_reports(database, "script-worker", 64 * 1024)
        .await
        .unwrap();
    assert!(!omitted);
    assert!(owned
        .iter()
        .any(|r| r.job_id.as_deref() == Some("late-script-job")));
    std::fs::remove_dir_all(fixture.root).unwrap();
}
