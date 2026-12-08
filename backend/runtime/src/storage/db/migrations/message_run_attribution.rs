//! Restore message ownership only where older run records bound the transcript.
use crate::storage::db::Database;

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    const VERSION: i64 = 71122001;
    if super::bookkeeping::applied(database, VERSION).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;

    // An interrupted run can claim a committed call only in its own turn,
    // and only when the run's events also identify the call.
    sqlx::query(
        "with active as (
            select r.id,r.chat_id,coalesce(
                (select m.id from messages m
                 where m.id=coalesce(r.user_turn_message_id,s.user_message_id)
                   and m.chat_id=r.chat_id and m.role='user'),
                c.after_message_id,
                case when t.task_id is not null and not exists(
                    select 1 from agent_runs other where other.chat_id=r.chat_id and other.id<>r.id
                ) then 0 end
            ) as after_message_id
            from agent_runs r
            left join composer_submission_receipts s on s.run_id=r.id and s.chat_id=r.chat_id
            left join connector_reply_captures c on c.run_id=r.id
            left join task_executions t on t.run_id=r.id
            where r.lifecycle_status in ('running','cancelling')
              and not exists(
                  select 1 from agent_runs other where other.chat_id=r.chat_id and other.id<>r.id
                    and (other.rowid>r.rowid or other.lifecycle_status in ('queued','running','cancelling'))
              )
              and exists(
                  select 1 from agent_run_events e where e.run_id=r.id
                    and json_extract(case when json_valid(e.event_json) then e.event_json end,'$.type')='assistant_message_completed'
              )
        )
        update messages as m set run_id=a.id
        from active a
        where m.chat_id=a.chat_id and m.id>a.after_message_id and m.run_id is null
          and m.role='assistant'
          and exists(
              select 1 from agent_run_events e,
                json_each(case when json_valid(m.provider_payload_json)
                               then m.provider_payload_json end,'$.tool_calls') call
              where e.run_id=a.id
                and case when call.type='object' and json_valid(e.event_json) then
                    json_extract(e.event_json,'$.type')='tool_started'
                    and json_extract(e.event_json,'$.call_id')=json_extract(call.value,'$.id')
                    and json_extract(e.event_json,'$.name')=json_extract(call.value,'$.name')
                else false end
          )",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;

    // Dedicated task chats with one run have a committed upper boundary.
    // Attribute just the last readable answer at that cutoff, not the chat tail.
    sqlx::query(
        "update messages as m set run_id=d.run_id
         from task_results d
         join task_executions t on t.task_id=d.task_id and t.run_id=d.run_id
         join agent_runs r on r.id=d.run_id and r.chat_id=d.chat_id
         where d.status='completed' and r.lifecycle_status='completed'
           and not exists(select 1 from agent_runs other where other.chat_id=d.chat_id and other.id<>d.run_id)
           and m.run_id is null
           and m.id=(
               select answer.id from messages answer
               where answer.chat_id=d.chat_id and answer.id<=d.through_message_id
                 and answer.role='assistant' and ltrim(answer.content,' '||char(9)||char(10)||char(13))<>''
               order by answer.id desc limit 1
           )",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;

    super::bookkeeping::record_in(&mut tx, VERSION, "message_run_attribution").await?;
    tx.commit().await
}
