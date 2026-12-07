//! Background worker reports owed to the root agent: one row per background
//! worker, created when the worker is admitted, completed in the worker's own
//! terminal transaction and marked consumed in the transaction that appends it
//! to the receiving conversation. Domains decide routing, authority and
//! wake-up; these functions perform the conditional writes and scoped reads.
use crate::storage::db::{with_transaction, Database, Transaction};

/// Longest public result handed to the receiving agent. The worker's own
/// conversation keeps the full answer.
const MAX_REPORT_CHARS: usize = 16_000;

/// `(id, child_run_id, job_id, agent_id, outcome, content)` of a ready report.
pub type PendingReport = (i64, Option<String>, Option<String>, String, String, String);

/// Record at admission that this worker reports back to `chat`. This row is
/// the durable fact that the worker runs in the background.
pub async fn expect_in(tx: &mut Transaction<'_>, child: &str, chat: i64) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query("insert into root_reports(child_run_id,chat_id) values($1,$2)")
            .bind(child)
            .bind(chat)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

/// Complete a worker's report in the transaction that made it terminal, so the
/// report exists exactly when the outcome does, whichever path settled it. It
/// is addressed to the nearest ancestor that can still read it, and reports the
/// ended worker had not read move there too. Roots and foreground workers owe
/// no row; only an expected row for this worker changes.
pub(crate) async fn publish_in(
    tx: &mut Transaction<'_>,
    run: &str,
    now: i64,
) -> anyhow::Result<()> {
    let row: Option<(Option<String>, String, i64, bool, String, bool)> =
        sqlx::query_as("select parent_run_id,lifecycle_status,chat_id,case when json_valid(request_json) then json_extract(request_json,'$.workflow') is not null else false end,case when json_valid(request_json) then coalesce(json_extract(request_json,'$.agent_id'),'') else '' end,case when json_valid(request_json) then coalesce(json_extract(request_json,'$.memory_worker'),false) else false end from agent_runs where id=$1")
            .bind(run)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    let Some((parent, outcome, chat, workflow, agent, memory)) = row else {
        return Ok(());
    };
    let (waiting, addressed): (bool, bool) = sqlx::query_as(
        "select exists(select 1 from root_reports where child_run_id=$1 and ready_at is null),exists(select 1 from root_reports where chat_id=$2 and consumed_message_id is null)",
    )
    .bind(run)
    .bind(chat)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if parent.is_none() && !waiting {
        return Ok(());
    }
    // Build the report from stored facts, never caller-supplied parent or agent IDs.
    let body: Option<String> = if outcome == "completed" {
        sqlx::query_scalar("select coalesce((select content from worker_results where run_id=$1),(select content from messages where chat_id=$2 and role='assistant' order by id desc limit 1))")
            .bind(run).bind(chat).fetch_one(&mut **tx.transaction_mut()).await?
    } else {
        sqlx::query_scalar("select error from agent_runs where id=$1")
            .bind(run)
            .fetch_one(&mut **tx.transaction_mut())
            .await?
    };
    let content = bounded(
        body.filter(|body| !body.trim().is_empty())
            .unwrap_or_else(|| format!("Subagent run {outcome}.")),
    );
    if let Some(parent) = &parent {
        let summary = if memory && outcome == "completed" {
            "Memory agent finished.".to_owned()
        } else {
            crate::runs::coordinator::bounded_summary(&content)
        };
        let report =
            serde_json::to_string(&kanto_contracts::runs::AgentEvent::ChildRunCompleted {
                run_id: run.to_owned(),
                agent_id: agent,
                ok: outcome == "completed",
                summary,
            })?;
        super::events::append_serialized_in(tx, parent, &report).await?;
    }
    if !waiting && !addressed {
        return Ok(());
    }
    let recipient = if let Some(parent) = parent {
        recipient_chat(tx.transaction_mut(), &parent).await?
    } else {
        // Only an expected workflow-task report authorizes a parentless source.
        // It was captured with caller ownership in ordinary task admission.
        let recipient: Option<i64> = sqlx::query_scalar("select p.chat_id from root_reports p join agent_runs r on r.id=p.child_run_id where p.child_run_id=$1 and case when json_valid(r.request_json) then json_extract(r.request_json,'$.workflow') is not null else false end")
            .bind(run).fetch_optional(&mut **tx.transaction_mut()).await?;
        let Some(recipient) = recipient else {
            return Ok(());
        };
        recipient
    };
    if addressed && !workflow {
        sqlx::query(
            "update root_reports set chat_id=$2 where chat_id=$1 and consumed_message_id is null",
        )
        .bind(chat)
        .bind(recipient)
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    if !waiting {
        return Ok(());
    }
    sqlx::query(
        "update root_reports set chat_id=$2,ready_at=$3,outcome=$4,content=$5 where child_run_id=$1 and ready_at is null",
    )
    .bind(run)
    .bind(recipient)
    .bind(now)
    .bind(&outcome)
    .bind(&content)
    .execute(&mut **tx.transaction_mut())
    .await?;
    Ok(())
}

/// Commands use the same queue and continuation policy as workers. The report
/// is addressed like a worker's: a command started by a worker that has already
/// ended goes to the worker's parent, because the ended worker never reads it.
pub(crate) async fn publish_job_in(
    tx: &mut Transaction<'_>,
    job: &str,
    content: &str,
    outcome: &str,
) -> anyhow::Result<()> {
    let now = i64::try_from(crate::storage::unix_timestamp()?)?;
    with_transaction!(tx, |conn| {
        let started_by: String =
            sqlx::query_scalar("select started_by_run_id from background_jobs where id=$1")
                .bind(job)
                .fetch_one(&mut **conn)
                .await?;
        let recipient = recipient_chat(conn, &started_by).await?;
        sqlx::query("insert into root_reports(job_id,chat_id,ready_at,outcome,content) values($1,$2,$3,$4,$5)")
            .bind(job).bind(recipient).bind(now).bind(outcome).bind(content)
            .execute(&mut **conn).await?;
        Ok(())
    })
}

fn bounded(body: String) -> String {
    match body.char_indices().nth(MAX_REPORT_CHARS) {
        Some((end, _)) => format!(
            "{}\n[Report truncated; the worker conversation keeps the full answer.]",
            &body[..end]
        ),
        None => body,
    }
}

/// The conversation of the nearest ancestor, starting at `start`, that has not
/// ended or is a root. An ended worker cannot read a report, a root can be
/// continued.
async fn recipient_chat(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    start: &str,
) -> anyhow::Result<i64> {
    let mut node = start.to_owned();
    for _ in 0..=crate::runs::children::MAX_SUBAGENT_DEPTH {
        let (parent, status, chat, workflow): (Option<String>, String, i64, bool) = sqlx::query_as(
            "select parent_run_id,lifecycle_status,chat_id,case when json_valid(request_json) then json_extract(request_json,'$.workflow') is not null else false end from agent_runs where id=$1",
        )
        .bind(&node)
        .fetch_one(&mut **tx)
        .await?;
        // Even an ended script owns its intermediate reports. Its one final
        // report is the only result that crosses the script boundary.
        if workflow {
            return Ok(chat);
        }
        match parent {
            Some(parent)
                if matches!(
                    status.as_str(),
                    "completed" | "failed" | "cancelled" | "interrupted"
                ) =>
            {
                node = parent;
            }
            _ => return Ok(chat),
        }
    }
    anyhow::bail!("Report routing left the worker hierarchy.")
}

/// The prepared report is still queued for the same conversation.
pub(crate) async fn still_pending_in(
    tx: &mut Transaction<'_>,
    chat: i64,
    id: i64,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from root_reports where id=$1 and chat_id=$2 and ready_at is not null and consumed_message_id is null)")
        .bind(id)
        .bind(chat)
        .fetch_one(&mut **tx.transaction_mut())
        .await?)
}

