//! Messages a signed-out send kept in their chat. Each keeps the send's intent and
//! the account to reconnect. None is provider history until a later send takes it.
use crate::storage::db::{Database, Transaction};
use kanto_contracts::{
    conversations::transcript::SignedOutSend,
    runs::submissions::{ComposerSubmissionReference, ProviderSignInRequired, UnsentMessage},
};
use std::collections::HashMap;

pub(crate) async fn save_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &ComposerSubmissionReference,
    kept: &UnsentMessage,
    refusal: &ProviderSignInRequired,
    intent_json: &str,
) -> anyhow::Result<()> {
    sqlx::query("insert into unsent_messages(message_id,chat_id,principal_id,runtime_id,nonce,provider_id,account_id,provider_label,intent_json,created_at) values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10)")
        .bind(kept.message_id)
        .bind(kept.chat_id)
        .bind(principal)
        .bind(&reference.runtime_id)
        .bind(&reference.nonce)
        .bind(&refusal.provider_id)
        .bind(&refusal.account_id)
        .bind(&refusal.provider_label)
        .bind(intent_json)
        .bind(crate::storage::unix_timestamp()? as i64)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(())
}

/// The message an earlier attempt of this same submission kept.
pub(crate) async fn by_reference_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &ComposerSubmissionReference,
) -> anyhow::Result<Option<UnsentMessage>> {
    let row: Option<(i64, i64)> = sqlx::query_as(
        "select chat_id,message_id from unsent_messages where principal_id=$1 and runtime_id=$2 and nonce=$3",
    )
    .bind(principal)
    .bind(&reference.runtime_id)
    .bind(&reference.nonce)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?;
    Ok(row.map(|(chat_id, message_id)| UnsentMessage {
        chat_id,
        message_id,
    }))
}

pub(crate) async fn intent_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    kept: &UnsentMessage,
) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar(
        "select intent_json from unsent_messages where principal_id=$1 and chat_id=$2 and message_id=$3",
    )
    .bind(principal)
    .bind(kept.chat_id)
    .bind(kept.message_id)
    .fetch_optional(&mut **tx.transaction_mut())
    .await?)
}

/// Removes a kept message and its marker. False when it was already sent or removed.
pub(crate) async fn remove_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    kept: &UnsentMessage,
) -> anyhow::Result<bool> {
    let marker = sqlx::query(
        "delete from unsent_messages where principal_id=$1 and chat_id=$2 and message_id=$3",
    )
    .bind(principal)
    .bind(kept.chat_id)
    .bind(kept.message_id)
    .execute(&mut **tx.transaction_mut())
    .await?;
    if marker.rows_affected() != 1 {
        return Ok(false);
    }
    let message = sqlx::query("delete from messages where id=$1 and chat_id=$2 and role='user'")
        .bind(kept.message_id)
        .bind(kept.chat_id)
        .execute(&mut **tx.transaction_mut())
        .await?;
    Ok(message.rows_affected() == 1)
}

/// Each kept message in a chat, by message id, with the account it waits for.
pub(crate) async fn markers(
    database: &Database,
    principal: &str,
    chat: i64,
) -> anyhow::Result<HashMap<i64, SignedOutSend>> {
    let rows: Vec<(i64, String, String, String)> = sqlx::query_as(
        "select message_id,provider_id,account_id,provider_label from unsent_messages where principal_id=$1 and chat_id=$2",
    )
    .bind(principal)
    .bind(chat)
    .fetch_all(database.pool())
    .await?;
    Ok(rows
        .into_iter()
        .map(|(message, provider_id, account_id, provider_label)| {
            (
                message,
                SignedOutSend {
                    provider_id,
                    account_id,
                    provider_label,
                },
            )
        })
        .collect())
}
