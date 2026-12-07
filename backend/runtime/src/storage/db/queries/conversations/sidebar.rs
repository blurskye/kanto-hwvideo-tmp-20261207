//! Sidebar order storage: the persisted arrangement, its revision and the
//! conditional statements a domain owner runs inside its transaction.

use super::super::bots::newest_solo_thread;
use super::transcript::{not_hidden_retry, public_text_role};
use crate::storage::db::{with_transaction, Database, Transaction};
use kanto_contracts::{
    conversations::sessions::StoredChatSummary,
    events::{AppEvent, ChangeDomain},
};

// Project, bot and task owners decide who can read a chat, across retries.
macro_rules! chat_visible_to {
    ($chat:literal, $project:literal, $principal:literal) => {
        concat!(
            "not exists(select 1 from project_owners p where p.project_id=", $project,
            " and p.principal_id<>", $principal,
            ") and not exists(select 1 from chat_bots cb where cb.chat_id=", $chat,
            " and not exists(select 1 from bots b where b.id=cb.bot_id and b.principal_id=", $principal,
            ")) and not exists(with recursive attempts(id) as (select coalesce(r.root_run_id,r.id) from agent_runs r where r.chat_id=", $chat,
            " union select r.previous_run_id from agent_runs r join attempts a on r.id=a.id where r.previous_run_id is not null union select r.id from agent_runs r join attempts a on r.previous_run_id=a.id) select 1 from task_executions t join attempts a on a.id=t.run_id where t.principal_id<>", $principal, ")"
        )
    };
}

pub(super) use chat_visible_to;

pub(crate) async fn chat_viewers(
    tx: &mut Transaction<'_>,
    chat_ids: &[i64],
) -> anyhow::Result<Vec<String>> {
    let query = concat!(
        "select u.id from users u where u.enabled=true and u.role='admin' and exists(select 1 from json_each($1) ids join chats c on c.id=ids.value where ",
        chat_visible_to!("c.id", "c.project_id", "u.id"),
        ")"
    );
    Ok(sqlx::query_scalar(query)
        .bind(serde_json::to_string(chat_ids)?)
        .fetch_all(&mut **tx.transaction_mut())
        .await?)
}

/// Use the same project, bot and task-attempt visibility as chat editing.
/// Resolve before deletion or rebinding too, so people losing the row reread it.
pub(crate) async fn publish_chat_change(
    tx: &mut Transaction<'_>,
    chat_id: i64,
) -> anyhow::Result<()> {
    publish_chat_changes(tx, &[chat_id]).await
}

async fn publish_chat_changes(tx: &mut Transaction<'_>, chat_ids: &[i64]) -> anyhow::Result<()> {
    for principal in chat_viewers(tx, chat_ids).await? {
        tx.publish(
            &principal,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar,
            },
        );
    }
    Ok(())
}

/// Chats a worker (a subagent or the memory agent) runs in belong to its parent's
/// run and are not listed. They stay readable by id.
macro_rules! not_a_worker_chat {
    () => {
        "not exists(select 1 from agent_runs r join agent_runs p on p.id=r.parent_run_id where r.chat_id=c.id and p.chat_id<>c.id)"
    };
}

/// Unranked/new conversations retain the old newest-first behavior. Once
/// arranged, message/title updates do not move a ranked chat behind the user's
/// back.
pub const LIST: &str = concat!(
    "select c.id,c.title,c.updated_at,c.project_id from chats c left join chat_sidebar_order o on o.chat_id=c.id where ",
    not_a_worker_chat!(),
    " order by case when o.position is not null then 1 when c.id > (select max_chat_id from chat_sidebar_lock where id=1) then 0 else 2 end,o.position,c.updated_at desc,c.id desc limit 100"
);

pub type SummaryRow = (i64, String, String, Option<i64>);

/// The newest-first sidebar listing used by legacy list callers.
pub async fn list_chats(database: &Database) -> anyhow::Result<Vec<StoredChatSummary>> {
    list_chats_for(database, None).await
}

pub(crate) async fn list_chats_for(
    database: &Database,
    owner: Option<&str>,
) -> anyhow::Result<Vec<StoredChatSummary>> {
    let rows = sqlx::query_as(LIST).fetch_all(database.pool()).await?;
    summarize(database, owner, rows).await
}

