use crate::attachments::blob_store;
use crate::attachments::codec;
use crate::attachments::Failure;
use crate::identity::Principal;
use crate::storage::db::{Database, Transaction};
use anyhow::ensure;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::attachments::{
    Attachment, AttachmentPreview, StoredAttachment, UploadStart, ATTACHMENT_CHUNK_BYTES,
    MODEL_IMAGE_BYTES,
};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, path::Path};
pub(crate) static WORKERS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);
const MAX_IMAGE_PARTS: usize = 16;
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;
pub(super) const PROMPT_ATTACHMENTS: usize = 256;

#[derive(Clone, Copy, Default)]
pub(crate) struct ImageBudget {
    parts: usize,
    bytes: u64,
}

impl ImageBudget {
    pub(crate) fn include(&mut self, size: u64) -> bool {
        if size > MODEL_IMAGE_BYTES
            || self.parts >= MAX_IMAGE_PARTS
            || size > MAX_IMAGE_BYTES - self.bytes
        {
            return false;
        }
        self.parts += 1;
        self.bytes += size;
        true
    }
}
/// Text pages fit the model's 24,000-character tool budget with room for the continuation marker.
const TEXT_PAGE_BYTES: usize = 20 * 1024;
pub async fn authorize(
    database: &Database,
    principal: &Principal,
    project_directory: &str,
) -> anyhow::Result<()> {
    ensure!(
        !project_directory.is_empty() && project_directory.len() <= 256,
        Failure::Invalid
    );
    ensure!(
        crate::identity::IdentityService::new(database.clone())
            .user_role(principal.user_id())
            .await?
            .as_deref()
            == Some("admin"),
        Failure::Forbidden
    );
    crate::projects::Projects::new(database.clone())
        .authorize(principal, project_directory)
        .await
        .map_err(|_| Failure::Forbidden)?;
    Ok(())
}

/// One authorized attachment in the caller's frozen project scope. Hidden or
/// other-principal ids fail closed rather than returning another scope's row.
pub async fn scoped(
    database: &Database,
    principal: &Principal,
    project_directory: &str,
    id: &str,
) -> anyhow::Result<Attachment> {
    authorize(database, principal, project_directory).await?;
    crate::storage::db::queries::attachments::scoped_attachment(
        database,
        principal.user_id(),
        project_directory,
        id,
    )
    .await
}

/// Find the original directory for a known attachment, even after its chat moves.
pub async fn directory(
    database: &Database,
    principal: &Principal,
    id: &str,
) -> anyhow::Result<String> {
    ensure!(!id.is_empty() && id.len() <= 80, Failure::Invalid);
    let directory = crate::storage::db::queries::attachments::historical_project(
        database,
        principal.user_id(),
        id,
    )
    .await?;
    let attachment = scoped(database, principal, &directory, id).await?;
    ensure!(!attachment.retired, Failure::Forbidden);
    Ok(directory)
}

/// Page of the caller's scoped attachments, newest first.
pub async fn list(
    database: &Database,
    principal: &Principal,
    project_directory: &str,
    after: Option<&str>,
) -> anyhow::Result<Vec<Attachment>> {
    authorize(database, principal, project_directory).await?;
    crate::storage::db::queries::attachments::list_scoped_attachment_page(
        database,
        principal.user_id(),
        project_directory,
        after,
    )
    .await
}

/// Retire one attachment while the caller still owns its directory.
pub async fn retire(
    caller: &crate::identity::caller::AuthenticatedCaller,
    project_directory: &str,
    id: &str,
) -> anyhow::Result<()> {
    use crate::storage::db::queries::attachments::{
        directory_owned_in, retire_scoped_attachment_in,
    };
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    authorize(database, principal, project_directory).await?;
    let mut tx = database.write_transaction().await?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(|_| Failure::Forbidden)?;
    ensure!(
        directory_owned_in(&mut tx, principal.user_id(), project_directory).await?,
        Failure::Forbidden
    );
    retire_scoped_attachment_in(&mut tx, principal.user_id(), project_directory, id).await?;
    tx.commit().await
}
/// Stage original bytes under the same bounds used by generated media.
pub(crate) async fn stage_bytes(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    principal: &Principal,
    request: UploadStart,
    bytes: impl FnOnce() -> anyhow::Result<Vec<u8>> + Send + 'static,
) -> anyhow::Result<Prepared> {
    let mut metadata = Upload::parse(request)?;
    authorize(database, principal, metadata.project()).await?;
    let permit = WORKERS.acquire().await?;
    let directory = data_dir.join("attachment-staging");
    let (_permit, file, size, sha256) = tokio::task::spawn_blocking(move || {
        let bytes = bytes()?;
        let size = bytes.len() as u64;
        let sha256 = data_encoding::HEXLOWER.encode(&Sha256::digest(&bytes));
        let file = blob_store::files::temporary(&directory)?;
        blob_store::files::write_all_with_reserve(&file, &bytes, size)
            .map_err(blob_store::files::storage_error)?;
        Ok::<_, anyhow::Error>((permit, file, size, sha256))
    })
    .await??;
    metadata.set_size(size);
    prepare(database, data_dir, blobs, principal, metadata, file, sha256).await
}

