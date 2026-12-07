//! Original submission transport. One dispatch; all uncertain observations stay
//! with the original reference. No raw/legacy fallback or implicit retry.
use crate::{
    connection::ClientError,
    service::{ServiceConnection, Transport},
};
use kanto_contracts::{
    conversations::drafts::{ComposerDraft, MAX_COMPOSER_DRAFT_BYTES},
    daemon::admission,
    runs::submissions::{
        ComposerAdmission, ComposerDraftDisposition, ComposerSubmissionReceipt,
        ComposerSubmissionReference, ComposerSubmissionStatus, SendUnsentMessage,
        SubmitComposerRun, UnsentMessage,
    },
};
use serde_json::json;

pub(super) async fn submit<T: Transport>(
    client: &ServiceConnection<T>,
    submitted: SubmitComposerRun,
) -> Result<ComposerAdmission, ClientError> {
    if !submitted.reference.is_valid()
        || submitted.intent.chat_id < 0
        || (submitted.intent.prompt.trim().is_empty() && submitted.intent.attachment_ids.is_empty())
        || submitted.composer_draft.as_ref().is_some_and(|draft| {
            draft.chat_id != submitted.intent.chat_id
                || draft.revision >= i64::MAX as u64
                || draft.text.len() > MAX_COMPOSER_DRAFT_BYTES
        })
    {
        return Err(ClientError::InvalidRequest);
    }
    let result: ComposerAdmission = client
        .json(admission::SUBMIT_COMPOSER, json!({"submitted": &submitted}))
        .await
        .map_err(incompatible_route)?;
    if !valid_receipt(&result.receipt, &submitted.reference)
        || !receipt_matches(&submitted, &result.receipt)
    {
        return Err(ClientError::InvalidResponse);
    }
    Ok(result)
}

pub(super) async fn status<T: Transport>(
    client: &ServiceConnection<T>,
    reference: ComposerSubmissionReference,
) -> Result<ComposerSubmissionStatus, ClientError> {
    if !reference.is_valid() {
        return Err(ClientError::InvalidRequest);
    }
    let result: ComposerSubmissionStatus = client
        .json(admission::COMPOSER_STATUS, json!({"reference": &reference}))
        .await
        .map_err(incompatible_route)?;
    if let ComposerSubmissionStatus::Accepted(receipt) = &result {
        if !valid_receipt(receipt, &reference) {
            return Err(ClientError::InvalidResponse);
        }
    }
    // NotObserved is a factual read, not permission to submit again.
    Ok(result)
}

/// The run answers in the kept message's own chat, and no composer draft is part of it.
pub(super) async fn send_unsent<T: Transport>(
    client: &ServiceConnection<T>,
    reference: ComposerSubmissionReference,
    message: UnsentMessage,
) -> Result<ComposerAdmission, ClientError> {
    if !reference.is_valid() || message.chat_id <= 0 || message.message_id <= 0 {
        return Err(ClientError::InvalidRequest);
    }
    let sent = SendUnsentMessage { reference, message };
    let result: ComposerAdmission = client
        .json(admission::SEND_UNSENT, json!({"sent": &sent}))
        .await
        .map_err(incompatible_route)?;
    if !valid_receipt(&result.receipt, &sent.reference)
        || result.receipt.run.chat_id != message.chat_id
        || result.receipt.draft != ComposerDraftDisposition::NotSubmitted
    {
        return Err(ClientError::InvalidResponse);
    }
    Ok(result)
}

pub(super) async fn discard_unsent<T: Transport>(
    client: &ServiceConnection<T>,
    message: UnsentMessage,
) -> Result<(), ClientError> {
    if message.chat_id <= 0 || message.message_id <= 0 {
        return Err(ClientError::InvalidRequest);
    }
    client
        .json(admission::DISCARD_UNSENT, json!({"message": message}))
        .await
        .map_err(incompatible_route)
}

fn incompatible_route(error: ClientError) -> ClientError {
    match error {
        ClientError::Rejected(404) => ClientError::Incompatible,
        other => other,
    }
}
fn valid_receipt(
    receipt: &ComposerSubmissionReceipt,
    reference: &ComposerSubmissionReference,
) -> bool {
    receipt.reference == *reference
        && receipt.run.chat_id > 0
        && !receipt.run.run_id.is_empty()
        && receipt.user_message_id > 0
        && receipt.accepted_at > 0
        && match receipt.draft {
            ComposerDraftDisposition::NotSubmitted => true,
            ComposerDraftDisposition::Consumed {
                chat_id,
                submitted_revision,
                resulting_revision,
            } => {
                chat_id >= 0
                    && submitted_revision < i64::MAX as u64
                    && submitted_revision.checked_add(1) == Some(resulting_revision)
            }
            ComposerDraftDisposition::Retained {
                chat_id,
                submitted_revision,
            } => chat_id >= 0 && submitted_revision < i64::MAX as u64,
        }
}
/// Correlate a decoded receipt with the original submission. Both client reply
/// paths validate receipt shape before callers use this check.
pub fn receipt_matches(submitted: &SubmitComposerRun, receipt: &ComposerSubmissionReceipt) -> bool {
    receipt.reference == submitted.reference
        && (submitted.intent.chat_id == 0 || receipt.run.chat_id == submitted.intent.chat_id)
        && original_draft(&receipt.draft, submitted.composer_draft.as_ref())
}

fn original_draft(disposition: &ComposerDraftDisposition, draft: Option<&ComposerDraft>) -> bool {
    match (disposition, draft) {
        (ComposerDraftDisposition::NotSubmitted, None) => true,
        (
            ComposerDraftDisposition::Consumed {
                chat_id,
                submitted_revision,
                ..
            }
            | ComposerDraftDisposition::Retained {
                chat_id,
                submitted_revision,
            },
            Some(draft),
        ) => *chat_id == draft.chat_id && *submitted_revision == draft.revision,
        _ => false,
    }
}
