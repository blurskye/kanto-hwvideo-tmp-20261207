//! Descriptor-relative filesystem access. Symlink components never acquire authority.
use anyhow::{ensure, Context, Result};

pub mod protection;
mod search;
use rustix::fs::{self, Mode, OFlags};
use std::{
    ffi::OsString,
    fs::File,
    io::{Read, Seek, Write},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Component, Path},
    sync::atomic::{AtomicU64, Ordering},
};

#[derive(Debug)]
pub(super) struct InvalidTextFile(&'static str);
impl std::fmt::Display for InvalidTextFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for InvalidTextFile {}

#[derive(Debug)]
pub(super) struct ProjectDirectoryUnavailable(&'static str);
impl std::fmt::Display for ProjectDirectoryUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}
impl std::error::Error for ProjectDirectoryUnavailable {}

/// Resolve the host path of an already-open project descriptor.
#[cfg(target_os = "linux")]
pub(crate) fn descriptor_path(file: &File) -> Result<std::path::PathBuf> {
    use std::os::fd::AsRawFd;
    Ok(std::fs::read_link(format!(
        "/proc/self/fd/{}",
        file.as_raw_fd()
    ))?)
}

#[cfg(target_os = "macos")]
pub(crate) fn descriptor_path(file: &File) -> Result<std::path::PathBuf> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    let mut path = [0u8; libc::MAXPATHLEN as usize];
    // SAFETY: F_GETPATH writes at most MAXPATHLEN bytes to the live buffer.
    if unsafe { libc::fcntl(file.as_raw_fd(), libc::F_GETPATH, path.as_mut_ptr()) } < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let len = path
        .iter()
        .position(|byte| *byte == 0)
        .context("Project path is too long.")?;
    Ok(std::ffi::OsStr::from_bytes(&path[..len]).into())
}

pub(crate) enum ExpectedFile<'a> {
    Any,
    Absent,
    Content(&'a str),
    Unchanged(&'a std::fs::Metadata),
}

const WORKTREE_EXCLUDE_RULE: &[u8] = b".kanto/worktrees/";

/// Detect the exact rule and whether appending needs a separator, using
/// constant memory even for an exclude file with a very long line.
fn scan_worktree_exclude(file: &mut File) -> Result<(bool, bool)> {
    let mut buffer = [0; 8192];
    let mut prefix = Some(0);
    let mut needs_newline = false;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            return Ok((prefix == Some(WORKTREE_EXCLUDE_RULE.len()), needs_newline));
        }
        for &byte in &buffer[..read] {
            needs_newline = byte != b'\n';
            if needs_newline {
                prefix = prefix.and_then(|len| {
                    (WORKTREE_EXCLUDE_RULE.get(len) == Some(&byte)
                        || (len == WORKTREE_EXCLUDE_RULE.len() && byte == b'\r'))
                        .then_some(len + 1)
                });
            } else {
                if prefix.is_some_and(|len| len >= WORKTREE_EXCLUDE_RULE.len()) {
                    return Ok((true, false));
                }
                prefix = Some(0);
            }
        }
    }
}

pub(crate) enum CopyEntry {
    File(File),
    Symlink(std::path::PathBuf),
    Directory,
}

pub(super) struct ContentMismatch(pub Vec<u8>);

impl std::fmt::Display for ContentMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("File changed before publication; inspect it before retrying.")
    }
}

impl std::error::Error for ContentMismatch {}

impl std::fmt::Debug for ContentMismatch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ContentMismatch")
    }
}

pub struct Directory(
    File,
    Option<std::sync::Arc<crate::projects::files::protection::ProtectedFiles>>,
);

pub(crate) struct DirectoryEntries {
    pub(crate) entries: Vec<(String, fs::FileType)>,
    pub(crate) scanned: usize,
    pub(crate) truncated: bool,
}