pub(crate) async fn summaries_for_ids(
    database: &Database,
    owner: &str,
    ids: &[i64],
) -> anyhow::Result<Vec<StoredChatSummary>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let rows = sqlx::query_as(
        "select id,title,updated_at,project_id from chats where id in (select value from json_each($1))",
    )
    .bind(serde_json::to_string(ids)?)
    .fetch_all(database.pool())
    .await?;
    summarize(database, Some(owner), rows).await
}

async fn summarize(
    database: &Database,
    owner: Option<&str>,
    rows: Vec<SummaryRow>,
) -> anyhow::Result<Vec<StoredChatSummary>> {
    let ids: Vec<i64> = rows.iter().map(|row| row.0).collect();
    let mut bots = crate::storage::db::queries::bots::bot_ids_for(database, &ids).await?;
    let mut stops = latest_stops(database, &ids).await?;
    let mut running = going(database, &ids).await?;
    let mut positions = super::chats::message_positions(database, owner, &ids).await?;
    let mut started_by = super::transcript::bot_starters(database, &ids, owner).await?;
    Ok(rows
        .into_iter()
        .map(|(id, title, updated_at, project_id)| {
            let stop = stops.remove(&id);
            let (seen_through, last_message_id, unread) = positions.remove(&id).unwrap_or_default();
            let going = running.remove(&id).unwrap_or_default();
            StoredChatSummary {
                started_by: started_by.remove(&id),
                unread,
                order: None,
                seen_through,
                last_message_id,
                id,
                title,
                updated_at,
                project_id,
                bot_ids: bots.remove(&id).unwrap_or_default(),
                limited: stop.is_some(),
                resets_at: stop.as_ref().and_then(|stop| {
                    let kanto_contracts::runs::RunStop::UsageLimit { resets_at, .. } = stop;
                    *resets_at
                }),
                stop,
                running_since: going.since,
                queued: going.queued,
            }
        })
        .collect())
}

/// A chat's current run: when it started, or that it is admitted and waiting.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Going {
    /// Unix seconds; only for a run that has started.
    pub(crate) since: Option<i64>,
    /// A run is admitted and none has started yet.
    pub(crate) queued: bool,
}

/// The current run of each chat that has one. `created_at` is a
/// `current_timestamp` text or unix seconds as text.
pub(crate) async fn going(
    database: &Database,
    chat_ids: &[i64],
) -> anyhow::Result<std::collections::HashMap<i64, Going>> {
    if chat_ids.is_empty() {
        return Ok(Default::default());
    }
    let rows: Vec<(i64, Option<i64>, i64)> = sqlx::query_as(
        "select r.chat_id,
           min(case when r.lifecycle_status in ('running','cancelling') then
             case when r.created_at glob '*[^0-9]*' then cast(strftime('%s',r.created_at) as integer) else cast(r.created_at as integer) end end),
           max(r.lifecycle_status='queued')
         from agent_runs r where r.chat_id in (select value from json_each($1))
         and r.parent_run_id is null and r.lifecycle_status in ('queued','running','cancelling')
         group by r.chat_id",
    )
    .bind(serde_json::to_string(chat_ids)?)
    .fetch_all(database.pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(chat, since, queued)| {
            (
                chat,
                Going {
                    since,
                    queued: since.is_none() && queued != 0,
                },
            )
        })
        .collect())
}

/// Read the committed terminal event for the newest run, not an earlier limit
/// that a newer run already superseded.
pub(crate) async fn latest_stops(
    database: &Database,
    chat_ids: &[i64],
) -> anyhow::Result<std::collections::HashMap<i64, kanto_contracts::runs::RunStop>> {
    use kanto_contracts::runs::AgentEvent;
    let rows: Vec<(i64, Option<String>)> = sqlx::query_as(
        "select ids.value, (select e.event_json from agent_run_events e
         where e.run_id=(select r.id from agent_runs r where r.chat_id=ids.value and r.parent_run_id is null order by r.rowid desc limit 1)
         and json_extract(e.event_json,'$.type')='run_failed'
         order by e.sequence desc limit 1) from json_each($1) ids",
    )
    .bind(serde_json::to_string(chat_ids)?)
    .fetch_all(database.pool())
    .await?;
    Ok(rows
        .into_iter()
        .filter_map(
            |(chat, data)| match serde_json::from_str::<AgentEvent>(&data?).ok()? {
                AgentEvent::RunFailed {
                    stop: Some(stop),
                    user_started: true,
                    ..
                } => Some((chat, stop)),
                _ => None,
            },
        )
        .collect())
}

