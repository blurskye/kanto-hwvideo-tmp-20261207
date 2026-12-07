//! Completed downloads move from `incoming/` to their retained id before becoming ready.
//! Ready files survive a restart; interrupted downloads fail instead of resuming.
use super::profiles::{self, Dirs};
use crate::{
    attachments::{blob_store::BlobStore, service as attachments, Failure},
    identity::caller::AuthenticatedCaller,
    identity::Principal,
    resources::RuntimeLifecycle,
    runs::{
        cancellation::ensure_not_cancelled, lifecycle::parse_status,
        service::require_current_authority,
    },
    storage::db::{
        queries::{
            attachments as attachment_queries, browser as queries,
            runs::{lifecycle as run_queries, original_authority},
            tool_policy_settings,
        },
        Database, Transaction,
    },
};
use anyhow::{anyhow, ensure, Context as _};
use kanto_contracts::{
    attachments::{Attachment, UploadStart},
    browser::*,
    runs::RunLifecycleState,
};
use sha2::{Digest, Sha256};
use std::{
    collections::HashSet,
    io::Read,
    path::{Path, PathBuf},
};

// Each system's way to open, move and remove download files without following links.
#[cfg(unix)]
#[path = "downloads/unix.rs"]
mod files;
#[cfg(windows)]
#[path = "downloads/windows.rs"]
mod files;
pub(super) use files::{create_file_in, open_file_in};
use files::{
    download_dir, empty_dir, holds_file, incoming_in, is_missing, open_file_at, remove_entry,
    remove_file_at, remove_others, rename_new, sync, Folder,
};

/// The folder the browser writes in-progress downloads into. Only the runtime reads it.
const INCOMING: &str = "incoming";
/// Copy buffer. Large downloads are streamed, never read whole.
pub(super) const COPY_BLOCK: usize = 64 * 1024;
/// Longest reason kept for a failed download. The browser's text is never shown unbounded.
pub(super) const DETAIL_LIMIT: usize = 200;
const SAVE_FAILED: &str = "The download could not be saved.";
const INTERRUPTED: &str = "The browser stopped before this download finished.";
const MISSING: &str = "The downloaded file is missing. Discard it and download again.";

/// Where a save lands: one project, optionally one chat, and the run that asked, if any.
pub(crate) struct Target<'a> {
    pub(crate) project: &'a str,
    pub(crate) chat: Option<i64>,
    pub(crate) run: Option<&'a str>,
}

/// Who saves a download. A person's save needs that person's session at every check. An
/// agent's save needs its run still executing and the owner's full grant. Both are checked
/// before the copy, after it and inside the commit, so a revocation that arrives during the
/// copy stops the save before anything is mapped or published.
pub(crate) enum Saver<'a> {
    Person(&'a AuthenticatedCaller),
    Agent {
        run: &'a str,
        lifecycle: &'a RuntimeLifecycle,
        authority: Option<crate::projects::effect::LiveAuthority>,
        policy_revision: i64,
        grant_allows: fn(BrowserGrant) -> bool,
    },
}

impl Saver<'_> {
    /// The checks that may wait for the runtime or the database, so they run before the writer.
    pub(super) async fn check(
        &self,
        database: &Database,
        owner: &str,
        profile: &str,
    ) -> BrowserResult<()> {
        match self {
            Saver::Person(caller) => caller
                .verify()
                .await
                .map_err(|_| BrowserError::Unauthorized),
            Saver::Agent {
                run,
                lifecycle,
                authority,
                grant_allows,
                ..
            } => {
                if let Some(authority) = authority {
                    authority().await.map_err(|_| BrowserError::Unauthorized)?;
                }
                ensure_not_cancelled(database, run, lifecycle)
                    .await
                    .map_err(|_| BrowserError::Unauthorized)?;
                require_current_authority(database, run)
                    .await
                    .map_err(|_| BrowserError::Unauthorized)?;
                let grant = queries::profile_grant(database, owner, profile)
                    .await
                    .map_err(|_| failed(SAVE_FAILED))?;
                ensure_grant(grant_allows(grant))
            }
        }
    }

    /// The same facts read inside the commit's writer, so the commit records the state it saw.
    /// A person's caller checks through this same writer. Opening a second transaction here
    /// would wait behind the writer this save already holds.
    pub(super) async fn check_in(
        &self,
        tx: &mut Transaction<'_>,
        owner: &str,
        profile: &str,
    ) -> BrowserResult<()> {
        let (run, lifecycle, policy_revision, grant_allows) = match self {
            Saver::Person(caller) => {
                return caller
                    .verify_in_transaction(tx)
                    .await
                    .map_err(|_| BrowserError::Unauthorized);
            }
            Saver::Agent {
                run,
                lifecycle,
                policy_revision,
                grant_allows,
                ..
            } => (run, lifecycle, policy_revision, grant_allows),
        };
        let stored = run_queries::agent_run_status_in(tx, run)
            .await
            .map_err(|_| failed(SAVE_FAILED))?;
        let executing = stored
            .as_deref()
            .and_then(|raw| parse_status(raw).ok())
            .is_some_and(|status| {
                matches!(
                    status,
                    RunLifecycleState::Queued | RunLifecycleState::Running
                )
            });
        if lifecycle.is_stopping() || !executing {
            return Err(BrowserError::Unauthorized);
        }
        original_authority::require_current_run_in(tx, run)
            .await
            .map_err(|_| BrowserError::Unauthorized)?;
        let policy = tool_policy_settings::load(tx, owner)
            .await
            .map_err(|_| failed(SAVE_FAILED))?;
        if policy.revision != *policy_revision {
            return Err(BrowserError::Unauthorized);
        }
        let grant = queries::profile_grant_in(tx, owner, profile)
            .await
            .map_err(|_| failed(SAVE_FAILED))?;
        ensure_grant(grant_allows(grant))
    }
}

