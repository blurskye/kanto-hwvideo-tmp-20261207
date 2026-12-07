//! Files the composer's "+" menu uploads into a chat's project directory.

use crate::api::AttachmentInfo;
use crate::machines::{self, describe};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_client::{
    attachments::AttachmentConnection, connection::ClientError,
    conversations::ConversationConnection, iroh::IrohConnection, projects::ProjectConnection,
};
use kanto_contracts::{
    attachments::UploadAttachment,
    conversations::transcript::TranscriptRequest,
    projects::{PrepareChatWorkspace, ProjectSelection},
};
use std::{
    future::Future,
    sync::atomic::{AtomicU64, Ordering},
};

const MAX_UPLOAD_BYTES: usize = 32 * 1024 * 1024;

static NEXT_OPERATION: AtomicU64 = AtomicU64::new(0);

/// Uploads one file to a chat's registered project or scratch directory.
pub(crate) async fn upload(
    machine_id: String,
    chat_id: i64,
    name: String,
    content_type: String,
    bytes: Vec<u8>,
) -> Result<AttachmentInfo, String> {
    if bytes.len() > MAX_UPLOAD_BYTES {
        return Err("Choose a file no larger than 32 MiB.".into());
    }
    let connection = machines::connection(&machine_id)?;
    let (chat_id, directory_id) =
        upload_destination(&connection, chat_id, format!("files-{}", operation_id())).await?;
    let attachment = connection
        .upload_attachment(UploadAttachment {
            project_directory_id: directory_id,
            chat_id: Some(chat_id),
            name,
            content_type,
            data_base64: STANDARD.encode(bytes),
        })
        .await
        .map_err(describe)?;
    Ok(AttachmentInfo {
        id: attachment.file.id,
        name: attachment.file.name,
        content_type: attachment.file.content_type,
        size: attachment.file.size,
        size_label: kanto_frontend_shared::presentation::saved_files::size_label(
            attachment.file.size,
        ),
    })
}

pub(crate) async fn upload_destination(
    connection: &IrohConnection,
    chat_id: i64,
    operation_id: String,
) -> Result<(i64, String), String> {
    if chat_id > 0 {
        let project = chat_project(connection, chat_id).await?;
        if let Some(directory) = project.directory {
            return Ok((chat_id, directory.id));
        }
        if project.record.is_some() {
            return Err("This project has no registered directory.".into());
        }
        if let Some(directory) = scratch_directory(connection, chat_id).await? {
            return Ok((chat_id, directory));
        }
    }
    let workspace = connection
        .prepare_chat_workspace(PrepareChatWorkspace {
            operation_id,
            chat_id,
        })
        .await
        .map_err(describe)?;
    Ok((workspace.chat_id, workspace.directory_id))
}

/// Reads the chat's project binding and its registered directory, if any.
async fn chat_project(
    connection: &IrohConnection,
    chat_id: i64,
) -> Result<ProjectSelection, String> {
    let page = connection
        .transcript_page(TranscriptRequest {
            chat_id,
            before: None,
            through: 0,
            limit: 1,
        })
        .await
        .map_err(describe)?;
    page.project
        .ok_or_else(|| describe(ClientError::InvalidResponse))
}

async fn scratch_directory(
    connection: &IrohConnection,
    chat_id: i64,
) -> Result<Option<String>, String> {
    Ok(connection
        .chat_workspace(chat_id)
        .await
        .map_err(describe)?
        .map(|workspace| workspace.directory_id))
}

pub(crate) async fn directory(machine_id: String, id: String) -> Result<String, String> {
    machines::connection(&machine_id)?
        .attachment_directory(id)
        .await
        .map_err(describe)
}

pub(crate) async fn preview(
    machine_id: String,
    id: String,
    expanded: bool,
) -> Result<Option<Vec<u8>>, String> {
    let connection = machines::connection(&machine_id)?;
    let directory = connection
        .attachment_directory(id.clone())
        .await
        .map_err(describe)?;
    let preview = connection
        .attachment_preview(directory, id, expanded)
        .await
        .map_err(describe)?;
    preview
        .png_base64
        .map(|data| STANDARD.decode(data).map_err(describe))
        .transpose()
}

/// An id for one upload: the clock in nanoseconds plus a counter, so two
/// uploads in the same instant still differ.
pub(crate) fn operation_id() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos())
        .unwrap_or(0);
    format!(
        "{nanos:x}-{}",
        NEXT_OPERATION.fetch_add(1, Ordering::Relaxed)
    )
}
