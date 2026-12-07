use super::submissions::fixture::{insert_agent_run, insert_agent_run_with_parent};
use super::*;
use crate::runs::lifecycle::{ActiveStatus, TerminalStatus};
use crate::storage::db::migrations::runs::migrate_agent_runs;
use crate::storage::db::Database;

/// Minimal schema for run-query tests; lifecycle columns arrive in migration 14.
async fn base_schema() -> Database {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    let pool = database.sqlite_pool().expect("fixture is sqlite");
    for statement in [
        "create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)",
        "create table users(id text primary key)",
        "create table chats(id integer primary key,title text not null)",
        "insert into chats(id,title) values(1,'fixture')",
        "create table chat_runtime_selections(chat_id integer primary key,agent_id text not null,provider_id text not null,model_id text not null,thinking_variant text not null,updated_at text not null default current_timestamp)",
        "create table messages(id integer primary key,chat_id integer not null,role text,content text)",
    ] {
        sqlx::query(statement).execute(pool).await.unwrap();
    }
    for statement in [
        "create table if not exists agent_runs(id text primary key,chat_id integer not null references chats(id) on delete cascade,request_json text not null,status text not null check(status in ('queued','running','completed','failed')),error text,created_at text not null default current_timestamp,updated_at text not null default current_timestamp)",
        "create table if not exists agent_run_events(run_id text not null references agent_runs(id) on delete cascade,sequence integer not null,event_json text not null,created_at text not null default current_timestamp,primary key(run_id,sequence))",
        "insert into canonical_schema_migrations values(4,'agent_runs',0)",
    ] {
        sqlx::query(statement).execute(pool).await.unwrap();
    }
    database
}

async fn base() -> Database {
    let database = base_schema().await;
    migrate_agent_runs(&database).await.unwrap();
    migrate_agent_runs(&database).await.unwrap();
    crate::tasks::migrate(&database).await.unwrap();
    crate::storage::db::migrations::runs::migrate_agent_runs(&database)
        .await
        .unwrap();
    crate::storage::db::migrations::schedules::migrate(&database)
        .await
        .unwrap();
    database
}

async fn sqlite(database: &Database) -> &sqlx::SqlitePool {
    database.sqlite_pool().expect("fixture is sqlite")
}

#[tokio::test]
async fn migrations_are_idempotent_and_backfill_legacy_runs() {
    let database = base_schema().await;
    let pool = sqlite(&database).await;
    sqlx::query("insert into agent_runs(id,chat_id,request_json,status) values('legacy',1,'{}','completed')")
        .execute(pool)
        .await
        .unwrap();
    migrate_agent_runs(&database).await.unwrap();
    // Already applied; calling again must not rewrite or fail.
    migrate_agent_runs(&database).await.unwrap();
    migrate_agent_runs(&database).await.unwrap();
    let versions: Vec<(i64,)> = sqlx::query_as(
        "select version from canonical_schema_migrations where version in (4,14) order by version",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(versions.len(), 2);
    let (status, _request) = load_agent_run(&database, "legacy").await.unwrap().unwrap();
    assert_eq!(status, "completed");
    let execution = agent_run_execution(&database, "legacy")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(execution.1, "{}", "request bytes are preserved");
    assert_eq!(execution.3, "legacy", "root id backfills to itself");
    assert_eq!(execution.4, 0, "legacy depth backfills to zero");
}

#[tokio::test]
async fn events_keep_dense_sequences_and_count_only_completed_turns() {
    let database = base().await;
    insert_agent_run(&database, "run_1", 1, "{}").await.unwrap();
    assert_eq!(
        append_agent_event(&database, "run_1", "{\"type\":\"turn_completed\"}")
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        append_agent_event(&database, "run_1", "{\"type\":\"tool_started\"}")
            .await
            .unwrap(),
        2
    );
    let events = agent_events_after(&database, "run_1", 0).await.unwrap();
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].0, 1);
    assert_eq!(
        agent_events_after(&database, "run_1", 1)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(count_completed_turns(&database, 1).await.unwrap(), 1);
    // The worker's completed turn belongs to its own chat.
    sqlx::query("insert into chats(id,title) values(2,'worker')")
        .execute(database.pool())
        .await
        .unwrap();
    insert_agent_run_with_parent(&database, "child", 2, "{}", Some("run_1"), "run_1", 1)
        .await
        .unwrap();
    append_agent_event(&database, "child", "{\"type\":\"turn_completed\"}")
        .await
        .unwrap();
    assert_eq!(count_completed_turns(&database, 1).await.unwrap(), 1);
    assert_eq!(count_completed_turns(&database, 2).await.unwrap(), 1);
}