fn ensure_grant(allowed: bool) -> BrowserResult<()> {
    if allowed {
        Ok(())
    } else {
        Err(BrowserError::NoGrant)
    }
}

struct FileInfo {
    size: u64,
    sha256: String,
}

fn now() -> anyhow::Result<i64> {
    Ok(crate::storage::unix_timestamp()? as i64)
}

fn failed(detail: &str) -> BrowserError {
    BrowserError::Failed {
        detail: detail.into(),
    }
}

pub(super) fn incoming_dir(dirs: &Dirs) -> PathBuf {
    dirs.downloads.join(INCOMING)
}

/// A name the runtime can use as one path component: no separator and no dot entries.
pub(super) fn plain_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// The file name a page suggested, cleaned for display. Download files are named by
/// their id, so this text is never used as a path.
pub(super) fn display_name(name: &str) -> String {
    let name: String = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(255)
        .collect();
    if name.trim().is_empty() {
        "download".into()
    } else {
        name
    }
}

/// A refused download can finish before cancellation reaches the helper.
pub(super) fn remove_incoming(dirs: &Dirs, basename: &str) -> anyhow::Result<()> {
    ensure!(
        plain_name(basename),
        "The browser named an invalid download file."
    );
    remove_file_at(&download_dir(&incoming_dir(dirs), false)?, basename)
}

/// Mark interrupted downloads failed at daemon startup, even for unopened profiles.
pub(crate) async fn interrupt(database: &Database) -> anyhow::Result<()> {
    queries::fail_interrupted_downloads(database, INTERRUPTED).await
}

/// Start of a browser session: downloads still in progress fail, scratch files go, and
/// any file without a ready record is removed. Ready files are kept for their owner.
pub(crate) async fn recover(
    database: &Database,
    owner: &str,
    profile: &str,
    dirs: &Dirs,
) -> anyhow::Result<()> {
    let directory = download_dir(&dirs.downloads, true)?;
    let incoming = incoming_in(&directory, INCOMING)?;
    // The parent of the incoming directory may also have just been created.
    sync(&directory)?;
    queries::fail_downloads_in_progress(database, owner, profile, INTERRUPTED, now()?).await?;
    empty_dir(&incoming)?;
    let mut keep: HashSet<String> = queries::ready_download_ids(database, owner, profile)
        .await?
        .into_iter()
        .collect();
    let mut missing = Vec::new();
    for id in &keep {
        if !(valid_download_id(id) && holds_file(&directory, id)?) {
            missing.push(id.clone());
        }
    }
    for id in missing {
        queries::fail_missing_download(database, owner, profile, &id, MISSING, now()?).await?;
        keep.remove(&id);
    }
    for id in queries::pending_discards(database, owner, profile).await? {
        if !valid_download_id(&id) {
            continue;
        }
        if remove_entry(&directory, id.as_str()).is_ok() && sync(&directory).is_ok() {
            queries::finish_discard(database, owner, profile, &id).await?;
        }
        // Only the pending-discard cleanup may remove this entry and clear its row.
        keep.insert(id);
    }
    // An unreferenced file can be retried on the next start.
    remove_others(&directory, |name| name == INCOMING || keep.contains(name))
}

/// End of a browser session. Downloads still in progress fail, and scratch files go.
/// Ready files stay. A failed write here is repeated by the next start's recovery.
pub(crate) async fn stop(database: &Database, owner: &str, profile: &str, dirs: &Dirs) {
    if let Ok(time) = now() {
        let _ =
            queries::fail_downloads_in_progress(database, owner, profile, INTERRUPTED, time).await;
    }
    if let Ok(incoming) = download_dir(&incoming_dir(dirs), false) {
        let _ = empty_dir(&incoming);
    }
}

/// Records a download the browser just began. `None` means the owner already holds the
/// maximum number of unsaved downloads for this profile.
pub(crate) async fn start(
    database: &Database,
    owner: &str,
    profile: &str,
    run: Option<&str>,
    name: &str,
) -> anyhow::Result<Option<String>> {
    let id = format!("dl_{:032x}", rand::random::<u128>());
    let name = display_name(name);
    let mut tx = database.write_transaction().await?;
    let started = queries::insert_download_in(
        &mut tx,
        owner,
        profile,
        &id,
        run,
        &name,
        now()?,
        MAX_UNSAVED_DOWNLOADS as i64,
    )
    .await?;
    tx.commit().await?;
    Ok(started.then_some(id))
}

