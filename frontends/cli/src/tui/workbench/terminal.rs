//! Terminal tabs in the workbench: the selected tab, its input and navigation modes, the prefix
//! chord, and the keys that drive it. What to send next and how each reply applies is the shared
//! protocol in `kanto_frontend_shared::terminal`; this file and its `render` child draw the tabs.
mod render;
#[cfg(test)]
mod tests;

use crate::tui::theme;
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers};
use kanto_client::connection::ClientError;
use kanto_contracts::projects::terminal::*;
use kanto_frontend_shared::terminal::{
    encode_key, fit_size, snapshot_answers, valid_paste, Call, Key, KeyName, NotSent, Outcome,
    TerminalSession,
};
pub(super) use kanto_frontend_shared::terminal::{TerminalReply, TerminalRequest};
use ratatui::{
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
    Frame,
};
use std::time::{Duration, Instant};
use unicode_width::UnicodeWidthStr;

pub(super) struct Terminals {
    scope: TerminalScope,
    tabs: Vec<TerminalTab>,
    selected: usize,
    acknowledgement: bool,
    forget_confirmation: bool,
    size: TerminalSize,
    viewport: Option<Rect>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ViewMode {
    Input,
    Navigation,
}
struct TerminalTab {
    session: TerminalSession,
    mode: ViewMode,
    column: usize,
    row: usize,
    prefix: bool,
    message: String,
    read_retry: Option<Instant>,
    resize_retry: Option<Instant>,
    stop_check: Option<StopCheck>,
    resize_retried: bool,
    details: bool,
    detail_scroll: u16,
}
struct StopCheck {
    close: TerminalRequest,
    read: TerminalRequest,
    due: Option<Instant>,
    delay: Duration,
}
impl StopCheck {
    fn new(close: TerminalRequest, command: &TerminalCommand, scrollback: usize) -> Self {
        let mut read = close.clone();
        read.call = Call::Read(ReadTerminal {
            scope: command.scope.clone(),
            session_id: command.session_id.clone(),
            after_revision: None,
            scrollback,
        });
        Self {
            close,
            read,
            due: Some(Instant::now() + Duration::from_millis(250)),
            delay: Duration::from_millis(250),
        }
    }

