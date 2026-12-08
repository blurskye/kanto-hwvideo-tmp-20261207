//! Explicit registered-model materialization through the SAME configured egress.
//! Fixed public origin/paths, no HF token/environment, provider account, script,
//! shell, automatic retries, inferred permission or alternate transport.
use super::{cache, snapshot, LocalModel, Snapshot, FILES, REPO};
use crate::{
    configuration::network::CapturedHttpClient,
    identity::caller::AuthenticatedCaller,
    resources::RuntimeLifecycle,
    storage::db::{queries::settings_context_memory as queries, Database},
};
use kanto_contracts::memory::EmbeddingDownloadProgress;
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
    sync::{Arc, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
const REPOSITORY: &str = "Qdrant/all-MiniLM-L6-v2-onnx";
const MAX_REDIRECTS: usize = 5;
pub(super) fn now() -> anyhow::Result<i64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)?
        .as_secs()
        .try_into()?)
}
async fn require_current(
    db: &Database,
    live: &AuthenticatedCaller,
    operation: &str,
) -> anyhow::Result<()> {
    live.verify().await?;
    queries::require_running_initialization(db, live.principal().user_id(), operation).await?;
    anyhow::ensure!(
        !live.owner().is_stopping(),
        "Runtime stopped before model setup."
    );
    Ok(())
}

async fn get(
    client: &CapturedHttpClient,
    db: &Database,
    live: &AuthenticatedCaller,
    operation: &str,
    url: String,
    bound: usize,
    files_completed: Option<u32>,
) -> anyhow::Result<Vec<u8>> {
    // Every HTTPS redirect goes through the same captured egress and guard.
    let mut url = url;
    let mut hops = 0;
    let mut response = loop {
        let response = client
            .request(reqwest::Method::GET, url.as_str())
            .timeout(Duration::from_secs(120))
            .send_with_final_guard(|| async { Ok(()) }, || require_current(db, live, operation))
            .await?;
        if !response.status().is_redirection() {
            break response.error_for_status()?;
        }
        hops += 1;
        anyhow::ensure!(
            hops <= MAX_REDIRECTS,
            "Embedding artifact has too many redirects."
        );
        let location = response
            .headers()
            .get(reqwest::header::LOCATION)
            .and_then(|value| value.to_str().ok())
            .ok_or_else(|| anyhow::anyhow!("Embedding artifact redirect has no location."))?;
        url = url::Url::parse(&url)?.join(location)?.to_string();
        anyhow::ensure!(
            url.starts_with("https://"),
            "Embedding artifact redirect is not HTTPS."
        );
    };
    anyhow::ensure!(
        response.url().scheme() == "https",
        "Embedding artifact redirect is not HTTPS."
    );
    let bytes_total = response.content_length();
    if let Some(len) = bytes_total {
        anyhow::ensure!(len <= bound as u64, "Embedding artifact exceeds bounds.");
    }
    let mut bytes = Vec::new();
    let mut next_update = tokio::time::Instant::now();
    while let Some(chunk) = response.chunk().await? {
        anyhow::ensure!(
            chunk.len() <= bound.saturating_sub(bytes.len()),
            "Embedding artifact exceeds bounds."
        );
        bytes.extend_from_slice(&chunk);
        if let Some(completed) =
            files_completed.filter(|_| tokio::time::Instant::now() >= next_update)
        {
            report(
                db,
                live,
                operation,
                completed,
                bytes.len() as u64,
                bytes_total,
            )
            .await?;
            next_update = tokio::time::Instant::now() + Duration::from_millis(500);
        }
    }
    Ok(bytes)
}

