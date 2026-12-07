//! The editor's bottom panel: the Problems list and the Terminal, shown or hidden with Ctrl+J. Its top
//! edge drags to change its height, and the terminal's grid follows that height.

use super::{status::STATUS_HEIGHT, EditorTab};
use crate::{
    icons,
    theme::{px, Theme},
};
use gpui::{
    canvas, div, prelude::*, AnyElement, Bounds, ClickEvent, Context, CursorStyle, IntoElement,
    MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Window,
};

use std::{cell::Cell, rc::Rc};

/// The panel's height when it first opens, and the range its edge may drag it to.
pub const DEFAULT_HEIGHT: f32 = 240.;
const MIN_HEIGHT: f32 = 120.;
const MAX_HEIGHT: f32 = 600.;
const EDGE_HEIGHT: f32 = 4.;
const HEADER_HEIGHT: f32 = 28.;
const MIN_CODE_HEIGHT: f32 = 48.;

/// Which tab of the panel is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelTab {
    Problems,
    Terminal,
}

/// Whether the panel shows, which of its tabs, and how tall it is.
pub struct Panel {
    pub open: bool,
    pub tab: PanelTab,
    /// The height in pixels.
    pub height: f32,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub available_height: Rc<Cell<Pixels>>,
    /// A drag of the top edge: the mouse y and the height when it began.
    pub drag: Option<(f32, f32)>,
}

fn controls_height() -> Pixels {
    px(EDGE_HEIGHT) + px(HEADER_HEIGHT) + gpui::px(1.)
}

impl Panel {
    pub(super) fn controls_fit(&self) -> bool {
        self.available_height.get() >= controls_height()
    }

    pub(super) fn visible_height(&self) -> Option<Pixels> {
        if !self.open || !self.controls_fit() {
            return None;
        }
        // Give up the body before taking space from code or clipping the controls.
        let available = self.available_height.get();
        let cap = (available * 0.6).min(available - px(MIN_CODE_HEIGHT));
        Some(px(self.height).min(cap.max(controls_height())))
    }
}

