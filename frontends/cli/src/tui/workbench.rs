//! Retained chat-local workspace. Rendering has no effects; jobs carry the
//! immutable authenticated client captured before await, never invocation cwd.
mod dock;
mod editor;
mod files;
pub(crate) mod subagents;
mod terminal;
#[cfg(test)]
mod tests;

use crate::tui::{
    navigation::{navigation_key, Direction, NavigationKey},
    projection::WorkbenchSection,
    theme, widgets,
};
use crossterm::event::{Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use kanto_client::connection::{ClientError, ClientSession};
use kanto_client::project_editor::EditorConnection;
use kanto_client::project_files::ProjectFilesConnection;
use kanto_client::projects::language::LanguageConnection;
use kanto_client::terminal::TerminalConnection;
use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
    Frame,
};

pub(crate) struct Workbench<C> {
    session: ClientSession<C>,
    chat_id: i64,
    client_epoch: String,
    open: bool,
    section: WorkbenchSection,
    chooser_selected: usize,
    split_percent: u16,
    dock: dock::Dock,
    files: files::Files,
    terminals: terminal::Terminals,
}
pub(crate) struct WorkbenchGeometry {
    pub chat: Rect,
    pub pane: Option<Rect>,
    pub narrow: bool,
}
pub(crate) struct WorkbenchProjection<'a> {
    pub open: bool,
    /// Root may supply an actual selected chat/project display label; view only.
    pub context_label: Option<&'a str>,
    pub section: WorkbenchSection,
    chooser_selected: usize,
    pub split_percent: u16,
    pub no_color: bool,
    pub focused: bool,
    dock: dock::Dock,
    files: &'a files::Files,
    terminals: &'a terminal::Terminals,
}
pub(crate) struct WorkbenchInput<C> {
    pub consumed: bool,
    pub jobs: Vec<WorkbenchJob<C>>,
    /// Exact selected source, no gutters/wraps; root owns clipboard capability.
    pub copy: Option<String>,
}
pub(crate) struct WorkbenchJob<C> {
    session: ClientSession<C>,
    chat_id: i64,
    client_epoch: String,
    request: Request,
}
impl<C> WorkbenchJob<C> {
    pub fn is_terminal_read(&self) -> bool {
        matches!(
            &self.request,
            Request::Terminal(request)
                if matches!(&request.call, kanto_frontend_shared::terminal::Call::Read(_))
        )
    }
}
enum Request {
    File(files::FileRequest),
    Language(editor::LanguageRequest),
    Terminal(terminal::TerminalRequest),
}
pub(crate) struct WorkbenchOutcome<C> {
    session: ClientSession<C>,
    chat_id: i64,
    client_epoch: String,
    result: Outcome,
}
enum Outcome {
    File(files::FileReply),
    Language(editor::LanguageReply),
    Terminal(terminal::TerminalReply),
}
const SECTIONS: [WorkbenchSection; 3] = [
    WorkbenchSection::Terminal,
    WorkbenchSection::Editor,
    WorkbenchSection::Subagents,
];

impl<C: Clone> Workbench<C> {
    pub fn new(
        session: ClientSession<C>,
        chat_id: i64,
        client_epoch: String,
    ) -> Result<Self, ClientError> {
        let context = session.context();
        if chat_id <= 0
            || context.runtime_id.is_empty()
            || context.principal_id.is_empty()
            || context
                .project_directory_id
                .as_ref()
                .is_none_or(|id| id.is_empty())
            || client_epoch.is_empty()
            || client_epoch.len() > 96
            || !client_epoch
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        {
            return Err(ClientError::InvalidRequest);
        }
        let scope = kanto_contracts::projects::terminal::TerminalScope {
            runtime_id: context.runtime_id.clone(),
            project_directory_id: context
                .project_directory_id
                .clone()
                .expect("checked project"),
            chat_id,
        };
        Ok(Self {
            session,
            chat_id,
            client_epoch,
            open: false,
            section: WorkbenchSection::NewTool,
            chooser_selected: 0,
            split_percent: 54,
            dock: dock::Dock::default(),
            files: files::Files::default(),
            terminals: terminal::Terminals::new(scope),
        })
    }
    pub fn session(&self) -> &ClientSession<C> {
        &self.session
    }
    pub fn chat_id(&self) -> i64 {
        self.chat_id
    }
    /// Apply a matching Settings acknowledgement or an explicit manual choice;
    /// Files keeps the retained buffers/Undo and rejects changes during IME.
    pub fn apply_editor_preferences(
        &mut self,
        preferences: kanto_contracts::configuration::EditorPreferences,
    ) -> Result<(), ClientError> {
        self.files.apply_editor_preferences(preferences)
    }
    /// Borrow the selected file's buffer, unsaved edits included. Never saves or reads.
    pub fn selected_buffer(&self) -> Option<&kanto_frontend_shared::editor::Buffer> {
        self.files
            .tabs
            .get(self.files.selected)
            .map(|tab| &tab.buffer)
    }
    pub(super) fn reject_unsent_save(&mut self, job: WorkbenchJob<C>) {
        if let Request::File(files::FileRequest::Save { file, id, .. }) = job.request {
            let _ = self.apply(
                WorkbenchOutcome {
                    session: job.session,
                    chat_id: job.chat_id,
                    client_epoch: job.client_epoch,
                    result: Outcome::File(files::FileReply::Save {
                        file,
                        id,
                        result: Err(ClientError::InvalidRequest),
                    }),
                },
                &self.session.clone(),
            );
        }
    }

