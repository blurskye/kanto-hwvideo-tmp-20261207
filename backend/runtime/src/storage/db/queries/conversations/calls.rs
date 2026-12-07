//! Call rows and exactly-once turn receipts. Domain owners supply authority and
//! transaction boundaries; no frame, PCM or raw original caller is stored.
use crate::{
    conversations::calls::VoiceInput,
    storage::db::{Database, Transaction},
};
use kanto_contracts::{
    conversations::calls::*,
    providers::wire::{ChatContentPart, ChatMessage, ChatRole},
};

/// Delete ended media history, retaining start identities so late retries
/// cannot reopen a call in a deleted conversation.
pub(crate) async fn delete_chat_in(tx: &mut Transaction<'_>, chat: i64) -> anyhow::Result<bool> {
    let active: bool = sqlx::query_scalar(
        "select exists(select 1 from conversation_calls where chat_id=$1 and state='active')",
    )
    .bind(chat)
    .fetch_one(&mut **tx.transaction_mut())
    .await?;
    if active {
        return Ok(false);
    }
    sqlx::query("insert into conversation_call_refusals(id,principal_id,origin_hash,intent_hash,message) select id,principal_id,origin_hash,intent_hash,'This conversation was deleted. Start a new call in another chat.' from conversation_calls where chat_id=$1")
        .bind(chat).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("delete from conversation_voice_turns where call_id in (select id from conversation_calls where chat_id=$1)")
        .bind(chat).execute(&mut **tx.transaction_mut()).await?;
    sqlx::query("delete from conversation_calls where chat_id=$1")
        .bind(chat)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(true)
}

pub(crate) async fn insert(
    tx: &mut Transaction<'_>,
    principal: &str,
    view: &CallView,
    intent: &StartCall,
    intent_hash: &str,
    origin_hash: &str,
) -> anyhow::Result<bool> {
    let busy:bool=sqlx::query_scalar("select exists(select 1 from conversation_calls where state='active' and (chat_id=$1 or principal_id=$2))").bind(view.chat_id).bind(principal).fetch_one(&mut **tx.transaction_mut()).await?;
    if busy {
        return Ok(false);
    }
    sqlx::query("insert into conversation_calls(id,chat_id,principal_id,view_json,intent_json,state,ends_at,intent_hash,origin_hash) values($1,$2,$3,$4,$5,'active',$6,$7,$8)")
        .bind(&view.id).bind(view.chat_id).bind(principal).bind(serde_json::to_string(view)?).bind(serde_json::to_string(intent)?).bind(view.ends_at).bind(intent_hash).bind(origin_hash).execute(&mut **tx.transaction_mut()).await?;
    Ok(true)
}
pub(crate) async fn require_live(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    chat: i64,
) -> anyhow::Result<()> {
    let active:bool=sqlx::query_scalar("select exists(select 1 from conversation_calls where id=$1 and principal_id=$2 and chat_id=$3 and state='active' and ends_at>$4)")
        .bind(id).bind(principal).bind(chat).bind(crate::storage::unix_timestamp()? as i64).fetch_one(&mut **tx.transaction_mut()).await?;
    anyhow::ensure!(active, "Call ended before voice admission.");
    Ok(())
}
pub(crate) async fn end(database: &Database, view: &CallView) -> anyhow::Result<()> {
    sqlx::query(
        "update conversation_calls set state=$2,view_json=$3 where id=$1 and state='active'",
    )
    .bind(&view.id)
    .bind(if view.state == CallState::Unknown {
        "unknown"
    } else {
        "ended"
    })
    .bind(serde_json::to_string(view)?)
    .execute(database.pool())
    .await?;
    Ok(())
}
pub async fn recover(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    let rows: Vec<(String, i64, String)> =
        sqlx::query_as("select id,chat_id,view_json from conversation_calls where state='active'")
            .fetch_all(&mut **tx.transaction_mut())
            .await?;
    for (id, chat, raw) in rows {
        match decode_view(&raw, &id, chat) {
            Ok(mut view) => {
                view.state = CallState::Ended;
                view.end_reason = Some(CallEndReason::RuntimeRestarted);
                sqlx::query("update conversation_calls set state='ended',view_json=$2 where id=$1")
                    .bind(&id)
                    .bind(serde_json::to_string(&view)?)
                    .execute(&mut **tx.transaction_mut())
                    .await?;
            }
            Err(_) => {
                // Keep the raw metadata and operation identity, but release
                // this row's active-call slot without trusting the saved view.
                sqlx::query("update conversation_calls set state='unknown' where id=$1")
                    .bind(&id)
                    .execute(&mut **tx.transaction_mut())
                    .await?;
            }
        }
    }
    // No retained PCM survives a restart. Accepted runs remain normal run-owner
    // recovery work; their transport refuses missing audio before new effects.
    tx.commit().await
}
fn decode_view(raw: &str, id: &str, chat: i64) -> anyhow::Result<CallView> {
    let view: CallView = serde_json::from_str(raw)?;
    anyhow::ensure!(
        view.id == id && view.chat_id == chat,
        "Saved call identity does not match its conversation."
    );
    Ok(view)
}

