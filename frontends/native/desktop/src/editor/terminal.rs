//! A terminal: one shell on the runtime, shown in the editor's bottom panel and in the chat's right
//! sidebar. The protocol is `kanto_frontend_shared::terminal`. This module sends the requests a session
//! hands out, maps key presses to the bytes a shell reads, sizes the grid to the screen, and draws the
//! rows with their colours. While the terminal runs, a short tick asks the session for its next step.

use super::language;
use super::text_area::{column_width, FONT_SIZE, LINE_HEIGHT};
use crate::{
    motion, net,
    session::Session,
    theme::{px, Theme},
};
use gpui::{
    canvas, div, fill, font, point, prelude::*, rgb, size, AnyElement, Bounds, ClickEvent,
    ClipboardItem, Context, FocusHandle, Font, FontStyle, FontWeight, Hsla, KeyDownEvent,
    Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollWheelEvent, TextRun, UnderlineStyle, Window,
};
use kanto_client::terminal::execute;
use kanto_contracts::projects::terminal::{
    TerminalAction, TerminalCell, TerminalColor, TerminalCommand, TerminalPhase, TerminalRow,
    TerminalScope, TerminalScreen, TerminalSize,
};
use kanto_frontend_shared::{
    conversations::chips::ChipKind,
    terminal::{
        encode_key, fit_size, valid_paste, Call, Key, KeyName, NotSent, Outcome, TerminalReply,
        TerminalRequest, TerminalSession,
    },
};
use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

/// How often the view asks the runtime for the terminal's next step while the shell runs.
const TICK: Duration = Duration::from_millis(150);
const STOP_WAIT: Duration = Duration::from_secs(60);
const START_FAILED: &str = "Couldn't start the terminal.";
const INPUT_REFUSED: &str = "Couldn't send to the terminal.";
const STOP_FAILED: &str = "Couldn't stop the terminal.";

/// The grid asked for before the screen has been measured.
fn fallback_size() -> TerminalSize {
    fit_size(24, 80)
}

/// One terminal view. The editor's panel and the chat's sidebar each own one.
pub struct TerminalView {
    session: Session,
    project: String,
    /// The chat the shell runs in. A shell needs a chat whose project is `project`.
    chat: Option<i64>,
    /// What the view says when it has no chat to run in.
    no_chat: &'static str,
    /// Names this view's operations to the runtime.
    owner: String,
    /// The protocol state, once the user has started a shell.
    state: Option<TerminalSession>,
    /// What the view has to say: a refusal, or a call that failed.
    /// Whether a tick loop is running. At most one is.
    ticking: bool,
    closing: bool,
    close_blocked: bool,
    /// Keyboard focus, while the screen is shown.
    focus: FocusHandle,
    restart_focus: FocusHandle,
    /// The grid the screen was last measured at. The next request asks the shell for it.
    grid: Rc<Cell<Option<TerminalSize>>>,
    geometry: Rc<Cell<Option<(Bounds<Pixels>, Pixels, Pixels)>>>,
    selection: Option<ScreenSelection>,
    dragging: bool,
    retrying: bool,
    starting: bool,
    start_failed: bool,
}

impl TerminalView {
    pub fn new(
        session: Session,
        project: String,
        chat: Option<i64>,
        no_chat: &'static str,
        cx: &mut Context<Self>,
    ) -> Self {
        Self {
            session,
            project,
            chat,
            no_chat,
            owner: language::new_epoch(),
            state: None,
            ticking: false,
            closing: false,
            close_blocked: false,
            focus: cx.focus_handle(),
            restart_focus: cx.focus_handle(),
            grid: Rc::new(Cell::new(None)),
            geometry: Rc::new(Cell::new(None)),
            selection: None,
            dragging: false,
            retrying: false,
            starting: false,
            start_failed: false,
        }
    }

    /// The screen takes the keyboard. A view with a chat starts its shell as it is shown.
    pub(crate) fn focus(&self, window: &mut Window) {
        if self.state.is_some() || self.chat.is_some() {
            window.focus(&self.focus);
        }
    }

