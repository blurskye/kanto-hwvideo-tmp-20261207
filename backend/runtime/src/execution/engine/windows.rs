//! Run engines on Windows. Only Host, this computer as the signed-in user, runs
//! here yet: there is no sandbox, container or virtual machine to start.
use anyhow::{bail, Result};
use kanto_contracts::bots::EngineConfig;
use std::path::{Path, PathBuf};

/// Admission refuses a bot whose engine can't start here, before anything starts.
pub(crate) async fn check(
    config: &EngineConfig,
    _bot_id: Option<&str>,
    _data_dir: &Path,
) -> Result<()> {
    match config {
        EngineConfig::Host => Ok(()),
        _ => bail!("This bot's engine is not available on this system yet."),
    }
}

/// A bot-made project is a project folder, and those don't open here yet.
pub(crate) fn bot_project_path(_data_dir: &Path, _bot: &str, _path: &str) -> Result<PathBuf> {
    bail!(crate::projects::FILES_UNAVAILABLE)
}

pub(crate) fn require_bot_project_home(
    _data_dir: &Path,
    _bot: &str,
    _path: &Path,
) -> Result<PathBuf> {
    bail!(crate::projects::FILES_UNAVAILABLE)
}
