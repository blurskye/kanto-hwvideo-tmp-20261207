//! Read-side row decoding for run inspection and active-run discovery.
use crate::storage::db::{Database, Transaction};

pub(crate) async fn latest_active_run_in(
    tx: &mut Transaction<'_>,
    chat_id: i64,
) -> anyhow::Result<Option<(String, String)>> {
    let q = concat!(
        "select r.id,r.lifecycle_status from agent_runs r where ",
        super::chat_admission::active_root_in_chat!(),
        " order by r.created_at desc limit 1"
    );
    Ok({
        sqlx::query_as(q)
            .bind(chat_id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?
    })
}

#[derive(sqlx::FromRow)]
pub struct RunInspectionRow {
    pub run_id: String,
    pub chat_id: i64,
    pub status: String,
    pub phase: String,
    pub parent_run_id: Option<String>,
    pub root_run_id: String,
    pub depth: i64,
    pub attempt: i64,
    pub last_sequence: i64,
    pub settled_through: Option<i64>,
    pub latest_continuation_run_id: Option<String>,
    pub bot_id: Option<String>,
    pub stop: Option<String>,
    pub can_resume: bool,
    pub resume_at_reset: bool,
    pub resumed_at: Option<i64>,
    pub resumed_account_label: Option<String>,
    pub resumed_trigger: Option<String>,
    pub elapsed_seconds: Option<i64>,
}

pub async fn inspect_agent_run(
    database: &Database,
    run_id: &str,
) -> anyhow::Result<Option<RunInspectionRow>> {
    let mut query = sqlx::QueryBuilder::new(format!(
        "with recursive successors(id,chat_id,principal) as (
            select id,chat_id,json_extract(request_json,'$.execution_principal')
            from agent_runs where id=$1
            union
            select s.id,s.chat_id,json_extract(s.request_json,'$.execution_principal')
            from agent_runs s join successors p on s.previous_run_id=p.id
            where s.parent_run_id is null and s.chat_id=p.chat_id
            and json_extract(s.request_json,'$.execution_principal') is p.principal
        )
        select
            r.id as run_id,
            r.chat_id as chat_id,
            r.lifecycle_status as status,
            r.phase as phase,
            r.parent_run_id as parent_run_id,
            r.root_run_id as root_run_id,
            r.depth as depth,
            r.attempt as attempt,
            coalesce((select max(e.sequence) from agent_run_events e where e.run_id=r.id),0) as last_sequence,
            r.settled_through as settled_through,
            (select s.id from agent_runs s join successors c on c.id=s.id where s.id<>r.id order by s.rowid desc limit 1) as latest_continuation_run_id,
            json_extract(r.request_json,'$.bot_id') as bot_id,
            {stop} as stop,
            ({eligible}) as can_resume,
            (r.resume_at_reset and r.cancel_requested_at is null) as resume_at_reset,
            r.resumed_at as resumed_at,
            r.resumed_account_label as resumed_account_label,
            r.resumed_trigger as resumed_trigger,
            unixepoch() - case when r.created_at glob '*[^0-9]*' then unixepoch(r.created_at) else cast(r.created_at as integer) end as elapsed_seconds
        from agent_runs r where r.id=$1",
        stop = super::resume::STOP,
        eligible = super::resume::ELIGIBLE,
    ));
    Ok(query
        .build_query_as()
        .bind(run_id)
        .fetch_optional(database.pool())
        .await?)
}
