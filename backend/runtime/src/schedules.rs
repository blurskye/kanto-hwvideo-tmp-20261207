//! Owns saved timed prompts, timezone handling and records of each scheduled occurrence.
//! `save`, `list`, `pause` and `run_now` manage schedules, while
//! `dispatch::Dispatcher::start` checks for due work.
//! It does not run a separate agent loop; scheduled prompts enter the normal
//! `tasks` and `runs` execution path.
pub mod admission;
pub mod calendar;
pub mod dispatch;
#[cfg(test)]
mod tests;

use crate::storage::db::queries::schedules as q;
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    storage::{
        db::{Database, Transaction},
        unix_timestamp,
    },
};
use anyhow::ensure;
#[cfg(test)]
use calendar::FixedCalendar;
use calendar::{iana::IanaCalendar, Calendar};
use kanto_contracts::{
    runs::{AgentChatIntent, AgentRunMode},
    schedules::*,
    tasks::SubmitTask,
};

pub const POOL_UNAVAILABLE: &str = "The schedule's pool isn't available.";
pub const IANA_UNAVAILABLE: &str =
    "Unknown timezone. Use a name like Europe/London, UTC or UTC±HH:MM.";
const BOT_UNAVAILABLE: &str = "The schedule's bot isn't available to you.";
const DIRECT_UNAVAILABLE: &str = "The schedule's model or account isn't available.";

/// Bound on saved definitions and the occurrence snapshots copied from them.
pub(crate) const MAX_SNAPSHOT_BYTES: usize = 64 * 1024;
#[derive(Debug)]
pub enum Failure {
    Conflict,
    Unavailable,
    Invalid(&'static str),
    Unsupported(&'static str),
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Conflict => "The schedule changed. Your edits were kept; compare before saving.",
            Self::Unavailable => "You can't use this schedule.",
            Self::Invalid(message) | Self::Unsupported(message) => message,
        })
    }
}
impl std::error::Error for Failure {}

