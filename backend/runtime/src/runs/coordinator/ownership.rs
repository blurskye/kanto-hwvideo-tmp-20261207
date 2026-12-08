//! Exclusive run-owner file locks shared by live execution and recovery.

#[cfg(test)]
use super::recovery_hooks;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::PathBuf;
use std::sync::Arc;

fn run_owner_path(data_dir: &std::path::Path, run_id: &str) -> anyhow::Result<PathBuf> {
    if run_id.is_empty()
        || !run_id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        anyhow::bail!("Agent run ID is invalid.");
    }
    let directory = data_dir.join("run-owners");
    std::fs::create_dir_all(&directory)?;
    Ok(directory.join(format!("{run_id}.lock")))
}

/// The exclusive run-owner claim. Live execution and any recovery hold it from
/// before their first recovery read until their owned work ends, so a second
/// caller can never scan or materialize a segment that the first still owns.
/// Shared across processes through the owner file lock; dropping it releases
/// the lock and removes the stale file while the lock is still held.
pub(crate) struct RunOwner {
    file: Option<(File, PathBuf)>,
}

impl RunOwner {
    /// Check the retained physical claim, not a run-id-shaped reconstructed
    /// grant. No mkdir, reopen, reacquisition or cleanup is performed here.
    pub(crate) fn verify_run(&self, data_dir: &std::path::Path, run: &str) -> anyhow::Result<()> {
        anyhow::ensure!(
            !run.is_empty() && run.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
            "Invalid original run identity."
        );
        let (file, path) = self
            .file
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Original physical run owner is unavailable."))?;
        anyhow::ensure!(
            *path == data_dir.join("run-owners").join(format!("{run}.lock"))
                && owner_file_is_current(path, file)?,
            "Original physical run owner changed; no continuation is authorized."
        );
        Ok(())
    }
}

impl Drop for RunOwner {
    fn drop(&mut self) {
        if let Some((lock, path)) = self.file.take() {
            // Remove only the live owner file: a same-UID replacement must not
            // be unlinked out from under its new owner.
            if owner_file_is_current(&path, &lock).unwrap_or(false) {
                let _ = std::fs::remove_file(path);
            }
            let _ = lock.unlock();
        }
    }
}

/// Whether `lock` still names the file currently at `path`. The owner file is
/// removed on release, so a descriptor opened just before that unlink could
/// otherwise lock the orphan while another caller owns the path's replacement.
fn owner_file_is_current(path: &std::path::Path, lock: &File) -> anyhow::Result<bool> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        let locked = lock.metadata()?;
        match std::fs::metadata(path) {
            Ok(current) => Ok(locked.dev() == current.dev() && locked.ino() == current.ino()),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (path, lock);
        Ok(true)
    }
}

/// Another live owner (this process or another) already holds the run. This
/// worker must neither execute nor settle it; the holder owns materialization
/// and terminal settlement.
#[derive(Debug)]
pub(crate) struct RunOwnedElsewhere;

impl std::fmt::Display for RunOwnedElsewhere {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Agent run already has an active backend owner.")
    }
}

impl std::error::Error for RunOwnedElsewhere {}

/// Try to claim the run's exclusive owner lock. `None` means another live
/// owner already holds it; the caller must leave recovery and settlement to
/// that owner instead of writing over its live segment. The returned handle is
/// shared: provider cleanup may hold a clone so the physical file lock outlives
/// an aborted consumer, and the file is removed only when the last holder drops.
pub(crate) fn try_acquire_run_owner(
    data_dir: &std::path::Path,
    run_id: &str,
) -> anyhow::Result<Option<Arc<RunOwner>>> {
    let path = run_owner_path(data_dir, run_id)?;
    // Bounded: an unlink/replace between open and lock is an ordinary stale-open
    // race, not a replacement to chase forever.
    for _ in 0..16 {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&path)?;
        #[cfg(test)]
        recovery_hooks::pause_after_owner_open(run_id);
        match file.try_lock() {
            Ok(()) => {
                if !owner_file_is_current(&path, &file)? {
                    // The previous owner unlinked this descriptor's inode while
                    // releasing; the path now names its replacement. Retry
                    // against the live path instead of claiming the orphan.
                    drop(file);
                    continue;
                }
                return Ok(Some(Arc::new(RunOwner {
                    file: Some((file, path)),
                })));
            }
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(error)) => return Err(error.into()),
        }
    }
    anyhow::bail!("Run owner claim raced with concurrent owner-file replacement; retry.")
}

/// One registration lifetime for root and worker execution, including cleanup.
pub(crate) struct RunRegistration {
    running: Arc<std::sync::Mutex<std::collections::HashSet<String>>>,
    run_id: String,
    pub(crate) owner: Arc<RunOwner>,
}
impl RunRegistration {
    pub(crate) fn new(
        context: &super::RunContext<'_>,
        run: &str,
        owner: Arc<RunOwner>,
    ) -> anyhow::Result<Self> {
        context
            .handles
            .running_runs
            .lock()
            .map_err(|_| anyhow::anyhow!("Agent run registry is unavailable."))?
            .insert(run.to_owned());
        Ok(Self {
            running: context.handles.running_runs.clone(),
            run_id: run.to_owned(),
            owner,
        })
    }
    pub(crate) fn try_acquire(
        context: &super::RunContext<'_>,
        run: &str,
    ) -> anyhow::Result<Option<Self>> {
        try_acquire_run_owner(&context.data_dir, run)?
            .map(|owner| Self::new(context, run, owner))
            .transpose()
    }
}
impl Drop for RunRegistration {
    fn drop(&mut self) {
        if let Ok(mut running) = self.running.lock() {
            running.remove(&self.run_id);
        }
    }
}

pub(super) fn run_has_external_owner(
    data_dir: &std::path::Path,
    run_id: &str,
) -> anyhow::Result<bool> {
    let path = run_owner_path(data_dir, run_id)?;
    let file = match OpenOptions::new().read(true).write(true).open(&path) {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    match file.try_lock() {
        Ok(()) => {
            file.unlock()?;
            Ok(false)
        }
        Err(TryLockError::WouldBlock) => Ok(true),
        Err(TryLockError::Error(error)) => Err(error.into()),
    }
}
