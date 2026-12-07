//! Download files on Windows. There is no openat here, so each folder is held open
//! while it is used, which stops it being renamed or removed, and is checked to be
//! where it was asked for. Every name below it is opened as itself, never through a
//! junction or a link.
use anyhow::ensure;
use kanto_platform::private_file;
use std::{
    ffi::OsStr,
    fs::{File, OpenOptions},
    io,
    os::windows::fs::{FileTypeExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
};

const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const FILE_SHARE_READ: u32 = 0x1;
const FILE_SHARE_WRITE: u32 = 0x2;

/// A download folder, held open without delete sharing so it can't be renamed or
/// removed while it is used. `path` is where Windows says it is.
pub(super) struct Folder {
    path: PathBuf,
    _held: File,
}

impl Folder {
    fn open(path: &Path) -> io::Result<Self> {
        let held = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        // A junction or a link opens as itself here, so it is not a folder.
        if !held.metadata()?.is_dir() {
            return Err(io::Error::other(
                "The browser download folder is a link or not a folder.",
            ));
        }
        let real = private_file::final_path(&held)?;
        if !same_place(&real, &private_file::plain_path(path)) {
            return Err(io::Error::other(
                "The browser download folder is reached through a link.",
            ));
        }
        Ok(Self {
            path: real,
            _held: held,
        })
    }

    fn child(&self, name: impl AsRef<OsStr>) -> io::Result<PathBuf> {
        child_of(&self.path, name.as_ref())
    }
}

/// The path of one name in `dir`. The name must be one plain part: no separator, no
/// stream (`name:stream`), and no trailing dot or space, which Windows would drop and
/// so reach another file.
fn child_of(dir: &Path, name: &OsStr) -> io::Result<PathBuf> {
    let text = name.to_string_lossy();
    let mut parts = Path::new(name).components();
    let plain = matches!(parts.next(), Some(Component::Normal(part)) if part == name)
        && parts.next().is_none()
        && !text.contains([':', '/', '\\'])
        && !text.ends_with(['.', ' ']);
    if !plain {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Invalid download file name.",
        ));
    }
    Ok(dir.join(name))
}

/// Windows paths differ only in letter case when they name the same place.
fn same_place(real: &Path, asked: &Path) -> bool {
    real.as_os_str().eq_ignore_ascii_case(asked.as_os_str())
}

/// Opens `path` itself: a link or junction there is refused, never followed.
/// Windows flushes a file only through a handle that may write, so `write` asks for
/// that too.
fn open_as_itself(path: &Path, write: bool) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(write)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    if file.metadata()?.file_type().is_symlink() {
        return Err(io::Error::other("A browser file is a link."));
    }
    Ok(file)
}

