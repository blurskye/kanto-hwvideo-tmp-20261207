use std::{fmt, io};

/// Safe diagnostic categories only: no OS paths, private bytes, or upstream text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordError {
    InvalidPath,
    InvalidBound,
    Oversized,
    InvalidText,
    Symlink,
    ForeignOwner,
    WritableDirectory,
    DirectoryProtectionRequired,
    FileProtectionRequired,
    MultipleLinks,
    NonRegular,
    Changed,
    CustodyUnavailable,
    UncertainPublication,
    NoUncertainPublication,
    Io(io::ErrorKind),
}
impl RecordError {
    pub(super) fn io(error: io::Error) -> Self {
        Self::Io(error.kind())
    }
    pub(super) fn os(error: rustix::io::Errno) -> Self {
        match error {
            rustix::io::Errno::LOOP => Self::Symlink,
            rustix::io::Errno::NOTDIR => Self::NonRegular,
            _ => Self::io(error.into()),
        }
    }
}
impl fmt::Display for RecordError {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        out.write_str(match self {
            Self::InvalidPath => "Couldn't save on this device: invalid app folder.",
            Self::InvalidBound => "Couldn't save on this device: size limit not supported.",
            Self::Oversized => "Too large to save on this device.",
            Self::InvalidText => "Saved device settings couldn't be read.",
            Self::Symlink => "Couldn't save on this device: the app folder contains a symbolic link.",
            Self::ForeignOwner => "Couldn't save on this device: the app folder belongs to another user.",
            Self::WritableDirectory => "Couldn't save on this device: a parent folder is writable by other users. Fix its permissions.",
            Self::DirectoryProtectionRequired => "Couldn't save on this device: the app folder needs permissions 0700.",
            Self::FileProtectionRequired => "Couldn't save on this device: a settings file needs permissions 0600.",
            Self::MultipleLinks => "Couldn't save on this device: a settings file has multiple hard links.",
            Self::NonRegular => "Couldn't save on this device: the app folder contains something that isn't a regular file.",
            Self::Changed => "The saved settings changed on this device. Reload and try again.",
            Self::CustodyUnavailable => "This device's app folder isn't available.",
            Self::UncertainPublication => "An earlier save on this device wasn't confirmed. Reload before saving again.",
            Self::NoUncertainPublication => "Nothing to check.",
            Self::Io(_) => "Couldn't save on this device. Check the app folder's permissions and free space.",
        })
    }
}
impl std::error::Error for RecordError {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Publication {
    /// This operation did not rename a new record into the destination.
    NotPublished,
    /// Rename happened or may have happened (or prior publication remains
    /// unconfirmed). Original bytes cannot be promised; no dispatch/replay grant.
    PublishedDurabilityUnknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cleanup {
    NotNeeded,
    Removed,
    /// The temp was unlinked but its original directory could not be synced.
    /// It may reappear after power loss; no other name was removed.
    RemovalDurabilityUnknown,
    /// Only the exclusively created temp may remain. Never delete a replacement
    /// or an invalid existing user file in an attempt to hide a cleanup failure.
    TemporaryRetained,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteFailure {
    pub publication: Publication,
    pub cause: RecordError,
    pub cleanup: Cleanup,
}
impl WriteFailure {
    pub(super) fn before(cause: RecordError) -> Self {
        Self {
            publication: Publication::NotPublished,
            cause,
            cleanup: Cleanup::NotNeeded,
        }
    }
    pub(super) fn after(cause: RecordError) -> Self {
        Self {
            publication: Publication::PublishedDurabilityUnknown,
            cause,
            cleanup: Cleanup::NotNeeded,
        }
    }
}
impl fmt::Display for WriteFailure {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.publication {
            Publication::NotPublished => write!(out, "Settings were not saved. {}", self.cause)?,
            Publication::PublishedDurabilityUnknown => out.write_str(
                "Couldn't confirm the save on this device. Reload settings before saving again.",
            )?,
        }
        match self.cleanup {
            Cleanup::TemporaryRetained | Cleanup::RemovalDurabilityUnknown => out.write_str(
                " Temporary settings files may remain. Restart the app and try again.",
            )?,
            Cleanup::NotNeeded | Cleanup::Removed => {}
        }
        Ok(())
    }
}
impl std::error::Error for WriteFailure {}

/// Constructed only after all required file/directory syncs succeed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DurableWrite {
    pub(super) _private: (),
}
