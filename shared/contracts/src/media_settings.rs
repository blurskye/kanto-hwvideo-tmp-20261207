//! Media user intent and safe projections. Never admitted authority or credentials.
use crate::{
    attachments::StoredAttachment,
    providers::{operations::ProviderOperation, pools::ModelSelection},
};
use serde::{Deserialize, Serialize};

/// Room for timestamp normalization of a bounded 1 MiB provider response.
pub const MAX_TRANSCRIPT_BYTES: usize = 2 * 1024 * 1024;

pub const IMAGE_SIZES: [&str; 4] = ["auto", "1024x1024", "1536x1024", "1024x1536"];
pub const IMAGE_QUALITIES: [&str; 4] = ["auto", "low", "medium", "high"];
pub const IMAGE_FORMATS: [&str; 3] = ["png", "jpeg", "webp"];
pub const IMAGE_BACKGROUNDS: [&str; 3] = ["auto", "opaque", "transparent"];
pub const VIDEO_SIZES: [&str; 2] = ["1280x720", "720x1280"];
pub const VIDEO_SECONDS: [u8; 3] = [4, 6, 8];
pub const SPEECH_VOICES: [&str; 6] = ["alloy", "echo", "fable", "onyx", "nova", "shimmer"];
pub const SPEECH_FORMATS: [&str; 6] = ["wav", "mp3", "opus", "aac", "flac", "pcm"];
pub const CALL_VOICES: [&str; 10] = [
    "alloy", "ash", "ballad", "coral", "echo", "sage", "shimmer", "verse", "marin", "cedar",
];
pub const SPEECH_SPEED_PERCENT: std::ops::RangeInclusive<u16> = 25..=400;
pub const CAPTURE_LIMIT_SECONDS: std::ops::RangeInclusive<u16> = 1..=300;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaKind {
    Image,
    Video,
    Transcription,
    Speech,
    Realtime,
}
impl MediaKind {
    pub const ALL: [Self; 5] = [
        Self::Image,
        Self::Video,
        Self::Transcription,
        Self::Speech,
        Self::Realtime,
    ];
    pub const fn operation(self) -> ProviderOperation {
        match self {
            Self::Image => ProviderOperation::ImageGeneration,
            Self::Video => ProviderOperation::VideoGeneration,
            Self::Transcription => ProviderOperation::Transcription,
            Self::Speech => ProviderOperation::Speech,
            Self::Realtime => ProviderOperation::Realtime,
        }
    }
    pub const fn label(self) -> &'static str {
        match self {
            Self::Image => "Images",
            Self::Video => "Video",
            Self::Transcription => "Transcription",
            Self::Speech => "Speech",
            Self::Realtime => "Realtime",
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaSelections {
    pub image: Option<ModelSelection>,
    pub video: Option<ModelSelection>,
    pub transcription: Option<ModelSelection>,
    pub speech: Option<ModelSelection>,
    pub realtime: Option<ModelSelection>,
}
impl MediaSelections {
    pub fn get(&self, kind: MediaKind) -> &Option<ModelSelection> {
        match kind {
            MediaKind::Image => &self.image,
            MediaKind::Video => &self.video,
            MediaKind::Transcription => &self.transcription,
            MediaKind::Speech => &self.speech,
            MediaKind::Realtime => &self.realtime,
        }
    }
    pub fn set(&mut self, kind: MediaKind, selection: Option<ModelSelection>) {
        *match kind {
            MediaKind::Image => &mut self.image,
            MediaKind::Video => &mut self.video,
            MediaKind::Transcription => &mut self.transcription,
            MediaKind::Speech => &mut self.speech,
            MediaKind::Realtime => &mut self.realtime,
        } = selection;
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageOptions {
    pub size: String,
    pub quality: String,
    pub format: String,
    pub background: String,
}
impl Default for ImageOptions {
    fn default() -> Self {
        Self {
            size: "1024x1024".into(),
            quality: "auto".into(),
            format: "png".into(),
            background: "auto".into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VideoOptions {
    pub size: String,
    /// The length the user chose. `None` is an explicit Automatic choice: the model picks
    /// its own length. A saved number always stays `Some`, so a chosen length is never dropped.
    pub seconds: Option<u8>,
    /// Missing in saved settings from before this option existed, which then mean the
    /// provider's own rule.
    #[serde(default)]
    pub people: VideoPeople,
}
impl Default for VideoOptions {
    fn default() -> Self {
        Self {
            size: "1280x720".into(),
            seconds: Some(4),
            people: VideoPeople::ProviderDefault,
        }
    }
}
/// Which people a generated video may show. Only an explicit choice is sent. Providers
/// set their own limit by region when none is sent, and an image input is always adults only.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoPeople {
    #[default]
    ProviderDefault,
    AdultsOnly,
    AdultsAndChildren,
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptionOptions {
    pub language: Option<String>,
    pub timestamps: bool,
}

pub fn transcription_timestamps_supported(provider_id: &str, model_id: &str) -> bool {
    provider_id == "openai" && model_id == "whisper-1"
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechOptions {
    pub voice: String,
    pub format: String,
    pub speed_percent: u16,
}
impl Default for SpeechOptions {
    fn default() -> Self {
        Self {
            voice: "alloy".into(),
            format: "wav".into(),
            speed_percent: 100,
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RealtimeOptions {
    pub voice: String,
}
impl Default for RealtimeOptions {
    fn default() -> Self {
        Self {
            voice: "marin".into(),
        }
    }
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaPrivacy {
    /// Explicit user consent to transmit acquired media, not a grant to a model.
    pub allow_provider_upload: bool,
    /// Capture additionally requires a fresh foreground gesture + OS permission.
    pub allow_microphone: bool,
    pub capture_limit_seconds: u16,
    /// Never starts merely because output arrived or Settings loaded.
    pub autoplay_speech: bool,
}
impl Default for MediaPrivacy {
    fn default() -> Self {
        Self {
            allow_provider_upload: false,
            allow_microphone: false,
            capture_limit_seconds: 60,
            autoplay_speech: false,
        }
    }
}
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaSettings {
    pub selections: MediaSelections,
    pub image: ImageOptions,
    pub video: VideoOptions,
    pub transcription: TranscriptionOptions,
    pub speech: SpeechOptions,
    pub realtime: RealtimeOptions,
    pub privacy: MediaPrivacy,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaSettingsView {
    pub revision: i64,
    pub settings: MediaSettings,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveMediaSettings {
    pub expected_revision: i64,
    pub settings: MediaSettings,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaChoice {
    pub kind: MediaKind,
    /// What the settings picker shows. For a model on an account it names the account.
    pub label: String,
    /// The model's own name, without any account. Lists that
    /// a model reads use this and never the label.
    pub model_name: String,
    pub selection: ModelSelection,
    pub available: bool,
    pub supports_image_edit: bool,
    pub reason: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaChoices {
    pub choices: Vec<MediaChoice>,
    pub partial: bool,
}

/// Selected runtime custody references only; never a loose provider URL/path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaInput {
    pub attachment_id: String,
    pub sha256: String,
}
/// Body has no Debug: prompts/transcripts aren't diagnostics.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum MediaBody {
    Image {
        prompt: String,
        options: ImageOptions,
    },
    ImageEdit {
        prompt: String,
        input: MediaInput,
        mask: Option<MediaInput>,
        options: ImageOptions,
    },
    Video {
        prompt: String,
        reference: Option<MediaInput>,
        options: VideoOptions,
    },
    Transcription {
        input: MediaInput,
        options: TranscriptionOptions,
    },
    Speech {
        text: String,
        options: SpeechOptions,
    },
}
impl MediaBody {
    pub fn kind(&self) -> MediaKind {
        match self {
            Self::Image { .. } | Self::ImageEdit { .. } => MediaKind::Image,
            Self::Video { .. } => MediaKind::Video,
            Self::Transcription { .. } => MediaKind::Transcription,
            Self::Speech { .. } => MediaKind::Speech,
        }
    }
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaIntent {
    pub operation_id: String,
    /// None means the chat's own scratch folder, which the runtime resolves. A chat with a
    /// project, bot or connector refuses it rather than choosing another folder.
    pub project_id: Option<String>,
    /// Some(0) asks for a new chat, which is valid only without a project.
    pub chat_id: Option<i64>,
    pub settings_revision: i64,
    /// None means this operation's saved selection only, NEVER chat/default account.
    pub selection: Option<ModelSelection>,
    pub body: MediaBody,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MediaState {
    Accepted,
    Dispatching,
    Importing,
    Completed,
    Failed,
    /// The operation ended without sending a provider request.
    FailedBeforeDispatch,
    CancelledBeforeDispatch,
    OutcomeUnknown,
}
/// Provider-reported native fields. None is unknown; subsets are not added to totals.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaUsage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub total_tokens: Option<u64>,
    pub input_text_tokens: Option<u64>,
    pub input_image_tokens: Option<u64>,
    pub input_audio_tokens: Option<u64>,
    pub cached_input_tokens: Option<u64>,
    pub cached_input_text_tokens: Option<u64>,
    pub cached_input_image_tokens: Option<u64>,
    pub cached_input_audio_tokens: Option<u64>,
    pub output_text_tokens: Option<u64>,
    pub output_audio_tokens: Option<u64>,
    pub audio_duration_ms: Option<u64>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaOperationView {
    pub operation_id: String,
    pub revision: i64,
    pub kind: MediaKind,
    pub state: MediaState,
    pub attachments: Vec<StoredAttachment>,
    pub explanation: Option<String>,
    pub usage: MediaUsage,
    /// Requested logical selection and concrete safe provenance, not job/session secrets.
    pub selection: ModelSelection,
    pub provider_id: String,
    pub account_id: String,
    pub model_id: String,
    /// The folder the output is saved in, as the runtime resolved it.
    pub project_id: String,
    /// The chat the output joins, once resolved; None for project output with no chat.
    pub chat_id: Option<i64>,
}
/// Transcripts are authorized content, not statistics/events. No Debug.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptionResult {
    pub text: String,
    pub segments: Vec<TranscriptSegment>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptSegment {
    pub start_ms: u64,
    pub end_ms: u64,
    pub text: String,
}
/// The largest dictation clip, before base64.
pub const DICTATION_MAX_BYTES: usize = 10 * 1024 * 1024;
/// A short recording from the composer's microphone, turned into text with the saved
/// transcription model. No chat is needed and the clip is not kept. No Debug: it is
/// the user's voice.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Dictation {
    /// A new `media-` id. `cancel_media_operation` stops it like any other operation.
    pub operation_id: String,
    /// The media settings revision the app shows, as for `MediaIntent`.
    pub settings_revision: i64,
    /// The recording's type, such as `audio/webm` or `audio/wav`.
    pub content_type: String,
    pub audio_base64: String,
    pub language: Option<String>,
}
/// The settled operation and, when it completed, the words. No Debug.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DictationResult {
    pub operation: MediaOperationView,
    pub text: Option<String>,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaOperationRequest {
    pub operation_id: String,
}

/// A cancellation was recorded for this exact identity. `None` means the runtime
/// recorded its cancellation before admission; a delayed start cannot send it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MediaCancellation {
    pub operation_id: String,
    pub operation: Option<MediaOperationView>,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selections_are_independent_and_disabled_by_default() {
        let mut settings = MediaSettings::default();
        let pin = ModelSelection::PoolAlias {
            pool_id: "p".into(),
            alias_id: "a".into(),
            revision: 9,
        };
        settings
            .selections
            .set(MediaKind::Speech, Some(pin.clone()));
        assert_eq!(settings.selections.speech, Some(pin));
        assert!(settings.selections.image.is_none() && settings.selections.transcription.is_none());
        assert!(
            !settings.privacy.allow_microphone
                && !settings.privacy.allow_provider_upload
                && !settings.privacy.autoplay_speech
        );
    }
    #[test]
    fn intent_preserves_exact_text_and_rejects_authority() {
        let request = MediaIntent {
            operation_id: "one".into(),
            project_id: Some("project".into()),
            chat_id: None,
            settings_revision: 0,
            selection: None,
            body: MediaBody::Speech {
                text: "日本語🦀\r\nfinal\n".into(),
                options: Default::default(),
            },
        };
        let mut value = serde_json::to_value(&request).unwrap();
        assert!(serde_json::from_value::<MediaIntent>(value.clone()).unwrap() == request);
        value["principal_id"] = serde_json::json!("admin");
        assert!(serde_json::from_value::<MediaIntent>(value).is_err());
    }
}
