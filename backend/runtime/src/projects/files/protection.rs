//! Descriptor-based exclusions for sealed whole-directory file grants. This is
//! not cwd sandboxing. The physical Directory owner must install these checks
//! on every opened directory/file, including retained descriptors after rename.
use super::Directory;
use rustix::fs::{self, Mode, OFlags};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::File,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    sync::Arc,
};

type FileId = (u64, u64);
type CopyKey = (PathBuf, FileId);

struct ProtectedRoot {
    path: PathBuf,
    directory: File,
}

struct BotCopy {
    key: CopyKey,
    directory: File,
}

#[derive(Default)]
struct ProtectedInventory {
    outside: BTreeSet<FileId>,
    copies: BTreeMap<CopyKey, BTreeSet<FileId>>,
}

/// No Debug: these descriptors identify private runtime storage, not public paths.
pub struct ProtectedFiles {
    roots: Arc<[ProtectedRoot]>,
    captured: Arc<ProtectedInventory>,
    bot_projects: Option<PathBuf>,
    copy: Option<BotCopy>,
}
impl ProtectedFiles {
    /// Installation composition supplies explicit private roots, not client selections.
    pub fn capture(roots: &[PathBuf]) -> anyhow::Result<Arc<Self>> {
        Self::from_roots(roots).map(Arc::new)
    }

    /// Inventory bot copies separately so the guard can later exempt one
    /// recorded copy without forgetting private inodes captured elsewhere.
    pub fn capture_with_bot_projects(
        roots: &[PathBuf],
        data_dir: &Path,
    ) -> anyhow::Result<Arc<Self>> {
        let bot_projects = data_dir.canonicalize()?.join("bots");
        Self::capture_roots(roots, Some(bot_projects)).map(Arc::new)
    }

    fn from_roots(paths: &[PathBuf]) -> anyhow::Result<Self> {
        Self::capture_roots(paths, None)
    }

    fn capture_roots(paths: &[PathBuf], bot_projects: Option<PathBuf>) -> anyhow::Result<Self> {
        anyhow::ensure!(
            !paths.is_empty(),
            "Protected canonical/custody/blob/history roots are required."
        );
        let mut roots = Vec::new();
        let mut seen = BTreeSet::new();
        for path in paths {
            let directory = Directory::root(path)?;
            let path = path.canonicalize()?;
            if seen.insert((path.clone(), identity(&directory)?)) {
                roots.push(ProtectedRoot { path, directory });
            }
        }
        let mut capture = ProtectionScan::default();
        for root in &roots {
            // Unreadable or large private trees do not prevent runtime startup.
            // Each delegated operation still requires a complete, bounded rescan.
            let mode = match bot_projects.as_deref() {
                Some(base) if base.parent() == Some(root.path.as_path()) => ScanMode::Capture(base),
                _ => ScanMode::Strict,
            };
            let _ = capture.root(root, mode);
        }
        let captured = Arc::new(capture.inventory);
        Ok(Self {
            roots: roots.into(),
            captured,
            bot_projects,
            copy: None,
        })
    }

