//! Scoped schedule CAS and stable occurrence acceptance. SQLx stays in this owner.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::events::{AppEvent, ChangeDomain};
use kanto_contracts::schedules::*;
use kanto_contracts::tasks::TaskHandle;
use sqlx::{sqlite::SqliteRow, FromRow as _, Row};

pub(crate) mod authority;

#[derive(Clone)]
pub(crate) struct Record {
    pub id: String,
    pub principal: String,
    pub revision: i64,
    pub definition: ScheduleDefinition,
    pub retired: bool,
    pub next_at: Option<i64>,
}
fn record(row: &SqliteRow) -> anyhow::Result<Record> {
    Ok(Record {
        id: row.try_get("id")?,
        principal: row.try_get("principal_id")?,
        revision: row.try_get("revision")?,
        definition: definition_column(row)?,
        retired: row.try_get("retired")?,
        next_at: row.try_get("next_at")?,
    })
}
#[derive(Debug)]
pub(crate) struct InvalidDefinition;

impl std::fmt::Display for InvalidDefinition {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Schedule definition is unreadable or exceeds storage bounds.")
    }
}

impl std::error::Error for InvalidDefinition {}

fn definition_column(row: &SqliteRow) -> anyhow::Result<ScheduleDefinition> {
    let json = row
        .try_get::<&str, _>("definition_json")
        .map_err(|_| InvalidDefinition)?;
    stored_definition(json)
}

// Preserve explicit approval for current snapshots. Older definitions omit it
// and deserialize conservatively as Ask each time.
fn stored_definition(json: &str) -> anyhow::Result<ScheduleDefinition> {
    anyhow::ensure!(
        json.len() <= crate::schedules::MAX_SNAPSHOT_BYTES,
        InvalidDefinition
    );
    serde_json::from_str(json).map_err(|_| InvalidDefinition.into())
}
pub(crate) async fn enabled(tx: &mut Transaction<'_>, principal: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar(
        "select exists(select 1 from users where id=$1 and enabled=true and role='admin')",
    )
    .bind(principal)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}
pub(crate) async fn load(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<Record>> {
    let row = sqlx::query("select s.id,s.principal_id,s.revision,s.definition_json,s.retired,s.next_at from prompt_schedules s join users u on u.id=s.principal_id where s.principal_id=$1 and s.id=$2 and u.enabled=true and u.role='admin'")
        .bind(principal).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.as_ref().map(record).transpose()
}
pub(crate) enum ListedSchedule {
    Ready(Record),
    Unreadable {
        id: String,
        revision: i64,
        retired: bool,
    },
}

impl ListedSchedule {
    pub(crate) fn id(&self) -> &str {
        match self {
            Self::Ready(row) => &row.id,
            Self::Unreadable { id, .. } => id,
        }
    }
}

pub(crate) async fn list(
    database: &Database,
    principal: &str,
    after: Option<&str>,
    removed_prompts_only: bool,
) -> anyhow::Result<Vec<ListedSchedule>> {
    let rows = sqlx::query(
        "select s.id,s.principal_id,s.revision,s.definition_json,s.retired,s.next_at
         from prompt_schedules s join users u on u.id=s.principal_id
         where s.principal_id=$1 and s.id>$2 and u.enabled=true and u.role='admin'
           and (not $3 or (s.retired=true and case when json_valid(s.definition_json) then json_extract(s.definition_json,'$.workflow') is null else true end))
         order by s.id limit 33",
    )
    .bind(principal)
    .bind(after.unwrap_or(""))
    .bind(removed_prompts_only)
    .fetch_all(database.pool())
    .await?;
    rows.iter().map(listed_schedule).collect()
}

fn listed_schedule(row: &SqliteRow) -> anyhow::Result<ListedSchedule> {
    match record(row) {
        Ok(record) => Ok(ListedSchedule::Ready(record)),
        Err(error) if error.is::<InvalidDefinition>() => Ok(ListedSchedule::Unreadable {
            id: row.try_get("id")?,
            revision: row.try_get("revision")?,
            retired: row.try_get("retired")?,
        }),
        Err(error) => Err(error),
    }
}

pub(crate) async fn list_active_prompts(
    database: &Database,
    principal: &str,
    after: Option<(bool, i64, String)>,
) -> anyhow::Result<Vec<ListedSchedule>> {
    let (paused, next_at, id) = match after {
        Some((paused, next_at, id)) => (Some(paused), next_at, id),
        None => (None, 0, String::new()),
    };
    let rows = sqlx::query(
        "with active as (
            select s.*, case when s.paused then 9223372036854775807
                         else coalesce(s.next_at,9223372036854775807) end as sort_at
            from prompt_schedules s join users u on u.id=s.principal_id
            where s.principal_id=$1 and u.enabled=true and u.role='admin'
              and s.retired=false and case when json_valid(s.definition_json) then json_extract(s.definition_json,'$.workflow') is null else false end
         )
         select id,principal_id,revision,definition_json,retired,next_at from active
         where $2 is null or (paused,sort_at,id)>($2,$3,$4)
         order by paused,sort_at,id limit 33",
    )
    .bind(principal)
    .bind(paused)
    .bind(next_at)
    .bind(id)
    .fetch_all(database.pool())
    .await?;
    Ok(rows
        .iter()
        .filter_map(|row| match record(row) {
            Ok(record) => Some(Ok(ListedSchedule::Ready(record))),
            Err(error) if error.is::<InvalidDefinition>() => None,
            Err(error) => Some(Err(error)),
        })
        .collect::<anyhow::Result<Vec<_>>>()?)
}
/// Unpaused schedules can have live support problems.
pub(crate) async fn attention_candidates(
    database: &Database,
    principal: &str,
    after: Option<&str>,
) -> anyhow::Result<(Vec<Record>, Option<String>)> {
    let mut rows = sqlx::query(
        "select s.id,s.principal_id,s.revision,s.definition_json,s.retired,s.next_at
        from prompt_schedules s join users u on u.id=s.principal_id
        where s.principal_id=$1 and s.id>$2 and u.enabled=true and u.role='admin' and not s.retired
        and not s.paused
        order by s.id limit 33",
    )
    .bind(principal)
    .bind(after.unwrap_or(""))
    .fetch_all(database.pool())
    .await?;
    let next_after = if rows.len() > PAGE_SIZE {
        rows.truncate(PAGE_SIZE);
        Some(rows[PAGE_SIZE - 1].try_get::<String, _>("id")?)
    } else {
        None
    };
    let records = rows
        .into_iter()
        .filter_map(|row| match record(&row) {
            Ok(record) => Some(record),
            Err(error) => {
                tracing::warn!(%error, "An unreadable schedule was left out of attention");
                None
            }
        })
        .collect();
    Ok((records, next_after))
}