/// Retains a completed download off the session task, then records its size and hash.
pub(crate) async fn finish(
    database: Database,
    dirs: Dirs,
    owner: String,
    profile: String,
    id: String,
    basename: String,
) {
    let file_id = id.clone();
    let retained = tokio::task::spawn_blocking(move || retain_file(&dirs, &file_id, &basename))
        .await
        .unwrap_or_else(|_| Err(anyhow!("The download could not be retained.")));
    let (file, directory) = match retained {
        Ok(retained) => retained,
        Err(error) => {
            fail(
                &database,
                &owner,
                &profile,
                &id,
                &format!("The download failed: {error:#}"),
            )
            .await;
            return;
        }
    };
    let recorded = async {
        queries::finish_download(
            &database,
            &owner,
            &profile,
            &id,
            file.size,
            &file.sha256,
            now()?,
        )
        .await
    }
    .await;
    if let Err(error) = &recorded {
        fail(
            &database,
            &owner,
            &profile,
            &id,
            &format!("The download failed: {error:#}"),
        )
        .await;
    }
    if matches!(recorded, Ok(false)) {
        let _ = remove_file_at(&directory, &id);
    } else if recorded.is_err() {
        // A database error can leave the update's outcome unknown. Keep the file
        // unless a fresh read confirms it is no longer needed.
        if queries::download(&database, &owner, &profile, &id)
            .await
            .is_ok_and(|record| {
                record.is_none_or(|record| {
                    matches!(
                        record.state,
                        BrowserDownloadState::Failed | BrowserDownloadState::Saved
                    )
                })
            })
        {
            let _ = remove_file_at(&directory, &id);
        }
    }
}

/// Incoming and retained files share a filesystem, so rename needs no partial copy.
fn retain_file(dirs: &Dirs, id: &str, basename: &str) -> anyhow::Result<(FileInfo, Folder)> {
    ensure!(
        plain_name(basename),
        "The browser named an invalid download file."
    );
    let incoming = download_dir(&incoming_dir(dirs), false)?;
    let result = (|| {
        let mut source = open_file_at(&incoming, basename)
            .context("The downloaded file could not be opened.")?;
        ensure!(
            source.metadata()?.is_file(),
            "The downloaded file is not a regular file."
        );
        let mut hasher = Sha256::new();
        let mut size = 0u64;
        let mut block = vec![0u8; COPY_BLOCK];
        loop {
            let read = source.read(&mut block)?;
            if read == 0 {
                break;
            }
            hasher.update(&block[..read]);
            size += read as u64;
        }
        source.sync_all()?;
        let directory = download_dir(&dirs.downloads, false)?;
        rename_new(&incoming, basename, &directory, id)?;
        if let Err(error) = sync(&directory).and_then(|()| sync(&incoming)) {
            let _ = remove_file_at(&directory, id);
            return Err(error.into());
        }
        Ok((
            FileInfo {
                size,
                sha256: data_encoding::HEXLOWER.encode(&hasher.finalize()),
            },
            directory,
        ))
    })();
    if result.is_err() {
        let _ = remove_file_at(&incoming, basename);
    }
    result
}

/// Saves a ready download as an attachment. The file is checked against its record, and
/// the attachment and the saved mapping commit together. The same download saved again
/// returns the same attachment, but only for the same project and chat.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn save(
    database: &Database,
    data_dir: &Path,
    blobs: &BlobStore,
    principal: &Principal,
    profile: &str,
    id: &str,
    target: Target<'_>,
    saver: Saver<'_>,
) -> BrowserResult<Attachment> {
    let owner = principal.user_id();
    saver.check(database, owner, profile).await?;
    let dirs = profiles::dirs(data_dir, owner, profile);
    let record = queries::download(database, owner, profile, id)
        .await
        .map_err(save_storage_failed)?
        .ok_or(BrowserError::InvalidRequest)?;
    match record.state {
        BrowserDownloadState::Saved => {
            return saved_as(database, principal, &record, &target).await;
        }
        BrowserDownloadState::Ready => {}
        _ => return Err(failed("This download is not ready to save.")),
    }
    let (Some(size), Some(sha256)) = (record.size, record.sha256.clone()) else {
        return Err(failed(SAVE_FAILED));
    };
    let directory = download_dir(&dirs.downloads, false).map_err(|_| failed(MISSING))?;
    let file = match open_file_at(&directory, id) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            saver.check(database, owner, profile).await?;
            if let Some(saved) = queries::download(database, owner, profile, id)
                .await
                .map_err(|_| failed(SAVE_FAILED))?
                .filter(|current| current.state == BrowserDownloadState::Saved)
            {
                return saved_as(database, principal, &saved, &target).await;
            }
            return Err(failed(MISSING));
        }
        Err(_) => return Err(failed(MISSING)),
    };
    if file.metadata().map_err(save_storage_failed)?.len() != size {
        return Err(failed(
            "The downloaded file does not match its record. Discard it and download again.",
        ));
    }
    let start = UploadStart {
        project_directory_id: target.project.into(),
        chat_id: target.chat,
        name: record.name.clone(),
        content_type: "application/octet-stream".into(),
        size,
    };
    let upload = attachments::Upload::parse(start).map_err(attachment_failure)?;
    let prepared = attachments::prepare(database, data_dir, blobs, principal, upload, file, sha256)
        .await
        .map_err(attachment_failure)?;
    // The copy can take long enough for the session to end or the grant to change, so the
    // save is rechecked before the writer that makes it real.
    saver.check(database, owner, profile).await?;
    let mut tx = database
        .write_transaction()
        .await
        .map_err(save_storage_failed)?;
    saver.check_in(&mut tx, owner, profile).await?;
    // The directory, the chat and this download are read inside the writer, as they are now.
    check_target_in(&mut tx, owner, &target).await?;
    match queries::download_in(&mut tx, owner, profile, id)
        .await
        .map_err(save_storage_failed)?
    {
        // A concurrent save committed first. Its attachment is the answer, not a second copy.
        Some(current) if current.state == BrowserDownloadState::Saved => {
            drop(tx);
            return saved_as(database, principal, &current, &target).await;
        }
        Some(current) if current.state == BrowserDownloadState::Ready => {}
        _ => return Err(failed("This download is not ready to save.")),
    }
    attachment_queries::insert_scoped_attachment_in(
        &mut tx,
        owner,
        &prepared.attachment,
        attachment_queries::BlobPointer {
            backend_id: &prepared.location.backend_id,
            object_key: &prepared.location.object_key,
            stored_size: prepared.location.stored_size,
        },
        target.run,
    )
    .await
    .map_err(attachment_failure)?;
    let mapped = queries::mark_download_saved_in(
        &mut tx,
        owner,
        profile,
        id,
        &prepared.attachment.file.id,
        now().map_err(save_storage_failed)?,
    )
    .await
    .map_err(save_storage_failed)?;
    ensure_saved_target(mapped, || failed(SAVE_FAILED))?;
    // Once the commit may have happened, the caller cannot tell whether it did, so the
    // outcome is unknown. A retry of the same save returns the same attachment.
    tx.commit().await.map_err(|_| BrowserError::UnknownOutcome {
        detail: "The save may or may not have been recorded. Save the same download again; it returns the same attachment.".into(),
    })?;
    let _ = remove_file_at(&directory, id);
    Ok(prepared.attachment)
}

