//! Handle-relative access to the installation's model cache.
use std::{
    fs::File,
    io,
    path::{Component, Path},
};

#[cfg(unix)]
use std::ffi::OsStr;

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(super) use windows::{file_id, open_child, open_root, remove_child};

pub(super) fn open_relative(root: &File, relative: &Path, directory: bool) -> io::Result<File> {
    let mut parent = root.try_clone()?;
    let mut names = relative.components().peekable();
    while let Some(Component::Normal(name)) = names.next() {
        let last = names.peek().is_none();
        let child = open_child(&parent, name, directory || !last)?;
        if last {
            return Ok(child);
        }
        parent = child;
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidInput,
        "Invalid local embedding cache path.",
    ))
}

#[cfg(unix)]
pub(super) fn open_root(path: &Path) -> io::Result<File> {
    use rustix::fs::{open, Mode, OFlags};
    Ok(open(
        path,
        OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::DIRECTORY,
        Mode::empty(),
    )?
    .into())
}

#[cfg(unix)]
pub(super) fn open_child(parent: &File, name: &OsStr, directory: bool) -> io::Result<File> {
    use rustix::fs::{openat, Mode, OFlags};
    let mut flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK | OFlags::NOFOLLOW;
    if directory {
        flags |= OFlags::DIRECTORY;
    }
    Ok(openat(parent, name, flags, Mode::empty())?.into())
}

#[cfg(unix)]
pub(super) fn file_id(_: &File, metadata: &std::fs::Metadata) -> io::Result<(u64, u128)> {
    use std::os::unix::fs::MetadataExt;
    Ok((metadata.dev(), u128::from(metadata.ino())))
}

#[cfg(unix)]
pub(super) fn remove_child(parent: &File, name: &OsStr, directory: bool) -> io::Result<()> {
    use rustix::fs::{unlinkat, AtFlags};
    let flags = if directory {
        AtFlags::REMOVEDIR
    } else {
        AtFlags::empty()
    };
    Ok(unlinkat(parent, name, flags)?)
}
