//! Shared Unix private installation files, anchored at a verified directory descriptor.
//! Startup arbitration and canonical store ownership remain with the daemon.
#[cfg(test)]
mod tests;

use crate::private_file::{has_single_link, lock_exclusive, rename_new_at, stage};
use anyhow::{ensure, Context, Result};
use rustix::fs::{
    chmodat, flock, fstat, fstatvfs, mkdirat, open, openat, renameat, statat, unlinkat, AtFlags,
    Dir, FileType, FlockOperation, Mode, OFlags, StatVfsMountFlags,
};
use rustix::io::Errno;
use std::{
    fs::File,
    io::{Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

/// Bound for private installation metadata and native session records.
pub const MAX_FILE: usize = 16 * 1024;

/// A private installation file exceeded the bounded read size.
#[derive(Debug)]
pub struct FileTooLarge;

impl std::fmt::Display for FileTooLarge {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Installation file exceeds its bound.")
    }
}

impl std::error::Error for FileTooLarge {}

fn socket_path(path: &Path) -> PathBuf {
    path.join("daemon.sock")
}

/// Check that a private daemon socket fits without creating the data directory.
pub fn check_socket_path(path: &Path) -> Result<()> {
    std::os::unix::net::SocketAddr::from_pathname(socket_path(path))
        .context("Installation path is not usable for its Unix socket.")?;
    Ok(())
}

/// Systems link their own folders: Fedora Atomic links `/home` to `var/home`,
/// macOS links `/var`, `/tmp` and `/etc` into `/private`. The no-follow walk
/// in [`Directory::open`] refuses every link, so first resolve, once, the links
/// on the way that root owns. A link anyone else owns is refused, and the data
/// folder itself is never resolved.
fn resolve_system_links(path: &Path) -> Result<PathBuf> {
    resolve_links_owned_by(path, 0, rustix::process::geteuid().as_raw())
}

/// Resolve the links on the way to `path` that `owner` owns. Every real folder
/// passed must pass [`check_ancestor`] for `user`, so no one but root and the
/// user can have changed where a link points. Folders that don't exist yet are
/// kept as written: the walk creates them, and nothing below them is a link.
fn resolve_links_owned_by(path: &Path, owner: u32, user: u32) -> Result<PathBuf> {
    const MAX_LINKS: usize = 40;
    let name = path
        .file_name()
        .context("The filesystem root is not an installation directory.")?;
    // Parts still to visit, the next one last.
    let mut pending = parts_to_visit(path.parent().unwrap_or(Path::new("/")));
    let mut resolved = PathBuf::from("/");
    let mut links = 0;
    while let Some(part) = pending.pop() {
        if part == ".." {
            resolved.pop();
            continue;
        }
        let next = resolved.join(&part);
        let meta = match std::fs::symlink_metadata(&next) {
            Ok(meta) => meta,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                resolved = next;
                resolved.extend(pending.iter().rev());
                break;
            }
            Err(error) => return Err(error.into()),
        };
        if !meta.file_type().is_symlink() {
            check_ancestor(&next, meta.uid(), meta.mode(), user)?;
            resolved = next;
            continue;
        }
        let display = next.display();
        ensure!(
            meta.uid() == owner,
            "The folder {display} is a link. Set Kanto's data folder to the folder it points to."
        );
        links += 1;
        ensure!(
            links <= MAX_LINKS,
            "The folder {display} goes through too many links."
        );
        let target = std::fs::read_link(&next)?;
        if target.is_absolute() {
            resolved = PathBuf::from("/");
        }
        pending.extend(parts_to_visit(&target));
    }
    resolved.push(name);
    Ok(resolved)
}

/// The named and `..` parts of `path`, last first.
fn parts_to_visit(path: &Path) -> Vec<std::ffi::OsString> {
    path.components()
        .rev()
        .filter_map(|part| match part {
            std::path::Component::Normal(name) => Some(name.to_owned()),
            std::path::Component::ParentDir => Some("..".into()),
            _ => None,
        })
        .collect()
}