pub(crate) async fn upcoming(
    database: &Database,
    principal: &str,
    from: i64,
    to: i64,
) -> anyhow::Result<Vec<UpcomingSchedule>> {
    let rows: Vec<(String, String, Option<String>, i64)> = sqlx::query_as(
        "select s.id,json_extract(s.definition_json,'$.name'),json_extract(s.definition_json,'$.bot_id'),s.next_at
         from prompt_schedules s join users u on u.id=s.principal_id
         where s.principal_id=$1 and u.enabled=true and u.role='admin'
         and s.retired=false and json_valid(s.definition_json) and s.paused=false and s.next_at>$2 and s.next_at<$3
         order by s.next_at,s.id limit $4",
    )
    .bind(principal)
    .bind(from)
    .bind(to)
    .bind(PAGE_SIZE as i64)
    .fetch_all(database.pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, name, bot_id, next_at)| UpcomingSchedule {
            id,
            name,
            bot_id,
            next_at,
        })
        .collect())
}

fn schedule_changed(tx: &mut Transaction<'_>, principal: &str) {
    tx.touch(principal);
    tx.publish(
        principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::Sidebar,
        },
    );
    tx.publish(
        principal,
        AppEvent::DataChanged {
            domain: ChangeDomain::Notifications,
        },
    );
}

pub(crate) async fn save(
    tx: &mut Transaction<'_>,
    principal: &str,
    input: &SaveSchedule,
    next: Option<i64>,
    now: i64,
) -> anyhow::Result<bool> {
    if !enabled(tx, principal).await? {
        return Ok(false);
    }
    if let Some(bot) = &input.definition.bot_id {
        let owned: bool =
            sqlx::query_scalar("select exists(select 1 from bots where id=$1 and principal_id=$2)")
                .bind(bot)
                .bind(principal)
                .fetch_one(&mut **tx.transaction_mut())
                .await?;
        if !owned {
            return Ok(false);
        }
    }
    let json = serde_json::to_string(&input.definition)?;
    let changed = if input.expected_revision == 0 {
        sqlx::query("insert into prompt_schedules(id,principal_id,revision,definition_json,paused,next_at,created_at,updated_at) values($1,$2,1,$3,$4,$5,$6,$6) on conflict(id) do nothing")
            .bind(&input.id).bind(principal).bind(&json).bind(input.definition.paused).bind(next).bind(now)
            .execute(&mut **tx.transaction_mut()).await?.rows_affected()
    } else {
        sqlx::query("update prompt_schedules set revision=revision+1,definition_json=$1,paused=$2,next_at=$3,updated_at=$4 where id=$5 and principal_id=$6 and revision=$7 and retired=false")
            .bind(&json).bind(input.definition.paused).bind(next).bind(now).bind(&input.id).bind(principal).bind(input.expected_revision)
            .execute(&mut **tx.transaction_mut()).await?.rows_affected()
    };
    if changed == 1 {
        let reason = if input.definition.paused {
            "Schedule paused before the run could start."
        } else {
            "Schedule changed before the run could start."
        };
        suppress_pending(tx, &input.id, reason).await?;
        schedule_changed(tx, principal);
    }
    Ok(changed == 1)
}
pub(crate) async fn timing_consumed(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    timing: &ScheduleTiming,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from prompt_schedule_occurrences where principal_id=$1 and schedule_id=$2 and manual=false and json_extract(definition_json,'$.timing')=json($3))")
        .bind(principal).bind(id).bind(serde_json::to_string(timing)?)
        .fetch_one(&mut **tx.transaction_mut()).await?)
}

