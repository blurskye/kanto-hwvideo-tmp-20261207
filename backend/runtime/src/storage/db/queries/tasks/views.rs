//! Task execution reads, bounded discovery pages, submission reconciliation and
//! authorization-scoped owner lookups. Domain callers keep the policy decisions.

use crate::storage::db::{Database, Transaction};
use kanto_contracts::runs::RunLifecycleState;
use kanto_contracts::tasks::{TaskExecutionStatus, TaskHandle, TaskPage, TaskSummary, TaskView};

macro_rules! view_sql {
    () => {
        "select t.task_id,r.chat_id,t.run_id,t.objective,t.criteria_json,t.caller_chat_id,t.bot_id,r.lifecycle_status,substr(r.error,1,512),t.limits_json,t.model_used,t.tool_used,t.deadline,t.limit_reason,case when json_valid(r.request_json) then json_extract(r.request_json,'$.workflow') is null else false end from task_executions t join agent_runs r on r.id=t.run_id join users u on u.id=t.principal_id where t.principal_id=$1 and u.enabled=true and u.role='admin'"
    };
}

type ViewRow = (
    i64,
    i64,
    String,
    String,
    String,
    Option<i64>,
    Option<String>,
    String,
    Option<String>,
    String,
    i64,
    i64,
    i64,
    Option<String>,
    bool,
);

fn decode_view(row: ViewRow) -> anyhow::Result<TaskView> {
    let (
        task_id,
        chat_id,
        run_id,
        objective,
        criteria,
        caller_chat_id,
        bot_id,
        status,
        error,
        limits,
        models,
        tools,
        deadline,
        limit_reason,
        can_steer,
    ) = row;
    let execution_status = status_value(&status)?;
    Ok(TaskView {
        handle: TaskHandle {
            task_id,
            chat_id,
            run_id,
        },
        objective,
        acceptance_criteria: serde_json::from_str(&criteria)?,
        caller_chat_id,
        bot_id,
        execution_status,
        error,
        limits: serde_json::from_str(&limits)?,
        model_attempts_used: models.try_into()?,
        tool_calls_used: tools.try_into()?,
        deadline,
        can_steer,
        limit_reason,
    })
}

pub fn status_value(status: &str) -> anyhow::Result<TaskExecutionStatus> {
    let state: RunLifecycleState = status
        .parse()
        .map_err(|_| anyhow::anyhow!("Unknown task attempt state."))?;
    Ok(state.into())
}

pub async fn find_task_view(
    database: &Database,
    principal_id: &str,
    id: i64,
) -> anyhow::Result<Option<TaskView>> {
    let query = concat!(view_sql!(), " and t.task_id=$2");
    let row: Option<ViewRow> = {
        let p = database.pool();
        sqlx::query_as(query)
            .bind(principal_id)
            .bind(id)
            .fetch_optional(p)
            .await?
    };
    row.map(decode_view).transpose()
}

pub(crate) async fn owned_run_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    task: i64,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select t.run_id from task_executions t join users u on u.id=t.principal_id
         where t.principal_id=$1 and t.task_id=$2 and u.enabled=true and u.role='admin'",
    )
    .bind(principal)
    .bind(task)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}

pub async fn list_tasks(
    database: &Database,
    principal_id: &str,
    before: Option<i64>,
) -> anyhow::Result<TaskPage> {
    let query="select t.task_id,r.chat_id,t.run_id,substr(t.objective,1,512),length(t.objective)>512,r.lifecycle_status from task_executions t join agent_runs r on r.id=t.run_id join users u on u.id=t.principal_id where t.principal_id=$1 and u.enabled=true and u.role='admin' and t.task_id<$2 order by t.task_id desc limit 33";
    let mut rows: Vec<(i64, i64, String, String, bool, String)> = {
        let p = database.pool();
        sqlx::query_as(query)
            .bind(principal_id)
            .bind(before.unwrap_or(i64::MAX))
            .fetch_all(p)
            .await?
    };
    let more = rows.len() > 32;
    rows.truncate(32);
    let next_before = more.then(|| rows.last().expect("nonempty page").0);
    let tasks = rows
        .into_iter()
        .map(
            |(task_id, chat_id, run_id, objective_preview, objective_truncated, status)| {
                Ok(TaskSummary {
                    handle: TaskHandle {
                        task_id,
                        chat_id,
                        run_id,
                    },
                    objective_preview,
                    objective_truncated,
                    execution_status: status_value(&status)?,
                })
            },
        )
        .collect::<anyhow::Result<_>>()?;
    Ok(TaskPage { tasks, next_before })
}

/// Read before asynchronous preparation so lost acknowledgements do not depend
/// on today's defaults/catalog. This never re-dispatches the accepted operation.
pub async fn find_submission(
    database: &Database,
    principal_id: &str,
    operation: &str,
) -> anyhow::Result<Option<(i64, String)>> {
    let query = "select t.task_id,t.intent_hash from task_executions t where t.principal_id=$1 and t.operation_id=$2";
    Ok({
        let p = database.pool();
        sqlx::query_as(query)
            .bind(principal_id)
            .bind(operation)
            .fetch_optional(p)
            .await?
    })
}

/// Legacy chats remain under their existing policy. Task attempts, including
/// child chats, cannot be controlled through a weaker generic run endpoint.
pub async fn task_owner_for_run(database: &Database, run: &str) -> anyhow::Result<Option<String>> {
    let q="with recursive attempts(principal_id,id) as (select principal_id,run_id from task_executions union all select a.principal_id,r.previous_run_id from attempts a join agent_runs r on r.id=a.id where r.previous_run_id is not null) select a.principal_id from attempts a join agent_runs r on coalesce(r.root_run_id,r.id)=a.id where r.id=$1";
    Ok({
        let p = database.pool();
        sqlx::query_scalar(q).bind(run).fetch_optional(p).await?
    })
}

// Start with this chat's run roots (also covers worker chats). Follow
// successors by previous_run_id to the attempt now bound to a task.
const TASK_CHAT_OWNERS: &str = "with recursive attempts(id) as (
    select coalesce(root_run_id,id) from agent_runs where chat_id=$1
    and json_extract(case when json_valid(request_json) then request_json end,'$.project_resume_chat') is null
    union
    select r.id from attempts a join agent_runs r on r.previous_run_id=a.id
)
select principal_id from task_executions where chat_id=$1
union
select t.principal_id from attempts a join task_executions t on t.run_id=a.id
join agent_runs root on root.id=t.run_id where t.chat_id is not null or root.chat_id<>$1";

pub(crate) async fn task_chat_owners_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    chat: i64,
) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar(TASK_CHAT_OWNERS)
        .bind(chat)
        .fetch_all(&mut **tx.transaction_mut())
        .await?)
}

pub async fn active_page(
    database: &Database,
    after: i64,
) -> anyhow::Result<Vec<(i64, String, i64)>> {
    let query = "select t.task_id,t.run_id,t.deadline from task_executions t where t.task_id>$1 and exists(with recursive attempts(id,previous_run_id) as (select id,previous_run_id from agent_runs where id=t.run_id union select r.id,r.previous_run_id from agent_runs r join attempts a on r.id=a.previous_run_id) select 1 from agent_runs r where coalesce(r.root_run_id,r.id) in (select id from attempts) and r.lifecycle_status in ('queued','running','cancelling')) order by t.task_id limit 32";
    Ok({
        let p = database.pool();
        sqlx::query_as(query).bind(after).fetch_all(p).await?
    })
}
