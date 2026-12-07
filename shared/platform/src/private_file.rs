//! Protected file custody for secrets and identity-adjacent records.
//!
//! Callers pass an explicit path inside a root they own; this module never
//! resolves a fallback location. Published files are owner-only on Unix (0600)
//! and Windows. Content is written and synced to a private temporary file beside
//! the destination and only then published, so a crash or failed write leaves the previous
//! file (or none) instead of a partial secret. Concurrent writers each publish a
//! whole file and the last rename wins; a caller that reads, changes and
//! rewrites a file serializes that sequence itself, for example with
//! [`lock_private`].
//!
//! An error that says the file "was published" came after the destination
//! already held the new content: only the cleanup or the durability of the
//! directory entry is in doubt. It never means the previous file survived, and
//! it is never a reason to create the file again.

use std::{
    ffi::OsString,
    fmt,
    fs::{File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
};

/// Read at most `limit` bytes of UTF-8, following links to a regular file.
///
/// # Errors
/// Refuses non-regular files, oversized files, and invalid UTF-8.
pub fn read_bounded_text(path: &Path, limit: u32) -> io::Result<String> {
    #[cfg(unix)]
    let file = {
        use rustix::fs::{open, Mode, OFlags};
        // Open nonblocking so a FIFO swapped into place cannot stall startup.
        File::from(open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?)
    };
    #[cfg(not(unix))]
    let file = {
        if !std::fs::metadata(path)?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        File::open(path)?
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > u64::from(limit) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut text = String::new();
    file.take(u64::from(limit) + 1).read_to_string(&mut text)?;
    if text.len() > limit as usize {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(text)
}

/// Read a regular file up to `limit` bytes, returning `None` only if it is absent.
pub fn read_private(path: &Path, limit: usize) -> io::Result<Option<Vec<u8>>> {
    let metadata = match std::fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    let check = |metadata: std::fs::Metadata| {
        if !metadata.is_file() || metadata.len() > limit as u64 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "expected a regular file within the size limit",
            ));
        }
        Ok(())
    };
    check(metadata)?;
    #[cfg(unix)]
    let opened = rustix::fs::open(
        path,
        rustix::fs::OFlags::RDONLY
            | rustix::fs::OFlags::NOFOLLOW
            | rustix::fs::OFlags::NONBLOCK
            | rustix::fs::OFlags::CLOEXEC,
        rustix::fs::Mode::empty(),
    )
    .map(File::from)
    .map_err(io::Error::from);
    #[cfg(not(unix))]
    let opened = {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
        }
        options.open(path)
    };
    let file = match opened {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    check(file.metadata()?)?;
    let mut bytes = Vec::new();
    file.take((limit as u64).saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds the size limit",
        ));
    }
    Ok(Some(bytes))
}

/// Read a regular file without following the final symlink or blocking on a FIFO.
pub fn read_regular(path: &Path, limit: usize) -> io::Result<Vec<u8>> {
    read_private(path, limit)?.ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// Create or atomically replace `path` with exactly `bytes`, owner-only on Unix.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::{
    available_space, file_identity, final_path, pipe_client_is_owner, plain_path, FileIdentity,
    OwnerOnlySecurity,
};

/// Check an open file: one name, not a link, owned by this user and open to no
/// one else.
#[cfg(windows)]
pub fn check_private_file(file: &File) -> io::Result<()> {
    windows::validate(file)
}

/// Check an open folder: a real folder, not a link, owned by this user and open
/// to no one else.
#[cfg(windows)]
pub fn check_private_directory(folder: &File) -> io::Result<()> {
    windows::validate_directory(folder)
}

/// Create a new owner-only file without following a link. Fails with
/// `AlreadyExists` when anything already has that name.
#[cfg(windows)]
pub fn create_private_new(path: &Path) -> io::Result<File> {
    windows::create_private_new(path)
}

/// Like [`create_private_new`], and Windows removes the file when its last
/// handle closes.
#[cfg(windows)]
pub fn create_private_temporary(path: &Path) -> io::Result<File> {
    windows::create_private_temporary(path)
}

/// Open an existing owner-only file for reading and writing, or create it
/// owner-only when `create` is set and nothing is there yet. Never follows a
/// reparse point.
#[cfg(windows)]
pub fn open_private_rw(path: &Path, create: bool) -> io::Result<File> {
    windows::open_rw(path, create)
}