async fn report(
    db: &Database,
    live: &AuthenticatedCaller,
    operation: &str,
    files_completed: u32,
    bytes_received: u64,
    bytes_total: Option<u64>,
) -> anyhow::Result<()> {
    queries::report_embedding_download(
        db,
        live,
        operation,
        &EmbeddingDownloadProgress {
            files_completed,
            files_total: FILES.len() as u32,
            bytes_received,
            bytes_total,
        },
    )
    .await
}
pub(super) async fn initialize(
    client: CapturedHttpClient,
    db: Database,
    live: AuthenticatedCaller,
    operation: String,
    root: PathBuf,
    lifecycle: Arc<RuntimeLifecycle>,
) -> anyhow::Result<()> {
    require_current(&db, &live, &operation).await?;
    // Reuse a verified installation without GETs. An invalid cache can be repaired.
    let existing = root.clone();
    let owner = lifecycle.clone();
    let task = lifecycle
        .spawn_blocking_effect(None, move || {
            owner
                .local_embedding
                .with_model(&existing, true, |_| Ok(()))
        })
        .ok_or_else(|| anyhow::anyhow!("Runtime stopped before model validation."))?;
    if task.await?.is_ok() {
        return require_current(&db, &live, &operation).await;
    }
    let metadata = get(
        &client,
        &db,
        &live,
        &operation,
        format!("https://huggingface.co/api/models/{REPOSITORY}/revision/main"),
        1024 * 1024,
        None,
    )
    .await?;
    let metadata: serde_json::Value = serde_json::from_slice(&metadata)?;
    let revision = metadata
        .get("sha")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| anyhow::anyhow!("Registered model revision is missing."))?
        .to_owned();
    anyhow::ensure!(
        !revision.is_empty()
            && revision.len() <= 128
            && revision.bytes().all(|v| v.is_ascii_hexdigit()),
        "Registered model revision is invalid."
    );
    let mut files = Vec::new();
    for (index, (file, bound)) in FILES.into_iter().enumerate() {
        files.push((
            file,
            get(
                &client,
                &db,
                &live,
                &operation,
                format!("https://huggingface.co/{REPOSITORY}/resolve/{revision}/{file}"),
                bound,
                Some(index as u32),
            )
            .await?,
        ));
        report(&db, &live, &operation, (index + 1) as u32, 0, None).await?;
    }
    let name = uuid::Uuid::new_v4().simple().to_string();
    let staged = Path::new(REPO).join("snapshots").join(&name);
    let attempted = Arc::new(OnceLock::new());
    let runtime = tokio::runtime::Handle::current();
    let owner = lifecycle.clone();
    let install_root = root.clone();
    let install_path = staged.clone();
    let publication = attempted.clone();
    let task = lifecycle
        .spawn_blocking_effect(None, move || {
            install(
                &install_root,
                &install_path,
                files,
                &owner.local_embedding,
                &publication,
                || runtime.block_on(require_current(&db, &live, &operation)),
            )
        })
        .ok_or_else(|| anyhow::anyhow!("Runtime stopped before model materialization."))?;
    let error = match task.await {
        Ok(Ok(())) => return Ok(()),
        Ok(Err(error)) => error,
        Err(error) => error.into(),
    };
    // The blocking task has stopped. Before the final check there could not
    // have been a rename. After it, reconcile the exact staged reference once.
    if let Some(previous) = attempted.get().cloned() {
        let owner = lifecycle.clone();
        if let Some(task) = lifecycle.spawn_blocking_effect(None, move || {
            reconcile(&root, &staged, previous.as_deref(), &owner.local_embedding)
        }) {
            if matches!(task.await, Ok(Ok(()))) {
                return Ok(());
            }
        }
    }
    Err(error)
}

