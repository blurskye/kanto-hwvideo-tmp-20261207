//! The run list across chats, cut to a time window. Visibility comes from the same
//! fragments as single-run observation, so the two cannot disagree on who may see a run.
//!
//! `agent_runs.created_at` is a `current_timestamp` text, and `updated_at` is that
//! text until the first update and unix seconds as text after it. Both are turned
//! into unix seconds here; the columns stay as they are.
use super::observation::{VISIBLE_RUN_FROM, VISIBLE_RUN_WHERE};
use super::root_reports::original_run_sql;
use kanto_contracts::{
    configuration::StoredAgent,
    runs::{
        history::{RunKind, RunListRequest, RunOrigin, RunRecord},
        RunLifecycleState,
    },
};

use crate::storage::db::Database;

// Use the accepted source for both history and live retry visibility, including descendants.
const SOURCE: &str = "coalesce((select b.source_run_id from run_original_authority_bindings b where b.run_id=r.id),coalesce(r.root_run_id,r.id))";
const CONNECTION: &str = "(select i.connection_id from connector_work_admissions a join connector_inbound i on i.id=a.event_id where a.run_id=j.source)";

pub(crate) async fn user_started(database: &Database, run_id: &str) -> anyhow::Result<bool> {
    let original = original_run_sql("j.source");
    let mut query = sqlx::QueryBuilder::new(format!(
        "select not exists(select 1 from schedule_effect_authority_captures s where s.run_id=({original})) and {CONNECTION} is null \
         from (select {SOURCE} as source from agent_runs r where r.id=$1) j"
    ));
    Ok(query
        .build_query_scalar()
        .bind(run_id)
        .fetch_one(database.pool())
        .await?)
}

/// Current chats with any visible active run; the extra row lets the reader detect overflow.
pub(crate) async fn active_chats(
    database: &Database,
    principal: &str,
    limit: i64,
) -> anyhow::Result<Vec<i64>> {
    let mut sql = sqlx::QueryBuilder::new(format!(
        "select distinct r.chat_id from {VISIBLE_RUN_FROM} where {VISIBLE_RUN_WHERE} \
         and r.lifecycle_status in ('queued','running','cancelling') limit $2"
    ));
    Ok(sql
        .build_query_scalar()
        .bind(principal)
        .bind(limit)
        .fetch_all(database.pool())
        .await?)
}

/// Unix seconds from a timestamp column that holds either spelling.
fn seconds(column: &str) -> String {
    format!(
        "case when {column} glob '*[^0-9]*' then cast(strftime('%s',{column}) as integer) else cast({column} as integer) end"
    )
}

/// Runs the principal may see that overlap `[$2, $3)` and began before `$4` (when set).
/// Binds: `$1` principal, `$2` from, `$3` to, `$4` before. Every piece is a constant.
fn windowed(active_only: bool, active_roots: bool) -> String {
    let active = if active_roots {
        " and r.parent_run_id is null and r.lifecycle_status in ('queued','running','cancelling')"
    } else if active_only {
        " and r.lifecycle_status in ('queued','running','cancelling')"
    } else {
        ""
    };
    let created = seconds("r.created_at");
    let updated = seconds("r.updated_at");
    // Wall time can move backwards between creation and settlement.
    format!(
        "visible as (select r.id as run_id,{created} as created_at,case when r.lifecycle_status in ('completed','failed','cancelled','interrupted') then max({created},{updated}) end as settled_at from {VISIBLE_RUN_FROM} where ({VISIBLE_RUN_WHERE}){active}),\
         windowed as (select * from visible where created_at<$3 and (settled_at is null or settled_at>=$2) and ($4 is null or created_at<$4))"
    )
}

/// Seconds that start the page: the `$5`th newest run's, so runs created in the
/// same second never split across two pages.
const EDGE: &str =
    "(select created_at from windowed order by created_at desc,run_id desc limit 1 offset $5-1)";