/// Create one folder only this user can open; what it later holds inherits that.
#[cfg(windows)]
pub fn create_private_directory(path: &Path) -> io::Result<()> {
    windows::create_private_directory(path)
}

/// Check that an existing folder is a real folder, not a junction or symlink.
#[cfg(windows)]
pub fn check_directory(path: &Path) -> io::Result<()> {
    windows::check_directory(path)
}

/// Create or atomically replace `path` with exactly `bytes`, owner-only on Unix and Windows.
///
/// This reads no existing content and chooses no alternate path: an existing
/// identity file is only replaced by the caller that already decided to do so.
/// The old file stays whole until the new one is complete, and a symlink at
/// `path` is replaced rather than written through. Use [`was_published`] to
/// tell whether an error left the new file in place.
pub fn write_private(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    write_private_checked(path, bytes, || Ok(()))
}

/// Like [`write_private`], but check the caller just before replacing the file.
pub fn write_private_checked(
    path: &Path,
    bytes: &[u8],
    check: impl FnOnce() -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    publish(
        path,
        |file| file.write_all(bytes),
        |from, to| {
            check().map_err(|error| io::Error::other(error.into_boxed_dyn_error()))?;
            std::fs::rename(from, to)
        },
    )?;
    Ok(())
}

/// Whether a failed [`write_private`] call already replaced the destination.
pub fn was_published(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .and_then(io::Error::get_ref)
        .is_some_and(|source| source.is::<PublishedFileError>())
}

/// Open a private regular file without following the final component.
#[cfg(unix)]
pub fn open_private(path: &Path) -> io::Result<File> {
    use rustix::fs::{open, Mode, OFlags};
    use std::os::unix::fs::MetadataExt;

    let file = File::from(open(
        path,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != rustix::process::geteuid().as_raw()
        || !matches!(metadata.mode() & 0o7777, 0o400 | 0o600)
        || !has_single_link(&file, metadata.nlink())?
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a singly linked, owner-only regular file with mode 0400 or 0600",
        ));
    }
    Ok(file)
}

/// Open a singly linked, owner-only Windows file without following a reparse point.
#[cfg(windows)]
pub fn open_private(path: &Path) -> io::Result<File> {
    windows::open(path)
}

/// Open an existing regular file on targets without a native custody check.
#[cfg(not(any(unix, windows)))]
pub fn open_private(path: &Path) -> io::Result<File> {
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "expected a regular file, not a link",
        ));
    }
    File::open(path)
}

/// Create `path` with exactly `bytes` only if nothing exists there.
///
/// Like `OpenOptions::create_new`, an existing entry fails with `AlreadyExists`
/// and is left untouched. Unlike it, the file appears complete in one step, so a
/// racing reader or a crash never sees it empty or partial. `AlreadyExists` also
/// means this call left nothing behind: a collision whose temporary file could
/// not be removed is reported under another kind, and says so. An error that
/// says the file "was published" means this call created it, so the caller must
/// not create a replacement.
pub fn create_private(path: &Path, bytes: &[u8]) -> io::Result<()> {
    publish(
        path,
        |file| {
            #[cfg(unix)]
            lock_exclusive(file)?;
            file.write_all(bytes)
        },
        rename_new,
    )
}

fn open_private_file(path: &Path, lock: bool) -> io::Result<File> {
    #[cfg(unix)]
    let file = {
        use rustix::fs::{open, Mode, OFlags};
        let flags = if lock {
            OFlags::WRONLY | OFlags::CREATE
        } else {
            OFlags::RDONLY
        };
        File::from(open(
            path,
            flags | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR,
        )?)
    };
    #[cfg(not(unix))]
    let file = {
        let mut options = OpenOptions::new();
        options.read(!lock).write(lock).create(lock);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
            options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        }
        options.open(path)?
    };
    let metadata = file.metadata()?;
    let private = metadata.is_file();
    #[cfg(unix)]
    let private = {
        use std::os::unix::fs::MetadataExt;
        private
            && metadata.uid() == rustix::process::geteuid().as_raw()
            && metadata.mode() & 0o077 == 0
    };
    #[cfg(windows)]
    let private = {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        private && metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
    };
    if !private {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Expected a private regular file.",
        ));
    }
    Ok(file)
}