impl Directory {
    fn root(path: impl AsRef<Path>) -> Result<File> {
        let path = path.as_ref();
        ensure!(path.is_absolute(), "Project root must be absolute.");
        let mut dir = File::from(fs::open(
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        for part in path.components() {
            match part {
                Component::RootDir => {}
                Component::Normal(name) => {
                    dir = File::from(fs::openat(
                        &dir,
                        name,
                        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                        Mode::empty(),
                    )?);
                }
                _ => anyhow::bail!("Project root is not canonical."),
            }
        }
        Ok(dir)
    }
    /// A canonical absolute folder, walked from `/` without following a link.
    pub(crate) fn at(path: &Path) -> Result<Self> {
        Ok(Self(Self::root(path)?, None))
    }
    pub fn identity(path: &str) -> Result<(String, String)> {
        let metadata = Self::root(path)?.metadata()?;
        Ok((metadata.dev().to_string(), metadata.ino().to_string()))
    }
    pub fn open(path: &str, device: &str, inode: &str) -> Result<Self> {
        use rustix::io::Errno;

        let file = Self::root(path).map_err(|error| {
            if matches!(
                error.downcast_ref::<Errno>().copied(),
                Some(Errno::NOENT | Errno::NOTDIR | Errno::LOOP)
            ) {
                error.context(ProjectDirectoryUnavailable(
                    "Project directory is missing or is no longer a directory.",
                ))
            } else {
                error
            }
        })?;
        let metadata = file.metadata()?;
        if metadata.dev().to_string() != device || metadata.ino().to_string() != inode {
            return Err(ProjectDirectoryUnavailable(
                "Project directory was replaced; register it explicitly again.",
            )
            .into());
        }
        Ok(Self(file, None))
    }
    /// Retains the actual descriptor owner; no path reopen or identity callback.
    pub fn with_protection(
        mut self,
        protection: std::sync::Arc<crate::projects::files::protection::ProtectedFiles>,
    ) -> Result<Self> {
        ensure!(self.1.is_none(), "Project protection cannot be replaced.");
        protection.validate_project(&self.0)?;
        self.1 = Some(protection);
        Ok(self)
    }
    pub(crate) fn protection_root(&self) -> Result<File> {
        Ok(self.0.try_clone()?)
    }
    fn guard_directory(&self, dir: &File) -> Result<()> {
        if let Some(protection) = &self.1 {
            protection.check_directory(dir)?;
        }
        Ok(())
    }
    fn guard_file(&self, file: &File) -> Result<()> {
        if let Some(protection) = &self.1 {
            protection.check_regular_file(file)?;
        }
        Ok(())
    }
    pub(super) fn guard_entry(&self, dir: &File, name: &std::ffi::OsStr) -> Result<()> {
        self.guard_directory(dir)?;
        if let Some(protection) = &self.1 {
            protection.check_entry(dir, name)?;
        }
        Ok(())
    }
    pub(crate) fn parts(path: &str) -> Result<Vec<&std::ffi::OsStr>> {
        ensure!(path.len() <= 4096, "Project path exceeds 4096 bytes.");
        Path::new(path)
            .components()
            .filter(|c| *c != Component::CurDir)
            .map(|c| match c {
                Component::Normal(name) => Ok(name),
                _ => anyhow::bail!("Project paths must be relative, without parent traversal."),
            })
            .collect()
    }
    pub(crate) fn writable_parts(path: &str) -> Result<Vec<&std::ffi::OsStr>> {
        let parts = Self::parts(path)?;
        ensure!(!path.contains('\0'), "Project path contains a NUL byte.");
        // Repository metadata can install commands executed by later git calls.
        // File tools edit working files; trusted git operations own metadata.
        ensure!(
            !parts
                .iter()
                .any(|part| part.as_encoded_bytes().eq_ignore_ascii_case(b".git")),
            "File tools cannot write .git metadata. Use an authorized git operation instead."
        );
        Ok(parts)
    }
    /// Creates missing directories and makes each parent entry durable.
    #[cfg(target_os = "linux")]
    pub(crate) fn directory_synced(&self, parts: &[&std::ffi::OsStr]) -> Result<File> {
        let mut created = CreatedParents::new(self);
        let dir = self.walk_directory(parts, Some(&mut created), true)?;
        created.entries.clear();
        Ok(dir)
    }

    pub(crate) fn existing_directory(&self, parts: &[&std::ffi::OsStr]) -> Result<File> {
        self.directory(parts, None)
    }

    fn directory(
        &self,
        parts: &[&std::ffi::OsStr],
        created: Option<&mut CreatedParents<'_>>,
    ) -> Result<File> {
        self.walk_directory(parts, created, false)
    }

    fn walk_directory(
        &self,
        parts: &[&std::ffi::OsStr],
        mut created: Option<&mut CreatedParents<'_>>,
        sync_parents: bool,
    ) -> Result<File> {
        let mut dir = self.0.try_clone()?;
        self.guard_directory(&dir)?;
        for name in parts {
            self.guard_directory(&dir)?;
            if let Some(created) = created.as_deref_mut() {
                let parent = dir.try_clone()?;
                match fs::mkdirat(&dir, *name, Mode::from_raw_mode(0o700)) {
                    Ok(()) => {
                        let stat = fs::statat(&dir, *name, fs::AtFlags::SYMLINK_NOFOLLOW)?;
                        ensure!(
                            fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::Directory,
                            "A newly created directory was replaced."
                        );
                        created.entries.push((
                            parent,
                            (*name).to_owned(),
                            stat.st_dev as u64,
                            stat.st_ino as u64,
                        ));
                    }
                    Err(rustix::io::Errno::EXIST) => {}
                    Err(error) => return Err(error.into()),
                }
            }
            let child = File::from(fs::openat(
                &dir,
                *name,
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )?);
            self.guard_directory(&child)?;
            if sync_parents {
                // An existing entry can be from a previous interrupted or unsynced creation.
                dir.sync_all()?;
            }
            dir = child;
        }
        Ok(dir)
    }
    /// Check metadata only, without opening the leaf or following a symlink.
    pub(crate) fn regular_file_exists(&self, path: &str) -> Result<bool> {
        use rustix::io::Errno;
        let parts = Self::parts(path)?;
        let (name, parents) = parts.split_last().context("Choose a file.")?;
        let result = (|| -> Result<bool> {
            let parent = self.directory(parents, None)?;
            self.guard_entry(&parent, name)?;
            let stat = fs::statat(&parent, *name, fs::AtFlags::SYMLINK_NOFOLLOW)?;
            Ok(fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::RegularFile)
        })();
        match result {
            Err(error)
                if matches!(
                    error.downcast_ref::<Errno>().copied(),
                    Some(Errno::NOENT | Errno::NOTDIR | Errno::LOOP)
                ) =>
            {
                Ok(false)
            }
            other => other,
        }
    }

    pub fn read(&self, path: &str) -> Result<String> {
        let parts = Self::parts(path)?;
        let (name, parents) = parts.split_last().context("Choose a file.")?;
        let dir = self.directory(parents, None)?;
        let content = self.read_at(&dir, name)?;
        if content.len() > 256 * 1024 {
            return Err(InvalidTextFile("File exceeds the 256 KiB read limit.").into());
        }
        Ok(content)
    }
    pub fn read_page(
        &self,
        path: &str,
        range: super::read::PageRange,
    ) -> Result<super::read::Page> {
        let parts = Self::parts(path)?;
        let (name, parents) = parts.split_last().context("Choose a file.")?;
        let dir = self.directory(parents, None)?;
        let file = match self.open_read_at(&dir, name) {
            Ok(file) => file,
            Err(error)
                if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
            {
                // A read grant covers this path, not filenames in its parent directory.
                anyhow::bail!("File not found: {path}.")
            }
            Err(error) => return Err(error),
        };
        super::read::page(file, range)
    }
    fn open_read_at(&self, dir: &File, name: &std::ffi::OsStr) -> Result<File> {
        self.guard_directory(dir)?;
        let file = File::from(fs::openat(
            dir,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        if !file.metadata()?.is_file() {
            return Err(InvalidTextFile("Only regular files can be read.").into());
        }
        self.guard_file(&file)?;
        Ok(file)
    }
    /// Open a selected entry without following links. Live source entries
    /// also receive the private storage checks.
    pub(crate) fn copy_entry(
        &self,
        path: &Path,
        private: Option<&protection::CopyProtection>,
    ) -> Result<Option<CopyEntry>> {
        use std::os::unix::ffi::OsStrExt;

        let allows_directory = |dir: &File| match private {
            Some(private) => private.allows_directory(&self.0, dir),
            None => Ok(true),
        };
        let entry: Result<Option<CopyEntry>> = (|| {
            let mut dir = self.0.try_clone()?;
            if !allows_directory(&dir)? {
                return Ok(None);
            }
            let mut parts = path.components().peekable();
            while let Some(part) = parts.next() {
                let Component::Normal(name) = part else {
                    anyhow::bail!("Copy paths must stay inside the project.");
                };
                if name.as_encoded_bytes().eq_ignore_ascii_case(b".git") {
                    return Ok(None);
                }
                if parts.peek().is_some() {
                    dir = Self::directory_entry(&dir, name)?;
                    if !allows_directory(&dir)? {
                        return Ok(None);
                    }
                    continue;
                }

                let stat = fs::statat(&dir, name, fs::AtFlags::SYMLINK_NOFOLLOW)?;
                return match fs::FileType::from_raw_mode(stat.st_mode) {
                    fs::FileType::RegularFile => {
                        let file = self.open_read_at(&dir, name)?;
                        let meta = file.metadata()?;
                        if !allows_directory(&dir)?
                            || match private {
                                Some(private) => !private.allows_file(&file)?,
                                None => false,
                            }
                        {
                            return Ok(None);
                        }
                        ensure!(meta.nlink() == 1, "Copy files must not be hardlinked.");
                        Ok(Some(CopyEntry::File(file)))
                    }
                    fs::FileType::Symlink => {
                        let target = fs::readlinkat(&dir, name, Vec::new())?;
                        let target = Path::new(std::ffi::OsStr::from_bytes(target.as_bytes()));
                        Ok(Some(CopyEntry::Symlink(target.to_owned())))
                    }
                    fs::FileType::Directory => {
                        let child = Self::directory_entry(&dir, name)?;
                        Ok(allows_directory(&child)?.then_some(CopyEntry::Directory))
                    }
                    _ => Ok(None),
                };
            }
            Ok(Some(CopyEntry::Directory))
        })();
        match entry {
            Err(error)
                if matches!(
                    error.downcast_ref::<rustix::io::Errno>().copied(),
                    Some(
                        rustix::io::Errno::NOENT
                            | rustix::io::Errno::NOTDIR
                            | rustix::io::Errno::LOOP
                    )
                ) =>
            {
                Ok(None)
            }
            other => other,
        }
    }

    fn directory_entry(dir: &File, name: &std::ffi::OsStr) -> Result<File> {
        Ok(File::from(fs::openat(
            dir,
            name,
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?))
    }

    fn read_at(&self, dir: &File, name: &std::ffi::OsStr) -> Result<String> {
        Ok(String::from_utf8(self.read_bytes_at(dir, name)?)?)
    }

    fn read_bytes_at(&self, dir: &File, name: &std::ffi::OsStr) -> Result<Vec<u8>> {
        let file = self.open_read_at(dir, name)?;
        let mut bytes = Vec::new();
        file.take(super::edits::MAX_EDIT_BYTES as u64 + 1)
            .read_to_end(&mut bytes)?;
        ensure!(
            bytes.len() <= super::edits::MAX_EDIT_BYTES,
            InvalidTextFile("File exceeds the 512 KiB edit limit.")
        );
        Ok(bytes)
    }
    /// Tests regular-file presence without applying the text reader's limits.
    pub fn file_exists(&self, path: &str) -> Result<bool> {
        match self.open_file(path) {
            Ok(_) => Ok(true),
            Err(error)
                if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
    /// Absence is distinct from unreadable, binary, oversized or unsafe paths.
    pub fn read_optional(&self, path: &str) -> Result<Option<String>> {
        let parts = Self::parts(path)?;
        let (name, parents) = parts.split_last().context("Choose a file.")?;
        let read = self
            .directory(parents, None)
            .and_then(|dir| self.read_at(&dir, name));
        match read {
            Ok(content) => Ok(Some(content)),
            Err(error)
                if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
            {
                Ok(None)
            }
            Err(error) => Err(error),
        }
    }
    /// A fresh open-file description makes flock arbitrate even separate calls
    /// using this same frozen Directory. No lock files are written into projects.
    pub fn mutation_lease(&self) -> Result<File> {
        self.guard_directory(&self.0)?;
        let file = File::from(fs::openat(
            &self.0,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        fs::flock(&file, fs::FlockOperation::NonBlockingLockExclusive)
            .context("Project is busy with another mutation. No new operation started.")?;
        self.guard_directory(&file)?;
        Ok(file)
    }
    /// Overlapping grants must also serialize at the physical target's parent.
    /// The root lease already covers this directory when they are identical.
    fn publication_lease(&self, dir: &File) -> Result<Option<File>> {
        let root = self.0.metadata()?;
        let target = dir.metadata()?;
        if root.dev() == target.dev() && root.ino() == target.ino() {
            return Ok(None);
        }
        let file = File::from(fs::openat(
            dir,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        lock_publication_directory(&file)?;
        Ok(Some(file))
    }
    pub(crate) fn subdirectory(&self, path: &str, create: bool) -> Result<Self> {
        let mut created = CreatedParents::new(self);
        let directory = self.directory(&Self::parts(path)?, create.then_some(&mut created))?;
        created.entries.clear();
        Ok(Self(directory, self.1.clone()))
    }
    pub(crate) fn file_identity(&self) -> Result<(u64, u64)> {
        let metadata = self.0.metadata()?;
        Ok((metadata.dev(), metadata.ino()))
    }
    pub fn same_directory(&self, other: &Self) -> Result<bool> {
        Ok(self.file_identity()? == other.file_identity()?)
    }
    pub fn check_directory(&self, path: &str) -> Result<()> {
        self.directory(&Self::parts(path)?, None)?;
        Ok(())
    }
    /// Fresh descriptor-relative directory handle; no root/path/symlink fallback.
    pub(crate) fn listing_directory(&self, path: &str) -> Result<File> {
        let dir = self.directory(&Self::parts(path)?, None)?;
        let directory = File::from(fs::openat(
            &dir,
            ".",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
        self.guard_directory(&directory)?;
        Ok(directory)
    }
    pub fn write(&self, path: &str, content: &str) -> Result<()> {
        let _lease = self.mutation_lease()?;
        self.write_locked(path, content, ExpectedFile::Any)
    }
    // Callers must hold the project lease. Exact revalidation also detects
    // non-cooperating editor changes observed before publication; it is not a
    // filesystem transaction against arbitrary concurrent host processes.
    pub(crate) fn write_locked(
        &self,
        path: &str,
        content: &str,
        expected: ExpectedFile<'_>,
    ) -> Result<()> {
        self.write_locked_with_permissions(path, content, expected, None)
    }

    pub(crate) fn write_locked_with_permissions(
        &self,
        path: &str,
        content: &str,
        expected: ExpectedFile<'_>,
        new_permissions: Option<u32>,
    ) -> Result<()> {
        ensure!(
            content.len() <= super::edits::MAX_EDIT_BYTES,
            "Content exceeds the 512 KiB write limit."
        );
        let parts = Self::writable_parts(path)?;
        let (name, parents) = parts.split_last().context("Choose a file.")?;
        let mut created = CreatedParents::new(self);
        let dir = self.directory(
            parents,
            (!matches!(expected, ExpectedFile::Content(_))).then_some(&mut created),
        )?;
        let _publication = self.publication_lease(&dir)?;
        self.publish_file(
            &dir,
            name,
            expected,
            new_permissions,
            &mut created,
            |file| {
                file.write_all(content.as_bytes())?;
                Ok(())
            },
        )
    }

    /// Preserve Git's existing exclude rules as bytes. The caller holds the
    /// project mutation lease and this directory is the repository metadata.
    pub(crate) fn exclude_worktrees(&self) -> Result<()> {
        let mut created = CreatedParents::new(self);
        let dir = self.directory(&[std::ffi::OsStr::new("info")], Some(&mut created))?;
        let name = std::ffi::OsStr::new("exclude");
        let _publication = self.publication_lease(&dir)?;
        let (previous, before, needs_newline) = match self.open_read_at(&dir, name) {
            Ok(mut previous) => {
                let before = previous.metadata()?;
                let (found, needs_newline) = scan_worktree_exclude(&mut previous)?;
                if found {
                    return Ok(());
                }
                previous.rewind()?;
                (Some(previous), Some(before), needs_newline)
            }
            Err(error)
                if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
            {
                (None, None, false)
            }
            Err(error) => return Err(error),
        };
        let expected = before
            .as_ref()
            .map_or(ExpectedFile::Absent, ExpectedFile::Unchanged);
        self.publish_file(&dir, name, expected, None, &mut created, |file| {
            if let Some(mut previous) = previous {
                std::io::copy(&mut previous, file)?;
            }
            if needs_newline {
                file.write_all(b"\n")?;
            }
            file.write_all(WORKTREE_EXCLUDE_RULE)?;
            file.write_all(b"\n")?;
            Ok(())
        })
    }

    // Caller holds the parent directory's publication lease.
    fn publish_file(
        &self,
        dir: &File,
        name: &std::ffi::OsStr,
        expected: ExpectedFile<'_>,
        new_permissions: Option<u32>,
        created: &mut CreatedParents<'_>,
        write: impl FnOnce(&mut File) -> Result<()>,
    ) -> Result<()> {
        let permissions = match self.open_read_at(dir, name) {
            Ok(target) => target.metadata()?.permissions().mode() & 0o777,
            Err(error)
                if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
            {
                new_permissions.unwrap_or(0o600)
            }
            Err(error) => return Err(error),
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let temporary = format!(
            ".kanto-write-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        );
        self.guard_directory(dir)?;
        let mut file = File::from(fs::openat(
            dir,
            temporary.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?);
        let result = (|| -> Result<()> {
            self.guard_directory(dir)?;
            self.guard_file(&file)?;
            write(&mut file)?;
            file.set_permissions(std::fs::Permissions::from_mode(permissions))?;
            file.sync_all()?;
            if let ExpectedFile::Content(expected) = expected {
                self.check_expected_content_at(&dir, name, expected)?;
            }
            // Recheck after sync/preview waits inside the publication closure.
            match self.open_read_at(dir, name) {
                Ok(target) => {
                    if let ExpectedFile::Unchanged(before) = expected {
                        let after = target.metadata()?;
                        ensure!(
                            before.dev() == after.dev()
                                && before.ino() == after.ino()
                                && before.len() == after.len()
                                && before.modified()? == after.modified()?
                                && (before.ctime(), before.ctime_nsec())
                                    == (after.ctime(), after.ctime_nsec()),
                            "File changed before publication; inspect it before retrying."
                        );
                    }
                }
                Err(error)
                    if error.downcast_ref::<rustix::io::Errno>()
                        == Some(&rustix::io::Errno::NOENT)
                        && matches!(expected, ExpectedFile::Any | ExpectedFile::Absent) => {}
                Err(error) => return Err(error),
            }
            self.guard_file(&file)?;
            if matches!(expected, ExpectedFile::Absent) {
                // Refuse replacement even if an external writer creates the
                // target after our last read.
                fs::renameat_with(
                    dir,
                    temporary.as_str(),
                    dir,
                    name,
                    fs::RenameFlags::NOREPLACE,
                )
                .context("File changed before publication; inspect it before retrying.")?;
            } else {
                fs::renameat(dir, temporary.as_str(), dir, name)?;
            }
            // From here the new file is visible even if syncing the directory fails.
            created.entries.clear();
            dir.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::unlinkat(dir, temporary.as_str(), fs::AtFlags::empty());
        }
        result
    }
    /// Validates a move destination whose bytes already match without replacing it.
    /// Callers must hold the project lease.
    pub(super) fn validate_file_locked(&self, path: &str, expected: &str) -> Result<()> {
        let parts = Self::writable_parts(path)?;
        let (name, parents) = parts.split_last().context("Choose a file.")?;
        let dir = self.directory(parents, None)?;
        let _publication = self.publication_lease(&dir)?;
        self.check_expected_content_at(&dir, name, expected)
    }

    fn check_expected_content_at(
        &self,
        dir: &File,
        name: &std::ffi::OsStr,
        expected: &str,
    ) -> Result<()> {
        let observed = self.read_bytes_at(dir, name)?;
        if observed.as_slice() != expected.as_bytes() {
            return Err(ContentMismatch(observed).into());
        }
        Ok(())
    }

    /// Callers must hold the project lease. Removes a regular file whose text
    /// is still `expected`, so a file changed since it was read is kept.
    pub(crate) fn remove_locked(&self, path: &str, expected: &str) -> Result<()> {
        let parts = Self::writable_parts(path)?;
        let (name, parents) = parts.split_last().context("Choose a file.")?;
        let dir = self.directory(parents, None)?;
        let _publication = self.publication_lease(&dir)?;
        ensure!(
            self.read_at(&dir, name)? == expected,
            "File changed before it was deleted; inspect it before retrying."
        );
        self.guard_entry(&dir, name)?;
        fs::unlinkat(&dir, *name, fs::AtFlags::empty())?;
        dir.sync_all()?;
        Ok(())
    }
    /// Opens a regular file below this directory; no link is followed.
    pub(crate) fn open_file(&self, path: &str) -> Result<File> {
        let parts = Self::parts(path)?;
        let (name, parents) = parts.split_last().context("Choose a file.")?;
        let dir = self.directory(parents, None)?;
        self.open_read_at(&dir, name)
    }
    /// Distinguishes directory entries that preflight found to share an inode.
    pub(super) fn ensure_distinct_file_entries(&self, a: &str, b: &str, links: u64) -> Result<()> {
        let a_parts = Self::writable_parts(a)?;
        let b_parts = Self::writable_parts(b)?;
        let (a_name, a_parents) = a_parts.split_last().context("Choose a file.")?;
        let (b_name, b_parents) = b_parts.split_last().context("Choose a file.")?;
        let a_dir = self.directory(a_parents, None)?;
        let a_parent = a_dir.metadata()?;
        let b_parent = self.directory(b_parents, None)?.metadata()?;
        if (a_parent.dev(), a_parent.ino()) != (b_parent.dev(), b_parent.ino()) {
            return Ok(());
        }
        ensure!(
            links > 1 && a_name != b_name,
            "{a} and {b} alias the same entry."
        );

        // Different spellings alone don't prove distinct hardlinks: verify
        // that both names are actually listed in the shared parent.
        let mut found_a = false;
        let mut found_b = false;
        for entry in fs::Dir::read_from(&a_dir)? {
            let entry = entry?;
            let name = entry.file_name().to_bytes();
            found_a |= name == a_name.as_encoded_bytes();
            found_b |= name == b_name.as_encoded_bytes();
            if found_a && found_b {
                return Ok(());
            }
        }
        anyhow::bail!("Cannot distinguish the directory entries for {a} and {b}.")
    }

    /// What `path` is below this directory, without following a link. `None`
    /// when it is not there or a parent is a link.
    pub(crate) fn kind(&self, path: &str) -> Option<fs::FileType> {
        let parts = Self::parts(path).ok()?;
        let Some((name, parents)) = parts.split_last() else {
            return Some(fs::FileType::Directory);
        };
        let dir = self.directory(parents, None).ok()?;
        let stat = fs::statat(&dir, *name, fs::AtFlags::SYMLINK_NOFOLLOW).ok()?;
        Some(fs::FileType::from_raw_mode(stat.st_mode))
    }
    /// Bounded scan of names directly inside `path`, without resolving links.
    pub(crate) fn entries(&self, path: &str, limit: usize) -> Result<DirectoryEntries> {
        let dir = self.directory(&Self::parts(path)?, None)?;
        let mut listing = DirectoryEntries {
            entries: Vec::new(),
            scanned: 0,
            truncated: false,
        };
        for entry in fs::Dir::read_from(&dir)? {
            let entry = entry?;
            let name = entry.file_name();
            if matches!(name.to_bytes(), b"." | b"..") {
                continue;
            }
            // One lookahead detects overflow even when entries can't be decoded or read.
            if listing.scanned == limit {
                listing.truncated = true;
                break;
            }
            listing.scanned += 1;
            let Ok(text) = name.to_str() else {
                continue;
            };
            let Ok(stat) = fs::statat(&dir, name, fs::AtFlags::SYMLINK_NOFOLLOW) else {
                continue;
            };
            listing
                .entries
                .push((text.to_owned(), fs::FileType::from_raw_mode(stat.st_mode)));
        }
        Ok(listing)
    }
}

fn lock_publication_directory(dir: &File) -> Result<()> {
    fs::flock(dir, fs::FlockOperation::NonBlockingLockExclusive)
        .context("File directory is busy with another mutation. No write started.")
}

// Best-effort rollback of just the empty directories created by this walk.
// Keep parent descriptors; never chase a replacement path during cleanup.
struct CreatedParents<'a> {
    owner: &'a Directory,
    entries: Vec<(File, OsString, u64, u64)>,
}

impl<'a> CreatedParents<'a> {
    fn new(owner: &'a Directory) -> Self {
        Self {
            owner,
            entries: Vec::new(),
        }
    }
}

impl Drop for CreatedParents<'_> {
    fn drop(&mut self) {
        for (parent, name, device, inode) in self.entries.drain(..).rev() {
            if self.owner.guard_directory(&parent).is_err() {
                continue;
            }
            let child = match fs::openat(
                &parent,
                name.as_os_str(),
                OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            ) {
                Ok(child) => {
                    let child = File::from(child);
                    if !child
                        .metadata()
                        .is_ok_and(|m| m.dev() == device && m.ino() == inode)
                    {
                        continue;
                    }
                    Some(child)
                }
                Err(rustix::io::Errno::ACCESS | rustix::io::Errno::PERM) => None,
                Err(_) => continue,
            };
            match child.as_ref().map(|dir| self.owner.guard_directory(dir)) {
                Some(Ok(())) => {}
                Some(Err(error))
                    if !matches!(
                        error.downcast_ref::<rustix::io::Errno>().copied(),
                        Some(rustix::io::Errno::ACCESS | rustix::io::Errno::PERM)
                    ) =>
                {
                    continue;
                }
                _ => {
                    // The child can deny opening or searching without preventing
                    // removal of its empty entry through the parent.
                    if self.owner.1.as_ref().is_some_and(|protection| {
                        protection
                            .check_unopened_child(&parent, (device, inode))
                            .is_err()
                    }) {
                        continue;
                    }
                }
            }
            // The fresh child descriptor can be locked without opening ".",
            // which would require search permission even if opening succeeded.
            if child
                .as_ref()
                .is_some_and(|dir| lock_publication_directory(dir).is_err())
            {
                continue;
            }
            let current = fs::statat(&parent, name.as_os_str(), fs::AtFlags::SYMLINK_NOFOLLOW);
            if current.is_ok_and(|stat| {
                stat.st_dev as u64 == device
                    && stat.st_ino as u64 == inode
                    && fs::FileType::from_raw_mode(stat.st_mode) == fs::FileType::Directory
            }) {
                let _ = fs::unlinkat(&parent, name.as_os_str(), fs::AtFlags::REMOVEDIR);
            }
        }
    }
}