/// Normalized metadata shared by streamed uploads and runtime-produced files.
#[derive(Clone)]
pub(crate) struct Upload(UploadStart);

impl Upload {
    pub(crate) fn parse(mut raw: UploadStart) -> anyhow::Result<Self> {
        ensure!(
            i64::try_from(raw.size).is_ok()
                && !raw.name.trim().is_empty()
                && raw.name.len() <= 4096
                && !raw.name.chars().any(char::is_control)
                && raw.content_type.len() <= 127
                && !raw
                    .content_type
                    .chars()
                    .any(|c| c.is_control() && c != '\t')
                && raw.chat_id.is_none_or(|id| id > 0),
            Failure::Invalid
        );
        (raw.name, raw.content_type) = codec::clean_metadata(&raw.name, &raw.content_type);
        Ok(Self(raw))
    }

    pub(crate) fn project(&self) -> &str {
        &self.0.project_directory_id
    }

    pub(super) fn chat(&self) -> Option<i64> {
        self.0.chat_id
    }

    pub(crate) fn size(&self) -> u64 {
        self.0.size
    }

    pub(crate) fn set_size(&mut self, size: u64) {
        self.0.size = size;
    }
}

/// Validated metadata and stored bytes for one attachment. Nothing is visible to any
/// scope until a caller inserts it in its own transaction.
pub(crate) struct Prepared {
    pub(crate) attachment: Attachment,
    pub(crate) location: blob_store::BlobLocation,
}

/// Checks the upload and stores its compressed bytes. Callers commit the metadata.
/// Size limits for model input apply where a run reads the file, not here.
pub(crate) async fn prepare(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    principal: &Principal,
    request: Upload,
    file: std::fs::File,
    sha256: String,
) -> anyhow::Result<Prepared> {
    authorize(database, principal, request.project()).await?;
    let (attachment, compressed) = compress(data_dir, request, file, sha256).await?;
    let location = blobs.put_file(&attachment.sha256, compressed).await?;
    Ok(Prepared {
        attachment,
        location,
    })
}

pub(super) async fn compress(
    data_dir: &Path,
    request: Upload,
    mut file: std::fs::File,
    sha256: String,
) -> anyhow::Result<(Attachment, std::fs::File)> {
    let request = request.0;
    ensure!(file.metadata()?.len() == request.size, Failure::Invalid);
    let a = Attachment {
        file: StoredAttachment {
            id: format!("att_{:032x}", rand::random::<u128>()),
            name: request.name,
            content_type: request.content_type,
            size: request.size,
        },
        project_directory_id: request.project_directory_id,
        chat_id: request.chat_id,
        sha256,
        retired: false,
    };
    let directory = data_dir.join("attachment-staging");
    let expected_hash = a.sha256.clone();
    let size = a.file.size;
    let permit = WORKERS.acquire().await?;
    let compressed = tokio::task::spawn_blocking(move || {
        use std::io::{Read, Seek, Write};
        let _permit = permit;
        file.rewind()?;
        let mut compressed = blob_store::files::temporary(&directory)?;
        let mut encoder =
            zstd::stream::write::Encoder::new(blob_store::files::ReservedWriter(&compressed), 3)?;
        let mut hash = Sha256::new();
        let mut input = file.take(size + 1);
        let mut buffer = [0; 64 * 1024];
        let mut total = 0;
        loop {
            let n = input.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            total += n as u64;
            ensure!(total <= size, Failure::Invalid);
            hash.update(&buffer[..n]);
            encoder
                .write_all(&buffer[..n])
                .map_err(blob_store::files::storage_error)?;
        }
        encoder.finish().map_err(blob_store::files::storage_error)?;
        ensure!(
            total == size && data_encoding::HEXLOWER.encode(&hash.finalize()) == expected_hash,
            Failure::Invalid
        );
        compressed.rewind()?;
        Ok::<_, anyhow::Error>(compressed)
    })
    .await??;
    Ok((a, compressed))
}