fn directory(root: &Path, relative: &Path) -> anyhow::Result<PathBuf> {
    let canonical_root = root.canonicalize()?;
    let mut path = canonical_root.clone();
    for component in relative.components() {
        let std::path::Component::Normal(name) = component else {
            anyhow::bail!("Unsafe registered model directory.");
        };
        path.push(name);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) => anyhow::ensure!(
                meta.is_dir() && !meta.file_type().is_symlink(),
                "Model directory is not installation-owned."
            ),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => std::fs::create_dir(&path)?,
            Err(e) => return Err(e.into()),
        }
        anyhow::ensure!(
            path.canonicalize()?.starts_with(&canonical_root),
            "Model cache is outside its runtime."
        );
    }
    Ok(path)
}
fn install(
    root: &Path,
    staged: &Path,
    files: Vec<(&str, Vec<u8>)>,
    local_model: &LocalModel,
    attempted: &OnceLock<Option<PathBuf>>,
    check: impl Fn() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    use kanto_platform::private_file::{write_private, write_private_checked};

    check()?;
    let repo = Path::new(REPO);
    let snapshots = repo.join("snapshots");
    directory(root, &snapshots)?;
    let root_handle = cache::open_root(root)?;
    let staged_dir = root.join(staged);
    let name = staged
        .file_name()
        .and_then(|name| name.to_str())
        .expect("staged snapshot has an ASCII name");
    // Readers keep the previous snapshot until refs/main is replaced.
    std::fs::create_dir(&staged_dir)?;
    let result = (|| {
        for (file, bytes) in files {
            check()?;
            write_private(&staged_dir.join(file), &bytes)?;
        }
        #[cfg(unix)]
        cache::open_relative(&root_handle, &snapshots, true)?.sync_all()?;
        let validated = Snapshot::open(&root_handle, staged)?.validate();
        if let Err(message) = &validated.model {
            return Err(anyhow::Error::msg(message.clone()));
        }
        check()?;
        let refs = directory(root, &repo.join("refs"))?;
        let mut loaded = local_model.lock();
        let previous = snapshot(&root_handle).ok();
        write_private_checked(&refs.join("main"), name.as_bytes(), || {
            check()?;
            let _ = attempted.set(previous);
            Ok(())
        })?;
        *loaded = Some(validated);
        // The same lock covers model readers from ref lookup through inference.
        retire_previous(
            &root_handle,
            staged,
            attempted.get().and_then(|path| path.as_deref()),
        );
        Ok(())
    })();
    if result.is_err() && attempted.get().is_none() {
        let _ = remove_snapshot(&root_handle, staged);
    }
    result
}

fn reconcile(
    root: &Path,
    staged: &Path,
    previous: Option<&Path>,
    local_model: &LocalModel,
) -> anyhow::Result<()> {
    let mut loaded = local_model.lock();
    let root = cache::open_root(root)?;
    if snapshot(&root)?.as_path() != staged {
        let _ = remove_snapshot(&root, staged);
        anyhow::bail!("Embedding setup did not publish its snapshot.");
    }
    LocalModel::validated(&mut loaded, Snapshot::open(&root, staged)?, false)?;
    #[cfg(unix)]
    cache::open_relative(&root, &Path::new(REPO).join("refs"), true)?.sync_all()?;
    retire_previous(&root, staged, previous);
    Ok(())
}

fn retire_previous(root: &File, staged: &Path, previous: Option<&Path>) {
    let Some(previous) = previous.filter(|path| *path != staged) else {
        return;
    };
    if snapshot(root)
        .as_deref()
        .is_ok_and(|current| current == staged)
    {
        if let Err(error) = remove_snapshot(root, previous) {
            tracing::warn!(%error, "Previous embedding snapshot could not be removed");
        }
    }
}

fn remove_snapshot(root: &File, relative: &Path) -> io::Result<()> {
    let parent = relative.parent().expect("snapshot path has a parent");
    let name = relative.file_name().expect("snapshot path has a name");
    let snapshots = cache::open_relative(root, parent, true)?;
    let directory = match cache::open_child(&snapshots, name, true) {
        Ok(directory) => directory,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    let mut failure = None;
    for (file, _) in FILES {
        if let Err(error) = cache::remove_child(&directory, file.as_ref(), false) {
            if error.kind() != io::ErrorKind::NotFound {
                failure.get_or_insert(error);
            }
        }
    }
    drop(directory);
    if let Some(error) = failure {
        return Err(error);
    }
    cache::remove_child(&snapshots, name, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installation_rejects_symlinked_runtime_cache_and_never_follows_it() {
        #[cfg(unix)]
        {
            let root =
                std::env::temp_dir().join(format!("kanto-cache-owner-{}", uuid::Uuid::new_v4()));
            let other = root.join("other");
            std::fs::create_dir_all(&other).unwrap();
            std::os::unix::fs::symlink(&other, root.join("embedding-models")).unwrap();
            assert!(directory(&root, Path::new("embedding-models/refs")).is_err());
            assert!(!other.join("refs").exists());
            std::fs::remove_dir_all(root).unwrap();
        }
    }
}
