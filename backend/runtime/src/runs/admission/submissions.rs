//! Original composer identity belongs to the existing admission writer and
//! coordinator. Duplicate observations never prepare, consume, debit or start.
use super::{AdmissionScope, AdmittedChatRun, PreparedChat};
use crate::storage::db::queries::runs::{chat_admission, submissions as queries};
use crate::{identity::Principal, runs::coordinator::RunContext, storage::db::Transaction};
use kanto_contracts::runs::{
    submissions::{
        ComposerAdmission, ComposerStartup, ComposerSubmissionConflict, ComposerSubmissionReceipt,
        ComposerSubmissionReference, ComposerSubmissionStatus, SubmitComposerRun, UnsentMessage,
    },
    StartedAgentRun,
};
use sha2::{Digest, Sha256};

/// Only this owner can fingerprint original public intent. Mutable saved/default
/// selection, resolved account/catalog, instructions, grants and budgets are NOT
/// part of this identity, and can never be restored from a client receipt.
pub(super) struct SubmissionCapture {
    pub(super) reference: ComposerSubmissionReference,
    pub(super) fingerprint: [u8; 32],
    pub(super) original_chat_id: i64,
    /// The kept signed-out message this send takes as its own user message.
    pub(super) kept: Option<UnsentMessage>,
}
impl SubmissionCapture {
    pub(super) fn capture(
        verified_runtime: &str,
        submitted: &SubmitComposerRun,
    ) -> anyhow::Result<Self> {
        require_reference(verified_runtime, &submitted.reference)?;
        anyhow::ensure!(
            submitted.intent.chat_id >= 0,
            "Original composer chat scope is invalid."
        );
        super::validate_composer_reference(&submitted.intent, submitted.composer_draft.as_ref())?;
        // Typed structs have stable field ordering, no arbitrary maps. JSON
        // escaping is lossless for the exact decoded UTF-8 bytes (CRLF, lone CR,
        // combining characters, zero-width/literal cursor characters included).
        // Include scope/version and EVERY original intent/draft field. Never
        // trim, normalize Unicode, sort attachments or substitute today's defaults.
        let original = serde_json::to_vec(&(
            "original_composer_v1",
            "conversation",
            &submitted.intent,
            &submitted.composer_draft,
        ))?;
        let fingerprint = Sha256::digest(&original).into();
        Ok(Self {
            reference: submitted.reference.clone(),
            fingerprint,
            original_chat_id: submitted.intent.chat_id,
            kept: None,
        })
    }
}

pub(super) struct PersistedChatAdmission {
    pub(super) admitted: AdmittedChatRun,
    pub(super) receipt: Option<ComposerSubmissionReceipt>,
    pub(super) first_acceptance: bool,
}
impl PersistedChatAdmission {
    pub(super) fn observed(receipt: ComposerSubmissionReceipt) -> Self {
        Self {
            admitted: AdmittedChatRun {
                run_id: receipt.run.run_id.clone(),
                chat_id: receipt.run.chat_id,
                title: receipt.run.title.clone(),
            },
            receipt: Some(receipt),
            first_acceptance: false,
        }
    }
}

fn require_reference(runtime: &str, reference: &ComposerSubmissionReference) -> anyhow::Result<()> {
    anyhow::ensure!(
        reference.is_valid() && reference.runtime_id == runtime,
        "Original composer reference does not match the verified runtime; no work was admitted."
    );
    Ok(())
}

async fn require_principal(tx: &mut Transaction<'_>, principal: &Principal) -> anyhow::Result<()> {
    anyhow::ensure!(
        principal.is_admin() && chat_admission::principal_enabled(tx, principal.user_id()).await?,
        "Original composer acceptance access is unavailable."
    );
    Ok(())
}

/// Called both before preparation and AFTER acquiring the existing writer.
/// Recheck current owner access BEFORE exposing even conflict/receipt metadata.
pub(super) async fn reconcile_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    capture: &SubmissionCapture,
) -> anyhow::Result<Option<ComposerSubmissionReceipt>> {
    require_principal(tx, principal).await?;
    let Some(original) =
        queries::find_original(tx, principal.user_id(), &capture.reference).await?
    else {
        return Ok(None);
    };
    anyhow::ensure!(
        queries::original_access_current(tx, principal.user_id(), &capture.reference).await?,
        "Original composer acceptance access is unavailable; its identity cannot be reused."
    );
    if original.fingerprint.as_slice() != capture.fingerprint.as_slice() {
        return Err(ComposerSubmissionConflict.into());
    }
    Ok(Some(original.receipt))
}

async fn reconcile(
    context: &RunContext<'_>,
    principal: &Principal,
    capture: &SubmissionCapture,
) -> anyhow::Result<Option<ComposerSubmissionReceipt>> {
    let mut tx = context.database.transaction().await?;
    super::original_authority::require_in(context, &mut tx, principal).await?;
    let result = reconcile_in(&mut tx, principal, capture).await?;
    tx.rollback().await?;
    Ok(result)
}

