//! One-time upgrade of replay rows written before checkpoints and bundles were scoped.
use super::bookkeeping;
use crate::extensions::bindings::{instruction_context, CapturedInstructionBundle};
use crate::storage::db::Database;
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) const VERSION: i64 = 71117701;

pub(super) async fn migrate(database: &Database) -> anyhow::Result<()> {
    if bookkeeping::applied(database, VERSION).await? {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    // A current single-bot membership is not enough if a different bot (or a
    // botless run) also left history in this chat.
    sqlx::query(
        "with single_bot as (
            select chat_id, min(bot_id) as bot_id from chat_bots
            group by chat_id having count(*) = 1
         )
         update messages as m
         set bot_id = single_bot.bot_id
         from single_bot
         where m.chat_id = single_bot.chat_id and m.bot_id is null
           and m.role in ('runtime_context', 'runtime_compaction')
           and not exists (
               select 1 from messages as other
               where other.chat_id = m.chat_id and other.bot_id is not null
                 and other.bot_id <> single_bot.bot_id
           )
           and not exists (
               select 1 from agent_runs as r where r.chat_id = m.chat_id
                 and case when json_valid(r.request_json)
                     then json_extract(r.request_json, '$.bot_id') is not single_bot.bot_id
                     else true end
           )",
    )
    .execute(&mut **tx.transaction_mut())
    .await?;

    // Forks copy baseline rows, not their source runs. The full frozen block
    // is the same in either chat; a heading alone does not prove provenance.
    let captures: Vec<String> = sqlx::query_scalar(
        "select distinct json_extract(request_json, '$.instruction_bundles') from agent_runs
         where case when json_valid(request_json)
           then json_array_length(request_json, '$.instruction_bundles') > 0 else false end",
    )
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    let mut blocks = BTreeSet::new();
    for capture in captures {
        if let Ok(bundles) = serde_json::from_str::<Vec<CapturedInstructionBundle>>(&capture) {
            blocks.insert(format!("\n\n{}", instruction_context(&bundles)));
        }
    }
    let mut blocks: Vec<_> = blocks.into_iter().collect();
    blocks.sort_by_key(|block| std::cmp::Reverse(block.len()));

    let chats: Vec<i64> = sqlx::query_scalar(
        "select distinct chat_id from messages
         where role in ('runtime_context', 'runtime_compaction')
           and instr(provider_payload_json, 'Selected instruction bundle ') > 0",
    )
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    for chat in chats {
        let rows: Vec<(i64, String, String)> = sqlx::query_as(
            "select id, role, provider_payload_json from messages where chat_id=$1
             and (role = 'runtime_compaction' or (role = 'runtime_context'
                  and instr(provider_payload_json, 'Selected instruction bundle ') > 0))
             and provider_payload_json is not null order by id",
        )
        .bind(chat)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
        let mut bundled_history = false;
        for (id, role, raw) in rows {
            let Ok(mut payload) = serde_json::from_str::<Value>(&raw) else {
                continue;
            };
            if !payload.is_object() {
                continue;
            }
            if role == "runtime_context" {
                bundled_history = true;
                if !payload
                    .get_mut("context")
                    .is_some_and(|context| strip_bundle(context, &blocks))
                {
                    payload["inspection_only"] = Value::Bool(true);
                }
            } else {
                // A checkpoint can carry the old context in returned items, in
                // a summary, or in opaque state even when its baseline is clean.
                bundled_history |= raw.contains("Selected instruction bundle ");
                if !bundled_history {
                    continue;
                }
                payload["inspection_only"] = Value::Bool(true);
            }
            sqlx::query("update messages set provider_payload_json=$2 where id=$1")
                .bind(id)
                .bind(serde_json::to_string(&payload)?)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
    }

    bookkeeping::record_in(&mut tx, VERSION, "scoped_context_replay").await?;
    tx.commit().await
}

fn strip_bundle(value: &mut Value, blocks: &[String]) -> bool {
    let Some(text) = value.as_str() else {
        return false;
    };
    for block in blocks {
        // Only the inserted block starts with the join separator followed by
        // the formatter's own leading newlines. Do not remove a partial prefix.
        if let Some((prefix, suffix)) = text.rsplit_once(block.as_str()) {
            if !prefix.contains("\n\n\n\nSelected instruction bundle ")
                && !suffix.contains("\n\n\n\nSelected instruction bundle ")
                && (suffix.is_empty() || suffix.starts_with("\n\n"))
            {
                *value = Value::String(format!("{prefix}{suffix}"));
                return true;
            }
        }
    }
    false
}