/// Commits a staged attachment with its scope. The caller's admin role and project grant
/// are read in this same writer, after every wait, so a grant revoked since staging
/// publishes nothing.
pub(crate) async fn publish_prepared(
    database: &Database,
    principal: &Principal,
    prepared: Prepared,
    run: Option<&str>,
) -> anyhow::Result<Attachment> {
    let mut tx = database.write_transaction().await?;
    publish_prepared_in(&mut tx, principal, &prepared, run).await?;
    tx.commit().await?;
    Ok(prepared.attachment)
}

pub(crate) async fn publish_prepared_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    prepared: &Prepared,
    run: Option<&str>,
) -> anyhow::Result<()> {
    crate::storage::db::queries::credentials::named::authorize(
        tx,
        principal.user_id(),
        Some(prepared.attachment.project_directory_id.as_str()),
        true,
    )
    .await?;
    if let Some(chat) = prepared.attachment.chat_id {
        ensure!(
            crate::storage::db::queries::attachments::chat_output_allowed(
                tx,
                principal.user_id(),
                chat,
                &prepared.attachment.project_directory_id,
            )
            .await?,
            Failure::Forbidden
        );
    }
    insert_prepared_in(tx, principal.user_id(), prepared, run).await
}

/// Inserts a staged attachment's metadata and scope in the caller's writer. The caller
/// reads its own original proof in that writer before it calls this.
pub(crate) async fn insert_prepared_in(
    tx: &mut Transaction<'_>,
    principal: &str,
    prepared: &Prepared,
    run: Option<&str>,
) -> anyhow::Result<()> {
    crate::storage::db::queries::attachments::insert_scoped_attachment_in(
        tx,
        principal,
        &prepared.attachment,
        crate::storage::db::queries::attachments::BlobPointer {
            backend_id: &prepared.location.backend_id,
            object_key: &prepared.location.object_key,
            stored_size: prepared.location.stored_size,
        },
        run,
    )
    .await
}

/// Hashes and stages a file a run wrote to disk, without publishing its attachment.
pub(crate) async fn prepare_file(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    principal: &Principal,
    request: UploadStart,
    file: std::fs::File,
) -> anyhow::Result<Prepared> {
    let (file, sha256) = tokio::task::spawn_blocking(move || {
        use std::io::{Read, Seek};
        let mut file = file;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            hasher.update(&buffer[..read]);
        }
        file.rewind()?;
        Ok::<_, anyhow::Error>((file, data_encoding::HEXLOWER.encode(&hasher.finalize())))
    })
    .await??;
    let upload = Upload::parse(request)?;
    prepare(database, data_dir, blobs, principal, upload, file, sha256).await
}

async fn payload_file(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    a: &Attachment,
) -> anyhow::Result<std::sync::Arc<std::fs::File>> {
    let permit = WORKERS.acquire().await?;
    let inline_limit = blob_store::compressed_bound(a.file.size)?;
    let (_, _, size, inline, key, backend_id) =
        crate::storage::db::queries::attachments::attachment_payload_metadata(
            database,
            &a.file.id,
            i64::try_from(inline_limit).unwrap_or(i64::MAX),
        )
        .await?
        .ok_or(Failure::Forbidden)?;
    ensure_local_payload(&backend_id, key.as_deref())?;
    ensure!(size >= 0 && size as u64 == a.file.size, Failure::Invalid);
    let inline = if key.is_some() {
        Vec::new()
    } else {
        inline.ok_or_else(|| anyhow::anyhow!("Compressed attachment exceeds its metadata."))?
    };
    blobs
        .attachment_file(data_dir, key, inline, &a.sha256, a.file.size, permit)
        .await
}

/// A native image above the model's input bound cannot be sent with a message. Stored
/// images may be larger, so only a selected one is refused here.
fn ensure_sendable_image(attachment: &Attachment, selected: bool) -> anyhow::Result<()> {
    ensure!(
        !(selected && attachment.file.exceeds_model_image_limit()),
        "Image attachments above 20 MiB cannot be sent to the model; attach a smaller image."
    );
    Ok(())
}

