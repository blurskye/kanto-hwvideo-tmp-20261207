use super::*;
use crate::tui::{Completion, RequestKind, TuiApp};

impl TuiApp {
    /// Loads the skills screen; the settings window's Skills section comes here.
    pub(in crate::tui) fn show_skills_settings(&mut self) -> anyhow::Result<()> {
        let project = self.selected().effective_project();
        let panel = &mut self.selected_mut().transcript.settings.skills;
        if panel.blockers().pending_effect {
            panel.requested_project = project;
            panel.reread_before_change = true;
            panel.retry_more = false;
            return Ok(());
        }
        if let Some(old) = panel.pending.take_if(|pending| pending.operation.read()) {
            let _ = self.sessions.finish_request(&old.owner);
        }
        self.request_skills(Operation::Load(project))
    }
    fn request_skills(&mut self, operation: Operation) -> anyhow::Result<()> {
        let kind = if operation.read() {
            RequestKind::View
        } else {
            RequestKind::Mutation
        };
        let owner = self.sessions.capture_request(self.selected_id(), kind)?;
        let job = self
            .selected_mut()
            .transcript
            .settings
            .skills
            .begin(owner.clone(), operation.clone());
        match job {
            Ok(job) => {
                let sender = self.sender.clone();
                if let Some(runtime) = self.state.runtime.clone() {
                    runtime.spawn(async move {
                        let _ = sender.send(Completion::SkillsSettings(job.execute().await));
                    });
                } else {
                    let _ = sender.send(Completion::SkillsSettings(Outcome {
                        owner: job.owner,
                        result: Err(ClientError::Offline),
                    }));
                }
            }
            Err(_) => {
                let _ = self.sessions.finish_request(&owner);
                if !operation.failure().is_empty() {
                    self.selected_mut().transcript.settings.skills.status =
                        operation.failure().into();
                }
            }
        }
        Ok(())
    }
    pub(in crate::tui) fn skills_settings_event(
        &mut self,
        event: &Event,
    ) -> anyhow::Result<Option<bool>> {
        let pane = super::super::hub::render::geometry(self.viewport).map(|geometry| geometry.pane);
        let panel = &mut self.selected_mut().transcript.settings.skills;
        let action = panel.input(event);
        if let (Some(scroll), Some(pane), Some(instructions)) =
            (panel.instruction_scroll, pane, panel.instructions())
        {
            panel.instruction_scroll =
                Some(scroll.min(render::instruction_scroll_max(instructions, pane)));
        }
        match action {
            Some(Action::Closed) => {
                let chat = self.selected_mut();
                chat.transcript.focus = chat.transcript.restore_focus;
            }
            Some(Action::Quit) => return Ok(Some(self.guarded_quit())),
            Some(Action::Request(operation)) => self.request_skills(operation)?,
            None => {}
        }
        Ok(Some(false))
    }
    pub(in crate::tui) fn skills_settings_completion(&mut self, outcome: Outcome) {
        let owner = outcome.owner.clone();
        let reload = self
            .sessions
            .with_request(&owner, |chat| {
                chat.transcript.settings.skills.accept(outcome)
            })
            .unwrap_or(false);
        let _ = self.sessions.finish_request(&owner);
        // Reading the list again only helps the tab that is on screen.
        if reload
            && self.selected_id() == owner.tab
            && self.selected().transcript.settings.skills.visible
        {
            let project = self.selected().transcript.settings.skills.project();
            let _ = self.request_skills(Operation::Load(project));
        }
    }
}