pub async fn migrate(database: &Database) -> anyhow::Result<()> {
    for query in [
        "create table if not exists chat_sidebar_order(chat_id bigint primary key references chats(id) on delete cascade,position bigint not null check(position>=0))",
        "create table if not exists chat_sidebar_lock(id bigint primary key check(id=1),max_chat_id bigint not null)",
        "insert into chat_sidebar_lock(id,max_chat_id) values(1,0) on conflict(id) do nothing",
        "create table if not exists chat_sidebar_version(id bigint primary key check(id=1),revision bigint not null)",
        "insert into chat_sidebar_version(id,revision) values(1,0) on conflict(id) do nothing",
        // Existing databases get the same cursor invalidation as fresh installations.
        "create trigger if not exists chat_sidebar_cursor_update after update of updated_at,project_id on chats when new.project_id is not old.project_id or (new.updated_at is not old.updated_at and not exists(select 1 from chat_sidebar_order where chat_id=new.id)) begin update chat_sidebar_version set revision=revision+1 where id=1; end",
    ] {
        {
            let pool = database.pool();
                sqlx::query(query).execute(pool).await?;
        }
    }
    Ok(())
}

const MAX_POSITION: &str = "select coalesce(max(position),0) from chat_sidebar_order";
const SHIFT_POSITIONS: &str = "update chat_sidebar_order set position=position+100";
const REFRESH_MAX_CHAT_ID: &str =
    "update chat_sidebar_lock set max_chat_id=(select coalesce(max(id),0) from chats) where id=1";
const VERSION: &str = "select revision from chat_sidebar_version where id=1";
const BUMP: &str =
    "update chat_sidebar_version set revision=revision+1 where id=1 returning revision";
macro_rules! ordered {
    () => {
        concat!(
            "select c.id,c.title,c.updated_at,c.project_id,cast(case when o.position is not null then 1 when c.id > (select max_chat_id from chat_sidebar_lock where id=1) then 0 else 2 end as bigint) as bucket,coalesce(o.position,0) as position from chats c left join chat_sidebar_order o on o.chat_id=c.id where ",
            not_a_worker_chat!()
        )
    };
}

const MATERIALIZE_ORDER: &str = concat!(
    "with ordered as materialized (",
    ordered!(),
    ") insert into chat_sidebar_order(chat_id, position)
       select id, row_number() over (order by bucket, position, updated_at desc, id desc)-1
       from ordered where true
       on conflict(chat_id) do update set position=excluded.position"
);

