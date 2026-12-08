use super::*;
use crate::tui::{Completion, RequestKind, TuiApp};

impl TuiApp {
    /// Loads the MCP screen; the settings window's MCP section comes here.
    pub(in crate::tui) fn show_mcp_settings(&mut self) -> anyhow::Result<()> {
        let panel = &mut self.selected_mut().transcript.settings.mcp;
        panel.form = false;
        self.request_mcp_settings(Operation::Load(None))
    }
    fn request_mcp_settings(&mut self, operation: Operation) -> anyhow::Result<()> {
        let kind = if matches!(operation, Operation::Load(_)) {
            RequestKind::View
        } else {
            RequestKind::Mutation
        };
        let owner = self.sessions.capture_request(self.selected_id(), kind)?;
        let project = self.selected().effective_project();
        let job = self
            .selected_mut()
            .transcript
            .settings
            .mcp
            .begin(owner.clone(), operation.clone());
        match job {
            Ok(mut job) => {
                job.projects.extend(project);
                let sender = self.sender.clone();
                if let Some(runtime) = self.state.runtime.clone() {
                    runtime.spawn(async move {
                        let _ = sender.send(Completion::McpSettings(job.execute().await));
                    });
                } else {
                    let _ = sender.send(Completion::McpSettings(Outcome {
                        owner: job.owner,
                        result: Err(ClientError::Offline),
                    }));
                }
            }
            Err(_) => {
                let _ = self.sessions.finish_request(&owner);
                let panel = &mut self.selected_mut().transcript.settings.mcp;
                if operation.read() {
                    panel.read_error = operation.failure();
                } else if panel.reread_before_change {
                    panel.status = "Refresh with F5 before saving changes.".into();
                } else {
                    panel.status = operation.failure().into();
                }
            }
        }
        Ok(())
    }
    pub(in crate::tui) fn mcp_settings_event(
        &mut self,
        event: &Event,
    ) -> anyhow::Result<Option<bool>> {
        match self.selected_mut().transcript.settings.mcp.input(event) {
            Some(Action::Closed) => {
                let chat = self.selected_mut();
                chat.transcript.focus = chat.transcript.restore_focus;
            }
            Some(Action::Quit) => return Ok(Some(self.guarded_quit())),
            Some(Action::Request(operation)) => self.request_mcp_settings(operation)?,
            None => {}
        }
        Ok(Some(false))
    }
    pub(in crate::tui) fn mcp_settings_completion(&mut self, outcome: Outcome) {
        let owner = outcome.owner.clone();
        let reread = self
            .sessions
            .with_request(&owner, |chat| chat.transcript.settings.mcp.accept(outcome))
            .unwrap_or(false);
        let _ = self.sessions.finish_request(&owner);
        if reread && self.selected_id() == owner.tab {
            let _ = self.request_mcp_settings(Operation::Load(None));
        }
    }
}
