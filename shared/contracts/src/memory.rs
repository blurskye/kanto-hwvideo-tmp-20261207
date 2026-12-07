//! Durable memory wire contracts: records, settings and the requests that create
//! or change them. Storage, embedding and prompt assembly belong to the runtime.
use crate::providers::pools::ModelSelection;
use serde::{Deserialize, Serialize};
pub mod operations;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordFieldError {
    MissingTitle,
    InvalidTitle,
    LongTitle,
    MissingContent,
    InvalidContent,
    LongContent,
    Folder,
    InvalidWhen,
    LongWhen,
}

impl RecordFieldError {
    pub const fn message(self) -> &'static str {
        match self {
            Self::MissingTitle => "Add a title.",
            Self::InvalidTitle => "Remove the invalid character from the title.",
            Self::LongTitle => "Make the title shorter.",
            Self::MissingContent => "Add the memory text.",
            Self::InvalidContent => "Remove the invalid character from the memory text.",
            Self::LongContent => "Make the memory text shorter.",
            Self::Folder => {
                "Use letters, numbers, - and _ in up to four folders, like personal/health."
            }
            Self::InvalidWhen => "Remove the invalid character from the note on when it applies.",
            Self::LongWhen => "Make the note on when it applies shorter.",
        }
    }
}

impl std::fmt::Display for RecordFieldError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for RecordFieldError {}

/// The normalized folder and note in a set of validated record fields.
pub struct ParsedRecordFields<'a> {
    pub folder: String,
    pub when: Option<&'a str>,
}

/// Trim and lowercase a folder path. The empty path is the top level.
pub fn parse_record_folder(value: &str) -> Result<String, RecordFieldError> {
    let folder = value.trim().to_ascii_lowercase();
    if !folder.is_empty()
        && (folder.len() > 120
            || folder.split('/').count() > 4
            || folder.split('/').any(|segment| {
                segment.is_empty()
                    || !segment.bytes().all(|byte| {
                        byte.is_ascii_lowercase()
                            || byte.is_ascii_digit()
                            || matches!(byte, b'-' | b'_')
                    })
            }))
    {
        return Err(RecordFieldError::Folder);
    }
    Ok(folder)
}

/// Check the title and content without changing their bytes, and normalize the folder and note.
pub fn parse_record_fields<'a>(
    title: &str,
    content: &str,
    folder: &str,
    when: Option<&'a str>,
) -> Result<ParsedRecordFields<'a>, RecordFieldError> {
    use RecordFieldError::*;
    if title.trim().is_empty() {
        return Err(MissingTitle);
    }
    if title.contains('\0') {
        return Err(InvalidTitle);
    }
    if title.len() > 160 {
        return Err(LongTitle);
    }
    if content.trim().is_empty() {
        return Err(MissingContent);
    }
    if content.contains('\0') {
        return Err(InvalidContent);
    }
    if content.len() > 16 * 1024 {
        return Err(LongContent);
    }
    let folder = parse_record_folder(folder)?;
    let when = when.map(str::trim).filter(|value| !value.is_empty());
    if let Some(when) = when {
        if when.contains('\0') {
            return Err(InvalidWhen);
        }
        if when.len() > 300 {
            return Err(LongWhen);
        }
    }
    Ok(ParsedRecordFields { folder, when })
}

/// Largest memory file accepted by an agent edit, in bytes.
pub const MAX_FILE_BYTES: usize = 256 * 1024;

/// Largest saved-memory search query, in bytes.
pub const MAX_QUERY_BYTES: usize = 1024;
pub const MAX_RECALL_ANSWER_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryAgentAnswer {
    pub answer: String,
    /// Notes cited by this answer, verified against the current authorized recall scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub matches: Vec<MemoryAgentMatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryAgentMatch {
    pub id: String,
    /// Exact revision to send to Forget; do not forget a newer edit by accident.
    pub version: u64,
    /// Redacted excerpt of the text the agent saw.
    pub text: String,
}

/// An answer from Settings recall with the facts it cited, without storage versions.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScopedMemoryAnswer {
    pub answer: String,
    pub matches: Vec<ScopedMemoryMatch>,
}

