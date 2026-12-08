//! Registered embedding backends. Chat providers remain authoritative for chat only.
pub use kanto_contracts::memory::{EmbeddingDescriptor, LOCAL_MINILM_DIMENSIONS, LOCAL_MINILM_ID};
use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
    time::SystemTime,
};

mod cache;
mod download;
pub mod provider;
use crate::identity::caller::AuthenticatedCaller;
pub use crate::storage::db::queries::settings_context_memory::EmbeddingRevisionConflict;

const REPO: &str = "embedding-models/models--Qdrant--all-MiniLM-L6-v2-onnx";
const FILES: [(&str, usize); 5] = [
    ("model.onnx", 256 * 1024 * 1024),
    ("tokenizer.json", 16 * 1024 * 1024),
    ("config.json", 1024 * 1024),
    ("special_tokens_map.json", 1024 * 1024),
    ("tokenizer_config.json", 1024 * 1024),
];

fn descriptor(ready: bool) -> EmbeddingDescriptor {
    EmbeddingDescriptor {
        id: LOCAL_MINILM_ID.into(),
        label: "All MiniLM L6 v2".into(),
        source: "Local · FastEmbed".into(),
        dimensions: LOCAL_MINILM_DIMENSIONS,
        ready,
        provider: None,
    }
}

pub fn dimensions(descriptor_id: &str) -> Option<usize> {
    (descriptor_id == LOCAL_MINILM_ID).then_some(LOCAL_MINILM_DIMENSIONS)
}

/// The validated model (or its load failure) for this installation's snapshot.
#[derive(Default)]
pub(crate) struct LocalModel {
    loaded: Mutex<Option<CachedSnapshot>>,
}

struct CachedSnapshot {
    key: SnapshotKey,
    model: Result<fastembed::TextEmbedding, String>,
}

#[derive(PartialEq)]
struct SnapshotKey {
    directory: ((u64, u128), Option<SystemTime>),
    files: Vec<FileStamp>,
}

#[derive(PartialEq)]
struct FileStamp {
    identity: (u64, u128),
    len: u64,
    modified: Option<SystemTime>,
    #[cfg(unix)]
    changed: (i64, i64),
}

struct Snapshot {
    key: SnapshotKey,
    files: Vec<File>,
}

impl LocalModel {
    pub(crate) fn ready(&self, data_dir: &Path) -> bool {
        self.with_model(data_dir, false, |_| Ok(())).is_ok()
    }

    pub(crate) fn embed(
        &self,
        data_dir: &Path,
        descriptor_id: &str,
        texts: Vec<String>,
    ) -> anyhow::Result<Vec<Vec<f32>>> {
        if descriptor_id != LOCAL_MINILM_ID {
            anyhow::bail!("Embedding descriptor is not registered.")
        }
        if texts.is_empty() || texts.len() > 128 {
            anyhow::bail!("Embedding batch must contain between 1 and 128 texts.")
        }
        if texts
            .iter()
            .any(|text| text.trim().is_empty() || text.len() > 64 * 1024)
        {
            anyhow::bail!("Embedding text is empty or too long.")
        }
        let embeddings = self.with_model(data_dir, false, |model| Ok(model.embed(texts, None)?))?;
        if embeddings.is_empty()
            || embeddings.iter().any(|vector| {
                vector.len() != LOCAL_MINILM_DIMENSIONS || !vector.iter().all(|v| v.is_finite())
            })
        {
            anyhow::bail!("Embedding model returned an invalid vector batch.")
        }
        Ok(embeddings)
    }

