//! Acquire regular files without blocking on a pipe, then bound reads on that descriptor.
use std::{
    fs::{File, OpenOptions},
    io::{self, Read},
    path::Path,
};

pub(crate) fn open_regular(path: &Path) -> io::Result<(File, u64)> {
    #[cfg(not(unix))]
    if !path.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Choose a regular file.",
        ));
    }
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    open(path, options)
}

#[cfg(unix)]
pub(crate) fn open_regular_no_follow(path: &Path) -> io::Result<(File, u64)> {
    use std::os::unix::fs::OpenOptionsExt;

    let mut options = OpenOptions::new();
    options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    open(path, options)
}

fn open(path: &Path, mut options: OpenOptions) -> io::Result<(File, u64)> {
    let file = options.read(true).open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Choose a regular file.",
        ));
    }
    Ok((file, metadata.len()))
}

pub(crate) fn read_bounded(file: File, size: u64, limit: usize) -> io::Result<Vec<u8>> {
    if size > limit as u64 {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > limit {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(bytes)
}
