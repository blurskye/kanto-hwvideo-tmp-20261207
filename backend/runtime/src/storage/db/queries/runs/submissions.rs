//! Original acceptance statements share the existing admission writer. No
//! startup, policy/default resolution or authority construction lives here.
use crate::storage::db::Transaction;
use anyhow::Context;
use kanto_contracts::runs::{
    submissions::{
        ComposerDraftDisposition, ComposerSubmissionReceipt, ComposerSubmissionReference,
    },
    StartedAgentRun,
};

pub(crate) struct OriginalReceipt {
    pub fingerprint: Vec<u8>,
    pub receipt: ComposerSubmissionReceipt,
}

#[derive(sqlx::FromRow)]
struct ReceiptRow {
    run_id: String,
    chat_id: i64,
    user_message_id: i64,
    original_title: String,
    accepted_at: i64,
    fingerprint_version: i64,
    intent_fingerprint: Vec<u8>,
    draft_disposition: String,
    draft_chat_id: Option<i64>,
    draft_revision: Option<i64>,
    resulting_draft_revision: Option<i64>,
}

/// Identity is confined to this database, verified runtime and verified owner.
/// Do NOT join away a retired receipt: its identity must remain non-reusable.
pub(crate) async fn find_original(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &ComposerSubmissionReference,
) -> anyhow::Result<Option<OriginalReceipt>> {
    let row: Option<ReceiptRow> = sqlx::query_as(
        "select run_id,chat_id,user_message_id,original_title,accepted_at,fingerprint_version,intent_fingerprint,draft_disposition,draft_chat_id,draft_revision,resulting_draft_revision from composer_submission_receipts where runtime_id=$1 and principal_id=$2 and nonce=$3",
    ).bind(&reference.runtime_id).bind(principal).bind(&reference.nonce)
        .fetch_optional(&mut **tx.transaction_mut()).await
        .context("Original composer receipt read is unavailable; acceptance is not disproved.")?;
    let Some(row) = row else {
        return Ok(None);
    };
    anyhow::ensure!(
        row.fingerprint_version == 1 && row.intent_fingerprint.len() == 32,
        "Original composer fingerprint is unavailable; no replay is permitted."
    );
    let draft = match (
        row.draft_disposition.as_str(),
        row.draft_chat_id,
        row.draft_revision,
        row.resulting_draft_revision,
    ) {
        ("not_submitted", None, None, None) => ComposerDraftDisposition::NotSubmitted,
        ("retained", Some(chat_id), Some(revision), None) if chat_id >= 0 && revision >= 0 => {
            ComposerDraftDisposition::Retained {
                chat_id,
                submitted_revision: revision.try_into()?,
            }
        }
        ("consumed", Some(chat_id), Some(revision), Some(resulting))
            if chat_id >= 0 && revision >= 0 && revision.checked_add(1) == Some(resulting) =>
        {
            ComposerDraftDisposition::Consumed {
                chat_id,
                submitted_revision: revision.try_into()?,
                resulting_revision: resulting.try_into()?,
            }
        }
        _ => anyhow::bail!("Original composer disposition is unavailable; no replay is permitted."),
    };
    Ok(Some(OriginalReceipt {
        fingerprint: row.intent_fingerprint,
        receipt: ComposerSubmissionReceipt {
            reference: reference.clone(),
            run: StartedAgentRun {
                run_id: row.run_id,
                chat_id: row.chat_id,
                title: row.original_title,
            },
            user_message_id: row.user_message_id,
            accepted_at: row.accepted_at,
            draft,
        },
    }))
}

/// Current genuine ownership, not an accepted snapshot's historical grant.
/// Reading acknowledgement does not require today's catalog/model availability,
/// regrant budgets, expose protected snapshots or start/recover an execution.
pub(crate) async fn original_access_current(
    tx: &mut Transaction<'_>,
    principal: &str,
    reference: &ComposerSubmissionReference,
) -> anyhow::Result<bool> {
    let sql = "select exists(select 1 from composer_submission_receipts s join users u on u.id=s.principal_id and u.enabled=true and u.role='admin' join chats c on c.id=s.chat_id join agent_runs r on r.id=s.run_id and r.chat_id=s.chat_id join messages m on m.id=s.user_message_id and m.chat_id=s.chat_id and m.role='user' where s.runtime_id=$1 and s.principal_id=$2 and s.nonce=$3 and json_extract(r.request_json,'$.execution_principal')=$2 and not exists(select 1 from project_owners o where o.project_id=c.project_id and o.principal_id<>$2) and not exists(select 1 from chat_bots cb where cb.chat_id=c.id and not exists(select 1 from bots b where b.id=cb.bot_id and b.principal_id=$2)) and (s.bot_id is null or exists(select 1 from bots b where b.id=s.bot_id and b.principal_id=$2)) and (s.project_directory_id is null or exists(select 1 from workspaces w where w.id=s.project_directory_id and w.principal_id=$2)) and (s.project_record is null or exists(select 1 from projects p where p.id=s.project_record and not exists(select 1 from project_owners o where o.project_id=p.id and o.principal_id<>$2))) and not exists(select 1 from connector_conversations t where t.chat_id=s.chat_id) and not exists(select 1 from task_executions t join agent_runs a on coalesce(a.root_run_id,a.id)=t.run_id where a.chat_id=s.chat_id))";
    sqlx::query_scalar(sql)
        .bind(&reference.runtime_id)
        .bind(principal)
        .bind(&reference.nonce)
        .fetch_one(&mut **tx.transaction_mut())
        .await
        .context("Original composer access check is unavailable; no replay is permitted.")
}

