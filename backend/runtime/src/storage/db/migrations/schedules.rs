//! Current schedules schema and upgrades for existing databases.
use crate::storage::db::Database;

pub(super) const RETIRED_APPROVAL: i64 = 71020265;
pub(super) const SCHEDULE_POLICIES: i64 = 71129102;
pub(super) const REMOVE_SCHEDULE_EVENTS: i64 = 71148104;

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    sqlx::query("create table if not exists canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)").execute(&mut **tx.transaction_mut()).await?;
    // Retain the existing version records, including partially upgraded databases.
    let versions = [
        (71009703_i64, "schedule_effect_authority_captures_v1"),
        (71019202_i64, "schedule_event_occurrences_v1"),
        (71020001_i64, "schedule_outcomes"),
        (RETIRED_APPROVAL, "schedule_retired_approval"),
    ];
    for (version, expected) in versions {
        let old: Option<String> =
            sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
                .bind(version)
                .fetch_optional(&mut **tx.transaction_mut())
                .await?;
        anyhow::ensure!(
            old.as_deref().is_none_or(|name| name == expected),
            "Migration version belongs to another owner."
        );
    }
    for statement in [
        "create table if not exists prompt_schedules(id text primary key,principal_id text not null references users(id) on delete restrict,revision integer not null check(revision>0),definition_json text not null,paused integer not null check(paused in (0,1)),retired integer not null default 0 check(retired in (0,1)),next_at integer,created_at integer not null,updated_at integer not null)",
        "create table if not exists prompt_schedule_occurrences(sequence integer primary key autoincrement,id text not null unique,schedule_id text not null references prompt_schedules(id) on delete restrict,principal_id text not null references users(id) on delete restrict,schedule_revision integer not null,due_at integer not null,observed_at integer not null,manual integer not null check(manual in (0,1)),omitted integer not null default 0,state text not null check(state in ('pending_confirmation','queued','admitting','checking_admission','submitted','skipped','blocked')),reason text,definition_json text not null,operation_id text not null,intent_hash text not null,manual_key text,confirmed integer not null default 0 check(confirmed in (0,1)),task_id integer,chat_id integer,run_id text,source_run_id text,unique(principal_id,operation_id),unique(principal_id,manual_key))",
        "create table if not exists schedule_effect_authority_captures(occurrence_id text primary key references prompt_schedule_occurrences(id) on delete restrict,run_id text not null unique references agent_runs(id) on delete cascade,principal_id text not null,owner_epoch integer not null,bot_id text,bot_epoch integer)",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    super::bookkeeping::add_column(
        &mut tx,
        "prompt_schedule_occurrences",
        "source_run_id",
        "alter table prompt_schedule_occurrences add column source_run_id text",
    )
    .await?;
    super::bookkeeping::drop_column(
        &mut tx,
        "schedule_effect_authority_captures",
        "destructive",
        "alter table schedule_effect_authority_captures drop column destructive",
    )
    .await?;
    let retired_approval: bool = sqlx::query_scalar(
        "select not exists(select 1 from canonical_schema_migrations where version=$1)",
    )
    .bind(RETIRED_APPROVAL)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if retired_approval {
        // Retained schedules keep their exact access scopes. An old confirmation
        // never starts work: retire the pending occurrence explicitly.
        for statement in [
            "update prompt_schedules set definition_json=json_remove(definition_json,'$.approval') where case when json_valid(definition_json) then json_type(definition_json,'$.approval') is not null else false end",
            "update prompt_schedule_occurrences set definition_json=json_remove(definition_json,'$.approval') where case when json_valid(definition_json) then json_type(definition_json,'$.approval') is not null else false end",
            "update prompt_schedule_occurrences set state='skipped' where state='pending_confirmation'",
        ] {
            sqlx::query(statement)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }
    let name = "schedule_policies_without_windows";
    if !super::bookkeeping::applied_in(&mut tx, SCHEDULE_POLICIES, name).await? {
        for statement in [
            "update prompt_schedules set definition_json=json_set(definition_json,
                '$.missed', json_object('kind', case json_extract(definition_json,'$.missed.kind')
                    when 'latest' then 'catch_up' else 'skip' end),
                '$.approval', case json_extract(definition_json,'$.access_scope')
                    when 'auto_review' then 'run_by_itself' else 'ask_each_time' end)
                where case when json_valid(definition_json) then json_extract(definition_json,'$.missed.kind') in ('skip','latest')
                    and json_type(definition_json,'$.approval') is null else false end",
            "update prompt_schedule_occurrences set definition_json=json_set(definition_json,
                '$.missed', json_object('kind', case json_extract(definition_json,'$.missed.kind')
                    when 'latest' then 'catch_up' else 'skip' end),
                '$.approval', case json_extract(definition_json,'$.access_scope')
                    when 'auto_review' then 'run_by_itself' else 'ask_each_time' end)
                where case when json_valid(definition_json) then json_extract(definition_json,'$.missed.kind') in ('skip','latest')
                    and json_type(definition_json,'$.approval') is null else false end",
        ] {
            sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
        }
        // Past accepted work keeps its exact captured authority. Queued work with
        // stronger or different access does not start unattended after upgrading.
        sqlx::query("update prompt_schedule_occurrences set state='pending_confirmation',confirmed=0,reason=null
            where state='queued' and case when json_valid(definition_json)
                then json_extract(definition_json,'$.approval')='ask_each_time' else false end
            and exists(select 1 from prompt_schedules s where s.id=schedule_id and s.revision=schedule_revision
                and not s.retired and (not s.paused or manual))")
            .execute(&mut **tx.transaction_mut()).await?;
        super::bookkeeping::record_in(&mut tx, SCHEDULE_POLICIES, name).await?;
    }
    let upgrade: bool = sqlx::query_scalar(
        "select not exists(select 1 from canonical_schema_migrations where version=71020001)",
    )
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    super::bookkeeping::add_column(
        &mut tx,
        "prompt_schedule_occurrences",
        "outcome",
        "alter table prompt_schedule_occurrences add column outcome text check(outcome in ('done','nothing_changed','skipped','blocked','failed'))",
    )
    .await?;
    super::bookkeeping::add_column(
        &mut tx,
        "prompt_schedule_occurrences",
        "reported_no_change",
        "alter table prompt_schedule_occurrences add column reported_no_change integer not null default 0 check(reported_no_change in (0,1))",
    )
    .await?;
    if upgrade {
        sqlx::query("update prompt_schedule_occurrences as o set outcome=case r.lifecycle_status when 'completed' then case when exists(select 1 from agent_run_events ev where ev.run_id=r.id and (json_extract(ev.event_json,'$.type') in ('error','retry_scheduled') or (json_extract(ev.event_json,'$.type')='tool_result' and json_extract(ev.event_json,'$.ok')=0))) then 'failed' else 'done' end else 'failed' end from agent_runs r where r.id=coalesce((select t.run_id from task_executions t where t.task_id=o.task_id and t.principal_id=o.principal_id and t.operation_id=o.operation_id and t.intent_hash=o.intent_hash),o.run_id) and o.state='submitted' and r.lifecycle_status in ('completed','failed','cancelled','interrupted')")
            .execute(&mut **tx.transaction_mut()).await?;
    }
    for statement in [
        "create index if not exists prompt_schedules_due on prompt_schedules(paused,retired,next_at,id)",
        "create index if not exists prompt_schedules_owner on prompt_schedules(principal_id,id)",
        "create index if not exists prompt_schedule_occurrences_activity on prompt_schedule_occurrences(schedule_id,sequence desc)",
        "create index if not exists prompt_schedule_occurrences_dispatch on prompt_schedule_occurrences(state,sequence)",
        "create unique index if not exists prompt_schedule_occurrences_event_source on prompt_schedule_occurrences(schedule_id,schedule_revision,source_run_id) where source_run_id is not null",
    ] {
        sqlx::query(statement).execute(&mut **tx.transaction_mut()).await?;
    }
    for (version, name) in versions {
        sqlx::query("insert into canonical_schema_migrations(version,name,applied_at) values($1,$2,$3) on conflict(version) do nothing").bind(version).bind(name).bind(crate::storage::unix_timestamp()? as i64).execute(&mut **tx.transaction_mut()).await?;
    }
    remove_event_timing(&mut tx).await?;
    tx.commit().await
}

