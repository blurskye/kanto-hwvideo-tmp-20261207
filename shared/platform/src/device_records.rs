//! Bounded device-local OS records, not installation identity or application authority.
//!
//! A Root owns the captured physical directories for its lifetime. After capture,
//! no operation resolves an absolute path again, including cleanup and fsync.
//! Private directories exclude other users; callers retain their existing single
//! application writer. Hostile concurrent mutation by the same Unix uid is not a
//! separate security principal and cannot be made into a POSIX pathname CAS.
mod directory;
mod errors;
#[cfg(all(test, target_os = "linux"))]
mod tests;
mod write;

use directory::{components, Directory, Identity};
pub use errors::{Cleanup, DurableWrite, Publication, RecordError, WriteFailure};
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

/// Upper ceiling for device records, including base64 chat backgrounds. Each caller still
/// supplies its own limit; installation secret bounds are unrelated.
pub const MAX_RECORD_BYTES: usize = 6 * 1024 * 1024;

/// No Debug: paths/record names can identify private principals, not diagnostics.
pub struct Root {
    state: Mutex<State>,
}
struct State {
    root_names: Vec<OsString>,
    // Includes filesystem root, every captured ancestor, and the private root.
    absolute: Vec<Directory>,
    descendants: BTreeMap<PathBuf, Directory>,
    // Parents whose entries this owner created; unchanged shared ancestors need
    // not support writes/fsync merely because they are traversal authorities.
    created_parents: Vec<(usize, Directory)>,
    // OS publication uncertainty, not another application journal. Only the
    // published inode identity is retained; no record contents or credentials.
    uncertain: BTreeMap<PathBuf, Identity>,
}
impl Root {
    /// Capture only: missing roots do not create any directory. The last existing
    /// ancestor remains held, so later writes cannot substitute its rebound path.
    pub fn capture(explicit_root: &Path) -> Result<Self, RecordError> {
        // Validate the configured path before resolving legitimate symlinked
        // ancestors. All subsequent IO still uses captured physical handles.
        components(explicit_root, true)?;
        let mut ancestor = explicit_root;
        let mut missing = Vec::new();
        let physical = loop {
            match std::fs::canonicalize(ancestor) {
                Ok(mut path) => {
                    for name in missing.iter().rev() {
                        path.push(name);
                    }
                    break path;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    missing.push(ancestor.file_name().ok_or(RecordError::Changed)?);
                    ancestor = ancestor.parent().ok_or(RecordError::Changed)?;
                }
                Err(error) => return Err(RecordError::io(error)),
            }
        };
        let root_names = components(&physical, true)?;
        let mut absolute = vec![Directory::filesystem_root()?];
        for (index, name) in root_names.iter().enumerate() {
            let parent = absolute.last().expect("filesystem root");
            let is_root = index + 1 == root_names.len();
            let opened = if is_root {
                parent.open_child(name)?
            } else {
                parent.open_ancestor(name)?
            };
            let Some(next) = opened else {
                break;
            };
            if is_root {
                next.check_private()?;
            } else {
                next.check_ancestor()?;
            }
            absolute.push(next);
        }
        Ok(Self {
            state: Mutex::new(State {
                root_names,
                absolute,
                descendants: BTreeMap::new(),
                created_parents: Vec::new(),
                uncertain: BTreeMap::new(),
            }),
        })
    }

    pub fn read(&self, record: &Path, limit: usize) -> Result<Option<Vec<u8>>, RecordError> {
        self.read_inner(record, limit, Ok)
    }

    pub fn read_text(&self, record: &Path, limit: usize) -> Result<Option<String>, RecordError> {
        self.read_inner(record, limit, |bytes| {
            String::from_utf8(bytes).map_err(|_| RecordError::InvalidText)
        })
    }

