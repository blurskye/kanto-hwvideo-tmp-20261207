//! Physical-resource leases for the canonical store.
//!
//! The installation authority locks one configuration root's `daemon.lock`, but
//! two installations composed from different configuration roots can select the
//! same real SQLite file or credential-custody file. These leases name the
//! *physical* file behind any URL spelling and fail closed while a live runtime
//! owns it. A lease is held by the runtime lifecycle for the whole runtime; it
//! is never a transaction or a snapshot lock. It complements the installation
//! gate, it does not replace it.

use anyhow::Context as _;
use std::{
    ffi::OsString,
    fs::File,
    path::{Path, PathBuf},
    str::FromStr,
};

/// An exclusive OS lock on the companion of one real file. The companion is a
/// sibling, never the data file itself: a file replaced by a
/// temp-and-rename write, so locking its inode would be released by that
/// rename, while the database file is subject to SQLite's own locking.
#[derive(Debug)]
pub struct FileLease {
    file: File,
    identity: PathBuf,
}

impl FileLease {
    /// Takes the lock for the real file `target` (which need not exist yet).
    /// Symlinked directories, `..` spellings and a file symlink all resolve
    /// to the one real file's identity. The real parent directory is created
    /// here, in the effectful acquisition, because a lease is allowed to create
    /// the directory that will hold the resource; the pure resolver never is.
    pub fn try_acquire(target: &Path) -> anyhow::Result<Self> {
        let identity = lock_identity(target)?;
        ensure_unambiguous_target_file(target)?;
        if let Some(parent) = identity
            .parent()
            .filter(|path| !path.as_os_str().is_empty())
        {
            resolve_lock_parent(parent)?;
        }
        let file = open_lock_file(&identity)
            .with_context(|| format!("Cannot open the resource lock at {}.", identity.display()))?;
        match file.try_lock() {
            Ok(()) => Ok(Self { file, identity }),
            Err(std::fs::TryLockError::WouldBlock) => anyhow::bail!(
                "Another runtime owns the resource locked at {}.",
                target.display()
            ),
            Err(std::fs::TryLockError::Error(error)) => Err(error.into()),
        }
    }

    /// Whether this lease is the one `target` resolves to.
    pub fn covers(&self, target: &Path) -> bool {
        lock_identity(target).is_ok_and(|identity| identity == self.identity)
    }
}

impl Drop for FileLease {
    fn drop(&mut self) {
        let _ = self.file.unlock();
    }
}

/// Refuses a target that is not one unambiguous regular file. A hardlinked
/// target has more than one directory entry, so two names can select the same
/// bytes through different companion locks and both leases would look
/// exclusive. This is not a defense against a same-UID process that creates a
/// hardlink after this check; it prevents an already-ambiguous target from
/// being treated as exclusively owned.
fn ensure_unambiguous_target_file(target: &Path) -> anyhow::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt as _;
        match std::fs::metadata(target) {
            Ok(metadata) => {
                anyhow::ensure!(
                    metadata.is_file(),
                    "The resource at {} is not a regular file.",
                    target.display()
                );
                anyhow::ensure!(
                    metadata.nlink() == 1,
                    "The resource at {} is hardlinked to another path, so one lock cannot own it \
                     exclusively; refusing to use it.",
                    target.display()
                );
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("Cannot inspect the resource at {}.", target.display())
                })
            }
        }
    }
    Ok(())
}

/// The companion file that names one real file's lease.
///
/// The identity is the one physical file [`resolve_physical_file`] resolves —
/// relative names against the process working directory, parent directories
/// canonicalized, and a file symlink (including a dangling one) followed to
/// its target — with the companion lock named after that target. This function
/// is a pure resolution: it creates nothing, so startup preflight can use the
/// same identity before any lease exists. [`FileLease::try_acquire`] creates
/// the real parent directory when it actually takes the lease.
fn lock_identity(target: &Path) -> anyhow::Result<PathBuf> {
    let resolved = resolve_physical_file(target)?;
    let resolved_parent = resolved
        .parent()
        .filter(|path| !path.as_os_str().is_empty());
    let resolved_name = resolved
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("Resource path {} has no file name.", target.display()))?;
    let mut lock_name = OsString::from(".");
    lock_name.push(resolved_name);
    lock_name.push(".kanto.lock");
    Ok(match resolved_parent {
        Some(parent) => parent.join(lock_name),
        None => PathBuf::from(lock_name),
    })
}

