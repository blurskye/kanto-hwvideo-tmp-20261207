//! Message rows and the read models built directly on them: full chat load,
//! append with the chat touch, runtime tail payload, usage currency and the
//! paged projections used by inspection/transcript callers.

use crate::conversations::StoredMessage;
use crate::storage::db::Database;

type MessageRow = (
    i64,
    i64,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<i64>,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
    bool,
);

pub async fn load_chat(database: &Database, chat_id: i64) -> anyhow::Result<Vec<StoredMessage>> {
    let query = "select id, chat_id, role, content, tool_name, tool_title, tool_target, tool_success, provider_payload_json, tool_presentation_json, attachments_json, bot_id, steered from messages where chat_id = $1 order by id";
    let rows = sqlx::query_as(query)
        .bind(chat_id)
        .fetch_all(database.pool())
        .await?;
    decode_messages(rows)
}

pub(crate) async fn latest_runtime_baseline(
    database: &Database,
    chat: i64,
    bot: Option<&str>,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar("select provider_payload_json from messages where chat_id=$1 and bot_id is $2 and role='runtime_context' and case when json_valid(provider_payload_json) then coalesce(json_extract(provider_payload_json,'$.inspection_only'),0)=0 else true end order by id desc limit 1")
        .bind(chat).bind(bot).fetch_optional(database.pool()).await?.flatten())
}

#[cfg(unix)]
pub(crate) async fn latest_instruction_files(
    database: &Database,
    chat: i64,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar("select content from messages where chat_id=$1 and role='tool' and tool_name=$2 order by id desc limit 1")
        .bind(chat)
        .bind(crate::instructions::TOOL_NAME)
        .fetch_optional(database.pool())
        .await?)
}

/// Images in the effective replay window, without loading any native history.
#[cfg(unix)]
pub(crate) async fn session_images(
    database: &Database,
    chat: i64,
    native: bool,
    bot: Option<&str>,
    byte_limit: usize,
) -> anyhow::Result<Vec<kanto_contracts::providers::wire::ChatContentPart>> {
    use futures_util::TryStreamExt as _;

    let mut rows = sqlx::query_scalar::<_, Option<String>>(
        "with checkpoint(id) as (
             select coalesce(max(id),0) from messages
             where chat_id=$1 and role='runtime_compaction' and provider_payload_json is not null
             and ($2 or coalesce(json_extract(provider_payload_json,'$.mode'),'harness')<>'native')
         )
         select case when length(cast(part.value as blob))<$4 then part.value end
         from messages m
         cross join json_each(case
             when not json_valid(m.provider_payload_json) then '[]'
             when m.role='runtime_compaction' then json_extract(m.provider_payload_json,'$.messages')
             else json_array(json_object('content_parts',json_extract(m.provider_payload_json,'$.content_parts')))
         end) msg
         cross join json_each(msg.value,'$.content_parts') part
         where m.chat_id=$1 and m.id>=(select id from checkpoint)
           and (m.role='provider_context' or m.id=(select id from checkpoint))
           and ($3 is null or m.bot_id is null or m.bot_id=$3)
           and json_extract(part.value,'$.type') in ('image','image_url')
         order by m.id,msg.key,part.key",
    )
    .bind(chat)
    .bind(native)
    .bind(bot)
    .bind(i64::try_from(byte_limit)?)
    .fetch(database.pool());
    let mut images = Vec::new();
    let mut remaining = byte_limit;
    while let Some(raw) = rows.try_next().await? {
        let raw = raw
            .ok_or_else(|| anyhow::anyhow!("Engine frame exceeds its bound; nothing was sent."))?;
        remaining = remaining
            .checked_sub(raw.len())
            .ok_or_else(|| anyhow::anyhow!("Engine frame exceeds its bound; nothing was sent."))?;
        images.push(serde_json::from_str(&raw)?);
    }
    Ok(images)
}

pub(crate) async fn latest_public_message(database: &Database, chat: i64) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar("select coalesce(max(id),0) from messages where chat_id=$1 and role in ('user','assistant','thinking','tool')")
        .bind(chat).fetch_one(database.pool()).await?)
}

pub(crate) async fn attachment_context_payload(
    database: &Database,
    chat: i64,
    content: &str,
    call: Option<&str>,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar("select provider_payload_json from messages where chat_id=$1 and json_valid(provider_payload_json) and json_extract(provider_payload_json,'$.content')=$2 and json_extract(provider_payload_json,'$.tool_call_id') is $3 and instr(provider_payload_json,'attachment://')>0 order by id desc limit 1")
        .bind(chat).bind(content).bind(call).fetch_optional(database.pool()).await?)
}