// A retry's history starts at its accepted retry, not at its failed source.
macro_rules! retry_report_scope {
    ($run:literal) => {
        concat!(
            "coalesce(
                (select child.root_run_id from agent_runs child where child.id=p.child_run_id),
                (select starter.root_run_id from background_jobs j
                    join agent_runs starter on starter.id=j.started_by_run_id where j.id=p.job_id)
            ) in (
                with recursive attempts(id,previous_run_id,chat_id) as (
                    select id,previous_run_id,chat_id from agent_runs where id=",
            $run,
            "
                    union
                    select prev.id,prev.previous_run_id,prev.chat_id
                    from agent_runs prev join attempts a on prev.id=a.previous_run_id
                    where prev.parent_run_id is null and prev.chat_id=a.chat_id
                    and not exists(select 1 from run_retry_receipts rr where rr.run_id=a.id and rr.chat_id=a.chat_id)
                )
                select id from attempts
                where exists(select 1 from run_retry_receipts rr
                    join attempts a on a.id=rr.run_id and a.chat_id=rr.chat_id)
            )"
        )
    };
}

const PENDING_REPORTS: &str = concat!(
    "select p.id,p.child_run_id,p.job_id,case when json_valid(r.request_json) then coalesce(json_extract(r.request_json,'$.agent_id'),'') else '' end,p.outcome,p.content from root_reports p left join agent_runs r on r.id=p.child_run_id where p.chat_id=$1 and p.ready_at is not null and p.consumed_message_id is null and ($3 is null or ",
    retry_report_scope!("$3"),
    ") order by p.ready_at,p.id limit $2"
);

