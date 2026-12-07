//! Owner-private descriptor-relative blob I/O. Never follow symlinks in roots,
//! hash directories, final objects or temporary files.
use crate::attachments::Failure;
use anyhow::{ensure, Context};
use rustix::fs::{self, Mode, OFlags};
use std::{
    fs::File,
    io::{self, Read, Seek, Write},
    os::unix::fs::MetadataExt,
    path::{Component, Path},
    sync::Mutex,
};

const FREE_SPACE_RESERVE: u64 = 256 * 1024 * 1024;
// Keep the free-space check and the write together across staging and blob copies.
static SPACE_CHECK: Mutex<()> = Mutex::new(());

pub(in crate::attachments) fn check_space(file: &File, additional: u64) -> io::Result<()> {
    let stats = fs::fstatvfs(file).map_err(io::Error::from)?;
    let block = u128::from(stats.f_frsize).max(1);
    let available = u128::from(stats.f_bavail) * block;
    let additional = u128::from(additional).div_ceil(block) * block;
    if available < u128::from(FREE_SPACE_RESERVE) + additional {
        return Err(io::Error::other(Failure::Invalid));
    }
    Ok(())
}

pub(in crate::attachments) fn write_all_with_reserve(
    mut file: &File,
    bytes: &[u8],
    additional: u64,
) -> io::Result<()> {
    let _guard = SPACE_CHECK
        .lock()
        .map_err(|_| io::Error::other("Attachment storage lock unavailable."))?;
    check_space(file, additional)?;
    file.write_all(bytes)
}

pub(in crate::attachments) fn write_all_at_with_reserve(
    file: &File,
    bytes: &[u8],
    offset: u64,
) -> io::Result<()> {
    use std::os::unix::fs::FileExt;

    let _guard = SPACE_CHECK
        .lock()
        .map_err(|_| io::Error::other("Attachment storage lock unavailable."))?;
    check_space(file, bytes.len() as u64)?;
    file.write_all_at(bytes, offset)
}

pub(in crate::attachments) fn read_at(
    file: &File,
    bytes: &mut [u8],
    offset: u64,
) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, bytes, offset)
}

pub(in crate::attachments) fn read_exact_at(
    file: &File,
    bytes: &mut [u8],
    offset: u64,
) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, bytes, offset)
}

pub(in crate::attachments) fn storage_error(error: io::Error) -> anyhow::Error {
    if error.get_ref().is_some_and(|err| err.is::<Failure>()) {
        Failure::Invalid.into()
    } else {
        error.into()
    }
}

pub(in crate::attachments) struct ReservedWriter<'a>(pub &'a File);

impl Write for ReservedWriter<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        write_all_with_reserve(self.0, bytes, bytes.len() as u64)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn directory(parent: &File, name: &std::ffi::OsStr, create: bool) -> anyhow::Result<File> {
    if create {
        match fs::mkdirat(parent, name, Mode::from_raw_mode(0o700)) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(e) => return Err(e.into()),
        }
        // Sync even on EEXIST: a concurrent writer may have just created it.
        parent.sync_all()?;
    }
    Ok(File::from(fs::openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?))
}
/// The blob folder: an open directory descriptor here, a checked path on Windows.
pub(super) type Root = File;

pub(super) fn root(path: &Path) -> anyhow::Result<File> {
    open_root(path, true)
}