    pub fn project_id(&self) -> &str {
        self.session
            .context()
            .project_directory_id
            .as_deref()
            .expect("immutable project binding")
    }
    pub fn open(&mut self, section: WorkbenchSection) {
        if section != self.section {
            self.release_terminal_prefix();
        }
        self.section = section;
        self.open = true;
    }
    pub fn close_view(&mut self) {
        self.release_terminal_prefix();
        self.open = false;
    }
    /// Root calls before transferring focus/chat/overlay ownership. Retain an
    /// incomplete Ctrl+\\ as input for its original session, never the next one.
    /// This only queues existing input; it neither starts nor stops a terminal.
    pub fn release_terminal_prefix(&mut self) {
        self.terminals.release_prefix();
    }
    /// Focus identity is independent of the selected outer workspace tab.
    pub fn terminal_focused(&self) -> bool {
        self.open
            && (self.section == WorkbenchSection::Terminal
                || self.section == WorkbenchSection::Editor
                    && self.dock.visible
                    && self.dock.terminal_focused)
    }
    pub fn terminal_cursor_kind(&self) -> Option<crossterm::cursor::SetCursorStyle> {
        (self.terminal_focused() && self.terminals.input_cursor_visible())
            .then_some(crossterm::cursor::SetCursorStyle::SteadyBlock)
    }
    /// Root additionally checks actual pane focus and topmost overlay ownership.
    pub fn cursor_style(&self) -> Option<crossterm::cursor::SetCursorStyle> {
        if !self.open {
            return None;
        }
        if self.terminal_focused() {
            return self.terminal_cursor_kind();
        }
        match self.section {
            WorkbenchSection::Editor => self.files.cursor_style(),
            WorkbenchSection::Terminal => self.terminal_cursor_kind(),
            _ => None,
        }
    }
    /// INPUT and focused forms own Ctrl keys, even when their cursor is hidden.
    pub fn control_navigation_available(&self) -> bool {
        !(self.terminal_focused() && self.terminals.owns_control_keys()
            || self.section == WorkbenchSection::Editor
                && !self.terminal_focused()
                && self.files.input_is_modal())
    }
    pub fn handles_navigation(&self, key: KeyEvent) -> bool {
        if key.kind == KeyEventKind::Release {
            return false;
        }
        if key.code == KeyCode::F(6)
            && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT)
        {
            return !(self.section == WorkbenchSection::Editor
                && !self.terminal_focused()
                && self.files.input_is_modal());
        }
        self.control_navigation_available() && navigation_key(key).is_some()
    }
    pub fn resize_split(&mut self, delta: i16) {
        self.split_percent = (self.split_percent as i16 + delta).clamp(35, 75) as u16;
    }
    pub fn geometry(&self, area: Rect) -> WorkbenchGeometry {
        geometry(area, self.open, self.split_percent)
    }
    pub fn projection(&self) -> WorkbenchProjection<'_> {
        WorkbenchProjection {
            open: self.open,
            context_label: None,
            section: self.section,
            chooser_selected: self.chooser_selected,
            split_percent: self.split_percent,
            no_color: false,
            focused: true,
            dock: self.dock,
            files: &self.files,
            terminals: &self.terminals,
        }
    }
    pub fn can_retire(&self) -> bool {
        self.files.can_retire() && self.terminals.can_retire()
    }
    fn job(&self, request: Request) -> WorkbenchJob<C> {
        WorkbenchJob {
            session: self.session.clone(),
            chat_id: self.chat_id,
            client_epoch: self.client_epoch.clone(),
            request,
        }
    }
    /// Exact-relative-path open is backend-authorized, not a local filesystem read.
    pub fn open_file(&mut self, path: String) -> Result<Option<WorkbenchJob<C>>, ClientError> {
        let project = self.project_id().to_owned();
        let request = self.files.begin_open(project, path)?;
        Ok(request.map(|r| self.job(Request::File(r))))
    }
    pub fn save_buffer(&mut self) -> Result<WorkbenchJob<C>, ClientError> {
        let request = self.files.begin_save()?;
        Ok(self.job(Request::File(request)))
    }
    /// Closing a clean tab is explicit; dirty/pending tabs cannot silently retire.
    pub fn close_file(&mut self) -> Result<(), ClientError> {
        self.files.close_selected()
    }
    pub fn handoff_selected(
        &mut self,
        path: &std::path::Path,
        selected_runtime: &str,
        installed_local_runtime: &str,
    ) -> anyhow::Result<()> {
        self.files
            .handoff_selected(path, selected_runtime, installed_local_runtime)
    }
    pub fn handle_input(&mut self, event: &Event) -> WorkbenchInput<C> {
        if !self.open {
            return WorkbenchInput {
                consumed: false,
                jobs: vec![],
                copy: None,
            };
        }
        let mut requests = vec![];
        if let Event::Key(key) = event {
            if key.kind == KeyEventKind::Release {
                return WorkbenchInput {
                    consumed: true,
                    jobs: vec![],
                    copy: None,
                };
            }
            if self.section == WorkbenchSection::NewTool
                && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT)
            {
                match key.code {
                    KeyCode::Esc => self.close_view(),
                    KeyCode::Down | KeyCode::Char('j') => {
                        self.chooser_selected = (self.chooser_selected + 1) % SECTIONS.len();
                    }
                    KeyCode::Up | KeyCode::Char('k') => {
                        self.chooser_selected =
                            (self.chooser_selected + SECTIONS.len() - 1) % SECTIONS.len();
                    }
                    KeyCode::Enter => self.open(SECTIONS[self.chooser_selected]),
                    KeyCode::Char('t' | 'T') => self.open(WorkbenchSection::Terminal),
                    KeyCode::Char('e' | 'E') => self.open(WorkbenchSection::Editor),
                    KeyCode::Char('s' | 'S') => self.open(WorkbenchSection::Subagents),
                    _ => {}
                }
                // Choosing a tool never forwards that key to the newly focused owner.
                if !self.handles_navigation(*key) {
                    return WorkbenchInput {
                        consumed: true,
                        jobs: vec![],
                        copy: None,
                    };
                }
            }
            let file_form = self.section == WorkbenchSection::Editor
                && !self.terminal_focused()
                && self.files.input_is_modal();
            // An explicit host focus key, never a Ctrl chord stolen from a shell.
            // A file/search/language form keeps ownership until dismissed.
            if !file_form
                && matches!(
                    self.section,
                    WorkbenchSection::Editor | WorkbenchSection::Terminal
                )
                && key.code == KeyCode::F(12)
                && (key.modifiers.is_empty() || key.modifiers == KeyModifiers::SHIFT)
            {
                if key.kind == KeyEventKind::Press {
                    self.release_terminal_prefix();
                    if self.section == WorkbenchSection::Terminal {
                        self.open(WorkbenchSection::Editor);
                        self.dock.visible = true;
                        self.dock.terminal_focused = false;
                    } else if key.modifiers.is_empty() {
                        self.dock.toggle_focus();
                    }
                    if key.modifiers == KeyModifiers::SHIFT {
                        self.dock.hide();
                    }
                }
                return WorkbenchInput {
                    consumed: true,
                    jobs: vec![],
                    copy: None,
                };
            }
            if !file_form
                && self.section == WorkbenchSection::Editor
                && self.dock.visible
                && !(self.terminal_focused() && self.terminals.owns_control_keys())
                && key.modifiers == (KeyModifiers::CONTROL | KeyModifiers::SHIFT)
                && matches!(key.code, KeyCode::Up | KeyCode::Down)
            {
                self.release_terminal_prefix();
                self.dock
                    .resize(if key.code == KeyCode::Up { 2 } else { -2 });
                return WorkbenchInput {
                    consumed: true,
                    jobs: vec![],
                    copy: None,
                };
            }
            if self.handles_navigation(*key) {
                let action = navigation_key(*key).unwrap_or(NavigationKey::Section(
                    if key.modifiers == KeyModifiers::SHIFT {
                        Direction::Left
                    } else {
                        Direction::Right
                    },
                ));
                match action {
                    NavigationKey::Section(direction) => {
                        let index = SECTIONS.iter().position(|s| *s == self.section).unwrap_or(
                            if direction == Direction::Right {
                                SECTIONS.len() - 1
                            } else {
                                0
                            },
                        );
                        let step = if direction == Direction::Right {
                            1
                        } else {
                            SECTIONS.len() - 1
                        };
                        self.open(SECTIONS[(index + step) % SECTIONS.len()]);
                    }
                    NavigationKey::Resize(delta) => self.resize_split(delta),
                    NavigationKey::Focus(_) => {} // only the root can transfer pane focus
                }
                return WorkbenchInput {
                    consumed: true,
                    jobs: vec![],
                    copy: None,
                };
            }
        }
        if self.terminal_focused() {
            if let Some(request) = self.terminals.handle_input(event, &self.client_epoch) {
                requests.push(Request::Terminal(request));
            }
        } else {
            match self.section {
                WorkbenchSection::Editor => {
                    let project = self.project_id().to_owned();
                    if let Some(request) = self.files.handle_input(event, project) {
                        requests.push(Request::File(request));
                    }
                }
                // The coordinator routes these through the real sibling controllers
                // first. No key from a focused workspace falls through to composer.
                _ => {}
            }
        }
        WorkbenchInput {
            consumed: true,
            jobs: requests.into_iter().map(|r| self.job(r)).collect(),
            copy: self.files.copy.take(),
        }
    }
    pub fn poll_language_cleanup(&mut self) -> Option<WorkbenchJob<C>> {
        self.files
            .poll_language_cleanup()
            .map(|request| self.job(Request::Language(request)))
    }

    pub fn retire_language(&mut self) -> Vec<WorkbenchJob<C>> {
        self.files
            .retire_language()
            .into_iter()
            .map(|request| self.job(Request::Language(request)))
            .collect()
    }

    /// Drive on the UI tick, outside draw. Closed views never start new services.
    pub fn poll(&mut self, viewport: Rect) -> Vec<WorkbenchJob<C>> {
        let cleanup = self.poll_language_cleanup();
        if !self.open {
            return cleanup.into_iter().collect();
        }
        let viewport = body_area(viewport);
        let mut requests = vec![];
        let layout = match self.section {
            WorkbenchSection::Editor => self.dock.geometry(viewport),
            WorkbenchSection::Terminal => dock::Geometry {
                files: None,
                terminal: (!viewport.is_empty()).then_some(viewport),
            },
            _ => dock::Geometry {
                files: None,
                terminal: None,
            },
        };
        if let Some(files) = layout.files {
            let project = self.project_id().to_owned();
            if let Some(request) = self.files.poll_listing(project) {
                requests.push(Request::File(request));
            }
            let scope = kanto_contracts::projects::language::LanguageScope {
                runtime_id: self.session.context().runtime_id.clone(),
                project_directory_id: self.project_id().into(),
                client_epoch: self.client_epoch.clone(),
                chat_id: Some(self.chat_id),
            };
            if let Some(request) = self.files.poll_language(scope, files) {
                requests.push(Request::Language(request));
            }
        }
        if let Some(terminal) = layout.terminal {
            if let Some(request) = self.terminals.poll(terminal) {
                requests.push(Request::Terminal(request));
            }
        }
        cleanup
            .into_iter()
            .chain(requests.into_iter().map(|r| self.job(r)))
            .collect()
    }
    pub fn poll_terminal_cleanup(&mut self) -> Option<WorkbenchJob<C>> {
        let request = self.terminals.poll_stop_check()?;
        Some(self.job(Request::Terminal(request)))
    }

    pub fn owns_outcome(&self, outcome: &WorkbenchOutcome<C>, current: &ClientSession<C>) -> bool {
        // Compare with the actual retained client, not the capture itself.
        outcome.session.reply(Ok(())).into_current(current).is_ok()
            && self.session.reply(Ok(())).into_current(current).is_ok()
            && outcome.chat_id == self.chat_id
            && outcome.client_epoch == self.client_epoch
    }

    pub fn apply(
        &mut self,
        outcome: WorkbenchOutcome<C>,
        current: &ClientSession<C>,
    ) -> Result<(), ClientError> {
        if !self.owns_outcome(&outcome, current) {
            return Err(ClientError::StaleContext);
        }
        match outcome.result {
            Outcome::File(reply) => self.files.apply(reply),
            Outcome::Language(reply) => self.files.apply_language(reply),
            Outcome::Terminal(reply) => self.terminals.apply(reply),
        }
    }
}
impl<C> WorkbenchJob<C> {
    pub(super) fn is_language_close(&self) -> bool {
        matches!(&self.request, Request::Language(request) if request.is_close())
    }
}

