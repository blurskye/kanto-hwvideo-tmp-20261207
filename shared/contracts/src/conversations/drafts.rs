//! Canonical composer text, private to one runtime/principal/chat.
//! Editor state, attachments and runtime selections are deliberately absent.
use serde::{Deserialize, Serialize};

pub const MAX_COMPOSER_DRAFT_BYTES: usize = 256 * 1024;
/// Recovered drafts per page.
pub const RECOVERED_DRAFT_PAGE: usize = 8;

/// Text a save lost to another device's newer draft, kept so it can be put back.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecoveredDraft {
    pub id: i64,
    /// 0 for a New chat draft.
    pub chat_id: i64,
    /// The chat's title, when the draft belonged to a saved chat.
    pub chat_title: Option<String>,
    pub project_id: Option<i64>,
    pub text: String,
    /// Unix seconds when the save lost.
    pub saved_at: i64,
    /// The chat's model, shown beside its project. None for a New chat that
    /// was never sent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_id: Option<String>,
    /// The draft was sent after this save began, from another device or from
    /// one that never heard back: check the chat before sending it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// What was sent then, when it differs from `text`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unconfirmed_text: Option<String>,
}

/// Newest first. `next` is the id to pass as `before` for the next page.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RecoveredDraftPage {
    pub drafts: Vec<RecoveredDraft>,
    pub next: Option<i64>,
    /// Every recovered draft this user has, for the "Recovered drafts (N)" entry.
    pub total: u64,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ComposerDraft {
    pub chat_id: i64,
    pub revision: u64,
    pub text: String,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct SaveComposerDraft {
    pub chat_id: i64,
    pub expected_revision: u64,
    pub text: String,
}

// Ordinary diagnostics must not print private composer contents.
impl std::fmt::Debug for ComposerDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ComposerDraft")
            .field("chat_id", &self.chat_id)
            .field("revision", &self.revision)
            .field("text_bytes", &self.text.len())
            .finish()
    }
}
impl std::fmt::Debug for SaveComposerDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SaveComposerDraft")
            .field("chat_id", &self.chat_id)
            .field("expected_revision", &self.expected_revision)
            .field("text_bytes", &self.text.len())
            .finish()
    }
}

impl std::fmt::Debug for RecoveredDraft {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RecoveredDraft")
            .field("id", &self.id)
            .field("chat_id", &self.chat_id)
            .field("project_id", &self.project_id)
            .field("text_bytes", &self.text.len())
            .field("saved_at", &self.saved_at)
            .field("provider_id", &self.provider_id)
            .field("model_id", &self.model_id)
            .field("interrupted", &self.interrupted)
            .field(
                "unconfirmed_text_bytes",
                &self.unconfirmed_text.as_ref().map(String::len),
            )
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exact_bytes_and_no_caller_authority() {
        let request = SaveComposerDraft {
            chat_id: 0,
            expected_revision: 7,
            text: " \t\r\n雪 e\u{301} 👩‍💻\0\r\n".into(),
        };
        let json = serde_json::to_string(&request).unwrap();
        assert_eq!(
            serde_json::from_str::<SaveComposerDraft>(&json).unwrap(),
            request
        );
        assert!(serde_json::from_str::<SaveComposerDraft>(
            r#"{"chat_id":0,"expected_revision":0,"text":"","principal_id":"other"}"#
        )
        .is_err());
        assert!(!format!("{request:?}").contains('雪'));
    }
}
