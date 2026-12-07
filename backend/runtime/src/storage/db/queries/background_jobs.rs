//! Chat-owned command rows, output cursors and atomic report publication.
use crate::storage::db::{with_transaction, Database, Transaction};
use kanto_contracts::tools::project::{BackgroundJob, JobNotify, BACKGROUND_JOB_HISTORY_PAGE_SIZE};
use sqlx::Row;

pub struct StoredJob {
    pub job: BackgroundJob,
    pub output_start: i64,
}
fn decode_job(row: &sqlx::sqlite::SqliteRow) -> anyhow::Result<BackgroundJob> {
    Ok(BackgroundJob {
        id: row.try_get("id")?,
        chat_id: row.try_get("chat_id")?,
        started_by_run_id: row.try_get("started_by_run_id")?,
        command: row.try_get("command")?,
        cwd: row.try_get("cwd")?,
        notify: match row.try_get::<&str, _>("notify")? {
            "lines" => JobNotify::Lines,
            _ => JobNotify::Exit,
        },
        status: row.try_get("status")?,
        exit_code: row.try_get("exit_code")?,
        started_at: row.try_get("started_at")?,
        ended_at: row.try_get("ended_at")?,
    })
}
fn decode(row: sqlx::sqlite::SqliteRow) -> anyhow::Result<StoredJob> {
    let output_start: i64 = row.try_get("output_start")?;
    anyhow::ensure!(
        output_start >= 0,
        "Background command output offset is invalid."
    );
    Ok(StoredJob {
        job: decode_job(&row)?,
        output_start,
    })
}

#[cfg(test)]
pub(crate) async fn insert(
    database: &Database,
    job: &BackgroundJob,
    principal: &str,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    insert_in(&mut tx, job, principal).await?;
    tx.commit().await
}

/// `principal` is the user whose run started the command. Only that user can
/// list, read or stop it, even when other admins use the same chat.
pub(crate) async fn insert_in(
    tx: &mut Transaction<'_>,
    job: &BackgroundJob,
    principal: &str,
) -> anyhow::Result<()> {
    let count: i64 = sqlx::query_scalar(
        "select count(*) from background_jobs where chat_id=$1 and status='running'",
    )
    .bind(job.chat_id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    anyhow::ensure!(
        count < 8,
        "This chat already has 8 running background commands. Stop one before starting another."
    );
    sqlx::query("insert into background_jobs(id,chat_id,started_by_run_id,principal,command,cwd,notify,status,started_at) values($1,$2,$3,$4,$5,$6,$7,'running',$8)")
        .bind(&job.id).bind(job.chat_id).bind(&job.started_by_run_id).bind(principal).bind(&job.command).bind(&job.cwd)
        .bind(if job.notify == JobNotify::Lines { "lines" } else { "exit" })
        .bind(job.started_at).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
pub async fn get(database: &Database, chat: i64, id: &str) -> anyhow::Result<StoredJob> {
    let row = sqlx::query("select * from background_jobs where chat_id=$1 and id=$2")
        .bind(chat)
        .bind(id)
        .fetch_optional(database.pool())
        .await?
        .ok_or_else(|| anyhow::anyhow!("Background command not found in this chat."))?;
    decode(row)
}
/// Whether `principal` started the command `id` in `chat`. Another principal's
/// command reads as absent, so its id does not reveal that it exists.
pub async fn owned(
    database: &Database,
    chat: i64,
    principal: &str,
    id: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from background_jobs where chat_id=$1 and principal=$2 and id=$3)",
    )
    .bind(chat)
    .bind(principal)
    .bind(id)
    .fetch_one(database.pool())
    .await?)
}
/// The run that started a background job, in whichever chat the job belongs to.
pub async fn starter_run(database: &Database, id: &str) -> anyhow::Result<String> {
    let run: Option<String> =
        sqlx::query_scalar("select started_by_run_id from background_jobs where id=$1")
            .bind(id)
            .fetch_optional(database.pool())
            .await?;
    run.ok_or_else(|| anyhow::anyhow!("Background job is unavailable."))
}

pub async fn exists(database: &Database, chat: i64, id: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from background_jobs where chat_id=$1 and id=$2)",
    )
    .bind(chat)
    .bind(id)
    .fetch_one(database.pool())
    .await?)
}
pub async fn list(
    database: &Database,
    chat: i64,
    principal: &str,
    before: Option<&str>,
) -> anyhow::Result<Vec<BackgroundJob>> {
    // Include active jobs on the first page only. A history cursor belongs to
    // the same chat and principal and follows the listing's tie-break on id.
    sqlx::query(
        "with cursor as (
             select started_at,id from background_jobs
             where chat_id=$1 and principal=$2 and id=$3 and status<>'running'
         ), recent as (
             select j.* from background_jobs j
             where j.chat_id=$1 and j.principal=$2 and j.status<>'running'
               and ($3 is null or exists (
                   select 1 from cursor c
                   where j.started_at<c.started_at or (j.started_at=c.started_at and j.id<c.id)
               ))
             order by j.started_at desc,j.id desc limit $4
         )
         select * from background_jobs where chat_id=$1 and principal=$2 and status='running' and $3 is null
         union all select * from recent order by started_at desc,id desc",
    )
    .bind(chat)
    .bind(principal)
    .bind(before)
    .bind(BACKGROUND_JOB_HISTORY_PAGE_SIZE as i64)
    .fetch_all(database.pool())
    .await?
    .iter()
    .map(decode_job)
    .collect()
}
#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ListCursor {
    pub(crate) started_at: i64,
    pub(crate) id: String,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[derive(sqlx::FromRow)]
