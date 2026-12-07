//! Calls retain metadata and idempotent turn identity, never PCM or credentials.
use super::bookkeeping;
use crate::storage::db::{Database, Transaction};

pub(crate) async fn migrate(database: &Database) -> anyhow::Result<()> {
    const VERSION: i64 = 71015609;
    const NAME: &str = "conversation_calls";
    const VOICE_HISTORY_VERSION: i64 = 71015610;
    const VOICE_HISTORY_NAME: &str = "conversation_voice_history";
    let mut tx = database.write_transaction().await?;
    if !applied(&mut tx, VERSION, NAME).await? {
        for statement in [
            "create table conversation_calls(id text primary key, chat_id integer not null references chats(id),principal_id text not null references users(id),view_json text not null,intent_json text not null,intent_hash text not null,origin_hash text not null,state text not null,ends_at integer not null)",
            "create table conversation_call_refusals(id text primary key,principal_id text not null references users(id),origin_hash text not null,intent_hash text,message text not null)",
            "create unique index conversation_call_chat on conversation_calls(chat_id) where state='active'",
            "create unique index conversation_call_principal on conversation_calls(principal_id) where state='active'",
            "create table conversation_voice_turns(call_id text not null references conversation_calls(id),turn integer not null,sha256 text not null,duration_ms integer not null,run_id text not null references agent_runs(id),steering integer not null,message_id integer references messages(id),steering_sequence integer,transcript text,transcription_state text not null default 'not_started',transcription_usage_json text,primary key(call_id,turn))",
        ] {
            sqlx::query(statement)
                .execute(&mut **tx.transaction_mut())
                .await?;
        }
        bookkeeping::record_in(&mut tx, VERSION, NAME).await?;
    }
    if !applied(&mut tx, VOICE_HISTORY_VERSION, VOICE_HISTORY_NAME).await? {
        // A fork keeps the call and turn in the payload, but gets a new message ID.
        // Older forks may still have the label even if ASR later filled the original.
        // Only the saved transcript belongs in provider history; keep display text.
        sqlx::query(
            "update messages as m
             set provider_payload_json=json_set(m.provider_payload_json,'$.content','')
             where m.role='user' and case when json_valid(m.provider_payload_json) then
                json_extract(m.provider_payload_json,'$.content') <> ''
                and json_extract(m.provider_payload_json,'$.content_parts[0].type')='voice_input'
                and exists (
                    select 1 from conversation_voice_turns t
                    where t.call_id=json_extract(m.provider_payload_json,'$.content_parts[0].call_id')
                      and t.turn=json_extract(m.provider_payload_json,'$.content_parts[0].turn')
                      and t.message_id is not null
                      and t.transcript is not json_extract(m.provider_payload_json,'$.content')
                )
             end",
        )
        .execute(&mut **tx.transaction_mut())
        .await?;
        bookkeeping::record_in(&mut tx, VOICE_HISTORY_VERSION, VOICE_HISTORY_NAME).await?;
    }
    tx.commit().await
}

async fn applied(tx: &mut Transaction<'_>, version: i64, expected: &str) -> anyhow::Result<bool> {
    let name: Option<String> =
        sqlx::query_scalar("select name from canonical_schema_migrations where version=$1")
            .bind(version)
            .fetch_optional(&mut **tx.transaction_mut())
            .await?;
    anyhow::ensure!(
        name.as_deref().is_none_or(|name| name == expected),
        "Call migration version belongs to another owner."
    );
    Ok(name.is_some())
}