pub async fn pending(
    database: &Database,
    chat: i64,
    limit: i64,
) -> anyhow::Result<Vec<PendingReport>> {
    pending_scoped(database, chat, limit, None).await
}

pub(crate) async fn pending_scoped(
    database: &Database,
    chat: i64,
    limit: i64,
    root: Option<&str>,
) -> anyhow::Result<Vec<PendingReport>> {
    let q = PENDING_REPORTS;
    Ok(sqlx::query_as(q)
        .bind(chat)
        .bind(limit)
        .bind(root)
        .fetch_all(database.pool())
        .await?)
}

/// Oldest ready reports of a conversation, in completion order.
#[cfg(test)]
pub(crate) async fn pending_in(
    tx: &mut Transaction<'_>,
    chat: i64,
    limit: i64,
) -> anyhow::Result<Vec<PendingReport>> {
    let root = None::<&str>;
    let q = PENDING_REPORTS;
    with_transaction!(tx, |conn| Ok(sqlx::query_as(q)
        .bind(chat)
        .bind(limit)
        .bind(root)
        .fetch_all(&mut **conn)
        .await?))
}

/// Mark one report consumed at the message that carries it. False means
/// another writer already consumed it.
pub async fn mark_consumed_in(
    tx: &mut Transaction<'_>,
    id: i64,
    message: i64,
) -> anyhow::Result<bool> {
    let q = "update root_reports set consumed_message_id=$2 where id=$1 and ready_at is not null and consumed_message_id is null";
    with_transaction!(tx, |conn| Ok(sqlx::query(q)
        .bind(id)
        .bind(message)
        .execute(&mut **conn)
        .await?
        .rows_affected()
        == 1))
}

/// The conversation's latest root attempt, when it can be continued for the
/// reports waiting on it: it completed (a stopped, failed or interrupted
/// attempt stays stopped), nobody continued it yet
/// and a report that may wake it is waiting. A bare cancellation never wakes a
/// root, and a report already refused for this root waits for the next one.
macro_rules! continuable_root {
    () => {
        concat!(
            "r.parent_run_id is null and case when json_valid(r.request_json) then json_extract(r.request_json,'$.workflow') is null else false end and r.rowid=(select max(l.rowid) from agent_runs l where l.chat_id=r.chat_id and l.parent_run_id is null) and r.lifecycle_status='completed' and r.cancel_requested_at is null and not exists(select 1 from agent_runs s where s.previous_run_id=r.id) and exists(select 1 from root_reports p where p.chat_id=r.chat_id and p.ready_at is not null and p.consumed_message_id is null and p.blocked is null and p.outcome<>'cancelled' and (case when json_valid(r.request_json) then json_extract(r.request_json,'$.fresh_retry') end is null or ",
            retry_report_scope!("r.id"),
            "))"
        )
    };
}

/// Conversations whose idle root can be continued for waiting reports.
pub async fn idle_chats(database: &Database, limit: i64) -> anyhow::Result<Vec<i64>> {
    let q = concat!(
        "select distinct r.chat_id from agent_runs r where ",
        continuable_root!(),
        " order by r.chat_id limit $1"
    );
    Ok({
        let p = database.pool();
        sqlx::query_scalar(q).bind(limit).fetch_all(p).await?
    })
}

