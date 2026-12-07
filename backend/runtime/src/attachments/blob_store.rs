//! Immutable payload storage backed by the local filesystem of the machine
//! that owns the installation. External object storage is not a supported
//! backend; a recorded external choice is refused instead of silently
//! redirecting custody to a new local root.

use crate::credentials::store::CredentialStore;
use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

#[cfg(unix)]
pub mod files;
#[cfg(windows)]
#[path = "blob_store/files/windows.rs"]
pub mod files;
mod payloads;
pub(super) use payloads::compressed_bound;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobLocation {
    pub backend_id: String,
    pub object_key: String,
    pub stored_size: u64,
}

/// Content-addressed payloads kept in one owner-private directory. Every
/// write is atomic, every read revalidates the descriptor-relative path and
/// decompressed identity, and reads serve ranges without loading the whole
/// attachment.
#[derive(Clone)]
pub struct BlobStore {
    root: PathBuf,
    payloads: Arc<payloads::Payloads>,
    directory: Arc<files::Root>,
}

impl BlobStore {
    /// Opens (and creates) the local payload root with owner-only custody.
    pub fn new(root: impl Into<PathBuf>) -> anyhow::Result<Self> {
        let root = root.into();
        let directory = Arc::new(files::root(&root)?);
        Ok(Self {
            root,
            directory,
            payloads: Default::default(),
        })
    }

    /// Resolves the configured local payload root. A configured external
    /// backend fails closed with its recorded settings and credentials left
    /// untouched: attachments stored there are not reinterpreted as (or
    /// copied over) local files.
    pub fn from_effective_config(
        data_dir: &Path,
        credential_store: &CredentialStore,
    ) -> anyhow::Result<Self> {
        let kind = credential_store
            .effective_setting("KANTO_STORAGE_KIND", "embedded")?
            .value;
        match kind.trim() {
            "embedded" | "" => {
                let default = data_dir.join("blobs").display().to_string();
                let root = credential_store
                    .effective_setting("KANTO_STORAGE_PATH", &default)?
                    .value;
                Self::new(root)
            }
            other => anyhow::bail!(
                "Object storage backend {other:?} is not supported: Kanto stores attachments only in local files on this machine. \
                 The recorded setting, credentials and object keys were preserved. Export those objects with a compatible tool, then \
                 remove the stored storage settings before saving a local storage path."
            ),
        }
    }

    /// Called under the canonical database lease, before serving attachments.
    /// An operator can confirm the original directory once on upgrade if
    /// retained objects are already missing and cannot be restored.
    pub(crate) async fn accept_root(
        &self,
        database: &crate::storage::db::Database,
        credential_store: &CredentialStore,
        recover_root: Option<&Path>,
    ) -> anyhow::Result<()> {
        use crate::storage::db::queries::attachments::retained_local_object_keys;
        use anyhow::Context as _;
        use futures_util::{StreamExt, TryStreamExt};
        use std::time::UNIX_EPOCH;

        const LAST_ROOT: &str = "storage.last_blob_root";
        let root = self
            .root()
            .to_str()
            .context("Blob directory is not UTF-8.")?;
        // Check the opened directory, not the path on disk. Include creation
        // time when available so a recycled inode doesn't look unchanged.
        #[cfg(unix)]
        let (device, inode, metadata) = {
            use std::os::unix::fs::MetadataExt;
            let metadata = self.directory.metadata()?;
            (metadata.dev(), metadata.ino(), metadata)
        };
        #[cfg(windows)]
        let (device, inode, metadata) = self.directory.identity()?;
        let created = metadata
            .created()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        let identity = serde_json::to_string(&(root, device, inode, created))?;
        let previous = credential_store.credential(LAST_ROOT)?;
        if previous.as_deref() == Some(identity.as_str()) {
            return Ok(());
        }
        if previous.is_none() && recover_root == Some(self.root()) {
            return credential_store.set_credential(LAST_ROOT, &identity);
        }

        let recovery = if previous.is_none() {
            " If objects cannot be restored, verify this is your original blob directory and set KANTO_RECOVER_BLOB_ROOT to its absolute path for one start."
        } else {
            ""
        };
        let batches = retained_local_object_keys(database).try_chunks(128);
        futures_util::pin_mut!(batches);
        while let Some(batch) = batches.next().await {
            let keys = batch.map_err(|error| error.1)?;
            let store = self.clone();
            // Dropping startup also closes the receiver, stopping the worker.
            let (cancel, keep_running) = tokio::sync::oneshot::channel::<()>();
            let checked = tokio::task::spawn_blocking(move || {
                for key in keys {
                    if cancel.is_closed() {
                        break;
                    }
                    store
                        .resolve_key(&key)
                        .and_then(|_| files::open(&store.directory, &key))
                        .with_context(|| {
                            format!(
                                "Retained attachment object {key:?} could not be opened in {}. Select the original blob directory or move all retained objects before starting Kanto.{recovery}",
                                store.root.display()
                            )
                        })?;
                }
                Ok::<_, anyhow::Error>(())
            })
            .await;
            drop(keep_running);
            checked??;
        }
        credential_store.set_credential(LAST_ROOT, &identity)
    }