async fn effective_checkpoint<'e>(
    executor: impl sqlx::SqliteExecutor<'e>,
    chat: i64,
    bot: Option<&str>,
    native: bool,
) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar("select coalesce(max(id),0) from messages m where chat_id=$1 and bot_id is $2 and role='runtime_compaction' and provider_payload_json is not null and (m.bot_id is not null or (case when json_valid(m.provider_payload_json) then json_extract(m.provider_payload_json,'$.botless') end)=1 or not exists(select 1 from messages b where b.chat_id=m.chat_id and b.id<=m.id and b.bot_id is not null)) and case when json_valid(provider_payload_json) then coalesce(json_extract(provider_payload_json,'$.inspection_only'),0)=0 else true end and ($3 or case when json_valid(provider_payload_json) then coalesce(json_extract(provider_payload_json,'$.mode'),'harness')<>'native' else true end)")
        .bind(chat).bind(bot).bind(native).fetch_one(executor).await?)
}

/// Reconstruct inference from the latest usable checkpoint, not its archived
/// prefix. Skip inspection-only rows and skip native checkpoints for a harness
/// rebuild. Full history remains available through load_chat and pagination.
pub(crate) async fn load_context(
    database: &Database,
    chat_id: i64,
    bot: Option<&str>,
    native: bool,
) -> anyhow::Result<(Vec<StoredMessage>, bool, bool)> {
    let mut tx = database.transaction().await?;
    let start = effective_checkpoint(&mut **tx.transaction_mut(), chat_id, bot, native).await?;
    let has_captures = sqlx::query_scalar(
        "select exists(select 1 from messages where chat_id=$1 and role='runtime_injection')",
    )
    .bind(chat_id)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    let skipped_native = !native && sqlx::query_scalar::<_, bool>(
        "select exists(select 1 from messages where chat_id=$1 and id>=$2 and bot_id is $3 and role='runtime_compaction' and case when json_valid(provider_payload_json) then json_extract(provider_payload_json,'$.mode')='native' and coalesce(json_extract(provider_payload_json,'$.inspection_only'),0)=0 else false end)",
    ).bind(chat_id).bind(start).bind(bot).fetch_one(&mut **tx.transaction_mut()).await?;
    let rows = sqlx::query_as(
        "select id, chat_id, role, content, tool_name, tool_title, tool_target, tool_success, provider_payload_json, tool_presentation_json, attachments_json, bot_id, steered from messages where chat_id=$1 and (id >= $2 or id=(select max(id) from messages where chat_id=$1 and role='tool' and tool_name=$3)) and (role not in ('runtime_compaction','runtime_context') or (bot_id is $4 and case when json_valid(provider_payload_json) then coalesce(json_extract(provider_payload_json,'$.inspection_only'),0)=0 else true end)) and ($5 or role<>'runtime_compaction' or case when json_valid(provider_payload_json) then coalesce(json_extract(provider_payload_json,'$.mode'),'harness')<>'native' else true end) and not exists(select 1 from unsent_messages u where u.message_id=messages.id) order by id"
    ).bind(chat_id).bind(start).bind(crate::instructions::TOOL_NAME).bind(bot).bind(native).fetch_all(&mut **tx.transaction_mut()).await?;
    Ok((decode_messages(rows)?, has_captures, skipped_native))
}

/// Attachment IDs in the effective replay window, without reading transcript bodies.
pub(crate) async fn context_attachment_ids(
    database: &Database,
    chat: i64,
    bot: Option<&str>,
    native: bool,
) -> anyhow::Result<Vec<(i64, String)>> {
    let mut tx = database.transaction().await?;
    let start = effective_checkpoint(&mut **tx.transaction_mut(), chat, bot, native).await?;
    // A checkpoint holds an array of messages; for ordinary rows, use one
    // placeholder to visit the payload's parts without copying the payload.
    Ok(sqlx::query_as(
        "with instructions(id) as (
             select max(id) from messages where chat_id=$1 and role='tool' and tool_name=$3
         )
         select source,attachment_id from (
             select m.id,0 as source,0 as message_index,a.key as part_index,
                    json_extract(a.value,'$.id') as attachment_id
             from messages m cross join json_each(m.attachments_json) a
             where m.chat_id=$1 and ($5 is null or m.bot_id is null or m.bot_id=$5) and m.attachments_json is not null
               and (m.id>=$2 or m.id=(select id from instructions))
             union all
             select m.id,1,msg.key,part.key,
                    substr(json_extract(part.value,'$.url'),length($4)+1)
             from messages m
             cross join json_each(case
                 when m.role='runtime_compaction' then json_extract(m.provider_payload_json,'$.messages')
                 when json_valid(m.provider_payload_json) then '[null]'
                 else '[]'
             end) msg
             cross join json_each(case
                 when m.role='runtime_compaction' then msg.value
                 else m.provider_payload_json
             end,'$.content_parts') part
             where m.chat_id=$1 and ($5 is null or m.bot_id is null or m.bot_id=$5) and (m.role != 'runtime_compaction' or m.id=$2) and m.provider_payload_json is not null
               and (m.id>=$2 or m.id=(select id from instructions))
               and case when part.type='object' then json_extract(part.value,'$.type') end='image_url'
               and case when part.type='object' then substr(json_extract(part.value,'$.url'),1,length($4)) end=$4
         ) where attachment_id is not null order by id,source,message_index,part_index",
    )
    .bind(chat)
    .bind(start)
    .bind(crate::instructions::TOOL_NAME)
    .bind("attachment://")
    .bind(bot)
    .fetch_all(&mut **tx.transaction_mut())
    .await?)
}