impl EditorTab {
    /// Shows the panel when it is hidden, and hides it when it is shown.
    pub(super) fn toggle_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.open && self.panel.tab == PanelTab::Terminal {
            self.restore_terminal_focus(window, cx);
        }
        self.panel.open = !self.panel.open;
        cx.notify();
    }

    /// The terminal under the code, or hides it when it shows (leader then J).
    pub(super) fn toggle_terminal_below(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.panel.open && self.panel.tab == PanelTab::Terminal {
            self.toggle_panel(window, cx);
        } else {
            self.show_panel(PanelTab::Terminal, window, cx);
            self.terminal.read(cx).focus(window);
        }
    }

    /// Shows the panel on `tab`.
    pub(super) fn show_panel(
        &mut self,
        tab: PanelTab,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.panel.open && self.panel.tab == PanelTab::Terminal && tab != PanelTab::Terminal {
            self.restore_terminal_focus(window, cx);
        }
        self.panel.open = true;
        self.panel.tab = tab;
        cx.notify();
    }

    fn restore_terminal_focus(&self, window: &mut Window, cx: &Context<Self>) {
        if self.terminal.read(cx).is_focused(window) {
            self.focus(window);
        }
    }

    /// Stops the terminal. The window calls this when the editor's tab closes, so no shell with full
    /// host access keeps running unseen.
    pub(crate) fn stop_terminal(&self, cx: &mut Context<Self>) {
        self.terminal.update(cx, |terminal, cx| terminal.stop(cx));
    }

    pub(super) fn start_panel_drag(&mut self, event: &MouseDownEvent) {
        let scale = crate::settings::prefs::scale_factor();
        let height = self.panel.bounds.get().map_or(self.panel.height, |bounds| {
            f32::from(bounds.size.height) / scale
        });
        self.panel.drag = Some((f32::from(event.position.y), height));
    }

    /// Moves the panel's top edge with the mouse. Returns whether a panel drag is in progress.
    pub(super) fn drag_panel(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) -> bool {
        let Some((start, height)) = self.panel.drag else {
            return false;
        };
        // The panel grows as its top edge moves up.
        let moved = (f32::from(event.position.y) - start) / crate::settings::prefs::scale_factor();
        self.panel.height = (height - moved).clamp(MIN_HEIGHT, MAX_HEIGHT);
        cx.notify();
        true
    }

    pub(super) fn end_panel_drag(&mut self) {
        self.panel.drag = None;
    }

    /// Measure what's left for code and the panel after the tabs, notice and status bar.
    pub(super) fn measure_panel_space(&self, cx: &Context<Self>) -> impl IntoElement {
        let available = self.panel.available_height.clone();
        let editor = cx.entity().downgrade();
        let open = self.panel.open;
        canvas(
            move |bounds, window, _| {
                let height = (bounds.size.height - px(STATUS_HEIGHT)).max(px(0.));
                let previous = available.replace(height);
                let controls_moved = (previous < controls_height()) != (height < controls_height());
                if (open && previous != height) || controls_moved {
                    let editor = editor.clone();
                    window.on_next_frame(move |window, cx| {
                        let _ = editor.update(cx, |tab, cx| {
                            if tab.panel.open && !tab.panel.controls_fit() {
                                tab.restore_terminal_focus(window, cx);
                                tab.end_panel_drag();
                            }
                            cx.notify();
                        });
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }

    /// The panel under the code: its top edge, its two tabs, a close control, and the shown tab.
    pub(super) fn panel_view(
        &self,
        height: Pixels,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let problem_count = self.problem_count();
        let problems_label = if problem_count == 0 {
            "PROBLEMS".to_owned()
        } else {
            format!("PROBLEMS {problem_count}")
        };
        let edge = div()
            .id("editor-panel-resize")
            .flex_none()
            .w_full()
            .h(px(EDGE_HEIGHT))
            .cursor(CursorStyle::ResizeUpDown)
            .hover(move |style| style.bg(theme.line))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| this.start_panel_drag(event)),
            );
        let close = div()
            .id("editor-panel-close")
            .flex_none()
            .ml_auto()
            .w(px(22.))
            .h(px(22.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .hover(move |style| style.bg(theme.hover))
            .on_click(cx.listener(|this, _: &ClickEvent, window, cx| this.toggle_panel(window, cx)))
            .child(icons::icon(icons::CLOSE, px(12.), theme.secondary));
        let header = div()
            .flex_none()
            .h(px(HEADER_HEIGHT))
            .flex()
            .flex_row()
            .items_center()
            .px(px(12.))
            .text_size(px(11.))
            .child(div().mr(px(20.)).child(self.panel_tab_button(
                PanelTab::Problems,
                problems_label,
                theme,
                cx,
            )))
            .child(self.panel_tab_button(PanelTab::Terminal, "TERMINAL".to_owned(), theme, cx))
            .child(close);
        let body: AnyElement = match self.panel.tab {
            PanelTab::Problems => self.problems_view(theme, cx),
            PanelTab::Terminal => {
                let (holds, entry) = (self.terminal.downgrade(), self.terminal.downgrade());
                crate::panes::view_region(
                    move |window, cx| {
                        holds
                            .upgrade()
                            .is_some_and(|terminal| terminal.read(cx).is_focused(window))
                    },
                    move |window, cx| {
                        if let Some(terminal) = entry.upgrade() {
                            terminal.read(cx).focus(window);
                        }
                    },
                    crate::panes::Kind::Plain,
                    theme.accent,
                    div().size_full().child(self.terminal.clone()),
                )
                .into_any_element()
            }
        };
        div()
            .relative()
            .flex_shrink()
            .min_h_0()
            .h(height)
            .overflow_hidden()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .border_t_1()
            .border_color(theme.line)
            .child(crate::dropdown::measure(self.panel.bounds.clone()))
            .child(edge)
            .child(header)
            .child(div().flex_1().min_h_0().overflow_hidden().child(body))
    }

    /// One tab label of the panel. The shown tab has an underline.
    fn panel_tab_button(
        &self,
        tab: PanelTab,
        label: String,
        theme: Theme,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let active = self.panel.tab == tab;
        let id = match tab {
            PanelTab::Problems => "editor-panel-problems",
            PanelTab::Terminal => "editor-panel-terminal",
        };
        div()
            .id(id)
            .h_full()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(if active { theme.text } else { theme.muted })
            .when(active, |label| {
                label.border_b_1().border_color(theme.accent)
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                    this.show_panel(tab, window, cx)
                }),
            )
            .child(label)
            .into_any_element()
    }
}
