//! Device-local Leader binding and the shared two-key resolver.
use super::*;
use kanto_frontend_shared::commands::shortcut_bindings::{Chord, Resolution, ShortcutSequence};
use std::path::{Path, PathBuf};

pub(super) use kanto_frontend_shared::commands::shortcut_bindings::Bindings;
pub(super) type SaveResult = Result<Bindings, ()>;

const MAX_SHORTCUT_CONFIG_BYTES: u32 = 64 * 1024;

pub(super) const MENU: &str =
    ": Commands · n New chat · s Sidebar · m Model · , Settings · ? Shortcuts";

pub(super) struct State {
    pub bindings: Bindings,
    pub path: Option<PathBuf>,
    pub saving: bool,
    sequence: ShortcutSequence,
    focus: Option<(TabId, FocusTarget)>,
}

impl Default for State {
    fn default() -> Self {
        let path = (!cfg!(test))
            .then(|| kanto_platform::paths::default_data_dir().ok())
            .flatten()
            .map(|dir| dir.join("terminal-shortcuts.json"));
        let bindings = path
            .as_ref()
            .and_then(|path| {
                kanto_platform::private_file::read_bounded_text(path, MAX_SHORTCUT_CONFIG_BYTES)
                    .ok()
            })
            .and_then(|raw| Bindings::parse(&raw, tui_shortcut_platform()).ok())
            .unwrap_or_default();
        Self {
            path,
            bindings,
            saving: false,
            sequence: Default::default(),
            focus: None,
        }
    }
}

pub(super) fn save(path: Option<&Path>, next: Bindings) -> SaveResult {
    let path = path.ok_or(())?;
    let encoded = serde_json::to_vec(&next).map_err(|_| ())?;
    let parent = path.parent().ok_or(())?;
    std::fs::create_dir_all(parent).map_err(|_| ())?;
    kanto_platform::private_file::write_private(path, &encoded).map_err(|_| ())?;
    Ok(next)
}

pub(super) fn chord(key: &KeyEvent) -> Option<Chord> {
    let (name, shift) = terminal_shortcut_key(key)?;
    Some(Chord {
        key: name,
        control: key.modifiers.contains(KeyModifiers::CONTROL),
        meta: key.modifiers.contains(KeyModifiers::SUPER),
        alt: key.modifiers.contains(KeyModifiers::ALT),
        shift,
    })
}

impl TuiApp {
    pub(super) fn leader_event(&mut self, event: &Event) -> anyhow::Result<bool> {
        let chat = self.selected();
        let focus = (chat.id(), chat.transcript.focus);
        let eligible = matches!(focus.1, FocusTarget::Composer | FocusTarget::Transcript)
            && !self.sidebar.focused
            && !self.machine_switch_pending
            && self.close_confirmation.is_none()
            && self.copy_menu.is_none()
            && chat.transcript.folder.is_none()
            && chat.transcript.inspector.is_none()
            && chat.transcript.read_surface.is_none()
            && !chat.transcript.palette.is_open()
            && !chat.transcript.settings.visible();
        let run_active = chat.transcript.running;
        if !eligible
            || self.leader.focus.is_some_and(|old| old != focus)
            || !matches!(event, Event::Key(_))
        {
            if let Some((tab, _)) = self.leader.focus.take() {
                if let Some(chat) = self.sessions.get_mut(tab) {
                    if chat.transcript.status == MENU {
                        chat.transcript.status.clear();
                    }
                }
            }
            self.leader.sequence.cancel();
        }
        let Event::Key(key) = event else {
            return Ok(false);
        };
        if !eligible {
            return Ok(false);
        }
        let Some(chord) = chord(key) else {
            if self.leader.focus.take().is_some() {
                self.leader.sequence.cancel();
                if self.selected().transcript.status == MENU {
                    self.status("");
                }
            }
            return Ok(false);
        };
        let pending = self.leader.focus.is_some();
        let mut binding = chord.effective();
        let printable;
        if pending {
            if let KeyCode::Char(c) = key.code {
                printable = c.to_string();
                binding.key = &printable;
            }
        }
        let resolved = self.leader.sequence.resolve(
            &self.leader.bindings,
            tui_shortcut_platform(),
            ShortcutContext {
                editable: focus.1 == FocusTarget::Composer,
                surface_open: false,
                run_active,
            },
            focus.0 .0,
            binding,
            |action| {
                action == ShortcutAction::Leader
                    || (pending
                        && matches!(
                            action,
                            ShortcutAction::CommandPalette
                                | ShortcutAction::NewChat
                                | ShortcutAction::ToggleSidebar
                                | ShortcutAction::SelectModel
                                | ShortcutAction::OpenSettings
                                | ShortcutAction::ShowShortcuts
                        ))
            },
        );
        if pending && self.selected().transcript.status == MENU {
            self.status("");
        }
        self.leader.focus = None;
        match resolved {
            Resolution::Pass => Ok(false),
            Resolution::Consumed => Ok(true),
            Resolution::LeaderPending => {
                self.leader.focus = Some(focus);
                self.status(MENU);
                Ok(true)
            }
            Resolution::Action(action) => {
                self.handle_shortcut(action)?;
                Ok(true)
            }
        }
    }
}