/// A key recorded by the retired external object-store backend (or any other
/// non-local provenance) must never resolve through the local blob root:
/// prefix-less remote keys can be byte-identical to local content-addressed
/// keys. Inline rows and legacy rows without provenance stay readable through
/// their own bytes.
fn ensure_local_payload(backend_id: &str, key: Option<&str>) -> anyhow::Result<()> {
    ensure!(
        key.is_none() || backend_id.is_empty() || backend_id == "embedded",
        "Attachment payload was stored by the retired external backend '{backend_id}'; export or re-upload it before reading it as a local file."
    );
    Ok(())
}

async fn range(
    file: std::sync::Arc<std::fs::File>,
    offset: u64,
    limit: usize,
) -> anyhow::Result<Vec<u8>> {
    let permit = WORKERS.acquire().await?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let size = file.metadata()?.len();
        ensure!(offset <= size, Failure::Invalid);
        let length = (size - offset).min(limit as u64) as usize;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(length)?;
        bytes.resize(length, 0);
        blob_store::files::read_exact_at(&file, &mut bytes, offset)?;
        Ok(bytes)
    })
    .await?
}
/// Read an already scoped attachment once, without public range framing.
/// The caller holds a worker permit from before the scoped lookup.
pub(crate) async fn read_payload(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    attachment: &Attachment,
    limit: usize,
) -> anyhow::Result<Vec<u8>> {
    range(
        payload_file(database, data_dir, blobs, attachment).await?,
        0,
        limit,
    )
    .await
}

