//! Manual native editor handoff; the existing TUI terminal owner suspends/restores.
use kanto_contracts::configuration::{effective_editor, EditorPreferences};
use kanto_frontend_shared::editor::Buffer;
use std::{
    path::Path,
    process::{Command, Stdio},
};

#[derive(Debug)]
pub(in super::super) enum HandoffError {
    Remote,
    Dirty,
    NotLocal,
    NotRegular,
    Changed,
    InvalidCommand,
    BuiltIn,
    NeedsWait,
    LaunchFailed,
    Unknown { stopped: bool },
}
impl HandoffError {
    pub fn notice(&self) -> &'static str {
        match self {
            Self::Remote => "This file is on another machine. Open it there.",
            Self::Dirty => "Save or discard your changes first.",
            Self::NotLocal => "The external editor needs a local file path.",
            Self::NotRegular => "Only regular local files can be opened.",
            Self::Changed => "The file changed on disk. Reload it first.",
            Self::InvalidCommand => "Check your external editor settings.",
            Self::BuiltIn => "Choose an external editor in Settings.",
            Self::NeedsWait => "Add --wait to this editor's arguments.",
            Self::LaunchFailed => "Couldn't open the external editor.",
            Self::Unknown { .. } => "Couldn't tell what the external editor did. Check the file.",
        }
    }
}
impl std::fmt::Display for HandoffError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.notice())
    }
}
impl std::error::Error for HandoffError {}

pub(in super::super) struct HandoffExit {
    pub exit_code: Option<i32>,
    pub disk_changed: bool,
}
/// Parent resolves the absolute path only from a verified LOCAL runtime/project
/// mapping; never from a remote FileTarget's relative path or a display label.
/// After return, use the existing authorized backend read/revision comparison.
pub(in super::super) fn handoff(
    preferences: &EditorPreferences,
    path: &Path,
    selected_runtime: &str,
    installed_local_runtime: &str,
    buffer: &Buffer,
) -> Result<HandoffExit, HandoffError> {
    if selected_runtime.is_empty() || selected_runtime != installed_local_runtime {
        return Err(HandoffError::Remote);
    }
    if buffer.dirty() || buffer.composing() {
        return Err(HandoffError::Dirty);
    }
    if !path.is_absolute() {
        return Err(HandoffError::NotLocal);
    }
    let metadata = std::fs::symlink_metadata(path).map_err(|_| HandoffError::Changed)?;
    if !metadata.is_file() || metadata.file_type().is_symlink() || metadata.len() > 16 * 1024 * 1024
    {
        return Err(HandoffError::NotRegular);
    }
    let before = read_disk(path).map_err(|_| HandoffError::Changed)?;
    if before != buffer.source().as_bytes() {
        return Err(HandoffError::Changed);
    }
    let environment = std::env::var("KANTO_EDITOR").ok();
    let command = effective_editor(preferences, environment.as_deref())
        .map_err(|_| HandoffError::InvalidCommand)?
        .ok_or(HandoffError::BuiltIn)?;
    let executable = Path::new(&command.executable)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if matches!(executable, "code" | "code-insiders" | "codium" | "gedit")
        && !command.arguments.iter().any(|a| a == "--wait")
    {
        return Err(HandoffError::NeedsWait);
    }
    let mut started = false;
    let mut stopped = false;
    let status = crate::tui::terminal::suspend_for_editor(|| {
        // argv/path are separate fields. No shell/eval or remote command API.
        let mut child = Command::new(&command.executable)
            .args(&command.arguments)
            .arg(path)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|_| anyhow::anyhow!("Couldn't start the external editor."))?;
        started = true;
        match child.wait() {
            Ok(status) => {
                stopped = true;
                Ok(status)
            }
            Err(_) => {
                let _ = child.kill();
                stopped = child.wait().is_ok();
                Err(anyhow::anyhow!("Couldn't wait for the external editor."))
            }
        }
    });
    let status = match status {
        Ok(status) => status,
        Err(_) if started => return Err(HandoffError::Unknown { stopped }),
        Err(_) => return Err(HandoffError::LaunchFailed),
    };
    let after = read_disk(path).map_err(|_| HandoffError::Unknown { stopped: true })?;
    Ok(HandoffExit {
        exit_code: status.code(),
        disk_changed: before != after,
    })
}
fn read_disk(path: &Path) -> anyhow::Result<Vec<u8>> {
    kanto_platform::private_file::read_regular(path, 16 * 1024 * 1024)
        .map_err(|_| anyhow::anyhow!("Only regular local files up to 16 MiB can be opened."))
}
#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, FileTarget};
    #[test]
    fn remote_and_dirty_handoffs_reject_without_touching_terminal_or_disk() {
        let mut buffer = Buffer::open(FileSnapshot {
            target: FileTarget {
                project_directory_id: "p".into(),
                path: "a".into(),
            },
            revision: FileRevision("ab".repeat(32)),
            content: "日本\r\n".into(),
        })
        .unwrap();
        assert!(handoff(
            &Default::default(),
            Path::new("/nonexistent"),
            "remote",
            "local",
            &buffer
        )
        .is_err());
        buffer.insert(buffer.revision(), "new").unwrap();
        let revision = buffer.revision();
        assert!(handoff(
            &Default::default(),
            Path::new("/nonexistent"),
            "local",
            "local",
            &buffer
        )
        .is_err());
        assert_eq!(buffer.revision(), revision);
        buffer.undo(revision).unwrap();
        assert_eq!(buffer.source(), "日本\r\n");
    }
}