pub(crate) async fn retire(
    tx: &mut Transaction<'_>,
    principal: &str,
    input: &ScheduleMutation,
    now: i64,
) -> anyhow::Result<bool> {
    if !enabled(tx, principal).await? {
        return Ok(false);
    }
    let changed = sqlx::query("update prompt_schedules set revision=revision+1,retired=true,next_at=null,updated_at=$1 where id=$2 and principal_id=$3 and revision=$4 and retired=false")
        .bind(now).bind(&input.id).bind(principal).bind(input.expected_revision).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        suppress_pending(tx, &input.id, "Schedule removed before work admission.").await?;
        schedule_changed(tx, principal);
    }
    Ok(changed == 1)
}
pub(crate) async fn for_bot_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    bot: &str,
) -> anyhow::Result<Vec<ScheduleMutation>> {
    let rows: Vec<(String, i64)> = sqlx::query_as(
        "select id,revision from prompt_schedules
         where principal_id=$1 and retired=false and json_valid(definition_json)
               and json_extract(definition_json,'$.bot_id')=$2 order by id",
    )
    .bind(principal)
    .bind(bot)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(id, expected_revision)| ScheduleMutation {
            id,
            expected_revision,
        })
        .collect())
}
async fn suppress_pending(tx: &mut Transaction<'_>, id: &str, reason: &str) -> anyhow::Result<()> {
    sqlx::query("update prompt_schedule_occurrences set state='skipped',reason=$1 where schedule_id=$2 and state in ('queued','pending_confirmation')")
        .bind(reason).bind(id).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
/// Fair bounded scan by stable schedule ID; no one overdue schedule starves others.
pub(crate) async fn due_page(
    database: &Database,
    now: i64,
    after: &str,
) -> anyhow::Result<Vec<(String, anyhow::Result<Record>)>> {
    let rows = sqlx::query("select s.id,s.principal_id,s.revision,s.definition_json,s.retired,s.next_at from prompt_schedules s join users u on u.id=s.principal_id where s.paused=false and s.retired=false and s.next_at<=$1 and s.id>$2 and u.enabled=true and u.role='admin' order by s.id limit 32")
        .bind(now).bind(after).fetch_all(database.pool()).await?;
    rows.iter()
        .map(|row| Ok((row.try_get("id")?, record(row))))
        .collect()
}
pub(crate) struct NewOccurrence<'a> {
    pub id: &'a str,
    pub operation: &'a str,
    pub intent_hash: &'a str,
    pub due: i64,
    pub now: i64,
    pub omitted: u32,
    pub state: OccurrenceState,
    pub reason: Option<&'a str>,
    pub manual_key: Option<&'a str>,
}
fn state_name(state: OccurrenceState) -> &'static str {
    match state {
        OccurrenceState::PendingConfirmation => "pending_confirmation",
        OccurrenceState::Queued => "queued",
        OccurrenceState::Admitting => "admitting",
        OccurrenceState::CheckingAdmission => "checking_admission",
        OccurrenceState::Submitted => "submitted",
        OccurrenceState::Skipped => "skipped",
        OccurrenceState::Blocked => "blocked",
    }
}
fn state_value(state: &str) -> anyhow::Result<OccurrenceState> {
    Ok(match state {
        "pending_confirmation" => OccurrenceState::PendingConfirmation,
        "queued" => OccurrenceState::Queued,
        "admitting" => OccurrenceState::Admitting,
        "checking_admission" => OccurrenceState::CheckingAdmission,
        "submitted" => OccurrenceState::Submitted,
        "skipped" => OccurrenceState::Skipped,
        "blocked" => OccurrenceState::Blocked,
        _ => anyhow::bail!("Unknown schedule occurrence state."),
    })
}
pub(crate) async fn active(tx: &mut Transaction<'_>, schedule: &str) -> anyhow::Result<bool> {
    // Missing linkage is uncertainty, not a free slot. Commands may outlive
    // the completed root or worker that started them. Keep the selected
    // attempts on the outer side of each indexed lookup.
    Ok(sqlx::query_scalar(
        "with recursive occurrences as (
            select o.state,o.run_id,coalesce(c.run_id,o.run_id) as first_run
            from prompt_schedule_occurrences o
            left join schedule_effect_authority_captures c on c.occurrence_id=o.id and c.principal_id=o.principal_id
            where o.schedule_id=$1 and o.state in ('admitting','checking_admission','submitted')
        ), attempts(id) as (
            select first_run from occurrences where state='submitted' and first_run is not null
            union
            select r.id from attempts a cross join agent_runs r on r.previous_run_id=a.id
            where r.previous_run_id is not null
        )
        select exists(
            select 1 from occurrences o left join agent_runs r on r.id=o.run_id
            where o.state in ('admitting','checking_admission') or r.id is null
        ) or exists(
            select 1 from attempts a cross join agent_runs r on r.id=a.id
            where r.lifecycle_status not in ('completed','failed','cancelled','interrupted')
            union all
            select 1 from attempts a cross join agent_runs r on r.root_run_id=a.id
            where r.lifecycle_status not in ('completed','failed','cancelled','interrupted')
            union all
            select 1 from attempts a cross join background_jobs j on j.started_by_run_id=a.id
            where j.status='running'
            union all
            select 1 from attempts a cross join agent_runs r on r.root_run_id=a.id
            cross join background_jobs j on j.started_by_run_id=r.id where j.status='running'
        )",
    )
    .bind(schedule)
    .fetch_one(&mut **tx.transaction_mut())
    .await?)
}
pub(crate) async fn unresolved_admission(
    tx: &mut Transaction<'_>,
    schedule: &str,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from prompt_schedule_occurrences where schedule_id=$1 and state in ('admitting','checking_admission'))")
        .bind(schedule).fetch_one(&mut **tx.transaction_mut()).await?)
}
pub(crate) async fn waiting(tx: &mut Transaction<'_>, schedule: &str) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from prompt_schedule_occurrences where schedule_id=$1 and state in ('queued','pending_confirmation'))")
        .bind(schedule).fetch_one(&mut **tx.transaction_mut()).await?)
}
pub(crate) async fn insert_occurrence(
    tx: &mut Transaction<'_>,
    schedule: &Record,
    input: &NewOccurrence<'_>,
) -> anyhow::Result<bool> {
    let changed = sqlx::query("insert into prompt_schedule_occurrences(id,schedule_id,principal_id,schedule_revision,due_at,observed_at,manual,omitted,state,reason,definition_json,operation_id,manual_key,intent_hash) values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14) on conflict(id) do nothing")
        .bind(input.id).bind(&schedule.id).bind(&schedule.principal).bind(schedule.revision).bind(input.due).bind(input.now)
        .bind(input.manual_key.is_some()).bind(i64::from(input.omitted)).bind(state_name(input.state)).bind(input.reason)
        .bind(serde_json::to_string(&schedule.definition)?).bind(input.operation).bind(input.manual_key).bind(input.intent_hash)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        tx.touch(&schedule.principal);
    }
    Ok(changed == 1)
}
pub(crate) const DEFINITION_UNAVAILABLE: &str = "The saved schedule definition is unavailable.";