    pub(crate) fn for_bot_copy(
        &self,
        path: &Path,
        directory: &Directory,
    ) -> anyhow::Result<Arc<Self>> {
        let path = path.canonicalize()?;
        anyhow::ensure!(
            self.copy.is_none() && is_bot_copy(self.bot_projects.as_deref(), &path),
            "Delegated file protection needs one exact recorded bot copy."
        );
        let directory = directory.protection_root()?;
        let id = identity(&directory)?;
        anyhow::ensure!(
            identity(&Directory::root(&path)?)? == id,
            "The bot's project copy changed during protection binding."
        );
        Ok(Arc::new(Self {
            roots: Arc::clone(&self.roots),
            captured: Arc::clone(&self.captured),
            bot_projects: self.bot_projects.clone(),
            copy: Some(BotCopy {
                key: (path, id),
                directory,
            }),
        }))
    }
    /// Whole-directory grants cannot contain a protected runtime root.
    pub fn validate_project(&self, project: &File) -> anyhow::Result<()> {
        let root = project.try_clone()?;
        self.check_directory(&root)?;
        let id = identity(&root)?;
        for protected in self.roots.iter() {
            anyhow::ensure!(
                !has_ancestor(&protected.directory, id)?,
                "Delegated project contains a protected runtime root."
            );
        }
        let protected = self.protected_identities()?;
        let mut count = 0usize;
        self.inspect_tree(&root, 0, &mut count, &protected)
    }
    fn inspect_tree(
        &self,
        directory: &File,
        depth: usize,
        count: &mut usize,
        protected: &BTreeSet<(u64, u64)>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            depth < 64,
            "Delegated project protection inspection exceeds its depth bound."
        );
        self.check_directory_with(directory, protected)?;
        for entry in fs::Dir::read_from(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if name.to_bytes() == b"." || name.to_bytes() == b".." {
                continue;
            }
            *count += 1;
            anyhow::ensure!(
                *count <= 100_000,
                "Delegated project protection inspection exceeds its entry bound."
            );
            let meta = fs::statat(directory, name, fs::AtFlags::SYMLINK_NOFOLLOW)?;
            match fs::FileType::from_raw_mode(meta.st_mode) {
                fs::FileType::Directory => {
                    let next = File::from(fs::openat(
                        directory,
                        name,
                        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                        Mode::empty(),
                    )?);
                    self.inspect_tree(&next, depth + 1, count, protected)?;
                }
                fs::FileType::RegularFile => {
                    // Hardlinks can alias private files outside this project;
                    // without a global inode inventory they are never granted.
                    anyhow::ensure!(
                        meta.st_nlink == 1
                            && !protected.contains(&(meta.st_dev as u64, meta.st_ino as u64)),
                        "Delegated file may alias protected custody through a hardlink or bind alias."
                    );
                }
                fs::FileType::Symlink => {} // Directory owner never follows these.
                _ => anyhow::bail!("Delegated project contains an unsupported physical file type."),
            }
        }
        Ok(())
    }
    /// Called on the actual opened directory immediately before each operation,
    /// including read/list/grep/glob, create, preview and final publication.
    pub fn check_directory(&self, directory: &File) -> anyhow::Result<()> {
        // Bind aliases of a protected descendant need not have the original
        // namespace parent. Compare physical identities as well as ancestry.
        self.check_directory_with(directory, &self.protected_identities()?)
    }
    fn check_directory_with(
        &self,
        directory: &File,
        protected: &BTreeSet<(u64, u64)>,
    ) -> anyhow::Result<()> {
        self.check_directory_identity(directory, identity(directory)?, protected)
    }
    /// Rollback checks the recorded child identity without opening the child.
    pub(super) fn check_unopened_child(
        &self,
        parent: &File,
        child: (u64, u64),
    ) -> anyhow::Result<()> {
        self.check_directory_identity(parent, child, &self.protected_identities()?)
    }
    fn check_directory_identity(
        &self,
        ancestry: &File,
        id: (u64, u64),
        protected: &BTreeSet<(u64, u64)>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            !protected.contains(&id),
            "Delegated directory physically aliases protected runtime custody."
        );
        if let Some(copy) = &self.copy {
            anyhow::ensure!(
                has_ancestor(ancestry, copy.key.1)?,
                "Delegated file operation is outside its bound bot copy."
            );
        }
        for root in self.roots.iter() {
            let root_id = identity(&root.directory)?;
            let contains_copy = match &self.copy {
                Some(copy)
                    if self.bot_projects.as_deref().and_then(Path::parent)
                        == Some(root.path.as_path()) =>
                {
                    has_ancestor(&copy.directory, root_id)?
                }
                _ => false,
            };
            anyhow::ensure!(
                (contains_copy || !has_ancestor(ancestry, root_id)?)
                    && !has_ancestor(&root.directory, id)?,
                "Delegated file operation reaches or contains a protected runtime/custody/blob/history root."
            );
        }
        Ok(())
    }
    /// Physical owner calls after NOFOLLOW open and before reading any bytes.
    pub fn check_regular_file(&self, file: &File) -> anyhow::Result<()> {
        let m = file.metadata()?;
        anyhow::ensure!(
            m.is_file() && m.nlink() == 1,
            "Delegated file is not a unique regular file; protected aliases are denied."
        );
        anyhow::ensure!(
            !self.protected_identities()?.contains(&(m.dev(), m.ino())),
            "Delegated file physically aliases protected runtime custody."
        );
        Ok(())
    }
    /// Entry disclosure is guarded as well as content reads. No private bytes
    /// are opened/read; stat identities detect late hardlinks/bind aliases.
    pub fn check_entry(&self, directory: &File, name: &std::ffi::OsStr) -> anyhow::Result<()> {
        self.check_directory(directory)?;
        let m = fs::statat(directory, name, fs::AtFlags::SYMLINK_NOFOLLOW)?;
        let protected = self.protected_identities()?;
        anyhow::ensure!(
            !protected.contains(&(m.st_dev as u64, m.st_ino as u64)),
            "Delegated entry physically aliases protected custody."
        );
        match fs::FileType::from_raw_mode(m.st_mode) {
            fs::FileType::RegularFile => anyhow::ensure!(
                m.st_nlink == 1,
                "Delegated entry may alias custody through a hardlink."
            ),
            fs::FileType::Directory => {
                let child = File::from(fs::openat(
                    directory,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )?);
                self.check_directory_with(&child, &protected)?;
            }
            fs::FileType::Symlink => {} // Names only; never followed by Directory.
            _ => anyhow::bail!("Delegated entry has an unsupported physical file type."),
        }
        Ok(())
    }
    fn protected_identities(&self) -> anyhow::Result<BTreeSet<(u64, u64)>> {
        let exclude = self.copy.as_ref().map(|copy| &copy.key);
        if let Some((path, id)) = exclude {
            anyhow::ensure!(
                identity(&Directory::root(path)?)? == *id,
                "The bound bot copy no longer has its recorded identity."
            );
        }
        let data_dir = self.bot_projects.as_deref().and_then(Path::parent);
        let mut current = ProtectionScan::default();
        for root in self.roots.iter() {
            let mode = match exclude {
                Some(key) if data_dir == Some(root.path.as_path()) => ScanMode::Exclude(key),
                _ => ScanMode::Strict,
            };
            current.root(root, mode)?;
        }
        let mut ids = current.inventory.outside;
        ids.extend(&self.captured.outside);
        for (key, group) in &self.captured.copies {
            if Some(key) != exclude {
                ids.extend(group);
            }
        }
        Ok(ids)
    }
}
/// Copy grants select individual entries, so ancestors of private storage
/// are allowed. Check ancestry and mounted aliases without walking its files.
pub(crate) struct CopyProtection {
    root: File,
    #[cfg(target_os = "linux")]
    mounts: CopyMounts,
}