    fn lock(&self) -> MutexGuard<'_, Option<CachedSnapshot>> {
        self.loaded.lock().unwrap_or_else(|error| {
            // A panicking owned task cannot be trusted to leave a usable model.
            // This is a derived cache, so discard it and let the next probe reload.
            let mut loaded = error.into_inner();
            *loaded = None;
            self.loaded.clear_poison();
            loaded
        })
    }

    fn with_model<T>(
        &self,
        data_dir: &Path,
        retry_failed: bool,
        use_model: impl FnOnce(&mut fastembed::TextEmbedding) -> anyhow::Result<T>,
    ) -> anyhow::Result<T> {
        let mut loaded = self.lock();
        let opened = (|| {
            let root = cache::open_root(data_dir)?;
            Snapshot::open(&root, &snapshot(&root)?)
        })();
        let opened = match opened {
            Ok(opened) => opened,
            Err(error) => {
                *loaded = None;
                return Err(error);
            }
        };
        use_model(Self::validated(&mut loaded, opened, retry_failed)?)
    }

    fn validated(
        loaded: &mut Option<CachedSnapshot>,
        opened: Snapshot,
        retry_failed: bool,
    ) -> anyhow::Result<&mut fastembed::TextEmbedding> {
        if loaded.as_ref().is_none_or(|cached| {
            cached.key != opened.key || (retry_failed && cached.model.is_err())
        }) {
            *loaded = Some(opened.validate());
        }
        match &mut loaded.as_mut().expect("snapshot was validated").model {
            Ok(model) => Ok(model),
            Err(message) => Err(anyhow::Error::msg(message.clone())),
        }
    }
}

impl Snapshot {
    fn open(root: &File, relative: &Path) -> anyhow::Result<Self> {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt as _;

        let directory = cache::open_relative(root, relative, true)?;
        let metadata = directory.metadata()?;
        let mut key = SnapshotKey {
            directory: (
                cache::file_id(&directory, &metadata)?,
                metadata.created().ok(),
            ),
            files: Vec::with_capacity(FILES.len()),
        };
        let mut files = Vec::with_capacity(FILES.len());
        for (name, bound) in FILES {
            let file = cache::open_child(&directory, name.as_ref(), false)?;
            let metadata = file.metadata()?;
            require_regular(&metadata, bound)?;
            key.files.push(FileStamp {
                identity: cache::file_id(&file, &metadata)?,
                len: metadata.len(),
                modified: metadata.modified().ok(),
                #[cfg(unix)]
                changed: (metadata.ctime(), metadata.ctime_nsec()),
            });
            files.push(file);
        }
        Ok(Self { key, files })
    }

    fn validate(self) -> CachedSnapshot {
        CachedSnapshot {
            key: self.key,
            model: load_model(self.files).map_err(|error| format!("{error:#}")),
        }
    }
}

fn load_model(files: Vec<File>) -> anyhow::Result<fastembed::TextEmbedding> {
    let mut files = files
        .into_iter()
        .zip(FILES)
        .map(|(file, (_, bound))| read_regular(file, bound));
    let model_name = fastembed::EmbeddingModel::AllMiniLML6V2;
    let mut model = fastembed::UserDefinedEmbeddingModel::new(
        files.next().unwrap()?,
        fastembed::TokenizerFiles {
            tokenizer_file: files.next().unwrap()?,
            config_file: files.next().unwrap()?,
            special_tokens_map_file: files.next().unwrap()?,
            tokenizer_config_file: files.next().unwrap()?,
        },
    );
    model.pooling = fastembed::TextEmbedding::get_default_pooling_method(&model_name);
    model.quantization = fastembed::TextEmbedding::get_quantization_mode(&model_name);
    // User-defined loading takes bytes and cannot retrieve missing model files.
    Ok(fastembed::TextEmbedding::try_new_from_user_defined(
        model,
        Default::default(),
    )?)
}

fn snapshot(root: &File) -> anyhow::Result<PathBuf> {
    let repo = Path::new(REPO);
    let reference = cache::open_relative(root, &repo.join("refs/main"), false)?;
    let revision = read_regular(reference, 129)?;
    let revision = std::str::from_utf8(&revision)?.trim();
    anyhow::ensure!(
        !revision.is_empty()
            && revision.len() <= 128
            && revision.bytes().all(|c| c.is_ascii_hexdigit()),
        "Local embedding snapshot identity is invalid."
    );
    Ok(repo.join("snapshots").join(revision))
}