/// Cursor advancement and occurrence insertion share the same writer transaction.
pub(crate) async fn advance(
    tx: &mut Transaction<'_>,
    original: &Record,
    next: Option<i64>,
) -> anyhow::Result<bool> {
    let changed = sqlx::query("update prompt_schedules set next_at=$1 where id=$2 and principal_id=$3 and revision=$4 and next_at=$5 and paused=false and retired=false and exists(select 1 from users where id=$3 and enabled=true and role='admin')")
        .bind(next).bind(&original.id).bind(&original.principal).bind(original.revision).bind(original.next_at)
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed == 1 {
        schedule_changed(tx, &original.principal);
    }
    Ok(changed == 1)
}
#[derive(Clone)]
pub(crate) struct Occurrence {
    pub sequence: i64,
    pub principal: String,
    pub definition: ScheduleDefinition,
    pub operation: String,
    pub view: OccurrenceView,
}
fn occurrence(row: &SqliteRow) -> anyhow::Result<Occurrence> {
    let state = state_value(row.try_get("state")?)?;
    let omitted: i64 = row.try_get("omitted")?;
    Ok(Occurrence {
        sequence: row.try_get("sequence")?,
        principal: row.try_get("principal_id")?,
        definition: definition_column(row)?,
        operation: row.try_get("operation_id")?,
        view: OccurrenceView {
            id: row.try_get("id")?,
            schedule_id: row.try_get("schedule_id")?,
            schedule_revision: row.try_get("schedule_revision")?,
            due_at: row.try_get("due_at")?,
            observed_at: row.try_get("observed_at")?,
            manual: row.try_get("manual")?,
            omitted: omitted.try_into()?,
            state,
            reason: row.try_get("reason")?,
            work: None,
            execution_status: None,
            started_at: None,
            finished_at: None,
            outcome: state_outcome(state),
            delivery: if matches!(
                state,
                OccurrenceState::Admitting | OccurrenceState::CheckingAdmission
            ) {
                ResultDelivery::Unknown
            } else {
                ResultDelivery::NotSent
            },
            result_through_message_id: None,
            summary: None,
            report: None,
            source_run_id: row.try_get("source_run_id")?,
        },
    })
}
pub(crate) async fn find_occurrence(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<Occurrence>> {
    let row = sqlx::query("select sequence,id,schedule_id,principal_id,schedule_revision,due_at,observed_at,manual,omitted,state,reason,definition_json,operation_id,source_run_id from prompt_schedule_occurrences where principal_id=$1 and id=$2")
        .bind(principal).bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.as_ref().map(occurrence).transpose()
}
pub(crate) async fn manual_existing(
    tx: &mut Transaction<'_>,
    principal: &str,
    key: &str,
) -> anyhow::Result<Option<Occurrence>> {
    let row = sqlx::query("select sequence,id,schedule_id,principal_id,schedule_revision,due_at,observed_at,manual,omitted,state,reason,definition_json,operation_id,source_run_id from prompt_schedule_occurrences where principal_id=$1 and manual_key=$2")
        .bind(principal).bind(key).fetch_optional(&mut **tx.transaction_mut()).await?;
    row.as_ref().map(occurrence).transpose()
}
const OWNER_SKIPPED: &str = "Skipped by you.";

pub(crate) async fn has_decision(
    tx: &mut Transaction<'_>,
    occurrence: &Occurrence,
    decision: ScheduleDecision,
) -> anyhow::Result<bool> {
    Ok(match decision {
        ScheduleDecision::Confirm => {
            sqlx::query_scalar("select confirmed from prompt_schedule_occurrences where id=$1")
                .bind(&occurrence.view.id)
                .fetch_one(&mut **tx.transaction_mut())
                .await?
        }
        ScheduleDecision::Skip => {
            occurrence.view.state == OccurrenceState::Skipped
                && occurrence.view.reason.as_deref() == Some(OWNER_SKIPPED)
        }
    })
}

pub(crate) async fn decide(
    tx: &mut Transaction<'_>,
    occurrence: &Occurrence,
    decision: ScheduleDecision,
) -> anyhow::Result<()> {
    let (state, reason) = match decision {
        ScheduleDecision::Confirm => (OccurrenceState::Queued, None),
        ScheduleDecision::Skip => (OccurrenceState::Skipped, Some(OWNER_SKIPPED)),
    };
    let changed = sqlx::query("update prompt_schedule_occurrences set state=$1,reason=$2,confirmed=$3 where id=$4 and state='pending_confirmation'")
        .bind(state_name(state)).bind(reason).bind(decision == ScheduleDecision::Confirm)
        .bind(&occurrence.view.id).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        changed == 1,
        "Pending occurrence changed during its decision."
    );
    tx.touch(&occurrence.principal);
    Ok(())
}

pub(crate) async fn target_available(
    tx: &mut Transaction<'_>,
    principal: &str,
    chat: i64,
    directory: Option<&str>,
    bot: Option<&str>,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from chats c where c.id=$2
        and not exists(select 1 from connector_conversations k where k.chat_id=c.id)
        and not exists(select 1 from task_executions t where t.chat_id=c.id)
        and not exists(select 1 from agent_runs r where r.chat_id=c.id and r.depth>0)
        and not exists(select 1 from project_owners p where p.project_id=c.project_id and p.principal_id<>$1)
        and (($3 is null and c.project_id is null) or exists(
            select 1 from project_directories d join workspaces w on w.id=d.directory_id
            where d.project_id=c.project_id and d.directory_id=$3 and d.principal_id=$1 and w.principal_id=$1
        ))
        and not exists(select 1 from chat_bots cb where cb.chat_id=c.id and ($4 is null or cb.bot_id<>$4))
        and ($4 is null or exists(select 1 from chat_bots cb join bots b on b.id=cb.bot_id
            where cb.chat_id=c.id and cb.bot_id=$4 and b.principal_id=$1)))")
        .bind(principal).bind(chat).bind(directory).bind(bot)
        .fetch_one(&mut **tx.transaction_mut()).await?)
}

/// Read waiting occurrences independently of the latest history row: a newer
/// overlap skip must not hide an outstanding decision.
pub(crate) async fn pending_attention(
    database: &Database,
    principal: &str,
) -> anyhow::Result<
    Vec<(
        String,
        i64,
        String,
        i64,
        String,
        Option<String>,
        Option<String>,
        Option<i64>,
    )>,