impl CopyProtection {
    pub(crate) fn capture(path: &Path) -> anyhow::Result<Self> {
        let root = Directory::root(path)?;
        Ok(Self {
            #[cfg(target_os = "linux")]
            mounts: CopyMounts::read(&root)?,
            root,
        })
    }

    pub(super) fn allows_directory(&self, source: &File, dir: &File) -> anyhow::Result<bool> {
        Ok(!has_ancestor(dir, identity(&self.root)?)?
            && has_ancestor(dir, identity(source)?)?
            && self.allows_file(dir)?)
    }

    pub(super) fn allows_file(&self, file: &File) -> anyhow::Result<bool> {
        #[cfg(target_os = "linux")]
        return Ok(!self.mounts.is_private(file)?);
        #[cfg(not(target_os = "linux"))]
        {
            let _ = file;
            // Linux bind mounts can hide ancestry; elsewhere the descriptor
            // walk and the regular file's link count guard the alias paths.
            Ok(true)
        }
    }
}

#[cfg(target_os = "linux")]
struct CopyMounts {
    mounts: std::collections::HashMap<u64, CopyMount>,
    private: Vec<(String, std::path::PathBuf)>,
}

#[cfg(target_os = "linux")]
struct CopyMount {
    device: String,
    root: std::path::PathBuf,
    target: std::path::PathBuf,
}