fn open_root(path: &Path, sync_existing_parents: bool) -> anyhow::Result<File> {
    ensure!(path.is_absolute(), "Blob directory must be absolute.");
    let mut dir = File::from(fs::open(
        "/",
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    for p in path.components() {
        match p {
            Component::RootDir => {}
            Component::Normal(name) => {
                dir = match directory(&dir, name, false) {
                    Ok(child) => {
                        // Another opener may have created this entry without syncing it yet.
                        if sync_existing_parents {
                            dir.sync_all()?;
                        }
                        child
                    }
                    Err(error)
                        if error.downcast_ref::<rustix::io::Errno>()
                            == Some(&rustix::io::Errno::NOENT) =>
                    {
                        directory(&dir, name, true)?
                    }
                    Err(error) => return Err(error),
                };
            }
            _ => anyhow::bail!("Invalid blob directory."),
        }
    }
    let metadata = dir.metadata()?;
    ensure!(
        metadata.uid() == rustix::process::geteuid().as_raw()
            && metadata.mode() & 0o777 == 0o700,
        "Blob directory must be owned by this user with permissions 0700. Choose a private directory for Kanto."
    );
    Ok(dir)
}
fn parent(root: &File, key: &str, create: bool) -> anyhow::Result<(File, String)> {
    let mut parts = Path::new(key)
        .components()
        .map(|p| match p {
            Component::Normal(name) => Ok(name),
            _ => anyhow::bail!("Invalid blob key."),
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let name = parts
        .pop()
        .context("Missing blob name.")?
        .to_str()
        .context("Invalid blob name.")?
        .to_owned();
    let mut dir = root.try_clone()?;
    for p in parts {
        dir = directory(&dir, p, create)?;
    }
    Ok((dir, name))
}
fn open_at(dir: &File, name: &str) -> anyhow::Result<File> {
    let f = File::from(fs::openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    let m = f.metadata()?;
    ensure!(
        m.is_file() && m.nlink() == 1 && m.uid() == rustix::process::geteuid().as_raw(),
        "Invalid blob."
    );
    Ok(f)
}
pub(super) fn open(root: &File, key: &str) -> anyhow::Result<File> {
    let (dir, name) = parent(root, key, false)?;
    open_at(&dir, &name)
}
pub(crate) fn temporary(path: &Path) -> anyhow::Result<File> {
    let dir = open_root(path, false)?;
    #[cfg(any(target_os = "linux", target_os = "android"))]
    match fs::openat(
        &dir,
        ".",
        OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    ) {
        Ok(file) => return Ok(File::from(file)),
        Err(rustix::io::Errno::OPNOTSUPP | rustix::io::Errno::INVAL | rustix::io::Errno::NOSYS) => {
        }
        Err(error) => return Err(error.into()),
    }
    let name = format!(".transfer-{:032x}", rand::random::<u128>());
    let file = File::from(fs::openat(
        &dir,
        name.as_str(),
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?);
    fs::unlinkat(&dir, name.as_str(), fs::AtFlags::empty())?;
    Ok(file)
}
fn lock_directory(dir: &File) -> anyhow::Result<File> {
    // Open an independent descriptor: a clone would share the flock.
    let lock = directory(dir, std::ffi::OsStr::new("."), false)?;
    fs::flock(&lock, fs::FlockOperation::LockExclusive)?;
    Ok(lock)
}

fn open_for_reuse(dir: &File, name: &str) -> anyhow::Result<File> {
    let _lock = lock_directory(dir)?;
    let file = open_at(dir, name)?;
    // Only reuse an object whose directory entry is confirmed durable.
    dir.sync_all()?;
    Ok(file)
}

fn identical(mut existing: File, input: &mut (impl Read + Seek)) -> anyhow::Result<bool> {
    let length = input.seek(std::io::SeekFrom::End(0))?;
    input.rewind()?;
    if existing.metadata()?.len() != length {
        return Ok(false);
    }
    let mut expected = [0u8; 64 * 1024];
    let mut actual = [0u8; 64 * 1024];
    loop {
        let n = input.read(&mut expected)?;
        if n == 0 {
            existing.sync_all()?;
            input.rewind()?;
            return Ok(true);
        }
        existing.read_exact(&mut actual[..n])?;
        if expected[..n] != actual[..n] {
            input.rewind()?;
            return Ok(false);
        }
    }
}
pub(in crate::attachments) struct StagedFile {
    dir: File,
    name: String,
    temp: String,
}

impl StagedFile {
    pub(super) fn publish(self) -> anyhow::Result<()> {
        if let Some(staged) = self.try_publish()? {
            staged.verify_existing()?;
        }
        Ok(())
    }

    /// Return the stage on collision, so callers can compare outside the writer.
    pub(in crate::attachments) fn try_publish(self) -> anyhow::Result<Option<Self>> {
        // A failed publisher owns the name until its directory sync or cleanup
        // finishes. A concurrent publisher cannot adopt it in that window.
        let _lock = lock_directory(&self.dir)?;
        // No-replace publication keeps an existing object immutable.
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let published = fs::renameat_with(
            &self.dir,
            self.temp.as_str(),
            &self.dir,
            self.name.as_str(),
            fs::RenameFlags::NOREPLACE,
        );
        #[cfg(not(any(target_os = "linux", target_os = "android")))]
        let published = fs::linkat(
            &self.dir,
            self.temp.as_str(),
            &self.dir,
            self.name.as_str(),
            fs::AtFlags::empty(),
        );
        match published {
            Ok(()) => {}
            Err(rustix::io::Errno::EXIST) => return Ok(Some(self)),
            Err(e) => return Err(e.into()),
        }
        let synced = self
            .unlink(&self.temp)
            .and_then(|()| self.dir.sync_all().map_err(anyhow::Error::from));
        if let Err(error) = synced {
            // Still under the directory lock; no other writer can use this name yet.
            self.unlink(&self.name)
                .context("Couldn't remove an unpublished blob.")?;
            let _ = self.dir.sync_all();
            return Err(error);
        }
        Ok(None)
    }

    pub(in crate::attachments) fn verify_existing(self) -> anyhow::Result<()> {
        let existing = open_for_reuse(&self.dir, &self.name)?;
        let mut input = open_at(&self.dir, &self.temp)?;
        ensure!(identical(existing, &mut input)?, "Immutable blob differs.");
        Ok(())
    }

    fn unlink(&self, name: &str) -> anyhow::Result<()> {
        match fs::unlinkat(&self.dir, name, fs::AtFlags::empty()) {
            Ok(()) | Err(rustix::io::Errno::NOENT) => Ok(()),
            Err(e) => Err(e.into()),
        }
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        let _ = self.unlink(&self.temp);
    }
}

pub(super) fn stage_reader(
    root: &File,
    key: &str,
    input: &mut (impl Read + Seek),
) -> anyhow::Result<Option<StagedFile>> {
    let (dir, name) = parent(root, key, true)?;
    match open_for_reuse(&dir, &name) {
        Ok(existing) => {
            ensure!(identical(existing, input)?, "Immutable blob differs.");
            return Ok(None);
        }
        Err(e) if e.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) => {}
        Err(e) => return Err(e),
    }
    let temp = format!(".write-{:032x}", rand::random::<u128>());
    let file = File::from(fs::openat(
        &dir,
        temp.as_str(),
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::from_raw_mode(0o600),
    )?);
    let staged = StagedFile { dir, name, temp };
    input.rewind()?;
    io::copy(input, &mut ReservedWriter(&file)).map_err(storage_error)?;
    file.sync_all()?;
    Ok(Some(staged))
}