> {
    Ok(sqlx::query_as("select s.id,s.revision,o.id,o.observed_at,json_extract(s.definition_json,'$.name'),
        json_extract(s.definition_json,'$.bot_id'),json_extract(s.definition_json,'$.project_directory_id'),
        json_extract(s.definition_json,'$.target_chat_id')
        from prompt_schedule_occurrences o join prompt_schedules s
            on s.id=o.schedule_id and s.revision=o.schedule_revision and s.principal_id=o.principal_id
        join users u on u.id=s.principal_id and u.enabled=true and u.role='admin'
        where o.principal_id=$1 and o.state='pending_confirmation' and not s.retired
            and (not s.paused or o.manual) and json_valid(s.definition_json)
        order by o.sequence")
        .bind(principal).fetch_all(database.pool()).await?)
}

pub(crate) async fn ready_page(
    database: &Database,
    after: i64,
) -> anyhow::Result<Vec<(i64, String, anyhow::Result<Occurrence>)>> {
    let rows = sqlx::query("select sequence,id,schedule_id,principal_id,schedule_revision,due_at,observed_at,manual,omitted,state,reason,definition_json,operation_id,source_run_id from prompt_schedule_occurrences where state='queued' and sequence>$1 order by sequence limit 32")
        .bind(after).fetch_all(database.pool()).await?;
    rows.iter()
        .map(|row| {
            Ok((
                row.try_get("sequence")?,
                row.try_get("id")?,
                occurrence(row),
            ))
        })
        .collect()
}
/// Only this winner may enter normal task admission. Admitting is durable intent,
/// so later schedule edits apply to future work, not this accepted snapshot.
pub(crate) async fn begin_admission(
    tx: &mut Transaction<'_>,
    occurrence: &Occurrence,
) -> anyhow::Result<bool> {
    // Queued occurrences still have their exact submitted definition. Refresh
    // their hash before dispatch, but never rewrite a key with a committed task.
    let hash = crate::schedules::request_hash(&occurrence.definition)?;
    let changed = sqlx::query(
        "update prompt_schedule_occurrences as o
         set state='admitting', reason=null, intent_hash=case when exists(
             select 1 from task_executions t
             where t.principal_id=o.principal_id and t.operation_id=o.operation_id
         ) then o.intent_hash else $2 end
         where o.id=$1 and o.state='queued' and exists(
             select 1 from prompt_schedules s join users u on u.id=s.principal_id
             where s.id=o.schedule_id and s.revision=o.schedule_revision
               and s.retired=false and u.enabled=true and u.role='admin'
               and (s.paused=false or o.manual=true)
         )",
    )
    .bind(&occurrence.view.id)
    .bind(hash)
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected();
    Ok(changed == 1)
}
pub(crate) async fn mark(
    tx: &mut Transaction<'_>,
    id: &str,
    from: OccurrenceState,
    to: OccurrenceState,
    reason: Option<&str>,
) -> anyhow::Result<bool> {
    let changed = sqlx::query(
        "update prompt_schedule_occurrences set state=$1,reason=$2 where id=$3 and state=$4",
    )
    .bind(state_name(to))
    .bind(reason)
    .bind(id)
    .bind(state_name(from))
    .execute(&mut **tx.transaction_mut())
    .await?
    .rows_affected()
        == 1;
    if changed {
        touch_occurrence(tx, id).await?;
    }
    Ok(changed)
}
/// A changed occurrence may add or clear its owner's schedule rows.
pub(super) async fn touch_occurrence(tx: &mut Transaction<'_>, id: &str) -> anyhow::Result<()> {
    let owner: Option<String> =
        sqlx::query_scalar("select principal_id from prompt_schedule_occurrences where id=$1")
            .bind(id)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    if let Some(owner) = owner {
        tx.touch(&owner);
    }
    Ok(())
}
pub(crate) async fn bind_work(
    database: &Database,
    id: &str,
    handle: &TaskHandle,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let changed=sqlx::query("update prompt_schedule_occurrences set state='submitted',reason=null,task_id=$1,chat_id=$2,run_id=$3 where id=$4 and state in ('admitting','checking_admission','submitted') and exists(select 1 from task_executions t where t.task_id=$1 and exists(select 1 from agent_runs bound where bound.id=$3 and bound.chat_id=$2) and exists(with recursive attempts(id,previous_run_id) as (select id,previous_run_id from agent_runs where id=t.run_id union select r.id,r.previous_run_id from agent_runs r join attempts a on r.id=a.previous_run_id) select 1 from attempts where id=$3) and t.principal_id=prompt_schedule_occurrences.principal_id and t.operation_id=prompt_schedule_occurrences.operation_id and t.intent_hash=prompt_schedule_occurrences.intent_hash and exists(select 1 from schedule_effect_authority_captures c where c.occurrence_id=prompt_schedule_occurrences.id and c.run_id in (with recursive attempts(id,previous_run_id) as (select id,previous_run_id from agent_runs where id=t.run_id union select r.id,r.previous_run_id from agent_runs r join attempts a on r.id=a.previous_run_id) select id from attempts) and c.principal_id=prompt_schedule_occurrences.principal_id))")
        .bind(handle.task_id).bind(handle.chat_id).bind(&handle.run_id).bind(id).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    if changed != 1 {
        // A receipt for an ordinary task, even with the same operation and
        // intent, is not scheduled acceptance. Preserve real submitted rows.
        sqlx::query("update prompt_schedule_occurrences set state='blocked',reason='The committed task receipt does not prove this scheduled acceptance; no work was replayed.' where id=$1 and state in ('admitting','checking_admission') and exists(select 1 from task_executions t where t.principal_id=prompt_schedule_occurrences.principal_id and t.operation_id=prompt_schedule_occurrences.operation_id and (t.intent_hash<>prompt_schedule_occurrences.intent_hash or not exists(select 1 from schedule_effect_authority_captures c where c.occurrence_id=prompt_schedule_occurrences.id and c.run_id in (with recursive attempts(id,previous_run_id) as (select id,previous_run_id from agent_runs where id=t.run_id union select r.id,r.previous_run_id from agent_runs r join attempts a on r.id=a.previous_run_id) select id from attempts) and c.principal_id=prompt_schedule_occurrences.principal_id)))")
            .bind(id).execute(&mut **tx.transaction_mut()).await?;
        touch_occurrence(&mut tx, id).await?;
        tx.commit().await?;
        anyhow::bail!("Schedule task lineage could not be confirmed.");
    }
    touch_occurrence(&mut tx, id).await?;
    crate::storage::db::queries::device_notifications::publish_schedule_result_in(&mut tx, id)
        .await?;
    tx.commit().await?;
    Ok(())
}
/// Reconcile committed receipts without replaying admission. A failed binding
/// leaves that occurrence unresolved, but the page still advances past it.
/// A zero cursor restarts the scan so unresolved rows can be retried.
pub(crate) async fn recover(database: &Database, after: i64) -> anyhow::Result<i64> {
    let rows = sqlx::query(
        "select o.sequence,o.id,t.task_id,r.chat_id,c.run_id
         from prompt_schedule_occurrences o
         join task_executions t on t.principal_id=o.principal_id and t.operation_id=o.operation_id and t.intent_hash=o.intent_hash
         join schedule_effect_authority_captures c on c.occurrence_id=o.id and c.principal_id=o.principal_id
         join agent_runs r on r.id=c.run_id
         where o.state in ('admitting','checking_admission') and o.sequence>$1
         and c.run_id in (
             with recursive attempts(id,previous_run_id) as (
                 select id,previous_run_id from agent_runs where id=t.run_id
                 union select r.id,r.previous_run_id from agent_runs r join attempts a on r.id=a.previous_run_id
             ) select id from attempts
         ) order by o.sequence limit 32",
    )
    .bind(after)
    .fetch_all(database.pool())
    .await?;
    let mut next = 0;
    for row in &rows {
        next = row.try_get::<i64, _>("sequence")?;
        let result = async {
            let id: &str = row.try_get("id")?;
            let handle = TaskHandle {
                task_id: row.try_get("task_id")?,
                chat_id: row.try_get("chat_id")?,
                run_id: row.try_get("run_id")?,
            };
            bind_work(database, id, &handle).await
        }
        .await;
        if let Err(error) = result {
            tracing::warn!(sequence=next, %error, "Schedule receipt could not be reconciled");
        }
    }

    let mut tx = database.write_transaction().await?;
    sqlx::query("update prompt_schedule_occurrences set state='blocked',reason='Stable operation identity has a different intent or lacks this exact scheduled acceptance; no work was replayed.' where id in (select o.id from prompt_schedule_occurrences o join task_executions t on t.principal_id=o.principal_id and t.operation_id=o.operation_id where o.state in ('admitting','checking_admission') and (t.intent_hash<>o.intent_hash or not exists(select 1 from schedule_effect_authority_captures c where c.occurrence_id=o.id and c.run_id in (with recursive attempts(id,previous_run_id) as (select id,previous_run_id from agent_runs where id=t.run_id union select r.id,r.previous_run_id from agent_runs r join attempts a on r.id=a.previous_run_id) select id from attempts) and c.principal_id=o.principal_id)) order by o.sequence limit 32)")
        .execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("update prompt_schedule_occurrences set state='checking_admission',reason='Admission outcome is not confirmed; no work was replayed.' where id in (select id from prompt_schedule_occurrences where state='admitting' order by sequence limit 32)")
        .execute(&mut **tx.transaction_mut()).await?;
    tx.commit().await?;
    Ok(if rows.len() == 32 { next } else { 0 })
}
/// Called by the sole dispatcher at startup or between completed admission
/// attempts, never concurrently with admission. Settle confirmed absence without
/// replaying work; bounded batches let the timer yield while recovering.
pub(crate) async fn resolve_absent_after_restart(database: &Database) -> anyhow::Result<u64> {
    let mut tx = database.write_transaction().await?;
    let changed=sqlx::query("update prompt_schedule_occurrences set state='blocked',reason='No task was accepted for this occurrence. This occurrence was not replayed.' where id in (select o.id from prompt_schedule_occurrences o where o.state in ('admitting','checking_admission') and not exists(select 1 from task_executions t where t.principal_id=o.principal_id and t.operation_id=o.operation_id) order by o.sequence limit 32)")
        .execute(&mut **tx.transaction_mut()).await?.rows_affected();
    tx.commit().await?;
    Ok(changed)
}
#[derive(sqlx::FromRow)]
struct ActivityRow {
    sequence: i64,
    id: String,
    schedule: String,
    revision: i64,
    due: i64,
    now: i64,
    manual: bool,
    omitted: i64,
    state: String,
    reason: Option<String>,
    task: Option<i64>,
    chat: Option<i64>,
    run: Option<String>,
    status: Option<String>,
    started_at: Option<i64>,
    finished_at: Option<i64>,
    result: Option<i64>,
    report: Option<String>,
    source: Option<String>,
    outcome: Option<String>,
    waiting: bool,
    seen: bool,
}

fn state_outcome(state: OccurrenceState) -> Option<ScheduleOutcome> {
    match state {
        OccurrenceState::Skipped => Some(ScheduleOutcome::Skipped),
        OccurrenceState::Blocked => Some(ScheduleOutcome::Blocked),
        _ => None,
    }
}
fn outcome_value(value: &str) -> anyhow::Result<ScheduleOutcome> {
    Ok(match value {
        "done" => ScheduleOutcome::Done,
        "nothing_changed" => ScheduleOutcome::NothingChanged,
        "skipped" => ScheduleOutcome::Skipped,
        "blocked" => ScheduleOutcome::Blocked,
        "failed" => ScheduleOutcome::Failed,
        _ => anyhow::bail!("Unknown schedule outcome."),
    })
}
fn outcome_name(outcome: ScheduleOutcome) -> &'static str {
    match outcome {
        ScheduleOutcome::Done => "done",
        ScheduleOutcome::NothingChanged => "nothing_changed",
        ScheduleOutcome::Skipped => "skipped",
        ScheduleOutcome::Blocked => "blocked",
        ScheduleOutcome::Failed => "failed",
    }
}
fn activity(row: ActivityRow) -> anyhow::Result<(i64, OccurrenceView)> {
    let ActivityRow {
        sequence,
        id,
        schedule,
        revision,
        due,
        now,
        manual,
        omitted,
        state,
        reason,
        task,
        chat,
        run,
        status,
        started_at,
        finished_at,
        result,
        report,
        source,
        outcome,
        waiting,
        seen,
    } = row;
    let state = state_value(&state)?;
    let outcome = outcome
        .as_deref()
        .map(outcome_value)
        .transpose()?
        .or_else(|| state_outcome(state))
        .or_else(|| waiting.then_some(ScheduleOutcome::Blocked));
    let work = match (task, chat, run) {
        (Some(task_id), Some(chat_id), Some(run_id)) => Some(TaskHandle {
            task_id,
            chat_id,
            run_id,
        }),
        (None, None, None) => None,
        _ => anyhow::bail!("Incomplete occurrence lineage."),
    };
    let status = status
        .map(|s| super::tasks::views::status_value(&s))
        .transpose()?;
    let report = report.filter(|text| !text.trim().is_empty());
    let summary = report.as_deref().and_then(|text| {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| line.chars().take(160).collect())
    });
    Ok((
        sequence,
        OccurrenceView {
            id,
            schedule_id: schedule,
            schedule_revision: revision,
            due_at: due,
            observed_at: now,
            manual,
            omitted: omitted.try_into()?,
            state,
            reason,
            delivery: if outcome.is_some_and(ScheduleOutcome::is_quiet)
                || (work.is_none()
                    && !matches!(
                        state,
                        OccurrenceState::Admitting
                            | OccurrenceState::CheckingAdmission
                            | OccurrenceState::Submitted
                    )) {
                ResultDelivery::NotSent
            } else if seen {
                ResultDelivery::Sent
            } else {
                ResultDelivery::Unknown
            },
            outcome,
            work,
            execution_status: status,
            started_at,
            finished_at,
            result_through_message_id: result,
            summary,
            report,
            source_run_id: source,
        },
    ))
}
#[derive(sqlx::FromRow)]
pub(crate) struct SettlementFacts {
    pub id: String,
    pub reported_no_change: bool,
    pub error: bool,
}