/// An exclusive lock on a private companion file, let go of when dropped. It
/// unlocks before it closes: a child forked meanwhile shares the open file until
/// it execs, and closing only this copy would leave the lock held for that time.
#[must_use = "the lock is let go of when this is dropped"]
pub struct PrivateLock(Option<File>);

impl PrivateLock {
    /// The locked file, which stays locked until it is closed.
    pub fn into_file(mut self) -> File {
        self.0.take().expect("a private lock holds its file")
    }
}

impl std::ops::Deref for PrivateLock {
    type Target = File;

    fn deref(&self) -> &File {
        self.0.as_ref().expect("a private lock holds its file")
    }
}

impl Drop for PrivateLock {
    fn drop(&mut self) {
        let Some(file) = &self.0 else {
            return;
        };
        #[cfg(unix)]
        let _ = rustix::fs::flock(file, rustix::fs::FlockOperation::Unlock);
        #[cfg(not(unix))]
        let _ = file.unlock();
    }
}

/// Lock `path` exclusively until the returned lock is dropped, creating it
/// owner-only if needed. This blocks while any other handle, in this process or
/// another, holds the lock.
///
/// It serializes a read-modify-write of a file that [`write_private`] replaces.
/// Lock a stable companion file, never the replaced file itself: every
/// replacement is a new inode, so a lock on the old one excludes nobody. Leave
/// the lock file in place, because removing it would let two callers lock
/// different inodes.
pub fn lock_private(path: &Path) -> io::Result<PrivateLock> {
    let file = open_private_file(path, true)?;
    // std's `File::lock` reports Unsupported on Android, so ask for flock directly.
    #[cfg(unix)]
    lock_exclusive(&file)?;
    #[cfg(not(unix))]
    file.lock()?;
    Ok(PrivateLock(Some(file)))
}

/// Open a private companion file and lock it without waiting for another writer.
pub fn try_lock_private(path: &Path) -> io::Result<PrivateLock> {
    let file = open_private_file(path, true)?;
    try_lock(&file)?;
    Ok(PrivateLock(Some(file)))
}

#[cfg(unix)]
pub(crate) fn lock_exclusive(file: &File) -> io::Result<()> {
    // std's File::lock reports Unsupported on Android.
    rustix::fs::flock(file, rustix::fs::FlockOperation::LockExclusive)?;
    Ok(())
}

#[cfg(unix)]
pub(crate) fn has_single_link(file: &File, links: u64) -> io::Result<bool> {
    use rustix::fs::{flock, FlockOperation};
    use rustix::io::Errno;
    use std::{
        os::unix::fs::MetadataExt,
        time::{Duration, Instant},
    };

    if links <= 1 {
        return Ok(links == 1);
    }
    // Give a link publisher time to drop its staging name without waiting
    // indefinitely on a daemon that holds this inode as its startup lock.
    let deadline = Instant::now() + Duration::from_millis(50);
    loop {
        match flock(file, FlockOperation::NonBlockingLockShared) {
            Ok(()) => {
                let links = file.metadata().map(|metadata| metadata.nlink());
                flock(file, FlockOperation::Unlock)?;
                return Ok(links? == 1);
            }
            Err(Errno::WOULDBLOCK) => {
                let links = file.metadata()?.nlink();
                if links <= 1 || Instant::now() >= deadline {
                    return Ok(links == 1);
                }
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(error) => return Err(error.into()),
        }
    }
}

/// Try to lock an already-opened companion file without reopening its path.
/// Use flock on Unix, including Android where std's file locks are unsupported.
pub fn try_lock(file: &File) -> io::Result<()> {
    #[cfg(unix)]
    {
        rustix::fs::flock(file, rustix::fs::FlockOperation::NonBlockingLockExclusive)?;
        Ok(())
    }
    #[cfg(not(unix))]
    file.try_lock().map_err(io::Error::from)
}

/// Write `fill`'s content to a new private file beside `path`, sync it, and let
/// `install` give it the final name. The temporary name is then removed: a rename
/// already consumed it, a link left it beside the final name and a failure left
/// it untouched. Once `install` succeeds the destination is published for good,
/// so later failures are reported as such and never undone.
fn publish(
    path: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
    install: impl FnOnce(&Path, &Path) -> io::Result<()>,
) -> io::Result<()> {
    let (mut file, temporary) = create_temporary(path)?;
    let staged = stage(&mut file, fill);
    // On Unix the staging descriptor may hold the publisher's inode lock.
    #[cfg(not(unix))]
    drop(file);
    let installed = staged.and_then(|()| install(&temporary, path));
    let removed = match std::fs::remove_file(&temporary) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error),
        _ => Ok(()),
    };
    if let Err(error) = installed {
        // Nothing was published: the install error stays the answer. A temporary
        // file that could not be removed is added to it under another kind,
        // because a kind like `AlreadyExists` tells callers nothing was left
        // behind, and this secret-bearing file was.
        return Err(match removed {
            Ok(()) => error,
            Err(left) => io::Error::other(format!(
                "{error}; the temporary file {} was not removed: {left}",
                temporary.display()
            )),
        });
    }
    // The extra name of a link is gone before the sync, which then covers both.
    let removed = removed.map_err(|error| {
        let detail = format!("its temporary file {} was not removed", temporary.display());
        published(path, detail, error)
    });
    let synced = sync_parent(path).map_err(|error| {
        let detail = "its directory could not be synced, so it may not survive a crash";
        published(path, detail, error)
    });
    removed.and(synced)
}