/// The attachment a saved download already maps to, when the request names the same
/// project and chat. Any other target is refused rather than given a second copy.
async fn saved_as(
    database: &Database,
    principal: &Principal,
    record: &queries::DownloadRecord,
    target: &Target<'_>,
) -> BrowserResult<Attachment> {
    let attachment_id = record.attachment_id.as_deref().ok_or(failed(SAVE_FAILED))?;
    let attachment = attachments::scoped(database, principal, target.project, attachment_id)
        .await
        .map_err(|_| failed("This download was already saved to another project."))?;
    if attachment.chat_id != target.chat {
        return Err(failed("This download was already saved to another chat."));
    }
    Ok(attachment)
}

pub(super) async fn check_target_in(
    tx: &mut Transaction<'_>,
    owner: &str,
    target: &Target<'_>,
) -> BrowserResult<()> {
    let directory_ok = attachment_queries::directory_owned_in(tx, owner, target.project)
        .await
        .map_err(save_storage_failed)?;
    ensure_saved_target(directory_ok, || {
        attachment_failure(Failure::Forbidden.into())
    })?;
    if let Some(chat) = target.chat {
        let chat_ok = attachment_queries::chat_output_allowed(tx, owner, chat, target.project)
            .await
            .map_err(save_storage_failed)?;
        ensure_saved_target(chat_ok, || {
            failed("Choose a chat in that project, then try again.")
        })?;
    }
    Ok(())
}

fn ensure_saved_target(ok: bool, refused: impl FnOnce() -> BrowserError) -> BrowserResult<()> {
    if ok {
        Ok(())
    } else {
        Err(refused())
    }
}

fn attachment_failure(error: anyhow::Error) -> BrowserError {
    match error.downcast_ref::<Failure>() {
        Some(Failure::Forbidden) => failed("Choose a different project to save into."),
        Some(Failure::Invalid) => failed("This download cannot be saved as an attachment."),
        None => save_storage_failed(error),
    }
}

fn save_storage_failed(error: impl std::fmt::Display) -> BrowserError {
    tracing::warn!(%error, "Browser download save failed");
    failed(SAVE_FAILED)
}

/// Removes an unsaved download. Keep its record if the file cannot be removed so the
/// owner can retry, including while the browser remains closed.
pub(crate) async fn discard(
    database: &Database,
    data_dir: &Path,
    owner: &str,
    profile: &str,
    id: &str,
    caller: Option<&AuthenticatedCaller>,
) -> BrowserResult<()> {
    let dirs = profiles::dirs(data_dir, owner, profile);
    let discard_failed = || failed("The download could not be discarded.");
    let mut tx = database
        .write_transaction()
        .await
        .map_err(|_| discard_failed())?;
    if let Some(caller) = caller {
        caller
            .verify_in_transaction(&mut tx)
            .await
            .map_err(|_| BrowserError::Unauthorized)?;
    } else if queries::profile_grant_in(&mut tx, owner, profile)
        .await
        .map_err(|_| discard_failed())?
        != BrowserGrant::Full
    {
        return Err(BrowserError::NoGrant);
    }
    let pending = queries::begin_discard_in(&mut tx, owner, profile, id)
        .await
        .map_err(|_| discard_failed())?;
    if pending {
        // Once there is no Ready row, a crash or sync failure cannot advertise a
        // file that was already removed. The pending row remains available to retry.
        tx.commit().await.map_err(|_| discard_failed())?;
        match download_dir(&dirs.downloads, false) {
            Ok(dir) => remove_discarded_file(&dir, id).map_err(|_| discard_failed())?,
            Err(error) if is_missing(&error) => {}
            Err(_) => return Err(discard_failed()),
        }
        return queries::finish_discard(database, owner, profile, id)
            .await
            .map_err(|_| discard_failed());
    }
    let record = queries::download_in(&mut tx, owner, profile, id)
        .await
        .map_err(|_| discard_failed())?;
    match record.map(|record| record.state) {
        Some(BrowserDownloadState::Downloading) => {
            Err(failed("This download is still in progress."))
        }
        Some(BrowserDownloadState::Saved) => Err(failed("Saved downloads stay in attachments.")),
        _ => Err(BrowserError::InvalidRequest),
    }
}