/// Reads one bounded chunk and returns its raw bytes and the total size.
pub async fn read_bytes(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    principal: &Principal,
    project_directory: &str,
    id: &str,
    offset: u64,
) -> anyhow::Result<(u64, Vec<u8>)> {
    authorize(database, principal, project_directory).await?;
    let a = {
        crate::storage::db::queries::attachments::scoped_attachment(
            database,
            principal.user_id(),
            project_directory,
            id,
        )
        .await?
    };
    ensure!(!a.retired, Failure::Forbidden);
    ensure!(offset <= a.file.size, Failure::Invalid);
    let bytes = range(
        payload_file(database, data_dir, blobs, &a).await?,
        offset,
        ATTACHMENT_CHUNK_BYTES,
    )
    .await?;
    Ok((a.file.size, bytes))
}
pub async fn preview(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    principal: &Principal,
    project_directory: &str,
    id: &str,
    expanded: bool,
) -> anyhow::Result<AttachmentPreview> {
    authorize(database, principal, project_directory).await?;
    let a = crate::storage::db::queries::attachments::scoped_attachment(
        database,
        principal.user_id(),
        project_directory,
        id,
    )
    .await?;
    ensure!(!a.retired, Failure::Forbidden);
    let png_base64 = if a.file.is_image() && a.file.size <= super::preview::MAX_RASTER_INPUT_BYTES {
        let file = payload_file(database, data_dir, blobs, &a).await?;
        super::preview::render(file, if expanded { 2048 } else { 256 }).await
    } else if a.file.is_video() && a.file.size <= super::preview::MAX_INPUT_BYTES {
        #[cfg(unix)]
        {
            let file = payload_file(database, data_dir, blobs, &a).await?;
            let _permit = WORKERS.acquire().await?;
            super::preview::video::render(file, &a.file.content_type, &a.sha256, expanded).await
        }
        // FFmpeg reads the file through its descriptor path, which Windows
        // does not have, so videos get no frame there.
        #[cfg(not(unix))]
        {
            None
        }
    } else {
        None
    };
    Ok(AttachmentPreview {
        id: id.into(),
        png_base64,
    })
}
pub async fn claim(
    database: &Database,
    principal: &Principal,
    project_directory: &str,
    id: &str,
) -> anyhow::Result<Attachment> {
    let hash = id.strip_prefix("att_").ok_or(Failure::Invalid)?;
    ensure!(
        matches!(hash.len(), 32 | 64) && hash.bytes().all(|v| v.is_ascii_hexdigit()),
        Failure::Invalid
    );
    let attachment = scoped(database, principal, project_directory, id).await?;
    ensure!(!attachment.retired, Failure::Forbidden);
    Ok(attachment)
}
/// Called before chat/run effects. Historical attachment references are explicitly
/// reauthorized; a shared chat or guessed content hash grants no private payload.
pub async fn freeze(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    principal: &Principal,
    request: &crate::runs::context::AdmittedRunRequest,
    include_history: bool,
) -> anyhow::Result<Vec<Attachment>> {
    let selected = &request.attachment_ids;
    let Some(project_directory) = request.project_directory_id.as_deref() else {
        ensure!(selected.is_empty(), Failure::Forbidden);
        return Ok(Vec::new());
    };
    ensure!(
        selected.len() <= PROMPT_ATTACHMENTS,
        "Too many selected attachments."
    );
    ensure!(selected.iter().all(|id| id.len() <= 80), Failure::Invalid);
    let (historical, replay_images) =
        if include_history && request.chat_id > 0 && request.fresh_retry.is_none() {
            crate::runs::context::attachment_references(database, request).await?
        } else {
            (Vec::new(), Vec::new())
        };
    let mut seen = HashSet::new();
    let ids: Vec<_> = selected
        .iter()
        .chain(&historical)
        .chain(replay_images.iter().flatten())
        .filter(|id| id.len() <= 80 && seen.insert(id.as_str()))
        .cloned()
        .collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    authorize(database, principal, project_directory).await?;
    let mut found = crate::storage::db::queries::attachments::owned_attachments(
        database,
        principal.user_id(),
        &ids,
    )
    .await?;

    let mut rows = Vec::new();
    let mut image_budget = ImageBudget::default();
    let mut seen = HashSet::new();
    for id in selected {
        let a = found.get(id).ok_or(Failure::Forbidden)?;
        ensure!(
            !a.retired && a.project_directory_id == project_directory,
            Failure::Forbidden
        );
        ensure_sendable_image(a, true)?;
        if a.file.is_image() {
            ensure!(
                image_budget.include(a.file.size),
                "Too many selected images or too much selected image data."
            );
        }
        if seen.insert(id.as_str()) {
            rows.push(a.clone());
        }
    }
    for a in &rows {
        if a.file.is_image() {
            let file = payload_file(database, data_dir, blobs, a).await?;
            super::preview::validate_image(file, &a.file.content_type).await?;
        } else if a.file.requires_utf8_on_send() {
            let file = payload_file(database, data_dir, blobs, a).await?;
            let permit = WORKERS.acquire().await?;
            let valid = tokio::task::spawn_blocking(move || {
                let _permit = permit;
                codec::validate_text(&file)
            })
            .await??;
            ensure!(valid, Failure::Invalid);
        }
    }
    // Spend the same oldest-first budget as the transcript for each replay
    // window, so every image that keeps its place there is in the manifest.
    // This turn's selected images come after the window and are already kept.
    // Freeze only one scoped record for each surviving file.
    for window in &replay_images {
        let mut budget = ImageBudget::default();
        for id in window {
            let Some(a) = found.get(id).filter(|a| !a.retired) else {
                continue;
            };
            if a.file.is_image()
                && budget.include(a.file.size)
                && rows.len() < PROMPT_ATTACHMENTS
                && seen.insert(id.as_str())
            {
                rows.push(a.clone());
            }
        }
    }

    for id in replay_images.iter().flatten() {
        found.remove(id);
    }
    let mut remaining_parts = PROMPT_ATTACHMENTS - rows.len();
    for id in historical.iter().rev() {
        if remaining_parts == 0 {
            break;
        }
        if let Some(a) = found.remove(id).filter(|a| !a.retired) {
            if seen.insert(id.as_str()) {
                remaining_parts -= 1;
                rows.push(a);
            }
        }
    }
    Ok(rows)
}

