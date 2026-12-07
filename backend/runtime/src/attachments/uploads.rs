//! Runtime-owned ephemeral transfers, spooled to owner-private anonymous files.
use super::{blob_store::files, service, Failure};
use crate::{
    identity::caller::{AuthenticatedCaller, CallerRefusal},
    resources::RuntimeResources,
    storage::db::queries::credentials::named,
};
use anyhow::ensure;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::attachments::*;
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    fs::File,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::sync::{Mutex as AsyncMutex, OwnedMutexGuard, OwnedSemaphorePermit, Semaphore};

const LIFETIME: Duration = Duration::from_secs(10 * 60);
const TRANSFERS: usize = 4;

type Transfers = Mutex<HashMap<String, Arc<AsyncMutex<Option<Pending>>>>>;

pub struct Uploads {
    pending: Arc<Transfers>,
    permits: Arc<Semaphore>,
    cleanup: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

struct Pending {
    owner: String,
    metadata: service::Upload,
    file: File,
    hash: Sha256,
    offset: u64,
    touched: Instant,
    _permit: OwnedSemaphorePermit,
}

impl Default for Uploads {
    fn default() -> Self {
        Self {
            pending: Default::default(),
            permits: Arc::new(Semaphore::new(TRANSFERS)),
            cleanup: Mutex::new(None),
        }
    }
}

fn expire(transfers: &Transfers) -> anyhow::Result<()> {
    let mut map = transfers.lock().map_err(|_| Failure::Invalid)?;
    map.retain(|_, slot| {
        let Ok(mut slot) = slot.try_lock() else {
            // Active disk work owns the slot until it is finished.
            return true;
        };
        if slot
            .as_ref()
            .is_some_and(|p| p.touched.elapsed() < LIFETIME)
        {
            return true;
        }
        slot.take();
        false
    });
    Ok(())
}

fn remove(transfers: &Transfers, id: &str, slot: &mut Option<Pending>) -> anyhow::Result<()> {
    transfers.lock().map_err(|_| Failure::Invalid)?.remove(id);
    // A request already waiting on this slot must not see the removed transfer.
    slot.take();
    Ok(())
}

// In-flight writes count only against the filesystem that they allocate on.
/// Finish failed before commit and left the transfer available to retry.
#[derive(Debug)]
pub struct FinishRetry;

impl std::fmt::Display for FinishRetry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Couldn't save the file yet.")
    }
}

impl std::error::Error for FinishRetry {}

fn retry_finish(error: anyhow::Error) -> anyhow::Error {
    if error.is::<named::Denied>() || CallerRefusal::is_invalid(&error) {
        Failure::Forbidden.into()
    } else if error.is::<Failure>() {
        error
    } else {
        error.context(FinishRetry)
    }
}

async fn verify_project(caller: &AuthenticatedCaller, project: &str) -> anyhow::Result<()> {
    service::authorize(
        &caller.resources().store.database,
        caller.principal(),
        project,
    )
    .await?;
    caller.verify().await.map_err(|_| Failure::Forbidden.into())
}

fn append_end(offset: u64, declared: u64, chunk_bytes: u64) -> anyhow::Result<u64> {
    let end = offset.checked_add(chunk_bytes).ok_or(Failure::Invalid)?;
    ensure!(
        i64::try_from(end).is_ok() && (declared == 0 || end <= declared),
        Failure::Invalid
    );
    Ok(end)
}

impl Drop for Uploads {
    fn drop(&mut self) {
        if let Some(task) = self.cleanup.get_mut().unwrap().take() {
            task.abort();
        }
    }
}