/// Fill and sync a new private temporary file before publication.
pub(crate) fn stage(
    file: &mut File,
    fill: impl FnOnce(&mut File) -> io::Result<()>,
) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        // Owner-only whatever the umask, before any secret byte is written.
        file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    // Refuse filesystems that did not apply the requested ACL before writing.
    #[cfg(windows)]
    windows::validate(file)?;
    fill(file)?;
    file.sync_all()
}

#[derive(Debug)]
struct PublishedFileError {
    message: String,
    source: io::Error,
}

impl fmt::Display for PublishedFileError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}: {}", self.message, self.source)
    }
}

impl std::error::Error for PublishedFileError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.source)
    }
}

/// An error after `path` was published, worded so it is never read as "unchanged".
fn published(path: &Path, detail: impl fmt::Display, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        PublishedFileError {
            message: format!("{} was published, but {detail}", path.display()),
            source: error,
        },
    )
}

/// Give `from` the name `to`, failing with `AlreadyExists` instead of replacing.
///
/// Prefer OS support for a rename that refuses an existing destination.
/// Where unavailable, a hard link leaves `from` for the caller to remove.
pub fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        rename_new_at(rustix::fs::CWD, from, to)?;
        Ok(())
    }
    #[cfg(windows)]
    {
        windows::rename_new(from, to)
    }
    #[cfg(not(any(unix, windows)))]
    {
        std::fs::hard_link(from, to)
    }
}

#[cfg(unix)]
pub(crate) fn rename_new_at(
    dir: impl std::os::fd::AsFd + Copy,
    from: impl rustix::path::Arg + Copy,
    to: impl rustix::path::Arg + Copy,
) -> rustix::io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android", target_vendor = "apple"))]
    {
        use rustix::{
            fs::{renameat_with, RenameFlags},
            io::Errno,
        };
        match renameat_with(dir, from, dir, to, RenameFlags::NOREPLACE) {
            Err(Errno::INVAL | Errno::NOSYS | Errno::OPNOTSUPP) => {}
            result => return result,
        }
    }
    rustix::fs::linkat(dir, from, dir, to, rustix::fs::AtFlags::empty())
}

