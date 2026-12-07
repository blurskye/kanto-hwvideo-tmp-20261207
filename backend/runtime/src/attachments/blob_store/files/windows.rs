//! Owner-private blob I/O on Windows. Nothing is opened through a junction or a
//! symlink: every object and temporary file must resolve to its own place under
//! the root, belong to this user and be open to no one else.
use crate::attachments::Failure;
use anyhow::{ensure, Context};
use kanto_platform::private_file;
use std::{
    fs::{File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::windows::fs::{FileExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::Mutex,
};

const FREE_SPACE_RESERVE: u64 = 256 * 1024 * 1024;
const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;
// One lock file at the root serializes publishing, as flock on each hash folder
// does on Unix.
const PUBLISH_LOCK: &str = ".publish.lock";
// Keep the free-space check and the write together across staging and blob copies.
static SPACE_CHECK: Mutex<()> = Mutex::new(());

pub(in crate::attachments) fn check_space(file: &File, additional: u64) -> io::Result<()> {
    let available = private_file::available_space(file)?;
    if u128::from(available) < u128::from(FREE_SPACE_RESERVE) + u128::from(additional) {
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
    mut bytes: &[u8],
    mut offset: u64,
) -> io::Result<()> {
    let _guard = SPACE_CHECK
        .lock()
        .map_err(|_| io::Error::other("Attachment storage lock unavailable."))?;
    check_space(file, bytes.len() as u64)?;
    while !bytes.is_empty() {
        match file.seek_write(bytes, offset) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(n) => {
                bytes = &bytes[n..];
                offset += n as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

/// Read at `offset`. Windows also moves the cursor, so every reader of a shared
/// file reads by offset and none relies on the cursor.
pub(in crate::attachments) fn read_at(
    file: &File,
    bytes: &mut [u8],
    offset: u64,
) -> io::Result<usize> {
    file.seek_read(bytes, offset)
}

pub(in crate::attachments) fn read_exact_at(
    file: &File,
    mut bytes: &mut [u8],
    mut offset: u64,
) -> io::Result<()> {
    while !bytes.is_empty() {
        match file.seek_read(bytes, offset) {
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => {
                bytes = &mut bytes[n..];
                offset += n as u64;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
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

/// The blob folder, held open without delete sharing so it can't be renamed
/// or removed while Kanto uses it. `path` is where Windows says it really is.
pub(super) struct Root {
    path: PathBuf,
    folder: File,
}

impl Root {
    /// The folder's volume and index, with its metadata, to notice a moved root.
    pub(super) fn identity(&self) -> io::Result<(u64, u64, std::fs::Metadata)> {
        let identity = private_file::file_identity(&self.folder)?;
        Ok((identity.volume, identity.index, self.folder.metadata()?))
    }
}

pub(super) fn root(path: &Path) -> anyhow::Result<Root> {
    ensure!(path.is_absolute(), "Blob directory must be absolute.");
    create_missing(path)?;
    let folder = OpenOptions::new()
        .read(true)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    private_file::check_private_directory(&folder).context(
        "Blob directory must belong to this user and be open to no one else. Choose a private directory for Kanto.",
    )?;
    Ok(Root {
        path: private_file::final_path(&folder)?,
        folder,
    })
}

/// Create each missing folder of `path`, owner-only. Folders that already
/// exist are left as they are.
fn create_missing(path: &Path) -> anyhow::Result<()> {
    let mut folder = PathBuf::new();
    for part in path.components() {
        folder.push(part);
        match part {
            Component::Prefix(_) | Component::RootDir => continue,
            Component::Normal(_) => {}
            _ => anyhow::bail!("Invalid blob directory."),
        }
        match std::fs::symlink_metadata(&folder) {
            Ok(_) => continue,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        create_folder(&folder)?;
    }
    Ok(())
}

fn create_folder(folder: &Path) -> io::Result<()> {
    match private_file::create_private_directory(folder) {
        // Another writer may have just created it.
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

fn parent(root: &Root, key: &str, create: bool) -> anyhow::Result<(PathBuf, String)> {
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
    let mut dir = root.path.clone();
    for p in parts {
        dir.push(p);
        if create {
            create_folder(&dir)?;
        }
    }
    Ok((dir, name))
}

/// Open a stored object or a staged copy. It must have one name, belong to
/// this user only, and really be at `path`: a junction on the way is refused.
fn open_at(path: &Path) -> anyhow::Result<File> {
    let file = private_file::open_private(path)?;
    ensure!(private_file::final_path(&file)? == path, "Invalid blob.");
    Ok(file)
}

pub(super) fn open(root: &Root, key: &str) -> anyhow::Result<File> {
    let (dir, name) = parent(root, key, false)?;
    open_at(&dir.join(name))
}

pub(crate) fn temporary(path: &Path) -> anyhow::Result<File> {
    let dir = root(path)?;
    let name = format!(".transfer-{:032x}", rand::random::<u128>());
    Ok(private_file::create_private_temporary(
        &dir.path.join(name),
    )?)
}

fn lock(root: &Path) -> anyhow::Result<private_file::PrivateLock> {
    Ok(private_file::lock_private(&root.join(PUBLISH_LOCK))?)
}

fn open_for_reuse(root: &Path, path: &Path) -> anyhow::Result<File> {
    let _lock = lock(root)?;
    // Publishing renames with write-through, so a visible object is already durable.
    open_at(path)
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
    root: PathBuf,
    path: PathBuf,
    temp: PathBuf,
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
        let _lock = lock(&self.root)?;
        // A rename that refuses an existing name keeps that object immutable.
        match private_file::rename_new(&self.temp, &self.path) {
            Ok(()) => Ok(None),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(Some(self)),
            Err(error) => Err(error.into()),
        }
    }

    pub(in crate::attachments) fn verify_existing(self) -> anyhow::Result<()> {
        let existing = open_for_reuse(&self.root, &self.path)?;
        let mut input = open_at(&self.temp)?;
        ensure!(identical(existing, &mut input)?, "Immutable blob differs.");
        Ok(())
    }
}

impl Drop for StagedFile {
    fn drop(&mut self) {
        // Already gone once published.
        let _ = std::fs::remove_file(&self.temp);
    }
}

pub(super) fn stage_reader(
    root: &Root,
    key: &str,
    input: &mut (impl Read + Seek),
) -> anyhow::Result<Option<StagedFile>> {
    let (dir, name) = parent(root, key, true)?;
    let path = dir.join(name);
    match open_for_reuse(&root.path, &path) {
        Ok(existing) => {
            ensure!(identical(existing, input)?, "Immutable blob differs.");
            return Ok(None);
        }
        Err(e)
            if e.downcast_ref::<io::Error>()
                .is_some_and(|e| e.kind() == io::ErrorKind::NotFound) => {}
        Err(e) => return Err(e),
    }
    let temp = dir.join(format!(".write-{:032x}", rand::random::<u128>()));
    let file = private_file::create_private_new(&temp)?;
    let staged = StagedFile {
        root: root.path.clone(),
        path,
        temp,
    };
    // A junction in a hash folder would have put the copy somewhere else.
    ensure!(
        private_file::final_path(&file)? == staged.temp,
        "Invalid blob directory."
    );
    input.rewind()?;
    io::copy(input, &mut ReservedWriter(&file)).map_err(storage_error)?;
    file.sync_all()?;
    Ok(Some(staged))
}