#[derive(sqlx::FromRow)]
struct Row {
    run_id: String,
    chat_id: i64,
    parent_run_id: Option<String>,
    depth: i64,
    status: String,
    created_at: i64,
    settled_at: Option<i64>,
    title: String,
    project_id: Option<String>,
    agent_id: Option<String>,
    profiles: Option<String>,
    memory_worker: bool,
    assignment: Option<String>,
    model: Option<String>,
    workflow: bool,
    bot_id: Option<String>,
    occurrence_id: Option<String>,
    connection_id: Option<String>,
    worker_count: i64,
    step: Option<String>,
    report: Option<String>,
}

// Older runs have no exact message link. Only replay the deltas belonging to
// their last durably completed answer segment, not partial output or chat history.
const COMPLETED_ANSWER: &str = "(with boundaries as (
    select sequence from agent_run_events
    where run_id=j.run_id and json_extract(event_json,'$.type')='assistant_message_completed'
    order by sequence desc limit 2
)
select group_concat(text,'') from (
    select json_extract(e.event_json,'$.text') as text from agent_run_events e
    where e.run_id=j.run_id and json_extract(e.event_json,'$.type')='assistant_delta'
      and e.sequence<(select max(sequence) from boundaries)
      and e.sequence>coalesce((select sequence from boundaries order by sequence desc limit 1 offset 1),0)
    order by e.sequence
))";

/// One page, newest first, and whether older runs remain in the window. A page holds
/// at least `limit` runs when that many exist, plus any made in the same second as its
/// last one.
pub(crate) async fn page(
    database: &Database,
    principal: &str,
    request: &RunListRequest,
    active_roots: bool,
) -> anyhow::Result<(Vec<RunRecord>, bool)> {
    let windowed = windowed(request.active_only, active_roots);
    let limit = i64::from(request.limit);
    let original = original_run_sql("j.source");
    let mut sql = sqlx::QueryBuilder::new(format!(
        "with {windowed},\
         page as (select * from windowed where {EDGE} is null or created_at>={EDGE}),\
         joined as (select p.run_id,p.created_at,p.settled_at,r.chat_id,r.parent_run_id,r.depth,r.lifecycle_status,r.answer_message_id,case when json_valid(r.request_json) then r.request_json end as request_json,r.error,c.title,c.project_id,{SOURCE} as source from page p join agent_runs r on r.id=p.run_id join chats c on c.id=r.chat_id) \
         select j.run_id,chat_id,parent_run_id,depth,lifecycle_status as status,created_at,settled_at,title,cast(project_id as text) as project_id,\
         json_extract(request_json,'$.agent_id') as agent_id,\
         json_extract(request_json,'$.configuration.agents') as profiles,\
         coalesce(json_extract(request_json,'$.memory_worker'),0) as memory_worker,\
         case when depth>0 then substr(json_extract(request_json,'$.prompt'),1,1024) end as assignment,\
         coalesce((select json_extract(e.event_json,'$.model_id') from agent_run_events e where e.run_id=j.run_id and json_extract(e.event_json,'$.type')='runtime_selected' order by e.sequence desc limit 1),json_extract(request_json,'$.preferred_model_id')) as model,\
         json_extract(request_json,'$.workflow') is not null as workflow,\
         coalesce(json_extract(request_json,'$.bot_id'),case when depth=0 then coalesce((select t.bot_id from task_executions t where t.run_id=j.source),s.bot_id) end) as bot_id,\
         s.occurrence_id,\
         {CONNECTION} as connection_id,\
         (select count(*) from agent_runs w where w.parent_run_id=j.run_id) as worker_count,\
         case when lifecycle_status in ('queued','running','cancelling') then (select coalesce(json_extract(e.event_json,'$.target'),json_extract(e.event_json,'$.name')) from agent_run_events e where e.run_id=j.run_id and {open_tool} order by e.sequence desc limit 1) end as step,\
         case when lifecycle_status='failed' then substr(ltrim(error,' '||char(9)||char(10)||char(13)),1,{read}) \
              when lifecycle_status='completed' then substr(ltrim(coalesce((select w.content from worker_results w where w.run_id=j.run_id),(select m.content from messages m where m.id=j.answer_message_id and m.chat_id=j.chat_id and m.role='assistant'),(select m.content from messages m where m.chat_id=j.chat_id and m.run_id=j.run_id and m.role='assistant' and ltrim(m.content,' '||char(9)||char(10)||char(13))<>'' order by m.id desc limit 1),{COMPLETED_ANSWER}),' '||char(9)||char(10)||char(13)),1,600) end as report \
         from joined j left join (select run_id,bot_id,occurrence_id from schedule_effect_authority_captures) s on s.run_id=({original}) order by created_at desc,j.run_id desc",
        open_tool = super::events::OPEN_TOOL,
        read = crate::runs::failure::READ_CHARS
    ));
    let rows: Vec<Row> = sql
        .build_query_as()
        .bind(principal)
        .bind(request.from)
        .bind(request.to)
        .bind(request.before)
        .bind(limit)
        .fetch_all(database.pool())
        .await?;
    let more = match rows.last() {
        Some(last) if rows.len() as i64 >= limit => {
            // Here `$5` is the page's last created time, not the limit.
            sqlx::QueryBuilder::new(format!(
                "with {windowed} select exists(select 1 from windowed where created_at<$5)"
            ))
            .build_query_scalar()
            .bind(principal)
            .bind(request.from)
            .bind(request.to)
            .bind(request.before)
            .bind(last.created_at)
            .fetch_one(database.pool())
            .await?
        }
        _ => false,
    };
    let scrubber = if rows.iter().any(|row| row.status == "failed") {
        crate::runs::failure::scrubber(database).await
    } else {
        None
    };
    Ok((
        rows.into_iter()
            .map(|row| record(row, scrubber.as_ref()))
            .collect::<anyhow::Result<_>>()?,
        more,
    ))
}