    fn reschedule(&mut self) {
        self.delay = (self.delay * 2).min(Duration::from_secs(4));
        self.due = Some(Instant::now() + self.delay);
    }
}
impl Terminals {
    pub fn new(scope: TerminalScope) -> Self {
        Self {
            tabs: vec![TerminalTab::new(scope.clone())],
            scope,
            selected: 0,
            acknowledgement: false,
            forget_confirmation: false,
            size: TerminalSize::default(),
            viewport: None,
        }
    }
    fn begin_start(&mut self, epoch: &str) -> Option<TerminalRequest> {
        let tab = &mut self.tabs[self.selected];
        match tab.session.start(&format!("cli-{epoch}"), self.size) {
            Ok(request) => {
                tab.message.clear();
                Some(request)
            }
            Err(NotSent::InvalidOwner) => {
                tab.message = "Couldn't start the terminal.".into();
                None
            }
            Err(_) => None,
        }
    }
    /// Sends typed text or a paste to the selected terminal, or queues it behind a call in flight.
    fn input(&mut self, text: String, paste: bool) -> Option<TerminalRequest> {
        let tab = &mut self.tabs[self.selected];
        match tab.session.input(text, paste) {
            Ok(Some(request)) => {
                tab.message.clear();
                Some(request)
            }
            Ok(None) => {
                if !tab.session.uncertain() {
                    tab.message.clear();
                }
                None
            }
            Err(NotSent::NotReady | NotSent::Unavailable) if tab.session.uncertain() => {
                tab.message = "The terminal didn't answer.".into();
                None
            }
            Err(NotSent::NotReady) => {
                tab.message = "The terminal isn't ready; input wasn't sent.".into();
                None
            }
            Err(NotSent::TooMuchInput) => {
                tab.message = "Too much input at once; this wasn't sent.".into();
                None
            }
            Err(_) => None,
        }
    }
    fn stop(&mut self) -> Option<TerminalRequest> {
        if self.tabs[self.selected].can_forget() {
            self.forget_confirmation = true;
            return None;
        }
        let tab = &mut self.tabs[self.selected];
        match tab.session.close() {
            Ok(request) => {
                tab.message.clear();
                Some(request)
            }
            Err(NotSent::Busy | NotSent::Stopping) if tab.session.uncertain() => {
                tab.message = "The terminal didn't answer.".into();
                None
            }
            Err(_) => None,
        }
    }
    fn retry(&mut self) -> Option<TerminalRequest> {
        let tab = &mut self.tabs[self.selected];
        if tab.session.unavailable() && tab.session.stopping() {
            // Don't resend Close to a missing session. The user can ask for
            // its last check now, or explicitly forget it.
            return tab.stop_check.as_mut().and_then(|check| {
                check.due.take()?;
                Some(check.read.clone())
            });
        }
        tab.stop_check = None;
        if tab.resize_retry.take().is_some() {
            tab.resize_retried = true;
        }
        tab.session.retry()
    }
    fn navigate(&mut self, key: KeyEvent) {
        let tab = &mut self.tabs[self.selected];
        let screen = tab.session.snapshot().and_then(|s| s.screen.as_ref());
        let available = screen
            .map_or(0, |s| s.scrollback_available)
            .min(SCROLLBACK_ROWS);
        let max_column = screen.map_or(0, |s| {
            usize::from(s.size.cols.saturating_sub(self.size.cols))
        });
        let page = usize::from(self.size.rows);
        let max_row = screen.map_or(0, |s| s.rows.len().saturating_sub(page));
        tab.row = tab.row.min(max_row);
        let rows = tab.session.scrollback();
        match key.code {
            KeyCode::Char('i') | KeyCode::Enter if key.modifiers.is_empty() => {
                tab.mode = ViewMode::Input;
                tab.session.set_scrollback(0);
                tab.column = 0;
                tab.row = 0;
            }
            KeyCode::Char('k') | KeyCode::Up | KeyCode::PageUp => {
                let step = if key.code == KeyCode::PageUp { page } else { 1 };
                let remaining = step.saturating_sub(tab.row);
                tab.row = tab.row.saturating_sub(step);
                tab.session
                    .set_scrollback(rows.saturating_add(remaining).min(available));
            }
            KeyCode::Char('j') | KeyCode::Down | KeyCode::PageDown => {
                let step = if key.code == KeyCode::PageDown {
                    page
                } else {
                    1
                };
                tab.row = tab
                    .row
                    .saturating_add(step.saturating_sub(rows))
                    .min(max_row);
                tab.session.set_scrollback(rows.saturating_sub(step));
            }
            KeyCode::Char('g') | KeyCode::Home => {
                tab.row = 0;
                tab.session.set_scrollback(available);
            }
            KeyCode::Char('G') | KeyCode::End => {
                tab.row = max_row;
                tab.session.set_scrollback(0);
            }
            KeyCode::Char('h') | KeyCode::Left => tab.column = tab.column.saturating_sub(1),
            KeyCode::Char('l') | KeyCode::Right => {
                tab.column = tab.column.saturating_add(1).min(max_column)
            }
            _ => {}
        }
    }
    pub fn poll(&mut self, viewport: Rect) -> Option<TerminalRequest> {
        let body = body_area(viewport);
        let size = fit_size(body.height, body.width);
        // Resize/rehosting ends a local chord, never its original shell byte.
        if self.viewport.is_some_and(|old| old != viewport) || self.size != size {
            self.release_prefix();
        }
        self.viewport = Some(viewport);
        self.size = size;
        // Navigation and details only read the view: no resize and no queued input.
        if let Some(request) = self.poll_stop_check() {
            return Some(request);
        }
        let tab = &mut self.tabs[self.selected];
        let paused = tab.mode == ViewMode::Navigation || tab.details;
        let now = Instant::now();
        if let Some(at) = tab.resize_retry {
            if !paused && now >= at {
                tab.resize_retry = None;
                tab.resize_retried = true;
                return tab.session.retry();
            }
        }
        if tab.read_retry.is_some_and(|at| now < at) {
            return None;
        }
        // Keep the stale read visible until a reply actually arrives.
        tab.session.poll(size, paused)
    }
    pub fn poll_stop_check(&mut self) -> Option<TerminalRequest> {
        let now = Instant::now();
        for tab in &mut self.tabs {
            if let Some(check) = &mut tab.stop_check {
                if check.due.is_some_and(|at| now >= at) {
                    check.due = None;
                    return Some(check.read.clone());
                }
            }
        }
        None
    }