fn remove_discarded_file(dir: &Folder, id: &str) -> anyhow::Result<()> {
    remove_file_at(dir, id)?;
    Ok(sync(dir)?)
}

/// A download the browser ended without a file. The reason is kept, bounded.
pub(crate) async fn fail(database: &Database, owner: &str, profile: &str, id: &str, detail: &str) {
    let detail: String = detail.chars().take(DETAIL_LIMIT).collect();
    if let Ok(time) = now() {
        let _ = queries::fail_download(database, owner, profile, id, &detail, time).await;
    }
}

/// The owner's downloads for one profile: unsaved ones and pending discards, then at
/// most 64 finished or saved ones.
pub(crate) async fn list(
    database: &Database,
    owner: &str,
    profile: &str,
) -> BrowserResult<Vec<BrowserDownload>> {
    let records = queries::list_downloads(database, owner, profile)
        .await
        .map_err(|_| failed("The downloads could not be read."))?;
    Ok(records.into_iter().map(download_view).collect())
}

/// People can also save or discard ready files whose profiles are no longer listed.
/// Those profiles are not reopened, and their old agent grants are not restored.
pub(crate) async fn list_for_owner(
    database: &Database,
    owner: &str,
    profile: &str,
) -> BrowserResult<Vec<BrowserDownload>> {
    let mut downloads = list(database, owner, profile).await?;
    let unlisted = queries::unlisted_ready_downloads(database, owner, profile)
        .await
        .map_err(|_| failed("The downloads could not be read."))?;
    let first_finished = downloads
        .iter()
        .position(|download| {
            matches!(
                download.state,
                BrowserDownloadState::Failed | BrowserDownloadState::Saved
            )
        })
        .unwrap_or(downloads.len());
    drop(downloads.splice(
        first_finished..first_finished,
        unlisted.into_iter().map(download_view),
    ));
    Ok(downloads)
}