/// A line of at most this many characters.
const LINE: usize = 240;

fn first_line(text: Option<String>) -> Option<String> {
    let text = text?;
    let line = text.lines().map(str::trim).find(|line| !line.is_empty())?;
    Some(line.chars().take(LINE).collect())
}

fn record(
    row: Row,
    scrubber: Option<&crate::credentials::scrub::Scrubber>,
) -> anyhow::Result<RunRecord> {
    let status: RunLifecycleState = row
        .status
        .parse()
        .map_err(|_| anyhow::anyhow!("A stored run has an unknown lifecycle state."))?;
    let kind = if row.workflow {
        RunKind::Workflow
    } else if row.depth > 0 {
        RunKind::Subagent
    } else if row.bot_id.is_some() {
        RunKind::Bot
    } else {
        RunKind::Chat
    };
    let origin = match (row.occurrence_id, row.connection_id) {
        (Some(occurrence_id), _) => RunOrigin::Schedule { occurrence_id },
        (None, Some(connection_id)) => RunOrigin::Connector { connection_id },
        (None, None) => RunOrigin::Session,
    };
    let agent_name = if row.memory_worker {
        Some("Memory agent".to_owned())
    } else {
        row.profiles
            .as_deref()
            .and_then(|profiles| serde_json::from_str::<Vec<StoredAgent>>(profiles).ok())
            .and_then(|profiles| {
                crate::runs::workers::profile_name(&profiles, row.agent_id.as_deref())
                    .map(str::to_owned)
            })
    };
    Ok(RunRecord {
        run_id: row.run_id,
        chat_id: row.chat_id,
        parent_run_id: row.parent_run_id,
        kind,
        title: row.title,
        agent_id: row.agent_id,
        agent_name,
        assignment: first_line(row.assignment),
        model: row.model,
        project_id: row.project_id,
        bot_id: row.bot_id,
        origin,
        created_at: row.created_at,
        settled_at: row.settled_at,
        status,
        worker_count: u32::try_from(row.worker_count).unwrap_or(u32::MAX),
        step: row
            .step
            .map(|step| step.chars().take(LINE).collect::<String>()),
        report: if status == RunLifecycleState::Failed {
            Some(crate::runs::failure::reason(
                scrubber,
                row.report.as_deref(),
            ))
        } else {
            first_line(row.report)
        },
    })
}

#[cfg(test)]
mod tests;
