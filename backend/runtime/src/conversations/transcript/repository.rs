use crate::{
    identity::Principal,
    storage::db::{queries::conversations::transcript as transcript_queries, Database},
};
use kanto_contracts::conversations::transcript::*;

pub async fn page(
    db: &Database,
    principal: &Principal,
    request: &TranscriptRequest,
    project: Option<kanto_contracts::projects::ProjectSelection>,
) -> anyhow::Result<TranscriptPage> {
    anyhow::ensure!(
        principal.is_admin() && request.valid(),
        "Transcript access denied"
    );
    let mut rows = transcript_queries::page_rows(
        db,
        request.chat_id,
        request.before.unwrap_or(i64::MAX),
        request.through,
        i64::from(request.limit) + 1,
    )
    .await?;
    // A large reminder stack still fits by itself. Page fewer rows rather than
    // cut the captured list or exceed the standard JSON response limit.
    let mut names_bytes = 0usize;
    let limit = rows
        .iter()
        .take(usize::from(request.limit))
        .take_while(|row| {
            if row.2 == PROMPT_REMINDER_ROLE {
                names_bytes += row.9.as_ref().map_or(0, String::len);
            }
            names_bytes <= kanto_contracts::MAX_JSON_RESPONSE_BYTES / 2
        })
        .count()
        .max(1);
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next_before = more.then(|| rows.last().expect("nonempty page").0);
    rows.reverse();
    let mut input_senders = match (rows.first(), rows.last()) {
        (Some(first), Some(last)) => {
            transcript_queries::input_senders(
                db,
                request.chat_id,
                first.0,
                last.0,
                principal.user_id(),
            )
            .await?
        }
        _ => Default::default(),
    };
    let mut entries = rows
        .into_iter()
        .map(
            |(
                id,
                chat_id,
                role,
                content,
                total,
                tool_name,
                tool_title,
                tool_target,
                success,
                presentation,
                presentation_chars,
                tool_call_id,
                attachments_json,
                bot_id,
                steered,
                created_at,
            )|
             -> anyhow::Result<TranscriptEntry> {
                let sender = match role.as_str() {
                    "user" => input_senders.remove(&id),
                    "assistant" | "thinking" | "tool" => {
                        Some(bot_id.as_ref().map_or(MessageSender::Agent, |bot_id| {
                            MessageSender::Bot {
                                bot_id: bot_id.clone(),
                            }
                        }))
                    }
                    _ => None,
                };
                let (reminder_prompt_names, presentation) = if role == PROMPT_REMINDER_ROLE {
                    (
                        presentation
                            .as_deref()
                            .and_then(|raw| serde_json::from_str(raw).ok())
                            .unwrap_or_default(),
                        None,
                    )
                } else {
                    (Vec::new(), presentation)
                };
                Ok(TranscriptEntry {
                    signed_out: None,
                    message: TranscriptMessage {
                        reminder_prompt_names,
                        steered,
                        created_at,
                        sender,
                        bot_id,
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
                        tool_success: success.map(|s| s != 0),
                        tool_presentation_json: presentation,
                    },
                    content_chars: total.max(0) as u64,
                    tool_call_id,
                    presentation_deferred: (INLINE_PRESENTATION_CHARS as i64 + 1
                        ..=MAX_PRESENTATION_CHARS as i64)
                        .contains(&presentation_chars),
                    usage_limit: None,
                    failed_run: None,
                })
            },
        )
        .collect::<anyhow::Result<Vec<_>>>()?;
    let mut signed_out = crate::storage::db::queries::conversations::unsent::markers(
        db,
        principal.user_id(),
        request.chat_id,
    )
    .await?;
    for entry in &mut entries {
        if entry.message.role == "user" {
            entry.signed_out = signed_out.remove(&entry.message.id);
        }
        if entry.message.role == "error" {
            entry.usage_limit = crate::storage::db::queries::runs::resume::transcript_notice(
                db,
                principal.user_id(),
                request.chat_id,
                entry.message.id,
            )
            .await?;
            if entry.usage_limit.is_none() {
                entry.failed_run = crate::storage::db::queries::runs::retry::transcript_notice(
                    db,
                    principal.user_id(),
                    request.chat_id,
                    entry.message.id,
                )
                .await?;
            }
        }
        if let Some(raw) = entry.message.tool_presentation_json.take() {
            let raw =
                super::super::captured_syntax::annotate(raw, request.chat_id, entry.message.id)?;
            if raw.chars().count() <= INLINE_PRESENTATION_CHARS {
                entry.message.tool_presentation_json = Some(raw);
            } else {
                entry.presentation_deferred = true;
            }
        }
    }
    let seen_through = if request.before.is_none() {
        crate::storage::db::queries::conversations::chats::message_positions(
            db,
            Some(principal.user_id()),
            &[request.chat_id],
        )
        .await?
        .get(&request.chat_id)
        .and_then(|(seen, _, _)| *seen)
    } else {
        None
    };
    let started_by =
        transcript_queries::bot_starter(db, request.chat_id, principal.user_id()).await?;
    let chat = [request.chat_id];
    let bot_ids = crate::storage::db::queries::bots::bot_ids_for(db, &chat)
        .await?
        .remove(&request.chat_id)
        .unwrap_or_default();
    let running_since = crate::storage::db::queries::conversations::sidebar::going(db, &chat)
        .await?
        .remove(&request.chat_id)
        .and_then(|going| going.since);
    Ok(TranscriptPage {
        started_by,
        project,
        seen_through,
        bot_ids,
        running_since,
        entries,
        next_before,
    })
}

pub async fn content(
    db: &Database,
    principal: &Principal,
    request: &ContentRequest,
) -> anyhow::Result<Option<ContentPage>> {
    anyhow::ensure!(
        principal.is_admin() && request.valid(),
        "Transcript access denied"
    );
    let row = transcript_queries::content_slice(
        db,
        request.chat_id,
        request.message_id,
        request.offset as i32 + 1,
    )
    .await?;
    Ok(row.map(|(text, total)| ContentPage {
        text,
        total_chars: total.max(0) as u64,
    }))
}

pub async fn presentation(
    db: &Database,
    principal: &Principal,
    chat: i64,
    message: i64,
) -> anyhow::Result<Option<String>> {
    anyhow::ensure!(
        principal.is_admin() && chat > 0 && message > 0,
        "Transcript access denied"
    );
    let raw = transcript_queries::presentation_json(db, chat, message).await?;
    match raw {
        Some(raw) => {
            let raw = super::super::captured_syntax::annotate(raw, chat, message)?;
            Ok((raw.chars().count() <= MAX_PRESENTATION_CHARS).then_some(raw))
        }
        None => Ok(None),
    }
}

#[cfg(test)]
mod tests;