#[tokio::test]
async fn terminal_settlement_has_exactly_one_winner() {
    let database = base().await;
    insert_agent_run(&database, "run", 1, "{}").await.unwrap();
    update_agent_run_status(&database, "run", ActiveStatus::Running, None)
        .await
        .unwrap();
    assert_eq!(
        agent_run_status(&database, "run").await.unwrap().as_deref(),
        Some("running")
    );
    assert!(finish_agent_run(
        &database,
        "run",
        TerminalStatus::Completed,
        None,
        &["{\"type\":\"done\"}".into()],
    )
    .await
    .unwrap());
    assert!(!finish_agent_run(
        &database,
        "run",
        TerminalStatus::Failed,
        Some("late"),
        &["{\"type\":\"late\"}".into()],
    )
    .await
    .unwrap());
    assert_eq!(
        agent_run_status(&database, "run").await.unwrap().as_deref(),
        Some("completed")
    );
    assert_eq!(
        agent_events_after(&database, "run", 0).await.unwrap().len(),
        1
    );
    let inspection = inspect_agent_run(&database, "run").await.unwrap().unwrap();
    assert_eq!(inspection.status, "completed");
    assert_eq!(inspection.phase, "terminal");
}

#[tokio::test]
async fn child_report_rolls_back_with_the_terminal_write_and_uses_stored_identity() {
    use crate::storage::db::test_support::execute;
    let database = base().await;
    for parent in ["parent", "unrelated"] {
        insert_agent_run(&database, parent, 1, "{}").await.unwrap();
    }
    insert_agent_run_with_parent(
        &database,
        "child",
        1,
        r#"{"agent_id":"worker"}"#,
        Some("parent"),
        "parent",
        1,
    )
    .await
    .unwrap();
    update_agent_run_status(&database, "child", ActiveStatus::Running, None)
        .await
        .unwrap();
    execute(&database, "create trigger fixture_refuse_child_report before insert on agent_run_events when new.run_id='parent' and json_extract(new.event_json,'$.type')='child_run_completed' begin select raise(abort,'fixture child report fault'); end").await.unwrap();
    let events = [r#"{"type":"run_interrupted","message":"interrupted"}"#.into()];
    let error = finish_agent_run(
        &database,
        "child",
        TerminalStatus::Interrupted,
        Some("interrupted"),
        &events,
    )
    .await
    .unwrap_err();
    assert!(format!("{error:#}").contains("fixture child report fault"));
    assert_eq!(
        agent_run_status(&database, "child")
            .await
            .unwrap()
            .as_deref(),
        Some("running")
    );
    for run in ["child", "parent", "unrelated"] {
        assert!(agent_events_after(&database, run, 0)
            .await
            .unwrap()
            .is_empty());
    }
    execute(&database, "drop trigger fixture_refuse_child_report")
        .await
        .unwrap();
    assert!(finish_agent_run(
        &database,
        "child",
        TerminalStatus::Interrupted,
        Some("interrupted"),
        &events
    )
    .await
    .unwrap());
    assert!(
        !finish_agent_run(&database, "child", TerminalStatus::Completed, None, &events)
            .await
            .unwrap()
    );
    assert_eq!(
        agent_run_status(&database, "child")
            .await
            .unwrap()
            .as_deref(),
        Some("interrupted")
    );
    assert_eq!(
        agent_events_after(&database, "child", 0)
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(agent_events_after(&database, "unrelated", 0)
        .await
        .unwrap()
        .is_empty());
    let reports = agent_events_after(&database, "parent", 0).await.unwrap();
    assert_eq!(reports.len(), 1);
    let report: kanto_contracts::runs::AgentEvent = serde_json::from_str(&reports[0].1).unwrap();
    assert!(
        matches!(report, kanto_contracts::runs::AgentEvent::ChildRunCompleted {
        run_id, agent_id, ok: false, summary,
    } if run_id == "child" && agent_id == "worker" && summary == "interrupted")
    );
    assert!(
        append_agent_event(&database, "parent", &reports[0].1)
            .await
            .is_err(),
        "unique child report row"
    );
}

#[tokio::test]
async fn cancellation_marks_the_whole_subtree_and_records_its_event() {
    let database = base().await;
    insert_agent_run(&database, "root", 1, "{}").await.unwrap();
    insert_agent_run_with_parent(&database, "child", 1, "{}", Some("root"), "root", 1)
        .await
        .unwrap();
    update_agent_run_status(&database, "root", ActiveStatus::Running, None)
        .await
        .unwrap();
    update_agent_run_status(&database, "child", ActiveStatus::Running, None)
        .await
        .unwrap();
    assert_eq!(
        descendant_agent_runs(&database, "root").await.unwrap(),
        vec!["child".to_owned()]
    );
    let affected = crate::runs::cancellation::request_cancellation_count(&database, "root", None)
        .await
        .unwrap();
    assert_eq!(affected, 2);
    assert_eq!(
        agent_run_status(&database, "root")
            .await
            .unwrap()
            .as_deref(),
        Some("cancelling")
    );
    assert_eq!(
        agent_run_status(&database, "child")
            .await
            .unwrap()
            .as_deref(),
        Some("cancelling")
    );
    assert_eq!(
        agent_events_after(&database, "root", 0)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        agent_events_after(&database, "child", 0)
            .await
            .unwrap()
            .len(),
        1
    );
}

#[tokio::test]
async fn latest_active_run_reports_progress_after_a_completed_turn() {
    let database = base().await;
    insert_agent_run(&database, "run", 1, "{}").await.unwrap();
    update_agent_run_status(&database, "run", ActiveStatus::Running, None)
        .await
        .unwrap();
    append_agent_event(&database, "run", "{\"type\":\"turn_completed\"}")
        .await
        .unwrap();
    append_agent_event(
        &database,
        "run",
        "{\"type\": \"assistant_message_completed\"}",
    )
    .await
    .unwrap();
    let latest = crate::runs::service::latest_active(&database, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(latest.run_id, "run");
    assert_eq!(latest.chat_id, 1);
    assert_eq!(latest.status.as_str(), "running");
    assert_eq!(latest.snapshot_sequence, 2, "event sequence");
    assert_eq!(latest.replay_after, 2, "assistant completion sequence");
}

#[tokio::test]
async fn context_usage_accumulates_costs_and_keeps_the_model_pin() {
    let database = base().await;
    insert_agent_run(&database, "run", 1, "{}").await.unwrap();
    let first = persist_context_usage(
        &database,
        "run",
        "provider_a",
        "model_a",
        100,
        20,
        Some(1_000),
        Some(0.10),
        Some(0.20),
        Some(0.01),
        Some(0.02),
    )
    .await
    .unwrap();
    assert_eq!(first.provider_id, "provider_a");
    assert_eq!(first.model_id, "model_a");
    assert_eq!(first.input_tokens, 100);
    let second = persist_context_usage(
        &database,
        "run",
        "provider_a",
        "model_a",
        50,
        10,
        Some(1_000),
        Some(0.05),
        Some(0.10),
        None,
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        second.input_tokens, 50,
        "tokens report the latest run usage"
    );
    assert_eq!(second.output_tokens, 10);
    assert!((second.input_cost.unwrap() - 0.15).abs() < 1e-9);
    let loaded = load_chat_context_usage(&database, 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(loaded.provider_id, "provider_a");
    assert_eq!(loaded.model_id, "model_a");
    assert_eq!(loaded.input_tokens, 50);
    assert!(persist_context_usage(
        &database, "missing", "p", "m", 1, 1, None, None, None, None, None,
    )
    .await
    .is_err());
}

#[tokio::test]
async fn runtime_observations_preserve_the_next_send_preference() {
    let database = base().await;
    let pool = sqlite(&database).await;
    sqlx::query("insert into chat_runtime_selections(chat_id,agent_id,provider_id,model_id,thinking_variant) values(1,'coding','old','old','Default')")
        .execute(pool)
        .await
        .unwrap();
    insert_agent_run(&database, "root", 1, "{}").await.unwrap();
    for _ in 0..2 {
        crate::runs::events::append_event(
            &database,
            "root",
            &kanto_contracts::runs::AgentEvent::RuntimeSelected {
                provider_id: "provider_b".into(),
                model_id: "model_b".into(),
            },
        )
        .await
        .unwrap();
    }
    let (provider, model): (String, String) =
        sqlx::query_as("select provider_id,model_id from chat_runtime_selections where chat_id=1")
            .fetch_one(pool)
            .await
            .unwrap();
    assert_eq!((provider.as_str(), model.as_str()), ("old", "old"));
}
