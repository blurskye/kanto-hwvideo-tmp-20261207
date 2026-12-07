//! Reservations span a task's complete native run tree, including compaction and
//! delegated tool calls. These count attempts/operations, never invented spend.
use crate::storage::db::{queries::tasks as task_queries, Database};

pub async fn reserve_model(database: &Database, run: &str) -> anyhow::Result<()> {
    reserve(database, run, true).await
}
pub async fn reserve_tool(database: &Database, run: &str) -> anyhow::Result<()> {
    reserve(database, run, false).await
}
/// Conditional admission of NEW competing work. A refused claim does not stop
/// an already admitted effect or rewrite the root's limit reason. The native
/// coordinator still uses reserve_model/reserve_tool for its OWN next effect.
pub async fn try_reserve_model(database: &Database, run: &str) -> anyhow::Result<()> {
    try_reserve(database, run, true).await
}
pub async fn try_reserve_tool(database: &Database, run: &str) -> anyhow::Result<()> {
    try_reserve(database, run, false).await
}
async fn try_reserve(database: &Database, run: &str, model: bool) -> anyhow::Result<()> {
    match debit(database, run, model, false).await? {
        Some(true) => Ok(()),
        Some(false) => anyhow::bail!("Accepted shared limits expired, work stopped or authority changed; no new operation was reserved."),
        None => anyhow::bail!("Accepted shared work limits are unavailable; no new operation was reserved."),
    }
}
async fn debit(
    database: &Database,
    run: &str,
    model: bool,
    record_reason: bool,
) -> anyhow::Result<Option<bool>> {
    // Sealed sender authority has its own current-grant checks. Its debit is
    // the SAME connector ledger hooks/provider guards inspect, never a second
    // reservation followed by the generic shared debit.
    match crate::runs::admission::delegated_connectors::reserve(database, run, model).await? {
        Some(value) => Ok(Some(value)),
        None => {
            crate::storage::db::queries::tasks::reserve_shared_effect(
                database,
                run,
                model,
                record_reason,
            )
            .await
        }
    }
}
async fn reserve(database: &Database, run: &str, model: bool) -> anyhow::Result<()> {
    let reserved = debit(database, run, model, true).await?;
    require_reservation(database, run, reserved).await
}

pub(crate) async fn require_reservation(
    database: &Database,
    run: &str,
    reserved: Option<bool>,
) -> anyhow::Result<()> {
    if reserved == Some(true) {
        return Ok(());
    }
    reservation_failed(database, run, reserved).await
}

pub(crate) async fn reservation_failed(
    database: &Database,
    run: &str,
    reserved: Option<bool>,
) -> anyhow::Result<()> {
    if let Some((_task, root)) = task_queries::task_for_run(database, run).await? {
        crate::runs::cancellation::request_cancellation(database, &root).await?;
        anyhow::bail!(
            "Task stopped, lost authority, or reached its limit; no new operation was started."
        );
    }
    if reserved == Some(false) {
        if let Some((_, _, _, root, _)) =
            crate::runs::service::load_execution(database, run).await?
        {
            crate::runs::cancellation::request_cancellation(database, &root).await?;
        }
        anyhow::bail!("Accepted shared model/tool/elapsed limits expired, work stopped or authority changed; no new operation was started.");
    }
    anyhow::bail!("Accepted shared work limits are unavailable. Historical/no-task chat is not unlimited; submit work under a real configured chat budget policy.");
}