/// Resolve an attachment without opening its body. A frozen attachment is in the
/// run's manifest and stays readable after retirement, because retirement only hides
/// future reads and admissions. With `produced_by`, the root of that run may also name
/// an attachment it produced in the same project; retired produced attachments are refused.
async fn run_attachment(
    database: &Database,
    request: &crate::runs::context::AdmittedRunRequest,
    produced_by: Option<&str>,
    id: &str,
) -> anyhow::Result<Attachment> {
    let principal = request
        .execution_principal
        .as_deref()
        .ok_or(Failure::Forbidden)?;
    let project_directory = request
        .project_directory_id
        .as_deref()
        .ok_or(Failure::Forbidden)?;
    let mut frozen = request.attachments.iter().find(|a| a.file.id == id);
    let steered;
    if frozen.is_none() {
        if let Some(run) = produced_by {
            steered = crate::storage::db::queries::tasks::steering::applied_attachment(
                database, run, principal, id,
            )
            .await?;
            frozen = steered
                .as_ref()
                .filter(|file| file.project_directory_id == project_directory);
        }
    }
    ensure!(
        crate::identity::IdentityService::new(database.clone())
            .user_role(principal)
            .await?
            .as_deref()
            == Some("admin"),
        Failure::Forbidden
    );
    let a = match (frozen, produced_by) {
        (Some(frozen), _) => {
            let stored = crate::storage::db::queries::attachments::scoped_attachment(
                database,
                principal,
                &frozen.project_directory_id,
                id,
            )
            .await?;
            let owner = Principal::verified(principal.into(), "admin".into());
            authorize(database, &owner, &frozen.project_directory_id).await?;
            ensure!(
                stored.file == frozen.file && stored.sha256 == frozen.sha256,
                Failure::Forbidden
            );
            frozen.clone()
        }
        (None, Some(run)) => {
            let produced = crate::storage::db::queries::attachments::run_produced_attachment(
                database,
                principal,
                project_directory,
                run,
                id,
            )
            .await?
            .ok_or(Failure::Forbidden)?;
            ensure!(!produced.retired, Failure::Forbidden);
            produced
        }
        (None, None) => return Err(Failure::Forbidden.into()),
    };
    Ok(a)
}

/// An attachment a run may send to a browser file chooser: one in its manifest, or one
/// its root produced in the same project. Other attachments never match.
pub async fn run_upload_file(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
    id: &str,
) -> anyhow::Result<(Attachment, std::sync::Arc<std::fs::File>)> {
    let a = run_attachment(database, request, Some(run), id).await?;
    let file = payload_file(database, data_dir, blobs, &a).await?;
    Ok((a, file))
}

/// A scoped attachment for one person's browser file chooser, in the chosen project.
pub async fn scoped_upload_file(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    principal: &Principal,
    project_directory: &str,
    id: &str,
) -> anyhow::Result<(Attachment, std::sync::Arc<std::fs::File>)> {
    let a = scoped(database, principal, project_directory, id).await?;
    ensure!(!a.retired, Failure::Forbidden);
    let file = payload_file(database, data_dir, blobs, &a).await?;
    Ok((a, file))
}

pub async fn run_bytes(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    request: &crate::runs::context::AdmittedRunRequest,
    id: &str,
) -> anyhow::Result<Vec<u8>> {
    let a = run_attachment(database, request, None, id).await?;
    ensure!(
        a.file.size <= MODEL_IMAGE_BYTES,
        "Attachment exceeds the 20 MiB input limit."
    );
    let file = payload_file(database, data_dir, blobs, &a).await?;
    range(file, 0, a.file.size as usize).await
}
/// Exact bounded bytes for binary-aware tools, never an implicit transcription.
pub async fn run_base64(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    request: &crate::runs::context::AdmittedRunRequest,
    run: Option<&str>,
    id: &str,
    offset: u64,
) -> anyhow::Result<String> {
    let a = run_attachment(database, request, run, id).await?;
    let total = a.file.size;
    ensure!(offset <= total, Failure::Invalid);
    let file = payload_file(database, data_dir, blobs, &a).await?;
    let bytes = range(file, offset, 16 * 1024).await?;
    let end = offset + bytes.len() as u64;
    Ok(serde_json::json!({
        "attachment_id": id, "encoding": "base64", "offset": offset,
        "total": total, "next_offset": end, "eof": end == total,
        "data": STANDARD.encode(bytes),
    })
    .to_string())
}