    /// Cancel the chord, not its byte. Keep it with the originating session on focus changes. Poll
    /// can deliver it only when that session is in INPUT.
    pub fn release_prefix(&mut self) {
        let tab = &mut self.tabs[self.selected];
        if std::mem::take(&mut tab.prefix) {
            tab.session.queue_text("\x1c");
        }
    }
    /// Empty, unstarted views have no shell input owner; pending starts still do.
    pub fn owns_control_keys(&self) -> bool {
        let tab = &self.tabs[self.selected];
        self.acknowledgement
            || self.forget_confirmation
            || tab.details
            || tab.mode == ViewMode::Input
                && (tab.session.pending().is_some() || tab.session.snapshot().is_some())
    }
    pub fn input_cursor_visible(&self) -> bool {
        let tab = &self.tabs[self.selected];
        !self.acknowledgement
            && !self.forget_confirmation
            && !tab.details
            && !tab.session.unavailable()
            && tab.mode == ViewMode::Input
            && tab.session.scrollback() == 0
            && !tab.session.stopping()
            && tab.session.snapshot().is_some_and(|s| {
                s.status.phase == TerminalPhase::Running
                    && s.screen
                        .as_ref()
                        .is_some_and(|screen| screen.cursor_visible && screen.scrollback == 0)
            })
    }
    pub fn can_retire(&self) -> bool {
        self.tabs.iter().all(|tab| {
            !tab.prefix
                && tab.session.pending().is_none()
                && tab.session.queued_items() == 0
                && tab
                    .session
                    .snapshot()
                    .is_none_or(|s| s.status.cleanup_confirmed)
        })
    }
    pub fn handle_input(&mut self, event: &Event, epoch: &str) -> Option<TerminalRequest> {
        if matches!(event, Event::Key(key) if key.kind == KeyEventKind::Release) {
            return None;
        }
        if matches!(event, Event::Resize(_, _)) {
            self.release_prefix();
            return None;
        }
        if self.forget_confirmation {
            if let Event::Key(key) = event {
                if key.kind == KeyEventKind::Press && key.modifiers.is_empty() {
                    match key.code {
                        KeyCode::Esc => self.forget_confirmation = false,
                        KeyCode::Char('y') => {
                            self.forget_confirmation = false;
                            if self.tabs[self.selected].can_forget() {
                                self.tabs.remove(self.selected);
                                if self.tabs.is_empty() {
                                    self.tabs.push(TerminalTab::new(self.scope.clone()));
                                }
                                self.selected = self.selected.min(self.tabs.len() - 1);
                            }
                        }
                        _ => {}
                    }
                }
            }
            return None;
        }
        if self.tabs[self.selected].details {
            if let Event::Key(key) = event {
                let tab = &mut self.tabs[self.selected];
                match key.code {
                    KeyCode::Esc | KeyCode::F(1) => tab.details = false,
                    KeyCode::Down | KeyCode::Char('j') => {
                        tab.detail_scroll = tab.detail_scroll.saturating_add(1)
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        tab.detail_scroll = tab.detail_scroll.saturating_sub(1)
                    }
                    KeyCode::Home => tab.detail_scroll = 0,
                    _ => {}
                }
            }
            return None;
        }
        if self.acknowledgement {
            if let Event::Key(key) = event {
                match key.code {
                    KeyCode::Enter => {
                        self.acknowledgement = false;
                        return self.begin_start(epoch);
                    }
                    KeyCode::Esc => self.acknowledgement = false,
                    _ => {}
                }
            }
            return None;
        }
        if let Event::Key(key) = event {
            if matches!(key.code, KeyCode::Tab | KeyCode::BackTab)
                && key.modifiers.contains(KeyModifiers::CONTROL)
            {
                self.release_prefix();
                self.selected = if key.modifiers.contains(KeyModifiers::SHIFT)
                    || key.code == KeyCode::BackTab
                {
                    (self.selected + self.tabs.len() - 1) % self.tabs.len()
                } else {
                    (self.selected + 1) % self.tabs.len()
                };
                return None;
            }
        }
        let modes = self.tabs[self.selected]
            .session
            .snapshot()
            .and_then(|s| s.screen.as_ref())
            .map(|s| s.modes)
            .unwrap_or_default();
        if self.tabs[self.selected].prefix {
            match event {
                Event::Key(key) if control(*key, 'n') => {
                    let tab = &mut self.tabs[self.selected];
                    tab.prefix = false;
                    tab.mode = ViewMode::Navigation;
                    return None;
                }
                Event::Key(key) => {
                    // An unrecognized chord is shell input, not an implicit local
                    // action (especially not F4 Stop or F5 New terminal).
                    if let Some(text) = terminal_key(*key).and_then(|key| encode_key(key, modes)) {
                        self.release_prefix();
                        return self.input(text, false);
                    }
                    self.release_prefix();
                    self.tabs[self.selected].message =
                        "This key can't be sent to the terminal.".into();
                    return None;
                }
                Event::Paste(text) if valid_paste(text) => self.release_prefix(),
                Event::Paste(_) => {
                    self.tabs[self.selected].message =
                        "Paste not sent: it must be under 16 KiB with no escape characters.".into();
                    return None;
                }
                _ => return None,
            }
        }
        if let Event::Key(key) = event {
            if control(*key, '\\') && self.tabs[self.selected].mode == ViewMode::Input {
                let tab = &mut self.tabs[self.selected];
                if !tab.session.unavailable() && tab.session.is_running() && !tab.session.stopping()
                {
                    if tab.session.queued_items() < 255
                        && tab.session.queued_bytes() < MAX_INPUT_BYTES
                    {
                        tab.prefix = true;
                    } else {
                        tab.message = "Too much input at once; Ctrl+\\ wasn't sent.".into();
                    }
                    return None;
                }
            }
            match key.code {
                KeyCode::F(1)
                    if self.tabs[self.selected].mode == ViewMode::Navigation
                        || self.tabs[self.selected].session.unavailable()
                        || !self.tabs[self.selected].session.is_running() =>
                {
                    let tab = &mut self.tabs[self.selected];
                    tab.details = true;
                    tab.detail_scroll = 0;
                    return None;
                }
                KeyCode::F(2)
                    if self.tabs[self.selected].session.snapshot().is_none()
                        && self.tabs[self.selected].session.pending().is_none() =>
                {
                    self.acknowledgement = true;
                    return None;
                }
                KeyCode::F(3) => return self.retry(),
                KeyCode::F(4) => {
                    return if key.kind == KeyEventKind::Press {
                        self.stop()
                    } else {
                        None
                    };
                }
                KeyCode::F(5) => {
                    self.tabs.push(TerminalTab::new(self.scope.clone()));
                    self.selected = self.tabs.len() - 1;
                    return None;
                }
                KeyCode::PageUp | KeyCode::PageDown if key.modifiers == KeyModifiers::SHIFT => {
                    self.tabs[self.selected].mode = ViewMode::Navigation;
                    self.navigate(*key);
                    return None;
                }
                _ => {}
            }
        }
        if self.tabs[self.selected].mode == ViewMode::Navigation {
            if let Event::Key(key) = event {
                self.navigate(*key);
            }
            if matches!(event, Event::Paste(_)) {
                self.tabs[self.selected].message =
                    "Navigation mode: paste wasn't sent. Press i or Enter to type.".into();
            }
            return None;
        }
        match event {
            // The backend wraps and normalizes the paste using its current mode, so a stale
            // snapshot's paste flag is never used to wrap it twice.
            Event::Paste(text) if valid_paste(text) => self.input(text.clone(), true),
            Event::Paste(_) => {
                self.tabs[self.selected].message =
                    "Paste not sent: it must be under 16 KiB with no escape characters.".into();
                None
            }
            Event::Key(key) => {
                let text = terminal_key(*key).and_then(|key| encode_key(key, modes))?;
                self.input(text, false)
            }
            _ => None,
        }
    }
    pub fn apply(&mut self, mut reply: TerminalReply) -> Result<(), ClientError> {
        let mut confirming_close = None;
        if let Some(index) = self.tabs.iter().position(|tab| {
            tab.stop_check
                .as_ref()
                .is_some_and(|check| check.due.is_none() && check.read == reply.request)
        }) {
            let tab = &mut self.tabs[index];
            let mut check = tab.stop_check.take().unwrap();
            let missing = reply.result.as_ref().is_err_and(|failure| failure.missing);
            let cleaned = reply.result.as_ref().is_ok_and(|snapshot| {
                snapshot.status.cleanup_confirmed
                    && tab
                        .session
                        .snapshot()
                        .is_none_or(|old| snapshot.revision >= old.revision)
                    && snapshot_answers(tab.session.scope(), &check.read.call, snapshot)
            });
            if !cleaned && !missing {
                if !tab.session.unavailable() {
                    check.reschedule();
                    tab.stop_check = Some(check);
                }
                return Ok(());
            }
            // Only a cleanup snapshot acknowledges Close. Missing leaves the
            // command uncertain until the user explicitly forgets the tab.
            reply.request = check.close;
            confirming_close = Some(index);
        }
        let tab = if let Some(index) = confirming_close {
            &mut self.tabs[index]
        } else {
            self.tabs
                .iter_mut()
                .find(|tab| tab.session.accepts(&reply.request))
                .ok_or(ClientError::StaleContext)?
        };
        let (action, starting, reading, resizing) = match &reply.request.call {
            Call::Start(_) => (Some("Couldn't start the terminal."), true, false, false),
            Call::Read(_) => (None, false, true, false),
            Call::Command(command) => match command.action {
                TerminalAction::Resize { .. } => (None, false, false, true),
                TerminalAction::Input { .. } => {
                    (Some("Couldn't send the keys."), false, false, false)
                }
                TerminalAction::Close => (Some("Couldn't stop the terminal."), false, false, false),
            },
        };
        let close = match &reply.request.call {
            Call::Command(command) if command.action == TerminalAction::Close => {
                tab.stop_check = None;
                confirming_close.is_none().then(|| {
                    StopCheck::new(reply.request.clone(), command, tab.session.scrollback())
                })
            }
            _ => None,
        };
        if let Ok(snapshot) = &mut reply.result {
            if snapshot_answers(tab.session.scope(), &reply.request.call, snapshot) {
                prepare_screen(snapshot);
            }
        }
        let outcome = if confirming_close.is_some() {
            tab.session.apply_close_probe(reply)
        } else {
            tab.session.apply(reply)
        };
        let Some(outcome) = outcome else {
            return Err(ClientError::StaleContext);
        };
        match outcome {
            Outcome::Failed { kept, .. } => {
                if let Some(action) = action {
                    if kept && !tab.session.checking_cleanup() {
                        tab.stop_check = close;
                    }
                    tab.message = if kept {
                        "The terminal didn't answer."
                    } else {
                        action
                    }
                    .into();
                } else if reading {
                    tab.read_retry = Some(Instant::now() + Duration::from_millis(500));
                } else if resizing {
                    if kept {
                        tab.message = "Couldn't confirm the terminal resize.".into();
                        if !tab.resize_retried {
                            tab.resize_retry = Some(Instant::now() + Duration::from_millis(250));
                        }
                    } else {
                        tab.resize_retry = None;
                        tab.resize_retried = false;
                    }
                }
            }
            Outcome::Snapshot {
                cleanup_confirmed, ..
            } => {
                if reading {
                    tab.read_retry = None;
                    if tab.session.pending().is_none() {
                        tab.resize_retry = None;
                        tab.resize_retried = false;
                    }
                }
                if starting {
                    tab.mode = ViewMode::Input;
                }
                if action.is_some() || cleanup_confirmed {
                    tab.message.clear();
                }
                if resizing {
                    tab.resize_retry = None;
                    tab.resize_retried = false;
                    tab.message.clear();
                }
                if cleanup_confirmed {
                    tab.stop_check = None;
                    tab.prefix = false;
                }
            }
            Outcome::Superseded => {
                if reading {
                    tab.read_retry = None;
                }
                if starting {
                    tab.mode = ViewMode::Input;
                }
                if action.is_some() || resizing {
                    tab.message.clear();
                }
                if resizing {
                    tab.resize_retry = None;
                    tab.resize_retried = false;
                }
            }
        }
        self.forget_confirmation &= self.tabs[self.selected].can_forget();
        Ok(())
    }
}
impl TerminalTab {
    fn new(scope: TerminalScope) -> Self {
        Self {
            session: TerminalSession::new(scope),
            mode: ViewMode::Input,
            column: 0,
            row: 0,
            prefix: false,
            message: String::new(),
            read_retry: None,
            resize_retry: None,
            stop_check: None,
            resize_retried: false,
            details: false,
            detail_scroll: 0,
        }
    }
    fn can_forget(&self) -> bool {
        self.session.unavailable()
            && (self.session.pending().is_none()
                || (self.session.stopping() && self.session.uncertain()))
    }