    pub(super) fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window) || self.restart_focus.is_focused(window)
    }

    fn painted_screen(&self) -> Option<&TerminalScreen> {
        self.state.as_ref()?.snapshot()?.screen.as_ref()
    }

    pub(crate) fn selection_for_chat(&self, window: &Window) -> Option<ChipKind> {
        if !self.focus.is_focused(window) {
            return None;
        }
        terminal_chip(self.painted_screen()?, self.selection?)
    }

    fn cell_at(&self, position: Point<Pixels>) -> Option<(usize, usize)> {
        let (bounds, width, height) = self.geometry.get()?;
        let screen = self.painted_screen()?;
        let row = ((f32::from(position.y - bounds.top()) / f32::from(height)).floor() as usize)
            .min(screen.rows.len().checked_sub(1)?);
        let col = ((f32::from(position.x - bounds.left()) / f32::from(width)).floor() as usize)
            .min(screen.rows[row].cells.len().checked_sub(1)?);
        Some((row, col))
    }

    fn extend_selection(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.dragging {
            return;
        }
        if let (Some(head), Some(selection)) = (self.cell_at(position), &mut self.selection) {
            if selection.head != head {
                selection.head = head;
                cx.notify();
            }
        }
    }

    fn release_selection(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragging {
            self.extend_selection(event.position, cx);
            self.dragging = false;
            cx.notify();
        }
    }

    fn screen_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let modifiers = key.modifiers;
        if key.key == "c"
            && modifiers.control
            && modifiers.shift
            && !modifiers.alt
            && !modifiers.platform
        {
            if let Some((screen, selection)) = self.painted_screen().zip(self.selection) {
                let text = selection.text(screen);
                if !text.is_empty() {
                    cx.write_to_clipboard(ClipboardItem::new_string(text));
                }
            }
            cx.stop_propagation();
            return;
        }
        if self.selection.take().is_some() {
            self.dragging = false;
            cx.notify();
        }
        if (self.state.as_ref().is_some_and(can_restart) || self.can_retry())
            && key.key == "tab"
            && !key.modifiers.control
            && !key.modifiers.alt
            && !key.modifiers.platform
        {
            window.focus(&self.restart_focus);
            cx.notify();
            cx.stop_propagation();
        } else {
            self.key(key, cx);
        }
    }

    /// The grid the next request asks for: the measured screen, or the fallback before it is known.
    fn grid_size(&self) -> TerminalSize {
        self.grid.get().unwrap_or_else(fallback_size)
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        if self.state.as_ref().is_some_and(can_restart) {
            self.start(cx);
        }
    }

    /// Starts a shell in the chat's project.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.closing || self.state.as_ref().is_some_and(|state| !can_restart(state)) {
            return;
        }
        let Some(chat) = self.chat else {
            crate::toast::show(self.no_chat, cx);
            return;
        };
        self.selection = None;
        self.dragging = false;
        let scope = TerminalScope {
            runtime_id: self.session.runtime_id.clone(),
            project_directory_id: self.project.clone(),
            chat_id: chat,
        };
        let mut session = TerminalSession::new(scope);
        self.starting = true;
        self.start_failed = false;
        self.retrying = false;
        match session.start(&format!("desktop-{}", self.owner), self.grid_size()) {
            Ok(request) => {
                self.state = Some(session);
                self.close_blocked = false;
                self.send(request, cx);
                self.keep_ticking(cx);
            }
            Err(_) => self.fail_start(cx),
        }
        cx.notify();
    }

    pub(crate) fn stopped(&self) -> bool {
        self.state.as_ref().is_none_or(|state| {
            state.unavailable()
                || (state.pending().is_none()
                    && state
                        .snapshot()
                        .is_none_or(|snapshot| snapshot.status.cleanup_confirmed))
        })
    }

    pub(crate) fn closing(&self) -> bool {
        self.closing
    }

    /// Wait for the current command, then close even if the editor or sidebar goes away.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if self.closing || self.stopped() {
            return;
        }
        self.closing = true;
        self.close_blocked = false;
        cx.notify();

        let terminal = cx.entity();
        let connection = self.session.connection.clone();
        cx.spawn(async move |this, cx| {
            let _terminal = terminal;
            let deadline = Instant::now() + STOP_WAIT;
            let mut close_sent = false;
            loop {
                let next = this.update(cx, |view, cx| {
                    let stopped = view.stopped();
                    if !stopped && Instant::now() >= deadline {
                        crate::toast::show(STOP_FAILED, cx);
                        view.close_blocked = true;
                    }
                    if stopped || view.close_blocked {
                        view.closing = false;
                        cx.notify();
                        return None;
                    }
                    let state = view.state.as_mut()?;
                    let request = next_stop_request(state, &mut close_sent);
                    let connection = connection.clone();
                    Some(request.map(|request| {
                        net::spawn(cx, async move { execute(&connection, request).await })
                    }))
                });
                let Ok(Some(next)) = next else { return };
                let wait = if let Some(job) = next {
                    let reply = job.await;
                    let wait = if reply.result.is_err() {
                        Duration::from_secs(1)
                    } else {
                        TICK
                    };
                    match this.update(cx, |view, cx| {
                        view.replied(Ok(reply), cx);
                        view.stopped() || view.close_blocked
                    }) {
                        Ok(true) => continue,
                        Ok(false) => {}
                        Err(_) => return,
                    }
                    wait
                } else {
                    TICK
                };
                cx.background_executor().timer(wait).await;
            }
        })
        .detach();
    }

    fn can_retry(&self) -> bool {
        !self.retrying
            && self.state.as_ref().is_some_and(|state| {
                state.uncertain() && !state.unavailable() && !state.checking_cleanup()
            })
    }

    fn restart_or_retry(&mut self, cx: &mut Context<Self>) {
        if self.can_retry() {
            self.retry_pending(cx);
        } else if self.state.is_none() {
            self.start(cx);
        } else {
            self.restart(cx);
        }
    }

    fn retry_pending(&mut self, cx: &mut Context<Self>) {
        if !self.can_retry() {
            return;
        }
        if let Some(request) = self.state.as_mut().and_then(TerminalSession::retry) {
            self.retrying = true;
            self.send(request, cx);
            self.keep_ticking(cx);
            cx.notify();
        }
    }

    fn scroll(&mut self, event: &ScrollWheelEvent, cx: &mut Context<Self>) {
        let Some(state) = self.state.as_mut().filter(|state| !state.unavailable()) else {
            return;
        };
        let Some(screen) = state
            .snapshot()
            .and_then(|snapshot| snapshot.screen.as_ref())
        else {
            return;
        };
        let Some((_, _, height)) = self.geometry.get() else {
            return;
        };
        let delta = f32::from(event.delta.pixel_delta(height).y) / f32::from(height);
        if delta == 0. {
            return;
        }
        let lines = delta.signum() * delta.abs().ceil();
        let offset = state
            .scrollback()
            .saturating_add_signed(lines as isize)
            .min(screen.scrollback_available);
        if offset != state.scrollback() {
            state.set_scrollback(offset);
            self.selection = None;
            self.dragging = false;
            self.keep_ticking(cx);
            cx.notify();
        }
        cx.stop_propagation();
    }

    /// Runs one request of the session and hands its reply back to the session.
    fn send(&self, request: TerminalRequest, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move { Ok::<TerminalReply, String>(execute(&connection, request).await) },
            |view, reply, cx| view.replied(reply, cx),
        );
    }

    fn replied(&mut self, reply: Result<TerminalReply, String>, cx: &mut Context<Self>) {
        let selected_text = |view: &Self| {
            let screen = view.painted_screen()?;
            Some((screen.size, view.selection?.text(screen)))
        };
        let before = selected_text(self);
        match reply {
            Ok(reply) => {
                if let Some(state) = self.state.as_mut() {
                    let start = matches!(&reply.request.call, Call::Start(_));
                    let input = matches!(
                        &reply.request.call,
                        Call::Command(TerminalCommand {
                            action: TerminalAction::Input { .. },
                            ..
                        })
                    );
                    let close = matches!(
                        &reply.request.call,
                        Call::Command(TerminalCommand {
                            action: TerminalAction::Close,
                            ..
                        })
                    );
                    let read = matches!(&reply.request.call, Call::Read(_));
                    let refused = reply.result.as_ref().is_err_and(|failure| failure.definite);
                    let outcome = state.apply(reply);
                    if outcome.is_some() && !read {
                        self.retrying = false;
                    }
                    match outcome {
                        Some(Outcome::Failed { kept, .. })
                            if self.closing && refused && (kept || close || read) =>
                        {
                            // A refusal does not settle an earlier ambiguous request.
                            // Keep it for the user's next attempt, not a background loop.
                            crate::toast::show(STOP_FAILED, cx);
                            self.close_blocked = true;
                        }
                        Some(Outcome::Failed { .. }) if close => {
                            crate::toast::show(STOP_FAILED, cx);
                        }
                        Some(Outcome::Failed { .. }) if read => {
                            // A finished shell reads only on demand. Leave its current
                            // viewport in place if that read failed.
                            let settled = state
                                .snapshot()
                                .filter(|snapshot| snapshot.status.cleanup_confirmed);
                            if let Some(snapshot) = settled {
                                let offset = snapshot.screen.as_ref().map_or(0, |s| s.scrollback);
                                state.set_scrollback(offset);
                            }
                        }
                        Some(Outcome::Failed { kept: false, .. }) if start => {
                            self.fail_start(cx);
                        }
                        Some(Outcome::Snapshot { unsent_input, .. }) => {
                            if unsent_input {
                                crate::toast::show("Queued input wasn't sent.", cx);
                            }
                            if let Some(screen) = state
                                .snapshot()
                                .and_then(|snapshot| snapshot.screen.as_ref())
                            {
                                let offset = state.scrollback().min(screen.scrollback_available);
                                state.set_scrollback(offset);
                            }
                            match state.snapshot().map(|snapshot| &snapshot.status.phase) {
                                Some(TerminalPhase::Failed) => {
                                    self.fail_start(cx);
                                }
                                Some(TerminalPhase::Starting) | None => {}
                                _ => self.starting = false,
                            }
                        }
                        Some(Outcome::Failed { kept: false, .. }) if input => {
                            crate::toast::show(INPUT_REFUSED, cx);
                        }
                        _ => {}
                    }
                }
            }
            Err(_) => {}
        }
        if before != selected_text(self) {
            self.selection = None;
            self.dragging = false;
        }
        cx.notify();
    }

    /// Keeps the tick loop running while the shell lives. The loop ends when the view is dropped, or
    /// when the shell has stopped.
    fn keep_ticking(&mut self, cx: &mut Context<Self>) {
        if self.ticking {
            return;
        }
        self.ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(TICK).await;
            let Ok(more) = this.update(cx, |view, cx| view.tick(cx)) else {
                break;
            };
            if !more {
                break;
            }
        })
        .detach();
    }

    /// One tick: asks the session for its next request and sends it. Returns whether the shell still
    /// needs ticks.
    fn tick(&mut self, cx: &mut Context<Self>) -> bool {
        if self.close_blocked {
            self.ticking = false;
            return false;
        }
        if self.closing {
            return true;
        }
        let grid = self.grid_size();
        let (request, live) = match self.state.as_mut() {
            Some(state) => {
                let request = next_request(state, grid);
                let live = !state.unavailable()
                    && (!state.uncertain() || self.retrying || state.checking_cleanup())
                    && (state.pending().is_some()
                        || state.snapshot().is_some_and(|snapshot| {
                            !snapshot.status.cleanup_confirmed
                                || snapshot
                                    .screen
                                    .as_ref()
                                    .is_some_and(|screen| screen.scrollback != state.scrollback())
                        }));
                (request, live)
            }
            None => (None, false),
        };
        if let Some(request) = request {
            self.send(request, cx);
        }
        if !live {
            self.ticking = false;
        }
        live
    }

    /// A key press on the screen: typed bytes for the shell, or a paste on Ctrl+Shift+V.
    fn key(&mut self, keystroke: &Keystroke, cx: &mut Context<Self>) {
        if self.closing || self.close_blocked {
            return;
        }
        let Some(state) = self.state.as_mut() else {
            return;
        };
        let outcome =
            if keystroke.modifiers.control && keystroke.modifiers.shift && keystroke.key == "v" {
                match cx.read_from_clipboard().and_then(|item| item.text()) {
                    Some(text) if valid_paste(&text) => Some(state.input(text, true)),
                    Some(_) => {
                        crate::toast::show(INPUT_REFUSED, cx);
                        None
                    }
                    None => None,
                }
            } else {
                let modes = state
                    .snapshot()
                    .and_then(|snapshot| snapshot.screen.as_ref())
                    .map(|screen| screen.modes)
                    .unwrap_or_default();
                key_of(keystroke)
                    .and_then(|key| encode_key(key, modes))
                    .map(|text| state.input(text, false))
            };
        match outcome {
            Some(Ok(request)) => {
                state.set_scrollback(0);
                if let Some(request) = request {
                    self.send(request, cx);
                }
            }
            Some(Err(_)) => crate::toast::show(INPUT_REFUSED, cx),
            None => {}
        }
        cx.notify();
    }

    /// A start that was still waiting failed: say so once, and offer Retry.
    fn fail_start(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.starting) {
            self.start_failed = true;
            crate::toast::show(START_FAILED, cx);
        }
    }

    fn status_line(&self) -> Option<String> {
        self.state.as_ref().and_then(status_detail)
    }

    /// The screen: the rows the runtime sent, the cursor on its cell while the shell runs, and the
    /// keys it takes while focused. A measured overlay sets the grid the shell is asked for.
    fn screen(
        &self,
        state: &TerminalSession,
        theme: Theme,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let base = font(theme.mono);
        let grid = self.grid.clone();
        let geometry = self.geometry.clone();
        let cell_width = column_width(window, &base, theme.text);
        let line_height = px(LINE_HEIGHT);
        let spans = self
            .selection
            .zip(self.painted_screen())
            .filter(|(selection, _)| selection.anchor != selection.head)
            .map(|(selection, screen)| {
                screen
                    .rows
                    .iter()
                    .enumerate()
                    .filter_map(|(index, row)| Some((index, selection.cols(index, row)?)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let measure = canvas(
            move |bounds, _, _| {
                geometry.set(Some((bounds, cell_width, line_height)));
                let char_width = f32::from(cell_width);
                let rows = (f32::from(bounds.size.height) / f32::from(line_height)).floor();
                let columns = (f32::from(bounds.size.width) / char_width).floor();
                if rows >= 2. && columns >= 2. {
                    grid.set(Some(fit_size(rows as u16, columns as u16)));
                }
                spans
                    .into_iter()
                    .map(|(row, cols)| {
                        fill(
                            Bounds::new(
                                bounds.origin
                                    + point(
                                        cell_width * cols.start as f32,
                                        line_height * row as f32,
                                    ),
                                size(cell_width * cols.len() as f32, line_height),
                            ),
                            Hsla {
                                a: 0.28,
                                ..theme.accent
                            },
                        )
                    })
                    .collect::<Vec<_>>()
            },
            |_, quads, window, _| {
                for quad in quads {
                    window.paint_quad(quad);
                }
            },
        )
        .absolute()
        .size_full();
        let mut lines = div().w_full().flex_none().flex().flex_col();
        if let Some(screen) = state
            .snapshot()
            .and_then(|snapshot| snapshot.screen.as_ref())
        {
            for (index, row) in screen.rows.iter().enumerate() {
                let cursor = (!state.unavailable()
                    && state.is_running()
                    && screen.cursor_visible
                    && index == usize::from(screen.cursor_row))
                .then_some(usize::from(screen.cursor_col));
                lines = lines.child(row_line(row, cursor, cell_width, line_height, theme, &base));
            }
        }
        div()
            .id("terminal-screen")
            .key_context("CodeTerminal")
            .track_focus(&self.focus)
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    window.focus(&this.focus);
                    this.selection = this.cell_at(event.position).map(|cell| ScreenSelection {
                        anchor: cell,
                        head: cell,
                    });
                    this.dragging = this.selection.is_some();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                this.extend_selection(event.position, cx);
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::release_selection))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_selection))
            .on_key_down(cx.listener(Self::screen_key))
            .on_scroll_wheel(
                cx.listener(|this, event: &ScrollWheelEvent, _, cx| this.scroll(event, cx)),
            )
            .child(lines)
            .child(measure)
            .when(
                self.chat.is_some() && !self.dragging && self.selection_for_chat(window).is_some(),
                |screen| {
                    screen.child(
                        div()
                            .absolute()
                            .top(px(4.))
                            .right(px(4.))
                            .child(crate::chat::surface_selection_pill(theme)),
                    )
                },
            )
            .into_any_element()
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let mut column = div()
            .size_full()
            .min_h_0()
            .flex()
            .flex_col()
            .gap(px(4.))
            .pt(px(8.))
            .px(px(8.))
            .text_size(px(FONT_SIZE))
            .text_color(theme.text);
        // The shell starts as soon as the view is shown. Without a chat that selects this
        // project there is nothing to start, so the reason is shown.
        if self.state.is_none() && !self.start_failed && !self.closing {
            if self.chat.is_some() {
                self.start(cx);
            } else {
                column = column.child(div().text_color(theme.muted).child(self.no_chat));
            }
        }
        if let Some(state) = &self.state {
            column = column.child(self.screen(state, theme, window, cx));
        }
        let settled = self.state.as_ref().is_some_and(can_restart);
        let uncertain = self
            .state
            .as_ref()
            .is_some_and(|state| state.uncertain() && !state.unavailable());
        let action = if settled {
            Some(("terminal-restart", "Restart"))
        } else if self.can_retry() || self.state.is_none() && self.start_failed {
            Some(("terminal-retry", "Retry"))
        } else {
            None
        };
        let detail = self.status_line();
        if detail.is_some() || action.is_some() || uncertain {
            column = column.child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    // Cancel the pane's 8px inset so the separator spans its full width.
                    .mx(px(-8.))
                    .px(px(16.))
                    .py(px(5.))
                    .min_h(px(27.))
                    .border_t_1()
                    .border_color(theme.line)
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .children(detail)
                    .when(uncertain, |row| {
                        if self.retrying {
                            row.child("Retrying…")
                        } else {
                            row.child("Terminal request not confirmed.")
                        }
                    })
                    .children(action.map(|(id, label)| {
                        motion::feedback(
                            div().id(id).track_focus(&self.restart_focus),
                            gpui::transparent_black(),
                            theme.hover,
                            theme.selected,
                            theme.motion,
                        )
                        .relative()
                        .rounded(px(4.))
                        .px(px(8.))
                        .py(px(4.))
                        .min_h(px(30.))
                        .cursor_pointer()
                        .child(label)
                        .when(self.restart_focus.is_focused(window), |button| {
                            button.child(
                                div()
                                    .absolute()
                                    .top(px(-4.))
                                    .bottom(px(-4.))
                                    .left(px(-4.))
                                    .right(px(-4.))
                                    .rounded(px(8.))
                                    .border_2()
                                    .border_color(theme.accent),
                            )
                        })
                        .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                            this.restart_or_retry(cx);
                            this.focus(window);
                        }))
                        .on_key_down(cx.listener(
                            |this, event: &KeyDownEvent, window, cx| {
                                if matches!(event.keystroke.key.as_str(), "enter" | "space") {
                                    cx.stop_propagation();
                                    this.restart_or_retry(cx);
                                    this.focus(window);
                                } else if event.keystroke.key == "tab" {
                                    cx.stop_propagation();
                                    this.focus(window);
                                    cx.notify();
                                }
                            },
                        ))
                    })),
            );
        }
        column
    }
}