/// A folder on the way to the data folder must be this user's or root's, and
/// no one else may change it. Sticky root-owned `/tmp` stops other users
/// replacing our entries; group or world-writable non-sticky folders do not.
fn check_ancestor(folder: &Path, uid: u32, mode: u32, user: u32) -> Result<()> {
    let display = folder.display();
    ensure!(
        uid == user || uid == 0,
        "The folder {display} belongs to another user. Move Kanto's data folder to one you own."
    );
    ensure!(
        mode & 0o022 == 0 || (uid == 0 && mode & 0o1000 != 0),
        "The folder {display} is writable by other users. Run: chmod go-w {display}"
    );
    Ok(())
}

const STAGING_PREFIX: &str = ".write-";

pub struct Directory {
    pub path: PathBuf,
    directory: File,
}
impl Directory {
    pub fn open(path: &Path) -> Result<Self> {
        ensure!(path.is_absolute(), "Installation path must be absolute.");
        let raw = path.as_os_str().as_bytes();
        ensure!(
            !raw.contains(&0),
            "Installation paths must not contain NUL bytes."
        );
        ensure!(
            raw.split(|byte| *byte == b'/')
                .all(|part| part != b"." && part != b".."),
            "Installation paths must not contain dot or parent components."
        );
        let resolved = resolve_system_links(path)?;
        // A resolved folder can be longer (`/private/var/...`); its socket must still fit.
        if resolved != path {
            check_socket_path(&resolved)?;
        }
        let path = resolved.as_path();
        let raw = path.as_os_str().as_bytes();
        let parts = raw
            .split(|byte| *byte == b'/')
            .filter(|part| !part.is_empty())
            .collect::<Vec<_>>();
        ensure!(
            !parts.is_empty(),
            "The filesystem root is not an installation directory."
        );
        ensure!(
            parts.iter().all(|part| *part != b"." && *part != b".."),
            "Installation paths must not contain dot or parent components."
        );
        let uid = rustix::process::geteuid().as_raw();
        let mut dir: File = open(
            "/",
            OFlags::RDONLY | OFlags::DIRECTORY | OFlags::CLOEXEC,
            Mode::empty(),
        )?
        .into();
        let mut parents = Vec::with_capacity(parts.len());
        let mut folder = PathBuf::from("/");
        for (index, part) in parts.iter().enumerate() {
            let name = std::ffi::OsStr::from_bytes(part);
            folder.push(name);
            let flags = OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
            let open_component = || openat(&dir, name, flags, Mode::empty());
            let next = File::from(match open_component() {
                Err(Errno::NOENT) => {
                    match mkdirat(&dir, name, Mode::from_raw_mode(0o700)) {
                        Ok(()) => {
                            // A restrictive umask can prevent opening our new directory.
                            // Only chmod a new owned entry in a verified parent.
                            let meta = statat(&dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
                            ensure!(
                                meta.st_uid == uid
                                    && FileType::from_raw_mode(meta.st_mode) == FileType::Directory,
                                "The newly created installation folder changed."
                            );
                            if meta.st_mode & 0o7777 != 0o700 {
                                chmodat(&dir, name, Mode::from_raw_mode(0o700), AtFlags::empty())?;
                            }
                        }
                        Err(Errno::EXIST) => {}
                        Err(error) => return Err(error.into()),
                    }
                    open_component()?
                }
                result => result?,
            });
            let meta = next.metadata()?;
            check_ancestor(&folder, meta.uid(), meta.mode(), uid)?;
            let display = folder.display();
            if index + 1 == parts.len() {
                ensure!(
                    meta.uid() == uid,
                    "Kanto's data folder {display} belongs to another user. Move it to a folder you own."
                );
                // Older pairing clients created owner-controlled roots with 0755.
                // Tighten the verified descriptor without replacing any records.
                if meta.mode() & 0o077 != 0 {
                    next.set_permissions(std::fs::Permissions::from_mode(0o700))?;
                }
            }
            parents.push(dir);
            dir = next;
        }
        // A previous or concurrent opener may have created a visible entry
        // without syncing its parent, or tightened the leaf's mode. Confirm
        // the writable directories child first; read-only mounts can hold no
        // pending change of ours and may not implement directory sync.
        for directory in std::iter::once(&dir).chain(parents.iter().rev()) {
            if fstatvfs(directory).is_ok_and(|stat| stat.f_flag.contains(StatVfsMountFlags::RDONLY))
            {
                continue;
            }
            directory.sync_all()?;
        }
        Ok(Self {
            path: path.to_owned(),
            directory: dir,
        })
    }
    fn name(name: &str) -> Result<()> {
        ensure!(
            !name.is_empty() && name != "." && name != ".." && !name.contains('/'),
            "Invalid installation filename."
        );
        Ok(())
    }
    pub fn file(&self, name: &str, create: bool) -> Result<File> {
        Self::name(name)?;
        let flags = OFlags::RDWR | OFlags::NOFOLLOW | OFlags::CLOEXEC | OFlags::NONBLOCK;
        let open = || openat(&self.directory, name, flags, Mode::empty());
        let fd = match open() {
            Err(Errno::NOENT) if create => {
                match self.publish(name, b"", false) {
                    Err(error) if error.downcast_ref::<Errno>() == Some(&Errno::EXIST) => {}
                    result => result?,
                }
                open()?
            }
            result => result?,
        };
        let file = File::from(fd);
        let meta = file.metadata()?;
        ensure!(
            meta.is_file()
                && meta.uid() == rustix::process::geteuid().as_raw()
                && meta.mode() & 0o077 == 0
                && (has_single_link(&file, meta.nlink())?
                    || self.recover_staging_link(name, &file)?),
            "Installation file must be a private, singly linked regular file owned by this user."
        );
        Ok(file)
    }

    fn recover_staging_link(&self, name: &str, file: &File) -> Result<bool> {
        // Only empty create-if-absent records can leave a hard-linked staging
        // name. Exclude a live publisher or a second recovery while unlinking.
        match flock(file, FlockOperation::NonBlockingLockExclusive) {
            Ok(()) => {}
            Err(Errno::WOULDBLOCK) => return Ok(has_single_link(file, file.metadata()?.nlink())?),
            Err(error) => return Err(error.into()),
        }
        let removed = (|| -> Result<bool> {
            let record = fstat(file)?;
            if record.st_nlink != 2 || record.st_size != 0 {
                return Ok(false);
            }
            for entry in Dir::read_from(&self.directory)? {
                let entry = entry?;
                let alias = entry.file_name();
                let Some(suffix) = alias.to_bytes().strip_prefix(STAGING_PREFIX.as_bytes()) else {
                    continue;
                };
                if suffix.len() != 32
                    || !suffix
                        .iter()
                        .all(|&byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
                    || alias.to_bytes() == name.as_bytes()
                {
                    continue;
                }
                let candidate = match statat(&self.directory, alias, AtFlags::SYMLINK_NOFOLLOW) {
                    Ok(candidate) => candidate,
                    Err(Errno::NOENT) => continue,
                    Err(error) => return Err(error.into()),
                };
                if candidate.st_dev == record.st_dev
                    && candidate.st_ino == record.st_ino
                    && candidate.st_nlink == 2
                {
                    unlinkat(&self.directory, alias, AtFlags::empty())?;
                    return Ok(true);
                }
            }
            Ok(false)
        })();
        flock(file, FlockOperation::Unlock)?;
        if removed? {
            self.directory.sync_all()?;
        }
        Ok(file.metadata()?.nlink() == 1)
    }

    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match self.file(name, false) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take((MAX_FILE + 1) as u64).read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= MAX_FILE, FileTooLarge);
                Ok(Some(bytes))
            }
            Err(e) if e.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) => {
                Ok(None)
            }
            Err(e) => Err(e),
        }
    }
    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        Self::name(name)?;
        ensure!(
            bytes.len() <= MAX_FILE,
            "Installation file exceeds its bound."
        );
        self.publish(name, bytes, true)
    }

    fn publish(&self, name: &str, bytes: &[u8], replace: bool) -> Result<()> {
        let temporary = format!("{STAGING_PREFIX}{:032x}", rand::random::<u128>());
        let mut file: File = openat(
            &self.directory,
            temporary.as_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        )?
        .into();
        let installed = (|| -> Result<()> {
            if !replace {
                lock_exclusive(&file)?;
            }
            stage(&mut file, |file| file.write_all(bytes))?;
            if replace {
                renameat(&self.directory, temporary.as_str(), &self.directory, name)?;
            } else {
                rename_new_at(&self.directory, temporary.as_str(), name)?;
            }
            Ok(())
        })();
        let removed = match unlinkat(&self.directory, temporary.as_str(), AtFlags::empty()) {
            Ok(()) | Err(Errno::NOENT) => Ok(()),
            Err(error) => Err(error),
        };
        // Release the staging flock explicitly. A concurrently forked child may
        // retain this open description until exec despite CLOEXEC; closing only
        // our copy could leave the newly published daemon.lock looking owned.
        let unlocked = if replace || installed.is_err() {
            // The error path still drops the descriptor; a failed publication
            // did not make this inode the authoritative lock.
            Ok(())
        } else {
            flock(&file, FlockOperation::Unlock)
        };
        if let Err(error) = installed {
            return match removed {
                Ok(()) => Err(error),
                Err(left) => Err(anyhow::anyhow!(
                    "{error}; failed to remove temporary installation file {temporary}: {left}"
                )),
            };
        }
        let synced = self.directory.sync_all();
        removed?;
        synced?;
        unlocked?;
        Ok(())
    }
    pub fn identity(&self) -> Result<String> {
        // Shared by managed and standalone ingress. A separate bounded lock
        // also covers first identity creation before daemon startup arbitration.
        let lock = self.file("identity.lock", true)?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        loop {
            match lock.try_lock() {
                Ok(()) => break,
                Err(std::fs::TryLockError::WouldBlock) if std::time::Instant::now() < deadline => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                Err(error) => {
                    return Err(anyhow::anyhow!(
                        "Installation identity lock unavailable: {error}"
                    ));
                }
            }
        }
        if let Some(bytes) = self.read("installation-id")? {
            let id = String::from_utf8(bytes)?;
            ensure!(
                kanto_contracts::identity::valid_runtime_id(&id),
                "Invalid installation identity; refusing to replace it."
            );
            return Ok(id);
        }
        let id = format!("{:032x}", rand::random::<u128>());
        self.write("installation-id", id.as_bytes())?;
        Ok(id)
    }
    pub fn socket_path(&self) -> PathBuf {
        socket_path(&self.path)
    }
    pub fn check_socket(&self) -> Result<()> {
        use std::os::unix::fs::FileTypeExt;
        let meta =
            std::fs::symlink_metadata(self.socket_path()).context("Daemon socket is not ready.")?;
        ensure!(
            meta.file_type().is_socket()
                && meta.uid() == rustix::process::geteuid().as_raw()
                && meta.permissions().mode() & 0o077 == 0,
            "Daemon socket must be private and owned by this user."
        );
        Ok(())
    }

    /// The caller must hold the daemon lock. The previous process may have
    /// exited before setting the socket mode.
    pub fn remove_stale_socket(&self) -> Result<()> {
        let meta = match statat(&self.directory, "daemon.sock", AtFlags::SYMLINK_NOFOLLOW) {
            Ok(meta) => meta,
            Err(rustix::io::Errno::NOENT) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        ensure!(
            FileType::from_raw_mode(meta.st_mode) == FileType::Socket
                && meta.st_uid == rustix::process::geteuid().as_raw(),
            "Daemon socket must be a socket owned by this user."
        );
        unlinkat(&self.directory, "daemon.sock", AtFlags::empty())?;
        Ok(())
    }
    pub fn log(&self) -> Result<File> {
        let mut log = self.file("daemon.log", true)?;
        if log.metadata()?.len() > 1024 * 1024 {
            renameat(
                &self.directory,
                "daemon.log",
                &self.directory,
                "daemon.previous.log",
            )?;
            log = self.file("daemon.log", true)?;
        }
        use std::io::Seek;
        log.seek(std::io::SeekFrom::End(0))?;
        Ok(log)
    }
}