/// Exclusively create an owner-only file beside `path` under a hidden unique name.
fn create_temporary(path: &Path) -> io::Result<(File, PathBuf)> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "a private file needs a file name",
        )
    })?;
    loop {
        let mut hidden = OsString::from(".");
        hidden.push(name);
        hidden.push(format!(
            ".{}.{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let temporary = path.with_file_name(hidden);
        #[cfg(not(windows))]
        let created = {
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            options.open(&temporary)
        };
        #[cfg(windows)]
        let created = windows::create_private_new(&temporary);
        match created {
            Ok(file) => return Ok((file, temporary)),
            // Left behind by a crashed process that had this pid: take the next name.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

/// Make the new directory entry durable, not just the file contents.
#[cfg(unix)]
fn sync_parent(path: &Path) -> io::Result<()> {
    let parent = match path.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    File::open(parent)?.sync_all()
}

#[cfg(not(unix))]
fn sync_parent(_: &Path) -> io::Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "kanto-private-file-{}-{name}-{:x}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn writes_exact_bytes_and_restricts_permissions() {
        let dir = scratch("write");
        let path = dir.join("record");
        write_private(&path, b"contents").expect("write");
        assert_eq!(std::fs::read(&path).expect("read"), b"contents");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(mode(&path), 0o600);
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
            write_private(&path, b"new").expect("replace");
            assert_eq!(std::fs::read(&path).expect("read"), b"new");
            assert_eq!(mode(&path), 0o600, "a replacement tightens loose modes");
        }
        assert_eq!(names(&dir), ["record"], "no temporary file survives");
        #[cfg(windows)]
        {
            use std::io::Read;

            let mut bytes = Vec::new();
            open_private(&path)
                .unwrap()
                .read_to_end(&mut bytes)
                .unwrap();
            assert_eq!(bytes, b"contents");
            windows::assert_unsafe_files_are_refused(&path);
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn interrupted_write_keeps_the_previous_content() {
        let dir = scratch("interrupted");
        let path = dir.join("record");
        write_private(&path, b"old content").unwrap();
        let error = publish(
            &path,
            |file| {
                file.write_all(b"new con")?;
                Err(io::Error::other("interrupted"))
            },
            |from, to| std::fs::rename(from, to),
        )
        .unwrap_err();
        assert_eq!(error.to_string(), "interrupted");
        assert!(!was_published(&error.into()));
        assert_eq!(std::fs::read(&path).unwrap(), b"old content");
        assert_eq!(names(&dir), ["record"], "the partial file is removed");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_publish_keeps_the_destination_and_removes_the_temporary() {
        let dir = scratch("publish");
        let path = dir.join("record");
        // Renaming a file over a directory fails deterministically, even as root.
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("kept"), b"existing").unwrap();
        let error = write_private(&path, b"new").unwrap_err();
        assert!(!was_published(&error));
        assert_eq!(std::fs::read(path.join("kept")).unwrap(), b"existing");
        assert_eq!(names(&dir), ["record"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn create_never_replaces_an_existing_file() {
        let dir = scratch("create");
        let path = dir.join("key");
        create_private(&path, b"first").unwrap();
        let error = create_private(&path, b"second").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"first");
        assert_eq!(names(&dir), ["key"], "the losing creator leaves nothing");
        #[cfg(unix)]
        assert_eq!(mode(&path), 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn create_refuses_a_dangling_link_without_writing_through_it() {
        let dir = scratch("dangling");
        let (target, path) = (dir.join("target"), dir.join("key"));
        std::os::unix::fs::symlink(&target, &path).unwrap();
        let error = create_private(&path, b"secret").unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(!target.exists(), "nothing is written through the link");
        assert_eq!(names(&dir), ["key"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn interrupted_creation_leaves_no_file() {
        let dir = scratch("interrupted-create");
        let path = dir.join("key");
        publish(
            &path,
            |file| {
                file.write_all(b"half")?;
                Err(io::Error::other("interrupted"))
            },
            rename_new,
        )
        .unwrap_err();
        assert!(names(&dir).is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn linked_install_leaves_no_second_name() {
        use rustix::fs::{flock, FlockOperation};
        use std::{io::Read, os::unix::fs::MetadataExt};

        let dir = scratch("linked");
        let path = dir.join("key");
        std::thread::scope(|scope| {
            let mut reader = None;
            // Force the fallback and open the key while the staging name exists.
            publish(
                &path,
                |file| {
                    lock_exclusive(file)?;
                    file.write_all(b"secret")
                },
                |from, to| {
                    std::fs::hard_link(from, to)?;
                    let file = File::open(to)?;
                    assert_eq!(file.metadata()?.nlink(), 2);
                    assert_eq!(
                        flock(&file, FlockOperation::NonBlockingLockShared),
                        Err(rustix::io::Errno::WOULDBLOCK)
                    );
                    reader = Some(scope.spawn(|| {
                        let mut bytes = Vec::new();
                        open_private(&path)
                            .unwrap()
                            .read_to_end(&mut bytes)
                            .unwrap();
                        bytes
                    }));
                    Ok(())
                },
            )
            .unwrap();
            assert_eq!(reader.unwrap().join().unwrap(), b"secret");
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        assert_eq!(std::fs::metadata(&path).unwrap().nlink(), 1);
        assert_eq!(names(&dir), ["key"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unremovable_temporary_is_reported_without_undoing_the_publication() {
        let dir = scratch("unremovable");
        let path = dir.join("key");
        let error = publish(
            &path,
            |file| file.write_all(b"secret"),
            |from, to| {
                std::fs::rename(from, to)?;
                // A directory under the temporary name cannot be unlinked as a file.
                std::fs::create_dir(from)
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("was published"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"secret");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn collision_with_an_unremovable_temporary_is_not_reported_as_already_exists() {
        let dir = scratch("unremovable-collision");
        let path = dir.join("key");
        create_private(&path, b"winner").unwrap();
        let mut collision = String::new();
        let error = publish(
            &path,
            |file| file.write_all(b"secret"),
            |from, to| {
                let taken = rename_new(from, to).unwrap_err();
                assert_eq!(taken.kind(), io::ErrorKind::AlreadyExists);
                collision = taken.to_string();
                // A directory under the temporary name cannot be unlinked as a file.
                std::fs::remove_file(from)?;
                std::fs::create_dir(from)?;
                Err(taken)
            },
        )
        .unwrap_err();
        assert_ne!(error.kind(), io::ErrorKind::AlreadyExists, "{error}");
        assert!(error.to_string().contains(&collision), "{error}");
        assert!(error.to_string().contains("was not removed"), "{error}");
        assert_eq!(std::fs::read(&path).unwrap(), b"winner");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unsynced_directory_is_reported_as_published() {
        let dir = scratch("unsynced");
        let moved = dir.with_extension("moved");
        let path = dir.join("key");
        let error = publish(
            &path,
            |file| file.write_all(b"secret"),
            |from, to| {
                std::fs::rename(from, to)?;
                // The directory vanishes before it can be synced.
                std::fs::rename(&dir, &moved)
            },
        )
        .unwrap_err();
        assert!(error.to_string().contains("was published"), "{error}");
        assert!(error.to_string().contains("synced"), "{error}");
        assert!(was_published(&error.into()));
        assert_eq!(std::fs::read(moved.join("key")).unwrap(), b"secret");
        std::fs::remove_dir_all(&moved).unwrap();
    }

    #[test]
    fn lock_serializes_a_read_modify_write() {
        const WRITERS: usize = 8;
        let dir = scratch("lock");
        let (record, lock) = (dir.join("counter"), dir.join("counter.lock"));
        write_private(&record, b"0").unwrap();
        let start = Barrier::new(WRITERS);
        std::thread::scope(|scope| {
            for _ in 0..WRITERS {
                scope.spawn(|| {
                    start.wait();
                    let _lock = lock_private(&lock).unwrap();
                    let count: usize = std::fs::read_to_string(&record).unwrap().parse().unwrap();
                    write_private(&record, (count + 1).to_string().as_bytes()).unwrap();
                });
            }
        });
        assert_eq!(
            std::fs::read_to_string(&record).unwrap(),
            WRITERS.to_string(),
            "no writer overwrote another's update"
        );
        assert_eq!(names(&dir), ["counter", "counter.lock"]);
        #[cfg(unix)]
        assert_eq!(mode(&lock), 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn racing_creators_publish_exactly_one_complete_file() {
        const CREATORS: usize = 8;
        let dir = scratch("race");
        let path = dir.join("key");
        let start = Barrier::new(CREATORS);
        let outcomes: Vec<io::Result<()>> = std::thread::scope(|scope| {
            let mut creators = Vec::new();
            for creator in 0..CREATORS {
                let (path, start) = (&path, &start);
                creators.push(scope.spawn(move || {
                    start.wait();
                    create_private(path, &vec![creator as u8; 64 * 1024])
                }));
            }
            creators
                .into_iter()
                .map(|creator| creator.join().unwrap())
                .collect()
        });
        let winners: Vec<usize> = (0..CREATORS)
            .filter(|&creator| outcomes[creator].is_ok())
            .collect();
        assert_eq!(winners.len(), 1, "exactly one creator wins");
        for error in outcomes.iter().filter_map(|outcome| outcome.as_ref().err()) {
            assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        }
        assert_eq!(
            std::fs::read(&path).unwrap(),
            vec![winners[0] as u8; 64 * 1024],
            "the file holds the winner's complete content"
        );
        assert_eq!(names(&dir), ["key"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