/// Record why the waiting reports of `chat` did not continue its idle root.
/// They stay queued, inspectable and deliverable by the next root of the
/// conversation, and the dispatcher stops re-evaluating them.
pub async fn block(
    database: &Database,
    chat: i64,
    previous: &str,
    reason: &str,
) -> anyhow::Result<()> {
    let q = concat!(
        "update root_reports as p set blocked=$2 where p.chat_id=$1 and p.ready_at is not null
         and p.consumed_message_id is null and p.blocked is null and exists(
             select 1 from agent_runs r where r.id=$3
             and r.rowid=(select max(l.rowid) from agent_runs l where l.chat_id=$1 and l.parent_run_id is null)
             and (case when json_valid(r.request_json) then json_extract(r.request_json,'$.fresh_retry') end is null or ",
        retry_report_scope!("r.id"),
        "))"
    );
    {
        let p = database.pool();
        sqlx::query(q)
            .bind(chat)
            .bind(reason)
            .bind(previous)
            .execute(p)
            .await?;
    }
    Ok(())
}

/// Background workers that have not reported yet and are still active.
pub async fn unfinished_workers(
    database: &Database,
    limit: i64,
    live: &[String],
    after: i64,
) -> anyhow::Result<Vec<(i64, String)>> {
    let q = "select p.rowid,p.child_run_id from root_reports p join agent_runs r on r.id=p.child_run_id where p.ready_at is null and r.lifecycle_status in ('queued','running','cancelling') and r.id not in (select value from json_each($2)) and p.rowid>$3 order by p.rowid limit $1";
    Ok(sqlx::query_as(q)
        .bind(limit)
        .bind(serde_json::to_string(live)?)
        .bind(after)
        .fetch_all(database.pool())
        .await?)
}

/// Page through active attempts and abandoned provider bindings needing recovery.
pub async fn active_runs_page(
    database: &Database,
    after: i64,
) -> anyhow::Result<Vec<(i64, String)>> {
    let q = "select r.rowid,r.id from agent_runs r where r.rowid>$1 and (r.lifecycle_status in ('queued','running','cancelling') or exists(select 1 from provider_sessions s where s.chat_id=r.chat_id and s.run_id=r.id and s.state='active')) order by r.rowid limit 128";
    Ok(sqlx::query_as(q)
        .bind(after)
        .fetch_all(database.pool())
        .await?)
}

const CONTINUABLE: &str = concat!(
    "select r.id,r.request_json from agent_runs r where r.chat_id=$1 and ",
    continuable_root!()
);

pub async fn continuable_root(
    database: &Database,
    chat: i64,
) -> anyhow::Result<Option<(String, String)>> {
    Ok({
        let p = database.pool();
        sqlx::query_as(CONTINUABLE)
            .bind(chat)
            .fetch_optional(p)
            .await?
    })
}

pub async fn continuable_root_in(
    tx: &mut Transaction<'_>,
    chat: i64,
) -> anyhow::Result<Option<(String, String)>> {
    with_transaction!(tx, |conn| Ok(sqlx::query_as(CONTINUABLE)
        .bind(chat)
        .fetch_optional(&mut **conn)
        .await?))
}

/// Resolve the oldest root attempt, optionally correlated to an outer SQL row.
pub(super) fn original_run_sql(run: &str) -> String {
    format!("with recursive attempts(id,previous_run_id) as (select root.id,root.previous_run_id from agent_runs r join agent_runs root on root.id=coalesce(r.root_run_id,r.id) where r.id={run} union select r.id,r.previous_run_id from agent_runs r join attempts a on r.id=a.previous_run_id) select id from attempts where previous_run_id is null")
}

/// The first root attempt owns the original schedule capture. Workers resolve
/// through their root before following the persisted continuation links.
pub(crate) async fn original_run_in(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<Option<String>> {
    let mut sql = sqlx::QueryBuilder::new(original_run_sql("$1"));
    with_transaction!(tx, |conn| Ok(sql
        .build_query_scalar()
        .bind(run)
        .fetch_optional(&mut **conn)
        .await?))
}

/// Insert the queued continuation: a new root attempt in the same conversation
/// linked to the attempt it continues. The unique link allows one successor.
pub async fn insert_continuation_in(
    tx: &mut Transaction<'_>,
    id: &str,
    chat: i64,
    request_json: &str,
    previous: &str,
) -> anyhow::Result<()> {
    let q = "insert into agent_runs(id,chat_id,request_json,status,lifecycle_status,phase,root_run_id,depth,reasoning_protocol,previous_run_id) values($1,$2,$3,'queued','queued','queued',$1,0,1,$4)";
    with_transaction!(tx, |conn| {
        sqlx::query(q)
            .bind(id)
            .bind(chat)
            .bind(request_json)
            .bind(previous)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

#[derive(serde::Serialize, sqlx::FromRow)]
pub(crate) struct OwnedReport {
    pub run_id: Option<String>,
    pub job_id: Option<String>,
    pub outcome: String,
    pub content: String,
}
/// Nested results are returned to the script as data, never forwarded separately
/// into the lead's context. Full reports remain canonical and inspectable.
pub(crate) async fn owned_reports(
    database: &Database,
    run: &str,
    mut bytes: usize,
) -> anyhow::Result<(Vec<OwnedReport>, bool)> {
    use futures_util::TryStreamExt;

    let mut rows = sqlx::query_as::<_, OwnedReport>("with recursive subtree(id) as (select id from agent_runs where id=$1 union select r.id from agent_runs r join subtree s on r.parent_run_id=s.id or r.previous_run_id=s.id) select p.child_run_id as run_id,p.job_id,p.outcome,substr(p.content,1,16000) as content from root_reports p left join background_jobs j on j.id=p.job_id where p.ready_at is not null and (p.child_run_id in (select id from subtree) or j.started_by_run_id in (select id from subtree)) order by p.id limit 65")
        .bind(run)
        .fetch(database.pool());
    let mut reports = Vec::new();
    while let Some(report) = rows.try_next().await? {
        let size = serde_json::to_vec(&report)?.len() + 1;
        if reports.len() == 64 || size > bytes {
            return Ok((reports, true));
        }
        bytes -= size;
        reports.push(report);
    }
    Ok((reports, false))
}