    pub(super) async fn attachment_file(
        &self,
        data_dir: &Path,
        key: Option<String>,
        inline: Vec<u8>,
        sha256: &str,
        size: u64,
        permit: tokio::sync::SemaphorePermit<'static>,
    ) -> anyhow::Result<Arc<std::fs::File>> {
        self.payloads
            .get(self, data_dir, key, inline, sha256, size, permit)
            .await
    }

    /// Publish a compressed file without holding its payload in memory.
    pub async fn put_file(
        &self,
        sha256: &str,
        file: std::fs::File,
    ) -> anyhow::Result<BlobLocation> {
        let (location, staged) = self.stage_file(sha256, file).await?;
        if let Some(staged) = staged {
            tokio::task::spawn_blocking(move || staged.publish()).await??;
        }
        Ok(location)
    }

    pub(super) async fn stage_file(
        &self,
        sha256: &str,
        mut file: std::fs::File,
    ) -> anyhow::Result<(BlobLocation, Option<files::StagedFile>)> {
        validate_sha256(sha256)?;
        let stored_size = file.metadata()?.len();
        let object_key = object_key(sha256);
        let root = self.directory.clone();
        let key = object_key.clone();
        let staged =
            tokio::task::spawn_blocking(move || files::stage_reader(&root, &key, &mut file))
                .await??;
        Ok((
            BlobLocation {
                backend_id: "embedded".into(),
                object_key,
                stored_size,
            },
            staged,
        ))
    }

    /// The directory retained by this storage owner, including external local storage.
    pub fn root(&self) -> &Path {
        &self.root
    }

    fn resolve_key(&self, key: &str) -> anyhow::Result<PathBuf> {
        let hash = key
            .strip_prefix("sha256/")
            .and_then(|value| value.rsplit('/').next())
            .and_then(|value| value.strip_suffix(".zst"))
            .ok_or_else(|| anyhow::anyhow!("invalid embedded object key"))?;
        validate_sha256(hash)?;
        let expected = object_key(hash);
        if key != expected {
            anyhow::bail!("invalid embedded object key")
        }
        Ok(self.root.join(key))
    }
}

fn object_key(sha256: &str) -> String {
    format!("sha256/{}/{}/{}.zst", &sha256[..2], &sha256[2..4], sha256)
}