/// A cited Settings fact that can be forgotten by its scope and ID.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScopedMemoryMatch {
    pub id: String,
    pub scope: String,
    pub text: String,
}

/// Read-only text of the scope's memory file, or empty when it does not exist.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryFileContents {
    pub content: String,
}

/// Whether this request removed an active fact from the specified scope.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ForgetMemoryResult {
    pub forgotten: bool,
}

/// Registered local embedding descriptor identity.
pub const LOCAL_MINILM_ID: &str = "local-all-minilm-l6-v2";
pub const LOCAL_MINILM_DIMENSIONS: usize = 384;

/// Exact provider/account/model and explicit consent to send owned memory text.
/// The revision is the Settings revision at which this space was selected.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ProviderEmbeddingConsent {
    pub provider_id: String,
    pub account_id: String,
    pub model_id: String,
    pub protocol: crate::providers::catalog::ModelProtocol,
    pub dimensions: usize,
    pub consented_revision: i64,
}

/// Client-crossing view of a registered embedding backend.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmbeddingDescriptor {
    pub id: String,
    pub label: String,
    pub source: String,
    pub dimensions: usize,
    pub ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<ProviderEmbeddingConsent>,
}

/// Client-crossing view of the configured semantic index backend.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct VectorBackendStatus {
    pub kind: String,
    pub label: String,
    pub configured: bool,
    pub source: String,
}

/// The independent memory layers available to ordinary agent chats.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct MemoryLayers {
    pub file: bool,
    pub agent: bool,
}

impl MemoryLayers {
    pub const OFF: Self = Self {
        file: false,
        agent: false,
    };
    pub const FOLDER: Self = Self {
        file: true,
        agent: false,
    };
    pub const LEARNER: Self = Self {
        file: false,
        agent: true,
    };
    pub const BOTH: Self = Self {
        file: true,
        agent: true,
    };

    /// Both layers are on by default for a bot, independently of agents.
    pub const fn bot_default() -> Self {
        Self::BOTH
    }

    pub const fn enabled(self) -> bool {
        self.file || self.agent
    }
}

impl Default for MemoryLayers {
    fn default() -> Self {
        Self::FOLDER
    }
}

/// Default conversation model requested when no explicit memory model is saved.
pub const DEFAULT_MEMORY_MODEL_ID: &str = "deepseek-v4.1-flash";
/// Provider for the default model; resolve an owned account through admission.
pub const DEFAULT_MEMORY_PROVIDER_ID: &str = "deepseek";
/// Display label for the default memory model.
pub const DEFAULT_MEMORY_MODEL_LABEL: &str = "DeepSeek V4.1 Flash";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemoryKind {
    Fact,
    Preference,
    Lesson,
    Decision,
}

impl MemoryKind {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Fact => "Fact",
            Self::Preference => "Preference",
            Self::Lesson => "Lesson",
            Self::Decision => "Decision",
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Fact => "fact",
            Self::Preference => "preference",
            Self::Lesson => "lesson",
            Self::Decision => "decision",
        }
    }
}

/// A forgotten memory keeps its last version with empty content; history is
/// never rewritten.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemoryLifecycle {
    Active,
    Deleted,
}

