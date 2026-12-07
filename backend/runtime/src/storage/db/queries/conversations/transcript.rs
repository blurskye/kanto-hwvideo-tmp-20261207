//! Transcript read models: paged message projections, content slices and the
//! stored presentation payloads. Authorization and display decisions stay with
//! `crate::conversations::transcript`.

use crate::storage::db::Database;
use kanto_contracts::conversations::transcript::MAX_PRESENTATION_CHARS;

/// SQL predicate for readable messages; the outer message table is named `messages`.
macro_rules! readable_message {
    () => {
        "(role in ('user','assistant','thinking','tool','error','prompt_reminder') or
            (role='runtime_injection' and tool_title in ('Compaction · Harness','Compaction · Native')))
         and not exists(select 1 from run_retry_receipts retry
             join agent_runs next on next.id=retry.run_id
             join agent_runs source on source.id=retry.source_run_id
             where retry.chat_id=messages.chat_id
             and messages.id in (next.user_turn_message_id, source.terminal_message_id))"
    };
}

pub(super) use readable_message;

// Use the same stored visibility in the transcript, sidebar search and export.
macro_rules! public_text_role {
    () => {
        "messages.role in ('user','assistant','thinking','tool','error')"
    };
}

macro_rules! not_hidden_retry {
    () => {
        "not exists(select 1 from run_retry_receipts retry
            join agent_runs next on next.id=retry.run_id
            join agent_runs source on source.id=retry.source_run_id
            where retry.chat_id=messages.chat_id
            and messages.id in (next.user_turn_message_id, source.terminal_message_id))"
    };
}
pub(crate) use {not_hidden_retry, public_text_role};

/// Matches rows visible in the transcript. Use with the outer table named `messages`.
macro_rules! visible_message {
    () => {
        "(messages.role in ('user','assistant','thinking','tool','error','prompt_reminder') or (messages.role='runtime_injection' and messages.tool_title in ('Compaction · Harness','Compaction · Native','Compaction summary'))) and not exists(select 1 from run_retry_receipts retry
            join agent_runs next on next.id=retry.run_id
            join agent_runs source on source.id=retry.source_run_id
            where retry.chat_id=messages.chat_id
            and messages.id in (next.user_turn_message_id, source.terminal_message_id))"
    };
}
pub(super) use visible_message;

/// A transcript row without any native provider payload.
pub type PageRow = (
    i64,
    i64,
    String,
    String,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    i64,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
    Option<i64>,
);

pub async fn page_rows(
    database: &Database,
    chat_id: i64,
    before: i64,
    through: i64,
    limit: i64,
) -> anyhow::Result<Vec<PageRow>> {
    // Normal text is sliced in SQLite. Its TEXT functions stop at NUL, so
    // those messages are counted and sliced with Rust's Unicode scalar rules.
    // Provider payloads never leave this query.
    macro_rules! projection {
        ($id:literal) => {
            concat!(
                "select id, chat_id, case when role='runtime_injection' then 'compaction' else role end, case when role='runtime_injection' then '' when instr(content,char(0))>0 then content else substr(content,1,4096) end, case when role='runtime_injection' then 0 when instr(content,char(0))>0 then -1 else cast(length(content) as bigint) end, substr(tool_name,1,256), substr(tool_title,1,512), substr(tool_target,1,1024), tool_success, case when role='prompt_reminder' then reminder_prompt_names when role!='runtime_injection' and length(tool_presentation_json)<=16384 then tool_presentation_json else null end, case when role='runtime_injection' then 0 else cast(coalesce(length(tool_presentation_json),0) as bigint) end, ",
                $id,
                ", case when role='user' then attachments_json else null end, bot_id, steered, unixepoch(created_at) from messages where chat_id=$1 and id<$2 and id<=$3 and ",
                readable_message!(),
                " order by id desc limit $4"
            )
        };
    }
    macro_rules! read {
        ($pool:expr, $sql:expr) => {
            sqlx::query_as::<_, PageRow>($sql)
                .bind(chat_id)
                .bind(before)
                .bind(through)
                .bind(limit)
                .fetch_all($pool)
                .await?
        };
    }
    Ok({
        let pool = database.pool();
        let mut rows = read!(pool, projection!("case when role='tool' and json_valid(provider_payload_json) then case when json_type(provider_payload_json,'$.tool_call_id')='text' then substr(json_extract(provider_payload_json,'$.tool_call_id'),1,256) end end"));
        for row in &mut rows {
            slice_nul_text(&mut row.3, &mut row.4, 0);
        }
        rows
    })
}

