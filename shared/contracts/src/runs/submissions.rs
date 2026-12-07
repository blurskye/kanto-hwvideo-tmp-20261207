//! Original composer acceptance metadata, never execution authority.
//! Retain the original reference before dispatch. Lost acknowledgements reconcile
//! by authenticated status; an absent observation does not authorize a resend.
use super::{AgentChatIntent, StartedAgentRun};
use crate::conversations::drafts::ComposerDraft;
use serde::{Deserialize, Serialize};

/// Admission did not start a run because the selected account needs to sign in again.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProviderSignInRequired {
    /// The company's current provider ID.
    pub provider_id: String,
    /// The existing account to reconnect, not an instruction to create another account.
    pub account_id: String,
    /// The company's display name.
    pub provider_label: String,
    /// Where the refused message was kept in its chat, for Retry or Remove. None
    /// means the composer still holds it (for example a message with files).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<UnsentMessage>,
}

/// A user message a signed-out send kept in its chat. It is not part of the
/// model's history until Retry sends it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UnsentMessage {
    pub chat_id: i64,
    pub message_id: i64,
}

/// Retry a kept message with a fresh submission identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SendUnsentMessage {
    pub reference: ComposerSubmissionReference,
    pub message: UnsentMessage,
}

impl std::fmt::Display for ProviderSignInRequired {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Sign in to {} again", self.provider_label)
    }
}

impl std::error::Error for ProviderSignInRequired {}

/// Structured, definitive refusals from the original composer submission endpoint.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComposerRefusal {
    /// Reconnect the selected provider account before sending a new submission.
    ProviderSignInRequired(ProviderSignInRequired),
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ComposerSubmissionReference {
    /// Expectation of the selected installed runtime, not an authentication proof.
    pub runtime_id: String,
    /// Client-chosen opaque identity, unique for each deliberately new submission.
    pub nonce: String,
}
impl ComposerSubmissionReference {
    pub fn is_valid(&self) -> bool {
        crate::identity::valid_runtime_id(&self.runtime_id)
            && (16..=128).contains(&self.nonce.len())
            && self
                .nonce
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    }
}

// No derived Debug: prompts and original composer text are private content.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SubmitComposerRun {
    pub reference: ComposerSubmissionReference,
    pub intent: AgentChatIntent,
    pub composer_draft: Option<ComposerDraft>,
}
impl std::fmt::Debug for SubmitComposerRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubmitComposerRun")
            .field("reference", &self.reference)
            .field("chat_id", &self.intent.chat_id)
            .field("prompt_bytes", &self.intent.prompt.len())
            .field("attachment_count", &self.intent.attachment_ids.len())
            .field("composer_draft", &self.composer_draft)
            .finish_non_exhaustive()
    }
}

/// Disposition of the ORIGINAL submitted snapshot at acceptance. This is not an
/// instruction to clear today's editor, newer drafts, attachments or Undo state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "disposition", rename_all = "snake_case", deny_unknown_fields)]
pub enum ComposerDraftDisposition {
    NotSubmitted,
    Consumed {
        chat_id: i64,
        submitted_revision: u64,
        resulting_revision: u64,
    },
    /// Submitted snapshot differed, was absent or empty. No draft was changed.
    Retained {
        chat_id: i64,
        submitted_revision: u64,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ComposerSubmissionReceipt {
    pub reference: ComposerSubmissionReference,
    pub run: StartedAgentRun,
    /// The canonical original user turn, not a latest-by-chat observation.
    pub user_message_id: i64,
    pub accepted_at: i64,
    pub draft: ComposerDraftDisposition,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "status",
    content = "receipt",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum ComposerSubmissionStatus {
    /// No scoped committed receipt was observed in this read. Not a refusal,
    /// nonacceptance proof, cancellation or authorization to retransmit.
    NotObserved,
    Accepted(ComposerSubmissionReceipt),
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ComposerStartup {
    /// Existing coordinator boundary returned; not proof of dispatch/completion.
    BoundaryReturned,
    /// Acceptance committed, but existing coordinator boundary returned an error.
    /// Reconcile the original run; do not submit another execution owner.
    BoundaryFailed,
    /// Existing acceptance observed. No preparation, consumption or start call.
    NotAttemptedForObservedAcceptance,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ComposerAdmission {
    pub receipt: ComposerSubmissionReceipt,
    pub startup: ComposerStartup,
}

/// Ingress may map this specific error to conflict (409), not safe retry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComposerSubmissionConflict;
impl std::fmt::Display for ComposerSubmissionConflict {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(
            "Original submission identity belongs to a different intent; no work was replayed.",
        )
    }
}
impl std::error::Error for ComposerSubmissionConflict {}

/// A commit error is NOT proof that the original acceptance was refused. Ingress
/// maps this to its unknown-outcome path, never a rejected/retryable submission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ComposerSubmissionUnconfirmed;
impl std::fmt::Display for ComposerSubmissionUnconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Original composer acceptance acknowledgement is unconfirmed; reconcile the original identity without resubmission.")
    }
}
impl std::error::Error for ComposerSubmissionUnconfirmed {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RetryRequest {
    pub runtime_id: String,
    pub chat_id: i64,
    pub source_run_id: String,
    pub operation_id: String,
}

impl RetryRequest {
    pub fn is_valid(&self) -> bool {
        self.chat_id > 0
            && (1..=128).contains(&self.source_run_id.len())
            && self
                .source_run_id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            && ComposerSubmissionReference {
                runtime_id: self.runtime_id.clone(),
                nonce: self.operation_id.clone(),
            }
            .is_valid()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RetryReceipt {
    pub request: RetryRequest,
    pub run: StartedAgentRun,
}

impl RetryReceipt {
    pub fn matches(&self, request: &RetryRequest) -> bool {
        &self.request == request
            && self.run.chat_id == request.chat_id
            && !self.run.run_id.is_empty()
            && self.run.run_id != request.source_run_id
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "status", content = "receipt", rename_all = "snake_case")]
pub enum RetryOutcome {
    Accepted(RetryReceipt),
    NotObserved,
    Ineligible,
    Conflict,
}

#[cfg(test)]
mod tests;