pub fn support() -> ScheduleSupport {
    ScheduleSupport {
        timezones: vec![
            "UTC".into(),
            "UTC±HH:MM (fixed offset)".into(),
            "America/New_York".into(),
            "Europe/London".into(),
            "Asia/Tokyo".into(),
            "Australia/Lord_Howe".into(),
            "Pacific/Apia".into(),
        ],
        iana_reason: None,
        pool_reason: None,
    }
}
pub fn support_reason(
    calendar: &dyn Calendar,
    definition: &ScheduleDefinition,
) -> Option<&'static str> {
    let timezone = match &definition.timing {
        ScheduleTiming::Daily { timezone, .. }
        | ScheduleTiming::Weekly { timezone, .. }
        | ScheduleTiming::Once { timezone, .. } => timezone,
    };
    if !calendar.supports(timezone) {
        return Some(IANA_UNAVAILABLE);
    }
    None
}
async fn current_bot_reason(
    database: &Database,
    principal: &Principal,
    definition: &ScheduleDefinition,
) -> anyhow::Result<Option<&'static str>> {
    if let Some(id) = &definition.bot_id {
        if crate::bots::by_id(database, principal, id).await?.is_none() {
            return Ok(Some(BOT_UNAVAILABLE));
        }
    }
    Ok(None)
}
pub async fn load_support(
    database: &Database,
    principal: &Principal,
) -> anyhow::Result<ScheduleSupport> {
    authority(database, principal).await?;
    Ok(support())
}
pub async fn resolve_time(
    database: &Database,
    principal: &Principal,
    request: ResolveScheduleTime,
) -> anyhow::Result<ResolvedScheduleTime> {
    authority(database, principal).await?;
    let at = calendar::resolve_time(&IanaCalendar, &request).map_err(|error| {
        if error.downcast_ref::<calendar::iana::CalendarError>()
            == Some(&calendar::iana::CalendarError::UnknownTimezone)
        {
            Failure::Unsupported("Choose a recognized IANA timezone, UTC or UTC±HH:MM.")
        } else {
            Failure::Invalid("Choose a valid local date/time and supported timezone.")
        }
    })?;
    Ok(ResolvedScheduleTime { request, at })
}
pub async fn allocate_id(database: &Database, principal: &Principal) -> anyhow::Result<String> {
    authority(database, principal).await?;
    Ok(uuid::Uuid::new_v4().to_string())
}
pub async fn load(
    database: &Database,
    principal: &Principal,
    id: String,
) -> anyhow::Result<ScheduleView> {
    identifier(&id)?;
    authority(database, principal).await?;
    let mut tx = database.transaction().await?;
    let row = q::load(&mut tx, principal.user_id(), &id)
        .await?
        .ok_or(Failure::Unavailable)?;
    tx.commit().await?;
    projection(database, &IanaCalendar, principal, row).await
}
pub fn validate(definition: &ScheduleDefinition) -> anyhow::Result<()> {
    let invalid = |message| anyhow::Error::new(Failure::Invalid(message));
    anyhow::ensure!(
        serde_json::to_vec(definition)?.len() <= MAX_SNAPSHOT_BYTES,
        Failure::Invalid("Schedule arguments are too large. Leave room for the saved settings.")
    );
    if definition.name.trim().is_empty()
        || definition.name.len() > 256
        || definition.prompt.trim().is_empty()
        || definition.prompt.len() > 8192
    {
        return Err(invalid(
            "Choose a name (1–256 bytes) and prompt (1–8192 bytes).",
        ));
    }
    let valid_ref = |s: &str| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control);
    if [
        &definition.project_directory_id,
        &definition.bot_id,
        &definition.agent_id,
    ]
    .into_iter()
    .flatten()
    .any(|s| !valid_ref(s))
    {
        return Err(invalid("Invalid saved resource reference."));
    }
    match &definition.selection {
        ScheduleSelection::Direct {
            provider_id,
            account_id,
            model_id,
        } if [provider_id, account_id, model_id]
            .iter()
            .all(|s| valid_ref(s)) => {}
        ScheduleSelection::Pool {
            pool_id,
            alias_id,
            revision,
        } if valid_ref(pool_id) && valid_ref(alias_id) && *revision > 0 => {}
        _ => {
            return Err(invalid(
                "Choose an exact model/account or an explicitly saved pool alias.",
            ));
        }
    }
    if definition.target_chat_id.is_some_and(|id| id <= 0)
        || (definition.target_chat_id.is_some() && definition.workflow.is_some())
    {
        return Err(invalid("Choose an existing chat for a prompt schedule."));
    }
    if definition.approval == ScheduleApproval::RunByItself
        && definition.access_scope != kanto_contracts::runs::access::AccessScope::AutoReview
    {
        return Err(invalid("Runs by itself only with Auto-review."));
    }
    match &definition.timing {
        ScheduleTiming::Once { at, timezone }
            if valid_ref(timezone)
                && *at >= 0
                && time::OffsetDateTime::from_unix_timestamp(*at).is_ok() => {}
        ScheduleTiming::Daily {
            timezone,
            hour,
            minute,
            ..
        } if valid_ref(timezone) && *hour < 24 && *minute < 60 => {}
        ScheduleTiming::Weekly {
            timezone,
            hour,
            minute,
            days,
            ..
        } if valid_ref(timezone)
            && *hour < 24
            && *minute < 60
            && !days.is_empty()
            && days.len() <= 7
            && days
                .iter()
                .enumerate()
                .all(|(i, day)| !days[..i].contains(day)) => {}
        _ => return Err(invalid("Choose valid schedule days, time and timezone.")),
    }
    if definition.limits.model_attempts == 0 || definition.limits.elapsed_seconds == 0 {
        return Err(invalid(
            "Choose positive model-attempt and elapsed-time limits explicitly.",
        ));
    }
    Ok(())
}
fn validate_saved_size(definition: &ScheduleDefinition) -> anyhow::Result<()> {
    anyhow::ensure!(
        serde_json::to_vec(definition)?.len() <= MAX_SNAPSHOT_BYTES,
        Failure::Invalid("Schedule arguments are too large. Leave room for the saved settings.")
    );
    Ok(())
}
fn identifier(id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        uuid::Uuid::parse_str(id).is_ok(),
        Failure::Invalid("Schedule IDs must be stable UUIDs.")
    );
    Ok(())
}
fn mutation(target: &ScheduleMutation) -> anyhow::Result<()> {
    identifier(&target.id)?;
    anyhow::ensure!(
        target.expected_revision > 0 && target.expected_revision < i64::MAX,
        Failure::Invalid("Invalid schedule revision.")
    );
    Ok(())
}
fn operation(id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        kanto_contracts::operation_id::valid(id),
        Failure::Invalid("Invalid stable operation identity.")
    );
    Ok(())
}
fn admit_mutation(caller: &AuthenticatedCaller) -> anyhow::Result<crate::resources::Admission> {
    caller
        .owner()
        .try_admit()
        .ok_or_else(|| Failure::Unavailable.into())
}

async fn verify_mutation(
    caller: &AuthenticatedCaller,
    tx: &mut crate::storage::db::Transaction<'_>,
) -> anyhow::Result<()> {
    caller
        .verify_in_transaction(tx)
        .await
        .map_err(|_| Failure::Unavailable.into())
}

async fn authority(database: &Database, principal: &Principal) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    anyhow::ensure!(
        principal.is_admin() && q::enabled(&mut tx, principal.user_id()).await?,
        Failure::Unavailable
    );
    tx.commit().await?;
    Ok(())
}
async fn projection(
    database: &Database,
    calendar: &dyn Calendar,
    principal: &Principal,
    row: q::Record,
) -> anyhow::Result<ScheduleView> {
    let last = q::activity_page(database, &row.principal, &row.id, None)
        .await?
        .into_iter()
        .next()
        .map(|(_, view)| view);
    let bot = current_bot_reason(database, principal, &row.definition).await?;
    let selection = selection_reason(database, principal, &row.definition.selection).await?;
    let mut view = projected(calendar, row, last);
    if view.support_reason.is_none() {
        view.support_reason = selection.or(bot).map(str::to_owned);
    }
    Ok(view)
}
fn projected(
    calendar: &dyn Calendar,
    row: q::Record,
    last: Option<OccurrenceView>,
) -> ScheduleView {
    let support_reason = support_reason(calendar, &row.definition).map(str::to_owned);
    let next_at = if row.retired || row.definition.paused {
        None
    } else {
        row.next_at
    };
    ScheduleView {
        id: row.id,
        revision: row.revision,
        definition: row.definition,
        retired: row.retired,
        next_at,
        last,
        support_reason,
    }
}
/// The next active schedules for the owner, earliest first.
pub async fn upcoming(
    database: &Database,
    principal: &Principal,
) -> anyhow::Result<Vec<UpcomingSchedule>> {
    authority(database, principal).await?;
    let now = unix_timestamp()? as i64;
    q::upcoming(database, principal.user_id(), now, now + 86_400).await
}