/// Check one replay payload at a time in the same writer that admits the turn.
/// Another bot's private provider state is not part of this bot's replay.
pub(crate) async fn check_replay_payloads_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    chat: i64,
    bot: Option<&str>,
    native: bool,
    mut check: impl FnMut(&str, &str) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    use futures_util::TryStreamExt as _;

    let start = effective_checkpoint(&mut **tx.transaction_mut(), chat, bot, native).await?;
    let mut rows = sqlx::query_as::<_, (String, String)>("select role,provider_payload_json from messages where chat_id=$1 and provider_payload_json is not null and ((role='runtime_compaction' and id=$3) or (role in ('assistant','tool','provider_context') and ($2 is null or bot_id is null or bot_id=$2) and id>$3)) order by id")
        .bind(chat)
        .bind(bot)
        .bind(start)
        .fetch(&mut **tx.transaction_mut());
    while let Some((role, raw)) = rows.try_next().await? {
        check(&role, &raw)?;
    }
    Ok(())
}

fn decode_messages(rows: Vec<MessageRow>) -> anyhow::Result<Vec<StoredMessage>> {
    Ok(rows
        .into_iter()
        .map(
            |(
                id,
                chat_id,
                role,
                content,
                tool_name,
                tool_title,
                tool_target,
                tool_success,
                provider_payload_json,
                tool_presentation_json,
                attachments_json,
                bot_id,
                steered,
            )|
             -> anyhow::Result<StoredMessage> {
                Ok(StoredMessage {
                    steered,
                    attachments: attachments_json
                        .as_deref()
                        .map(serde_json::from_str)
                        .transpose()?
                        .unwrap_or_default(),
                    id,
                    chat_id,
                    role,
                    content,
                    tool_name,
                    tool_title,
                    tool_target,
                    tool_success: tool_success.map(|value| value != 0),
                    provider_payload_json,
                    tool_presentation_json,
                    bot_id,
                })
            },
        )
        .collect::<anyhow::Result<Vec<_>>>()?)
}

pub async fn save_message(database: &Database, message: &StoredMessage) -> anyhow::Result<i64> {
    let mut transaction = database.write_transaction().await?;
    let id = save_message_in(&mut transaction, message).await?;
    transaction.commit().await?;
    Ok(id)
}

/// Existing canonical append and chat touch, inside its caller's SAME writer.
/// No own commit, provenance decision, admission or alternate transcript.
pub(crate) async fn save_message_in(
    transaction: &mut crate::storage::db::Transaction<'_>,
    message: &StoredMessage,
) -> anyhow::Result<i64> {
    let mut clean_capture;
    let message = if message.role == "runtime_injection" {
        let scrub = crate::credentials::scrub::Scrubber::load_in(transaction).await?;
        clean_capture = message.clone();
        clean_capture.content = scrub.redact_output(&clean_capture.content);
        clean_capture.tool_title = clean_capture
            .tool_title
            .as_deref()
            .map(|s| scrub.redact_output(s));
        clean_capture.tool_target = clean_capture
            .tool_target
            .as_deref()
            .map(|s| scrub.redact_output(s));
        &clean_capture
    } else {
        message
    };
    let query = "insert into messages (chat_id, role, content, tool_name, tool_title, tool_target, tool_success, provider_payload_json, tool_presentation_json, attachments_json, bot_id, steered) values ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12)";
    let attachments = (!message.attachments.is_empty())
        .then(|| serde_json::to_string(&message.attachments))
        .transpose()?;
    let id = sqlx::query(query)
        .bind(message.chat_id)
        .bind(&message.role)
        .bind(&message.content)
        .bind(&message.tool_name)
        .bind(&message.tool_title)
        .bind(&message.tool_target)
        .bind(message.tool_success.map(i64::from))
        .bind(&message.provider_payload_json)
        .bind(&message.tool_presentation_json)
        .bind(&attachments)
        .bind(&message.bot_id)
        .bind(message.steered)
        .execute(&mut **transaction.transaction_mut())
        .await?
        .last_insert_rowid();
    sqlx::query("update chats set updated_at=current_timestamp where id=$1")
        .bind(message.chat_id)
        .execute(&mut **transaction.transaction_mut())
        .await?;
    super::sidebar::publish_chat_change(transaction, message.chat_id).await?;
    Ok(id)
}

