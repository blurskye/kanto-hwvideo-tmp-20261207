//! Transactional task admission writes. The domain decides whether current
//! principal/bot/directory authority and idempotency allow admission; these
//! functions perform scoped reads and inserts inside one transaction.

use crate::storage::db::{with_transaction, Transaction};

/// One-to-one execution row inserted with an accepted task.
pub struct NewTaskExecution<'a> {
    pub task_id: i64,
    pub principal_id: &'a str,
    pub operation_id: &'a str,
    pub intent_hash: &'a str,
    pub objective: &'a str,
    pub criteria_json: &'a str,
    pub caller_chat_id: Option<i64>,
    pub bot_id: Option<&'a str>,
    pub run_id: &'a str,
    pub limits_json: &'a str,
    pub model_limit: i64,
    pub tool_limit: i64,
    pub worker_limit: i64,
    pub deadline: i64,
    pub chat_id: Option<i64>,
}

pub async fn principal_enabled(tx: &mut Transaction<'_>, user: &str) -> anyhow::Result<bool> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(
        "select exists(select 1 from users where id=$1 and enabled=true and role='admin')"
    )
    .bind(user)
    .fetch_one(&mut **conn)
    .await?,))
}

pub async fn find_submission(
    tx: &mut Transaction<'_>,
    user: &str,
    operation: &str,
) -> anyhow::Result<Option<(i64, String, i64, String)>> {
    with_transaction!(tx, |conn| {
        Ok(
        sqlx::query_as("select t.task_id,t.intent_hash,r.chat_id,t.run_id from task_executions t join agent_runs r on r.id=t.run_id where t.principal_id=$1 and t.operation_id=$2")
            .bind(user)
            .bind(operation)
            .fetch_optional(&mut **conn)
            .await?,
    )
    })
}

pub async fn caller_has_foreign_task(
    tx: &mut Transaction<'_>,
    chat: i64,
    user: &str,
) -> anyhow::Result<bool> {
    with_transaction!(tx, |conn| {
        Ok(
        sqlx::query_scalar("select exists(select 1 from task_executions t join agent_runs r on coalesce(r.root_run_id,r.id)=t.run_id where r.chat_id=$1 and t.principal_id<>$2)")
            .bind(chat)
            .bind(user)
            .fetch_one(&mut **conn)
            .await?,
    )
    })
}

pub async fn chat_exists(tx: &mut Transaction<'_>, chat: i64) -> anyhow::Result<bool> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(
        "select exists(select 1 from chats where id=$1)"
    )
    .bind(chat)
    .fetch_one(&mut **conn)
    .await?,))
}

pub async fn chat_bot(
    tx: &mut Transaction<'_>,
    chat: i64,
) -> anyhow::Result<Option<(String, String)>> {
    with_transaction!(tx, |conn| {
        Ok(sqlx::query_as(
        "select b.id,b.principal_id from chat_bots cb join bots b on b.id=cb.bot_id where cb.chat_id=$1 order by cb.position,cb.bot_id limit 1"
    )
    .bind(chat)
    .fetch_optional(&mut **conn)
    .await?,)
    })
}

pub async fn bot_owned(tx: &mut Transaction<'_>, bot: &str, user: &str) -> anyhow::Result<bool> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(
        "select exists(select 1 from bots where id=$1 and principal_id=$2)"
    )
    .bind(bot)
    .bind(user)
    .fetch_one(&mut **conn)
    .await?,))
}

pub async fn project_for_directory(
    tx: &mut Transaction<'_>,
    directory: &str,
    user: &str,
) -> anyhow::Result<Option<i64>> {
    with_transaction!(tx, |conn| {
        Ok(
        sqlx::query_scalar("select d.project_id from project_directories d join workspaces w on w.id=d.directory_id where d.directory_id=$1 and d.principal_id=$2 and w.principal_id=$2")
            .bind(directory)
            .bind(user)
            .fetch_optional(&mut **conn)
            .await?,
    )
    })
}

pub async fn insert_chat(
    tx: &mut Transaction<'_>,
    title: &str,
    project: Option<i64>,
    bot: Option<&str>,
) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| {
        let chat: i64 =
            sqlx::query_scalar("insert into chats(title,project_id) values($1,$2) returning id")
                .bind(title)
                .bind(project)
                .fetch_one(&mut **conn)
                .await?;
        if let Some(bot) = bot {
            sqlx::query("insert into chat_bots(chat_id,bot_id,position) values($1,$2,0)")
                .bind(chat)
                .bind(bot)
                .execute(&mut **conn)
                .await?;
        }
        Ok(chat)
    })
}

pub async fn insert_goal(tx: &mut Transaction<'_>, chat: i64, value: &str) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query("insert into chat_goals(chat_id,revision,value) values($1,1,$2)")
            .bind(chat)
            .bind(value)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

pub async fn insert_user_message(
    tx: &mut Transaction<'_>,
    chat: i64,
    prompt: &str,
    attachments_json: &str,
) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| {
        let id = sqlx::query(
            "insert into messages(chat_id,role,content,attachments_json) values($1,'user',$2,$3)",
        )
        .bind(chat)
        .bind(prompt)
        .bind(attachments_json)
        .execute(&mut **conn)
        .await?
        .last_insert_rowid();
        Ok(id)
    })
}

pub async fn insert_queued_run(
    tx: &mut Transaction<'_>,
    run_id: &str,
    chat: i64,
    request_json: &str,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query("insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,root_run_id,depth,reasoning_protocol) values($1,$2,$3,'queued','queued','queued',$1,0,1)")
            .bind(run_id)
            .bind(chat)
            .bind(request_json)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

pub async fn insert_note(tx: &mut Transaction<'_>, title: &str) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(
        "insert into tasks(title) values($1) returning id"
    )
    .bind(title)
    .fetch_one(&mut **conn)
    .await?,))
}

pub async fn insert_execution(
    tx: &mut Transaction<'_>,
    execution: &NewTaskExecution<'_>,
) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query("insert into task_executions(task_id,principal_id,operation_id,intent_hash,objective,criteria_json,caller_chat_id,bot_id,run_id,limits_json,model_limit,tool_limit,worker_limit,deadline,chat_id) values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15)")
            .bind(execution.task_id)
            .bind(execution.principal_id)
            .bind(execution.operation_id)
            .bind(execution.intent_hash)
            .bind(execution.objective)
            .bind(execution.criteria_json)
            .bind(execution.caller_chat_id)
            .bind(execution.bot_id)
            .bind(execution.run_id)
            .bind(execution.limits_json)
            .bind(execution.model_limit)
            .bind(execution.tool_limit)
            .bind(execution.worker_limit)
            .bind(execution.deadline)
            .bind(execution.chat_id)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}