/// Backend-derived scope; not public request grants. SAME acceptance transaction
/// must already own the original user turn, final queued snapshot and draft CAS.
pub(crate) struct ReceiptCapture<'a> {
    pub principal: &'a str,
    pub original_chat_id: i64,
    pub fingerprint: &'a [u8; 32],
    pub project_directory_id: Option<&'a str>,
    pub project_record: Option<i64>,
    pub bot_id: Option<&'a str>,
    pub receipt: &'a ComposerSubmissionReceipt,
}

pub(crate) async fn record_original(
    tx: &mut Transaction<'_>,
    capture: ReceiptCapture<'_>,
) -> anyhow::Result<()> {
    let receipt = capture.receipt;
    let (kind, draft_chat, draft_revision, resulting_revision) = match &receipt.draft {
        ComposerDraftDisposition::NotSubmitted => ("not_submitted", None, None, None),
        ComposerDraftDisposition::Retained {
            chat_id,
            submitted_revision,
        } => (
            "retained",
            Some(*chat_id),
            Some(i64::try_from(*submitted_revision)?),
            None,
        ),
        ComposerDraftDisposition::Consumed {
            chat_id,
            submitted_revision,
            resulting_revision,
        } => (
            "consumed",
            Some(*chat_id),
            Some(i64::try_from(*submitted_revision)?),
            Some(i64::try_from(*resulting_revision)?),
        ),
    };
    let sql = "insert into composer_submission_receipts(runtime_id,principal_id,nonce,fingerprint_version,intent_fingerprint,original_chat_id,run_id,chat_id,user_message_id,original_title,accepted_at,project_directory_id,project_record,bot_id,draft_disposition,draft_chat_id,draft_revision,resulting_draft_revision) select $1,$2,$3,1,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17 where exists(select 1 from agent_runs r join messages m on m.chat_id=r.chat_id and m.id=$8 and m.role='user' join users u on u.id=$2 and u.enabled=true and u.role='admin' where r.id=$6 and r.chat_id=$7 and r.lifecycle_status='queued' and json_extract(r.request_json,'$.execution_principal')=$2)";
    let changed = sqlx::query(sql)
        .bind(&receipt.reference.runtime_id).bind(capture.principal).bind(&receipt.reference.nonce)
        .bind(capture.fingerprint.as_slice()).bind(capture.original_chat_id)
        .bind(&receipt.run.run_id).bind(receipt.run.chat_id).bind(receipt.user_message_id)
        .bind(&receipt.run.title).bind(receipt.accepted_at)
        .bind(capture.project_directory_id).bind(capture.project_record).bind(capture.bot_id)
        .bind(kind).bind(draft_chat).bind(draft_revision).bind(resulting_revision)
        .execute(&mut **tx.transaction_mut()).await
        .context("Original composer receipt could not be persisted; acceptance transaction was not acknowledged.")?
        .rows_affected();
    anyhow::ensure!(changed == 1, "Original composer receipt lost its accepted owner/turn; no partial acceptance is permitted.");
    Ok(())
}

#[cfg(test)]
mod storage_error_tests {
    use super::*;

    #[tokio::test]
    async fn failed_receipt_lookup_is_not_a_definitive_refusal() {
        let database = crate::storage::db::Database::connect("sqlite::memory:")
            .await
            .unwrap();
        let mut tx = database.transaction().await.unwrap();
        let reference = ComposerSubmissionReference {
            runtime_id: "0".repeat(32),
            nonce: "uncertain-acceptance".into(),
        };
        // Missing receipt storage is a driver failure, not proof of absence.
        let error = find_original(&mut tx, "owner", &reference)
            .await
            .err()
            .unwrap();
        assert!(!crate::runs::admission::is_refusal(&error));
        let error = original_access_current(&mut tx, "owner", &reference)
            .await
            .unwrap_err();
        assert!(!crate::runs::admission::is_refusal(&error));
    }
}

#[cfg(any(test, feature = "test-support"))]
pub mod fixture;
#[cfg(test)]
pub(crate) mod tests;
