//! Feature-specific operations on the captured authenticated authority.
use crate::connection::ClientError;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::attachments::*;
use std::future::Future;

pub(super) fn live_attachment(attachment: &Attachment, project: &str) -> bool {
    attachment.project_directory_id == project
        && !attachment.retired
        && !attachment.file.id.is_empty()
        && attachment.file.id.len() <= 80
        && attachment
            .file
            .id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

#[derive(Debug, Clone)]
pub struct AttachmentBytes {
    pub bytes: Vec<u8>,
    pub total: u64,
}

#[derive(Debug, Clone, Copy)]
pub enum UploadUpdate {
    Uploading { done: u64, total: u64 },
    Publishing { total: u64 },
}

pub trait AttachmentConnection {
    fn copy_attachment(
        &self,
        request: CopyAttachment,
    ) -> impl Future<Output = Result<Attachment, ClientError>>;
    fn attachment_preview(
        &self,
        project: String,
        id: String,
        expanded: bool,
    ) -> impl Future<Output = Result<AttachmentPreview, ClientError>>;
    fn start_attachment_upload(
        &self,
        request: UploadStart,
    ) -> impl Future<Output = Result<UploadProgress, ClientError>>;
    fn append_attachment_upload(
        &self,
        project: String,
        id: String,
        offset: u64,
        data: String,
    ) -> impl Future<Output = Result<UploadProgress, ClientError>>;
    fn finish_attachment_upload(
        &self,
        project: String,
        id: String,
    ) -> impl Future<Output = Result<Attachment, ClientError>>;
    fn cancel_attachment_upload(
        &self,
        project: String,
        id: String,
    ) -> impl Future<Output = Result<(), ClientError>>;

    fn upload_attachment(
        &self,
        request: UploadAttachment,
    ) -> impl Future<Output = Result<Attachment, ClientError>> {
        self.upload_attachment_progress(request, |_| true)
    }
    fn upload_attachment_progress(
        &self,
        request: UploadAttachment,
        progress: impl FnMut(UploadUpdate) -> bool,
    ) -> impl Future<Output = Result<Attachment, ClientError>> {
        async move {
            let data = request.data_base64;
            if !data.len().is_multiple_of(4) || !data.is_ascii() {
                return Err(ClientError::InvalidRequest);
            }
            let padding = if data.ends_with("==") {
                2
            } else {
                usize::from(data.ends_with('='))
            };
            let size = (data.len() / 4 * 3)
                .checked_sub(padding)
                .ok_or(ClientError::InvalidRequest)? as u64;
            let mut parts = data.as_bytes().chunks(ATTACHMENT_CHUNK_BYTES / 3 * 4);
            self.upload_attachment_stream(
                UploadStart {
                    project_directory_id: request.project_directory_id,
                    chat_id: request.chat_id,
                    name: request.name,
                    content_type: request.content_type,
                    size,
                },
                move |_| {
                    std::future::ready(parts.next().map_or(Ok(Vec::new()), |part| {
                        STANDARD
                            .decode(part)
                            .map_err(|_| ClientError::InvalidRequest)
                    }))
                },
                progress,
            )
            .await
        }
    }
    /// One bounded read per acknowledgment. Empty bytes mean EOF; size zero in
    /// metadata permits sources (e.g. Android document providers) of unknown size.
    /// Returning false cancels. Accepting Publishing starts a non-cancellable commit.
    fn upload_attachment_stream<R: Future<Output = Result<Vec<u8>, ClientError>>>(
        &self,
        request: UploadStart,
        mut read: impl FnMut(u64) -> R,
        mut progress: impl FnMut(UploadUpdate) -> bool,
    ) -> impl Future<Output = Result<Attachment, ClientError>> {
        async move {
            let size = request.size;
            let project = request.project_directory_id.clone();
            let chat = request.chat_id;
            if !progress(UploadUpdate::Uploading {
                done: 0,
                total: size,
            }) {
                return Err(ClientError::InvalidRequest);
            }
            let started = self.start_attachment_upload(request).await?;
            if started.offset != 0 || started.id.len() > 80 || started.id.is_empty() {
                return Err(ClientError::InvalidResponse);
            }
            let id = started.id;
            let assembled = async {
                let mut offset = 0u64;
                loop {
                    if !progress(UploadUpdate::Uploading {
                        done: offset,
                        total: size,
                    }) {
                        return Err(ClientError::InvalidRequest);
                    }
                    let bytes = read(offset).await?;
                    if !progress(UploadUpdate::Uploading {
                        done: offset,
                        total: size,
                    }) {
                        return Err(ClientError::InvalidRequest);
                    }
                    if bytes.is_empty() {
                        break;
                    }
                    if bytes.len() > ATTACHMENT_CHUNK_BYTES {
                        return Err(ClientError::InvalidRequest);
                    }
                    let next = offset
                        .checked_add(bytes.len() as u64)
                        .ok_or(ClientError::InvalidRequest)?;
                    if size > 0 && next > size {
                        return Err(ClientError::InvalidRequest);
                    }
                    let ack = self
                        .append_attachment_upload(
                            project.clone(),
                            id.clone(),
                            offset,
                            STANDARD.encode(bytes),
                        )
                        .await?;
                    if ack.id != id || ack.offset != next {
                        return Err(ClientError::InvalidResponse);
                    }
                    offset = next;
                    if !progress(UploadUpdate::Uploading {
                        done: offset,
                        total: size,
                    }) {
                        return Err(ClientError::InvalidRequest);
                    }
                }
                if size > 0 && offset != size {
                    return Err(ClientError::InvalidResponse);
                }
                Ok(offset)
            }
            .await;
            let total = match assembled {
                Ok(total) => total,
                Err(error) => {
                    let _ = self.cancel_attachment_upload(project, id).await;
                    return Err(error);
                }
            };
            if !progress(UploadUpdate::Publishing { total }) {
                let _ = self.cancel_attachment_upload(project, id).await;
                return Err(ClientError::InvalidRequest);
            }

            let finished = self
                .finish_attachment_upload(project.clone(), id.clone())
                .await;
            // 507 means the transaction did not attempt to commit.
            let finished = if matches!(&finished, Err(ClientError::Rejected(507))) {
                self.finish_attachment_upload(project.clone(), id.clone())
                    .await
            } else {
                finished
            };
            let result = finished.and_then(|attachment| {
                if !live_attachment(&attachment, &project)
                    || attachment.chat_id != chat
                    || attachment.file.size != total
                {
                    return Err(ClientError::InvalidResponse);
                }
                Ok(attachment)
            });
            if result.is_err() {
                let _ = self.cancel_attachment_upload(project, id).await;
            }
            result
        }
    }
    fn attachments(
        &self,
        project_directory_id: String,
    ) -> impl Future<Output = Result<Vec<Attachment>, ClientError>>;
    fn attachments_page(
        &self,
        project_directory_id: String,
        after: Option<String>,
    ) -> impl Future<Output = Result<Vec<Attachment>, ClientError>>;
    fn attachment_chunk(
        &self,
        project_directory_id: String,
        id: String,
        offset: u64,
    ) -> impl Future<Output = Result<AttachmentBytes, ClientError>>;
    fn retire_attachment(
        &self,
        project_directory_id: String,
        id: String,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn claim_attachment(
        &self,
        project_directory_id: String,
        id: String,
    ) -> impl Future<Output = Result<Attachment, ClientError>>;
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{ServiceConnection, Transport};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use serde_json::json;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ServiceConnection<T> {
    pub async fn attachment_directory(&self, id: String) -> Result<String, ClientError> {
        let directory: String = self
            .json("/api/attachments/directory", json!({"id": id}))
            .await?;
        if directory.is_empty() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(directory)
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> AttachmentConnection for ServiceConnection<T> {
    async fn copy_attachment(&self, request: CopyAttachment) -> Result<Attachment, ClientError> {
        let view: Attachment = self
            .json("/api/attachments/copy", json!({"request":request}))
            .await?;
        if !live_attachment(&view, &request.target_directory_id)
            || view.chat_id.is_some()
            || view.file.id == request.id
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn attachment_preview(
        &self,
        project: String,
        id: String,
        expanded: bool,
    ) -> Result<AttachmentPreview, ClientError> {
        let preview: AttachmentPreview = self
            .json(
                "/api/attachments/preview",
                json!({"project_directory_id":project,"id":id,"expanded":expanded}),
            )
            .await?;
        let limit = if expanded {
            ATTACHMENT_EXPANDED_PREVIEW_BYTES
        } else {
            ATTACHMENT_PREVIEW_BYTES
        };
        if preview.id != id || preview.png_base64.as_ref().is_some_and(|p| p.len() > limit) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(preview)
    }
    async fn start_attachment_upload(
        &self,
        request: UploadStart,
    ) -> Result<UploadProgress, ClientError> {
        self.json("/api/attachments/start", json!({"request":request}))
            .await
    }
    async fn append_attachment_upload(
        &self,
        project: String,
        id: String,
        offset: u64,
        data: String,
    ) -> Result<UploadProgress, ClientError> {
        self.json(
            "/api/attachments/append",
            json!({"project_directory_id":project,"id":id,"offset":offset,"data_base64":data}),
        )
        .await
    }
    async fn finish_attachment_upload(
        &self,
        project: String,
        id: String,
    ) -> Result<Attachment, ClientError> {
        self.json(
            "/api/attachments/finish",
            json!({"project_directory_id":project,"id":id}),
        )
        .await
    }
    async fn cancel_attachment_upload(
        &self,
        project: String,
        id: String,
    ) -> Result<(), ClientError> {
        self.json(
            "/api/attachments/cancel",
            json!({"project_directory_id":project,"id":id}),
        )
        .await
    }
    async fn attachments(
        &self,
        project_directory_id: String,
    ) -> Result<Vec<Attachment>, ClientError> {
        let mut rows = Vec::new();
        let mut after = None;
        let mut cursors = std::collections::HashSet::new();
        loop {
            let page = self
                .attachments_page(project_directory_id.clone(), after.clone())
                .await?;
            let Some(last) = page.last() else {
                return Ok(rows);
            };
            let next = last.file.id.clone();
            if !cursors.insert(next.clone()) {
                return Err(ClientError::InvalidResponse);
            }
            after = Some(next);
            rows.extend(page);
        }
    }
    async fn attachments_page(
        &self,
        project_directory_id: String,
        after: Option<String>,
    ) -> Result<Vec<Attachment>, ClientError> {
        let rows: Vec<Attachment> = self
            .json(
                "/api/attachments/list",
                json!({"project_directory_id":project_directory_id, "after": after}),
            )
            .await?;
        if rows.len() > ATTACHMENT_PAGE_ROWS {
            return Err(ClientError::InvalidResponse);
        }
        let mut seen = std::collections::HashSet::new();
        if let Some(after) = after.as_deref() {
            seen.insert(after);
        }
        for attachment in &rows {
            if !live_attachment(attachment, &project_directory_id)
                || !seen.insert(attachment.file.id.as_str())
            {
                return Err(ClientError::InvalidResponse);
            }
        }
        Ok(rows)
    }
    async fn attachment_chunk(
        &self,
        project_directory_id: String,
        id: String,
        offset: u64,
    ) -> Result<AttachmentBytes, ClientError> {
        let a: AttachmentChunk = self
            .json(
                "/api/attachments/read",
                json!({"project_directory_id":project_directory_id,"id":id,"offset":offset}),
            )
            .await?;
        decode_chunk(a, &id, offset)
    }
    async fn retire_attachment(
        &self,
        project_directory_id: String,
        id: String,
    ) -> Result<(), ClientError> {
        self.json(
            "/api/attachments/retire",
            json!({"project_directory_id":project_directory_id,"id":id}),
        )
        .await
    }
    async fn claim_attachment(
        &self,
        project_directory_id: String,
        id: String,
    ) -> Result<Attachment, ClientError> {
        let a: Attachment = self
            .json(
                "/api/attachments/claim",
                json!({"project_directory_id":project_directory_id,"id":id}),
            )
            .await?;
        if a.file.id != id || a.project_directory_id != project_directory_id || a.retired {
            return Err(ClientError::InvalidResponse);
        }
        Ok(a)
    }
}

#[cfg(any(
    test,
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn decode_chunk(
    chunk: AttachmentChunk,
    id: &str,
    offset: u64,
) -> Result<AttachmentBytes, ClientError> {
    if chunk.id != id
        || chunk.offset != offset
        || chunk.total < offset
        || chunk.data_base64.len() > ATTACHMENT_CHUNK_BYTES.div_ceil(3) * 4
    {
        return Err(ClientError::InvalidResponse);
    }
    let bytes = STANDARD
        .decode(chunk.data_base64)
        .map_err(|_| ClientError::InvalidResponse)?;
    if bytes.len() > ATTACHMENT_CHUNK_BYTES
        || bytes.len() as u64 > chunk.total - offset
        || (bytes.is_empty() && offset < chunk.total)
    {
        return Err(ClientError::InvalidResponse);
    }
    Ok(AttachmentBytes {
        bytes,
        total: chunk.total,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunks_are_bound_to_the_requested_file_and_offset() {
        let chunk = AttachmentChunk {
            id: "a".into(),
            offset: 3,
            total: 6,
            data_base64: STANDARD.encode(b"abc"),
        };
        assert_eq!(decode_chunk(chunk.clone(), "a", 3).unwrap().bytes, b"abc");
        for (id, offset) in [("b", 3), ("a", 2), ("a", 6), ("a", u64::MAX)] {
            assert!(decode_chunk(chunk.clone(), id, offset).is_err());
        }
        let mut large = chunk;
        large.data_base64 = "a".repeat(ATTACHMENT_CHUNK_BYTES.div_ceil(3) * 4 + 1);
        assert!(decode_chunk(large, "a", 3).is_err());
    }

    #[cfg(feature = "iroh-client")]
    #[test]
    fn upload_quanta_fit_the_actual_iroh_envelope() {
        use kanto_iroh_transport::{
            application::{ApplicationRequest, MAX_REQUEST_BYTES},
            ControlRequest, PROTOCOL_VERSION,
        };
        // Worst JSON byte-array expansion and the widest possible offset.
        let data = "z".repeat(ATTACHMENT_CHUNK_BYTES.div_ceil(3) * 4);
        let body = serde_json::to_vec(&json!({"project_directory_id":"p".repeat(256),"id":"i".repeat(80),"offset":u64::MAX,"data_base64":data})).unwrap();
        let request = ApplicationRequest {
            auth: ControlRequest {
                protocol_version: PROTOCOL_VERSION,
                device_id: "d".repeat(80),
                device_secret: [255; 32],
            },
            method: "POST".into(),
            path: "/api/attachments/append".into(),
            content_type: "application/json".into(),
            body,
        };
        request.validate().unwrap();
        assert!(serde_json::to_vec(&request).unwrap().len() < MAX_REQUEST_BYTES);
    }
}
