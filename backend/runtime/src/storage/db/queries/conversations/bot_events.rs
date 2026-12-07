//! A bot's Recent list: its runs starting and ending, the schedules that started
//! them, and the chats it wrote in, newest first. Runs use the same visibility as
//! the run list; chats the same as the sidebar.
use super::sidebar::chat_visible_to;
use crate::storage::db::queries::runs::observation::{VISIBLE_RUN_FROM, VISIBLE_RUN_WHERE};
use crate::storage::db::Database;
use kanto_contracts::bots::{
    BotEvent, BotEventCursor, BotEventKind, BotEvents, BOT_EVENT_PAGE_SIZE,
};

/// Unix seconds from `agent_runs` timestamps, which hold either spelling.
macro_rules! seconds {
    ($column:literal) => {
        concat!(
            "case when ",
            $column,
            " glob '*[^0-9]*' then cast(strftime('%s',",
            $column,
            ") as integer) else cast(",
            $column,
            " as integer) end"
        )
    };
}

const CREATED: &str = seconds!("r.created_at");
const UPDATED: &str = seconds!("r.updated_at");
const WROTE_VISIBLE: &str = chat_visible_to!("m.chat_id", "c.project_id", "$1");

#[derive(sqlx::FromRow)]
struct Row {
    id: String,
    kind: String,
    at: i64,
    chat_id: i64,
    title: String,
    project_id: Option<i64>,
    run_id: Option<String>,
    schedule: Option<String>,
    error: Option<String>,
}

/// One page for a bot the caller has already checked is the principal's.
pub(crate) async fn page(
    database: &Database,
    principal: &str,
    bot: &str,
    before: Option<&BotEventCursor>,
) -> anyhow::Result<BotEvents> {
    let read = crate::runs::failure::READ_CHARS;
    let mut sql = sqlx::QueryBuilder::new(format!(
        "with runs as (\
           select r.id,r.chat_id,c.title,c.project_id,r.lifecycle_status as status,r.error,\
             {CREATED} as created,\
             case when r.lifecycle_status in ('completed','failed') then max({CREATED},{UPDATED}) end as settled,\
             (select json_extract(s.definition_json,'$.name') from schedule_effect_authority_captures x \
                join prompt_schedule_occurrences o on o.id=x.occurrence_id \
                join prompt_schedules s on s.id=o.schedule_id where x.run_id=r.id) as schedule \
           from {VISIBLE_RUN_FROM} where ({VISIBLE_RUN_WHERE}) and r.parent_run_id is null \
             and coalesce(json_extract(case when json_valid(r.request_json) then r.request_json end,'$.bot_id'),\
               (select t.bot_id from task_executions t where t.run_id=r.id),\
               (select x.bot_id from schedule_effect_authority_captures x where x.run_id=r.id))=$2),\
         events as (\
           select 'run:'||id||':start' as id,case when schedule is null then 'run_started' else 'schedule_fired' end as kind,\
             created as at,chat_id,title,project_id,id as run_id,schedule,null as error from runs \
           union all \
           select 'run:'||id||':end',case when status='failed' then 'run_failed' else 'run_finished' end,\
             settled,chat_id,title,project_id,id,null,case when status='failed' then substr(error,1,{read}) end \
             from runs where settled is not null \
           union all \
           select 'chat:'||m.chat_id,'wrote',cast(strftime('%s',max(m.created_at)) as integer),m.chat_id,c.title,c.project_id,null,null,null \
             from messages m join chats c on c.id=m.chat_id \
             where m.bot_id=$2 and m.role='assistant' and {WROTE_VISIBLE} group by m.chat_id) \
         select id,kind,at,chat_id,substr(title,1,256) as title,project_id,run_id,schedule,error from events \
         where at is not null and ($3 is null or at<$3 or (at=$3 and id<$4)) \
         order by at desc,id desc limit $5"
    ));
    let mut rows: Vec<Row> = sql
        .build_query_as()
        .bind(principal)
        .bind(bot)
        .bind(before.map(|cursor| cursor.at))
        .bind(before.map(|cursor| cursor.id.as_str()))
        .bind(BOT_EVENT_PAGE_SIZE as i64 + 1)
        .fetch_all(database.pool())
        .await?;
    let more = rows.len() > BOT_EVENT_PAGE_SIZE;
    rows.truncate(BOT_EVENT_PAGE_SIZE);
    let scrubber = if rows.iter().any(|row| row.kind == "run_failed") {
        crate::runs::failure::scrubber(database).await
    } else {
        None
    };
    let events = rows
        .into_iter()
        .map(|row| {
            let kind = match row.kind.as_str() {
                "run_started" => BotEventKind::RunStarted,
                "schedule_fired" => BotEventKind::ScheduleFired,
                "run_finished" => BotEventKind::RunFinished,
                "run_failed" => BotEventKind::RunFailed,
                _ => BotEventKind::Wrote,
            };
            BotEvent {
                reason: (kind == BotEventKind::RunFailed)
                    .then(|| crate::runs::failure::reason(scrubber.as_ref(), row.error.as_deref())),
                id: row.id,
                kind,
                at: row.at,
                chat_id: row.chat_id,
                chat_title: row.title,
                project_id: row.project_id,
                run_id: row.run_id,
                schedule: row.schedule,
            }
        })
        .collect::<Vec<_>>();
    let next = more.then(|| {
        let last = events.last().expect("nonempty page");
        BotEventCursor {
            at: last.at,
            id: last.id.clone(),
        }
    });
    Ok(BotEvents { events, next })
}