pub async fn list(
    database: &Database,
    principal: &Principal,
    after: Option<String>,
    filter: Option<ScheduleListFilter>,
) -> anyhow::Result<SchedulePage> {
    authority(database, principal).await?;
    let active = filter == Some(ScheduleListFilter::ActivePrompts);
    let mut listed = if active {
        let after = if let Some(cursor) = after {
            anyhow::ensure!(
                cursor.len() <= 256,
                Failure::Invalid("Invalid schedule cursor.")
            );
            let key: (bool, i64, String) = serde_json::from_str(&cursor)
                .map_err(|_| Failure::Invalid("Invalid schedule cursor."))?;
            identifier(&key.2)?;
            Some(key)
        } else {
            None
        };
        q::list_active_prompts(database, principal.user_id(), after).await?
    } else {
        if let Some(id) = &after {
            identifier(id)?;
        }
        q::list(
            database,
            principal.user_id(),
            after.as_deref(),
            filter == Some(ScheduleListFilter::RemovedPrompts),
        )
        .await?
    };
    let more = listed.len() > PAGE_SIZE;
    listed.truncate(PAGE_SIZE);
    let next_after = match listed.last().filter(|_| more) {
        Some(q::ListedSchedule::Ready(row)) if active => {
            let next_at = if row.definition.paused {
                i64::MAX
            } else {
                row.next_at.unwrap_or(i64::MAX)
            };
            Some(serde_json::to_string(&(
                row.definition.paused,
                next_at,
                &row.id,
            ))?)
        }
        Some(row) => Some(row.id().to_owned()),
        None => None,
    };
    let mut rows = Vec::new();
    let mut unavailable = Vec::new();
    for entry in listed {
        match entry {
            q::ListedSchedule::Ready(row) => rows.push(row),
            q::ListedSchedule::Unreadable {
                id,
                revision,
                retired,
            } => {
                unavailable.push(kanto_contracts::schedules::UnavailableSchedule {
                    id,
                    revision,
                    retired,
                    reason: q::DEFINITION_UNAVAILABLE.into(),
                    last: None,
                });
            }
        }
    }
    let ids = unavailable
        .iter()
        .map(|row| row.id.clone())
        .collect::<Vec<_>>();
    if !ids.is_empty() {
        let mut last = q::last_for_schedules(database, principal.user_id(), &ids, false).await?;
        for row in &mut unavailable {
            row.last = last.remove(&row.id);
        }
    }
    let schedules = list_views(database, principal, rows).await?;
    Ok(SchedulePage {
        schedules,
        unavailable,
        next_after,
    })
}

pub(crate) async fn attention_candidates(
    database: &Database,
    principal: &Principal,
    after: Option<String>,
) -> anyhow::Result<SchedulePage> {
    let user = principal.user_id();
    let (rows, next_after) = q::attention_candidates(database, user, after.as_deref()).await?;
    let ids = rows.iter().map(|row| row.id.clone()).collect::<Vec<_>>();
    let mut last = q::last_for_schedules(database, user, &ids, true).await?;
    let mut schedules = Vec::new();
    if !rows.is_empty() {
        let mut tx = database.transaction().await?;
        for row in rows {
            let activity = last.remove(&row.id);
            let id = row.id.clone();
            match attention_view(&mut tx, user, row, activity).await {
                Ok(view) => schedules.push(view),
                Err(error) => {
                    tracing::warn!(
                        schedule = %id,
                        %error,
                        "Schedule dependencies could not be read for attention"
                    );
                }
            }
        }
        tx.commit().await?;
    }
    Ok(SchedulePage {
        schedules,
        unavailable: Vec::new(),
        next_after,
    })
}

