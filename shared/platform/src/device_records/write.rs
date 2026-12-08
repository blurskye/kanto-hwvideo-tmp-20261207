use super::{
    directory::{check_file, Directory, Identity},
    read_file, record_names, Cleanup, DurableWrite, RecordError, Root, WriteFailure,
};
use rustix::fs::{openat, renameat, statat, unlinkat, AtFlags, Mode, OFlags};
use std::{
    ffi::OsStr,
    fs::File,
    io::Write,
    os::unix::fs::MetadataExt,
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

// Private fault seam invokes the same actual OS operations. It is neither an
// authorization callback nor another executor; production never has a fake guard.
pub(super) trait Operations {
    fn sync_file(&self, file: &File) -> Result<(), RecordError>;
    fn rename(
        &self,
        directory: &Directory,
        temporary: &OsStr,
        destination: &OsStr,
    ) -> Result<(), RecordError>;
    fn sync_directory(&self, directory: &Directory) -> Result<(), RecordError>;
    fn unlink(&self, directory: &Directory, temporary: &OsStr) -> Result<(), RecordError>;
}
pub(super) struct System;
impl Operations for System {
    fn sync_file(&self, file: &File) -> Result<(), RecordError> {
        file.sync_all().map_err(RecordError::io)
    }
    fn rename(
        &self,
        directory: &Directory,
        temporary: &OsStr,
        destination: &OsStr,
    ) -> Result<(), RecordError> {
        renameat(&*directory.file, temporary, &*directory.file, destination)
            .map_err(RecordError::os)
    }
    fn sync_directory(&self, directory: &Directory) -> Result<(), RecordError> {
        directory.sync()
    }
    fn unlink(&self, directory: &Directory, temporary: &OsStr) -> Result<(), RecordError> {
        unlinkat(&*directory.file, temporary, AtFlags::empty()).map_err(RecordError::os)
    }
}
impl Root {
    pub(super) fn write_inner(
        &self,
        record: &Path,
        bytes: &[u8],
        limit: usize,
        previous_limit: Option<usize>,
        ops: &impl Operations,
    ) -> Result<DurableWrite, WriteFailure> {
        self.write_checked(record, bytes, limit, previous_limit, ops, |_| Ok(()))
    }

    pub(super) fn write_checked(
        &self,
        record: &Path,
        bytes: &[u8],
        limit: usize,
        previous_limit: Option<usize>,
        ops: &impl Operations,
        check_bytes: impl Fn(&[u8]) -> Result<(), RecordError>,
    ) -> Result<DurableWrite, WriteFailure> {
        let names = record_names(record, limit).map_err(WriteFailure::before)?;
        if bytes.len() > limit {
            return Err(WriteFailure::before(RecordError::Oversized));
        }
        let mut state = self.lock().map_err(WriteFailure::before)?;
        if state.uncertain.contains_key(record) {
            return Err(WriteFailure::after(RecordError::UncertainPublication));
        }
        let chain = state
            .walk(&names[..names.len() - 1], true)
            .map_err(WriteFailure::before)?
            .ok_or_else(|| WriteFailure::before(RecordError::Changed))?;
        let directory = chain.last().expect("private root");
        let name = names.last().expect("record name");
        // Even an explicit reset must first open the destination NOFOLLOW
        // and validate its descriptor. Ordinary saves also bound the old bytes.
        let previous = destination(directory, name, previous_limit, &check_bytes)
            .map_err(WriteFailure::before)?;
        let (temporary, mut file) = temporary(directory).map_err(WriteFailure::before)?;
        let identity = match Identity::of(&file) {
            Ok(identity) => identity,
            Err(cause) => {
                // Can't prove temp-name ownership: preserve rather than deleting.
                return Err(WriteFailure {
                    cleanup: Cleanup::TemporaryRetained,
                    ..WriteFailure::before(cause)
                });
            }
        };
        let preparation = (|| {
            check_file(&file)?;
            file.write_all(bytes).map_err(RecordError::io)?;
            ops.sync_file(&file)?;
            // Validate the same held-name identity again before publication. This
            // is not metadata-then-open: both captures start with NOFOLLOW opens.
            if destination(directory, name, previous_limit, &check_bytes)? != previous {
                return Err(RecordError::Changed);
            }
            if !owns_temporary(directory, &temporary, &file)? {
                return Err(RecordError::Changed);
            }
            Ok(())
        })();
        if let Err(cause) = preparation {
            return Err(WriteFailure {
                cleanup: cleanup_temporary(directory, &temporary, &file, ops)
                    .unwrap_or(Cleanup::TemporaryRetained),
                ..WriteFailure::before(cause)
            });
        }
        if let Err(cause) = ops.rename(directory, &temporary, name) {
            // A local rename that left both names unchanged did not publish.
            if destination(directory, name, previous_limit, &check_bytes).ok() == Some(previous) {
                if let Some(cleanup) = cleanup_temporary(directory, &temporary, &file, ops) {
                    return Err(WriteFailure {
                        cleanup,
                        ..WriteFailure::before(cause)
                    });
                }
            }
            state.uncertain.insert(record.to_owned(), identity);
            return Err(WriteFailure::after(cause));
        }
        state.uncertain.insert(record.to_owned(), identity);
        // Keep the latch even if an ancestor (not the immediate dir) is the sync
        // that fails. Reconcile never performs another rename.
        state.sync_chain(&chain, ops).map_err(WriteFailure::after)?;
        state.uncertain.remove(record);
        state.created_parents.clear();
        Ok(DurableWrite { _private: () })
    }
}
fn destination(
    directory: &Directory,
    name: &OsStr,
    limit: Option<usize>,
    check_bytes: &impl Fn(&[u8]) -> Result<(), RecordError>,
) -> Result<Option<Identity>, RecordError> {
    match directory.open_record(name)? {
        None => Ok(None),
        Some(file) => {
            let identity = Identity::of(&file)?;
            if let Some(limit) = limit {
                // Bounded read also rejects growth beyond the bound.
                check_bytes(&read_file(file, limit)?)?;
            }
            Ok(Some(identity))
        }
    }
}
fn temporary(directory: &Directory) -> Result<(std::ffi::OsString, File), RecordError> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    // Exclusive creation is the authority, not the counter/name. Existing temp
    // entries are never adopted, removed, overwritten, or treated as our identity.
    for _ in 0..64 {
        let name = std::ffi::OsString::from(format!(
            ".device-record-{}-{}.tmp",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        match openat(
            &*directory.file,
            name.as_os_str(),
            OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::from_raw_mode(0o600),
        ) {
            Ok(fd) => return Ok((name, fd.into())),
            Err(rustix::io::Errno::EXIST) => continue,
            Err(error) => return Err(RecordError::os(error)),
        }
    }
    Err(RecordError::CustodyUnavailable)
}
// None means the name no longer proves that a failed rename left the temp in place.
fn cleanup_temporary(
    directory: &Directory,
    name: &OsStr,
    file: &File,
    ops: &impl Operations,
) -> Option<Cleanup> {
    if !owns_temporary(directory, name, file).unwrap_or(false) {
        return None;
    }
    Some(if ops.unlink(directory, name).is_err() {
        Cleanup::TemporaryRetained
    } else if ops.sync_directory(directory).is_err() {
        Cleanup::RemovalDurabilityUnknown
    } else {
        Cleanup::Removed
    })
}

fn owns_temporary(directory: &Directory, name: &OsStr, file: &File) -> Result<bool, RecordError> {
    let held = file.metadata().map_err(RecordError::io)?;
    let named =
        statat(&*directory.file, name, AtFlags::SYMLINK_NOFOLLOW).map_err(RecordError::os)?;
    Ok(held.dev() == named.st_dev as u64
        && held.ino() == named.st_ino as u64
        && held.uid() == named.st_uid
        && held.nlink() == 1
        && named.st_nlink == 1)
}