pub(crate) async fn settlement_facts_in(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<Option<SettlementFacts>> {
    // A fast run may settle before the dispatcher binds the receipt.
    Ok(sqlx::query_as("select o.id,o.reported_no_change,exists(
        select 1 from agent_run_events ev join agent_runs r on r.id=ev.run_id
        where (r.id=c.run_id or r.root_run_id=c.run_id) and
        (json_extract(ev.event_json,'$.type') in ('error','retry_scheduled','run_failed')
         or (json_extract(ev.event_json,'$.type')='tool_result' and json_extract(ev.event_json,'$.ok')=0))
      ) as error from schedule_effect_authority_captures c
      join prompt_schedule_occurrences o on o.id=c.occurrence_id and o.principal_id=c.principal_id
      where c.run_id=$1").bind(run).fetch_optional(&mut **tx.transaction_mut()).await?)
}

pub(crate) async fn outcome_for_run_in(
    tx: &mut Transaction<'_>,
    run: &str,
) -> anyhow::Result<Option<ScheduleOutcome>> {
    let outcome: Option<String> = sqlx::query_scalar("select o.outcome
        from schedule_effect_authority_captures c join prompt_schedule_occurrences o on o.id=c.occurrence_id
        where c.run_id=$1")
        .bind(run).fetch_optional(&mut **tx.transaction_mut()).await?.flatten();
    outcome.as_deref().map(outcome_value).transpose()
}

pub(crate) async fn save_outcome_in(
    tx: &mut Transaction<'_>,
    id: &str,
    outcome: ScheduleOutcome,
) -> anyhow::Result<()> {
    sqlx::query(
        "update prompt_schedule_occurrences set outcome=$1 where id=$2 and outcome is null",
    )
    .bind(outcome_name(outcome))
    .bind(id)
    .execute(&mut **tx.transaction_mut())
    .await?;
    if outcome == ScheduleOutcome::NothingChanged {
        let result: Option<(String,i64,i64)> = sqlx::query_as("select o.principal_id,t.chat_id,t.through_message_id
            from prompt_schedule_occurrences o join schedule_effect_authority_captures c on c.occurrence_id=o.id
            join task_results t on t.run_id=c.run_id where o.id=$1 and t.through_message_id>0")
            .bind(id).fetch_optional(&mut **tx.transaction_mut()).await?;
        if let Some((principal, chat, through)) = result {
            super::conversations::chats::mark_seen_in(tx, &principal, chat, through).await?;
        }
    }
    touch_occurrence(tx, id).await
}

pub(crate) async fn report_no_change(database: &Database, run: &str) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    if authority::current_in(&mut tx, run).await? != Some(true) {
        tx.rollback().await?;
        return Ok(false);
    }
    let changed = sqlx::query("update prompt_schedule_occurrences set reported_no_change=1 where outcome is null
        and id=(select occurrence_id from schedule_effect_authority_captures c
                join agent_runs r on r.id=c.run_id where c.run_id=$1 and r.lifecycle_status='running')")
        .bind(run).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    tx.commit().await?;
    Ok(changed == 1)
}

// Timing comes from the same attempt as the run handle, never from the schedule's
// due time, admission, or later writes to the run row.
macro_rules! activity_sql {
    ($tail:literal) => {
        concat!("select o.sequence,o.id,o.schedule_id as schedule,o.schedule_revision as revision,
        o.due_at as due,o.observed_at as now,o.manual,o.omitted,o.state,o.reason,
        o.task_id as task,o.chat_id as chat,coalesce(e.run_id,o.run_id) as run,
        r.lifecycle_status as status,t.through_message_id as result,o.source_run_id as source,
        (select unixepoch(ev.created_at) from agent_run_events ev where ev.run_id=r.id
            and case when json_valid(ev.event_json) then json_extract(ev.event_json,'$.type') end='run_started'
            order by ev.sequence limit 1) as started_at,
        case when r.lifecycle_status in ('completed','failed','cancelled','interrupted') then
            (select unixepoch(ev.created_at) from agent_run_events ev where ev.run_id=r.id
                and case when json_valid(ev.event_json) then json_extract(ev.event_json,'$.type') end=('run_'||r.lifecycle_status)
                order by ev.sequence desc limit 1)
        end as finished_at,
        o.outcome,
        case when t.chat_id=o.chat_id then coalesce(
            substr(answer.content,1,4096),
            (select substr(m.content,1,4096) from messages m
               where m.chat_id=o.chat_id and m.run_id=r.id and m.role='assistant'
                 and m.id<=t.through_message_id
                 and ltrim(m.content,' '||char(9)||char(10)||char(13))<>''
               order by m.id desc limit 1)
        ) end as report,
        (exists(select 1 from pending_questions p where p.run_id=r.id and p.status='pending')
         or exists(select 1 from bot_asks b join agent_runs worker on worker.id=b.run_id
                   where (worker.id=r.id or worker.root_run_id=r.id) and b.answered_at is null)) as waiting,
        exists(select 1 from chat_seen s join messages m
                 on m.id=coalesce(r.terminal_message_id,t.through_message_id) and m.chat_id=o.chat_id
               where t.task_id is not null and s.owner_id=o.principal_id and s.chat_id=o.chat_id
                 and m.role in ('assistant','error') and s.seen_through>=m.id) as seen
     from prompt_schedule_occurrences o join users u on u.id=o.principal_id
     left join task_executions e on e.task_id=o.task_id and e.principal_id=o.principal_id
         and e.operation_id=o.operation_id and e.intent_hash=o.intent_hash
     left join agent_runs r on r.id=coalesce(e.run_id,o.run_id)
     left join task_results t on t.task_id=o.task_id and t.run_id=r.id
     left join messages answer on answer.id=coalesce(r.terminal_message_id,r.answer_message_id)
         and answer.chat_id=o.chat_id and answer.id<=t.through_message_id
         and answer.role in ('assistant','error')
         and ltrim(answer.content,' '||char(9)||char(10)||char(13))<>''", $tail)
    };
}

pub(crate) async fn last_for_schedules(
    database: &Database,
    principal: &str,
    ids: &[String],
    skip_unreadable: bool,
) -> anyhow::Result<std::collections::BTreeMap<String, OccurrenceView>> {
    let mut result = std::collections::BTreeMap::new();
    if ids.is_empty() {
        return Ok(result);
    }
    anyhow::ensure!(
        ids.len() <= PAGE_SIZE,
        "Schedule page exceeds storage bounds."
    );
    let mut query = sqlx::QueryBuilder::new(activity_sql!(""));
    query.push(" where u.enabled=true and u.role='admin' and o.principal_id=");
    query.push_bind(principal).push(" and o.schedule_id in (");
    let mut list = query.separated(",");
    for id in ids {
        list.push_bind(id);
    }
    list.push_unseparated(")");
    query.push(" and o.sequence=(select max(previous.sequence) from prompt_schedule_occurrences previous where previous.schedule_id=o.schedule_id)");
    let rows = query.build().fetch_all(database.pool()).await?;
    for row in rows {
        match ActivityRow::from_row(&row)
            .map_err(anyhow::Error::from)
            .and_then(activity)
        {
            Ok((_, view)) => {
                result.insert(view.schedule_id.clone(), view);
            }
            Err(error) if skip_unreadable => {
                tracing::warn!(%error, "An unreadable schedule occurrence was left out of attention");
            }
            Err(error) => return Err(error),
        }
    }
    Ok(result)
}
pub(crate) async fn activity_page(
    database: &Database,
    principal: &str,
    schedule: &str,
    before: Option<i64>,
) -> anyhow::Result<Vec<(i64, OccurrenceView)>> {
    let rows: Vec<ActivityRow> = sqlx::query_as(activity_sql!(" where o.principal_id=$1 and o.schedule_id=$2 and o.sequence<$3 and u.enabled=true and u.role='admin' order by o.sequence desc limit 33"))
        .bind(principal).bind(schedule).bind(before.unwrap_or(i64::MAX)).fetch_all(database.pool()).await?;
    rows.into_iter().map(activity).collect()
}

/// One bounded metadata projection for the schedule list, not per-row reads.
/// References are (schedule ID, pool ID, alias ID, exact revision), never labels.
pub(crate) async fn current_pool_references(
    database: &Database,
    principal: &str,
    references: &[(String, String, String, i64)],
) -> anyhow::Result<std::collections::BTreeSet<String>> {
    pool_references(database.pool(), principal, references).await
}

pub(crate) async fn current_pool_reference_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: (String, String, String, i64),
) -> anyhow::Result<bool> {
    let current = pool_references(&mut **tx.transaction_mut(), principal, &[reference]).await?;
    Ok(!current.is_empty())
}

async fn pool_references<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    principal: &str,
    references: &[(String, String, String, i64)],
) -> anyhow::Result<std::collections::BTreeSet<String>> {
    anyhow::ensure!(
        references.len() <= PAGE_SIZE,
        "Schedule pool projection exceeds its page bound."
    );
    if references.is_empty() {
        return Ok(Default::default());
    }
    let rows: Vec<String> = sqlx::query_scalar("select json_extract(r.value,'$[0]') from json_each($2) r join provider_pools p on p.id=json_extract(r.value,'$[1]') and p.principal_id=$1 and p.revision=json_extract(r.value,'$[3]') and p.retired=0 and json_extract(p.payload,'$.paused')=0 where exists(select 1 from json_each(p.payload,'$.aliases') a where json_extract(a.value,'$.id')=json_extract(r.value,'$[2]')) and exists(select 1 from users where id=$1 and enabled=1 and role='admin')")
        .bind(principal).bind(serde_json::to_string(references)?).fetch_all(executor).await?;
    Ok(rows.into_iter().collect())
}
#[cfg(test)]
pub(crate) mod tests;

pub(crate) async fn move_agent_schedules_in(
    tx: &mut Transaction<'_>,
    removed: &str,
    successor: Option<&str>,
) -> anyhow::Result<()> {
    if successor.is_none() {
        let exists: bool = sqlx::query_scalar("select exists(select 1 from prompt_schedules where not retired and json_valid(definition_json) and json_extract(definition_json,'$.agent_id')=$1)")
            .bind(removed).fetch_one(&mut **tx.transaction_mut()).await?;
        anyhow::ensure!(
            !exists,
            crate::configuration::service::Failure::NoAgentSuccessor
        );
        return Ok(());
    }
    let changed: Vec<(String, String)> = sqlx::query_as(
        "update prompt_schedules set definition_json=json_set(definition_json,'$.agent_id',$2),
             revision=revision+1 where not retired and json_valid(definition_json)
             and json_extract(definition_json,'$.agent_id')=$1 returning id,principal_id",
    )
    .bind(removed)
    .bind(successor)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    for (id, principal) in changed {
        suppress_pending(
            tx,
            &id,
            "The schedule's agent changed before work admission.",
        )
        .await?;
        schedule_changed(tx, &principal);
    }
    Ok(())
}
