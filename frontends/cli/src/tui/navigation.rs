//! Pane focus and workspace section navigation are distinct host actions.
//! Plain arrows/h/l and Backspace remain with the focused editor or shell.
use super::{projection::FocusTarget, TuiApp};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Left,
    Right,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum NavigationKey {
    Focus(Direction),
    Section(Direction),
    Resize(i16),
}

pub(super) fn navigation_key(key: KeyEvent) -> Option<NavigationKey> {
    if key.kind == KeyEventKind::Release {
        return None;
    }
    let direction = match key.code {
        KeyCode::Left | KeyCode::Char('h' | 'H') => Some(Direction::Left),
        KeyCode::Right | KeyCode::Char('l' | 'L') => Some(Direction::Right),
        _ => None,
    };
    if key.modifiers == KeyModifiers::CONTROL {
        return direction.map(NavigationKey::Focus);
    }
    if key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT) {
        return match key.code {
            KeyCode::PageUp => Some(NavigationKey::Resize(-2)),
            KeyCode::PageDown => Some(NavigationKey::Resize(2)),
            _ => direction.map(NavigationKey::Section),
        };
    }
    None
}

impl TuiApp {
    /// Called after topmost modal owners, before rail/editor input. Focus never
    /// opens/closes a pane, cycles its sections, edits text or starts an effect.
    pub(super) fn navigation_event(&mut self, key: KeyEvent) -> bool {
        let Some(action) = navigation_key(key) else {
            return false;
        };
        let workspace = self.workbench_input_owner().is_some();
        if workspace && !self.selected().workbench.control_navigation_available() {
            return false; // terminal INPUT and focused forms own these keys
        }
        let NavigationKey::Focus(direction) = action else {
            return !workspace; // section/resize keys belong only to the right pane
        };
        if self.sidebar.visible && self.sidebar.focused {
            if direction == Direction::Right {
                self.sidebar_prompt_focus();
            }
        } else if workspace {
            if direction == Direction::Left {
                self.selected_mut().transcript.focus = FocusTarget::Composer;
            }
        } else {
            match direction {
                Direction::Left if self.sidebar.visible => self.sidebar.focused = true,
                Direction::Right if self.selected().workbench.is_open() => {
                    self.selected_mut().transcript.focus = FocusTarget::Workbench
                }
                _ => {} // stop at the edge; do not wrap or open hidden resources
            }
        }
        true
    }

    /// Narrow windows paint the focused retained surface, without closing it.
    /// The same result feeds paint, hit testing and acknowledged PTY geometry.
    pub(super) fn workbench_geometry(
        &self,
        content: ratatui::layout::Rect,
    ) -> super::workbench::WorkbenchGeometry {
        let chat = self.selected();
        let mut geometry = chat.workbench.geometry(content);
        let focus = if chat.transcript.focus == FocusTarget::Overlay {
            chat.transcript.restore_focus
        } else {
            chat.transcript.focus
        };
        if geometry.narrow && focus != FocusTarget::Workbench {
            geometry.chat = content;
            geometry.pane = None;
        }
        geometry
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn control_focus_and_shifted_sections_accept_arrow_and_letter_encodings() {
        for (code, direction) in [
            (KeyCode::Left, Direction::Left),
            (KeyCode::Char('h'), Direction::Left),
            (KeyCode::Char('H'), Direction::Left),
            (KeyCode::Right, Direction::Right),
            (KeyCode::Char('l'), Direction::Right),
            (KeyCode::Char('L'), Direction::Right),
        ] {
            for (modifiers, action) in [
                (KeyModifiers::CONTROL, NavigationKey::Focus(direction)),
                (
                    KeyModifiers::CONTROL | KeyModifiers::SHIFT,
                    NavigationKey::Section(direction),
                ),
            ] {
                assert_eq!(navigation_key(KeyEvent::new(code, modifiers)), Some(action));
                assert_eq!(
                    navigation_key(KeyEvent::new_with_kind(
                        code,
                        modifiers,
                        KeyEventKind::Release
                    )),
                    None
                );
            }
            for modifiers in [
                KeyModifiers::NONE,
                KeyModifiers::SHIFT,
                KeyModifiers::ALT,
                KeyModifiers::CONTROL | KeyModifiers::ALT,
                KeyModifiers::SUPER,
            ] {
                assert_eq!(navigation_key(KeyEvent::new(code, modifiers)), None);
            }
        }
        assert_eq!(
            navigation_key(KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE)),
            None
        );
        for (code, delta) in [(KeyCode::PageUp, -2), (KeyCode::PageDown, 2)] {
            assert_eq!(
                navigation_key(KeyEvent::new(
                    code,
                    KeyModifiers::CONTROL | KeyModifiers::SHIFT
                )),
                Some(NavigationKey::Resize(delta))
            );
            assert_eq!(
                navigation_key(KeyEvent::new(code, KeyModifiers::CONTROL)),
                None,
                "global chat tabs keep Ctrl+PageUp/Down"
            );
        }
        for code in [KeyCode::Char('['), KeyCode::Char(']'), KeyCode::Down] {
            assert_eq!(navigation_key(KeyEvent::new(code, KeyModifiers::ALT)), None);
        }
    }
}
