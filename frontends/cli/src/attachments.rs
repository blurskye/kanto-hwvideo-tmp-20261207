//! User-selected input custody and typed daemon attachment operations.
use crate::connection::Session;
use kanto_client::attachments::AttachmentConnection;
use kanto_contracts::attachments::*;
use kanto_platform::native_files::SelectedFile;
use std::path::PathBuf;
pub(crate) fn capture(paths: &[PathBuf]) -> anyhow::Result<Vec<SelectedFile>> {
    paths
        .iter()
        .map(|path| SelectedFile::capture(path))
        .collect()
}
pub(crate) async fn upload(
    session: &Session,
    project_directory: String,
    chat: Option<i64>,
    files: Vec<SelectedFile>,
) -> anyhow::Result<Vec<Attachment>> {
    let mut rows = Vec::new();
    for file in files {
        let request = UploadStart {
            project_directory_id: project_directory.clone(),
            chat_id: chat,
            name: file.name.clone(),
            content_type: "application/octet-stream".into(),
            size: file.size,
        };
        let file = std::sync::Arc::new(file);
        let result = session
            .connection()
            .upload_attachment_stream(
                request,
                move |offset| {
                    let file = file.clone();
                    async move {
                        tokio::task::spawn_blocking(move || file.read_chunk(offset))
                            .await
                            .map_err(|_| kanto_client::connection::ClientError::InvalidRequest)?
                            .map_err(|_| kanto_client::connection::ClientError::InvalidRequest)
                    }
                },
                |_| true,
            )
            .await;
        match result {
            Ok(attachment) => rows.push(attachment),
            Err(error) => {
                let mut unconfirmed = Vec::new();
                for attachment in rows {
                    let id = attachment.file.id;
                    if session
                        .connection()
                        .retire_attachment(project_directory.clone(), id.clone())
                        .await
                        .is_err()
                    {
                        unconfirmed.push(crate::app::one_line(&id, usize::MAX));
                    }
                }
                if unconfirmed.is_empty() {
                    return Err(error.into());
                }
                anyhow::bail!(
                    "{error} Couldn't confirm removal of attachments: {}.",
                    unconfirmed.join(", ")
                );
            }
        }
    }
    Ok(rows)
}
pub(crate) async fn download(
    session: &Session,
    project_directory: String,
    id: String,
    output: &mut impl std::io::Write,
) -> anyhow::Result<()> {
    let mut offset = 0u64;
    let mut total = None;
    loop {
        let chunk = session
            .connection()
            .attachment_chunk(project_directory.clone(), id.clone(), offset)
            .await?;
        anyhow::ensure!(
            total.is_none_or(|n| n == chunk.total),
            "Attachment response changed."
        );
        total = Some(chunk.total);
        output.write_all(&chunk.bytes)?;
        offset += chunk.bytes.len() as u64;
        if offset == chunk.total {
            return Ok(());
        }
    }
}