pub(crate) async fn save_reminder_in(
    tx: &mut crate::storage::db::Transaction<'_>,
    message: &StoredMessage,
    names: &[String],
) -> anyhow::Result<()> {
    let id = save_message_in(tx, message).await?;
    if !names.is_empty() {
        sqlx::query(
            "update messages set reminder_prompt_names=$1 where id=$2 and role='prompt_reminder'",
        )
        .bind(serde_json::to_string(names)?)
        .bind(id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::queries::{conversations, identity, runs};
    use kanto_contracts::events::{AppEvent, ChangeDomain};

    #[tokio::test]
    async fn sidebar_publishes_completed_messages_not_streamed_deltas() {
        let db = Database::connect("sqlite::memory:").await.unwrap();
        crate::storage::db::migrations::canonical::migrate(&db)
            .await
            .unwrap();
        identity::create_local_owner(&db, "owner", "owner", 1)
            .await
            .unwrap();
        let chat = conversations::create_chat(&db, "Chat").await.unwrap();
        runs::fixture::insert_agent_run(&db, "run", chat, "{}")
            .await
            .unwrap();
        let mut events = db.signals().subscribe();
        for text in ["One", " two"] {
            let delta = kanto_contracts::runs::AgentEvent::AssistantDelta { text: text.into() };
            runs::append_agent_event(&db, "run", &serde_json::to_string(&delta).unwrap())
                .await
                .unwrap();
            assert!(events.try_recv().is_err());
        }
        runs::reasoning::persist_answer_segment(&db, "run", "One two", None)
            .await
            .unwrap();
        let event = events.try_recv().unwrap();
        assert_eq!(event.principal, "owner");
        assert_eq!(
            event.event,
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar
            }
        );
        assert!(events.try_recv().is_err());
        assert_eq!(load_chat(&db, chat).await.unwrap().len(), 1);
    }
}

/// Correlate a run's input without attributing it to the bot that will answer.
pub(crate) async fn link_run_input(
    tx: &mut crate::storage::db::Transaction<'_>,
    message: i64,
    run: &str,
) -> anyhow::Result<()> {
    let result = sqlx::query(
        "update messages set run_id=$2 where id=$1 and role='user' and run_id is null
         and chat_id=(select chat_id from agent_runs where id=$2)",
    )
    .bind(message)
    .bind(run)
    .execute(&mut **tx.transaction_mut())
    .await?;
    anyhow::ensure!(
        result.rows_affected() == 1,
        "Run input changed before attribution."
    );
    Ok(())
}

/// Attribute a newly written row to its run and, when present, its bot.
pub(crate) async fn attribute_to_run(
    transaction: &mut crate::storage::db::Transaction<'_>,
    message_id: i64,
    run_id: &str,
) -> anyhow::Result<()> {
    sqlx::query("update messages set run_id=$2,bot_id=(select json_extract(request_json,'$.bot_id') from agent_runs where id=$2) where id=$1")
        .bind(message_id)
        .bind(run_id)
        .execute(&mut **transaction.transaction_mut())
        .await?;
    Ok(())
}

/// Last stored runtime tail payload for a chat/agent/path/directory triple.
pub async fn runtime_tail_payload(
    database: &Database,
    chat_id: i64,
    agent: &str,
    path: &str,
    directory: Option<&String>,
) -> anyhow::Result<Option<String>> {
    let query = "select substr(provider_payload_json,1,524289) from messages where chat_id=$1 and role='runtime_tail' and json_extract(provider_payload_json,'$.agent')=$2 and json_extract(provider_payload_json,'$.path')=$3 and json_extract(provider_payload_json,'$.directory')=$4 order by id desc limit 1";
    {
        let pool = database.pool();
        Ok(sqlx::query_scalar(query)
            .bind(chat_id)
            .bind(agent)
            .bind(path)
            .bind(directory)
            .fetch_optional(pool)
            .await?)
    }
}

/// Whether the newest answer is at least as new as the newest compaction row.
pub async fn usage_is_current(database: &Database, chat_id: i64) -> anyhow::Result<bool> {
    let query = "select coalesce((select max(id) from messages where chat_id=$1 and role='assistant'),0) >= coalesce((select max(id) from messages where chat_id=$1 and role='runtime_compaction' and provider_payload_json is not null),0)";
    {
        let pool = database.pool();
        Ok(sqlx::query_scalar(query)
            .bind(chat_id)
            .fetch_one(pool)
            .await?)
    }
}