/// Group ($1) and search ($2) filter over `ordered`, shared by the page and its match count.
macro_rules! page_filter {
    ($principal:literal) => {
        concat!(
            "(cast($1 as bigint) in (-1,-2) or ($1=0 and project_id is null) or project_id=$1)
      and ($2='%%' or unicode_lower(title) like $2 escape '!' or exists(select 1 from projects p where p.id=ordered.project_id and unicode_lower(p.title) like $2 escape '!') or exists(select 1 from messages where messages.chat_id=ordered.id and ", public_text_role!(), " and ", not_hidden_retry!(), " and unicode_lower(messages.content) like $2 escape '!'))
      and ($1<=0 or ", chat_visible_to!("ordered.id", "ordered.project_id", $principal), ")
      and ($1<>-2 or ((select count(*) from chat_bots cb where cb.chat_id=ordered.id)>1 and ",
            chat_visible_to!("ordered.id", "ordered.project_id", $principal),
            "))"
        )
    };
}

const PAGE_SQL: &str = concat!(
    "with ordered as (", ordered!(), ") select id,title,updated_at,project_id,bucket,position from ordered
    where ", page_filter!("$7"), "
      and (cast($3 as bigint)=0 or bucket>$4 or (bucket=$4 and position>$5) or (bucket=$4 and position=$5 and updated_at<$6) or (bucket=$4 and position=$5 and updated_at=$6 and id<$3))
      order by bucket,position,updated_at desc,id desc limit $8"
);

const MATCH_COUNT_SQL: &str = concat!(
    "with ordered as (",
    ordered!(),
    ") select count(*) from ordered where ",
    page_filter!("$3")
);

/// How many chats the page query would return across all pages.
pub(crate) async fn match_count(
    database: &Database,
    group: i64,
    needle: &str,
    principal_id: &str,
) -> anyhow::Result<u64> {
    let count: i64 = sqlx::query_scalar(MATCH_COUNT_SQL)
        .bind(group)
        .bind(needle)
        .bind(principal_id)
        .fetch_one(database.pool())
        .await?;
    Ok(u64::try_from(count)?)
}

/// Read the exact solo thread selected by the bot opener, independently of group paging.
pub(crate) async fn solo_bot_threads(
    database: &Database,
    principal_id: &str,
) -> anyhow::Result<Vec<SummaryRow>> {
    let query = concat!(
        "select c.id,c.title,c.updated_at,c.project_id from bots b
         join chats c on c.id=(",
        newest_solo_thread!("b.id", "$1"),
        ") where b.principal_id=$1 and ",
        not_a_worker_chat!(),
        " and ",
        chat_visible_to!("c.id", "c.project_id", "$1")
    );
    Ok(sqlx::query_as(query)
        .bind(principal_id)
        .fetch_all(database.pool())
        .await?)
}

/// A sidebar page row plus its bucket and position.
pub type PageRow = (i64, String, String, Option<i64>, i64, i64);

pub async fn rows(tx: &mut Transaction<'_>) -> anyhow::Result<Vec<SummaryRow>> {
    with_transaction!(tx, |conn| Ok(sqlx::query_as(LIST)
        .fetch_all(&mut **conn)
        .await?))
}

pub async fn max_position(tx: &mut Transaction<'_>) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(MAX_POSITION)
        .fetch_one(&mut **conn)
        .await?))
}

pub async fn shift_positions(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query(SHIFT_POSITIONS).execute(&mut **conn).await?;
        Ok(())
    })
}

pub async fn refresh_max_chat_id(tx: &mut Transaction<'_>) -> anyhow::Result<()> {
    with_transaction!(tx, |conn| {
        sqlx::query(REFRESH_MAX_CHAT_ID)
            .execute(&mut **conn)
            .await?;
        Ok(())
    })
}

/// Materialize unranked chats and update only ranks changed by this drag.
pub async fn write_order(tx: &mut Transaction<'_>, ids: &[i64]) -> anyhow::Result<()> {
    let query = "insert into chat_sidebar_order(chat_id,position)
        select ranked.value,ranked.key from json_each($1) ranked
        left join chat_sidebar_order existing on existing.chat_id=ranked.value
        where existing.position is not ranked.key
        on conflict(chat_id) do update set position=excluded.position
        returning chat_id";
    let changed: Vec<i64> = sqlx::query_scalar(query)
        .bind(serde_json::to_string(ids)?)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    sqlx::query("update chat_sidebar_lock set max_chat_id=$1 where id=1")
        .bind(ids.iter().copied().max().unwrap_or(0))
        .execute(&mut **tx.transaction_mut())
        .await?;
    publish_chat_changes(tx, &changed).await
}

pub async fn revision(tx: &mut Transaction<'_>) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(VERSION)
        .fetch_one(&mut **conn)
        .await?))
}

pub async fn bump_version(tx: &mut Transaction<'_>) -> anyhow::Result<i64> {
    with_transaction!(tx, |conn| Ok(sqlx::query_scalar(BUMP)
        .fetch_one(&mut **conn)
        .await?))
}

pub(crate) async fn place_between(
    tx: &mut Transaction<'_>,
    chat: i64,
    anchor: i64,
    after: bool,
) -> anyhow::Result<bool> {
    let visible: i64 = sqlx::query_scalar(concat!(
        "select count(*) from chats c where c.id in ($1, $2) and ",
        not_a_worker_chat!()
    ))
    .bind(chat)
    .bind(anchor)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if visible != 2 {
        return Ok(false);
    }

    let unranked: bool = sqlx::query_scalar(concat!(
        "select exists(select 1 from chats c where ",
        not_a_worker_chat!(),
        " and not exists(select 1 from chat_sidebar_order o where o.chat_id=c.id))"
    ))
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if unranked {
        // Preserve the order of both unranked buckets before shifting any rows.
        sqlx::query(MATERIALIZE_ORDER)
            .execute(&mut **tx.transaction_mut())
            .await?;
        refresh_max_chat_id(tx).await?;
    }

    let (from, anchor_position): (i64, i64) = sqlx::query_as(
        "select src.position, dst.position
         from chat_sidebar_order src join chat_sidebar_order dst on dst.chat_id=$2
         where src.chat_id=$1",
    )
    .bind(chat)
    .bind(anchor)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    let to = anchor_position + i64::from(after) - i64::from(from < anchor_position);
    if to != from {
        let changed: Vec<i64> = sqlx::query_scalar(
            "update chat_sidebar_order
             set position=case when chat_id=$1 then $3 when $3>$2 then position-1 else position+1 end
             where position between min($2,$3) and max($2,$3) returning chat_id",
        )
        .bind(chat)
        .bind(from)
        .bind(to)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
        publish_chat_changes(tx, &changed).await?;
    } else {
        publish_chat_changes(tx, &[chat, anchor]).await?;
    }
    Ok(true)
}