#[cfg(target_os = "linux")]
impl CopyMounts {
    fn read(root: &File) -> anyhow::Result<Self> {
        use anyhow::Context as _;
        use std::io::{BufRead, BufReader};

        let mut mounts = std::collections::HashMap::new();
        let table = BufReader::new(File::open("/proc/self/mountinfo")?);
        for line in table.split(b'\n').take(16_385) {
            anyhow::ensure!(
                mounts.len() < 16_384,
                "Too many mounts to check copy protection."
            );
            let line = line?;
            let mut fields = line.split(|byte| *byte == b' ');
            let id = std::str::from_utf8(fields.next().context("Missing mount ID.")?)?.parse()?;
            let device = std::str::from_utf8(fields.nth(1).context("Missing mount device.")?)?;
            let root = mount_path(fields.next().context("Missing mount root.")?)?;
            let target = mount_path(fields.next().context("Missing mount target.")?)?;
            mounts.insert(
                id,
                CopyMount {
                    device: device.into(),
                    root,
                    target,
                },
            );
        }
        let (id, path) = Self::location(root)?;
        let mount = mounts
            .get(&id)
            .context("Missing protected storage mount.")?;
        let mut private = vec![(
            mount.device.clone(),
            mount.root.join(path.strip_prefix(&mount.target)?),
        )];
        // A mount inside the runtime root can itself have aliases elsewhere,
        // including when the runtime root is not on the project's filesystem.
        for mount in mounts
            .values()
            .filter(|mount| mount.target.starts_with(&path))
        {
            private.push((mount.device.clone(), mount.root.clone()));
        }
        Ok(Self { mounts, private })
    }

    fn location(file: &File) -> anyhow::Result<(u64, std::path::PathBuf)> {
        use anyhow::Context as _;
        use std::os::fd::AsRawFd;

        let fd = file.as_raw_fd();
        let info = std::fs::read_to_string(format!("/proc/self/fdinfo/{fd}"))?;
        let id = info
            .lines()
            .find_map(|line| line.strip_prefix("mnt_id:"))
            .context("Missing open file mount.")?
            .trim()
            .parse()?;
        let path = std::fs::read_link(format!("/proc/self/fd/{fd}"))?;
        Ok((id, path))
    }

    fn is_private(&self, file: &File) -> anyhow::Result<bool> {
        use anyhow::Context as _;

        let (id, path) = Self::location(file)?;
        let mount = self
            .mounts
            .get(&id)
            .context("A mount changed during the copy.")?;
        let backing = mount.root.join(path.strip_prefix(&mount.target)?);
        Ok(self
            .private
            .iter()
            .any(|(device, private)| device == &mount.device && backing.starts_with(private)))
    }
}

#[cfg(target_os = "linux")]
fn mount_path(field: &[u8]) -> anyhow::Result<std::path::PathBuf> {
    use anyhow::Context as _;
    use std::os::unix::ffi::OsStringExt as _;

    let mut decoded = Vec::with_capacity(field.len());
    let mut input = field.iter().copied();
    while let Some(byte) = input.next() {
        decoded.push(if byte == b'\\' {
            let mut value = 0u8;
            for _ in 0..3 {
                let digit = input
                    .next()
                    .filter(|digit| matches!(digit, b'0'..=b'7'))
                    .context("Invalid mount path escape.")?;
                value =
                    value.checked_mul(8).context("Invalid mount path escape.")? + (digit - b'0');
            }
            value
        } else {
            byte
        });
    }
    Ok(std::ffi::OsString::from_vec(decoded).into())
}

fn is_bot_copy(base: Option<&Path>, path: &Path) -> bool {
    let Some(relative) = base.and_then(|base| path.strip_prefix(base).ok()) else {
        return false;
    };
    let mut parts = relative.components();
    matches!(
        (parts.next(), parts.next(), parts.next(), parts.next()),
        (Some(_), Some(std::path::Component::Normal(middle)), Some(_), None)
            if middle == "projects"
    )
}