/// The real path a resource names, with the resolution SQLite itself applies
/// to a database file: a relative name is relative to the process working
/// directory, existing directory components are canonicalized (symlinked
/// parents included), and a file symlink — even one whose destination does not
/// exist yet — resolves to the path its chain names. Nothing is created,
/// locked, opened or written, so this identity can be used before the first
/// canonical effect. A missing tail is returned under its deepest existing
/// ancestor; a symlink cycle or an unresolvable path is a clear error rather
/// than a guessed fallback.
///
/// This is the one physical-file identity helper shared with the leases:
/// [`lock_identity`] builds the companion lock from it, so the custody a URL
/// selects and the lease a URL takes can never disagree about which physical
/// file the driver will open.
pub(crate) fn resolve_physical_file(path: &Path) -> anyhow::Result<PathBuf> {
    let absolute = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir()
            .with_context(|| {
                format!(
                    "Cannot resolve {} against the working directory.",
                    path.display()
                )
            })?
            .join(path)
    };
    let resolved = resolve_existing_or_link(absolute)?;
    let name = resolved
        .file_name()
        .ok_or_else(|| anyhow::anyhow!("Resource path {} has no file name.", path.display()))?;
    let parent = resolved
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("/"));
    Ok(resolve_existing_directory(parent).join(name))
}

/// Canonicalizes the deepest existing ancestor of `directory` and re-appends
/// the missing tail. Nothing is created: a directory that does not exist yet
/// holds no recorded configuration or canonical file to inspect, and the
/// caller still verifies the connected driver identity before any effect.
fn resolve_existing_directory(directory: &Path) -> PathBuf {
    let mut existing = directory.to_owned();
    let mut tail: Vec<OsString> = Vec::new();
    loop {
        if let Ok(canonical) = std::fs::canonicalize(&existing) {
            tail.reverse();
            let mut path = canonical;
            for component in tail {
                if component == "." {
                    continue;
                }
                if component == ".." {
                    path.pop();
                    continue;
                }
                path.push(component);
            }
            return path;
        }
        let Some(name) = existing.file_name().map(OsString::from) else {
            return directory.to_owned();
        };
        let Some(parent) = existing.parent() else {
            return directory.to_owned();
        };
        if parent.as_os_str().is_empty() {
            return directory.to_owned();
        }
        tail.push(name);
        existing = parent.to_owned();
    }
}

/// Canonicalizes a resource directory, creating missing parents owner-private.
/// Only a directory this call created is restricted; an existing directory is
/// never chmodded.
fn resolve_lock_parent(parent: &Path) -> anyhow::Result<PathBuf> {
    let created = !parent.exists();
    if created {
        std::fs::create_dir_all(parent)?;
    }
    let resolved = std::fs::canonicalize(parent)
        .with_context(|| format!("Cannot resolve {} for resource locking.", parent.display()))?;
    if created {
        restrict_created_directory(&resolved)?;
    }
    Ok(resolved)
}

/// Resolves an existing path, following file symlinks even when the link's
/// destination does not exist yet. A plain missing path comes back unchanged so
/// its already-resolved parent names where the driver will create the file.
fn resolve_existing_or_link(path: PathBuf) -> anyhow::Result<PathBuf> {
    let mut path = path;
    for _ in 0..16 {
        match std::fs::canonicalize(&path) {
            Ok(real) => return Ok(real),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                let Ok(link) = std::fs::read_link(&path) else {
                    return Ok(path);
                };
                path = if link.is_absolute() {
                    link
                } else {
                    path.parent().unwrap_or(Path::new(".")).join(link)
                };
            }
            Err(error) => {
                return Err(error).with_context(|| {
                    format!("Cannot resolve {} for resource locking.", path.display())
                })
            }
        }
    }
    anyhow::bail!("Resource path {} has a symlink cycle.", path.display())
}