pub(crate) struct JobPreview {
    pub(crate) id: String,
    pub(crate) command: String,
    pub(crate) status: String,
    pub(crate) exit_code: Option<i32>,
    pub(crate) started_at: i64,
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
pub(crate) async fn list_previews(
    database: &Database,
    chat: i64,
    principal: &str,
    before: Option<&ListCursor>,
    limit: i64,
) -> anyhow::Result<Vec<JobPreview>> {
    let query = match before {
        Some(cursor) => sqlx::query_as(
            "select id,substr(command,1,200) as command,status,exit_code,started_at \
             from background_jobs where chat_id=$1 and principal=$2 \
             and (started_at,id)<($3,$4) order by started_at desc,id desc limit $5",
        )
        .bind(chat)
        .bind(principal)
        .bind(cursor.started_at)
        .bind(&cursor.id),
        None => sqlx::query_as(
            "select id,substr(command,1,200) as command,status,exit_code,started_at \
             from background_jobs where chat_id=$1 and principal=$2 \
             order by started_at desc,id desc limit $3",
        )
        .bind(chat)
        .bind(principal),
    };
    Ok(query.bind(limit).fetch_all(database.pool()).await?)
}

pub async fn running(database: &Database) -> anyhow::Result<Vec<BackgroundJob>> {
    sqlx::query(
        "select id,chat_id,started_by_run_id,command,cwd,notify,status,exit_code,started_at,ended_at
         from background_jobs where status='running'",
    )
    .fetch_all(database.pool())
    .await?
    .iter()
    .map(decode_job)
    .collect()
}
pub async fn retained_ids(database: &Database) -> anyhow::Result<Vec<String>> {
    Ok(sqlx::query_scalar("select id from background_jobs")
        .fetch_all(database.pool())
        .await?)
}

pub async fn completed_ids_in(tx: &mut Transaction<'_>, chat: i64) -> anyhow::Result<Vec<String>> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(
        "select id from background_jobs where chat_id=$1 and status<>'running'"
    )
    .bind(chat)
    .fetch_all(&mut **conn)
    .await?))
}

pub async fn set_output_start(database: &Database, id: &str, start: i64) -> anyhow::Result<()> {
    sqlx::query("update background_jobs set output_start=$2 where id=$1")
        .bind(id)
        .bind(start)
        .execute(database.pool())
        .await?;
    Ok(())
}
pub async fn publish(database: &Database, id: &str, content: &str) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    super::runs::root_reports::publish_job_in(&mut tx, id, content, "running").await?;
    tx.commit().await
}
pub async fn finish(
    database: &Database,
    id: &str,
    status: &str,
    code: Option<i32>,
    content: &str,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    if finish_in(&mut tx, id, status, code).await? {
        super::runs::root_reports::publish_job_in(
            &mut tx,
            id,
            content,
            match (status, code) {
                ("exited", Some(0)) => "completed",
                ("stopped", _) => "cancelled",
                ("interrupted", _) => "interrupted",
                _ => "failed",
            },
        )
        .await?;
    }
    tx.commit().await
}
async fn finish_in(
    tx: &mut Transaction<'_>,
    id: &str,
    status: &str,
    code: Option<i32>,
) -> anyhow::Result<bool> {
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    with_transaction!(tx, |conn| {
        Ok(sqlx::query("update background_jobs set status=$2,exit_code=$3,ended_at=$4 where id=$1 and status='running'")
        .bind(id).bind(status).bind(code).bind(now).execute(&mut **conn).await?.rows_affected() == 1)
    })
}

/// Include terminal starting runs and terminal jobs: a completed worker may
/// still own a command, and its command owner may still be saving settlement.
pub(crate) async fn subtree_jobs(
    database: &Database,
    run: &str,
) -> anyhow::Result<Vec<(String, i64)>> {
    Ok(sqlx::query_as("with recursive attempts(id,previous_run_id) as (select id,previous_run_id from agent_runs where id=$1 union select r.id,r.previous_run_id from agent_runs r join attempts a on r.id=a.previous_run_id), subtree(id) as (select id from attempts where previous_run_id is null union select r.id from agent_runs r join subtree s on r.parent_run_id=s.id or r.previous_run_id=s.id) select j.id,j.chat_id from background_jobs j join subtree s on s.id=j.started_by_run_id order by j.started_at,j.id")
        .bind(run).fetch_all(database.pool()).await?)
}