#[derive(Clone, Copy)]
struct ScreenSelection {
    anchor: (usize, usize),
    head: (usize, usize),
}

impl ScreenSelection {
    fn cols(self, index: usize, row: &TerminalRow) -> Option<std::ops::Range<usize>> {
        let first = self.anchor.min(self.head);
        let last = self.anchor.max(self.head);
        if index < first.0 || index > last.0 {
            return None;
        }
        let mut start = if index == first.0 { first.1 } else { 0 };
        let mut end = if index == last.0 {
            last.1 + 1
        } else {
            row.cells.len()
        };
        if row.cells.get(start).is_some_and(|cell| cell.continuation) {
            start = start.saturating_sub(1);
        }
        if row.cells.get(end).is_some_and(|cell| cell.continuation) {
            end += 1;
        }
        Some(start.min(row.cells.len())..end.min(row.cells.len()))
    }

    fn text(self, screen: &TerminalScreen) -> String {
        if self.anchor == self.head {
            return String::new();
        }
        let first = self.anchor.min(self.head).0;
        let last = self.anchor.max(self.head).0;
        let mut text = String::new();
        for (index, row) in screen.rows.iter().enumerate().take(last + 1).skip(first) {
            let mut line = String::new();
            if let Some(mut cols) = self.cols(index, row) {
                if !row.wrapped {
                    let text_end = row
                        .cells
                        .iter()
                        .rposition(|cell| !cell.text.is_empty() || cell.continuation)
                        .map_or(0, |last| last + 1);
                    cols.end = cols.end.min(text_end).max(cols.start);
                }
                for cell in &row.cells[cols] {
                    if !cell.continuation {
                        line.push_str(if cell.text.is_empty() {
                            " "
                        } else {
                            &cell.text
                        });
                    }
                }
            }
            text.push_str(&line);
            if !row.wrapped && index != last {
                text.push('\n');
            }
        }
        text
    }
}