    fn read_inner<T>(
        &self,
        record: &Path,
        limit: usize,
        decode: impl FnOnce(Vec<u8>) -> Result<T, RecordError>,
    ) -> Result<Option<T>, RecordError> {
        let names = record_names(record, limit)?;
        let mut state = self.lock()?;
        let Some(chain) = state.walk(&names[..names.len() - 1], false)? else {
            return Ok(None);
        };
        let directory = chain.last().expect("private root");
        let value = directory
            .open_record(names.last().expect("record name"))?
            .map(|file| read_file(file, limit).and_then(decode))
            .transpose()?;
        // Reload accepts the currently saved value after a failed durability sync.
        // A subsequent explicit save may replace it normally.
        state.uncertain.remove(record);
        Ok(value)
    }

    /// Tighten an older owned record before a save; callers hold the record's writer lock.
    pub fn protect_record(&self, record: &Path, limit: usize) -> Result<(), RecordError> {
        let names = record_names(record, limit)?;
        let mut state = self.lock()?;
        if let Some(chain) = state.walk(&names[..names.len() - 1], false)? {
            let directory = chain.last().expect("private root");
            directory.protect_record(names.last().expect("record name"))?;
        }
        Ok(())
    }

    /// Return success only after physical file and original-directory durability.
    /// Reload after a failed publication before explicitly saving again.
    pub fn write(
        &self,
        record: &Path,
        bytes: &[u8],
        limit: usize,
    ) -> Result<DurableWrite, WriteFailure> {
        self.write_inner(record, bytes, limit, Some(limit), &write::System)
    }

    /// Explicitly replace a record without reading its old bytes. The existing
    /// file and its directory still pass the same descriptor and identity checks.
    pub fn reset(
        &self,
        record: &Path,
        bytes: &[u8],
        limit: usize,
    ) -> Result<DurableWrite, WriteFailure> {
        self.write_inner(record, bytes, limit, None, &write::System)
    }

    /// Keep invalid existing text intact rather than replacing it.
    pub fn write_text(
        &self,
        record: &Path,
        value: &str,
        limit: usize,
    ) -> Result<DurableWrite, WriteFailure> {
        self.write_checked(
            record,
            value.as_bytes(),
            limit,
            Some(limit),
            &write::System,
            |bytes| {
                std::str::from_utf8(bytes)
                    .map(|_| ())
                    .map_err(|_| RecordError::InvalidText)
            },
        )
    }

    /// Confirm an uncertain publication without renaming/replaying it. Requires
    /// the same captured inode AND exact bytes. No new record is created.
    pub fn reconcile(
        &self,
        record: &Path,
        expected: &[u8],
        limit: usize,
    ) -> Result<DurableWrite, WriteFailure> {
        let names = record_names(record, limit).map_err(WriteFailure::before)?;
        if expected.len() > limit {
            return Err(WriteFailure::before(RecordError::Oversized));
        }
        let mut state = self.lock().map_err(WriteFailure::before)?;
        let Some(identity) = state.uncertain.get(record).copied() else {
            return Err(WriteFailure::before(RecordError::NoUncertainPublication));
        };
        let operation = (|| {
            let chain = state
                .walk(&names[..names.len() - 1], false)?
                .ok_or(RecordError::Changed)?;
            let directory = chain.last().expect("private root");
            let file = directory
                .open_record(names.last().expect("record name"))?
                .ok_or(RecordError::Changed)?;
            if Identity::of(&file)? != identity {
                return Err(RecordError::Changed);
            }
            let bytes = read_file(file.try_clone().map_err(RecordError::io)?, limit)?;
            if bytes != expected {
                return Err(RecordError::Changed);
            }
            file.sync_all().map_err(RecordError::io)?;
            state.sync_chain(&chain, &write::System)?;
            Ok(())
        })();
        match operation {
            Ok(()) => {
                state.uncertain.remove(record);
                state.created_parents.clear();
                Ok(DurableWrite { _private: () })
            }
            Err(cause) => Err(WriteFailure::after(cause)),
        }
    }