fn download_view(record: queries::DownloadRecord) -> BrowserDownload {
    BrowserDownload {
        id: record.id,
        profile: record.profile,
        name: record.name,
        state: record.state,
        size: record.size,
        detail: record.detail,
        attachment_id: record.attachment_id,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dirs_in(root: &Path) -> Dirs {
        Dirs {
            profile: root.join("profile"),
            home: root.join("home"),
            downloads: root.join("downloads"),
        }
    }

    #[test]
    fn retained_downloads_match_their_records() {
        let root =
            std::env::temp_dir().join(format!("kanto-downloads-{:x}", rand::random::<u64>()));
        let dirs = dirs_in(&root);
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        std::fs::write(incoming_dir(&dirs).join("browser-name"), b"hello download").unwrap();
        let id = "dl_00000000000000000000000000000001";
        let (copied, _) = retain_file(&dirs, id, "browser-name").unwrap();
        assert_eq!(copied.size, 14);
        assert_eq!(
            copied.sha256,
            data_encoding::HEXLOWER.encode(&Sha256::digest(b"hello download"))
        );
        assert_eq!(
            std::fs::read(dirs.downloads.join(id)).unwrap(),
            b"hello download"
        );
        assert!(!incoming_dir(&dirs).join("browser-name").exists());
        std::fs::write(incoming_dir(&dirs).join("browser-name"), b"replacement").unwrap();
        assert!(retain_file(&dirs, id, "browser-name").is_err());
        assert!(!incoming_dir(&dirs).join("browser-name").exists());
        assert_eq!(
            std::fs::read(dirs.downloads.join(id)).unwrap(),
            b"hello download"
        );
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_incoming_is_never_followed() {
        let root =
            std::env::temp_dir().join(format!("kanto-downloads-{:x}", rand::random::<u64>()));
        let dirs = dirs_in(&root);
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        let secret = root.join("secret");
        std::fs::write(&secret, b"not a download").unwrap();
        std::os::unix::fs::symlink(&secret, incoming_dir(&dirs).join("linked")).unwrap();
        let id = "dl_00000000000000000000000000000002";
        assert!(retain_file(&dirs, id, "linked").is_err());
        assert!(!dirs.downloads.join(id).exists());
        assert!(secret.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn names_are_display_text_not_paths() {
        assert_eq!(display_name("../../etc/passwd"), "passwd");
        assert_eq!(display_name("  "), "download");
        assert!(!plain_name("../x"));
        assert!(plain_name("abc"));
    }
}

#[cfg(test)]
mod lifecycle_tests {
    use super::*;
    use crate::{
        identity::caller::AuthenticatedCaller,
        identity::Principal,
        resources::RuntimeResources,
        storage::{
            db::{
                migrations::canonical,
                test_support::{seed_user, Fixture},
            },
            installed::DurableStore,
        },
    };

    async fn database() -> Fixture {
        let fixture = Fixture::canonical().await;
        canonical::migrate(&fixture.database).await.unwrap();
        fixture
    }

    fn target(project: &str) -> Target<'_> {
        Target {
            project,
            chat: None,
            run: None,
        }
    }

    /// The owner's installed runtime, signed in. Its caller is the one browser ingress captures,
    /// so each save check reads this session's real state.
    struct Installed {
        root: PathBuf,
        resources: RuntimeResources,
        caller: AuthenticatedCaller,
        token: String,
    }

    impl Drop for Installed {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    async fn installed() -> Installed {
        let root =
            std::env::temp_dir().join(format!("kanto-browser-save-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let url = format!("sqlite://{}", root.join("installed.sqlite3").display());
        let issued = crate::storage::unix_timestamp().unwrap() as i64;
        let store = DurableStore::connect_at(&url, &root).await.unwrap();
        store
            .identity()
            .create_initial_admin("owner-a", "owner-a", "fixture", issued)
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store, &root).unwrap();
        let session = resources
            .store
            .identity()
            .issue_session("owner-a", issued)
            .await
            .unwrap();
        let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
            .await
            .unwrap();
        Installed {
            root,
            resources,
            caller,
            token: session.token,
        }
    }

    /// Two projects the owner can save into. The owner's row must already exist.
    async fn two_projects(database: &Database) {
        sqlx::query("insert into workspaces(id,principal_id,label,path,device,inode) values('dir-a','owner-a','A','/disposable/a','dev','1'),('dir-b','owner-a','B','/disposable/b','dev','2')")
            .execute(database.sqlite_pool().expect("SQLite fixture"))
            .await
            .unwrap();
    }

    /// The owner, with two projects a save can target.
    async fn owner_with_projects(database: &Database) {
        seed_user(database, "owner-a").await;
        two_projects(database).await;
    }

    /// A download the browser finished: its bytes are in the profile and its record is ready.
    async fn ready_download(database: &Database, dirs: &Dirs, owner: &str, bytes: &[u8]) -> String {
        let id = start(database, owner, "sandbox", None, "report.pdf")
            .await
            .unwrap()
            .unwrap();
        std::fs::write(dirs.downloads.join(&id), bytes).unwrap();
        let sha256 = data_encoding::HEXLOWER.encode(&Sha256::digest(bytes));
        assert!(queries::finish_download(
            database,
            owner,
            "sandbox",
            &id,
            bytes.len() as u64,
            &sha256,
            2
        )
        .await
        .unwrap());
        id
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn recovery_and_stop_do_not_follow_a_symlinked_incoming_directory() {
        let fixture = database().await;
        let dirs = profiles::dirs(&fixture.root, "owner-a", "sandbox");
        profiles::ensure_private(&dirs.downloads).unwrap();
        let unrelated = fixture.root.join("unrelated");
        std::fs::create_dir(&unrelated).unwrap();
        let kept = unrelated.join("kept");
        std::fs::write(&kept, b"keep").unwrap();
        std::os::unix::fs::symlink(&unrelated, incoming_dir(&dirs)).unwrap();

        assert!(recover(&fixture.database, "owner-a", "sandbox", &dirs)
            .await
            .is_err());
        stop(&fixture.database, "owner-a", "sandbox", &dirs).await;
        assert_eq!(std::fs::read(kept).unwrap(), b"keep");
    }

    #[tokio::test]
    async fn refused_completed_download_is_removed_without_touching_other_files() {
        let fixture = database().await;
        let dirs = profiles::dirs(&fixture.root, "owner-a", "sandbox");
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        for _ in 0..MAX_UNSAVED_DOWNLOADS {
            assert!(start(&fixture.database, "owner-a", "sandbox", None, "kept")
                .await
                .unwrap()
                .is_some());
        }
        assert!(
            start(&fixture.database, "owner-a", "sandbox", None, "refused")
                .await
                .unwrap()
                .is_none()
        );
        std::fs::write(incoming_dir(&dirs).join("refused"), b"rejected").unwrap();
        std::fs::write(dirs.downloads.join("kept"), b"retained").unwrap();
        remove_incoming(&dirs, "refused").unwrap();
        assert!(!incoming_dir(&dirs).join("refused").exists());
        assert!(remove_incoming(&dirs, "../kept").is_err());
        assert_eq!(
            std::fs::read(dirs.downloads.join("kept")).unwrap(),
            b"retained"
        );
    }

    #[tokio::test]
    async fn a_daemon_restart_fails_downloads_without_reopening_the_browser() {
        const NAME: &str = "browser::downloads::lifecycle_tests::a_daemon_restart_fails_downloads_without_reopening_the_browser";
        let Some(root) = std::env::var_os("KANTO_BROWSER_RESTART_FIXTURE") else {
            let root = std::env::temp_dir().join(format!(
                "kanto-browser-restart-%20?-{}",
                uuid::Uuid::new_v4()
            ));
            std::fs::create_dir(&root).unwrap();
            let root = root.canonicalize().unwrap();
            let url = crate::storage::installed::local_sqlite_url(&root).unwrap();
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args(["--exact", NAME, "--nocapture"])
                .env("KANTO_BROWSER_RESTART_FIXTURE", &root)
                .env("KANTO_DATABASE_URL", url)
                .env_remove("KANTO_STORAGE_PATH")
                .env_remove("KANTO_STORAGE_KIND")
                .status()
                .unwrap();
            let _ = std::fs::remove_dir_all(&root);
            assert!(
                status.success(),
                "the isolated browser restart fixture failed"
            );
            return;
        };
        let root = PathBuf::from(root).canonicalize().unwrap();
        assert!(std::fs::read_dir(&root).unwrap().next().is_none());
        let expected = root.join("kanto.sqlite3");
        let url = std::env::var("KANTO_DATABASE_URL").unwrap();
        let resolved = crate::storage::db::canonical_sqlite_file_from_url(&url).unwrap();
        assert_eq!(resolved.as_deref(), Some(expected.as_path()));
        let resources = RuntimeResources::open(&root).await.unwrap();
        assert_eq!(resources.store.sqlite_file(), Some(expected.as_path()));
        let database = &resources.store.database;
        let dirs = profiles::dirs(&root, "owner-a", "sandbox");
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        let interrupted = start(database, "owner-a", "sandbox", None, "partial.bin")
            .await
            .unwrap()
            .unwrap();
        let kept = ready_download(database, &dirs, "owner-a", b"finished").await;
        drop(resources);

        let restarted = RuntimeResources::open(&root).await.unwrap();
        assert_eq!(restarted.store.sqlite_file(), Some(expected.as_path()));
        let downloads = list(&restarted.store.database, "owner-a", "sandbox")
            .await
            .unwrap();
        let stopped = downloads
            .iter()
            .find(|download| download.id == interrupted)
            .unwrap();
        assert_eq!(stopped.state, BrowserDownloadState::Failed);
        assert_eq!(stopped.detail.as_deref(), Some(INTERRUPTED));
        let ready = downloads
            .iter()
            .find(|download| download.id == kept)
            .unwrap();
        assert_eq!(ready.state, BrowserDownloadState::Ready);
        assert_eq!(
            std::fs::read(dirs.downloads.join(&kept)).unwrap(),
            b"finished"
        );
    }

    #[tokio::test]
    async fn a_restart_fails_interrupted_downloads_and_keeps_ready_files() {
        let fixture = database().await;
        let database = &fixture.database;
        let dirs = profiles::dirs(&fixture.root, "owner-a", "sandbox");
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        let interrupted = start(database, "owner-a", "sandbox", None, "partial.bin")
            .await
            .unwrap()
            .unwrap();
        let kept = ready_download(database, &dirs, "owner-a", b"finished").await;
        let missing = ready_download(database, &dirs, "owner-a", b"lost").await;
        std::fs::remove_file(dirs.downloads.join(&missing)).unwrap();
        let orphan = "dl_00000000000000000000000000000009";
        std::fs::write(dirs.downloads.join(orphan), b"no record").unwrap();
        std::fs::write(incoming_dir(&dirs).join("left-over"), b"scratch").unwrap();

        recover(database, "owner-a", "sandbox", &dirs)
            .await
            .unwrap();

        let stopped = queries::download(database, "owner-a", "sandbox", &interrupted)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stopped.state, BrowserDownloadState::Failed);
        assert_eq!(stopped.detail.as_deref(), Some(INTERRUPTED));
        let ready = queries::download(database, "owner-a", "sandbox", &kept)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ready.state, BrowserDownloadState::Ready);
        assert_eq!(
            std::fs::read(dirs.downloads.join(&kept)).unwrap(),
            b"finished"
        );
        let lost = queries::download(database, "owner-a", "sandbox", &missing)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(lost.state, BrowserDownloadState::Failed);
        assert_eq!(lost.detail.as_deref(), Some(MISSING));
        assert!(!dirs.downloads.join(orphan).exists());
        assert!(!incoming_dir(&dirs).join("left-over").exists());
    }

    #[tokio::test]
    async fn a_stop_settles_downloads_in_progress_and_keeps_ready_ones() {
        let fixture = database().await;
        let database = &fixture.database;
        let dirs = profiles::dirs(&fixture.root, "owner-a", "sandbox");
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        let running = start(database, "owner-a", "sandbox", None, "later.bin")
            .await
            .unwrap()
            .unwrap();
        let kept = ready_download(database, &dirs, "owner-a", b"done").await;
        std::fs::write(incoming_dir(&dirs).join("partial"), b"half").unwrap();

        stop(database, "owner-a", "sandbox", &dirs).await;

        let stopped = queries::download(database, "owner-a", "sandbox", &running)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(stopped.state, BrowserDownloadState::Failed);
        let ready = queries::download(database, "owner-a", "sandbox", &kept)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(ready.state, BrowserDownloadState::Ready);
        assert!(dirs.downloads.join(&kept).exists());
        assert!(std::fs::read_dir(incoming_dir(&dirs))
            .unwrap()
            .next()
            .is_none());
    }

    #[tokio::test]
    async fn discard_refuses_a_download_in_progress_and_removes_an_unsaved_one() {
        let fixture = database().await;
        let database = &fixture.database;
        let dirs = profiles::dirs(&fixture.root, "owner-a", "sandbox");
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        let running = start(database, "owner-a", "sandbox", None, "later.bin")
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(
            discard(
                database,
                &fixture.root,
                "owner-a",
                "sandbox",
                &running,
                None
            )
            .await,
            Err(BrowserError::Failed { .. })
        ));
        let kept = ready_download(database, &dirs, "owner-a", b"bytes").await;
        // Another owner cannot name this download, even knowing its id.
        assert!(matches!(
            discard(database, &fixture.root, "owner-b", "sandbox", &kept, None).await,
            Err(BrowserError::InvalidRequest)
        ));
        let retained = dirs.downloads.join(&kept);
        let backup = fixture.root.join("retained-backup");
        std::fs::rename(&retained, &backup).unwrap();
        // A directory at the retained pathname makes the file unlink fail.
        std::fs::create_dir(&retained).unwrap();
        assert!(matches!(
            discard(database, &fixture.root, "owner-a", "sandbox", &kept, None).await,
            Err(BrowserError::Failed { .. })
        ));
        let listed = list(database, "owner-a", "sandbox").await.unwrap();
        let pending = listed.iter().find(|download| download.id == kept).unwrap();
        assert_eq!(pending.state, BrowserDownloadState::Failed);

        std::fs::remove_dir(&retained).unwrap();
        std::fs::rename(&backup, &retained).unwrap();
        discard(database, &fixture.root, "owner-a", "sandbox", &kept, None)
            .await
            .unwrap();
        assert!(queries::download(database, "owner-a", "sandbox", &kept)
            .await
            .unwrap()
            .is_none());
        assert!(!dirs.downloads.join(&kept).exists());
    }

    #[tokio::test]
    async fn saving_maps_a_ready_download_to_one_attachment_in_its_project() {
        let fixture = installed().await;
        let database = &fixture.resources.store.database;
        two_projects(database).await;
        let dirs = profiles::dirs(&fixture.root, "owner-a", "sandbox");
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        let blobs = BlobStore::new(fixture.root.join("blobs")).unwrap();
        let principal = Principal::verified("owner-a".into(), "admin".into());
        let id = ready_download(database, &dirs, "owner-a", b"quarterly").await;
        let caller = &fixture.caller;

        let first = save(
            database,
            &fixture.root,
            &blobs,
            &principal,
            "sandbox",
            &id,
            target("dir-a"),
            Saver::Person(caller),
        )
        .await
        .unwrap();
        assert_eq!(first.file.name, "report.pdf");
        assert_eq!(first.file.size, 9);
        // The same download saved again answers with the same attachment.
        let again = save(
            database,
            &fixture.root,
            &blobs,
            &principal,
            "sandbox",
            &id,
            target("dir-a"),
            Saver::Person(caller),
        )
        .await
        .unwrap();
        assert_eq!(again.file.id, first.file.id);
        // Another project is refused rather than given a second copy.
        assert!(save(
            database,
            &fixture.root,
            &blobs,
            &principal,
            "sandbox",
            &id,
            target("dir-b"),
            Saver::Person(caller)
        )
        .await
        .is_err());
        let saved = queries::download(database, "owner-a", "sandbox", &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.state, BrowserDownloadState::Saved);
        assert_eq!(saved.attachment_id.as_deref(), Some(first.file.id.as_str()));
        assert!(!dirs.downloads.join(&id).exists());
        // A saved download is kept as its attachment, so discarding it is refused.
        assert!(
            discard(database, &fixture.root, "owner-a", "sandbox", &id, None)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn a_person_whose_session_ends_before_the_save_is_recorded_saves_nothing() {
        let fixture = installed().await;
        let database = &fixture.resources.store.database;
        two_projects(database).await;
        let dirs = profiles::dirs(&fixture.root, "owner-a", "sandbox");
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        let blobs = BlobStore::new(fixture.root.join("blobs")).unwrap();
        let principal = Principal::verified("owner-a".into(), "admin".into());
        let id = ready_download(database, &dirs, "owner-a", b"quarterly").await;
        let caller = &fixture.caller;
        let saver = Saver::Person(caller);
        // The check before the copy holds while the session is live.
        saver.check(database, "owner-a", "sandbox").await.unwrap();
        // The session is revoked while the save waits for the writer. The writer reads the
        // revocation inside itself, so nothing is recorded.
        fixture
            .resources
            .store
            .identity()
            .revoke_session(&fixture.token)
            .await
            .unwrap();
        let mut tx = database.write_transaction().await.unwrap();
        assert!(matches!(
            saver.check_in(&mut tx, "owner-a", "sandbox").await,
            Err(BrowserError::Unauthorized)
        ));
        drop(tx);
        let refused = save(
            database,
            &fixture.root,
            &blobs,
            &principal,
            "sandbox",
            &id,
            target("dir-a"),
            Saver::Person(caller),
        )
        .await;
        assert!(matches!(refused, Err(BrowserError::Unauthorized)));
        let record = queries::download(database, "owner-a", "sandbox", &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.state, BrowserDownloadState::Ready);
        assert_eq!(record.attachment_id, None);
        assert!(dirs.downloads.join(&id).exists());
    }

    #[tokio::test]
    async fn an_agent_run_that_is_not_executing_copies_and_saves_nothing() {
        let fixture = database().await;
        let database = &fixture.database;
        owner_with_projects(database).await;
        let dirs = profiles::dirs(&fixture.root, "owner-a", "sandbox");
        profiles::ensure_private(&incoming_dir(&dirs)).unwrap();
        let blobs = BlobStore::new(fixture.root.join("blobs")).unwrap();
        let principal = Principal::verified("owner-a".into(), "admin".into());
        let id = ready_download(database, &dirs, "owner-a", b"quarterly").await;
        let lifecycle = RuntimeLifecycle::new_shared();
        // No stored run is executing under this id, so the save is refused before any copy.
        let refused = save(
            database,
            &fixture.root,
            &blobs,
            &principal,
            "sandbox",
            &id,
            target("dir-a"),
            Saver::Agent {
                run: "run-missing",
                lifecycle: &lifecycle,
                authority: None,
                policy_revision: 0,
                grant_allows: BrowserGrant::allows_input,
            },
        )
        .await;
        assert!(matches!(refused, Err(BrowserError::Unauthorized)));
        let record = queries::download(database, "owner-a", "sandbox", &id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(record.state, BrowserDownloadState::Ready);
        assert!(std::fs::read_dir(fixture.root.join("blobs"))
            .unwrap()
            .next()
            .is_none());
    }
}