async fn list_views(
    database: &Database,
    principal: &Principal,
    rows: Vec<q::Record>,
) -> anyhow::Result<Vec<ScheduleView>> {
    let ids = rows.iter().map(|r| r.id.clone()).collect::<Vec<_>>();
    let mut last = q::last_for_schedules(database, principal.user_id(), &ids, false).await?;
    let bots = if rows.iter().any(|row| row.definition.bot_id.is_some()) {
        crate::bots::list(database, principal).await?
    } else {
        Vec::new()
    };
    let pool_refs = rows
        .iter()
        .filter_map(|row| match &row.definition.selection {
            ScheduleSelection::Pool {
                pool_id,
                alias_id,
                revision,
            } => Some((row.id.clone(), pool_id.clone(), alias_id.clone(), *revision)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let current_pools =
        q::current_pool_references(database, principal.user_id(), &pool_refs).await?;
    let mut schedules = Vec::new();
    for row in rows {
        let activity = last.remove(&row.id);
        let bot = row
            .definition
            .bot_id
            .as_ref()
            .filter(|id| !bots.iter().any(|bot| &bot.id == *id))
            .map(|_| BOT_UNAVAILABLE);
        let selection = match &row.definition.selection {
            ScheduleSelection::Pool { .. } => {
                (!current_pools.contains(&row.id)).then_some(POOL_UNAVAILABLE)
            }
            direct => direct_selection_reason(database, principal, direct).await,
        };
        let mut view = projected(&IanaCalendar, row, activity);
        if view.support_reason.is_none() {
            view.support_reason = selection.or(bot).map(str::to_owned);
        }
        schedules.push(view);
    }
    Ok(schedules)
}

async fn attention_view(
    tx: &mut Transaction<'_>,
    principal: &str,
    row: q::Record,
    last: Option<OccurrenceView>,
) -> anyhow::Result<ScheduleView> {
    let mut view = projected(&IanaCalendar, row, last);
    if !view.definition.paused && view.support_reason.is_none() {
        if let ScheduleSelection::Pool {
            pool_id,
            alias_id,
            revision,
        } = &view.definition.selection
        {
            let reference = (
                view.id.clone(),
                pool_id.clone(),
                alias_id.clone(),
                *revision,
            );
            if !q::current_pool_reference_in(tx, principal, reference).await? {
                view.support_reason = Some(POOL_UNAVAILABLE.to_owned());
            }
        }
        if view.support_reason.is_none() {
            if let Some(id) = &view.definition.bot_id {
                if crate::storage::db::queries::bots::by_id_in(tx, principal, id)
                    .await?
                    .is_none()
                {
                    view.support_reason = Some(BOT_UNAVAILABLE.to_owned());
                }
            }
        }
    }
    Ok(view)
}

pub async fn save(
    caller: &AuthenticatedCaller,
    input: SaveSchedule,
) -> anyhow::Result<ScheduleView> {
    save_with_calendar(caller, input, &IanaCalendar, unix_timestamp()? as i64).await
}
async fn save_with_calendar(
    caller: &AuthenticatedCaller,
    input: SaveSchedule,
    calendar: &dyn Calendar,
    now: i64,
) -> anyhow::Result<ScheduleView> {
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    identifier(&input.id)?;
    validate(&input.definition)?;
    validate_saved_size(&input.definition)?;
    anyhow::ensure!(
        input.expected_revision >= 0 && input.expected_revision < i64::MAX && now >= 0,
        Failure::Invalid("Invalid schedule revision/time.")
    );
    let _admission = admit_mutation(caller)?;
    // Reconcile a lost configuration ACK before today's resource availability.
    // This is an owned read, never a fresh grant or another timer activation.
    let mut read = database.transaction().await?;
    verify_mutation(caller, &mut read).await?;
    let receipt = q::load(&mut read, principal.user_id(), &input.id).await?;
    if let Some(existing) = &receipt {
        if existing.revision == input.expected_revision + 1
            && existing.definition == input.definition
            && !existing.retired
        {
            caller
                .verify_in_transaction(&mut read)
                .await
                .map_err(|_| Failure::Unavailable)?;
            read.commit().await?;
            return projection(database, calendar, principal, existing.clone()).await;
        }
    }
    read.commit().await?;
    if !input.definition.paused
        || receipt
            .as_ref()
            .is_none_or(|row| row.definition.selection != input.definition.selection)
    {
        validate_direct_model(database, principal, &input.definition.selection).await?;
    }
    // Disabled definitions may retain unavailable/retired pool and timezone refs;
    // they remain inspectable and never fall back or acquire new grants.
    let unavailable_selection = match &input.definition.selection {
        ScheduleSelection::Direct { .. } if !input.definition.paused => None,
        selection => selection_reason(database, principal, selection).await?,
    };
    let unsupported = support_reason(calendar, &input.definition).or(unavailable_selection);
    if !input.definition.paused {
        if let Some(reason) = unsupported {
            return Err(Failure::Unsupported(reason).into());
        }
    }
    if !input.definition.paused {
        check_run(database, principal, &input.definition).await?;
    }
    if !input.definition.paused {
        if let Some(pin) = &input.definition.workflow {
            crate::workflows::validate_pin(database, principal, pin).await?;
        }
    }
    if !input.definition.paused {
        if let Some(directory) = &input.definition.project_directory_id {
            crate::projects::Projects::new(database.clone())
                .authorize(principal, directory)
                .await?;
        }
    }
    let mut next = if unsupported.is_some() {
        None
    } else {
        calendar::first(calendar, &input.definition.timing, now)?
    };
    let mut tx = database.write_transaction().await?;
    verify_mutation(caller, &mut tx).await?;
    if !input.definition.paused {
        check_run_in(&mut tx, principal, &input.definition).await?;
    }
    // An identical save with a lost ACK returns the durable version; different
    // local intent at the same expected revision remains a real CAS conflict.
    if let Some(existing) = q::load(&mut tx, principal.user_id(), &input.id).await? {
        if existing.revision == input.expected_revision + 1
            && existing.definition == input.definition
            && !existing.retired
        {
            tx.commit().await?;
            return projection(database, calendar, principal, existing).await;
        }
        if unsupported.is_none() && existing.definition.timing == input.definition.timing {
            // Metadata edits and pause/resume never re-arm a consumed one-shot.
            // Changing its actual time is a new explicit scheduling decision.
            if matches!(input.definition.timing, ScheduleTiming::Once { .. })
                && existing.next_at.is_none()
                && q::timing_consumed(
                    &mut tx,
                    principal.user_id(),
                    &input.id,
                    &input.definition.timing,
                )
                .await?
            {
                next = None;
            } else if existing.next_at.is_some()
                && existing.definition.paused == input.definition.paused
            {
                next = existing.next_at;
            }
        }
    }
    if !input.definition.paused {
        check_run_in(&mut tx, principal, &input.definition).await?;
    }
    anyhow::ensure!(
        q::save(&mut tx, principal.user_id(), &input, next, now).await?,
        Failure::Conflict
    );
    let row = q::load(&mut tx, principal.user_id(), &input.id)
        .await?
        .ok_or(Failure::Unavailable)?;
    tx.commit().await?;
    projection(database, calendar, principal, row).await
}
pub async fn pause(
    caller: &AuthenticatedCaller,
    input: PauseSchedule,
) -> anyhow::Result<ScheduleView> {
    let database = &caller.resources().store.database;
    mutation(&input.target)?;
    let mut tx = database.transaction().await?;
    verify_mutation(caller, &mut tx).await?;
    let row = q::load(&mut tx, caller.principal().user_id(), &input.target.id)
        .await?
        .ok_or(Failure::Unavailable)?;
    tx.commit().await?;
    let mut definition = row.definition;
    definition.paused = input.paused;
    save(
        caller,
        SaveSchedule {
            id: input.target.id,
            expected_revision: input.target.expected_revision,
            definition,
        },
    )
    .await
}
pub async fn retire(
    caller: &AuthenticatedCaller,
    input: ScheduleMutation,
) -> anyhow::Result<ScheduleView> {
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    mutation(&input)?;
    let _admission = admit_mutation(caller)?;
    let mut tx = database.write_transaction().await?;
    verify_mutation(caller, &mut tx).await?;
    let row = q::load(&mut tx, principal.user_id(), &input.id)
        .await?
        .ok_or(Failure::Unavailable)?;
    if !(row.retired && row.revision == input.expected_revision + 1) {
        anyhow::ensure!(
            q::retire(
                &mut tx,
                principal.user_id(),
                &input,
                unix_timestamp()? as i64
            )
            .await?,
            Failure::Conflict
        );
    }
    let row = q::load(&mut tx, principal.user_id(), &input.id)
        .await?
        .ok_or(Failure::Unavailable)?;
    tx.commit().await?;
    projection(database, &IanaCalendar, principal, row).await
}
pub async fn activity(
    database: &Database,
    principal: &Principal,
    id: String,
    before: Option<i64>,
) -> anyhow::Result<OccurrencePage> {
    identifier(&id)?;
    authority(database, principal).await?;
    anyhow::ensure!(
        before.is_none_or(|n| n > 0),
        Failure::Invalid("Invalid activity cursor.")
    );
    let mut rows = q::activity_page(database, principal.user_id(), &id, before).await?;
    let more = rows.len() > PAGE_SIZE;
    rows.truncate(PAGE_SIZE);
    let next_before = if more { rows.last().map(|r| r.0) } else { None };
    Ok(OccurrencePage {
        occurrences: rows.into_iter().map(|r| r.1).collect(),
        next_before,
    })
}
fn stable_id(schedule: &str, revision: i64, key: &str) -> String {
    uuid::Uuid::new_v5(
        &uuid::Uuid::NAMESPACE_URL,
        format!("kanto/schedule/{schedule}/{revision}/{key}").as_bytes(),
    )
    .to_string()
}
/// Run-now queues a new manual occurrence for normal admission.
pub async fn run_now(
    caller: &AuthenticatedCaller,
    input: RunScheduleNow,
) -> anyhow::Result<OccurrenceView> {
    run_now_at(caller, input, unix_timestamp()? as i64).await
}
pub(crate) async fn run_now_at(
    caller: &AuthenticatedCaller,
    input: RunScheduleNow,
    now: i64,
) -> anyhow::Result<OccurrenceView> {
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    mutation(&input.target)?;
    operation(&input.operation_id)?;
    let _admission = admit_mutation(caller)?;
    let mut read = database.transaction().await?;
    verify_mutation(caller, &mut read).await?;
    if let Some(existing) =
        q::manual_existing(&mut read, principal.user_id(), &input.operation_id).await?
    {
        caller
            .verify_in_transaction(&mut read)
            .await
            .map_err(|_| Failure::Unavailable)?;
        read.commit().await?;
        return manual_receipt(database, principal, &input, existing).await;
    }
    let observed = q::load(&mut read, principal.user_id(), &input.target.id)
        .await?
        .ok_or(Failure::Unavailable)?;
    read.commit().await?;
    anyhow::ensure!(
        !observed.retired && observed.revision == input.target.expected_revision,
        Failure::Conflict
    );
    if let Some(reason) = support_reason(&IanaCalendar, &observed.definition) {
        return Err(Failure::Unsupported(reason).into());
    }
    check_run(database, principal, &observed.definition).await?;
    let mut tx = database.write_transaction().await?;
    verify_mutation(caller, &mut tx).await?;
    if let Some(existing) =
        q::manual_existing(&mut tx, principal.user_id(), &input.operation_id).await?
    {
        tx.commit().await?;
        return manual_receipt(database, principal, &input, existing).await;
    }
    let row = q::load(&mut tx, principal.user_id(), &input.target.id)
        .await?
        .ok_or(Failure::Unavailable)?;
    anyhow::ensure!(
        !row.retired && row.revision == observed.revision && row.definition == observed.definition,
        Failure::Conflict
    );
    check_run_in(&mut tx, principal, &row.definition).await?;
    let id = stable_id(
        &row.id,
        row.revision,
        &format!("manual/{}", input.operation_id),
    );
    let operation = format!("schedule-{id}");
    let (state, reason) = overlap(&mut tx, &row).await?;
    let hash = request_hash(&row.definition)?;
    q::insert_occurrence(
        &mut tx,
        &row,
        &q::NewOccurrence {
            id: &id,
            operation: &operation,
            intent_hash: &hash,
            due: now,
            now,
            omitted: 0,
            state,
            reason,
            manual_key: Some(&input.operation_id),
        },
    )
    .await?;
    let view = q::find_occurrence(&mut tx, principal.user_id(), &id)
        .await?
        .ok_or(Failure::Unavailable)?
        .view;
    tx.commit().await?;
    Ok(view)
}
async fn manual_receipt(
    database: &Database,
    principal: &Principal,
    input: &RunScheduleNow,
    existing: q::Occurrence,
) -> anyhow::Result<OccurrenceView> {
    anyhow::ensure!(
        existing.view.schedule_id == input.target.id
            && existing.view.schedule_revision == input.target.expected_revision
            && existing.view.manual,
        Failure::Conflict
    );
    occurrence_receipt(database, principal, &existing).await
}

async fn occurrence_receipt(
    database: &Database,
    principal: &Principal,
    existing: &q::Occurrence,
) -> anyhow::Result<OccurrenceView> {
    let before = existing
        .sequence
        .checked_add(1)
        .ok_or(Failure::Unavailable)?;
    q::activity_page(
        database,
        principal.user_id(),
        &existing.view.schedule_id,
        Some(before),
    )
    .await?
    .into_iter()
    .map(|(_, v)| v)
    .find(|v| v.id == existing.view.id)
    .ok_or_else(|| Failure::Unavailable.into())
}
async fn overlap(
    tx: &mut crate::storage::db::Transaction<'_>,
    row: &q::Record,
) -> anyhow::Result<(OccurrenceState, Option<&'static str>)> {
    if q::waiting(tx, &row.id).await? {
        return Ok((
            OccurrenceState::Skipped,
            Some("A run is already waiting to start."),
        ));
    }
    if row.definition.overlap == OverlapPolicy::SkipWhileActive && q::active(tx, &row.id).await? {
        return Ok((
            OccurrenceState::Skipped,
            Some("Skipped: the previous run is still going."),
        ));
    }
    let state = match row.definition.approval {
        ScheduleApproval::AskEachTime => OccurrenceState::PendingConfirmation,
        ScheduleApproval::RunByItself => OccurrenceState::Queued,
    };
    Ok((state, None))
}
/// Settle a pending decision once, without doing inference in the API request.
pub async fn decide_occurrence(
    caller: &AuthenticatedCaller,
    input: DecideScheduleOccurrence,
) -> anyhow::Result<OccurrenceView> {
    mutation(&input.target)?;
    identifier(&input.occurrence_id)?;
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    let _admission = admit_mutation(caller)?;
    let mut tx = database.write_transaction().await?;
    verify_mutation(caller, &mut tx).await?;
    let occurrence = q::find_occurrence(&mut tx, principal.user_id(), &input.occurrence_id)
        .await?
        .ok_or(Failure::Unavailable)?;
    let view = &occurrence.view;
    anyhow::ensure!(
        view.schedule_id == input.target.id
            && view.schedule_revision == input.target.expected_revision,
        Failure::Conflict
    );
    if view.state != OccurrenceState::PendingConfirmation {
        anyhow::ensure!(
            q::has_decision(&mut tx, &occurrence, input.decision).await?,
            Failure::Conflict
        );
    } else {
        let row = q::load(&mut tx, principal.user_id(), &input.target.id)
            .await?
            .ok_or(Failure::Unavailable)?;
        anyhow::ensure!(
            row.revision == view.schedule_revision
                && !row.retired
                && (!row.definition.paused || view.manual),
            Failure::Conflict
        );
        if input.decision == ScheduleDecision::Confirm {
            check_run_in(&mut tx, principal, &occurrence.definition).await?;
        }
        q::decide(&mut tx, &occurrence, input.decision).await?;
    }
    tx.commit().await?;
    occurrence_receipt(database, principal, &occurrence).await
}

/// Atomic stable occurrence claim and next cursor. Only one competing dispatcher
/// can advance the current revision/cursor and accept its occurrence.
pub(crate) async fn claim_due(
    database: &Database,
    calendar: &dyn Calendar,
    row: &q::Record,
    now: i64,
    online_since: i64,
) -> anyhow::Result<bool> {
    let cursor = row.next_at.ok_or(Failure::Unavailable)?;
    let plan = calendar::due(
        calendar,
        &row.definition.timing,
        row.definition.missed,
        cursor,
        now,
        online_since,
    )?;
    let id = stable_id(&row.id, row.revision, &format!("timed/{cursor}"));
    let operation = format!("schedule-{id}");
    let mut tx = database.write_transaction().await?;
    // An unsettled admission may be absent or already finished. Leave this
    // cursor in place rather than using it as evidence of an active run.
    if plan.admit
        && row.definition.overlap == OverlapPolicy::SkipWhileActive
        && q::unresolved_admission(&mut tx, &row.id).await?
    {
        return Ok(false);
    }
    if !q::advance(&mut tx, row, plan.next).await? {
        return Ok(false);
    }
    let (state, reason) = if !plan.admit {
        (
            OccurrenceState::Skipped,
            Some("Skipped by the saved missed-occurrence policy."),
        )
    } else {
        overlap(&mut tx, row).await?
    };
    let hash = request_hash(&row.definition)?;
    anyhow::ensure!(
        q::insert_occurrence(
            &mut tx,
            row,
            &q::NewOccurrence {
                id: &id,
                operation: &operation,
                intent_hash: &hash,
                due: plan.at,
                now,
                omitted: plan.omitted,
                state,
                reason,
                manual_key: None,
            }
        )
        .await?,
        "Occurrence identity already exists for the current cursor."
    );
    tx.commit().await?;
    Ok(true)
}
fn task_intent(occurrence: &q::Occurrence) -> anyhow::Result<SubmitTask> {
    let definition = &occurrence.definition;
    validate(definition)?;
    request_from_definition(definition, &occurrence.operation)
}
async fn selection_reason(
    database: &Database,
    principal: &Principal,
    selection: &ScheduleSelection,
) -> anyhow::Result<Option<&'static str>> {
    match selection {
        ScheduleSelection::Pool { .. } => {
            let current = selection_reference_current(database, principal, selection).await?;
            Ok((!current).then_some(POOL_UNAVAILABLE))
        }
        direct => Ok(direct_selection_reason(database, principal, direct).await),
    }
}

async fn direct_selection_reason(
    database: &Database,
    principal: &Principal,
    selection: &ScheduleSelection,
) -> Option<&'static str> {
    let Ok(mut tx) = database.transaction().await else {
        return Some(DIRECT_UNAVAILABLE);
    };
    if !q::enabled(&mut tx, principal.user_id())
        .await
        .unwrap_or(false)
    {
        return Some(DIRECT_UNAVAILABLE);
    }
    direct_selection_reason_in(&mut tx, principal, selection)
        .await
        .unwrap_or(Some(DIRECT_UNAVAILABLE))
}

async fn direct_selection_reason_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    selection: &ScheduleSelection,
) -> anyhow::Result<Option<&'static str>> {
    use crate::providers::{accounts::observation::Observation, adapters, ProviderOperation};
    use crate::storage::db::queries::providers::pools::account_snapshot;

    let ScheduleSelection::Direct {
        provider_id,
        account_id,
        model_id,
    } = selection
    else {
        return Ok(None);
    };
    let Some(account) = account_snapshot(tx, principal.user_id(), account_id, true)
        .await?
        .filter(|account| account.provider_id == *provider_id && account.enabled && account.valid)
    else {
        return Ok(Some(DIRECT_UNAVAILABLE));
    };
    let Some(adapter) = adapters::find_adapter(provider_id, &account.method) else {
        return Ok(Some(DIRECT_UNAVAILABLE));
    };
    if adapter.requires_credential() && !account.credential_present {
        return Ok(Some(DIRECT_UNAVAILABLE));
    }
    let available = account
        .observation
        .as_deref()
        .filter(|payload| payload.len() <= 4 * 1024 * 1024)
        .and_then(|payload| serde_json::from_str::<Observation>(payload).ok())
        .is_some_and(|observation| {
            observation.models.iter().any(|model| {
                model.id == *model_id
                    && model.is_selectable()
                    && model.supports(ProviderOperation::Conversation)
            })
        });
    Ok((!available).then_some(DIRECT_UNAVAILABLE))
}

