//! Manual local handoff through SAME TUI terminal/file owners. The composition
//! root supplies the actual local installation identity from verified attach.
use super::*;
use kanto_contracts::projects::editor::FileSnapshot;
use std::path::PathBuf;
pub(super) struct Request {
    owner: RequestOwner,
    path: PathBuf,
    input: FileSnapshot,
    local_runtime: String,
}
impl TuiApp {
    pub(super) fn request_external_editor(&mut self) -> anyhow::Result<()> {
        anyhow::ensure!(
            self.external_editor_request.is_none(),
            "An external editor is already open."
        );
        let local = self.installed_local_runtime.clone().ok_or_else(|| {
            anyhow::anyhow!("This file isn't on this computer, so it can't open in a local editor.")
        })?;
        anyhow::ensure!(
            local == self.state.connection.context().runtime_id,
            "This machine is remote, so files can't open in a local editor."
        );
        anyhow::ensure!(
            self.editor_preferences.acknowledged(&self.state.connection),
            "Editor settings haven't loaded. Run /editor-settings first."
        );
        self.apply_editor_preferences();
        let chat = self.selected();
        let pane = chat
            .workbench
            .pane
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("Open a project file first."))?;
        let b = pane
            .selected_buffer()
            .ok_or_else(|| anyhow::anyhow!("Choose a project file."))?;
        anyhow::ensure!(
            !b.dirty() && !b.composing(),
            "Save your changes before opening an external editor."
        );
        let input = b.saved_snapshot();
        let directory = chat
            .chat_project
            .as_ref()
            .and_then(|p| p.directory.as_ref())
            .filter(|d| d.id == input.target.project_directory_id)
            .ok_or_else(|| anyhow::anyhow!("This file isn't in the project."))?;
        let root = PathBuf::from(&directory.path);
        anyhow::ensure!(
            root.is_absolute() && input.target.valid(),
            "The project needs a local folder."
        );
        let path = root.join(&input.target.path);
        let owner = self
            .sessions
            .capture_request(self.selected_id(), RequestKind::Mutation)?;
        self.external_editor_request = Some(Request {
            owner,
            path,
            input,
            local_runtime: local,
        });
        Ok(())
    }
    /// Called on the terminal thread; it cannot coexist with event handling or
    /// remount a buffer. No shell/PTY supervisor/agent loop is introduced.
    pub(super) fn perform_external_editor(&mut self, request: Request) -> anyhow::Result<()> {
        let result = (|| {
            let chat = self.selected_mut();
            anyhow::ensure!(
                request.owner.is_current(
                    chat.id(),
                    chat.session(),
                    chat.selection_generation(),
                    request.owner.request_generation
                ),
                "Something changed; the editor wasn't opened."
            );
            let pane = chat
                .workbench
                .pane
                .as_mut()
                .ok_or_else(|| anyhow::anyhow!("Original workbench missing."))?;
            anyhow::ensure!(
                pane.selected_buffer()
                    .is_some_and(|b| b.saved_snapshot() == request.input
                        && !b.dirty()
                        && !b.composing()),
                "The file changed; the editor wasn't opened."
            );
            pane.handoff_selected(
                &request.path,
                &request.owner.session.context().runtime_id,
                &request.local_runtime,
            )
        })();
        let _ = self.sessions.finish_request(&request.owner);
        result
    }
}
