//! Download files on Linux and macOS. Every folder is walked from `/` without
//! following links, and every name is opened relative to its held folder.
use anyhow::anyhow;
use rustix::fs::{openat, statat, AtFlags, FileType, Mode, OFlags};
use rustix::io::Errno;
use std::{fs::File, path::Path};

/// A download folder, held open so every name is opened relative to it.
pub(super) type Folder = File;

/// Walks every component without following links, including before creating a directory.
pub(super) fn download_dir(path: &Path, create: bool) -> anyhow::Result<Folder> {
    use crate::projects::Directory;
    use std::path::Component;

    let path = std::path::absolute(path)?;
    let parts = path
        .components()
        .filter_map(|part| match part {
            Component::RootDir => None,
            Component::Normal(name) => Some(Ok(name)),
            _ => Some(Err(anyhow!("Invalid browser download directory."))),
        })
        .collect::<anyhow::Result<Vec<_>>>()?;
    let root = Directory::at(Path::new("/"))?;
    if create {
        root.directory_synced(&parts)
    } else {
        root.existing_directory(&parts)
    }
}

/// Opens a file under `dir` without following links in its final component.
pub(in crate::browser) fn open_file_in(dir: &Path, name: &str) -> std::io::Result<File> {
    let directory = rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    open_file_at(&File::from(directory), name)
}

pub(super) fn open_file_at(directory: &Folder, name: &str) -> std::io::Result<File> {
    let file = openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    Ok(File::from(file))
}

pub(super) fn remove_file_at(dir: &Folder, name: &str) -> anyhow::Result<()> {
    match rustix::fs::unlinkat(dir, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Creates a new owner-only file under `dir`. An existing name is an error, never reused.
pub(in crate::browser) fn create_file_in(dir: &Path, name: &str) -> std::io::Result<File> {
    let directory = rustix::fs::open(
        dir,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
        Mode::empty(),
    )?;
    let file = openat(
        &directory,
        name,
        OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::RUSR | Mode::WUSR,
    )?;
    Ok(File::from(file))
}

/// Removes a child without following a link, even if an entry is replaced mid-sweep.
pub(super) fn remove_entry(
    dir: &Folder,
    name: impl rustix::path::Arg + Copy,
) -> anyhow::Result<()> {
    use rustix::fs::unlinkat;

    match unlinkat(dir, name, AtFlags::empty()) {
        Ok(()) | Err(Errno::NOENT) => return Ok(()),
        Err(Errno::ISDIR) => {}
        Err(error) => return Err(error.into()),
    }
    let child = File::from(openat(
        dir,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?);
    empty_dir(&child)?;
    unlinkat(dir, name, AtFlags::REMOVEDIR)?;
    Ok(())
}

pub(super) fn empty_dir(dir: &Folder) -> anyhow::Result<()> {
    for entry in rustix::fs::Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if !matches!(name.to_bytes(), b"." | b"..") {
            remove_entry(dir, name)?;
        }
    }
    Ok(())
}

/// Makes the folder `name` under `directory` if it is missing, and opens it without
/// following a link.
pub(super) fn incoming_in(directory: &Folder, name: &str) -> anyhow::Result<Folder> {
    match rustix::fs::mkdirat(directory, name, Mode::from_raw_mode(0o700)) {
        Ok(()) | Err(Errno::EXIST) => {}
        Err(error) => return Err(error.into()),
    }
    Ok(File::from(openat(
        directory,
        name,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )?))
}

/// Whether `name` in `dir` is a regular file, not a link.
pub(super) fn holds_file(dir: &Folder, name: &str) -> anyhow::Result<bool> {
    match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(FileType::from_raw_mode(stat.st_mode) == FileType::RegularFile),
        Err(Errno::NOENT) => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Removes every entry of `dir` whose name `keep` refuses. An entry that can't be
/// removed now is left for the next start.
pub(super) fn remove_others(dir: &Folder, keep: impl Fn(&str) -> bool) -> anyhow::Result<()> {
    for entry in rustix::fs::Dir::read_from(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if matches!(name.to_bytes(), b"." | b"..") || name.to_str().is_ok_and(&keep) {
            continue;
        }
        let _ = remove_entry(dir, name);
    }
    Ok(())
}

/// Moves `from` in `from_dir` to `to` in `to_dir`, never replacing an existing name.
pub(super) fn rename_new(
    from_dir: &Folder,
    from: &str,
    to_dir: &Folder,
    to: &str,
) -> anyhow::Result<()> {
    rustix::fs::renameat_with(
        from_dir,
        from,
        to_dir,
        to,
        rustix::fs::RenameFlags::NOREPLACE,
    )?;
    Ok(())
}

/// Makes the folder's new and removed names durable.
pub(super) fn sync(dir: &Folder) -> std::io::Result<()> {
    dir.sync_all()
}

/// Whether a folder walk failed only because the folder is missing.
pub(super) fn is_missing(error: &anyhow::Error) -> bool {
    error.downcast_ref::<Errno>() == Some(&Errno::NOENT)
}