impl<C> WorkbenchOutcome<C> {
    pub fn retired_language(self) -> Option<WorkbenchJob<C>> {
        let Outcome::Language(reply) = self.result else {
            return None;
        };
        let document = reply.created_document().or_else(|| {
            let (document, _, result) = reply.closed()?;
            let error = result.as_ref().err()?;
            (!error.definitely_rejected() && !matches!(error, ClientError::Rejected(410)))
                .then(|| document.clone())
        })?;
        Some(WorkbenchJob {
            session: self.session,
            chat_id: self.chat_id,
            client_epoch: self.client_epoch,
            request: Request::Language(editor::LanguageRequest::close(document, 0)),
        })
    }
}

impl<C: EditorConnection + ProjectFilesConnection + LanguageConnection + TerminalConnection>
    WorkbenchJob<C>
{
    pub async fn execute(self) -> WorkbenchOutcome<C> {
        let result = match self.request {
            Request::File(request) => {
                Outcome::File(files::execute(self.session.connection(), request).await)
            }
            Request::Language(request) => {
                Outcome::Language(editor::execute(self.session.connection(), request).await)
            }
            Request::Terminal(request) => Outcome::Terminal(
                kanto_client::terminal::execute(self.session.connection(), request).await,
            ),
        };
        WorkbenchOutcome {
            session: self.session,
            chat_id: self.chat_id,
            client_epoch: self.client_epoch,
            result,
        }
    }
}

