//! Safe attachment metadata. IDs and hashes are references, never credentials.
use serde::{Deserialize, Serialize};
pub mod media;
pub const ATTACHMENT_CHUNK_BYTES: usize = 256 * 1024;
pub const ATTACHMENT_PAGE_ROWS: usize = 256;
/// Native image input is read whole for the model, unlike file storage.
pub const MODEL_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// Wire budget for a derived 256px PNG, not an uploaded-file limit.
pub const ATTACHMENT_PREVIEW_BYTES: usize = 512 * 1024;
/// Expanded projection's base64 budget, below the Iroh response envelope.
pub const ATTACHMENT_EXPANDED_PREVIEW_BYTES: usize = 2 * 1024 * 1024;
#[derive(Clone, Serialize, Deserialize)]
pub struct AttachmentPreview {
    pub id: String,
    pub png_base64: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredAttachment {
    pub id: String,
    pub name: String,
    pub content_type: String,
    pub size: u64,
}
impl StoredAttachment {
    pub fn is_image(&self) -> bool {
        matches!(
            self.content_type.as_str(),
            "image/png" | "image/jpeg" | "image/gif" | "image/webp"
        )
    }
    pub fn exceeds_model_image_limit(&self) -> bool {
        self.is_image() && self.size > MODEL_IMAGE_BYTES
    }
    pub fn is_video(&self) -> bool {
        self.content_type.starts_with("video/")
    }
    /// Whether this media type supports UTF-8 text paging.
    pub fn is_text(&self) -> bool {
        self.requires_utf8_on_send()
            || self
                .content_type
                .split_once('/')
                .is_some_and(|(_, subtype)| subtype.ends_with("+xml"))
    }

    /// Whether sending this attachment requires its bytes to be UTF-8.
    pub fn requires_utf8_on_send(&self) -> bool {
        let content_type = self.content_type.as_str();
        content_type.starts_with("text/")
            || matches!(
                content_type,
                "application/json" | "application/xml" | "application/javascript"
            )
            || content_type
                .split_once('/')
                .is_some_and(|(_, subtype)| subtype.ends_with("+json"))
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attachment {
    pub file: StoredAttachment,
    #[serde(rename = "workspace_id")]
    pub project_directory_id: String,
    pub chat_id: Option<i64>,
    pub sha256: String,
    pub retired: bool,
}
/// Payload intentionally has no Debug implementation.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadAttachment {
    #[serde(rename = "workspace_id")]
    pub project_directory_id: String,
    pub chat_id: Option<i64>,
    pub name: String,
    pub content_type: String,
    pub data_base64: String,
}
/// Ephemeral transfer metadata. Publication still happens atomically at finish.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadStart {
    pub project_directory_id: String,
    pub chat_id: Option<i64>,
    pub name: String,
    pub content_type: String,
    pub size: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct UploadProgress {
    pub id: String,
    pub offset: u64,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct AttachmentChunk {
    pub id: String,
    pub offset: u64,
    pub data_base64: String,
    pub total: u64,
}

/// Explicitly copy a retained output into another authorized project's Saved library.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CopyAttachment {
    pub source_directory_id: String,
    pub id: String,
    pub target_directory_id: String,
}
