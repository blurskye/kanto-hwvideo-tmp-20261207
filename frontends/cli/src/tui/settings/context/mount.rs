//! Narrow root coordination using existing request ledger and focus ownership.
use super::*;
use crate::tui::{Completion, FocusTarget, RequestKind, TuiApp};

impl TuiApp {
    /// Loads the context screen; the settings window's Context section comes here.
    pub(in crate::tui) fn show_context_settings(&mut self) -> anyhow::Result<()> {
        // Keep the editors and Undo when reopening a saved form.
        if self.selected().transcript.settings.context.form.is_some() {
            return Ok(());
        }
        let owner = self
            .sessions
            .capture_request(self.selected_id(), RequestKind::View)?;
        let job = self
            .selected_mut()
            .transcript
            .settings
            .context
            .begin(owner.clone());
        match job {
            Ok(job) => {
                self.selected_mut().transcript.focus = FocusTarget::Overlay;
                self.spawn_context_settings(job);
            }
            Err(_) => {
                let _ = self.sessions.finish_request(&owner);
            }
        }
        Ok(())
    }
    fn spawn_context_settings(&self, job: Job) {
        self.spawn_context_read_or_write(job, false);
    }

    fn spawn_context_read_or_write(&self, job: Job, retry: bool) {
        let sender = self.sender.clone();
        if let Some(runtime) = self.state.runtime.clone() {
            runtime.spawn(async move {
                if retry {
                    tokio::time::sleep(std::time::Duration::from_millis(150)).await;
                }
                let _ = sender.send(Completion::ContextSettings(job.execute().await));
            });
        } else {
            let _ = sender.send(Completion::ContextSettings(job.offline()));
        }
    }
    pub(in crate::tui) fn context_settings_event(
        &mut self,
        event: &Event,
    ) -> anyhow::Result<Option<bool>> {
        let action = self.selected_mut().transcript.settings.context.input(event);
        match action {
            Some(Action::Closed) => {
                let chat = self.selected_mut();
                chat.transcript.focus = chat.transcript.restore_focus;
            }
            Some(Action::Quit) => return Ok(Some(self.guarded_quit())),
            Some(Action::Rebase(owner)) => {
                let _ = self.sessions.finish_request(&owner);
            }
            Some(action @ (Action::Save | Action::Review)) => {
                let saving = matches!(action, Action::Save);
                if saving && self.state.runtime.is_none() {
                    if let Some(form) = &mut self.selected_mut().transcript.settings.context.form {
                        if form.dirty() && form.pending.is_none() && form.load.is_none() {
                            form.status = SAVE_AGAIN.into();
                        }
                    }
                    return Ok(Some(false));
                }
                let owner = self.sessions.capture_request(
                    self.selected_id(),
                    if saving {
                        RequestKind::Mutation
                    } else {
                        RequestKind::View
                    },
                )?;
                let job = if saving {
                    self.selected_mut()
                        .transcript
                        .settings
                        .context
                        .save(owner.clone())
                } else {
                    self.selected_mut()
                        .transcript
                        .settings
                        .context
                        .review(owner.clone())
                };
                match job {
                    Ok(job) => self.spawn_context_settings(job),
                    Err(_) => {
                        let _ = self.sessions.finish_request(&owner);
                    }
                }
            }
            None => {}
        }
        Ok(Some(false))
    }
    pub(in crate::tui) fn context_settings_completion(&mut self, outcome: Outcome) {
        let owner = outcome.ticket.clone();
        let saving = outcome.saving;
        let offline = self.state.runtime.is_none();
        let resolved = self.sessions.with_request(&owner, |chat| {
            let settings = &mut chat.transcript.settings;
            let context = &mut settings.context;
            let matching = context.form.as_ref().is_some_and(|form| {
                let expected = if saving {
                    form.pending.as_ref().map(|pending| &pending.ticket)
                } else {
                    form.load.as_ref()
                };
                expected.is_some_and(|ticket| matches_request(ticket, &owner))
            });
            if !matching {
                return (false, false);
            }
            let resolved = context.accept(outcome);
            let form = context.form.as_mut().unwrap();
            if !saving && form.retry_read && form.base.is_none() && offline {
                form.status = LOAD_FAILED.into();
            }
            let reread = if saving {
                form.reload_conflict || form.pending.as_ref().is_some_and(|pending| pending.unknown)
            } else {
                form.retry_read && !form.read_retried
            };
            if resolved {
                if let Some(config) = settings.hub.config().cloned() {
                    context.observe_config(config);
                }
                if let Some(config) = context.config().cloned() {
                    settings.hub.observe_config(config);
                }
            }
            (resolved, reread)
        });
        if !saving || resolved.is_some_and(|(accepted, _)| accepted) {
            let _ = self.sessions.finish_request(&owner);
        }
        if self.state.runtime.is_some() && resolved.is_some_and(|(_, reread)| reread) {
            if let Ok(ticket) = self.sessions.capture_request(owner.tab, RequestKind::View) {
                let context = &mut self
                    .sessions
                    .get_mut(owner.tab)
                    .unwrap()
                    .transcript
                    .settings
                    .context;
                match context.review(ticket.clone()) {
                    Ok(job) => {
                        context.form.as_mut().unwrap().read_retried = !saving;
                        self.spawn_context_read_or_write(job, true);
                    }
                    Err(_) => {
                        let _ = self.sessions.finish_request(&ticket);
                    }
                }
            }
        }
    }
}
