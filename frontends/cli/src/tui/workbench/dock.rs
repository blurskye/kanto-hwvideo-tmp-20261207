//! Layout/focus only. The dock borrows the existing retained terminal owner;
//! hiding it never closes a backend session or creates a second PTY controller.
use ratatui::layout::Rect;

#[derive(Clone, Copy, Debug)]
pub(super) struct Dock {
    pub visible: bool,
    pub terminal_focused: bool,
    height: u16,
}
impl Default for Dock {
    fn default() -> Self {
        Self {
            visible: false,
            terminal_focused: false,
            height: 12,
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Geometry {
    pub files: Option<Rect>,
    pub terminal: Option<Rect>,
}
impl Dock {
    pub fn toggle_focus(&mut self) {
        self.terminal_focused = !self.visible || !self.terminal_focused;
        self.visible = true;
    }
    pub fn hide(&mut self) {
        self.visible = false;
        self.terminal_focused = false;
    }
    pub fn resize(&mut self, delta: i16) {
        self.height = (self.height as i16 + delta).clamp(4, 40) as u16;
    }
    /// The header doubles as the terminal's divider, as in Dust. The renderer
    /// and polling path share these exact rectangles, including tiny fallback.
    pub fn geometry(self, area: Rect) -> Geometry {
        if area.is_empty() {
            return Geometry {
                files: None,
                terminal: None,
            };
        }
        if !self.visible {
            return Geometry {
                files: Some(area),
                terminal: None,
            };
        }
        // Files needs its header/tab/status rows AND visible tree/source rows.
        // Six total rows paint only chrome at 80x24. Reserve ten above at least
        // four terminal rows; below this, show only the focused surface.
        if area.height < 14 {
            return if self.terminal_focused {
                Geometry {
                    files: None,
                    terminal: Some(area),
                }
            } else {
                Geometry {
                    files: Some(area),
                    terminal: None,
                }
            };
        }
        let height = self.height.min(area.height - 10);
        let files = Rect::new(area.x, area.y, area.width, area.height - height);
        let terminal = Rect::new(area.x, area.y + files.height, area.width, height);
        Geometry {
            files: Some(files),
            terminal: Some(terminal),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dock_is_hidden_until_explicit_input_and_retains_focus_height() {
        let mut dock = Dock::default();
        let area = Rect::new(5, 7, 72, 30);
        assert_eq!(
            dock.geometry(area),
            Geometry {
                files: Some(area),
                terminal: None
            }
        );
        dock.toggle_focus();
        assert!(dock.terminal_focused);
        assert_eq!(dock.geometry(area).terminal, Some(Rect::new(5, 25, 72, 12)));
        dock.resize(2);
        dock.toggle_focus();
        assert!(!dock.terminal_focused);
        assert_eq!(dock.geometry(area).terminal.unwrap().height, 14);
        dock.hide();
        assert_eq!(dock.geometry(area).terminal, None);
        dock.toggle_focus();
        assert_eq!(dock.geometry(area).terminal.unwrap().height, 14);
    }
    #[test]
    fn dock_geometry_is_disjoint_contained_and_tiny_focus_is_recoverable() {
        for width in 0..=100 {
            for height in 0..=60 {
                let area = Rect::new(3, 4, width, height);
                for terminal_focused in [false, true] {
                    for requested in [4, 12, 40] {
                        let dock = Dock {
                            visible: true,
                            terminal_focused,
                            height: requested,
                        };
                        let g = dock.geometry(area);
                        for child in [g.files, g.terminal].into_iter().flatten() {
                            assert!(!child.is_empty());
                            assert_eq!(child.intersection(area), child);
                        }
                        if let (Some(files), Some(terminal)) = (g.files, g.terminal) {
                            assert_eq!(files.bottom(), terminal.y);
                            assert_eq!(terminal.bottom(), area.bottom());
                            assert!(files.height >= 10 && terminal.height >= 4);
                        } else if !area.is_empty() {
                            assert_eq!(g.terminal.is_some(), terminal_focused);
                            assert_eq!(g.files.is_some(), !terminal_focused);
                        }
                    }
                }
            }
        }
    }
}