/// Exact links only. Membership, matching text and the current bot settings are
/// not proof that a bot or schedule authored old input.
pub(crate) async fn input_senders(
    database: &Database,
    chat: i64,
    first: i64,
    last: i64,
    principal: &str,
) -> anyhow::Result<
    std::collections::HashMap<i64, kanto_contracts::conversations::transcript::MessageSender>,
> {
    use kanto_contracts::conversations::transcript::MessageSender;
    let rows: Vec<(i64, bool, bool, Option<String>, Option<String>)> = sqlx::query_as(
        "select m.id, json_type(r.request_json,'$.connector_delegation') is 'object',
                r.parent_run_id is not null,
                json_extract(parent.request_json,'$.bot_id'), o.schedule_id
          from messages m
          join agent_runs r on r.rowid=coalesce(
            (select exact.rowid from agent_runs exact where exact.id=m.run_id and exact.chat_id=m.chat_id),
            (select min(candidate.rowid) from agent_runs candidate
             where candidate.chat_id=m.chat_id and candidate.user_turn_message_id=m.id))
          left join agent_runs parent on parent.id=r.parent_run_id and parent.chat_id<>r.chat_id
            and json_valid(parent.request_json) and json_extract(parent.request_json,'$.execution_principal')=$4
          left join schedule_effect_authority_captures c on c.run_id=r.id and c.principal_id=$4
          left join prompt_schedule_occurrences o on o.id=c.occurrence_id and o.principal_id=c.principal_id
          where m.chat_id=$1 and m.role='user' and m.id between $2 and $3
          and json_valid(r.request_json)"
    ).bind(chat).bind(first).bind(last).bind(principal).fetch_all(database.pool()).await?;
    Ok(rows
        .into_iter()
        .map(|(id, connector, child, bot, schedule)| {
            let sender = if let Some(schedule_id) = schedule {
                MessageSender::Schedule { schedule_id }
            } else if connector {
                MessageSender::Connector
            } else if let Some(bot_id) = bot {
                MessageSender::Bot { bot_id }
            } else if child {
                MessageSender::Agent
            } else {
                MessageSender::Person
            };
            (id, sender)
        })
        .collect())
}

// Use the first run, not the first bot run. Joining later is not starting a chat.
macro_rules! starter_join {
    () => {
        "join agent_runs opening on opening.rowid=(select min(rowid) from agent_runs where chat_id=c.id)
         join agent_runs parent on parent.id=opening.parent_run_id and parent.chat_id<>c.id
         and json_extract(case when json_valid(opening.request_json) then opening.request_json end,'$.project_resume_chat') is null
         and json_extract(case when json_valid(parent.request_json) then parent.request_json end,'$.execution_principal')=$2
         and json_type(case when json_valid(parent.request_json) then parent.request_json end,'$.bot_id')='text'"
    };
}