pub(super) fn geometry(area: Rect, open: bool, split_percent: u16) -> WorkbenchGeometry {
    if !open {
        return WorkbenchGeometry {
            chat: area,
            pane: None,
            narrow: false,
        };
    }
    if area.width < 134 {
        return WorkbenchGeometry {
            chat: Rect::new(area.x, area.y, 0, area.height),
            pane: Some(area),
            narrow: true,
        };
    }
    let width = ((u32::from(area.width - 1) * u32::from(split_percent)) / 100)
        .clamp(60, u32::from(area.width - 61)) as u16;
    let chat_width = area.width - width - 1;
    WorkbenchGeometry {
        chat: Rect::new(area.x, area.y, chat_width, area.height),
        pane: Some(Rect::new(
            area.x + chat_width + 1,
            area.y,
            width,
            area.height,
        )),
        narrow: false,
    }
}

pub(crate) fn draw(frame: &mut Frame<'_>, area: Rect, projection: &WorkbenchProjection<'_>) {
    draw_with(frame, area, projection, |_, _, _| false);
}
/// Real sibling render callback, borrowed store captured by root; no fake data.
pub(crate) fn draw_with(
    frame: &mut Frame<'_>,
    area: Rect,
    projection: &WorkbenchProjection<'_>,
    mut extension: impl FnMut(WorkbenchSection, &mut Frame<'_>, Rect) -> bool,
) {
    if !projection.open || area.is_empty() {
        return;
    }
    let base = theme::style(projection.no_color, theme::TEXT, theme::BG);
    let header = if projection.section == WorkbenchSection::NewTool {
        "Open a tool".into()
    } else {
        projection
            .context_label
            .filter(|label| !label.is_empty())
            .map(|label| format!("Workspace · {}", crate::render::display_text(label)))
            .unwrap_or_else(|| "Workspace".into())
    };
    let terminal_focused = projection.section == WorkbenchSection::Terminal
        || projection.section == WorkbenchSection::Editor
            && projection.dock.visible
            && projection.dock.terminal_focused;
    let hints: &[(&str, u8)] = if terminal_focused && projection.terminals.owns_control_keys() {
        &[
            ("F12 editor", 1),
            ("F10 chat", 0),
            ("Ctrl+\\ Ctrl+N navigate", 0),
        ]
    } else if projection.section == WorkbenchSection::Editor {
        &[
            ("Ctrl+← chat", 0),
            ("Ctrl+Shift+←/→ view", 1),
            ("F12 dock", 2),
        ]
    } else {
        &[
            ("Ctrl+← chat", 0),
            ("Ctrl+Shift+←/→ view", 1),
            ("F6 next", 2),
            ("Shift+F6 previous", 3),
        ]
    };
    let pane_area = Rect {
        height: if area.height >= 2 {
            area.height - 1
        } else {
            area.height
        },
        ..area
    };
    frame.render_widget(
        widgets::pane(
            pane_area.width,
            &header,
            None,
            projection.focused,
            projection.no_color,
        ),
        pane_area,
    );
    if area.height >= 2 && area.width > 2 {
        let footer = Rect::new(area.x + 1, area.bottom() - 1, area.width - 2, 1);
        frame.render_widget(
            widgets::hint_footer(hints, footer.width, projection.no_color),
            footer,
        );
    }
    let mut spans = vec![];
    let mut selected_end = 0;
    let mut width = 0;
    for section in SECTIONS {
        let label = match section {
            WorkbenchSection::Terminal => "Terminal",
            WorkbenchSection::Editor => "Editor",
            WorkbenchSection::Subagents => "Subagents",
            WorkbenchSection::NewTool => unreachable!("chooser is not a section tab"),
        };
        let selected = section == projection.section;
        let style = if selected {
            theme::selected(projection.no_color)
        } else {
            theme::style(projection.no_color, theme::MUTED, theme::RAISED)
        };
        width += label.len() as u16 + 2;
        if selected {
            selected_end = width;
        }
        spans.push(Span::styled(format!(" {label} "), style));
        spans.push(Span::raw(" "));
        width += 1;
    }
    if area.height > 2 {
        let tabs_width = area.width.saturating_sub(2);
        frame.render_widget(
            Paragraph::new(Line::from(spans))
                .style(base)
                .scroll((0, selected_end.saturating_sub(tabs_width))),
            Rect::new(area.x.saturating_add(1), area.y + 1, tabs_width, 1),
        );
    }
    let body = body_area(area);
    match projection.section {
        WorkbenchSection::NewTool => {
            let mut chips = vec![];
            for (index, label) in ["Terminal T", "Editor E", "Subagents S"]
                .into_iter()
                .enumerate()
            {
                if index > 0 {
                    chips.push(Span::raw(" "));
                }
                let mut chip = widgets::chip(label, None, projection.no_color);
                if index == projection.chooser_selected {
                    chip.style = theme::selected(projection.no_color).bold();
                }
                chips.push(chip);
            }
            frame.render_widget(
                Paragraph::new(Line::from(chips).centered()).style(base),
                body,
            );
        }
        WorkbenchSection::Editor => {
            let layout = projection.dock.geometry(body);
            if let Some(area) = layout.files {
                files::draw(
                    frame,
                    area,
                    projection.files,
                    projection.no_color,
                    projection.focused && !terminal_focused,
                );
            }
            if let Some(area) = layout.terminal {
                terminal::draw(
                    frame,
                    area,
                    projection.terminals,
                    projection.no_color,
                    projection.focused && terminal_focused,
                );
            }
        }
        WorkbenchSection::Terminal => terminal::draw(
            frame,
            body,
            projection.terminals,
            projection.no_color,
            projection.focused,
        ),
        section => {
            extension(section, frame, body);
        }
    }
}

fn pane_border_style(no_color: bool, focused: bool) -> Style {
    let style = Style::default().fg(theme::color(
        no_color,
        if focused { theme::ACCENT } else { theme::LINE },
    ));
    if focused {
        style.add_modifier(Modifier::BOLD)
    } else {
        style
    }
}

fn body_area(area: Rect) -> Rect {
    Rect::new(
        area.x.saturating_add(1),
        area.y.saturating_add(2),
        area.width.saturating_sub(2),
        area.height.saturating_sub(4),
    )
}