pub async fn run_text(
    database: &Database,
    data_dir: &Path,
    blobs: &blob_store::BlobStore,
    request: &crate::runs::context::AdmittedRunRequest,
    run: Option<&str>,
    id: &str,
    offset: u64,
) -> anyhow::Result<String> {
    const BINARY: &str = "Binary attachment: request encoding base64 for exact bytes. Native media understanding is not implied.";
    let a = run_attachment(database, request, run, id).await?;
    ensure!(a.file.is_text(), BINARY);
    let total = a.file.size;
    ensure!(offset <= total, Failure::Invalid);
    let file = payload_file(database, data_dir, blobs, &a).await?;
    let bytes = range(file, offset, TEXT_PAGE_BYTES).await?;
    let optional_utf8 = !a.file.requires_utf8_on_send();
    // XML forbids NUL, including the bytes that would otherwise look like
    // valid UTF-8 in BOM-less UTF-16 or UTF-32 markup.
    ensure!(!optional_utf8 || !bytes.contains(&0), BINARY);
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        Err(error) if error.error_len().is_none() && offset + (bytes.len() as u64) < total => {
            std::str::from_utf8(&bytes[..error.valid_up_to()])?
        }
        Err(_) if optional_utf8 => anyhow::bail!(BINARY),
        Err(_) => return Err(Failure::Invalid.into()),
    };
    let end = offset + text.len() as u64;
    let mut result = text.to_owned();
    if end < total {
        result.push_str(&format!(
            "\n[More attachment text available; next byte offset {end}]"
        ));
    }
    Ok(result)
}

#[cfg(test)]
mod provenance_tests {
    use super::ensure_local_payload;

    #[test]
    fn legacy_inline_and_embedded_rows_resolve_locally() {
        assert!(ensure_local_payload("", None).is_ok());
        assert!(ensure_local_payload("", Some("objects/abc")).is_ok());
        assert!(ensure_local_payload("embedded", None).is_ok());
        assert!(ensure_local_payload("embedded", Some("objects/abc")).is_ok());
    }

    #[test]
    fn external_provenance_is_refused_even_with_a_prefix_less_key() {
        let error = ensure_local_payload("s3:bucket", Some("objects/abc")).unwrap_err();
        assert!(error.to_string().contains("s3:bucket"), "{error}");
        let error = ensure_local_payload("s3", Some("objects/abc")).unwrap_err();
        assert!(error.to_string().contains("s3"), "{error}");
    }
}

#[cfg(test)]
mod sendable_tests {
    use super::*;

    fn image(size: u64) -> Attachment {
        Attachment {
            file: StoredAttachment {
                id: "att_image".into(),
                name: "photo.png".into(),
                content_type: "image/png".into(),
                size,
            },
            project_directory_id: "dir-a".into(),
            chat_id: None,
            sha256: "ab".repeat(32),
            retired: false,
        }
    }

    #[test]
    fn only_a_selected_image_over_the_model_bound_is_refused() {
        assert!(ensure_sendable_image(&image(MODEL_IMAGE_BYTES + 1), true).is_err());
        assert!(ensure_sendable_image(&image(MODEL_IMAGE_BYTES), true).is_ok());
        // Stored but not selected: the file stays available; only a send is refused.
        assert!(ensure_sendable_image(&image(MODEL_IMAGE_BYTES + 1), false).is_ok());
    }
}

/// Explicit per-output save. Both source custody and destination grant are
/// checked again inside the original caller's writer. No chat/project move occurs.
pub async fn copy(
    resources: &crate::resources::RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    request: kanto_contracts::attachments::CopyAttachment,
) -> anyhow::Result<Attachment> {
    ensure!(caller.runtime_matches(resources), Failure::Forbidden);
    let database = &resources.store.database;
    let principal = caller.principal();
    authorize(database, principal, &request.source_directory_id).await?;
    authorize(database, principal, &request.target_directory_id).await?;
    ensure!(
        request.source_directory_id != request.target_directory_id && !request.id.is_empty(),
        Failure::Invalid
    );
    let projects = crate::projects::Projects::new(database.clone());
    #[cfg(unix)]
    {
        projects
            .frozen_root(principal.user_id(), &request.source_directory_id)
            .await?;
        projects
            .frozen_root(principal.user_id(), &request.target_directory_id)
            .await?;
    }
    #[cfg(not(unix))]
    anyhow::bail!(crate::projects::FILES_UNAVAILABLE);
    let id = format!(
        "att_{}",
        data_encoding::HEXLOWER.encode(&Sha256::digest(format!(
            "{}\0{}\0{}",
            principal.user_id(),
            request.id,
            request.target_directory_id
        )))
    );
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let copied = crate::storage::db::queries::attachments::copy_in(
        &mut tx,
        principal.user_id(),
        &request,
        &id,
    )
    .await?;
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    Ok(copied)
}