    fn mode_label(&self) -> &'static str {
        match self.mode {
            ViewMode::Input => "INPUT",
            ViewMode::Navigation => "NAVIGATION",
        }
    }
    fn state_label(&self) -> &'static str {
        if self.session.unavailable() {
            return "missing · last known screen";
        }
        if self.session.observation_failed() && self.session.snapshot().is_some() {
            return "not current · last known screen";
        }
        let Some(snapshot) = self.session.snapshot() else {
            return "not started";
        };
        match snapshot.status.phase {
            TerminalPhase::Starting => "starting",
            TerminalPhase::Running => "running",
            TerminalPhase::Eof => "EOF",
            TerminalPhase::Exited => "exited",
            TerminalPhase::Closing => "closing",
            TerminalPhase::Closed => "closed",
            TerminalPhase::Revoked => "revoked",
            TerminalPhase::TimedOut => "timed out",
            TerminalPhase::OutputLimit => "output limit",
            TerminalPhase::Failed => "failed",
        }
    }
}
/// The terminal's view of a key press, or None for keys no terminal sends.
pub(super) fn terminal_key(key: KeyEvent) -> Option<Key> {
    let name = match key.code {
        KeyCode::Char(c) => KeyName::Char(c),
        KeyCode::Enter => KeyName::Enter,
        KeyCode::Tab | KeyCode::BackTab => KeyName::Tab,
        KeyCode::Backspace => KeyName::Backspace,
        KeyCode::Esc => KeyName::Escape,
        KeyCode::Up => KeyName::Up,
        KeyCode::Down => KeyName::Down,
        KeyCode::Left => KeyName::Left,
        KeyCode::Right => KeyName::Right,
        KeyCode::Home => KeyName::Home,
        KeyCode::End => KeyName::End,
        KeyCode::PageUp => KeyName::PageUp,
        KeyCode::PageDown => KeyName::PageDown,
        KeyCode::Insert => KeyName::Insert,
        KeyCode::Delete => KeyName::Delete,
        KeyCode::F(number) => KeyName::Function(number),
        _ => return None,
    };
    Some(Key {
        name,
        ctrl: key.modifiers.contains(KeyModifiers::CONTROL),
        alt: key.modifiers.contains(KeyModifiers::ALT),
        shift: key.modifiers.contains(KeyModifiers::SHIFT) || key.code == KeyCode::BackTab,
        keypad: key.state.contains(KeyEventState::KEYPAD),
    })
}
fn control(key: KeyEvent, letter: char) -> bool {
    key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char(letter)
}
/// Shared by polling/resizing and drawing, for both the dock and standalone tab.
/// The caller passes the whole terminal rectangle, not an already-inset body.
/// Backend minima/maxima clamp the requested screen only; tiny views clip the
/// acknowledged cells and large views letterbox rather than inventing cells.
pub(super) fn body_area(area: Rect) -> Rect {
    Rect::new(
        area.x,
        area.y.saturating_add(area.height.min(1)),
        area.width,
        area.height.saturating_sub(2),
    )
}
fn color(color: TerminalColor) -> Color {
    match color {
        TerminalColor::Default => Color::Reset,
        TerminalColor::Indexed { index } => Color::Indexed(index),
        TerminalColor::Rgb { r, g, b } => Color::Rgb(r, g, b),
    }
}
fn cell_style(cell: &TerminalCell, no_color: bool) -> Style {
    let foreground = if cell.foreground == TerminalColor::Default {
        theme::TEXT
    } else {
        color(cell.foreground)
    };
    let background = if cell.background == TerminalColor::Default {
        theme::PANEL
    } else {
        color(cell.background)
    };
    let mut style = theme::style(no_color, foreground, background);
    for (enabled, modifier) in [
        (cell.bold, Modifier::BOLD),
        (cell.dim, Modifier::DIM),
        (cell.italic, Modifier::ITALIC),
        (cell.underline, Modifier::UNDERLINED),
        (cell.inverse, Modifier::REVERSED),
    ] {
        if enabled {
            style = style.add_modifier(modifier);
        }
    }
    style
}
/// Normalize the cell text once, before keeping the snapshot for redraws.
fn prepare_screen(snapshot: &mut TerminalSnapshot) {
    let Some(screen) = &mut snapshot.screen else {
        return;
    };
    for cell in screen.rows.iter_mut().flat_map(|row| &mut row.cells) {
        if cell.continuation {
            continue;
        }
        let width = if cell.wide { 2 } else { 1 };
        if cell.text.chars().any(char::is_control) {
            cell.text = crate::render::display_text(&cell.text);
        }
        if cell.text.is_empty() {
            cell.text = " ".repeat(width);
        } else if cell.text.len() > MAX_CELL_BYTES || cell.text.width() != width {
            cell.text = "�".repeat(width);
        }
    }
}