fn validate_sha256(value: &str) -> anyhow::Result<()> {
    if value.len() != 64
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        anyhow::bail!("invalid SHA-256 object identity")
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    fn temporary_root(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("kanto-blob-{name}-{:032x}", rand::random::<u128>()))
    }

    fn temporary_store(name: &str) -> BlobStore {
        BlobStore::new(temporary_root(name)).unwrap()
    }

    fn digest(bytes: &[u8]) -> String {
        data_encoding::HEXLOWER.encode(&Sha256::digest(bytes))
    }

    fn compressed_file(bytes: &[u8]) -> std::fs::File {
        use std::io::{Seek, Write};
        let path = std::env::temp_dir().join(format!(
            "kanto-blob-fixture-{:032x}.zst",
            rand::random::<u128>()
        ));
        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        zstd::stream::copy_encode(bytes, &mut file, 3).unwrap();
        file.flush().unwrap();
        file.rewind().unwrap();
        // The store reads this open handle; the disposable path is unlinked
        // immediately so the fixture leaves no named temporary behind.
        std::fs::remove_file(&path).unwrap();
        file
    }

    #[tokio::test]
    async fn embedded_store_round_trips_and_deduplicates() {
        let store = temporary_store("round-trip");
        let bytes = b"stored once";
        let hash = digest(bytes);
        let first = store.put_file(&hash, compressed_file(bytes)).await.unwrap();
        let second = store.put_file(&hash, compressed_file(bytes)).await.unwrap();

        assert_eq!(first, second);
        assert_eq!(first.backend_id, "embedded");
        let data_dir = store.root().to_owned();
        let file = store
            .attachment_file(
                &data_dir,
                Some(first.object_key),
                Vec::new(),
                &hash,
                bytes.len() as u64,
                crate::attachments::service::WORKERS
                    .acquire()
                    .await
                    .unwrap(),
            )
            .await
            .unwrap();
        let mut loaded = [0; b"stored once".len()];
        files::read_exact_at(&file, &mut loaded, 0).unwrap();
        assert_eq!(&loaded, bytes);
        std::fs::remove_dir_all(data_dir).unwrap();
    }

    #[test]
    fn object_keys_are_content_addressed() {
        let hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let key = object_key(hash);
        assert_eq!(key, format!("sha256/01/23/{hash}.zst"));
        assert!(validate_sha256(hash).is_ok());
        assert!(validate_sha256("../../secret").is_err());
        assert!(validate_sha256(&hash.to_uppercase()).is_err());
    }

    /// A key recorded by an external backend is never reinterpreted as a
    /// local path or fabricated as an empty file. Prefix-less external keys
    /// are byte-identical to local keys, so this boundary is enforced at the
    /// blob store for every spelling it can see; row-level `backend_id`
    /// provenance is checked by the attachment service.
    #[tokio::test]
    async fn external_object_keys_are_never_reinterpreted_as_local_files() {
        let root = temporary_root("external-key");
        let store = BlobStore::new(&root).unwrap();
        let hash = "ab".repeat(32);
        let remote_key = format!("kanto/{}", object_key(&hash));

        assert!(store
            .attachment_file(
                &root,
                Some(remote_key.clone()),
                Vec::new(),
                &hash,
                0,
                crate::attachments::service::WORKERS
                    .acquire()
                    .await
                    .unwrap(),
            )
            .await
            .is_err());
        assert!(!root.join(&remote_key).exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[cfg(unix)]
    async fn seed_local_attachment(
        database: &crate::storage::db::Database,
        store: &BlobStore,
        bytes: &[u8],
    ) -> String {
        use crate::storage::db::test_support::seed_attachment;

        let hash = digest(bytes);
        let location = store.put_file(&hash, compressed_file(bytes)).await.unwrap();
        seed_attachment(
            database,
            &hash,
            "file",
            "text/plain",
            bytes.len() as i64,
            &[],
            &location.backend_id,
            &location.object_key,
            location.stored_size as i64,
        )
        .await
        .unwrap();
        location.object_key
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_blob_root_move_requires_all_objects_but_restart_does_not() {
        use crate::storage::db::test_support::Fixture;

        let fixture = Fixture::sqlite().await;
        let credentials = CredentialStore::open(fixture.root.join("fixture.sqlite3")).unwrap();
        let root = fixture.root.canonicalize().unwrap();
        let original = BlobStore::new(root.join("original")).unwrap();
        let candidate = BlobStore::new(root.join("candidate")).unwrap();
        let first_key = seed_local_attachment(&fixture.database, &original, b"one").await;
        let second_key = seed_local_attachment(&fixture.database, &original, b"two").await;
        original
            .accept_root(&fixture.database, &credentials, None)
            .await
            .unwrap();
        let first = candidate.root().join(&first_key);
        std::fs::create_dir_all(first.parent().unwrap()).unwrap();
        std::fs::copy(original.root().join(&first_key), &first).unwrap();

        let error = candidate
            .accept_root(&fixture.database, &credentials, None)
            .await
            .unwrap_err();
        assert!(error.to_string().contains(second_key.as_str()));
        assert!(first.is_file());
        assert!(original.root().join(&second_key).is_file());

        std::fs::remove_file(original.root().join(&second_key)).unwrap();
        let restarted = BlobStore::new(original.root()).unwrap();
        restarted
            .accept_root(&fixture.database, &credentials, None)
            .await
            .unwrap();

        // A matching path must not accept a different directory (e.g. an
        // empty mount point). Even an old recovery setting cannot override it.
        std::fs::rename(original.root(), root.join("moved")).unwrap();
        let replacement = BlobStore::new(original.root()).unwrap();
        let error = replacement
            .accept_root(&fixture.database, &credentials, Some(original.root()))
            .await
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains(first_key.as_str()) || message.contains(second_key.as_str()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn upgrade_with_a_missing_object_can_confirm_the_original_root() {
        use crate::storage::db::test_support::Fixture;

        let fixture = Fixture::sqlite().await;
        let credentials = CredentialStore::open(fixture.root.join("fixture.sqlite3")).unwrap();
        let root = fixture.root.canonicalize().unwrap();
        let original = BlobStore::new(root.join("original")).unwrap();
        let missing = seed_local_attachment(&fixture.database, &original, b"missing").await;
        std::fs::remove_file(original.root().join(&missing)).unwrap();

        let error = original
            .accept_root(&fixture.database, &credentials, None)
            .await
            .unwrap_err();
        let message = error.to_string();
        assert!(message.contains(missing.as_str()));
        assert!(message.contains("KANTO_RECOVER_BLOB_ROOT"));
        let other = root.join("other");
        assert!(original
            .accept_root(&fixture.database, &credentials, Some(&other))
            .await
            .is_err());
        original
            .accept_root(&fixture.database, &credentials, Some(original.root()))
            .await
            .unwrap();
        BlobStore::new(original.root())
            .unwrap()
            .accept_root(&fixture.database, &credentials, None)
            .await
            .unwrap();
    }

    /// A published attachment keeps its identity across a store restart; ranged
    /// reads serve exact slices and the payload hash is rechecked before any
    /// bytes are handed out. Deletion removes only the addressed object.
    #[tokio::test]
    async fn restart_rereads_retained_payloads_and_deletes_one_object() {
        use std::io::Read;

        let installation = temporary_root("restart");
        let root = installation.join("blobs");
        let bytes: Vec<u8> = (0..256 * 1024).map(|i| (i % 251) as u8).collect();
        let hash = digest(&bytes);
        let second: Vec<u8> = b"second attachment".to_vec();
        let second_hash = digest(&second);

        let store = BlobStore::new(&root).unwrap();
        let location = store
            .put_file(&hash, compressed_file(&bytes))
            .await
            .unwrap();
        let kept = store
            .put_file(&second_hash, compressed_file(&second))
            .await
            .unwrap();
        drop(store);

        // A restart composes a fresh store over the retained local root.
        let reopened = BlobStore::new(&root).unwrap();
        let file = reopened
            .attachment_file(
                &installation,
                Some(location.object_key.clone()),
                Vec::new(),
                &hash,
                bytes.len() as u64,
                crate::attachments::service::WORKERS
                    .acquire()
                    .await
                    .unwrap(),
            )
            .await
            .unwrap();
        let mut whole = Vec::new();
        file.try_clone().unwrap().read_to_end(&mut whole).unwrap();
        assert_eq!(whole, bytes, "restart rereads the verified payload");

        let mut head = [0u8; 4096];
        files::read_exact_at(&file, &mut head, 0).unwrap();
        assert_eq!(&head[..], &bytes[..4096]);
        let offset = 100_000u64;
        let mut window = [0u8; 32 * 1024];
        files::read_exact_at(&file, &mut window, offset).unwrap();
        assert_eq!(
            &window[..],
            &bytes[offset as usize..offset as usize + window.len()]
        );

        // The hash check is part of the read, not only the write.
        assert!(reopened
            .attachment_file(
                &installation,
                Some(location.object_key.clone()),
                Vec::new(),
                &second_hash,
                bytes.len() as u64,
                crate::attachments::service::WORKERS
                    .acquire()
                    .await
                    .unwrap(),
            )
            .await
            .is_err());

        std::fs::remove_file(root.join(&location.object_key)).unwrap();
        assert!(reopened
            .attachment_file(
                &installation,
                Some(location.object_key),
                Vec::new(),
                &hash,
                bytes.len() as u64,
                crate::attachments::service::WORKERS
                    .acquire()
                    .await
                    .unwrap(),
            )
            .await
            .is_err());
        let retained = reopened
            .attachment_file(
                &installation,
                Some(kept.object_key.clone()),
                Vec::new(),
                &second_hash,
                second.len() as u64,
                crate::attachments::service::WORKERS
                    .acquire()
                    .await
                    .unwrap(),
            )
            .await
            .unwrap();
        let mut kept_bytes = Vec::new();
        retained
            .try_clone()
            .unwrap()
            .read_to_end(&mut kept_bytes)
            .unwrap();
        assert_eq!(
            kept_bytes, second,
            "deleting one object leaves unrelated attachments intact"
        );

        std::fs::remove_dir_all(&installation).unwrap();
    }
}
