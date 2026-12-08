//! Root coordination only: existing request ledger, runtime and retained slots.
use super::*;
use crate::tui::palette::ModelPin;
use crate::tui::{ChatView, FocusTarget, TuiApp, WorkbenchOwner};
use crossterm::event::{Event, KeyCode, KeyModifiers};

pub(in crate::tui) fn resources(view: &ChatView, workbench: &WorkbenchOwner) -> ResourceBlockers {
    let mut resources = workbench.blockers();
    let settings = view.settings.blockers();
    resources.dirty |= settings.dirty;
    resources.pending_effect |= settings.pending_effect || view.transcript.retry_pending();
    resources
}
/// The model problem line. It is only true while the chat has no model chosen.
pub(in crate::tui) const NO_MODEL_STATUS: &str = "Choose a model with /models first.";
pub(in crate::tui) fn current_pin(
    view: &ChatView,
    context: &crate::tui::ComposerContext,
) -> Option<ModelPin> {
    view.model_pin
        .as_ref()
        .filter(|pin| {
            context.provider.as_deref() == Some(pin.provider_id.as_str())
                && context.account.as_deref() == Some(pin.account_id.as_str())
                && context.model.as_deref() == Some(pin.model_id.as_str())
        })
        .cloned()
}
impl TuiApp {
    pub(super) fn prepare_settings(&mut self) -> bool {
        self.close_picker();
        self.invalidate_settings_reads();
        let chat = self.selected_mut();
        if chat.transcript.focus != FocusTarget::Overlay {
            chat.transcript.restore_focus = chat.transcript.focus;
        }
        chat.transcript.focus = FocusTarget::Overlay;
        let settings = &mut chat.transcript.settings;
        let blockers = settings.blockers();
        if blockers.dirty || blockers.pending_effect {
            settings.retained();
            return false;
        }
        settings.hide_all();
        settings.hub.visible = true;
        true
    }

    fn invalidate_settings_reads(&mut self) {
        let chat = self.selected_mut();
        let session = chat.session().clone();
        let selection = chat.selection_generation();
        let settings = &mut chat.transcript.settings;
        settings.hub.follow_selection(selection);
        settings.context.invalidate_load(&session, selection);
        settings.mcp.invalidate_read(&session, selection);
        settings.memory.invalidate_read(&session, selection);
        settings.skills.invalidate_read(&session, selection);
    }

    pub(in crate::tui) fn settings_event(&mut self, event: &Event) -> anyhow::Result<Option<bool>> {
        if !self.selected().transcript.settings.visible() {
            return Ok(None);
        }
        if matches!(event, Event::Key(key) if (key.modifiers.contains(KeyModifiers::CONTROL) && matches!(key.code, KeyCode::PageUp | KeyCode::PageDown))
            || (key.modifiers.contains(KeyModifiers::ALT) && matches!(key.code, KeyCode::Char('w' | 'r' | 'm'))))
        {
            return Ok(None);
        }
        self.invalidate_settings_reads();
        if self.selected().transcript.settings.hub.visible {
            return self.hub_event(event);
        }
        if self.selected().transcript.settings.skills.visible {
            return self.skills_settings_event(event);
        }
        if self.selected().transcript.settings.mcp.visible {
            return self.mcp_settings_event(event);
        }
        if self.selected().transcript.settings.memory.visible {
            return self.memory_settings_event(event);
        }
        if self.selected().transcript.settings.context.visible {
            return self.context_settings_event(event);
        }
        Ok(None)
    }
}