pub(super) fn draw(
    frame: &mut Frame<'_>,
    area: Rect,
    terminals: &Terminals,
    no_color: bool,
    focused: bool,
) {
    if area.is_empty() {
        return;
    }
    let base = theme::style(no_color, theme::TEXT, theme::PANEL);
    let quiet = theme::style(no_color, theme::MUTED, theme::PANEL);
    // Clear real cells, not only their style: a letterboxed backend snapshot
    // must not leave an earlier widget's source visible in unused dock cells.
    frame.render_widget(ratatui::widgets::Clear, area);
    frame.render_widget(Paragraph::new("").style(base), area);
    let tab = &terminals.tabs[terminals.selected];
    render::header(frame, area, terminals, no_color);
    // Notices/details never steal another PTY row or cause a resize loop.
    let body = body_area(area);
    if tab.details {
        frame.render_widget(
            Paragraph::new(details(tab))
                .style(base)
                .wrap(Wrap { trim: false })
                .scroll((tab.detail_scroll, 0)),
            body,
        );
    } else if terminals.acknowledgement {
        frame.render_widget(
            Paragraph::new(vec![
                Line::raw("Start a terminal with full access to this machine?"),
                Line::raw("Commands can access everything on the machine, not just the project."),
                Line::raw("Enter start · Esc cancel"),
            ])
            .style(base)
            .wrap(Wrap { trim: false }),
            body,
        );
    } else if let Some(screen) = tab.session.snapshot().and_then(|s| s.screen.as_ref()) {
        for (row, cells) in screen
            .rows
            .iter()
            .skip(
                tab.row
                    .min(screen.rows.len().saturating_sub(usize::from(body.height))),
            )
            .take(usize::from(body.height))
            .enumerate()
        {
            for (column, cell) in cells
                .cells
                .iter()
                .skip(tab.column)
                .take(usize::from(body.width))
                .enumerate()
            {
                if cell.continuation {
                    continue;
                }
                let width = if cell.wide { 2 } else { 1 };
                if column + width > usize::from(body.width) {
                    continue;
                }
                let text = crate::render::display_text(&cell.text);
                // Never allow a remote cell/ANSI string to spill into another
                // widget. Source cells and wide-character continuation stay exact.
                let text = if text.is_empty() {
                    " ".repeat(width)
                } else if UnicodeWidthStr::width(text.as_str()) != width {
                    "�".repeat(width)
                } else {
                    text
                };
                frame.buffer_mut().set_stringn(
                    body.x + column as u16,
                    body.y + row as u16,
                    &text,
                    width,
                    cell_style(cell, no_color),
                );
            }
        }
        if focused
            && tab.row == 0
            && terminals.input_cursor_visible()
            && screen.cursor_row < body.height
        {
            if let Some(column) = usize::from(screen.cursor_col)
                .checked_sub(tab.column)
                .filter(|column| *column < usize::from(body.width))
            {
                frame.set_cursor_position((body.x + column as u16, body.y + screen.cursor_row));
            }
        }
    } else if tab.session.pending().is_none() && tab.session.snapshot().is_none() {
        frame.render_widget(
            Paragraph::new("No terminal yet. F2 starts one (full access).")
                .style(quiet)
                .wrap(Wrap { trim: false }),
            body,
        );
    }
    render::status(frame, area, terminals, no_color, focused);
}
fn details(tab: &TerminalTab) -> Vec<Line<'static>> {
    let mut lines = vec![
        Line::raw(format!("{} · {}", tab.mode_label(), tab.state_label())),
        Line::raw("Ctrl+\\ Ctrl+N: navigation mode · i/Enter: type."),
        Line::raw("While typing, keys and Esc go to the shell."),
        Line::raw("F2 start · F3 retry"),
        Line::raw("F4 stop · F5 new tab · Ctrl+Tab switch"),
        Line::raw("hjkl/arrows scroll · PgUp/PgDn page · Home/End oldest/live"),
        Line::raw("F1/Esc close · j/k scroll"),
        Line::raw(""),
    ];
    if let Some(snapshot) = tab.session.snapshot() {
        lines.push(Line::raw("Full access"));
        if let Some(code) = snapshot.status.exit_code {
            lines.push(Line::raw(format!("Exit code: {code}")));
        }
        if let Some(signal) = &snapshot.status.signal {
            lines.push(Line::raw(format!(
                "Signal: {}",
                crate::render::display_text(signal)
            )));
        }
    }
    lines
}
