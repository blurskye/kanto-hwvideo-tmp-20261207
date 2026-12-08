use super::*;
use crate::tui::{settings::current_pin, Completion, RequestKind, TuiApp};

impl TuiApp {
    /// Loads the memory screen; the settings window's Memory section comes here.
    pub(in crate::tui) fn show_memory_settings(&mut self) -> anyhow::Result<()> {
        let owner = self
            .sessions
            .capture_request(self.selected_id(), RequestKind::View)?;
        match self
            .selected_mut()
            .transcript
            .settings
            .memory
            .open(owner.clone())
        {
            Ok(job) => self.spawn_memory_settings(job),
            Err(_) => {
                let _ = self.sessions.finish_request(&owner);
            }
        }
        Ok(())
    }
    fn request_memory_settings(&mut self, operation: Operation) -> anyhow::Result<()> {
        let write = matches!(operation, Operation::Submit(_));
        if write && self.state.runtime.is_none() {
            self.selected_mut().transcript.settings.memory.status = operation.failure().into();
            return Ok(());
        }
        let kind = if write {
            RequestKind::Mutation
        } else {
            RequestKind::View
        };
        let owner = self.sessions.capture_request(self.selected_id(), kind)?;
        let job = self
            .selected_mut()
            .transcript
            .settings
            .memory
            .begin(owner.clone(), operation.clone());
        match job {
            Ok(job) => self.spawn_memory_settings(job),
            Err(_) => {
                let _ = self.sessions.finish_request(&owner);
                if write {
                    self.selected_mut().transcript.settings.memory.status =
                        operation.failure().into();
                }
            }
        }
        Ok(())
    }
    fn spawn_memory_settings(&self, job: Job) {
        let sender = self.sender.clone();
        if let Some(runtime) = self.state.runtime.clone() {
            runtime.spawn(async move {
                let _ = sender.send(Completion::MemorySettings(job.execute().await));
            });
        } else {
            let _ = sender.send(Completion::MemorySettings(Outcome {
                owner: job.owner,
                result: Err(ClientError::Offline),
            }));
        }
    }
    pub(in crate::tui) fn memory_settings_event(
        &mut self,
        event: &Event,
    ) -> anyhow::Result<Option<bool>> {
        let chat = self.selected_mut();
        let pin = current_pin(&chat.transcript, &chat.context);
        let memory = &mut chat.transcript.settings.memory;
        match memory.input(event, pin.as_ref()) {
            Some(Action::Closed) => {
                let chat = self.selected_mut();
                chat.transcript.focus = chat.transcript.restore_focus;
            }
            Some(Action::Quit) => return Ok(Some(self.guarded_quit())),
            Some(Action::Request(operation)) => self.request_memory_settings(operation)?,
            None => {}
        }
        Ok(Some(false))
    }
    pub(in crate::tui) fn memory_settings_completion(&mut self, outcome: Outcome) {
        let owner = outcome.owner.clone();
        let follow_up = self
            .sessions
            .with_request(&owner, |chat| {
                chat.transcript.settings.memory.accept(outcome)
            })
            .flatten();
        let _ = self.sessions.finish_request(&owner);
        // Reading what a new mode shows only helps the tab that is on screen.
        if let Some(operation) = follow_up.filter(|_| {
            self.selected_id() == owner.tab
                && self.selected().selection_generation() == owner.selection_generation
        }) {
            let _ = self.request_memory_settings(operation);
        }
    }
}