async fn selection_reference_current(
    database: &Database,
    principal: &Principal,
    selection: &ScheduleSelection,
) -> anyhow::Result<bool> {
    let ScheduleSelection::Pool {
        pool_id,
        alias_id,
        revision,
    } = selection
    else {
        return Ok(true);
    };
    let mut tx = database.transaction().await?;
    let pool =
        crate::storage::db::queries::providers::pools::load(&mut tx, principal.user_id(), pool_id)
            .await?;
    tx.commit().await?;
    Ok(pool.is_some_and(|p| {
        p.revision == *revision
            && !p.retired
            && !p.configuration.paused
            && p.configuration
                .aliases
                .iter()
                .any(|a| a.id.as_ref() == Some(alias_id))
    }))
}
const AGENT_UNAVAILABLE: &str = "The schedule's agent is off or unavailable.";
const TARGET_UNAVAILABLE: &str = "The schedule's chat or its project isn't available.";

async fn check_run(
    database: &Database,
    principal: &Principal,
    definition: &ScheduleDefinition,
) -> anyhow::Result<()> {
    validate(definition)?;
    validate_selection(database, principal, &definition.selection).await?;
    let mut tx = database.transaction().await?;
    check_run_in(&mut tx, principal, definition).await
}

async fn check_run_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    definition: &ScheduleDefinition,
) -> anyhow::Result<()> {
    let bot = match &definition.bot_id {
        Some(id) => Some(
            crate::storage::db::queries::bots::by_id_in(tx, principal.user_id(), id)
                .await?
                .ok_or(Failure::Unsupported(BOT_UNAVAILABLE))?,
        ),
        None => None,
    };
    // Model-free workflows do not need a main agent. Explicit IDs still must be current.
    if definition.workflow.is_none() || definition.agent_id.is_some() || bot.is_some() {
        let config = crate::storage::db::queries::configuration::load_configuration_in(tx).await?;
        let id = definition.agent_id.as_deref().or_else(|| {
            bot.as_ref()
                .map(|bot| bot.agent_id.as_str())
                .filter(|id| !id.is_empty())
        });
        anyhow::ensure!(
            config
                .agents
                .iter()
                .any(|agent| agent.is_main_agent && id.is_none_or(|id| agent.id == id)),
            Failure::Unsupported(AGENT_UNAVAILABLE)
        );
    }
    if let Some(reason) = direct_selection_reason_in(tx, principal, &definition.selection).await? {
        return Err(Failure::Unsupported(reason).into());
    }
    if let Some(chat) = definition.target_chat_id {
        check_target_in(tx, principal, definition, chat).await?;
    }
    Ok(())
}