#[derive(Clone, Copy)]
enum ScanMode<'scope> {
    Strict,
    Capture(&'scope Path),
    Exclude(&'scope CopyKey),
}

#[derive(Default)]
struct ProtectionScan {
    inventory: ProtectedInventory,
    scanned: BTreeSet<FileId>,
    count: usize,
}

impl ProtectionScan {
    fn root(&mut self, root: &ProtectedRoot, mode: ScanMode<'_>) -> anyhow::Result<()> {
        let mut path = root.path.clone();
        self.collect(&root.directory, &mut path, 0, mode, None)
    }

    fn ids(&mut self, copy: Option<&CopyKey>) -> &mut BTreeSet<FileId> {
        match copy {
            Some(key) => self.inventory.copies.entry(key.clone()).or_default(),
            None => &mut self.inventory.outside,
        }
    }

    fn collect(
        &mut self,
        directory: &File,
        path: &mut PathBuf,
        depth: usize,
        mode: ScanMode<'_>,
        copy: Option<&CopyKey>,
    ) -> anyhow::Result<()> {
        let id = identity(directory)?;
        if let ScanMode::Exclude((excluded, expected)) = mode {
            if excluded.as_path() == path.as_path() && *expected == id {
                return Ok(());
            }
        }
        anyhow::ensure!(
            depth < 64,
            "Protected custody identity inspection exceeds its depth bound."
        );
        let here = match mode {
            ScanMode::Capture(base) if copy.is_none() && is_bot_copy(Some(base), path) => {
                Some((path.clone(), id))
            }
            _ => None,
        };
        let copy = copy.or(here.as_ref());
        let inserted = self.ids(copy).insert(id);
        if copy.is_some() {
            if !inserted {
                return Ok(());
            }
        } else {
            // An alias outside the copy must be inventoried even if we
            // already walked the same ancestor along the exempt path.
            let path_sensitive = match mode {
                ScanMode::Strict => false,
                ScanMode::Capture(base) => {
                    path.starts_with(base) || base.starts_with(path.as_path())
                }
                ScanMode::Exclude((excluded, _)) => excluded.starts_with(path.as_path()),
            };
            if !path_sensitive && !self.scanned.insert(id) {
                return Ok(());
            }
        }
        for entry in fs::Dir::read_from(directory)? {
            let entry = entry?;
            let name = entry.file_name();
            if name.to_bytes() == b"." || name.to_bytes() == b".." {
                continue;
            }
            self.count += 1;
            anyhow::ensure!(
                self.count <= 100_000,
                "Protected custody identity inspection exceeds its entry bound."
            );
            let m = fs::statat(directory, name, fs::AtFlags::SYMLINK_NOFOLLOW)?;
            if fs::FileType::from_raw_mode(m.st_mode) == fs::FileType::Directory {
                let child = File::from(fs::openat(
                    directory,
                    name,
                    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                    Mode::empty(),
                )?);
                path.push(std::ffi::OsStr::from_bytes(name.to_bytes()));
                self.collect(&child, path, depth + 1, mode, copy)?;
                path.pop();
            } else {
                self.ids(copy).insert((m.st_dev as u64, m.st_ino as u64));
            }
        }
        Ok(())
    }
}

fn identity(file: &File) -> anyhow::Result<FileId> {
    let m = file.metadata()?;
    Ok((m.dev(), m.ino()))
}
fn has_ancestor(file: &File, wanted: (u64, u64)) -> anyhow::Result<bool> {
    let mut current = file.try_clone()?;
    let mut seen = BTreeSet::new();
    for _ in 0..1024 {
        let id = identity(&current)?;
        if id == wanted {
            return Ok(true);
        }
        if !seen.insert(id) {
            return Ok(false);
        }
        current = File::from(fs::openat(
            &current,
            "..",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )?);
    }
    anyhow::bail!("Physical directory ancestry could not be bounded.")
}
#[cfg(test)]
mod tests;