impl Uploads {
    fn start_cleanup(&self) {
        let mut cleanup = self.cleanup.lock().unwrap();
        if cleanup.is_some() {
            return;
        }
        let state = Arc::downgrade(&self.pending);
        *cleanup = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let Some(state) = state.upgrade() else {
                    break;
                };
                let _ = expire(&state);
            }
        }));
    }

    async fn lock(
        &self,
        caller: &AuthenticatedCaller,
        project: &str,
        id: &str,
    ) -> anyhow::Result<OwnedMutexGuard<Option<Pending>>> {
        let slot = self
            .pending
            .lock()
            .map_err(|_| Failure::Invalid)?
            .get(id)
            .cloned()
            .ok_or(Failure::Forbidden)?;
        let slot = slot.lock_owned().await;
        let pending = slot.as_ref().ok_or(Failure::Forbidden)?;
        ensure!(
            pending.owner == caller.principal().user_id()
                && pending.metadata.project() == project
                && pending.touched.elapsed() < LIFETIME,
            Failure::Forbidden
        );
        Ok(slot)
    }

    pub async fn start(
        &self,
        resources: &RuntimeResources,
        caller: &AuthenticatedCaller,
        metadata: UploadStart,
    ) -> anyhow::Result<UploadProgress> {
        ensure!(caller.runtime_matches(resources), Failure::Forbidden);
        let metadata = service::Upload::parse(metadata)?;
        service::authorize(
            &resources.store.database,
            caller.principal(),
            metadata.project(),
        )
        .await?;
        expire(&self.pending)?;
        let permit = self.permits.clone().try_acquire_owned()?;
        let directory = resources.data_dir.join("attachment-staging");
        let (file, permit) = tokio::task::spawn_blocking(move || {
            let file = files::temporary(&directory)?;
            files::check_space(&file, 0).map_err(files::storage_error)?;
            Ok::<_, anyhow::Error>((file, permit))
        })
        .await??;
        verify_project(caller, metadata.project()).await?;
        let id = format!("upload_{:032x}", rand::random::<u128>());
        self.pending.lock().map_err(|_| Failure::Invalid)?.insert(
            id.clone(),
            Arc::new(AsyncMutex::new(Some(Pending {
                owner: caller.principal().user_id().to_owned(),
                metadata,
                file,
                hash: Sha256::new(),
                offset: 0,
                touched: Instant::now(),
                _permit: permit,
            }))),
        );
        self.start_cleanup();
        Ok(UploadProgress { id, offset: 0 })
    }

    pub async fn append(
        &self,
        resources: &RuntimeResources,
        caller: &AuthenticatedCaller,
        project: &str,
        id: &str,
        offset: u64,
        data: &str,
    ) -> anyhow::Result<UploadProgress> {
        ensure!(caller.runtime_matches(resources), Failure::Forbidden);
        ensure!(
            data.len() <= ATTACHMENT_CHUNK_BYTES.div_ceil(3) * 4,
            Failure::Invalid
        );
        let mut slot = self.lock(caller, project, id).await?;
        let chunk = STANDARD.decode(data).map_err(|_| Failure::Invalid)?;
        ensure!(
            !chunk.is_empty() && chunk.len() <= ATTACHMENT_CHUNK_BYTES,
            Failure::Invalid
        );
        let transfers = self.pending.clone();
        let id = id.to_owned();
        let caller = caller.clone();
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let pending = slot.as_mut().ok_or(Failure::Forbidden)?;
            ensure!(offset == pending.offset, Failure::Invalid);
            let end = append_end(offset, pending.metadata.size(), chunk.len() as u64)?;
            // The per-transfer lock is already held. Check again after the blocking
            // worker starts and disk space has been checked, just before writing.
            runtime.block_on(verify_project(&caller, pending.metadata.project()))?;
            if let Err(error) = files::write_all_at_with_reserve(&pending.file, &chunk, offset) {
                // A partial write is not resumable at the acknowledged offset.
                remove(&transfers, &id, &mut slot)?;
                return Err(error.into());
            }
            pending.hash.update(&chunk);
            pending.offset = end;
            pending.touched = Instant::now();
            Ok(UploadProgress { id, offset: end })
        })
        .await?
    }

    pub async fn finish(
        &self,
        resources: &RuntimeResources,
        caller: &AuthenticatedCaller,
        project: &str,
        id: &str,
    ) -> anyhow::Result<Attachment> {
        ensure!(caller.runtime_matches(resources), Failure::Forbidden);
        let mut slot = self.lock(caller, project, id).await?;
        {
            let mut tx = resources
                .store
                .database
                .transaction()
                .await
                .map_err(retry_finish)?;
            named::authorize(&mut tx, caller.principal().user_id(), Some(project), true)
                .await
                .map_err(retry_finish)?;
            caller
                .verify_in_transaction(&mut tx)
                .await
                .map_err(retry_finish)?;
        }
        let pending = slot.as_ref().ok_or(Failure::Forbidden)?;
        ensure!(
            pending.metadata.size() == 0 || pending.offset == pending.metadata.size(),
            Failure::Invalid
        );
        let resources = resources.clone();
        let caller = caller.clone();
        let transfers = self.pending.clone();
        let id = id.to_owned();
        // Own the spool through commit even if the requester disconnects. On a
        // pre-commit failure, dropping the lock leaves the bytes available for another finish.
        tokio::spawn(async move {
            let pending = slot.as_mut().ok_or(Failure::Forbidden)?;
            let database = &resources.store.database;
            if let Some(chat) = pending.metadata.chat() {
                let mut tx = database.transaction().await.map_err(retry_finish)?;
                ensure!(
                    crate::storage::db::queries::attachments::chat_output_allowed(
                        &mut tx,
                        caller.principal().user_id(),
                        chat,
                        pending.metadata.project(),
                    )
                    .await
                    .map_err(retry_finish)?,
                    Failure::Forbidden
                );
            }
            let size = pending.offset;
            let mut metadata = pending.metadata.clone();
            metadata.set_size(size);
            let hash = data_encoding::HEXLOWER.encode(&pending.hash.clone().finalize());
            let file = pending
                .file
                .try_clone()
                .map_err(|error| retry_finish(error.into()))?;
            let blobs = &resources.handles.blobs;
            let (attachment, compressed) =
                service::compress(&resources.data_dir, metadata, file, hash)
                    .await
                    .map_err(retry_finish)?;
            let (location, mut staged) = blobs
                .stage_file(&attachment.sha256, compressed)
                .await
                .map_err(retry_finish)?;
            let prepared = service::Prepared {
                attachment,
                location,
            };

            let committed = loop {
                let mut tx = database.write_transaction().await.map_err(retry_finish)?;
                caller
                    .verify_in_transaction(&mut tx)
                    .await
                    .map_err(retry_finish)?;
                service::publish_prepared_in(&mut tx, caller.principal(), &prepared, None)
                    .await
                    .map_err(retry_finish)?;
                // Only link after the final checks. Comparing two large objects
                // on a collision must not hold SQLite's writer.
                if let Some(file) = staged.take() {
                    let collision = tokio::task::spawn_blocking(move || file.try_publish())
                        .await?
                        .map_err(retry_finish)?;
                    if let Some(file) = collision {
                        tx.rollback().await.map_err(retry_finish)?;
                        tokio::task::spawn_blocking(move || file.verify_existing())
                            .await?
                            .map_err(retry_finish)?;
                        continue;
                    }
                }
                break tx.commit().await;
            };
            // After attempting commit, never replay an uncertain publication.
            remove(&transfers, &id, &mut slot)?;
            committed?;
            Ok(prepared.attachment)
        })
        .await?
    }

    pub async fn cancel(
        &self,
        resources: &RuntimeResources,
        caller: &AuthenticatedCaller,
        project: &str,
        id: &str,
    ) -> anyhow::Result<()> {
        ensure!(caller.runtime_matches(resources), Failure::Forbidden);
        let mut slot = self.lock(caller, project, id).await?;
        verify_project(caller, project).await?;
        remove(&self.pending, id, &mut slot)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        identity::caller::test_support::caller,
        storage::{db::test_support::Fixture, installed::DurableStore},
    };

    async fn fixture() -> (Fixture, RuntimeResources, AuthenticatedCaller) {
        let fixture = Fixture::sqlite().await;
        let store =
            DurableStore::from_test_database(fixture.database.clone(), fixture.root.clone());
        crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
        let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
        let caller = caller(&resources, "owner").await.unwrap();
        (fixture, resources, caller)
    }
    #[test]
    fn streamed_offsets_allow_large_files_but_fit_in_storage() {
        let large = 4 * 1024 * 1024 * 1024;
        assert_eq!(append_end(large - 1, 0, 1).unwrap(), large);
        assert_eq!(append_end(large - 1, large, 1).unwrap(), large);
        assert!(append_end(i64::MAX as u64, 0, 1).is_err());
        assert!(append_end(8, 8, 1).is_err());
    }

    #[tokio::test]
    async fn expiry_closes_anonymous_spools_and_recovers_permits() {
        let root =
            std::env::temp_dir().join(format!("kanto-transfer-{:032x}", rand::random::<u128>()));
        let uploads = Uploads::default();
        uploads.pending.lock().unwrap().insert(
            "expired".into(),
            Arc::new(AsyncMutex::new(Some(Pending {
                owner: "owner".into(),
                metadata: service::Upload::parse(UploadStart {
                    project_directory_id: "project".into(),
                    chat_id: None,
                    name: "a".into(),
                    content_type: "text/plain".into(),
                    size: 1,
                })
                .unwrap(),
                file: files::temporary(&root).unwrap(),
                hash: Sha256::new(),
                offset: 0,
                touched: Instant::now() - LIFETIME,
                _permit: uploads.permits.clone().try_acquire_owned().unwrap(),
            }))),
        );
        assert_eq!(uploads.permits.available_permits(), 3);
        uploads.start_cleanup();
        tokio::time::timeout(Duration::from_secs(5), async {
            while uploads.permits.available_permits() != 4 {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert!(uploads.pending.lock().unwrap().is_empty());
        assert_eq!(uploads.permits.available_permits(), 4);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
        std::fs::remove_dir(root).unwrap();
    }
    #[test]
    fn contended_upload_operations_do_not_block_the_executor() {
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .max_blocking_threads(1)
            .build()
            .unwrap()
            .block_on(check_contended_upload_operations());
    }

    async fn check_contended_upload_operations() {
        let (fixture, resources, caller) = fixture().await;
        let project = crate::projects::Projects::new(fixture.database.clone())
            .register(caller.principal(), fixture.root.to_str().unwrap())
            .await
            .unwrap()
            .id;
        let uploads = Uploads::default();
        let metadata = UploadStart {
            project_directory_id: project.clone(),
            chat_id: None,
            name: "file".into(),
            content_type: "text/plain".into(),
            size: 1,
        };
        let upload = uploads
            .start(&resources, &caller, metadata.clone())
            .await
            .unwrap();
        let slot = uploads
            .pending
            .lock()
            .unwrap()
            .get(&upload.id)
            .unwrap()
            .clone();
        let guard = slot.lock().await;
        let baseline = Arc::strong_count(&slot);
        let (finished, cancelled, checked) = tokio::join!(
            uploads.finish(&resources, &caller, &project, &upload.id),
            uploads.cancel(&resources, &caller, &project, &upload.id),
            async {
                let checked = tokio::time::timeout(Duration::from_secs(5), async {
                    // Each contender takes a slot reference immediately before
                    // awaiting its lock. Keep driving both while probing the pool.
                    while Arc::strong_count(&slot) < baseline + 2 {
                        tokio::task::yield_now().await;
                    }
                    tokio::task::spawn_blocking(|| ()).await.unwrap();
                    assert!(uploads.start(&resources, &caller, metadata).await.is_ok());
                })
                .await;
                drop(guard);
                checked
            }
        );
        checked.expect("unrelated work must finish while the spool is locked");
        assert!(finished.is_err(), "Incomplete uploads cannot finish");
        assert!(cancelled.is_ok());
    }

    #[tokio::test]
    async fn unknown_project_cannot_allocate() {
        let (_fixture, resources, caller) = fixture().await;
        let uploads = Uploads::default();
        assert!(uploads
            .start(
                &resources,
                &caller,
                UploadStart {
                    project_directory_id: "unknown".into(),
                    chat_id: None,
                    name: "file".into(),
                    content_type: "application/octet-stream".into(),
                    size: 1,
                },
            )
            .await
            .is_err());
        assert!(uploads.pending.lock().unwrap().is_empty());
        assert!(!resources.data_dir.join("attachment-staging").exists());
    }
}
