use super::RecordError;
use rustix::fs::{fchmod, fcntl_getfl, mkdirat, open, openat, Mode, OFlags};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::Path,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
};

#[derive(Clone)]
pub(super) struct Directory {
    pub(super) file: Arc<File>,
    protection_needs_sync: Arc<AtomicBool>,
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Identity {
    device: u64,
    inode: u64,
}
impl Identity {
    pub(super) fn of(file: &File) -> Result<Self, RecordError> {
        let metadata = file.metadata().map_err(RecordError::io)?;
        Ok(Self {
            device: metadata.dev(),
            inode: metadata.ino(),
        })
    }
}
impl Directory {
    fn new(file: File) -> Self {
        Self {
            file: Arc::new(file),
            protection_needs_sync: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn filesystem_root() -> Result<Self, RecordError> {
        // Android may allow traversal of / while denying directory reads.
        // Like every shared ancestor, it needs a held inode, never listing or sync.
        let file: File = match open("/", directory_flags(), Mode::empty()) {
            Err(rustix::io::Errno::ACCESS) => open("/", path_flags(), Mode::empty()),
            result => result,
        }
        .map_err(RecordError::os)?
        .into();
        let directory = Self::new(file);
        directory.check_ancestor()?;
        Ok(directory)
    }
    pub(super) fn open_child(&self, name: &OsStr) -> Result<Option<Self>, RecordError> {
        match openat(&*self.file, name, directory_flags(), Mode::empty()) {
            Ok(fd) => Ok(Some(Self::new(fd.into()))),
            Err(rustix::io::Errno::NOENT) => Ok(None),
            Err(error) => Err(RecordError::os(error)),
        }
    }
    /// Opens a shared ancestor for traversal. Some ancestors, such as Android's
    /// system folders, allow search but not listing, so they open as path handles.
    /// Only folders that are never synced or written through use that handle.
    pub(super) fn open_ancestor(&self, name: &OsStr) -> Result<Option<Self>, RecordError> {
        match openat(&*self.file, name, directory_flags(), Mode::empty()) {
            Ok(fd) => Ok(Some(Self::new(fd.into()))),
            Err(rustix::io::Errno::ACCESS) => {
                match openat(&*self.file, name, path_flags(), Mode::empty()) {
                    Ok(fd) => Ok(Some(Self::new(fd.into()))),
                    Err(rustix::io::Errno::NOENT) => Ok(None),
                    Err(error) => Err(RecordError::os(error)),
                }
            }
            Err(rustix::io::Errno::NOENT) => Ok(None),
            Err(error) => Err(RecordError::os(error)),
        }
    }
    pub(super) fn create_child(&self, name: &OsStr) -> Result<(Self, bool), RecordError> {
        self.check_ancestor()?;
        // A search-only ancestor is a path handle, and Linux rejects fsync on one.
        // A folder created through it could never be confirmed durable.
        if fcntl_getfl(&*self.file)
            .map_err(RecordError::os)?
            .contains(OFlags::PATH)
        {
            return Err(RecordError::os(rustix::io::Errno::ACCESS));
        }
        let created = match mkdirat(&*self.file, name, Mode::from_raw_mode(0o700)) {
            Ok(()) => true,
            Err(rustix::io::Errno::EXIST) => false,
            Err(error) => return Err(RecordError::os(error)),
        };
        let directory = self.open_child(name)?.ok_or(RecordError::Changed)?;
        directory.check_private()?;
        // The caller retains this inode before protection/sync. A failed sync
        // never removes a directory or causes a replacement path to be adopted.
        Ok((directory, created))
    }
    pub(super) fn check_ancestor(&self) -> Result<(), RecordError> {
        let metadata = self.file.metadata().map_err(RecordError::io)?;
        check_owner(metadata.uid(), true)?;
        if !metadata.is_dir() {
            return Err(RecordError::NonRegular);
        }
        // Deliberately no sticky-/tmp exception: private durable device records
        // require every ancestor to exclude other-user replacement.
        if unsafe_writable(&metadata, true) {
            return Err(RecordError::WritableDirectory);
        }
        Ok(())
    }
    pub(super) fn check_private(&self) -> Result<(), RecordError> {
        let metadata = self.file.metadata().map_err(RecordError::io)?;
        check_owner(metadata.uid(), false)?;
        if !metadata.is_dir() {
            return Err(RecordError::NonRegular);
        }
        if unsafe_writable(&metadata, false) {
            return Err(RecordError::WritableDirectory);
        }
        if metadata.mode() & 0o7000 != 0 || metadata.mode() & 0o700 != 0o700 {
            return Err(RecordError::DirectoryProtectionRequired);
        }
        Ok(())
    }
    pub(super) fn protect_private(&self) -> Result<(), RecordError> {
        self.check_private()?;
        let mode = self.file.metadata().map_err(RecordError::io)?.mode();
        if mode & 0o077 != 0 {
            // Recovery for owned legacy 0755/0750 app dirs, NOT shared/unowned
            // ancestors or writable dirs. This cannot undo historical exposure.
            fchmod(&*self.file, Mode::from_raw_mode(0o700)).map_err(RecordError::os)?;
            self.protection_needs_sync.store(true, Ordering::Relaxed);
        }
        // A prior chmod may have succeeded even if syncing its mode did not.
        if self.protection_needs_sync.load(Ordering::Relaxed) {
            self.sync()?;
            self.protection_needs_sync.store(false, Ordering::Relaxed);
        } else {
            return Ok(());
        }
        let metadata = self.file.metadata().map_err(RecordError::io)?;
        check_owner(metadata.uid(), false)?;
        if metadata.mode() & 0o7777 != 0o700 {
            return Err(RecordError::DirectoryProtectionRequired);
        }
        Ok(())
    }
    pub(super) fn sync(&self) -> Result<(), RecordError> {
        self.file.sync_all().map_err(RecordError::io)
    }
    pub(super) fn open_record(&self, name: &OsStr) -> Result<Option<File>, RecordError> {
        let file = self.open_record_descriptor(name)?;
        if let Some(file) = &file {
            check_file(file)?;
        }
        Ok(file)
    }

    pub(super) fn protect_record(&self, name: &OsStr) -> Result<(), RecordError> {
        if let Some(file) = self.open_record_descriptor(name)? {
            let metadata = file.metadata().map_err(RecordError::io)?;
            check_owned_file(&metadata)?;
            if metadata.mode() & 0o7777 != 0o600 {
                fchmod(&file, Mode::from_raw_mode(0o600)).map_err(RecordError::os)?;
                file.sync_all().map_err(RecordError::io)?;
            }
        }
        Ok(())
    }

    fn open_record_descriptor(&self, name: &OsStr) -> Result<Option<File>, RecordError> {
        // Open before checking metadata: no symlink_metadata -> raw open race.
        // NONBLOCK ensures FIFOs cannot block a read before regular-file refusal.
        let file: File = match openat(
            &*self.file,
            name,
            OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
            Mode::empty(),
        ) {
            Ok(fd) => fd.into(),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(error) => return Err(RecordError::os(error)),
        };
        Ok(Some(file))
    }
}
pub(super) fn check_file(file: &File) -> Result<(), RecordError> {
    let metadata = file.metadata().map_err(RecordError::io)?;
    check_owned_file(&metadata)?;
    if metadata.mode() & 0o7777 != 0o600 {
        return Err(RecordError::FileProtectionRequired);
    }
    Ok(())
}
fn check_owned_file(metadata: &std::fs::Metadata) -> Result<(), RecordError> {
    check_owner(metadata.uid(), false)?;
    if !metadata.is_file() {
        return Err(RecordError::NonRegular);
    }
    if metadata.nlink() != 1 {
        return Err(RecordError::MultipleLinks);
    }
    Ok(())
}
fn check_owner(uid: u32, system_ancestor: bool) -> Result<(), RecordError> {
    let current = rustix::process::geteuid().as_raw();
    if uid == current || (system_ancestor && uid == 0) {
        return Ok(());
    }
    #[cfg(target_os = "android")]
    if system_ancestor && android_app_uid(current) && uid == 1000 {
        return Ok(());
    }
    Err(RecordError::ForeignOwner)
}
fn unsafe_writable(metadata: &std::fs::Metadata, system_ancestor: bool) -> bool {
    if metadata.mode() & 0o002 != 0 {
        return true;
    }
    if metadata.mode() & 0o020 == 0 {
        return false;
    }
    #[cfg(target_os = "android")]
    {
        let current = rustix::process::geteuid().as_raw();
        // Android assigns an app's primary uid/gid to that OS principal, and
        // getFilesDir may be 0771. This EXACT owned root is descriptor-tightened
        // and synced to0700 before IO. Never permit everybody/shared app groups.
        // Only root/system group may write a root/system-owned ancestor. It is
        // OS trust, not an administrator identity or a runtime effect grant.
        if android_app_uid(current)
            && ((metadata.uid() == current && metadata.gid() == current)
                || (system_ancestor
                    && matches!(metadata.uid(), 0 | 1000)
                    && matches!(metadata.gid(), 0 | 1000)))
        {
            return false;
        }
    }
    #[cfg(not(target_os = "android"))]
    let _ = system_ancestor;
    true
}
#[cfg(target_os = "android")]
fn android_app_uid(uid: u32) -> bool {
    // AOSP AID_APP_START/END and AID_USER_OFFSET. Isolated/SDK/system processes
    // cannot borrow an app's private custody from a pathname or saved profile.
    (10_000..=19_999).contains(&(uid % 100_000))
}
fn directory_flags() -> OFlags {
    OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC
}
fn path_flags() -> OFlags {
    OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC
}
pub(super) fn components(path: &Path, absolute: bool) -> Result<Vec<OsString>, RecordError> {
    let bytes = path.as_os_str().as_bytes();
    if path.is_absolute() != absolute
        || bytes.is_empty()
        || bytes.len() > 4096
        || bytes.contains(&0)
    {
        return Err(RecordError::InvalidPath);
    }
    // Path::components normalizes internal '.', so validate original OS bytes.
    let mut names = Vec::new();
    for part in bytes.split(|byte| *byte == b'/') {
        if part.is_empty() {
            continue;
        }
        if part == b"." || part == b".." || part.len() > 255 {
            return Err(RecordError::InvalidPath);
        }
        names.push(OsString::from_vec(part.to_vec()));
    }
    if names.is_empty() || names.len() > 64 {
        return Err(RecordError::InvalidPath);
    }
    Ok(names)
}