/// Read one sidebar page and confirm the cursor's revision still matches and
/// did not move across the read. `None` means the client's ordering snapshot is
/// stale.
const PROJECT_COUNT: &str = concat!(
    "select count(*) from chats c where c.project_id=$1 and ",
    not_a_worker_chat!(),
    " and ",
    chat_visible_to!("c.id", "c.project_id", "$2")
);

pub async fn page_rows(
    database: &Database,
    group: i64,
    needle: &str,
    cursor_id: i64,
    cursor_bucket: i64,
    cursor_position: i64,
    cursor_updated_at: &str,
    cursor_revision: Option<i64>,
    principal_id: &str,
    limit: i64,
) -> anyhow::Result<Option<(Vec<PageRow>, i64, Option<u64>)>> {
    macro_rules! fetch {
        ($pool:expr) => {{
            let before: i64 = sqlx::query_scalar(VERSION).fetch_one($pool).await?;
            if cursor_revision.is_some_and(|revision| revision != before) {
                None
            } else {
                let rows: Vec<PageRow> = sqlx::query_as(PAGE_SQL)
                    .bind(group)
                    .bind(needle)
                    .bind(cursor_id)
                    .bind(cursor_bucket)
                    .bind(cursor_position)
                    .bind(cursor_updated_at)
                    .bind(principal_id)
                    .bind(limit)
                    .fetch_all($pool)
                    .await?;
                let project_count = if group > 0 && needle == "%%" {
                    let count: i64 = sqlx::query_scalar(PROJECT_COUNT)
                        .bind(group)
                        .bind(principal_id)
                        .fetch_one($pool)
                        .await?;
                    Some(u64::try_from(count)?)
                } else {
                    None
                };
                let after: i64 = sqlx::query_scalar(VERSION).fetch_one($pool).await?;
                if before != after {
                    None
                } else {
                    Some((rows, before, project_count))
                }
            }
        }};
    }
    Ok({
        let pool = database.pool();
        fetch!(pool)
    })
}

/// What the writer could confirm about the requested project change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveChat {
    Moved,
    Changed,
    HasAttachments,
}

/// Compare membership and check the target before inspecting attachments.
pub async fn move_chat(
    tx: &mut Transaction<'_>,
    chat_id: i64,
    project_id: Option<i64>,
    expected_project_id: Option<i64>,
    principal_id: &str,
) -> anyhow::Result<MoveChat> {
    let matches: bool = sqlx::query_scalar(
        "select exists(select 1 from chats where id=$2 and project_id is $3
        and ($1 is null or exists(select 1 from projects p
            left join project_owners o on o.project_id=p.id
            where p.id=$1 and (o.principal_id is null or o.principal_id=$4))))",
    )
    .bind(project_id)
    .bind(chat_id)
    .bind(expected_project_id)
    .bind(principal_id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if !matches {
        return Ok(MoveChat::Changed);
    }
    if project_id != expected_project_id
        && super::super::attachments::chat_has_attachments_in(tx, chat_id).await?
    {
        return Ok(MoveChat::HasAttachments);
    }
    publish_chat_change(tx, chat_id).await?;
    sqlx::query("update chats set project_id=$1 where id=$2")
        .bind(project_id)
        .bind(chat_id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    if project_id != expected_project_id {
        super::super::runs::chat_admission::save_worktree(tx, chat_id, None).await?;
    }
    publish_chat_change(tx, chat_id).await?;
    Ok(MoveChat::Moved)
}