pub(crate) async fn bot_started_chats(
    database: &Database,
    principal: &str,
    bot: &str,
    before: i64,
) -> anyhow::Result<kanto_contracts::bots::BotStartedChats> {
    use super::sidebar::chat_visible_to;
    use kanto_contracts::bots::{BotStartedChat, BotStartedChats, BOT_STARTED_CHAT_PAGE_SIZE};
    let mut rows: Vec<(i64, String, Option<i64>, String)> = sqlx::query_as(concat!(
        "select c.id,substr(c.title,1,256),c.project_id,c.updated_at from chats c ",
        starter_join!(),
        " where c.id<$3 and json_extract(case when json_valid(parent.request_json) then parent.request_json end,'$.bot_id')=$1
          and exists(select 1 from bots b join users u on u.id=b.principal_id
                     where b.id=$1 and b.principal_id=$2 and u.enabled=true and u.role='admin')
          and ",
        chat_visible_to!("c.id", "c.project_id", "$2"),
        " order by c.id desc limit $4",
    ))
    .bind(bot)
    .bind(principal)
    .bind(before)
    .bind(BOT_STARTED_CHAT_PAGE_SIZE as i64 + 1)
    .fetch_all(database.pool())
    .await?;
    let more = rows.len() > BOT_STARTED_CHAT_PAGE_SIZE;
    rows.truncate(BOT_STARTED_CHAT_PAGE_SIZE);
    let next_before = more.then(|| rows.last().expect("nonempty page").0);
    let ids: Vec<i64> = rows.iter().map(|row| row.0).collect();
    let mut running = super::sidebar::going(database, &ids).await?;
    let chats = rows
        .into_iter()
        .map(|(chat_id, title, project_id, updated_at)| {
            let going = running.remove(&chat_id).unwrap_or_default();
            BotStartedChat {
                chat_id,
                title,
                project_id,
                updated_at,
                running_since: going.since,
                queued: going.queued,
            }
        })
        .collect();
    Ok(BotStartedChats { chats, next_before })
}

pub(crate) async fn bot_starter(
    database: &Database,
    chat: i64,
    principal: &str,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar::<_, Option<String>>(concat!(
        "select json_extract(case when json_valid(parent.request_json) then parent.request_json end,'$.bot_id') from chats c ",
        starter_join!(),
        " where c.id=$1",
    ))
    .bind(chat)
    .bind(principal)
    .fetch_optional(database.pool())
    .await?
    .flatten())
}

pub(crate) async fn bot_starters(
    database: &Database,
    ids: &[i64],
    principal: Option<&str>,
) -> anyhow::Result<std::collections::HashMap<i64, String>> {
    let Some(principal) = principal.filter(|_| !ids.is_empty()) else {
        return Ok(Default::default());
    };
    let rows: Vec<(i64, String)> = sqlx::query_as(concat!(
        "select c.id,json_extract(case when json_valid(parent.request_json) then parent.request_json end,'$.bot_id') from json_each($1) requested join chats c on c.id=requested.value ",
        starter_join!(),
    ))
    .bind(serde_json::to_string(ids)?)
    .bind(principal)
    .fetch_all(database.pool())
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn content_slice(
    database: &Database,
    chat_id: i64,
    message_id: i64,
    offset: i32,
) -> anyhow::Result<Option<(String, i64)>> {
    let sql = "select case when instr(content,char(0))>0 then content else substr(content,$3,4096) end,case when instr(content,char(0))>0 then -1 else cast(length(content) as bigint) end from messages where chat_id=$1 and id=$2 and role in ('user','assistant','thinking','tool','error','prompt_reminder')";
    let mut row = sqlx::query_as::<_, (String, i64)>(sql)
        .bind(chat_id)
        .bind(message_id)
        .bind(offset)
        .fetch_optional(database.pool())
        .await?;
    if let Some((text, total)) = &mut row {
        slice_nul_text(text, total, offset.saturating_sub(1) as usize);
    }
    Ok(row)
}

// A negative SQL count marks a full NUL-bearing value, not an already sliced page.
fn slice_nul_text(text: &mut String, total: &mut i64, offset: usize) {
    if *total < 0 {
        *total = text.chars().count() as i64;
        *text = text.chars().skip(offset).take(4096).collect();
    }
}

/// Stored presentation before optional read-time syntax metadata.
pub async fn presentation_json(
    database: &Database,
    chat: i64,
    message: i64,
) -> anyhow::Result<Option<String>> {
    // Tool execution already bounds previews to 256 KiB. Escaped JSON has a
    // separate cap; larger records remain available as paginated textual output.
    let sql = "select tool_presentation_json from messages where chat_id=$1 and id=$2 and role='tool' and length(tool_presentation_json)<=$3";
    macro_rules! read {
        ($pool:expr) => {
            sqlx::query_scalar::<_, Option<String>>(sql)
                .bind(chat)
                .bind(message)
                .bind(MAX_PRESENTATION_CHARS as i64)
                .fetch_optional($pool)
                .await?
                .flatten()
        };
    }
    Ok({
        let pool = database.pool();
        read!(pool)
    })
}