/// Walks `path` without passing a junction or a link, making missing folders when
/// asked, then holds the folder open.
pub(super) fn download_dir(path: &Path, create: bool) -> anyhow::Result<Folder> {
    let path = std::path::absolute(path)?;
    ensure!(
        path.components().all(|part| matches!(
            part,
            Component::Prefix(_) | Component::RootDir | Component::Normal(_)
        )),
        "Invalid browser download directory."
    );
    if create {
        let mut folder = PathBuf::new();
        for part in path.components() {
            folder.push(part);
            if !matches!(part, Component::Normal(_)) {
                continue;
            }
            match std::fs::symlink_metadata(&folder) {
                Ok(metadata) => {
                    ensure!(
                        !metadata.file_type().is_symlink(),
                        "Invalid browser download directory."
                    );
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    match std::fs::create_dir(&folder) {
                        // Another opener may have just made it.
                        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => {
                            return Err(error.into());
                        }
                        _ => {}
                    }
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
    Ok(Folder::open(&path)?)
}

/// Opens a file under `dir` without following a link in its final component.
pub(in crate::browser) fn open_file_in(dir: &Path, name: &str) -> io::Result<File> {
    open_as_itself(&child_of(dir, OsStr::new(name))?, false)
}

/// Opens a download for reading and flushing. Its real path must be the one asked
/// for, so a short alias (`DL_000~1`) never reaches another file.
pub(super) fn open_file_at(directory: &Folder, name: &str) -> io::Result<File> {
    let path = directory.child(name)?;
    let file = open_as_itself(&path, true)?;
    if !same_place(&private_file::final_path(&file)?, &path) {
        return Err(io::Error::other(
            "A browser file is not where it was asked for.",
        ));
    }
    Ok(file)
}

pub(super) fn remove_file_at(dir: &Folder, name: &str) -> anyhow::Result<()> {
    match std::fs::remove_file(dir.child(name)?) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

/// Creates a new owner-only file under `dir`. An existing name is an error, never reused.
pub(in crate::browser) fn create_file_in(dir: &Path, name: &str) -> io::Result<File> {
    private_file::create_private_new(&child_of(dir, OsStr::new(name))?)
}

/// Removes a child without following a link: a junction or link goes, not what it
/// points to.
pub(super) fn remove_entry(dir: &Folder, name: impl AsRef<OsStr>) -> anyhow::Result<()> {
    let path = dir.child(name)?;
    let kind = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata.file_type(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
    };
    let removed = if kind.is_dir() {
        // Links inside are removed as links, never followed.
        std::fs::remove_dir_all(&path)
    } else if kind.is_symlink_dir() {
        std::fs::remove_dir(&path)
    } else {
        std::fs::remove_file(&path)
    };
    match removed {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.into()),
        _ => Ok(()),
    }
}

pub(super) fn empty_dir(dir: &Folder) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(&dir.path)? {
        remove_entry(dir, entry?.file_name())?;
    }
    Ok(())
}

/// Makes the folder `name` under `directory` if it is missing, and holds it open.
pub(super) fn incoming_in(directory: &Folder, name: &str) -> anyhow::Result<Folder> {
    let path = directory.child(name)?;
    match std::fs::create_dir(&path) {
        Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error.into()),
        _ => {}
    }
    Ok(Folder::open(&path)?)
}

/// Whether `name` in `dir` is a regular file, not a link.
pub(super) fn holds_file(dir: &Folder, name: &str) -> anyhow::Result<bool> {
    match std::fs::symlink_metadata(dir.child(name)?) {
        Ok(metadata) => Ok(metadata.is_file()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}

/// Removes every entry of `dir` whose name `keep` refuses. An entry that can't be
/// removed now is left for the next start.
pub(super) fn remove_others(dir: &Folder, keep: impl Fn(&str) -> bool) -> anyhow::Result<()> {
    for entry in std::fs::read_dir(&dir.path)? {
        let name = entry?.file_name();
        if name.to_str().is_some_and(&keep) {
            continue;
        }
        let _ = remove_entry(dir, &name);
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
    Ok(private_file::rename_new(
        &from_dir.child(from)?,
        &to_dir.child(to)?,
    )?)
}

/// A folder handle can't be flushed on Windows. Renames write through instead, and a
/// removal that is lost is repeated by the next start's recovery.
pub(super) fn sync(_dir: &Folder) -> io::Result<()> {
    Ok(())
}

/// Whether a folder walk failed only because the folder is missing.
pub(super) fn is_missing(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<io::Error>()
        .is_some_and(|error| error.kind() == io::ErrorKind::NotFound)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_one_plain_part() {
        let dir = Path::new(r"C:\Kanto\downloads");
        let ok = |name: &str| child_of(dir, OsStr::new(name)).is_ok();
        assert!(ok("dl_00000000000000000000000000000001"));
        assert!(ok("report.pdf"));
        for name in ["", ".", "..", r"a\b", "a/b", "a:b", "C:", "a.", "a ", r"\a"] {
            assert!(!ok(name), "{name}");
        }
    }

    #[test]
    fn downloads_move_without_replacing_and_links_are_refused() {
        let root =
            std::env::temp_dir().join(format!("kanto-downloads-{:x}", rand::random::<u64>()));
        let downloads = download_dir(&root.join("downloads"), true).unwrap();
        let incoming = incoming_in(&downloads, "incoming").unwrap();
        std::fs::write(root.join(r"downloads\incoming\page"), b"hello").unwrap();
        assert!(holds_file(&incoming, "page").unwrap());
        rename_new(&incoming, "page", &downloads, "dl_1").unwrap();
        std::fs::write(root.join(r"downloads\incoming\page"), b"again").unwrap();
        assert!(rename_new(&incoming, "page", &downloads, "dl_1").is_err());
        assert_eq!(
            std::fs::read(root.join(r"downloads\dl_1")).unwrap(),
            b"hello"
        );
        let mut text = String::new();
        std::io::Read::read_to_string(&mut open_file_at(&downloads, "dl_1").unwrap(), &mut text)
            .unwrap();
        assert_eq!(text, "hello");
        remove_others(&downloads, |name| name == "incoming").unwrap();
        assert!(!holds_file(&downloads, "dl_1").unwrap());
        assert!(holds_file(&incoming, "page").unwrap());
        empty_dir(&incoming).unwrap();
        assert!(!holds_file(&incoming, "page").unwrap());
        assert!(is_missing(
            &download_dir(&root.join("missing"), false).err().unwrap()
        ));
        drop((incoming, downloads));
        std::fs::remove_dir_all(&root).unwrap();
    }
}