fn require_regular(metadata: &std::fs::Metadata, bound: usize) -> anyhow::Result<()> {
    anyhow::ensure!(
        metadata.is_file() && metadata.len() <= bound as u64,
        "Local embedding artifact is not regular or exceeds bounds."
    );
    Ok(())
}

fn read_regular(file: File, bound: usize) -> anyhow::Result<Vec<u8>> {
    use std::io::Read;
    require_regular(&file.metadata()?, bound)?;
    let mut bytes = Vec::new();
    file.take(bound as u64 + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(
        bytes.len() <= bound,
        "Local embedding artifact exceeds bounds."
    );
    Ok(bytes)
}

/// The installed runtime's SAME lifecycle owns explicit model initialization.
/// Accepted identity is durable before the network/cache effect; disconnect does
/// not restart it and unresolved restart outcomes remain single-flight.
pub async fn initialize_for_settings(
    database: crate::storage::db::Database,
    data_dir: std::path::PathBuf,
    live: AuthenticatedCaller,
    custody: crate::credentials::CredentialCustody,
    lifecycle: std::sync::Arc<crate::resources::RuntimeLifecycle>,
    operation_id: String,
    revision: i64,
    descriptor_id: String,
) -> anyhow::Result<kanto_contracts::memory::EmbeddingInitialization> {
    use crate::storage::db::queries::settings_context_memory as queries;
    live.require_resources(&database, live.principal().user_id(), &custody)?;
    anyhow::ensure!(
        std::sync::Arc::ptr_eq(live.owner(), &lifecycle) && live.resources().data_dir == data_dir,
        "Memory initialization belongs to another runtime."
    );
    live.verify().await?;
    let principal = live.principal().clone();
    anyhow::ensure!(
        principal.is_admin() && dimensions(&descriptor_id).is_some(),
        "Embedding initialization requires a registered descriptor and administrator."
    );
    let db = database.clone();
    let id = operation_id.clone();
    let actor = principal.clone();
    let owner = lifecycle.clone();
    let (accepted, response) = tokio::sync::oneshot::channel();
    // Own the operation before committing its claim. Dropping the request cannot
    // leave an accepted initialization without a task to start or settle it.
    let task = lifecycle.spawn(crate::resources::OwnedWork::Effect, None, async move {
        match queries::claim_initialization(&db, actor.user_id(), &id, revision, &descriptor_id)
            .await
        {
            Ok(start) => {
                let _ = accepted.send(Ok(()));
                if !start {
                    return;
                }
            }
            Err(error) => {
                let _ = accepted.send(Err(error));
                return;
            }
        }
        let outcome = async {
            let transport =
                crate::configuration::network::NetworkSettings::new(db.clone(), custody)
                    .http_client(actor.user_id(), None, &Default::default(), download::now()?)
                    .await?;
            live.verify().await?;
            queries::start_initialization(&db, actor.user_id(), &id).await?;
            download::initialize(
                transport,
                db.clone(),
                live,
                id.clone(),
                data_dir,
                owner.clone(),
            )
            .await
        }
        .await;
        let state = match outcome {
            Ok(()) => "completed",
            Err(_) => "failed",
        };
        // Preserve a known result even if stop arrived before its first write.
        // Give that write a short grace period without restarting it.
        const STOP_WRITE_GRACE: std::time::Duration = std::time::Duration::from_secs(1);
        let mut result = {
            let first =
                async { settle_initialization(db.write_transaction().await?, &id, state).await };
            tokio::pin!(first);
            tokio::select! {
                biased;
                result = &mut first => result,
                _ = owner.wait_for_stop() => {
                    match tokio::time::timeout(STOP_WRITE_GRACE, &mut first).await {
                        Ok(result) => result,
                        Err(error) => Err(error.into()),
                    }
                }
            }
        };
        // Retry only the terminal write, never the download. Once stopped,
        // startup recovery handles any claim the first write could not settle.
        let mut delay = std::time::Duration::from_millis(250);
        loop {
            match result {
                Ok(()) => break,
                Err(error) => tracing::warn!(%error, "Could not settle embedding initialization"),
            }
            tokio::select! {
                biased;
                _ = owner.wait_for_stop() => break,
                _ = tokio::time::sleep(delay) => {}
            }
            let writer = tokio::select! {
                biased;
                _ = owner.wait_for_stop() => break,
                writer = db.write_transaction() => writer,
            };
            if owner.is_stopping() {
                break;
            }
            result = match writer {
                Ok(tx) => settle_initialization(tx, &id, state).await,
                Err(error) => Err(error),
            };
            delay = (delay * 2).min(std::time::Duration::from_secs(5));
        }
    });
    anyhow::ensure!(
        task.is_some(),
        "Runtime stopped before embedding initialization."
    );
    drop(task);
    response
        .await
        .map_err(|_| anyhow::anyhow!("Embedding initialization stopped."))??;
    queries::initialization(&database, principal.user_id(), &operation_id).await
}
/// Enqueue a rebuild without changing memory or making provider requests.
pub async fn reembed_for_settings(
    caller: &AuthenticatedCaller,
    request: kanto_contracts::memory::ReembedMemory,
) -> anyhow::Result<kanto_contracts::memory::ReembeddedMemory> {
    anyhow::ensure!(
        request.chat_id.is_none_or(|chat| chat >= 0)
            && request.revision > 0
            && !request.operation_id.is_empty()
            && request.operation_id.len() <= 200
            && !request.operation_id.chars().any(char::is_control),
        "Invalid memory rebuild."
    );
    caller.verify().await?;
    let resources = caller.resources();
    let mut tx = resources.store.database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let queued = crate::storage::db::queries::memory::rebuild_local_index(
        &mut tx,
        caller.principal().user_id(),
        &request,
    )
    .await?;
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    Ok(kanto_contracts::memory::ReembeddedMemory { request, queued })
}

async fn settle_initialization(
    mut tx: crate::storage::db::Transaction<'_>,
    operation: &str,
    state: &str,
) -> anyhow::Result<()> {
    crate::storage::db::queries::settings_context_memory::settle_initialization_in(
        &mut tx, operation, state,
    )
    .await?;
    tx.commit().await
}

/// Parent calls once during installed-runtime recovery, before serving requests.
/// No network effect is resumed from an incomplete initialization record.
pub async fn recover_initializations(
    database: &crate::storage::db::Database,
) -> anyhow::Result<u64> {
    crate::storage::db::queries::settings_context_memory::recover_initializations(database).await
}
/// Parent calls once during installed-runtime recovery, before serving requests.
/// Leases held by a stopped runtime return to pending.
pub async fn recover_embedding_jobs(
    database: &crate::storage::db::Database,
) -> anyhow::Result<u64> {
    let provider =
        crate::storage::db::queries::memory::provider_embeddings::recover(database).await?;
    Ok(provider
        + crate::storage::db::queries::memory::requeue_leased_embedding_jobs(database).await?)
}
pub async fn inspect_initialization(
    database: &crate::storage::db::Database,
    principal: &crate::identity::Principal,
    operation_id: &str,
) -> anyhow::Result<kanto_contracts::memory::EmbeddingInitialization> {
    crate::storage::db::queries::settings_context_memory::initialization(
        database,
        principal.user_id(),
        operation_id,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_model_is_not_ready_and_offline_embedding_never_initializes_or_downloads() {
        let root =
            std::env::temp_dir().join(format!("kanto-missing-embedding-{}", uuid::Uuid::new_v4()));
        let model = LocalModel::default();
        assert!(!model.ready(&root));
        assert!(model
            .embed(&root, LOCAL_MINILM_ID, vec!["exact 日本語".into()])
            .is_err());
        assert!(
            !root.exists(),
            "offline retrieval must not create/download a model"
        );
    }
    #[test]
    fn descriptor_identity_includes_dimensions() {
        assert_eq!(LOCAL_MINILM_ID, "local-all-minilm-l6-v2");
        assert_eq!(LOCAL_MINILM_DIMENSIONS, 384);
    }
}
