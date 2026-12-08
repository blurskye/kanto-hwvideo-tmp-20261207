//! Pin the registered root across spawn: cwd must not follow a swapped path.
use anyhow::Result;
use std::{fs::File, path::PathBuf};
pub(crate) struct ProjectRoot {
    pub path: PathBuf,
    pub directory: File,
}
impl ProjectRoot {
    pub fn new(path: PathBuf, directory: &crate::projects::Directory) -> Result<Self> {
        Ok(Self {
            path,
            directory: directory.protection_root()?,
        })
    }
    #[cfg(target_os = "linux")]
    pub fn cwd(&self) -> PathBuf {
        use std::os::fd::AsRawFd;
        PathBuf::from(format!(
            "/proc/{}/fd/{}",
            std::process::id(),
            self.directory.as_raw_fd()
        ))
    }
    #[cfg(not(target_os = "linux"))]
    pub fn cwd(&self) -> PathBuf {
        self.path.clone()
    }
}