fn terminal_chip(screen: &TerminalScreen, selection: ScreenSelection) -> Option<ChipKind> {
    let text = selection.text(screen);
    if text.trim().is_empty() {
        return None;
    }
    Some(ChipKind::Terminal {
        source: None,
        text,
        note: String::new(),
    })
}

fn next_stop_request(state: &mut TerminalSession, sent: &mut bool) -> Option<TerminalRequest> {
    if state.uncertain() {
        state.retry()
    } else if *sent {
        state.read()
    } else {
        let close = state.close().ok();
        *sent = close.is_some();
        close
    }
}

fn next_request(state: &mut TerminalSession, size: TerminalSize) -> Option<TerminalRequest> {
    // Recover the screen first. A failed read must not replay any input.
    state.poll(size, state.observation_failed())
}

/// Only replace a shell that is gone or has confirmed cleanup.
fn can_restart(state: &TerminalSession) -> bool {
    state.unavailable()
        || (state.pending().is_none()
            && state
                .snapshot()
                .is_none_or(|snapshot| snapshot.status.cleanup_confirmed))
}

/// Only ended phases have a line.
fn status_detail(state: &TerminalSession) -> Option<String> {
    if state.unavailable() {
        return Some("Terminal ended".into());
    }
    let status = &state.snapshot()?.status;
    let label = match status.phase {
        TerminalPhase::Exited => {
            return Some(match status.exit_code {
                Some(code) => format!("Exited · exit {code}"),
                None => "Exited".into(),
            });
        }
        TerminalPhase::Closed => "Stopped",
        TerminalPhase::Failed => "Terminal failed",
        TerminalPhase::OutputLimit => "Output limit reached",
        TerminalPhase::TimedOut => "Time limit reached",
        TerminalPhase::Revoked => "Access was turned off",
        TerminalPhase::Starting
        | TerminalPhase::Running
        | TerminalPhase::Closing
        | TerminalPhase::Eof => {
            return None;
        }
    };
    Some(label.into())
}