    fn lock(&self) -> Result<MutexGuard<'_, State>, RecordError> {
        self.state
            .lock()
            .map_err(|_| RecordError::CustodyUnavailable)
    }
}
impl State {
    /// Walk descriptor-relative single components; retain every acquired inode.
    fn walk(
        &mut self,
        below_root: &[OsString],
        create: bool,
    ) -> Result<Option<Vec<Directory>>, RecordError> {
        for (index, directory) in self.absolute.iter().enumerate() {
            if index == self.root_names.len() {
                directory.protect_private()?;
            } else {
                directory.check_ancestor()?;
            }
        }
        while self.absolute.len() <= self.root_names.len() {
            let index = self.absolute.len() - 1;
            let name = &self.root_names[index];
            let parent = self.absolute.last().expect("filesystem root");
            let opened = if index + 1 == self.root_names.len() {
                parent.open_child(name)?
            } else {
                parent.open_ancestor(name)?
            };
            let next = match opened {
                Some(next) => next,
                None if !create => return Ok(None),
                None => {
                    let (next, created) = parent.create_child(name)?;
                    if created {
                        self.created_parents.push((index, parent.clone()));
                    }
                    next
                }
            };
            // Retain the acquired inode BEFORE any protection/sync can fail.
            // Only the explicit app root (not shared ancestors) is tightened.
            next.check_ancestor()?;
            self.absolute.push(next);
            if index + 1 == self.root_names.len() {
                self.absolute
                    .last()
                    .expect("captured root")
                    .protect_private()?;
            }
        }
        let mut chain = vec![self.absolute.last().expect("private root").clone()];
        let mut key = PathBuf::new();
        for name in below_root {
            key.push(name);
            let next = if let Some(held) = self.descendants.get(&key) {
                held.clone()
            } else {
                let parent = chain.last().expect("private root");
                let next = match parent.open_child(name)? {
                    Some(next) => next,
                    None if !create => return Ok(None),
                    None => {
                        let (next, created) = parent.create_child(name)?;
                        if created {
                            self.created_parents
                                .push((self.root_names.len() + chain.len() - 1, parent.clone()));
                        }
                        next
                    }
                };
                next.check_private()?;
                self.descendants.insert(key.clone(), next.clone());
                next
            };
            next.protect_private()?;
            chain.push(next);
        }
        Ok(Some(chain))
    }

    fn sync_chain(
        &self,
        chain: &[Directory],
        ops: &impl write::Operations,
    ) -> Result<(), RecordError> {
        // Sync the record's parent and every original directory whose entries
        // we created, including entries from interrupted writes. Children first.
        let leaf = chain.last().expect("private root");
        let mut directories = vec![(self.root_names.len() + chain.len() - 1, leaf)];
        for (depth, directory) in &self.created_parents {
            if !directories
                .iter()
                .any(|(_, queued)| std::sync::Arc::ptr_eq(&queued.file, &directory.file))
            {
                directories.push((*depth, directory));
            }
        }
        directories.sort_unstable_by_key(|(depth, _)| std::cmp::Reverse(*depth));
        for (_, directory) in directories {
            ops.sync_directory(directory)?;
        }
        Ok(())
    }
}

fn record_names(record: &Path, limit: usize) -> Result<Vec<OsString>, RecordError> {
    let ceiling = if record == Path::new("chat-background.json") {
        crate::CHAT_BACKGROUND_RECORD_BYTES
    } else {
        MAX_RECORD_BYTES
    };
    if limit == 0 || limit > ceiling {
        return Err(RecordError::InvalidBound);
    }
    components(record, false)
}
fn read_file(file: File, limit: usize) -> Result<Vec<u8>, RecordError> {
    if file.metadata().map_err(RecordError::io)?.len() > limit as u64 {
        return Err(RecordError::Oversized);
    }
    let mut bytes = Vec::new();
    file.take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(RecordError::io)?;
    if bytes.len() > limit {
        return Err(RecordError::Oversized);
    }
    Ok(bytes)
}