pub(crate) async fn active_run(
    database: &Database,
    chat: i64,
) -> anyhow::Result<Option<(String, Option<String>, String)>> {
    Ok(sqlx::query_as(concat!(
        "select r.id,json_extract(r.request_json,'$.voice_call'),r.lifecycle_status
         from agent_runs r where ",
        super::super::runs::chat_admission::active_root_in_chat!(),
        " order by r.created_at desc limit 1"
    ))
    .bind(chat)
    .fetch_optional(database.pool())
    .await?)
}
pub(crate) async fn turn_accepted(
    database: &Database,
    principal: &str,
    call: &str,
    turn: u32,
) -> anyhow::Result<bool> {
    Ok(sqlx::query_scalar("select exists(select 1 from conversation_voice_turns t join conversation_calls c on c.id=t.call_id where c.principal_id=$1 and t.call_id=$2 and t.turn=$3)")
        .bind(principal).bind(call).bind(i64::from(turn)).fetch_one(database.pool()).await?)
}

pub(crate) async fn receipt(
    database: &Database,
    principal: &str,
    call: &str,
    turn: u32,
    hash: &str,
) -> anyhow::Result<Option<VoiceTurnReceipt>> {
    let row:Option<(String,bool,String)>=sqlx::query_as("select t.run_id,t.steering,t.sha256 from conversation_voice_turns t join conversation_calls c on c.id=t.call_id where c.principal_id=$1 and t.call_id=$2 and t.turn=$3")
        .bind(principal).bind(call).bind(i64::from(turn)).fetch_optional(database.pool()).await?;
    row.map(|(run_id, steering, old)| {
        anyhow::ensure!(
            old == hash,
            "Turn number already belongs to different audio."
        );
        Ok(VoiceTurnReceipt {
            turn,
            run_id,
            steering,
        })
    })
    .transpose()
}
pub(crate) async fn accept_turn(
    tx: &mut Transaction<'_>,
    call: &str,
    input: &VoiceInput,
    run: &str,
    steering: bool,
    message: Option<i64>,
    sequence: Option<i64>,
) -> anyhow::Result<()> {
    // Applied turns from this call may still be in history. Also count this
    // run's queued steering: it will be appended after the stored answer.
    let unanswered: Vec<i64> = sqlx::query_scalar(
        "with last_answer as (
            select m.id
            from conversation_calls c
            join agent_runs r on r.id=$2
            join messages m on m.chat_id=c.chat_id
            where c.id=$1 and m.role='assistant'
              and (m.bot_id is null or json_extract(r.request_json,'$.bot_id') is null
                   or m.bot_id=json_extract(r.request_json,'$.bot_id'))
              and case when json_valid(m.provider_payload_json) then
                    json_extract(m.provider_payload_json,'$.role')='assistant'
                    and coalesce(json_array_length(m.provider_payload_json,'$.tool_calls'),0)=0
                  else m.provider_payload_json is null and trim(m.content)<>''
                  end
            order by m.id desc limit 1
        )
        select duration_ms from conversation_voice_turns
        where call_id=$1 and (
            message_id > coalesce((select id from last_answer),0)
            or (message_id is null and run_id=$2)
        )",
    )
    .bind(call)
    .bind(run)
    .fetch_all(&mut **tx.transaction_mut())
    .await?;
    crate::providers::operations::realtime::require_audio_frame_budget(
        unanswered.into_iter().chain([i64::from(input.duration_ms)]),
    )?;
    sqlx::query("insert into conversation_voice_turns(call_id,turn,sha256,duration_ms,run_id,steering,message_id,steering_sequence) values($1,$2,$3,$4,$5,$6,$7,$8)")
        .bind(call).bind(i64::from(input.turn)).bind(&input.sha256).bind(i64::from(input.duration_ms)).bind(run).bind(steering).bind(message).bind(sequence).execute(&mut **tx.transaction_mut()).await?;
    if let Some(message) = message {
        install_message(tx, call, input.turn, input.duration_ms, message).await?;
    }
    Ok(())
}
async fn install_message(
    tx: &mut Transaction<'_>,
    call: &str,
    turn: u32,
    duration_ms: u32,
    message: i64,
) -> anyhow::Result<ChatMessage> {
    // The display message has a label; provider history has text only after ASR.
    let mut value = ChatMessage::text(ChatRole::User, "");
    value.content_parts.push(ChatContentPart::VoiceInput {
        call_id: call.into(),
        turn,
        duration_ms,
    });
    sqlx::query("update messages set provider_payload_json=$2 where id=$1")
        .bind(message)
        .bind(serde_json::to_string(&value)?)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(value)
}
pub(crate) async fn apply_steering(
    tx: &mut Transaction<'_>,
    run: &str,
    sequence: i64,
    message: i64,
) -> anyhow::Result<Option<ChatMessage>> {
    let row:Option<(String,i64,i64)>=sqlx::query_as("select call_id,turn,duration_ms from conversation_voice_turns where run_id=$1 and steering_sequence=$2 and message_id is null").bind(run).bind(sequence).fetch_optional(&mut **tx.transaction_mut()).await?;
    if let Some((call, turn, duration)) = row {
        let value = install_message(
            tx,
            &call,
            u32::try_from(turn)?,
            u32::try_from(duration)?,
            message,
        )
        .await?;
        sqlx::query(
            "update conversation_voice_turns set message_id=$3 where call_id=$1 and turn=$2",
        )
        .bind(call)
        .bind(turn)
        .bind(message)
        .execute(&mut **tx.transaction_mut())
        .await?;
        Ok(Some(value))
    } else {
        Ok(None)
    }
}
pub(crate) async fn fill_transcript(
    tx: &mut Transaction<'_>,
    call: &str,
    turn: u32,
    text: &str,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        text.len() <= crate::providers::operations::realtime::MAX_TRANSCRIPT_BYTES,
        "Input transcript exceeds bound."
    );
    let message:Option<i64>=sqlx::query_scalar("update conversation_voice_turns set transcript=$3 where call_id=$1 and turn=$2 and transcript is null returning message_id").bind(call).bind(i64::from(turn)).bind(text).fetch_optional(&mut **tx.transaction_mut()).await?.flatten();
    if let Some(id) = message {
        sqlx::query("update messages set content=$2,provider_payload_json=json_set(provider_payload_json,'$.content',$2) where id=$1 and role='user'").bind(id).bind(text).execute(&mut **tx.transaction_mut()).await?;
    }
    Ok(())
}