async fn check_target_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    definition: &ScheduleDefinition,
    chat: i64,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        q::target_available(
            tx,
            principal.user_id(),
            chat,
            definition.project_directory_id.as_deref(),
            definition.bot_id.as_deref()
        )
        .await?,
        Failure::Unsupported(TARGET_UNAVAILABLE)
    );
    Ok(())
}

async fn validate_direct_model(
    database: &Database,
    principal: &Principal,
    selection: &ScheduleSelection,
) -> anyhow::Result<()> {
    if let ScheduleSelection::Direct {
        provider_id,
        account_id,
        model_id,
    } = selection
    {
        // Reject known non-conversation models without requiring an available
        // catalog for every stored pin.
        let non_conversation = crate::providers::accounts::scoped::known_non_conversation_model(
            database,
            principal.user_id(),
            provider_id,
            account_id,
            model_id,
        )
        .await
        .unwrap_or(false);
        anyhow::ensure!(
            !non_conversation,
            Failure::Invalid("Choose a model that supports conversation.")
        );
    }
    Ok(())
}

async fn validate_selection(
    database: &Database,
    principal: &Principal,
    selection: &ScheduleSelection,
) -> anyhow::Result<()> {
    if let ScheduleSelection::Pool {
        pool_id,
        alias_id,
        revision,
    } = selection
    {
        let accepted = crate::providers::pools::admit_selection(
            database,
            principal.user_id(),
            kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                pool_id: pool_id.clone(),
                alias_id: alias_id.clone(),
                revision: *revision,
            },
            crate::providers::pools::EngineRouting::NativePerOperation,
        )
        .await
        .map_err(|error| {
            if error.is::<crate::providers::pools::Failure>() {
                Failure::Unsupported(POOL_UNAVAILABLE).into()
            } else {
                error
            }
        })?;
        anyhow::ensure!(accepted.is_pool(), Failure::Unsupported(POOL_UNAVAILABLE));
    }
    Ok(())
}
pub(crate) fn request_hash(definition: &ScheduleDefinition) -> anyhow::Result<String> {
    let request = request_from_definition(definition, "schedule-hash")?;
    crate::tasks::validate(&request)?;
    crate::tasks::hash_validated_intent(
        &request,
        definition
            .workflow
            .as_ref()
            .map(|pin| (&pin.reference, &pin.args)),
    )
}
fn request_from_definition(
    definition: &ScheduleDefinition,
    operation: &str,
) -> anyhow::Result<SubmitTask> {
    let (model_selection, provider, account, model) = match &definition.selection {
        ScheduleSelection::Direct {
            provider_id,
            account_id,
            model_id,
        } => (
            None,
            Some(provider_id.clone()),
            Some(account_id.clone()),
            Some(model_id.clone()),
        ),
        ScheduleSelection::Pool {
            pool_id,
            alias_id,
            revision,
        } => (
            Some(
                kanto_contracts::providers::pools::ModelSelection::PoolAlias {
                    pool_id: pool_id.clone(),
                    alias_id: alias_id.clone(),
                    revision: *revision,
                },
            ),
            None,
            None,
            None,
        ),
    };
    Ok(SubmitTask {operation_id:operation.to_owned(),request:AgentChatIntent {
        codemode: None,
        chat_id:definition.target_chat_id.unwrap_or_default(),model_selection,bot_id:definition.bot_id.clone(),prompt:definition.prompt.clone(),mode:AgentRunMode::Build,
        access_scope:definition.access_scope,agent_id:definition.agent_id.clone(),project_directory_id:definition.project_directory_id.clone(),
        preferred_provider_id:provider,preferred_model_id:model,preferred_account_id:account,
        thinking_variant:None,speed_variant:None,attachment_ids:Vec::new(),
        worktree: None,
    }, acceptance_criteria:vec!["Return the factual result of the scheduled prompt, including any blockers; execution completion is not proof of goal achievement.".into()],limits:definition.limits.clone()})
}