/// Opens (creating if needed) the companion lock as an owner-private regular
/// file. The descriptor never follows a symlink and any permission change is
/// applied to the opened inode, so a pre-existing symlink or hardlink at the
/// companion path cannot redirect the lock or the chmod to another file.
fn open_lock_file(identity: &Path) -> anyhow::Result<File> {
    #[cfg(unix)]
    {
        use rustix::fs::{Mode, OFlags};
        use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
        let file = File::from(rustix::fs::open(
            identity,
            OFlags::RDWR | OFlags::CREATE | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?);
        let metadata = file.metadata()?;
        anyhow::ensure!(
            metadata.is_file()
                && metadata.nlink() == 1
                && metadata.uid() == rustix::process::geteuid().as_raw(),
            "The resource lock at {} is not an owner-private regular file.",
            identity.display()
        );
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        Ok(file)
    }
    #[cfg(not(unix))]
    {
        use std::fs::OpenOptions;
        Ok(OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(identity)?)
    }
}

#[cfg(unix)]
fn restrict_created_directory(path: &Path) -> anyhow::Result<()> {
    use rustix::fs::{Mode, OFlags};
    use std::os::unix::fs::{MetadataExt as _, PermissionsExt as _};
    let directory = File::from(rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    anyhow::ensure!(
        directory.metadata()?.uid() == rustix::process::geteuid().as_raw(),
        "The resource directory {} is not owned by this user.",
        path.display()
    );
    directory.set_permissions(std::fs::Permissions::from_mode(0o700))?;
    Ok(())
}

#[cfg(not(unix))]
fn restrict_created_directory(_path: &Path) -> anyhow::Result<()> {
    Ok(())
}

/// Exclusive ownership of one physical canonical database.
pub enum StoreLease {
    Sqlite(FileLease),
    /// Shared-memory fixtures touch no cross-process physical resource.
    Unleased,
}

impl StoreLease {
    /// Takes the physical owner lease named by the configured URL. The
    /// identity is the real SQLite file behind every URL spelling.
    pub async fn try_acquire(url: &str) -> anyhow::Result<Self> {
        reject_external_storage_url(url)?;
        match canonical_sqlite_file_from_url(url)? {
            None => Ok(Self::Unleased),
            Some(file) => Ok(Self::Sqlite(FileLease::try_acquire(&file).with_context(
                || {
                    format!(
                        "Another runtime owns the SQLite database at {}.",
                        file.display()
                    )
                },
            )?)),
        }
    }

    /// Whether the connected SQLite file is the resource this lease owns. Used
    /// after the driver reports the real file so a URL spelling can never
    /// escape the guard.
    pub fn covers_sqlite_file(&self, path: &Path) -> bool {
        matches!(self, Self::Sqlite(lease) if lease.covers(path))
    }
}

/// The one actionable failure for configuration that names external storage.
/// It is raised before any connection, file creation, migration or
/// configuration rewrite, and it never deletes or rewrites the saved choice or
/// the external data. The URL itself is never echoed into the error: a
/// connection string can carry a password or token.
pub(crate) fn reject_external_storage_url(url: &str) -> anyhow::Result<()> {
    let trimmed = url.trim();
    // Only the driver's exact lower-case spelling is admitted: SQLx falls back
    // to treating an unknown or differently-cased string as a file name, which
    // must never create an ad-hoc database beside the working directory.
    if trimmed.starts_with("sqlite:") {
        return Ok(());
    }
    let scheme = trimmed
        .split(':')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match scheme.as_str() {
        "postgres" | "postgresql" => anyhow::bail!(
            "UNSUPPORTED_EXTERNAL_STORAGE: This installation is configured for PostgreSQL. \
             Kanto's SQLite/local-files release does not support an external database. \
             Your PostgreSQL data and the saved configuration are untouched; keep both as they \
             are and recover the stored data with the compatible prior Kanto reader or the \
             PostgreSQL client/tooling that owns that database. A PostgreSQL dump or physical \
             backup is not a Kanto-compatible SQLite database: do not point a local SQLite \
             installation at it. Only a conversion explicitly verified as Kanto-compatible could \
             be used, and this release provides no such conversion."
        ),
        _ => anyhow::bail!(
            "UNSUPPORTED_EXTERNAL_STORAGE: The configured database URL is not a local SQLite file. \
             Kanto supports only sqlite: database URLs that name a real file on this machine. \
             The saved configuration and any external data are untouched; keep both as they are \
             and recover the stored data with the compatible prior Kanto reader or with tooling \
             that owns that source. Reconciling it here requires a copy explicitly verified as \
             Kanto-compatible; this release performs no such conversion and does not point a \
             SQLite installation at an unverified external copy."
        ),
    }
}

/// The on-disk SQLite path a URL selects, parsed with the driver's own
/// connection-string semantics (repeated scheme prefixes, percent-decoded
/// path, query flags), or `None` for an in-memory database. Query parameters
/// other than `mode=memory` do not change which file a SQLite URL names.
pub(crate) fn sqlite_file_from_url(url: &str) -> Option<PathBuf> {
    let trimmed = url.trim();
    // The driver only treats the exact lower-case `sqlite:` prefix as a URL;
    // anything else becomes a literal file name, so it must not be accepted as
    // a real database identity here.
    if !trimmed.starts_with("sqlite:") {
        return None;
    }
    let options = sqlx::sqlite::SqliteConnectOptions::from_str(trimmed).ok()?;
    // The driver alone owns the in-memory decision, including repeated scheme
    // prefixes (`sqlite://sqlite::memory:`) and percent-decoded `mode=memory`.
    if sqlite_options_are_memory(&options) {
        return None;
    }
    let path = options.get_filename();
    if path.as_os_str().is_empty() || path == Path::new(":memory:") {
        return None;
    }
    Some(path.to_owned())
}

/// The file a canonical `sqlite:` URL selects, refusing a driver-ambiguous
/// spelling before any lease, connection, configuration read or file-system
/// effect.
///
/// SQLx keeps a leading `file:` in the filename it hands to `sqlite3_open_v2`
/// together with `SQLITE_OPEN_URI`; the pinned SQLite then strips that scheme
/// and opens the named absolute (or otherwise rewritten) URI target. The pure
/// physical-path resolver shared by the lease and the custody preflight would
/// instead treat `file:/tmp/x` as the literal relative path
/// `<cwd>/file:/tmp/x`, so the two identities name different files before any
/// driver check can run. Refusing the spelling here keeps the two maps equal
/// without adding nested-URI support. A literal colon that is not a lowercase
/// `file:` prefix remains a normal SQLite file name.
pub(crate) fn canonical_sqlite_file_from_url(url: &str) -> anyhow::Result<Option<PathBuf>> {
    let Some(file) = sqlite_file_from_url(url) else {
        return Ok(None);
    };
    if file.to_str().is_some_and(|name| name.starts_with("file:")) {
        anyhow::bail!(
            "UNSUPPORTED_DATABASE_URL: This SQLite URL parses to a file name beginning with \
             `file:`, which the SQLite driver would reinterpret as a nested URI and open a \
             different file than the recorded path names. Record an absolute or relative SQLite \
             file path instead (for example `sqlite:///var/lib/kanto/kanto.sqlite3`). The \
             saved configuration and every existing file are untouched."
        );
    }
    Ok(Some(file))
}

/// Whether the driver resolved these options to an in-memory database.
///
/// sqlx 0.9 exposes no `in_memory` getter, and `to_url_lossy` on the parsed
/// options panics for its own private in-memory filename
/// (`file:sqlx-in-memory-N` is read as an invalid URL port). `filename()`
/// changes only the file name and preserves `in_memory`, so a renamed clone
/// asks the driver to spell its own mode without ever touching the real
/// identity; the probe name is never opened.
fn sqlite_options_are_memory(options: &sqlx::sqlite::SqliteConnectOptions) -> bool {
    use sqlx::ConnectOptions as _;
    options
        .clone()
        .filename("kanto-sqlite-memory-probe.sqlite3")
        .to_url_lossy()
        .query_pairs()
        .any(|(key, value)| key.as_ref() == "mode" && value.as_ref() == "memory")
}

#[cfg(test)]
mod tests;