/// What the view says when the session refuses a step.
fn refusal_text(refused: NotSent) -> &'static str {
    match refused {
        NotSent::Busy => "The terminal is busy. Try again in a moment.",
        NotSent::NotStarted => "The terminal has not started.",
        NotSent::Stopping => "The terminal is stopping.",
        NotSent::NotReady => "The terminal isn't ready; input wasn't sent.",
        NotSent::TooMuchInput => "Too much input at once; this wasn't sent.",
        NotSent::InvalidOwner => START_FAILED,
        NotSent::Unavailable => "The terminal is gone. Start a new one.",
    }
}

/// The terminal's view of a key press, or None for keys a terminal does not take.
fn key_of(keystroke: &Keystroke) -> Option<Key> {
    let name = match keystroke.key.as_str() {
        "enter" => KeyName::Enter,
        "tab" => KeyName::Tab,
        "backspace" => KeyName::Backspace,
        "escape" => KeyName::Escape,
        "up" => KeyName::Up,
        "down" => KeyName::Down,
        "left" => KeyName::Left,
        "right" => KeyName::Right,
        "home" => KeyName::Home,
        "end" => KeyName::End,
        "pageup" => KeyName::PageUp,
        "pagedown" => KeyName::PageDown,
        "insert" => KeyName::Insert,
        "delete" => KeyName::Delete,
        name => match name
            .strip_prefix('f')
            .and_then(|digits| digits.parse::<u8>().ok())
            .filter(|number| (1..=12).contains(number))
        {
            Some(number) => KeyName::Function(number),
            None => {
                // Any other key is the character it types, or the letter it is named by.
                let text = keystroke.key_char.as_deref().unwrap_or(name);
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(character), None) => KeyName::Char(character),
                    _ => return None,
                }
            }
        },
    };
    Some(Key {
        name,
        ctrl: keystroke.modifiers.control,
        alt: keystroke.modifiers.alt,
        shift: keystroke.modifiers.shift,
        keypad: false,
    })
}

/// How one cell is drawn: its colours, and whether it is bold, italic or underlined.
#[derive(Clone, Copy, PartialEq)]
struct Look {
    fg: Hsla,
    bg: Option<Hsla>,
    bold: bool,
    italic: bool,
    underline: bool,
}

/// The colour of a cell's foreground or background. None is the default colour, which the screen
/// draws in the theme's own colours.
fn colour(colour: TerminalColor) -> Option<Hsla> {
    match colour {
        TerminalColor::Default => None,
        TerminalColor::Indexed { index } => Some(palette(index)),
        TerminalColor::Rgb { r, g, b } => {
            Some(rgb(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b)).into())
        }
    }
}

/// The xterm palette: the sixteen basic colours, a six-level colour cube, and a grey ramp.
fn palette(index: u8) -> Hsla {
    const BASIC: [u32; 16] = [
        0x000000, 0xcd0000, 0x00cd00, 0xcdcd00, 0x0000ee, 0xcd00cd, 0x00cdcd, 0xe5e5e5, 0x7f7f7f,
        0xff0000, 0x00ff00, 0xffff00, 0x5c5cff, 0xff00ff, 0x00ffff, 0xffffff,
    ];
    let value = match index {
        0..=15 => BASIC[usize::from(index)],
        16..=231 => {
            let cube = u32::from(index - 16);
            let level = |step: u32| if step == 0 { 0 } else { 55 + 40 * step };
            (level(cube / 36) << 16) | (level(cube / 6 % 6) << 8) | level(cube % 6)
        }
        232..=255 => {
            let grey = 8 + 10 * u32::from(index - 232);
            (grey << 16) | (grey << 8) | grey
        }
    };
    rgb(value).into()
}

/// The look of a cell. The cursor cell swaps its colours, as a hardware cursor block does. An
/// inverse cell does too, and inverse with the cursor on it swaps back.
fn look_of(cell: &TerminalCell, cursor: bool, theme: Theme) -> Look {
    let mut fg = colour(cell.foreground).unwrap_or(theme.text);
    let mut bg = colour(cell.background);
    if cell.inverse != cursor {
        let swapped = bg.unwrap_or(theme.bg);
        bg = Some(fg);
        fg = swapped;
    }
    if cell.dim {
        fg.a *= 0.6;
    }
    Look {
        fg,
        bg,
        bold: cell.bold,
        italic: cell.italic,
        underline: cell.underline,
    }
}