async fn remove_event_timing(tx: &mut crate::storage::db::Transaction<'_>) -> anyhow::Result<()> {
    use super::bookkeeping::{applied_in, record_in};

    const NAME: &str = "remove_schedule_events";
    const TIMING: &str = r#"{"kind":"once","at":0,"timezone":"UTC"}"#;
    const REASON: &str = "Turned off because schedules no longer start after an event.";
    if applied_in(tx, REMOVE_SCHEDULE_EVENTS, NAME).await? {
        return Ok(());
    }
    // Preserve the history and reconciliation of admitted work, but don't
    // let unaccepted event occurrences reach admission after the upgrade.
    sqlx::query(
        "update prompt_schedule_occurrences set
            state=case when state in ('queued','pending_confirmation') then 'blocked' else state end,
            reason=case when state in ('queued','pending_confirmation') then ?1 else reason end,
            definition_json=json_set(definition_json,'$.timing',json(?2))
         where case when json_valid(definition_json)
             then json_extract(definition_json,'$.timing.kind')='after_project_work' else false end",
    )
    .bind(REASON)
    .bind(TIMING)
    .execute(&mut **tx.transaction_mut())
    .await?;
    let now = crate::storage::unix_timestamp()? as i64;
    sqlx::query(
        "insert into prompt_schedule_occurrences(
            id,schedule_id,principal_id,schedule_revision,due_at,observed_at,manual,
            state,reason,definition_json,operation_id,intent_hash)
         select 'event-disabled/'||id,id,principal_id,revision+1,?1,?1,0,
            'blocked',?2,json_set(definition_json,'$.timing',json(?3),'$.paused',json('true')),
            'event-disabled/'||id,''
         from prompt_schedules where case when json_valid(definition_json)
             then json_extract(definition_json,'$.timing.kind')='after_project_work' else false end",
    )
    .bind(now)
    .bind(REASON)
    .bind(TIMING)
    .execute(&mut **tx.transaction_mut())
    .await?;
    sqlx::query(
        "update prompt_schedules set paused=1,next_at=null,revision=revision+1,updated_at=?1,
            definition_json=json_set(definition_json,'$.timing',json(?2),'$.paused',json('true'))
         where case when json_valid(definition_json)
             then json_extract(definition_json,'$.timing.kind')='after_project_work' else false end",
    )
    .bind(now)
    .bind(TIMING)
    .execute(&mut **tx.transaction_mut())
    .await?;
    record_in(tx, REMOVE_SCHEDULE_EVENTS, NAME).await
}