/// A genuine authenticated, read-only observation of the ORIGINAL identity.
/// No retransmission, default/model lookup, admitted snapshot decode, draft CAS,
/// budget resolution/debit, ensure_run_started or lifecycle transition occurs.
/// Runtime identity must come from installed ingress state, NOT request JSON.
pub async fn original_composer_submission_status(
    context: &RunContext<'_>,
    principal: &Principal,
    verified_runtime_id: &str,
    reference: &ComposerSubmissionReference,
) -> anyhow::Result<ComposerSubmissionStatus> {
    require_reference(verified_runtime_id, reference)?;
    let mut tx = context.database.transaction().await?;
    super::original_authority::require_in(context, &mut tx, principal).await?;
    require_principal(&mut tx, principal).await?;
    let status = if let Some(original) =
        queries::find_original(&mut tx, principal.user_id(), reference).await?
    {
        anyhow::ensure!(
            queries::original_access_current(&mut tx, principal.user_id(), reference).await?,
            "Original composer acceptance access is unavailable; no replay is permitted."
        );
        ComposerSubmissionStatus::Accepted(original.receipt)
    } else {
        ComposerSubmissionStatus::NotObserved
    };
    tx.rollback().await?;
    Ok(status)
}

/// New safe entry point; legacy non-nonce entry points remain source compatible.
/// Ingress supplies the SAME installed context, a genuine current Principal and
/// verified installed runtime ID. None are manufactured from this DTO. Parent
/// transport must retain/check its existing runtime/principal/session binding.
pub async fn admit_original_composer_submission(
    context: &RunContext<'_>,
    principal: &Principal,
    verified_runtime_id: &str,
    submitted: SubmitComposerRun,
) -> anyhow::Result<ComposerAdmission> {
    admit(context, principal, verified_runtime_id, submitted, None).await
}

/// One submission. `kept` is a signed-out message this send takes as its own.
pub(super) async fn admit(
    context: &RunContext<'_>,
    principal: &Principal,
    verified_runtime_id: &str,
    submitted: SubmitComposerRun,
    kept: Option<UnsentMessage>,
) -> anyhow::Result<ComposerAdmission> {
    let mut capture = SubmissionCapture::capture(verified_runtime_id, &submitted)?;
    capture.kept = kept;
    if let Some(receipt) = reconcile(context, principal, &capture).await? {
        return Ok(observed(receipt));
    }
    let _original_admission = super::original_authority::begin(context, principal).await?;
    let intent = submitted.intent.clone();
    let prepared = super::prepare_agent_chat(
        context.database,
        &context.data_dir,
        &context.credential_store,
        &context.credentials,
        &context.handles,
        principal,
        submitted.intent,
        AdmissionScope::Conversation,
    )
    .await;
    let prepared = match prepared {
        Ok(prepared) => prepared,
        Err(error) => {
            // A concurrent winner may have committed during preparation, whose
            // now-unavailable defaults/catalog must not prevent original ACK.
            if let Some(receipt) = reconcile(context, principal, &capture).await? {
                return Ok(observed(receipt));
            }
            return Err(super::unsent::keep(
                context,
                principal,
                &capture,
                &intent,
                submitted.composer_draft.as_ref(),
                error,
            )
            .await);
        }
    };
    let persisted = persist_original(
        context,
        principal,
        prepared,
        submitted.composer_draft,
        &capture,
    )
    .await?;
    finish_original(context, persisted).await
}

pub(super) fn observed(receipt: ComposerSubmissionReceipt) -> ComposerAdmission {
    ComposerAdmission {
        receipt,
        startup: ComposerStartup::NotAttemptedForObservedAcceptance,
    }
}

pub(super) async fn persist_original(
    context: &RunContext<'_>,
    principal: &Principal,
    prepared: PreparedChat,
    composer_draft: Option<kanto_contracts::conversations::drafts::ComposerDraft>,
    capture: &SubmissionCapture,
) -> anyhow::Result<PersistedChatAdmission> {
    let scratch = prepared.unbound_scratch.clone();
    let result = super::save_chat_run(
        context,
        principal,
        prepared,
        composer_draft,
        Some(capture),
        None,
        None,
    )
    .await;
    if !matches!(&result, Ok(persisted) if persisted.first_acceptance) {
        super::remove_unbound_scratch(context.database, principal, scratch.as_deref()).await;
    }
    result
}

pub(super) async fn finish_original(
    context: &RunContext<'_>,
    persisted: PersistedChatAdmission,
) -> anyhow::Result<ComposerAdmission> {
    let receipt = persisted.receipt.ok_or_else(|| {
        anyhow::anyhow!(
            "Original composer acceptance receipt is unavailable; reconcile the original identity."
        )
    })?;
    if !persisted.first_acceptance {
        return Ok(observed(receipt));
    }
    // Exactly the winning commit calls the ORIGINAL start boundary with the
    // supplied captured resources/custody, never a reconstructed context/engine.
    // Failure is factual accepted metadata, not a rejection or blind readmission.
    let startup = match super::start_committed_chat(context, &persisted.admitted).await {
        Ok(()) => ComposerStartup::BoundaryReturned,
        Err(error) => {
            tracing::warn!(run_id = %receipt.run.run_id, %error, "Accepted composer run could not start; dispatcher will retry");
            ComposerStartup::BoundaryFailed
        }
    };
    Ok(ComposerAdmission { receipt, startup })
}

pub(super) fn receipt(
    capture: &SubmissionCapture,
    admitted: &AdmittedChatRun,
    user_message_id: i64,
    accepted_at: i64,
    draft: kanto_contracts::runs::submissions::ComposerDraftDisposition,
) -> ComposerSubmissionReceipt {
    ComposerSubmissionReceipt {
        reference: capture.reference.clone(),
        run: StartedAgentRun {
            run_id: admitted.run_id.clone(),
            chat_id: admitted.chat_id,
            title: admitted.title.clone(),
        },
        user_message_id,
        accepted_at,
        draft,
    }
}
