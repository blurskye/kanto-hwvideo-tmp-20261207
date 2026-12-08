//! A send refused because its account is signed out keeps the person's message in
//! its chat with the account to reconnect, so it survives a reload. The kept message
//! is not provider history. Retry is a new submission whose run takes that message
//! and moves it to the end of the chat, so it is never shown or sent twice.
use super::submissions::{self, SubmissionCapture};
use crate::{
    identity::Principal,
    runs::coordinator::RunContext,
    storage::db::{
        queries::{conversations::unsent as queries, runs::chat_admission},
        Database,
    },
};
use kanto_contracts::{
    conversations::drafts::ComposerDraft,
    runs::{
        submissions::{
            ComposerAdmission, ComposerSubmissionReference, ComposerSubmissionStatus,
            ProviderSignInRequired, SubmitComposerRun, UnsentMessage,
        },
        AgentChatIntent, AgentRunMode,
    },
};

pub(super) const GONE: &str = "This message was already sent or removed.";

/// The error a refused preparation returns. A sign-in refusal says where its
/// message is kept; any other error is returned unchanged.
pub(super) async fn keep(
    context: &RunContext<'_>,
    principal: &Principal,
    capture: &SubmissionCapture,
    intent: &AgentChatIntent,
    draft: Option<&ComposerDraft>,
    error: anyhow::Error,
) -> anyhow::Error {
    let Some(refusal) = error.downcast_ref::<ProviderSignInRequired>() else {
        return error;
    };
    let mut refusal = refusal.clone();
    refusal.saved = match capture.kept {
        Some(kept) => Some(kept),
        None => match save(context, principal, capture, intent, draft, &refusal).await {
            Ok(saved) => saved,
            Err(failure) => {
                tracing::warn!(%failure, "Could not keep a signed-out message");
                None
            }
        },
    };
    refusal.into()
}

async fn save(
    context: &RunContext<'_>,
    principal: &Principal,
    capture: &SubmissionCapture,
    intent: &AgentChatIntent,
    draft: Option<&ComposerDraft>,
    refusal: &ProviderSignInRequired,
) -> anyhow::Result<Option<UnsentMessage>> {
    // Files are attached only by an accepted send, so a message with files stays
    // in the composer.
    if !intent.attachment_ids.is_empty() || intent.prompt.trim().is_empty() {
        return Ok(None);
    }
    let database = context.database;
    // Preparation already linked a new chat's project before it was refused.
    let project = match intent.project_directory_id.as_deref() {
        Some(id) if intent.chat_id == 0 => {
            match crate::storage::db::queries::projects::admission_directory(
                database,
                principal.user_id(),
                id,
                0,
            )
            .await?
            {
                Some((directory, false)) => Some((id, directory.record_id)),
                _ => return Ok(None),
            }
        }
        _ => None,
    };
    let mut tx = database.write_transaction().await?;
    anyhow::ensure!(
        principal.is_admin()
            && chat_admission::principal_enabled(&mut tx, principal.user_id()).await?,
        "Only an administrator can start runs."
    );
    super::original_authority::require_in(context, &mut tx, principal).await?;
    if let Some(kept) =
        queries::by_reference_in(&mut tx, principal.user_id(), &capture.reference).await?
    {
        tx.rollback().await?;
        return Ok(Some(kept));
    }
    let scrub = crate::credentials::scrub::Scrubber::load_in(&mut tx).await?;
    let prompt = scrub.redact_output(&intent.prompt);
    let title = scrub
        .redact_output(&crate::storage::db::queries::conversations::chats::chat_title(&prompt));
    let chat_id = if intent.chat_id > 0 {
        super::lock_local_chat(&mut tx, principal, intent.chat_id).await?;
        chat_admission::name_placeholder_chat(&mut tx, intent.chat_id, &title).await?;
        intent.chat_id
    } else {
        if let Some((id, record)) = project {
            if !chat_admission::project_available(&mut tx, principal.user_id(), id, record).await? {
                tx.rollback().await?;
                return Ok(None);
            }
        }
        let chat =
            chat_admission::insert_chat(&mut tx, &title, project.and_then(|(_, record)| record))
                .await?;
        if let Some(bot) = intent.bot_id.as_deref() {
            if !chat_admission::bind_chat_bot(&mut tx, chat, bot, principal.user_id()).await? {
                tx.rollback().await?;
                return Ok(None);
            }
        }
        chat
    };
    let label = (intent.mode == AgentRunMode::Plan).then_some("Plan request");
    let message_id =
        chat_admission::insert_user_message(&mut tx, chat_id, &prompt, label, &[]).await?;
    let kept = UnsentMessage {
        chat_id,
        message_id,
    };
    let mut stored = intent.clone();
    stored.chat_id = chat_id;
    stored.prompt = prompt;
    queries::save_in(
        &mut tx,
        principal.user_id(),
        &capture.reference,
        &kept,
        refusal,
        &serde_json::to_string(&stored)?,
    )
    .await?;
    if let Some(draft) = draft {
        crate::storage::db::queries::conversations::drafts::consume_submitted(
            &mut tx,
            principal.user_id(),
            draft,
        )
        .await?;
    }
    tx.commit().await?;
    Ok(Some(kept))
}

/// Retry a kept message with a fresh submission identity. A repeat after a lost
/// reply observes the send it already made. Still signed out: the same refusal,
/// naming the same kept message.
pub async fn send(
    context: &RunContext<'_>,
    principal: &Principal,
    verified_runtime_id: &str,
    reference: ComposerSubmissionReference,
    kept: UnsentMessage,
) -> anyhow::Result<ComposerAdmission> {
    if let ComposerSubmissionStatus::Accepted(receipt) =
        submissions::original_composer_submission_status(
            context,
            principal,
            verified_runtime_id,
            &reference,
        )
        .await?
    {
        return Ok(submissions::observed(receipt));
    }
    let mut tx = context.database.transaction().await?;
    let intent = queries::intent_in(&mut tx, principal.user_id(), &kept).await?;
    tx.rollback().await?;
    let intent: AgentChatIntent =
        serde_json::from_str(&intent.ok_or_else(|| anyhow::anyhow!(GONE))?)?;
    anyhow::ensure!(intent.chat_id == kept.chat_id, GONE);
    submissions::admit(
        context,
        principal,
        verified_runtime_id,
        SubmitComposerRun {
            reference,
            intent,
            composer_draft: None,
        },
        Some(kept),
    )
    .await
}

/// Remove a kept message instead of sending it.
pub async fn discard(
    database: &Database,
    principal: &Principal,
    kept: UnsentMessage,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        principal.is_admin(),
        "Only an administrator can change chats."
    );
    let mut tx = database.write_transaction().await?;
    super::lock_local_chat(&mut tx, principal, kept.chat_id).await?;
    anyhow::ensure!(
        queries::remove_in(&mut tx, principal.user_id(), &kept).await?,
        GONE
    );
    tx.commit().await
}