pub(crate) async fn transcription_state(
    database: &Database,
    call: &str,
    turn: u32,
    run: &str,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select transcription_state from conversation_voice_turns where call_id=$1 and turn=$2 and run_id=$3",
    )
    .bind(call)
    .bind(i64::from(turn))
    .bind(run)
    .fetch_optional(database.pool())
    .await?)
}
pub(crate) async fn claim_transcription(
    tx: &mut Transaction<'_>,
    call: &str,
    turn: u32,
    run: &str,
) -> anyhow::Result<()> {
    let count=sqlx::query("update conversation_voice_turns set transcription_state='dispatching' where call_id=$1 and turn=$2 and run_id=$3 and transcription_state='not_started'").bind(call).bind(i64::from(turn)).bind(run).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        count == 1,
        "Transcription was already accepted; unknown input is never replayed."
    );
    Ok(())
}
pub(crate) enum TranscriptionOutcome<'a> {
    Completed(&'a serde_json::Value),
    NotSent,
    Unknown,
}

pub(crate) async fn settle_transcription(
    tx: &mut Transaction<'_>,
    call: &str,
    turn: u32,
    outcome: TranscriptionOutcome<'_>,
) -> anyhow::Result<()> {
    let (state, usage) = match outcome {
        TranscriptionOutcome::Completed(usage) => {
            ("completed", Some(serde_json::to_string(usage)?))
        }
        TranscriptionOutcome::NotSent => ("not_sent", None),
        TranscriptionOutcome::Unknown => ("unknown", None),
    };
    sqlx::query("update conversation_voice_turns set transcription_state=$3,transcription_usage_json=$4 where call_id=$1 and turn=$2 and transcription_state='dispatching'").bind(call).bind(i64::from(turn)).bind(state).bind(usage).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}

