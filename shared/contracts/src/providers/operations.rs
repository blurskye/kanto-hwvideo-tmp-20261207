//! Typed provider operation classes.
//!
//! Conversation, image, video, transcription, speech, realtime and embedding
//! operations differ in request and response shape. Each discovered model
//! declares the operations it supports, and a request for an operation the model
//! does not declare is refused before any effect. Classes without an
//! implementation simply stay undeclared.
//!
//! Model input/output modalities remain per-model `capabilities` data; a
//! provider or model label never turns one of these classes into an implemented
//! operation.

use serde::{Deserialize, Serialize};

/// A provider operation class. Presence in this enum does not mean the
/// operation is implemented: adapters declare exactly what they support through
/// [`ProviderOperation`] and unsupported classes stay absent.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderOperation {
    /// Chat-completion inference, including vision input and tool calls when
    /// the selected model supports them.
    Conversation,
    /// Image generation/editing: a separate operation from image input to chat.
    ImageGeneration,
    /// Remote video generation jobs and their polling/cancellation semantics.
    VideoGeneration,
    /// File/live speech recognition with its own timestamps contract.
    Transcription,
    /// Speech generation/playback formats.
    Speech,
    /// Bidirectional realtime provider sessions.
    Realtime,
    /// Authorized embedding operations; not memory scope decisions.
    Embeddings,
}

impl ProviderOperation {
    /// Every operation class R9 distinguishes, used to check that a declaration
    /// does not silently claim the unsupported ones.
    pub const ALL: [Self; 7] = [
        Self::Conversation,
        Self::ImageGeneration,
        Self::VideoGeneration,
        Self::Transcription,
        Self::Speech,
        Self::Realtime,
        Self::Embeddings,
    ];

    /// Stable id used in diagnostics and tests.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::ImageGeneration => "image_generation",
            Self::VideoGeneration => "video_generation",
            Self::Transcription => "transcription",
            Self::Speech => "speech",
            Self::Realtime => "realtime",
            Self::Embeddings => "embeddings",
        }
    }

    /// Human-readable label for error messages and frontends.
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Conversation => "conversation",
            Self::ImageGeneration => "image generation",
            Self::VideoGeneration => "video generation",
            Self::Transcription => "transcription",
            Self::Speech => "speech",
            Self::Realtime => "realtime",
            Self::Embeddings => "embedding",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsupported_classes_serialize_distinctly_from_conversation() {
        assert_eq!(
            serde_json::to_value(ProviderOperation::Conversation).unwrap(),
            serde_json::json!("conversation")
        );
        assert_eq!(
            ProviderOperation::ALL
                .iter()
                .filter(|operation| **operation == ProviderOperation::Conversation)
                .count(),
            1
        );
        let ids = ProviderOperation::ALL.map(ProviderOperation::id);
        let unique: std::collections::BTreeSet<_> = ids.iter().collect();
        assert_eq!(unique.len(), ProviderOperation::ALL.len());
    }
}