impl MemoryLifecycle {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Deleted => "deleted",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum MemoryScope {
    /// Only the chat it was saved in.
    Session,
    /// Every chat in the project it was saved from.
    #[serde(rename = "workspace")]
    Project,
    /// Every chat of the user who saved it.
    User,
    /// A single bot across its chats.
    Bot,
}

impl MemoryScope {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Session => "session",
            Self::Project => "workspace",
            Self::User => "user",
            Self::Bot => "bot",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemorySource {
    pub source_type: String,
    pub chat_id: i64,
    #[serde(default)]
    pub call_id: Option<String>,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredMemory {
    pub id: String,
    pub version: u64,
    pub scope: MemoryScope,
    /// Chat for session scope, project for project scope, and 0 for user or bot scope.
    pub scope_id: i64,
    /// Principal for user scope, bot ID for bot scope, empty otherwise.
    pub owner_id: String,
    pub title: String,
    /// Lowercase path such as `personal/health`; empty at the top level.
    pub folder: String,
    pub kind: MemoryKind,
    /// Plain sentence saying when a preference or lesson applies.
    pub when: Option<String>,
    pub content: String,
    /// Pinned memories are included in every run's profile.
    pub pinned: bool,
    pub lifecycle: MemoryLifecycle,
    pub provenance: String,
    pub sources: Vec<MemorySource>,
    #[serde(default)]
    pub desired_embedding_space: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemorySettings {
    pub layers: MemoryLayers,
    /// Explicit model or pool for the memory agent; None requests the default Flash model.
    #[serde(default)]
    pub agent_model: Option<ModelSelection>,
    #[serde(default)]
    pub embedding_descriptor: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_embedding: Option<ProviderEmbeddingConsent>,
}

impl Default for MemorySettings {
    fn default() -> Self {
        Self {
            layers: MemoryLayers::default(),
            agent_model: None,
            embedding_descriptor: None,
            provider_embedding: None,
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct RememberMemoryRequest {
    pub chat_id: i64,
    pub title: String,
    pub folder: String,
    pub kind: MemoryKind,
    #[serde(default)]
    pub when: Option<String>,
    pub content: String,
    #[serde(default)]
    pub pinned: bool,
    /// None saves to the bot scope in a bot chat and user scope otherwise.
    #[serde(default)]
    pub scope: Option<MemoryScope>,
    pub mutation_id: String,
    #[serde(default)]
    pub call_id: Option<String>,
    #[serde(default)]
    pub provenance: Option<String>,
}

/// Full replacement of the editable fields; the scope never changes.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct UpdateMemoryRequest {
    pub chat_id: i64,
    pub id: String,
    pub expected_version: u64,
    pub title: String,
    pub folder: String,
    pub kind: MemoryKind,
    #[serde(default)]
    pub when: Option<String>,
    pub content: String,
    pub pinned: bool,
    pub mutation_id: String,
    #[serde(default)]
    pub provenance: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemorySettingsSnapshot {
    pub revision: i64,
    pub settings: crate::memory::MemorySettings,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryIndexState {
    #[serde(default)]
    pub unknown: u64,
    pub pending: u64,
    pub leased: u64,
    pub failed: u64,
    pub committed: u64,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum EmbeddingInitializationState {
    Accepted,
    Running,
    Completed,
    Failed,
    Unknown,
}
impl EmbeddingInitializationState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Accepted => "accepted",
            Self::Running => "running",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
    pub fn from_stored(value: &str) -> Option<Self> {
        Some(match value {
            "accepted" => Self::Accepted,
            "running" => Self::Running,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "unknown" => Self::Unknown,
            _ => return None,
        })
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmbeddingInitialization {
    pub operation_id: String,
    pub descriptor_id: String,
    pub state: EmbeddingInitializationState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<EmbeddingDownloadProgress>,
}

/// Completed artifacts and transfer progress for the current artifact.
/// The installation is usable only once initialization is Completed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EmbeddingDownloadProgress {
    pub files_completed: u32,
    pub files_total: u32,
    pub bytes_received: u64,
    pub bytes_total: Option<u64>,
}

/// Exact local-index rebuild intent. Chat zero is user scope only.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReembedMemory {
    pub operation_id: String,
    pub revision: i64,
    /// The chat whose visible memories to rebuild; none rebuilds every memory
    /// the user owns.
    pub chat_id: Option<i64>,
}

/// Number of current eligible notes queued by this request (excluding active leases).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReembeddedMemory {
    pub request: ReembedMemory,
    pub queued: u64,
}

/// Semantic search reports fallback instead of presenting lexical matches as meaning.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryMeaningMatches {
    pub records: Vec<StoredMemory>,
    pub by_meaning: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct MemoryPage {
    pub records: Vec<crate::memory::StoredMemory>,
    pub more: bool,
}

/// One fact in the machine, bot or project knowledge layer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFact {
    pub id: String,
    /// `you`, `bot:<id>` or `project:<id>`.
    pub scope: String,
    pub path: Vec<String>,
    pub text: String,
    /// Unix seconds of the latest change.
    pub at: i64,
}

/// A bounded page of matching facts, independent of the current chat.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MemoryFactPage {
    pub facts: Vec<MemoryFact>,
    pub next_after: Option<String>,
}