pub(crate) struct StartRecord {
    pub result: CallStart,
    pub intent_hash: Option<String>,
    pub origin_hash: String,
}
/// Both outcome tables share the acceptance writer. A foreign principal or a
/// contradictory identity is unavailable, never another opportunity to insert.
pub(crate) async fn start_record(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
) -> anyhow::Result<Option<StartRecord>> {
    type Row = (
        String,
        Option<i64>,
        Option<String>,
        Option<String>,
        Option<String>,
        String,
    );
    let rows: Vec<Row> = sqlx::query_as("select principal_id,chat_id,view_json,state,intent_hash,origin_hash from conversation_calls where id=$1 union all select principal_id,null,null,message,intent_hash,origin_hash from conversation_call_refusals where id=$1")
        .bind(id)
        .fetch_all(&mut **tx.transaction_mut())
        .await?;
    anyhow::ensure!(rows.len() <= 1, "Call operation identity is unavailable.");
    rows.into_iter()
        .next()
        .map(
            |(owner, chat, view, state_or_refusal, intent_hash, origin_hash)| {
                anyhow::ensure!(
                    owner == principal,
                    "Call operation belongs to another original caller."
                );
                let result = match (chat, view, state_or_refusal) {
                    (Some(chat), Some(raw), Some(state)) => match decode_view(&raw, id, chat) {
                        Ok(view) if state != "unknown" || view.state == CallState::Unknown => {
                            CallStart::Accepted(view)
                        }
                        // Recovery releases the active slot even if its saved view
                        // is unreadable. Do not present that row as a usable call.
                        _ if state == "unknown" => CallStart::Refused {
                            call_id: id.into(),
                            message: "This call could not be recovered. Start a new call.".into(),
                        },
                        Err(error) => return Err(error),
                        Ok(view) => CallStart::Accepted(view),
                    },
                    (_, None, Some(message)) => CallStart::Refused {
                        call_id: id.into(),
                        message,
                    },
                    _ => anyhow::bail!("Call operation outcome is unavailable."),
                };
                Ok(StartRecord {
                    result,
                    intent_hash,
                    origin_hash,
                })
            },
        )
        .transpose()
}
pub(crate) async fn refuse_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    id: &str,
    origin: &str,
    intent: Option<&str>,
    message: &str,
) -> anyhow::Result<()> {
    sqlx::query("insert into conversation_call_refusals(id,principal_id,origin_hash,intent_hash,message) values($1,$2,$3,$4,$5)").bind(id).bind(principal).bind(origin).bind(intent).bind(message).execute(&mut **tx.transaction_mut()).await?;
    Ok(())
}
/// Settles an active or unknown call as hung up by its owner. Any other state is left alone, and
/// a row that does not settle fails the request instead of reporting an ended call.
pub(crate) async fn hang_up_in(tx: &mut Transaction<'_>, view: &CallView) -> anyhow::Result<()> {
    let settled=sqlx::query("update conversation_calls set state='ended',view_json=$2 where id=$1 and state in ('active','unknown')").bind(&view.id).bind(serde_json::to_string(view)?).execute(&mut **tx.transaction_mut()).await?.rows_affected();
    anyhow::ensure!(
        settled == 1,
        "Call changed before it could be ended; nothing was ended."
    );
    Ok(())
}

pub(crate) async fn pending_transcriptions(
    tx: &mut Transaction<'_>,
) -> anyhow::Result<Vec<(String, i64, String)>> {
    Ok(sqlx::query_as("select t.call_id,t.turn,c.principal_id from conversation_voice_turns t join conversation_calls c on c.id=t.call_id where t.transcription_state='dispatching'").fetch_all(&mut **tx.transaction_mut()).await?)
}

/// Frozen call route for an already admitted run. Media origin proof remains
/// with the live media owner; this read grants no run or provider authority.
pub(crate) async fn binding(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<CallView> {
    let (chat, raw): (i64, String) = sqlx::query_as(
        "select chat_id,view_json from conversation_calls where id=$1 and principal_id=$2",
    )
    .bind(id)
    .bind(principal)
    .fetch_optional(database.pool())
    .await?
    .ok_or_else(|| anyhow::anyhow!("Admitted voice call binding is unavailable."))?;
    decode_view(&raw, id, chat)
}
