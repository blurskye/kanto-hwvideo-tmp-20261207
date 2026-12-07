//! Windows private installation files: the same records as the Unix
//! directory, kept in a folder only this user can open. Windows has no
//! descriptor-relative opens, so each record is opened by path without
//! following reparse points and checked owner-only and singly linked.
//! Startup arbitration and canonical store ownership remain with the daemon.
use crate::{local_pipe, private_file};
use anyhow::{ensure, Context, Result};
use std::{
    fs::File,
    io::{Read, Seek},
    path::{Component, Path, PathBuf},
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

/// Named pipes have no path length limit, so every installation path fits.
pub fn check_socket_path(_path: &Path) -> Result<()> {
    Ok(())
}

fn not_found(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<std::io::Error>()
        .is_some_and(|error| error.kind() == std::io::ErrorKind::NotFound)
}

pub struct Directory {
    pub path: PathBuf,
}

impl Directory {
    pub fn open(path: &Path) -> Result<Self> {
        ensure!(path.is_absolute(), "Installation path must be absolute.");
        ensure!(
            path.components().all(|part| matches!(
                part,
                Component::Prefix(_) | Component::RootDir | Component::Normal(_)
            )),
            "Installation paths must not contain dot or parent components."
        );
        ensure!(
            path.components()
                .any(|part| matches!(part, Component::Normal(_))),
            "The filesystem root is not an installation directory."
        );
        match std::fs::symlink_metadata(path) {
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                match private_file::create_private_directory(path) {
                    Ok(()) => {}
                    Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
                    Err(error) => {
                        return Err(error).with_context(|| {
                            format!("Could not create Kanto's data folder {}.", path.display())
                        })
                    }
                }
            }
            Err(error) => return Err(error.into()),
        }
        private_file::check_directory(path).with_context(|| {
            format!(
                "Kanto's data folder {} must be a plain folder, not a link.",
                path.display()
            )
        })?;
        Ok(Self {
            path: path.to_owned(),
        })
    }

    fn name(name: &str) -> Result<()> {
        ensure!(
            !name.is_empty()
                && name != "."
                && name != ".."
                && !name.contains(['/', '\\', ':']),
            "Invalid installation filename."
        );
        Ok(())
    }

    pub fn file(&self, name: &str, create: bool) -> Result<File> {
        Self::name(name)?;
        Ok(private_file::open_private_rw(&self.path.join(name), create)?)
    }

    pub fn read(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match self.file(name, false) {
            Ok(file) => {
                let mut bytes = Vec::new();
                file.take((MAX_FILE + 1) as u64).read_to_end(&mut bytes)?;
                ensure!(bytes.len() <= MAX_FILE, FileTooLarge);
                Ok(Some(bytes))
            }
            Err(error) if not_found(&error) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub fn write(&self, name: &str, bytes: &[u8]) -> Result<()> {
        Self::name(name)?;
        ensure!(
            bytes.len() <= MAX_FILE,
            "Installation file exceeds its bound."
        );
        private_file::write_private(&self.path.join(name), bytes)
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

    /// The running daemon's private control pipe, as it recorded it.
    pub fn pipe_name(&self) -> Result<String> {
        let bytes = self
            .read(local_pipe::RECORD)?
            .context("Daemon pipe is not ready.")?;
        let name = String::from_utf8(bytes).context("Daemon pipe record is invalid.")?;
        ensure!(
            local_pipe::valid_name(&name),
            "Daemon pipe record is invalid."
        );
        Ok(name)
    }

    /// Record the pipe this daemon serves. Only this user can read the record,
    /// so no other account learns the name to open or squat it.
    pub fn publish_pipe_name(&self, name: &str) -> Result<()> {
        ensure!(local_pipe::valid_name(name), "Invalid daemon pipe name.");
        self.write(local_pipe::RECORD, name.as_bytes())
    }

    /// The caller must hold the daemon lock.
    pub fn remove_pipe_name(&self) -> Result<()> {
        match std::fs::remove_file(self.path.join(local_pipe::RECORD)) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error).context("Could not remove the daemon pipe record."),
        }
    }

    pub fn log(&self) -> Result<File> {
        let mut log = self.file("daemon.log", true)?;
        if log.metadata()?.len() > 1024 * 1024 {
            drop(log);
            std::fs::rename(
                self.path.join("daemon.log"),
                self.path.join("daemon.previous.log"),
            )?;
            log = self.file("daemon.log", true)?;
        }
        log.seek(std::io::SeekFrom::End(0))?;
        Ok(log)
    }
}
