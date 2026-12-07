use super::*;
use crate::tui::{leader, Completion, TuiApp};
use crossterm::event::{Event, KeyCode, KeyModifiers};
use kanto_frontend_shared::commands::shortcuts::ShortcutAction;

const FAILURE: &str = "Couldn't save the Leader key.";

impl TuiApp {
    pub(super) fn sync_leader_row(&mut self) {
        let label = self
            .leader
            .bindings
            .label(ShortcutAction::Leader, crate::tui::tui_shortcut_platform())
            .unwrap_or_default();
        let pending = self.leader.saving;
        let hub = &mut self.selected_mut().transcript.settings.hub;
        hub.leader_label = label;
        hub.leader_pending = pending;
    }

    pub(super) fn open_leader_editor(&mut self) {
        if self.leader.saving {
            return;
        }
        self.sync_leader_row();
        let hub = &mut self.selected_mut().transcript.settings.hub;
        hub.leader_candidate = None;
        hub.open_text(Id::LeaderKey, "Leader key", "Press keys to replace…", false);
    }

    pub(super) fn leader_editor_event(&mut self, event: &Event) -> bool {
        if !matches!(
            self.selected().transcript.settings.hub.modal(),
            Some(Modal::Text {
                id: Id::LeaderKey,
                ..
            })
        ) {
            return false;
        }
        if self.leader.saving {
            return true;
        }
        let Event::Key(key) = event else { return true };
        if key.code == KeyCode::Esc {
            let hub = &mut self.selected_mut().transcript.settings.hub;
            hub.set_modal(None);
            hub.leader_candidate = None;
        } else if key.code == KeyCode::Enter && key.modifiers.is_empty() {
            let tab = self.selected_id();
            let hub = &mut self.selected_mut().transcript.settings.hub;
            let Some(next) = hub.leader_candidate.clone() else {
                return true;
            };
            hub.leader_pending = true;
            if let Some(Modal::Text { error, .. }) = hub.modal.as_mut() {
                *error = None;
            }
            self.leader.saving = true;
            let path = self.leader.path.clone();
            let sender = self.sender.clone();
            if let Some(runtime) = self.state.runtime.clone() {
                runtime.spawn_blocking(move || {
                    let _ = sender.send(Completion::LeaderSaved(
                        tab,
                        leader::save(path.as_deref(), next),
                    ));
                });
            } else {
                let _ = sender.send(Completion::LeaderSaved(tab, Err(())));
            }
        } else {
            let platform = crate::tui::tui_shortcut_platform();
            let candidate = leader::chord(key)
                .ok_or_else(|| "Choose a different key.".to_owned())
                .and_then(|chord| {
                    let index = (!self
                        .leader
                        .bindings
                        .chords(ShortcutAction::Leader, platform)
                        .is_empty())
                    .then_some(0);
                    self.leader.bindings.changed(
                        ShortcutAction::Leader,
                        index,
                        Some(chord),
                        platform,
                    )
                });
            let hub = &mut self.selected_mut().transcript.settings.hub;
            match candidate {
                Ok(next) => {
                    let label = next
                        .label(ShortcutAction::Leader, platform)
                        .unwrap_or_default();
                    hub.open_text(Id::LeaderKey, "Leader key", &label, false);
                    hub.leader_candidate = Some(next);
                }
                Err(error) => hub.text_error(&error),
            }
        }
        true
    }

    pub(in crate::tui) fn leader_saved(
        &mut self,
        tab: crate::tui::TabId,
        result: leader::SaveResult,
    ) {
        self.leader.saving = false;
        let saved = match result {
            Ok(next) => {
                self.leader.bindings = next;
                true
            }
            Err(()) => false,
        };
        if let Some(chat) = self.sessions.get_mut(tab) {
            let hub = &mut chat.transcript.settings.hub;
            if matches!(
                hub.modal(),
                Some(Modal::Text {
                    id: Id::LeaderKey,
                    ..
                })
            ) {
                if saved {
                    hub.set_modal(None);
                    hub.leader_candidate = None;
                } else {
                    let text = hub
                        .leader_candidate
                        .as_ref()
                        .and_then(|map| {
                            map.label(ShortcutAction::Leader, crate::tui::tui_shortcut_platform())
                        })
                        .unwrap_or_default();
                    hub.open_text(Id::LeaderKey, "Leader key", &text, false);
                    hub.text_error(FAILURE);
                }
            }
        }
        let label = self
            .leader
            .bindings
            .label(ShortcutAction::Leader, crate::tui::tui_shortcut_platform())
            .unwrap_or_default();
        for chat in self.sessions.states_mut() {
            let hub = &mut chat.transcript.settings.hub;
            hub.leader_label.clone_from(&label);
            hub.leader_pending = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::{
        test_support::{dump_terminal_scene, screen},
        tests::app,
    };
    use crossterm::event::KeyEvent;

    #[test]
    fn dump_scenes_leader_key_save_failure_pending_and_saved_dispatch() {
        let mut app = app();
        let id = app.selected_id();
        let send = |app: &mut TuiApp, key, modifiers| {
            app.handle_key(KeyEvent::new(key, modifiers)).unwrap()
        };
        let capture = |app: &mut TuiApp, name| {
            if let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") {
                dump_terminal_scene(std::path::Path::new(&dir), name, app);
            }
        };
        app.open_settings_hub(Section::Shortcuts).unwrap();
        capture(&mut app, "settings-leader");
        app.hub_activate(Id::LeaderKey, false).unwrap();
        capture(&mut app, "settings-leader-edit");
        send(&mut app, KeyCode::F(8), KeyModifiers::ALT);
        assert!(screen(&mut app, 80, 24).contains("Alt+F8"));
        capture(&mut app, "settings-leader-key-picked");
        let edited = app
            .selected()
            .transcript
            .settings
            .hub
            .leader_candidate
            .clone()
            .unwrap();
        send(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.leader.saving);
        capture(&mut app, "settings-leader-saving");
        send(&mut app, KeyCode::Enter, KeyModifiers::NONE);
        assert!(app.leader.saving);
        app.leader_saved(id, Err(()));
        assert!(screen(&mut app, 80, 24).contains(FAILURE));
        capture(&mut app, "settings-leader-error");
        let dir = std::env::temp_dir()
            .join(kanto_platform::request_identity::opaque_request_id().unwrap());
        let path = dir.join("shortcuts.json");
        app.leader_saved(id, leader::save(Some(&path), edited.clone()));
        assert_eq!(
            leader::Bindings::parse(
                &std::fs::read_to_string(&path).unwrap(),
                crate::tui::tui_shortcut_platform()
            )
            .unwrap(),
            edited
        );
        std::fs::remove_dir_all(dir).unwrap();
        capture(&mut app, "settings-leader-saved");
        send(&mut app, KeyCode::Esc, KeyModifiers::NONE);
        let previous = app.selected_id();
        // New chat reuses an unsent draft, so make this tab a submitted chat.
        app.sessions
            .begin_submission(previous, "Test request".into())
            .unwrap();
        send(&mut app, KeyCode::Char(' '), KeyModifiers::CONTROL);
        send(&mut app, KeyCode::F(8), KeyModifiers::ALT);
        assert!(screen(&mut app, 120, 40).contains("n New chat"));
        capture(&mut app, "chat-leader-pending");
        send(&mut app, KeyCode::Char('n'), KeyModifiers::NONE);
        assert_ne!(app.selected_id(), previous);
    }
}