pub(super) async fn expire(database: &Database, task: i64) -> anyhow::Result<bool> {
    task_queries::expire(database, task).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::{
        queries::runs,
        test_support::{self, Fixture},
    };

    #[tokio::test]
    async fn historical_no_task_without_accepted_ledger_is_not_unlimited() {
        let fixture = Fixture::sqlite().await;
        test_support::seed_user(&fixture.database, "owner").await;
        runs::submissions::fixture::insert_agent_run(&fixture.database, "historical", 1, "{}")
            .await
            .unwrap();
        assert!(
            crate::runs::lifecycle::mark_running(&fixture.database, "historical")
                .await
                .unwrap()
        );
        for model in [true, false] {
            let error = reserve(&fixture.database, "historical", model)
                .await
                .unwrap_err();
            assert!(error.to_string().contains("limits are unavailable"));
        }
        assert_eq!(
            crate::runs::lifecycle::status(&fixture.database, "historical")
                .await
                .unwrap(),
            Some(kanto_contracts::runs::RunLifecycleState::Running),
            "absence denies new effects, not a retroactive grant or invented historical rewrite"
        );
        std::fs::remove_dir_all(fixture.root).unwrap();
    }

    #[tokio::test]
    async fn shared_task_reservation_debits_once_keeps_limit_reason_and_cancels_exact_root() {
        let fixture = Fixture::sqlite().await;
        let database = &fixture.database;
        test_support::seed_user(database, "owner").await;
        test_support::seed_task(database, 71, "bounded").await;
        runs::submissions::fixture::insert_agent_run(database, "task-root", 1, "{}")
            .await
            .unwrap();
        test_support::attach_task_execution(database, 71, "owned-budget", "task-root", 1).await;
        assert!(crate::runs::lifecycle::mark_running(database, "task-root")
            .await
            .unwrap());
        reserve_model(database, "task-root").await.unwrap();
        assert!(reserve_model(database, "task-root").await.is_err());
        let counters: (i64, i64, Option<String>) = sqlx::query_as(
            "select model_used,tool_used,limit_reason from task_executions where task_id=71",
        )
        .fetch_one(database.sqlite_pool().unwrap())
        .await
        .unwrap();
        assert_eq!(counters, (1, 0, Some("Model-attempt limit reached".into())));
        assert_eq!(
            crate::runs::lifecycle::status(database, "task-root")
                .await
                .unwrap(),
            Some(kanto_contracts::runs::RunLifecycleState::Cancelling)
        );
        assert!(reserve_tool(database, "task-root").await.is_err());
        let counters: (i64, i64) =
            sqlx::query_as("select model_used,tool_used from task_executions where task_id=71")
                .fetch_one(database.sqlite_pool().unwrap())
                .await
                .unwrap();
        assert_eq!(counters, (1, 0), "cancelled work cannot debit again");
        std::fs::remove_dir_all(fixture.root).unwrap();
    }
}

#[cfg(test)]
mod waiting_tests {
    use super::*;
    use crate::storage::db::test_support::{self, Fixture};
    #[tokio::test]
    async fn count_limit_after_human_wait_is_not_reported_as_elapsed_time() {
        for model in [true, false] {
            let fixture = Fixture::sqlite().await;
            let db = &fixture.database;
            test_support::seed_user(db, "owner").await;
            test_support::seed_task(db, 71, "bounded").await;
            crate::storage::db::queries::runs::submissions::fixture::insert_agent_run(
                db, "root", 1, "{}",
            )
            .await
            .unwrap();
            test_support::attach_task_execution(db, 71, "budget", "root", 1).await;
            crate::runs::lifecycle::mark_running(db, "root")
                .await
                .unwrap();
            sqlx::query("insert into pending_questions(id,chat_id,run_id,tool_call_id,questions_json,created_at,answered_at,status) values('question',1,'root','call','[]',unixepoch()-200,unixepoch(),'answered')").execute(db.sqlite_pool().unwrap()).await.unwrap();
            sqlx::query("update task_executions set deadline=unixepoch()-100,model_used=1,tool_used=1,model_limit=1,tool_limit=1").execute(db.sqlite_pool().unwrap()).await.unwrap();
            assert!(reserve(db, "root", model).await.is_err());
            let reason: String =
                sqlx::query_scalar("select limit_reason from task_executions where task_id=71")
                    .fetch_one(db.sqlite_pool().unwrap())
                    .await
                    .unwrap();
            assert_eq!(
                reason,
                if model {
                    "Model-attempt limit reached"
                } else {
                    "Tool-call limit reached"
                }
            );
            std::fs::remove_dir_all(fixture.root).unwrap();
        }
    }
}
