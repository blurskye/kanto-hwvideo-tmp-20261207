//! Skill, agent and instruction folders on Windows. A `Root` is a folder
//! resolved once, as the person configured it. A name below it opens as
//! itself, never through a link: a symlink or junction there is skipped, and a
//! name reached through one is missing.
use super::{read_start, Entry, Listing};
use kanto_platform::private_file::{file_identity, final_path, plain_path};
use std::{
    fs::{File, OpenOptions},
    os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf},
    sync::Arc,
};

const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;

/// A folder held open while it is read. Everything opened below it must still
/// really be at its path joined with the name.
#[derive(Clone)]
pub struct Root {
    path: PathBuf,
    dir: Arc<File>,
}

impl std::fmt::Debug for Root {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Root").field(&self.path).finish()
    }
}

impl PartialEq for Root {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
    }
}

/// The name at `path` itself, a link included. Without `read` it can only
/// be asked what it is.
fn open_as_itself(path: &Path, read: bool) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    if read {
        options.read(true);
    } else {
        options.access_mode(0);
    }
    options
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)
}

/// Whether `opened` is really at `path`: a link on the way would have
/// opened somewhere else. Windows names ignore case.
fn is_at(opened: &File, path: &Path) -> bool {
    final_path(opened).is_ok_and(|real| real.as_os_str().eq_ignore_ascii_case(path.as_os_str()))
}

/// A real folder or file at exactly `path`, open for reading.
fn open_exact(path: &Path, folder: bool) -> anyhow::Result<File> {
    let file = open_as_itself(path, true)?;
    let kind = file.metadata()?.file_type();
    let right_kind = if folder {
        kind.is_dir()
    } else {
        kind.is_file()
    };
    anyhow::ensure!(
        right_kind && is_at(&file, path),
        "{} is a link or not a {}.",
        path.display(),
        if folder { "folder" } else { "file" }
    );
    Ok(file)
}

impl Root {
    /// The folder as configured; a link at this level is the person's choice.
    pub fn new(path: &Path) -> Option<Self> {
        Self::exact(&plain_path(&path.canonicalize().ok()?))
    }

    /// A folder that must still be exactly this path, with no link anywhere in
    /// it. Used to read folders that were frozen when a run started.
    pub fn exact(path: &Path) -> Option<Self> {
        let dir = open_exact(path, true).ok()?;
        Some(Self {
            path: path.to_owned(),
            dir: Arc::new(dir),
        })
    }

    pub(in crate::skills) fn same_directory(&self, other: &Self) -> anyhow::Result<bool> {
        let (mine, theirs) = (file_identity(&self.dir)?, file_identity(&other.dir)?);
        Ok(mine.volume == theirs.volume && mine.index == theirs.index)
    }

    pub(in crate::skills) fn directory(&self) -> anyhow::Result<File> {
        Ok(self.dir.try_clone()?)
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Where a relative name below this folder is. Only plain names count.
    fn below(&self, rel: &Path) -> Option<PathBuf> {
        let mut path = self.path.clone();
        for part in rel.components() {
            match part {
                Component::Normal(name) => path.push(name),
                _ => return None,
            }
        }
        Some(path)
    }

    pub fn state(&self, rel: impl AsRef<Path>) -> Entry {
        let Some(path) = self.below(rel.as_ref()) else {
            return Entry::Missing;
        };
        let Ok(file) = open_as_itself(&path, false) else {
            return Entry::Missing;
        };
        let Ok(kind) = file.metadata().map(|metadata| metadata.file_type()) else {
            return Entry::Missing;
        };
        if !is_at(&file, &path) {
            // Reached through a link higher up, so not inside this folder.
            return Entry::Missing;
        }
        if kind.is_symlink() {
            Entry::Link
        } else if kind.is_dir() {
            Entry::Dir
        } else if kind.is_file() {
            Entry::File
        } else {
            Entry::Other
        }
    }

    pub fn is_file(&self, rel: impl AsRef<Path>) -> bool {
        self.state(rel) == Entry::File
    }

    /// A real folder below this one.
    pub fn child(&self, rel: impl AsRef<Path>) -> Option<Root> {
        Self::exact(&self.below(rel.as_ref())?)
    }

    pub fn list(&self) -> Listing {
        self.list_limited(usize::MAX).unwrap_or_default()
    }

    pub(in crate::skills) fn list_limited(&self, limit: usize) -> anyhow::Result<Listing> {
        let mut listing = Listing::default();
        let mut scanned = 0;
        for entry in std::fs::read_dir(&self.path)? {
            let entry = entry?;
            // One lookahead detects overflow even when entries can't be decoded.
            if scanned == limit {
                listing.truncated = true;
                tracing::warn!(limit, path = %self.path.display(), "Skill discovery limited; additional entries were not inspected");
                break;
            }
            scanned += 1;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_symlink() {
                listing.skipped_links += 1;
            } else if kind.is_dir() {
                listing.dirs.push(name);
            } else if kind.is_file() {
                listing.files.push(name);
            }
        }
        listing.dirs.sort();
        listing.files.sort();
        Ok(listing)
    }

    /// Opens a regular file below this folder. `authorize` runs immediately
    /// before the open, so a read an agent asks for is checked at the effect.
    pub fn open_after(
        &self,
        rel: impl AsRef<Path>,
        authorize: impl FnOnce() -> anyhow::Result<()>,
    ) -> anyhow::Result<File> {
        authorize()?;
        let path = self
            .below(rel.as_ref())
            .ok_or_else(|| anyhow::anyhow!("That is not a file inside the folder."))?;
        open_exact(&path, false)
    }

    pub fn open(&self, rel: impl AsRef<Path>) -> anyhow::Result<File> {
        self.open_after(rel, || Ok(()))
    }

    /// The start of a file, at most `limit` bytes, and its full size.
    pub fn read_limited(&self, rel: impl AsRef<Path>, limit: usize) -> Option<(Vec<u8>, u64)> {
        read_start(self.open(rel).ok()?, limit)
    }
}

/// A personal file the person configured (it may be a link to their own
/// dotfiles): resolved once, then read if it is a regular file.
pub fn read_configured(path: &Path, limit: usize) -> Option<(Vec<u8>, u64)> {
    let file = File::open(path.canonicalize().ok()?).ok()?;
    file.metadata().ok()?.is_file().then_some(())?;
    read_start(file, limit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_below_the_root_open_as_themselves() {
        let path = std::env::temp_dir().join(format!("kanto-skills-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(path.join("alpha")).unwrap();
        std::fs::write(path.join("alpha").join("SKILL.md"), "x").unwrap();
        let root = Root::new(&path).unwrap();
        assert!(!root.path().to_string_lossy().starts_with(r"\\?\"));
        assert_eq!(root.list().dirs, ["alpha"]);
        assert_eq!(root.state("alpha"), Entry::Dir);
        assert_eq!(root.state("alpha/SKILL.md"), Entry::File);
        assert_eq!(root.state("missing"), Entry::Missing);
        assert_eq!(root.state("../alpha"), Entry::Missing);
        let skill = root.child("alpha").unwrap();
        assert!(skill.is_file("SKILL.md"));
        assert!(root.child("alpha/SKILL.md").is_none());
        assert_eq!(
            skill.read_limited("SKILL.md", 8).unwrap(),
            (b"x".to_vec(), 1)
        );
        assert!(root
            .same_directory(&Root::exact(root.path()).unwrap())
            .unwrap());
        std::fs::remove_dir_all(path).unwrap();
    }
}