/// Paint backgrounds by cell and place wide glyphs separately so their font advance does not
/// move the following columns.
fn row_line(
    row: &TerminalRow,
    cursor: Option<usize>,
    cell_width: Pixels,
    line_height: Pixels,
    theme: Theme,
    base: &Font,
) -> AnyElement {
    let end = row
        .cells
        .iter()
        .rposition(|cell| {
            !cell.text.is_empty()
                || cell.background != TerminalColor::Default
                || cell.inverse
                || cell.underline
        })
        .into_iter()
        .chain(cursor)
        .max()
        .map_or(0, |last| last + 1);
    if end == 0 {
        return div().flex_none().h(line_height).into_any_element();
    }
    let mut backgrounds: Vec<(Hsla, std::ops::Range<usize>)> = Vec::new();
    let mut segments = Vec::new();
    let mut column = 0;
    let mut text = String::new();
    let mut runs: Vec<(Look, usize)> = Vec::new();
    for (index, cell) in row.cells.iter().take(end).enumerate() {
        let look = look_of(cell, cursor == Some(index), theme);
        if let Some(bg) = look.bg {
            match backgrounds.last_mut() {
                Some((color, span)) if *color == bg && span.end == index => span.end += 1,
                _ => backgrounds.push((bg, index..index + 1)),
            }
        }
        if cell.continuation {
            if !text.is_empty() {
                segments.push((column, std::mem::take(&mut text), std::mem::take(&mut runs)));
            }
            continue;
        }
        let separate = cell.wide || !cell.text.is_ascii();
        if separate && !text.is_empty() {
            segments.push((column, std::mem::take(&mut text), std::mem::take(&mut runs)));
        }
        if text.is_empty() {
            column = index;
        }
        let contents = if cell.text.is_empty() {
            " "
        } else {
            &cell.text
        };
        text.push_str(contents);
        match runs.last_mut() {
            Some((last, len)) if *last == look => *len += contents.len(),
            _ => runs.push((look, contents.len())),
        }
        if separate {
            segments.push((column, std::mem::take(&mut text), std::mem::take(&mut runs)));
        }
    }
    if !text.is_empty() {
        segments.push((column, text, runs));
    }
    let base = base.clone();
    let font_size = px(FONT_SIZE);
    canvas(
        move |bounds, window, _| {
            let origin = |col| bounds.origin + point(cell_width * col as f32, px(0.));
            let backgrounds = backgrounds
                .into_iter()
                .map(|(color, span)| {
                    fill(
                        Bounds::new(
                            origin(span.start),
                            size(cell_width * span.len() as f32, line_height),
                        ),
                        color,
                    )
                })
                .collect::<Vec<_>>();
            let lines = segments
                .into_iter()
                .map(|(column, text, runs)| {
                    let runs = runs
                        .into_iter()
                        .map(|(look, len)| {
                            let mut font = base.clone();
                            if look.bold {
                                font.weight = FontWeight::BOLD;
                            }
                            if look.italic {
                                font.style = FontStyle::Italic;
                            }
                            TextRun {
                                len,
                                font,
                                color: look.fg,
                                background_color: None,
                                underline: look.underline.then(|| UnderlineStyle {
                                    thickness: px(1.),
                                    color: Some(look.fg),
                                    wavy: false,
                                }),
                                strikethrough: None,
                            }
                        })
                        .collect::<Vec<_>>();
                    let line = window
                        .text_system()
                        .shape_line(text.into(), font_size, &runs, None);
                    (origin(column), line)
                })
                .collect::<Vec<_>>();
            (backgrounds, lines)
        },
        move |_, (backgrounds, lines), window, cx| {
            for background in backgrounds {
                window.paint_quad(background);
            }
            for (origin, line) in lines {
                line.paint(origin, line_height, window, cx).ok();
            }
        },
    )
    .flex_none()
    .h(line_height)
    .w_full()
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_chip_joins_wrapped_rows_and_keeps_real_line_breaks() {
        let row = |text: &str, wrapped| TerminalRow {
            cells: text
                .chars()
                .map(|c| TerminalCell {
                    text: c.to_string(),
                    wide: false,
                    continuation: false,
                    foreground: TerminalColor::Default,
                    background: TerminalColor::Default,
                    bold: false,
                    dim: false,
                    italic: false,
                    underline: false,
                    inverse: false,
                })
                .collect(),
            wrapped,
        };
        let screen = TerminalScreen {
            size: fit_size(3, 5),
            rows: vec![row("xhell", true), row("o", false), row("bye !", false)],
            cursor_row: 0,
            cursor_col: 0,
            cursor_visible: false,
            scrollback: 0,
            scrollback_available: 0,
            modes: Default::default(),
        };
        let selection = ScreenSelection {
            anchor: (2, 2),
            head: (0, 1),
        };
        let chip = terminal_chip(&screen, selection).unwrap();
        assert_eq!(chip.label(), "Terminal · 2 lines");
        assert!(matches!(chip, ChipKind::Terminal { text, .. } if text == "hello\nbye"));
    }

    fn key(source: &str) -> Option<Key> {
        key_of(&Keystroke::parse(source).unwrap())
    }

    fn started(
        phase: kanto_contracts::projects::terminal::TerminalPhase,
        detail: Option<&str>,
        exit_code: Option<u32>,
    ) -> TerminalSession {
        use kanto_contracts::projects::terminal::*;
        let scope = TerminalScope {
            runtime_id: "runtime".into(),
            project_directory_id: "project".into(),
            chat_id: 1,
        };
        let mut state = TerminalSession::new(scope.clone());
        let request = state.start("desktop-test", fallback_size()).unwrap();
        state.apply(TerminalReply {
            request,
            result: Ok(TerminalSnapshot {
                scope,
                session_id: "shell".into(),
                revision: 1,
                next_sequence: 1,
                status: TerminalStatus {
                    phase: phase.clone(),
                    detail: detail.map(str::to_owned),
                    exit_code,
                    signal: None,
                    cleanup_confirmed: !matches!(
                        phase,
                        TerminalPhase::Starting
                            | TerminalPhase::Running
                            | TerminalPhase::Closing
                            | TerminalPhase::Eof
                            | TerminalPhase::Failed
                    ),
                    output_bytes: 0,
                },
                screen: None,
            }),
        });
        state
    }

    #[test]
    fn stop_waits_for_the_command_slot() {
        let mut state = started(TerminalPhase::Running, None, None);
        let resize = state
            .command(TerminalAction::Resize {
                size: fit_size(24, 100),
            })
            .unwrap();
        let mut sent = false;
        assert!(next_stop_request(&mut state, &mut sent).is_none());
        assert!(!sent);

        let mut snapshot = state.snapshot().unwrap().clone();
        snapshot.revision += 1;
        snapshot.next_sequence += 1;
        state.apply(TerminalReply {
            request: resize,
            result: Ok(snapshot),
        });
        let close = next_stop_request(&mut state, &mut sent).unwrap();
        assert!(matches!(
            close.call,
            Call::Command(TerminalCommand {
                action: TerminalAction::Close,
                ..
            })
        ));
        assert!(sent);
    }

    fn with_view(
        cx: &mut gpui::TestAppContext,
        test: impl FnOnce(&mut TerminalView, &mut Context<TerminalView>),
    ) {
        cx.update(crate::toast::install);
        cx.new(|cx| {
            TerminalView::new(
                Session {
                    machine: None,
                    runtime_id: "runtime".into(),
                    connection: kanto_client::http::HttpConnection::new(
                        "http://localhost:9",
                        "test-token",
                    )
                    .unwrap()
                    .into(),
                },
                "project".into(),
                Some(1),
                "",
                cx,
            )
        })
        .update(cx, test);
    }

    #[gpui::test]
    fn closing_keeps_the_terminal_alive_after_its_owner_is_dropped(cx: &mut gpui::TestAppContext) {
        let mut terminal = None;
        with_view(cx, |view, cx| {
            let mut state = started(TerminalPhase::Running, None, None);
            assert!(state.input("x".into(), false).unwrap().is_some());
            view.state = Some(state);
            terminal = Some(cx.entity().downgrade());
            view.stop(cx);
        });
        assert!(terminal.unwrap().upgrade().is_some());
    }

    #[gpui::test]
    fn failed_poll_keeps_the_last_snapshot_and_retries_the_read_not_input(
        cx: &mut gpui::TestAppContext,
    ) {
        with_view(cx, |view, cx| {
            use kanto_contracts::projects::terminal::TerminalScreen;
            let mut state = started(TerminalPhase::Running, None, None);
            let mut before = state.snapshot().unwrap().clone();
            let cell = TerminalCell {
                text: "$".into(),
                wide: false,
                continuation: false,
                foreground: TerminalColor::Default,
                background: TerminalColor::Default,
                bold: false,
                dim: false,
                italic: false,
                underline: false,
                inverse: false,
            };
            before.screen = Some(TerminalScreen {
                size: fit_size(2, 2),
                rows: vec![
                    TerminalRow {
                        cells: vec![cell; 2],
                        wrapped: false
                    };
                    2
                ],
                cursor_row: 0,
                cursor_col: 0,
                cursor_visible: true,
                scrollback: 0,
                scrollback_available: 0,
                modes: Default::default(),
            });
            let request = state.read().unwrap();
            assert!(matches!(
                state.apply(TerminalReply {
                    request,
                    result: Ok(before.clone())
                }),
                Some(Outcome::Snapshot { .. })
            ));
            let request = state.read().unwrap();
            state.queue_text("next input");
            view.state = Some(state);
            let call = request.call.clone();

            view.replied(
                Ok(TerminalReply {
                    request,
                    result: Err(kanto_frontend_shared::terminal::TerminalFailure {
                        message: "private detail".into(),
                        definite: false,
                        missing: false,
                        not_running: false,
                    }),
                }),
                cx,
            );
            assert!(crate::toast::shown(cx).is_none());
            assert!(view.status_line().is_none());
            let state = view.state.as_mut().unwrap();
            assert_eq!(state.snapshot(), Some(&before));
            assert!(next_request(state, fallback_size()).unwrap().call == call);
            assert_eq!(state.queued_items(), 1);
        });
    }

    #[gpui::test]
    fn a_runtime_start_failure_is_visible_without_a_transport_error(cx: &mut gpui::TestAppContext) {
        with_view(cx, |view, cx| {
            let failed = started(TerminalPhase::Failed, Some("private detail"), None);
            let mut state = TerminalSession::new(failed.scope().clone());
            let request = state.start("desktop-test", fallback_size()).unwrap();
            view.state = Some(state);
            view.starting = true;

            view.replied(
                Ok(TerminalReply {
                    request,
                    result: Ok(failed.snapshot().unwrap().clone()),
                }),
                cx,
            );
            assert!(view.start_failed);
            assert_eq!(crate::toast::shown(cx).as_deref(), Some(START_FAILED));
        });
    }

    #[test]
    fn active_and_unknown_exit_phases_show_nothing_even_with_backend_details() {
        for phase in [
            TerminalPhase::Starting,
            TerminalPhase::Running,
            TerminalPhase::Closing,
            TerminalPhase::Eof,
        ] {
            assert_eq!(
                status_detail(&started(phase, Some("Internal detail"), None)),
                None
            );
        }
    }

    #[test]
    fn exited_shows_the_known_exit_code() {
        let state = started(TerminalPhase::Exited, Some("Internal detail"), Some(2));
        assert_eq!(status_detail(&state).as_deref(), Some("Exited · exit 2"));
    }

    #[test]
    fn ended_phases_show_only_plain_labels() {
        for (phase, label) in [
            (TerminalPhase::Exited, "Exited"),
            (TerminalPhase::Closed, "Stopped"),
            (TerminalPhase::OutputLimit, "Output limit reached"),
            (TerminalPhase::TimedOut, "Time limit reached"),
            (TerminalPhase::Revoked, "Access was turned off"),
        ] {
            assert_eq!(
                status_detail(&started(phase, Some("Internal detail"), None)).as_deref(),
                Some(label)
            );
        }
    }

    #[test]
    fn failed_shell_keeps_raw_backend_details_off_screen() {
        let state = started(
            TerminalPhase::Failed,
            Some("error: /private/shell id=123"),
            None,
        );
        assert_eq!(status_detail(&state).as_deref(), Some("Terminal failed"));
    }

    #[test]
    fn failed_shell_can_restart_only_after_confirmed_cleanup() {
        let mut state = started(TerminalPhase::Failed, None, None);
        assert!(!state.snapshot().unwrap().status.cleanup_confirmed);
        assert!(!can_restart(&state));
        let request = state.read().unwrap();
        let mut snapshot = state.snapshot().unwrap().clone();
        snapshot.revision += 1;
        snapshot.status.cleanup_confirmed = true;
        state.apply(TerminalReply {
            request,
            result: Ok(snapshot),
        });
        assert!(can_restart(&state));
    }

    #[test]
    fn running_then_closed_without_cleanup_cannot_restart() {
        let mut state = started(TerminalPhase::Running, None, None);
        let request = state.close().unwrap();
        let mut snapshot = state.snapshot().unwrap().clone();
        snapshot.revision += 1;
        snapshot.next_sequence += 1;
        snapshot.status.phase = TerminalPhase::Closed;
        state.apply(TerminalReply {
            request,
            result: Ok(snapshot),
        });
        assert!(!can_restart(&state));
    }

    #[gpui::test]
    fn restart_starts_a_fresh_shell_in_the_same_view(cx: &mut gpui::TestAppContext) {
        use kanto_client::http::HttpConnection;
        use kanto_frontend_shared::terminal::Call;
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(net::Runtime(RUNTIME.handle().clone())));
        let view = cx.new(|cx| {
            TerminalView::new(
                Session {
                    machine: None,
                    runtime_id: "runtime".into(),
                    connection: HttpConnection::new("http://localhost:9", "test-token")
                        .unwrap()
                        .into(),
                },
                "project".into(),
                Some(1),
                "",
                cx,
            )
        });
        view.update(cx, |view, cx| {
            let mut failed = started(TerminalPhase::Failed, None, None);
            let close = failed.close().unwrap();
            view.state = Some(failed);
            view.close_blocked = true;
            view.restart(cx);
            assert!(view.state.as_ref().unwrap().pending() == Some(&close.call));
            assert!(view.close_blocked);

            view.replied(
                Ok(TerminalReply {
                    request: close,
                    result: Err(kanto_frontend_shared::terminal::TerminalFailure {
                        message: "refused".into(),
                        definite: true,
                        missing: false,
                        not_running: false,
                    }),
                }),
                cx,
            );
            view.restart(cx);
            assert!(
                view.close_blocked,
                "a refused close does not confirm cleanup"
            );

            let state = view.state.as_mut().unwrap();
            let read = state.read().unwrap();
            let mut snapshot = state.snapshot().unwrap().clone();
            snapshot.revision += 1;
            snapshot.status.cleanup_confirmed = true;
            view.replied(
                Ok(TerminalReply {
                    request: read,
                    result: Ok(snapshot),
                }),
                cx,
            );
            view.restart(cx);
            assert!(!view.close_blocked);
            let Call::Start(first) = view.state.as_ref().unwrap().pending().unwrap().clone() else {
                panic!()
            };
            view.state = Some(started(TerminalPhase::Exited, None, Some(0)));
            view.restart(cx);
            let Call::Start(second) = view.state.as_ref().unwrap().pending().unwrap() else {
                panic!()
            };
            assert_eq!(first.scope, second.scope);
            assert_ne!(first.operation_id, second.operation_id);
            assert!(view.state.as_ref().unwrap().snapshot().is_none());
        });
    }

    #[gpui::test]
    fn a_view_with_a_chat_starts_its_shell_when_shown(cx: &mut gpui::TestAppContext) {
        use kanto_client::http::HttpConnection;
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(net::Runtime(RUNTIME.handle().clone())));
        let (view, cx) = cx.add_window_view(|_, cx| {
            TerminalView::new(
                Session {
                    machine: None,
                    runtime_id: "runtime".into(),
                    connection: HttpConnection::new("http://localhost:9", "test-token")
                        .unwrap()
                        .into(),
                },
                "project".into(),
                Some(1),
                "",
                cx,
            )
        });
        cx.run_until_parked();
        view.update_in(cx, |view, window, _| {
            assert!(view.state.is_some(), "the shell starts without a click");
            view.focus(window);
            assert!(view.focus.is_focused(window));
        });
    }

    #[gpui::test]
    fn tab_reaches_restart_and_shift_tab_returns_to_the_screen(cx: &mut gpui::TestAppContext) {
        use kanto_client::http::HttpConnection;
        let (view, cx) = cx.add_window_view(|_, cx| {
            TerminalView::new(
                Session {
                    machine: None,
                    runtime_id: "runtime".into(),
                    connection: HttpConnection::new("http://localhost:9", "test-token")
                        .unwrap()
                        .into(),
                },
                "project".into(),
                None,
                "",
                cx,
            )
        });
        view.update_in(cx, |view, window, _| {
            view.state = Some(started(TerminalPhase::Exited, None, Some(0)));
            view.focus(window);
        });
        cx.simulate_keystrokes("tab");
        view.update_in(cx, |view, window, _| {
            assert!(view.restart_focus.is_focused(window))
        });
        cx.simulate_keystrokes("shift-tab");
        view.update_in(cx, |view, window, _| assert!(view.focus.is_focused(window)));
    }

    #[test]
    fn pwd_and_enter_reach_the_terminal_request_without_losing_queued_keys() {
        use kanto_contracts::projects::terminal::{TerminalAction, TerminalPhase};
        use kanto_frontend_shared::terminal::Call;
        let mut state = started(TerminalPhase::Running, None, None);
        let mut first = None;
        for source in ["p", "w", "d", "enter"] {
            let text = encode_key(key(source).unwrap(), Default::default()).unwrap();
            if let Some(request) = state.input(text, false).unwrap() {
                first = Some(request);
            }
        }
        let first = first.unwrap();
        assert!(
            matches!(&first.call, Call::Command(command) if command.action == TerminalAction::Input { text: "p".into(), paste: false })
        );
        let mut snapshot = state.snapshot().unwrap().clone();
        snapshot.revision += 1;
        snapshot.next_sequence += 1;
        state.apply(TerminalReply {
            request: first,
            result: Ok(snapshot),
        });
        let read = state.poll(fallback_size(), false).unwrap();
        assert!(matches!(&read.call, Call::Read(_)));
        let snapshot = state.snapshot().unwrap().clone();
        state.apply(TerminalReply {
            request: read,
            result: Ok(snapshot),
        });
        let next = state.poll(fallback_size(), false).unwrap();
        assert!(
            matches!(&next.call, Call::Command(command) if command.action == TerminalAction::Input { text: "wd\r".into(), paste: false })
        );
    }

    #[test]
    fn named_and_function_keys_map_to_the_terminal_keys() {
        assert_eq!(key("enter").map(|key| key.name), Some(KeyName::Enter));
        assert_eq!(key("pageup").map(|key| key.name), Some(KeyName::PageUp));
        assert_eq!(key("f5").map(|key| key.name), Some(KeyName::Function(5)));
        assert_eq!(key("f13"), None);
    }

    #[test]
    fn typed_characters_and_control_letters_keep_their_modifiers() {
        let typed = key("a").unwrap();
        assert_eq!(typed.name, KeyName::Char('a'));
        assert!(!typed.ctrl);
        let control = key("ctrl-c").unwrap();
        assert_eq!(control.name, KeyName::Char('c'));
        assert!(control.ctrl);
    }

    #[test]
    fn the_palette_covers_the_basic_cube_and_grey_ramp() {
        assert_eq!(palette(1), rgb(0xcd0000).into());
        assert_eq!(palette(16), rgb(0x000000).into());
        assert_eq!(palette(196), rgb(0xff0000).into());
        assert_eq!(palette(232), rgb(0x080808).into());
        assert_eq!(palette(255), rgb(0xeeeeee).into());
    }
}
