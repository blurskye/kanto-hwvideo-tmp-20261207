//! A project's editor: file tabs and code on the left, Explorer on the right.
//! The shared editor core owns each file's text and save conflicts.

pub mod explorer;
mod history;
pub mod input;
pub mod language;
pub mod panel;
pub mod popups;
pub mod problems;
mod quick_file;
pub mod status;
pub mod tabs;
pub mod terminal;
pub mod text_area;
pub mod tree;

use crate::settings::layout::outline_button;
use crate::{
    icons, net,
    session::Session,
    single_line::SingleLine,
    theme::{px, Theme},
};
use gpui::{
    canvas, div, prelude::*, AnyElement, Bounds, ClickEvent, Context, CursorStyle, Entity,
    FocusHandle, FontWeight, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Render, ScrollWheelEvent, SharedString, Subscription, Window,
};
use gpui::{hsla, point, BoxShadow, Point};
use kanto_client::{
    connection::ClientError, project_editor::EditorConnection, projects::ProjectConnection,
};
use kanto_contracts::projects::editor::{FileRevision, FileSnapshot, FileTarget, SaveOutcome};
use kanto_frontend_shared::{
    conversations::chips::ChipKind,
    editor::{Buffer, SaveTicket},
};
use std::cell::Cell;
use std::collections::{HashMap, VecDeque};
use std::ops::Range;
use std::rc::Rc;
use tabs::{FileKey, FileTabs};
use text_area::{CodeArea, Geometry};

/// The Explorer's width when the editor opens, and the range a drag may set it to.
const SIDE_START: f32 = 210.;
const SIDE_MIN: f32 = 160.;
const SIDE_MAX: f32 = 480.;
/// The height of the file tabs.
const TAB_HEIGHT: f32 = 36.;
const OPEN_FAILED: &str = "Couldn't open the file.";
const SAVE_FAILED: &str = "Couldn't save the file.";
const DISK_READ_FAILED: &str = "Couldn't read the file on disk.";

/// One open file: its text once it has loaded.
enum FileState {
    Loading,
    Ready(Box<Buffer>),
    NotOpened,
}

#[derive(Default)]
struct PendingSave {
    next: Option<SaveTicket>,
    close: bool,
}

/// A save that may have reached the disk: the file is checked there before it saves again.
struct SaveIssue {
    unconfirmed: Option<FileRevision>,
    review: DiskReview,
}

enum DiskReview {
    Needed,
    Reading,
    Inspecting(FileSnapshot),
}

impl SaveIssue {
    fn checkpoint_for_adoption(&self) -> Option<&FileSnapshot> {
        match self {
            Self {
                unconfirmed,
                review: DiskReview::Inspecting(file),
            } if unconfirmed.as_ref() != Some(&file.revision) => Some(file),
            _ => None,
        }
    }
}

/// One project's editor. It shows the project's files and the open files in tabs.
pub struct EditorTab {
    session: Session,
    project: String,
    in_chat: bool,
    /// The label from the runtime. Until it arrives, the tab shows the project id.
    label: Option<String>,
    focus: FocusHandle,
    files: FileTabs<FileState>,
    /// The Explorer's width in pixels. Dragging its edge changes it.
    side_width: f32,
    /// A drag on the Explorer's edge: the mouse x and the width when it began.
    resizing: Option<(f32, f32)>,
    /// A press in the code area that is still held.
    selecting: bool,
    /// The unsaved file whose close the user is asked about, with its open's number.
    close_prompt: Option<(FileKey, u64)>,
    deferred_closes: VecDeque<u64>,
    pending_saves: HashMap<u64, PendingSave>,
    save_issues: HashMap<u64, SaveIssue>,
    ime_selection: Option<Range<usize>>,
    /// A message for the user, such as a refused edit or a failed save.
    /// Where the code area was painted last.
    geometry: Cell<Option<Geometry>>,
    /// The caret's rectangle at the last paint, for the input method's candidate window.
    caret: Cell<Option<Bounds<Pixels>>>,
    /// The language state of each open file, by its open number.
    languages: HashMap<u64, language::Language>,
    /// Names this editor to the runtime: this process and a counter, unique to the editor.
    epoch: String,
    /// Where a definition sent the user, until that file is open: its path, line and column.
    pending_reveals: HashMap<u64, (u32, u32)>,
    /// Where the pointer was when its hover was asked for, in window coordinates.
    hover_anchor: Option<Point<Pixels>>,
    hover_target: Option<usize>,
    hover_wait: Option<gpui::Task<()>>,
    completion_scroll: gpui::ScrollHandle,
    /// The bottom panel: Problems and the Terminal.
    panel: panel::Panel,
    /// The terminal in the panel.
    terminal: Entity<terminal::TerminalView>,
    /// The Explorer listing the project's files.
    explorer: Entity<explorer::Explorer>,
    _explorer_events: Subscription,
    /// What the status bar knows about the repository.
    git: status::Git,
    history: history::History,
    /// The file tree's state. A narrow pane shows it only when asked for or with no file open,
    /// and opening a file puts it away; a wide one shows it until it is closed.
    tree: Tree,
    quick: Option<(Entity<quick_file::QuickFile>, Subscription)>,
    /// A file opened from the Explorer: the editor takes focus on its next draw, since a narrow
    /// pane puts the tree (and the row that had focus) away.
    focus_on_draw: bool,
}

impl EditorTab {
    pub(crate) fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    pub fn new(session: Session, project: String, cx: &mut Context<Self>) -> Self {
        Self::build(session, project, None, false, cx)
    }

    pub fn for_chat(
        session: Session,
        project: String,
        chat: Option<i64>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::build(session, project, chat, true, cx)
    }

    fn build(
        session: Session,
        project: String,
        chat: Option<i64>,
        in_chat: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let terminal = cx.new(|cx| {
            terminal::TerminalView::new(
                session.clone(),
                project.clone(),
                chat,
                "Open this project from a chat to use the terminal.",
                cx,
            )
        });
        let explorer = cx.new(|cx| explorer::Explorer::new(session.clone(), project.clone(), cx));
        let explorer_events = cx.subscribe(
            &explorer,
            |this, _, event: &explorer::ExplorerEvent, cx| match event {
                explorer::ExplorerEvent::Open(path) => {
                    this.open_path(path.clone(), cx);
                    this.focus_on_draw = true;
                }
            },
        );
        let picker = cx.new(|_| {
            crate::git_picker::GitPicker::new(
                session.connection.clone(),
                status::project_scope(&session, &project),
            )
        });
        let mut tab = Self {
            session,
            project: project.clone(),
            in_chat,
            label: None,
            focus: cx.focus_handle(),
            files: FileTabs::new(),
            side_width: SIDE_START,
            resizing: None,
            selecting: false,
            close_prompt: None,
            deferred_closes: VecDeque::new(),
            pending_saves: HashMap::new(),
            save_issues: HashMap::new(),
            ime_selection: None,
            geometry: Cell::new(None),
            caret: Cell::new(None),
            languages: HashMap::new(),
            epoch: language::new_epoch(),
            pending_reveals: HashMap::new(),
            hover_anchor: None,
            hover_target: None,
            hover_wait: None,
            completion_scroll: gpui::ScrollHandle::new(),
            panel: panel::Panel {
                open: false,
                tab: panel::PanelTab::Terminal,
                height: panel::DEFAULT_HEIGHT,
                bounds: Default::default(),
                available_height: Default::default(),
                drag: None,
            },
            terminal,
            explorer,
            _explorer_events: explorer_events,
            git: status::Git::new(picker, cx),
            history: history::History::default(),
            tree: Tree::default(),
            quick: None,
            focus_on_draw: false,
        };
        cx.on_release(Self::close_documents_on_release).detach();
        cx.observe_global::<language::LanguageSettingsChanged>(Self::language_settings_changed)
            .detach();
        tab.load_label(cx);
        tab.load_branch(cx);
        tab
    }

    /// The tab's title: the project's label, or its id until the label arrives.
    pub fn title(&self) -> String {
        self.label.clone().unwrap_or_else(|| self.project.clone())
    }

    fn load_label(&mut self, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        let project = self.project.clone();
        net::run(
            cx,
            async move {
                let projects = connection
                    .projects()
                    .await
                    .map_err(|_| "Couldn't load the projects.".to_owned())?;
                Ok(projects
                    .into_iter()
                    .find(|directory| directory.id == project)
                    .map(|directory| directory.label))
            },
            |tab, result, cx| {
                if let Ok(label) = result {
                    tab.label = label;
                }
                cx.notify();
            },
        );
    }

    /// Open a file in a tab, or focus its tab when it is already open. A new tab loads the file.
    pub fn open_path(&mut self, path: String, cx: &mut Context<Self>) {
        // The folders above the file open, so its row shows in the Explorer.
        self.explorer
            .update(cx, |explorer, cx| explorer.reveal(&path, cx));
        let key = FileKey {
            project: self.project.clone(),
            path,
        };
        if self.files.active() != self.files.position(&key) {
            self.leave_file(cx);
        }
        let index = self.files.open_or_focus(key, || FileState::NotOpened);
        self.tree.shown_narrow = false;
        self.load_unopened(index, cx);
        self.drive(cx);
        cx.notify();
    }

    fn load_unopened(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some((key, FileState::NotOpened)), Some(number)) =
            (self.files.get(index), self.files.number(index))
        else {
            return;
        };
        let key = key.clone();
        *self.files.get_mut(index).unwrap() = FileState::Loading;
        let target = FileTarget {
            project_directory_id: key.project.clone(),
            path: key.path.clone(),
        };
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                explorer::retry_read(|| connection.open_file(target.clone()))
                    .await
                    .map_err(|_| OPEN_FAILED.to_owned())
            },
            move |tab, result, cx| tab.file_loaded(key, number, result, cx),
        );
    }

    fn file_loaded(
        &mut self,
        key: FileKey,
        number: u64,
        result: Result<FileSnapshot, String>,
        cx: &mut Context<Self>,
    ) {
        let Some(index) = self.files.position_of(&key, number) else {
            return;
        };
        let Some(state) = self.files.get_mut(index) else {
            return;
        };
        if !matches!(state, FileState::Loading) {
            return;
        }
        *state = match result.map(Buffer::open) {
            Ok(Ok(buffer)) => FileState::Ready(Box::new(buffer)),
            _ => {
                crate::toast::show(OPEN_FAILED, cx);
                FileState::NotOpened
            }
        };
        self.start_language(number, cx);
        self.apply_pending_reveal(number, cx);
        cx.notify();
    }

    fn activate_file(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.files.active() != Some(index) {
            self.leave_file(cx);
        }
        self.files.activate(index);
        self.load_unopened(index, cx);
        self.drive(cx);
        cx.notify();
    }

    fn first_unsaved_file(&self) -> Option<usize> {
        self.files
            .iter()
            .enumerate()
            .position(|(index, (_, state))| {
                let Some(number) = self.files.number(index) else {
                    return false;
                };
                matches!(state, FileState::Ready(buffer) if buffer.dirty() || buffer.composing())
                    || self.pending_saves.contains_key(&number)
                    || self.needs_disk_review(number)
            })
    }

    pub(crate) fn has_unsaved_files(&self) -> bool {
        self.first_unsaved_file().is_some()
    }

    pub(crate) fn prompt_unsaved_file(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(index) = self.first_unsaved_file() {
            self.activate_file(index, cx);
            self.close_file(index, window, cx);
        }
    }

    fn leave_file(&mut self, cx: &mut Context<Self>) {
        self.cancel_preedit();
        self.dismiss_popups(cx);
    }

    /// Close a file's tab. A file with unsaved changes asks first, through the close prompt.
    fn close_file(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.focus(window);
        self.request_file_close(index, cx);
        cx.notify();
    }

    fn request_file_close(&mut self, index: usize, cx: &mut Context<Self>) {
        let (Some(number), Some((key, state))) = (self.files.number(index), self.files.get(index))
        else {
            return;
        };
        if let Some(save) = self.pending_saves.get_mut(&number) {
            save.close = true;
        } else if matches!(state, FileState::Ready(buffer) if buffer.dirty() || buffer.composing())
            || self.needs_disk_review(number)
        {
            if let Some((_, prompted)) = &self.close_prompt {
                if *prompted != number && !self.deferred_closes.contains(&number) {
                    self.deferred_closes.push_back(number);
                }
            } else {
                self.close_prompt = Some((key.clone(), number));
            }
        } else {
            self.remove_open(index, cx);
        }
    }

    fn recheck_deferred_closes(&mut self, cx: &mut Context<Self>) {
        while self.close_prompt.is_none() {
            let Some(number) = self.deferred_closes.pop_front() else {
                break;
            };
            if let Some(index) = self.files.index_of(number) {
                self.request_file_close(index, cx);
            }
        }
    }

    /// Remove an open file from the tabs, and close its document in the runtime.
    fn remove_open(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.files.active() == Some(index) {
            self.leave_file(cx);
        }
        if let Some(number) = self.files.number(index) {
            self.pending_reveals.remove(&number);
            self.save_issues.remove(&number);
            self.close_language(number, cx);
        }
        self.files.close(index);
        self.drive(cx);
    }

    /// Close the open with `key` and `number`, if it is still in the tabs.
    fn close_open(&mut self, key: &FileKey, number: u64, cx: &mut Context<Self>) {
        if let Some(index) = self.files.position_of(key, number) {
            self.remove_open(index, cx);
        }
    }

    /// The prompt's Save: save the file, and close its tab once the save is confirmed.
    fn save_and_close(&mut self, cx: &mut Context<Self>) {
        let Some((key, number)) = self.close_prompt.take() else {
            return;
        };
        if let Some(index) = self.files.position_of(&key, number) {
            self.save_file(index, true, cx);
        }
        self.recheck_deferred_closes(cx);
        cx.notify();
    }

    /// The prompt's Don't save: close the tab and drop its changes.
    fn discard_and_close(&mut self, cx: &mut Context<Self>) {
        if let Some((key, number)) = self.close_prompt.take() {
            self.close_open(&key, number, cx);
        }
        self.recheck_deferred_closes(cx);
        cx.notify();
    }

    /// The prompt's Cancel, and Escape: keep the file open.
    fn cancel_close(&mut self, cx: &mut Context<Self>) {
        self.close_prompt = None;
        self.recheck_deferred_closes(cx);
        cx.notify();
    }

    /// The prompt shown before a file with unsaved changes closes. It stays until a button is
    /// pressed, and the scrim keeps clicks from reaching the file behind it.
    fn close_prompt_layer(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (key, number) = self.close_prompt.as_ref()?;
        self.files.position_of(key, *number)?;
        let name = file_name(&key.path).to_owned();
        let save = div()
            .id("editor-prompt-save")
            .h(px(32.))
            .px(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(theme.primary)
            .text_size(px(13.))
            .text_color(theme.on_primary)
            .cursor_pointer()
            .child("Save")
            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save_and_close(cx)));
        let card = div()
            .w(px(380.))
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(12.))
            .rounded(px(10.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.raised)
            .shadow(vec![BoxShadow {
                color: hsla(0., 0., 0., 0.18),
                offset: point(px(0.), px(12.)),
                blur_radius: px(32.),
                spread_radius: px(0.),
            }])
            .child(div().text_size(px(13.)).child(format!(
                "Do you want to save the changes you made to {name}?"
            )))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(theme.muted)
                    .child("Your changes will be lost if you don't save them."),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        outline_button("editor-prompt-cancel", "Cancel", theme).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_close(cx)),
                        ),
                    )
                    .child(
                        outline_button("editor-prompt-discard", "Don't save", theme).on_click(
                            cx.listener(|this, _: &ClickEvent, _, cx| this.discard_and_close(cx)),
                        ),
                    )
                    .child(save),
            );
        Some(
            div()
                .absolute()
                .top(px(0.))
                .left(px(0.))
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .bg(hsla(0., 0., 0., 0.18))
                .occlude()
                .child(card)
                .into_any_element(),
        )
    }

    /// Save the active file through the runtime. The buffer takes the saved text only when the
    /// runtime confirms it.
    fn save_active(&mut self, cx: &mut Context<Self>) {
        if self.close_prompt.is_some() {
            return;
        }
        if let Some(index) = self.files.active() {
            self.save_file(index, false, cx);
        }
    }

    /// Save the requested snapshot, or keep it for after the current write settles.
    fn save_file(&mut self, index: usize, then_close: bool, cx: &mut Context<Self>) {
        let (Some(number), Some((key, FileState::Ready(buffer)))) =
            (self.files.number(index), self.files.get(index))
        else {
            return;
        };
        if self.needs_disk_review(number) {
            self.activate_file(index, cx);
            return;
        }
        let key = key.clone();
        let Ok(ticket) = buffer.save_ticket() else {
            crate::toast::show(SAVE_FAILED, cx);
            return;
        };
        if let Some(save) = self.pending_saves.get_mut(&number) {
            save.next = Some(ticket);
            save.close |= then_close;
        } else {
            self.send_save(key, number, ticket, then_close, cx);
        }
    }

    fn send_save(
        &mut self,
        key: FileKey,
        number: u64,
        ticket: SaveTicket,
        close: bool,
        cx: &mut Context<Self>,
    ) {
        self.save_issues.remove(&number);
        self.pending_saves
            .insert(number, PendingSave { next: None, close });
        let request = ticket.request.clone();
        let connection = self.session.connection.clone();
        let pending = net::spawn(cx, async move { connection.save_file(request).await });
        cx.spawn(async move |this, cx| {
            let result = pending.await;
            let _ = this.update(cx, |tab, cx| tab.save_done(key, number, ticket, result, cx));
        })
        .detach();
        cx.notify();
    }

    fn save_done(
        &mut self,
        key: FileKey,
        number: u64,
        ticket: SaveTicket,
        result: Result<SaveOutcome, ClientError>,
        cx: &mut Context<Self>,
    ) {
        let Some(pending) = self.pending_saves.remove(&number) else {
            return;
        };
        let Some(index) = self.files.position_of(&key, number) else {
            return;
        };
        match result {
            Ok(SaveOutcome::Saved { file })
                if self
                    .buffer_for(&key, number)
                    .is_some_and(|buffer| buffer.acknowledge(&ticket, &file)) =>
            {
                if let Some(mut next) = pending.next {
                    if next.content_id != ticket.content_id {
                        next.request.expected_revision = file.revision;
                        self.send_save(key, number, next, pending.close, cx);
                        return;
                    }
                }
                if pending.close {
                    self.request_file_close(index, cx);
                }
            }
            Err(error) if error.definitely_rejected() => crate::toast::show(SAVE_FAILED, cx),
            result => {
                // A read of the old revision cannot rule out a write still in flight.
                let unconfirmed = (!matches!(result, Ok(SaveOutcome::Conflict { .. })))
                    .then_some(ticket.request.expected_revision);
                self.save_issues.insert(
                    number,
                    SaveIssue {
                        unconfirmed,
                        review: DiskReview::Needed,
                    },
                );
            }
        }
        cx.notify();
    }

    fn needs_disk_review(&self, number: u64) -> bool {
        self.save_issues.contains_key(&number)
    }

    fn reviewing_disk(&self) -> bool {
        matches!(
            self.active_number()
                .and_then(|number| self.save_issues.get(&number)),
            Some(SaveIssue {
                review: DiskReview::Inspecting(_),
                ..
            })
        )
    }

    fn read_disk_for_review(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(number), Some(buffer)) = (self.active_number(), self.active_buffer()) else {
            return;
        };
        let target = buffer.target.clone();
        let Some(SaveIssue { review, .. }) = self.save_issues.get_mut(&number) else {
            return;
        };
        if !matches!(review, DiskReview::Needed) {
            return;
        }
        *review = DiskReview::Reading;
        self.focus(window);
        self.cancel_preedit();
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                connection
                    .open_file(target)
                    .await
                    .map_err(|_| OPEN_FAILED.to_owned())
            },
            move |tab, result, cx| {
                let Some(SaveIssue { review, .. }) = tab.save_issues.get_mut(&number) else {
                    return;
                };
                if !matches!(review, DiskReview::Reading) {
                    return;
                }
                let inspecting = result.is_ok();
                *review = match result {
                    Ok(file) => DiskReview::Inspecting(file),
                    Err(_) => {
                        crate::toast::show(DISK_READ_FAILED, cx);
                        DiskReview::Needed
                    }
                };
                if inspecting && tab.active_number() == Some(number) {
                    tab.cancel_preedit();
                    tab.end_drag();
                    tab.dismiss_popups(cx);
                }
                cx.notify();
            },
        );
        cx.notify();
    }

    fn adopt_disk_checkpoint(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(number) = self.active_number() else {
            return false;
        };
        let Some(issue) = self.save_issues.remove(&number) else {
            return false;
        };
        if issue.checkpoint_for_adoption().is_some_and(|file| {
            self.apply(
                |buffer| buffer.adopt_checkpoint(buffer.revision(), file),
                cx,
            )
        }) {
            true
        } else {
            self.save_issues.insert(number, issue);
            false
        }
    }

    fn cancel_disk_review(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(number) = self.active_number() else {
            return false;
        };
        let Some(SaveIssue { review, .. }) = self.save_issues.get_mut(&number) else {
            return false;
        };
        if !matches!(review, DiskReview::Inspecting(_)) {
            return false;
        }
        *review = DiskReview::Needed;
        self.focus(window);
        cx.notify();
        true
    }

    fn disk_review(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let issue = self.save_issues.get(&self.active_number()?)?;
        let SaveIssue {
            review: DiskReview::Inspecting(file),
            ..
        } = issue
        else {
            return None;
        };
        let can_adopt = issue.checkpoint_for_adoption().is_some();
        let draft = self.active_buffer()?.source();
        let pane = |id: &'static str, title: &'static str, text: String| {
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(title)
                .child(
                    div()
                        .id(id)
                        .flex_1()
                        .min_h_0()
                        .overflow_scroll()
                        .whitespace_nowrap()
                        .child(text),
                )
        };
        Some(
            div()
                .size_full()
                .flex()
                .flex_col()
                .gap(px(8.))
                .p(px(12.))
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .gap(px(12.))
                        .child(pane("editor-review-disk", "On disk", file.content.clone()))
                        .child(pane("editor-review-draft", "Your draft", draft)),
                )
                .child(
                    div()
                        .flex_none()
                        .flex()
                        .gap(px(8.))
                        .child(
                            outline_button("editor-review-cancel", "Cancel", theme).on_click(
                                cx.listener(|this, _: &ClickEvent, window, cx| {
                                    this.cancel_disk_review(window, cx);
                                }),
                            ),
                        )
                        .items_center()
                        .when(can_adopt, |row| {
                            row.child(
                                outline_button(
                                    "editor-review-adopt",
                                    "Keep draft and allow saving",
                                    theme,
                                )
                                .on_click(cx.listener(
                                    |this, _: &ClickEvent, window, cx| {
                                        if this.adopt_disk_checkpoint(cx) {
                                            this.focus(window);
                                        }
                                    },
                                )),
                            )
                        })
                        .when(!can_adopt, |row| {
                            row.child("The save is still unconfirmed.")
                        }),
                )
                .into_any_element(),
        )
    }

    fn buffer_for(&mut self, key: &FileKey, number: u64) -> Option<&mut Buffer> {
        let index = self.files.position_of(key, number)?;
        match self.files.get_mut(index)? {
            FileState::Ready(buffer) => Some(&mut **buffer),
            _ => None,
        }
    }

    /// The buffer of the active file, once its text has loaded.
    fn active_buffer(&self) -> Option<&Buffer> {
        let index = self.files.active()?;
        match self.files.get(index)?.1 {
            FileState::Ready(buffer) => Some(&**buffer),
            _ => None,
        }
    }

    fn active_buffer_mut(&mut self) -> Option<&mut Buffer> {
        let index = self.files.active()?;
        match self.files.get_mut(index)? {
            FileState::Ready(buffer) => Some(&mut **buffer),
            _ => None,
        }
    }

    fn active_state(&self) -> Option<&FileState> {
        let index = self.files.active()?;
        self.files.get(index).map(|(_, state)| state)
    }

    fn active_file_path(&self) -> Option<String> {
        let index = self.files.active()?;
        self.files.get(index).map(|(key, _)| key.path.clone())
    }

    pub(crate) fn selection_for_chat(&self, window: &Window, cx: &gpui::App) -> Option<ChipKind> {
        if !self.in_chat {
            return None;
        }
        if self.panel.visible_height().is_some() && self.panel.tab == panel::PanelTab::Terminal {
            if let Some(chip) = self.terminal.read(cx).selection_for_chat(window) {
                return Some(chip);
            }
        }
        if !self.focus.is_focused(window) || self.quick.is_some() || self.close_prompt.is_some() {
            return None;
        }
        editor_chip(self.active_file_path()?, self.active_buffer()?)
    }

    /// Place the pill at the end of the selection's last line, or below wide code.
    fn selection_pill_position(&self, window: &Window) -> Option<Point<Pixels>> {
        if !self.in_chat
            || self.selecting
            || !self.focus.is_focused(window)
            || self.quick.is_some()
            || self.close_prompt.is_some()
        {
            return None;
        }
        let geometry = self.geometry.get()?;
        let buffer = self.active_buffer()?;
        let (range, _, last) = editor_range(buffer)?;
        if buffer.slice(range).trim().is_empty()
            || last < buffer.view.top_line
            || last >= buffer.view.top_line + geometry.rows
        {
            return None;
        }
        let right = geometry.bounds.size.width - px(202.);
        if right < px(8.) {
            return None;
        }
        let text_end = |row: usize| {
            let cols = (row.saturating_sub(1)..=row.saturating_add(1).min(buffer.line_count() - 1))
                .map(|line| {
                    text_area::expand_tabs(&buffer.slice(buffer.line_range(line)))
                        .chars()
                        .count()
                })
                .max()
                .unwrap_or(0)
                .saturating_sub(buffer.view.left_column);
            geometry.text_left - geometry.bounds.left()
                + geometry.char_width * cols as f32
                + px(12.)
        };
        let visible_end = buffer.view.top_line + geometry.rows;
        let row = (last..visible_end).find(|row| text_end(*row) <= right)?;
        let x = if row == last { text_end(row) } else { right };
        let y = geometry.line_height
            * ((row - buffer.view.top_line) as f32 - buffer.view.top_fraction as f32 + 0.5)
            - px(14.);
        Some(point(
            x,
            y.clamp(px(0.), (geometry.bounds.size.height - px(28.)).max(px(0.))),
        ))
    }

    /// The lines the code area shows, from its last paint.
    fn rows(&self) -> usize {
        self.geometry.get().map_or(1, |geometry| geometry.rows)
    }

    /// The text columns the code area shows, from its last paint.
    fn columns(&self) -> usize {
        self.geometry.get().map_or(80, |geometry| geometry.columns)
    }

    fn start_resize(&mut self, event: &MouseDownEvent) {
        self.resizing = Some((f32::from(event.position.x), self.side_width));
    }

    /// While the mouse is held, it resizes the Explorer or extends a text selection.
    fn drag_move(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            // The button went up outside the editor, so the drag is over.
            self.end_drag();
            return;
        }
        if self.drag_panel(event, cx) {
            return;
        }
        if let Some((start_x, start_width)) = self.resizing {
            let width = start_width
                - (f32::from(event.position.x) - start_x) / crate::settings::prefs::scale_factor();
            self.side_width = width.clamp(SIDE_MIN, SIDE_MAX);
            cx.notify();
        } else {
            self.drag_selection(event.position, cx);
        }
    }

    fn finish_pointer(&mut self, cx: &mut Context<Self>) {
        let selecting = self.selecting;
        self.end_drag();
        if selecting {
            cx.notify();
        }
    }

    fn end_drag(&mut self) {
        self.resizing = None;
        self.selecting = false;
        self.end_panel_drag();
    }

    fn dismiss_quick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.quick = None;
        self.focus(window);
        cx.notify();
    }

    fn open_quick(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_preedit();
        let session = self.session.clone();
        let project = self.project.clone();
        let quick = cx.new(|cx| quick_file::QuickFile::new(session, project, cx));
        let subscription = cx.subscribe_in(&quick, window, |this, _, event, window, cx| {
            if let quick_file::QuickFileEvent::Open(path) = event {
                this.open_path(path.clone(), cx);
            }
            this.dismiss_quick(window, cx);
        });
        self.quick = Some((quick, subscription));
        cx.notify();
    }

    fn explorer(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let list = div().flex_1().min_h_0().child(if self.history.shown {
            self.history_view(theme, cx)
        } else {
            crate::panes::region(
                &self.explorer.read(cx).focus_handle(),
                crate::panes::Kind::Plain,
                theme.accent,
                div().size_full().child(self.explorer.clone()),
            )
            .into_any_element()
        });
        let panel = div()
            .flex_none()
            .w(px(self.side_width))
            .h_full()
            .flex()
            .flex_col()
            .bg(theme.bg)
            .child(
                div()
                    .flex_none()
                    .h(px(TAB_HEIGHT))
                    .flex()
                    .items_center()
                    .px(px(8.))
                    .border_b_1()
                    .border_color(theme.line)
                    .bg(theme.content)
                    .text_size(px(12.))
                    .children([(true, "History"), (false, "Explorer")].into_iter().map(
                        |(history, label)| {
                            div()
                                .id(if history {
                                    "editor-show-history"
                                } else {
                                    "editor-show-explorer"
                                })
                                .px(px(8.))
                                .py(px(3.))
                                .rounded(px(5.))
                                .text_color(if self.history.shown == history {
                                    theme.text
                                } else {
                                    theme.muted
                                })
                                .when(self.history.shown == history, |s| s.bg(theme.selected))
                                .cursor_pointer()
                                .hover(move |s| s.bg(theme.hover))
                                .child(label)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.show_history(history, cx)
                                }))
                        },
                    )),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .px(px(6.))
                    .gap(px(1.))
                    .text_size(px(11.))
                    .when(!self.history.shown, |tools| {
                        tools
                            .child(
                                div()
                                    .id("editor-collapse-folders")
                                    .size(px(24.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.hover))
                                    .child(icons::icon(icons::TOOL_LIST, px(14.), theme.secondary))
                                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                        this.explorer.update(cx, |tree, cx| tree.collapse(cx))
                                    })),
                            )
                            .child(
                                div()
                                    .id("editor-go-to-file")
                                    .size(px(24.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.hover))
                                    .child(icons::icon(icons::SEARCH, px(14.), theme.secondary))
                                    .on_click(cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.open_quick(window, cx)
                                    })),
                            )
                            .child(div().flex_1())
                            .child(self.branch_menu(theme, cx))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .h(px(28.))
                    .px(px(14.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(!self.history.shown, |row| {
                        row.child(icons::icon(icons::CHEVRON_DOWN, px(12.), theme.muted))
                            .child(icons::icon(icons::TOOL_OTHER, px(14.), theme.secondary))
                            .child(self.title().to_uppercase())
                    }),
            )
            .child(list)
            .when(self.panel.controls_fit(), |panel| {
                panel.child(
                    div()
                        .flex_none()
                        .h(px(36.))
                        .flex()
                        .items_center()
                        .justify_end()
                        .pr(px(8.))
                        .child(self.terminal_toggle(theme, cx)),
                )
            });
        let handle = div()
            .id("editor-resize")
            .flex_none()
            .w(px(1.))
            .h_full()
            .cursor(CursorStyle::ResizeLeftRight)
            .hover(move |style| style.bg(theme.line))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, _| this.start_resize(event)),
            );
        div()
            .flex_none()
            .h_full()
            .flex()
            .flex_row()
            .child(handle)
            .child(panel)
    }

    fn file_column(
        &self,
        theme: Theme,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let mut column = div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .child(self.file_tabs(theme, cx))
            .child(div().flex_none().h(px(1.)).w_full().bg(theme.line));
        let issue = self
            .active_number()
            .and_then(|number| self.save_issues.get(&number));
        let notice = issue.and_then(|issue| match issue.review {
            DiskReview::Needed => Some("Check the file on disk before saving."),
            DiskReview::Reading => Some("Reading the file on disk…"),
            DiskReview::Inspecting(_) => None,
        });
        if let Some(notice) = notice {
            column = column.child(
                div()
                    .flex_none()
                    .min_h(px(28.))
                    .flex()
                    .items_center()
                    .px(px(12.))
                    .py(px(4.))
                    .text_size(px(12.))
                    .text_color(theme.danger)
                    .child(notice)
                    .when(
                        matches!(
                            issue,
                            Some(SaveIssue {
                                review: DiskReview::Needed,
                                ..
                            })
                        ),
                        |row| {
                            row.gap(px(8.)).child(
                                outline_button("editor-compare", "Compare", theme).on_click(
                                    cx.listener(|this, _: &ClickEvent, window, cx| {
                                        this.read_disk_for_review(window, cx)
                                    }),
                                ),
                            )
                        },
                    ),
            );
        }
        let mut workspace = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(self.measure_panel_space(cx))
            .child(crate::panes::exact_region(
                &self.focus,
                theme.accent,
                div().flex_1().min_h_0().child(
                    self.disk_review(theme, cx)
                        .unwrap_or_else(|| self.body(theme, window, cx)),
                ),
            ))
            .child(self.status_bar(theme, cx));
        if let Some(height) = self.panel.visible_height() {
            workspace = workspace.child(self.panel_view(height, theme, cx));
        }
        column = column.child(workspace);
        column = column.when_some(self.quick.as_ref(), |column, (quick, _)| {
            column.child(
                div()
                    .absolute()
                    .inset_0()
                    .occlude()
                    .child(
                        div()
                            .id("quick-file-backdrop")
                            .absolute()
                            .inset_0()
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(|this, _: &MouseDownEvent, window, cx| {
                                    this.dismiss_quick(window, cx)
                                }),
                            ),
                    )
                    .child(
                        div()
                            .absolute()
                            .top(px(40.))
                            .left(px(12.))
                            .right(px(12.))
                            .child(quick.clone()),
                    ),
            )
        });
        column.when_some(self.close_prompt_layer(theme, cx), |column, layer| {
            column.child(layer)
        })
    }

    fn file_tabs(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let active = self.files.active();
        let mut strip = div()
            .id("editor-file-tabs")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_row()
            .overflow_x_hidden();
        for (index, (key, state)) in self.files.iter().enumerate() {
            let selected = active == Some(index);
            let dirty = matches!(state, FileState::Ready(buffer) if buffer.dirty());
            let name = file_name(&key.path).to_owned();
            let text_color = if selected { theme.text } else { theme.muted };
            let group = SharedString::from(format!("editor-file-{index}"));
            // Unsaved edits keep their dot beside the name, independent of the close control.
            let mut close = div()
                .id(SharedString::from(format!("editor-file-close-{index}")))
                .absolute()
                .top(px(7.))
                .left(px(3.))
                .w(px(22.))
                .h(px(22.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(move |style| style.bg(theme.hover))
                .child(icons::icon(icons::CLOSE, px(12.), text_color))
                .on_click(cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.close_file(index, window, cx)
                }));
            if !selected {
                close = close.invisible();
            }
            let close = close.group_hover(group.clone(), |style| style.visible());
            let slot = div()
                .relative()
                .flex_none()
                .w(px(28.))
                .h_full()
                .child(close);
            let select = div()
                .id(SharedString::from(format!("editor-file-select-{index}")))
                .flex_1()
                .min_w_0()
                .h_full()
                .flex()
                .flex_row()
                .items_center()
                .pl(px(11.))
                .gap(px(7.))
                .cursor_pointer()
                .hover(move |style| style.bg(theme.hover))
                .child(icons::icon(
                    explorer::file_icon(&key.path),
                    px(14.),
                    explorer::file_color(&key.path, theme),
                ))
                .child(div().min_w_0().single_line().child(name))
                .when(dirty, |tab| {
                    tab.child(div().size(px(7.)).rounded_full().bg(theme.accent))
                })
                .on_click(
                    cx.listener(move |this, _: &ClickEvent, _, cx| this.activate_file(index, cx)),
                );
            strip = strip.child(
                div()
                    .id(SharedString::from(format!("editor-file-{index}")))
                    .group(group)
                    .flex_none()
                    .min_w(px(120.))
                    .max_w(px(220.))
                    .h_full()
                    .flex()
                    .flex_row()
                    .border_r_1()
                    .border_color(theme.line)
                    .text_color(text_color)
                    .when(selected, |tab| {
                        tab.bg(theme.selected)
                            .border_b(px(2.))
                            .border_color(theme.accent)
                    })
                    .child(select)
                    .child(slot),
            );
        }
        div()
            .flex_none()
            .h(px(TAB_HEIGHT))
            .flex()
            .items_center()
            .bg(theme.content)
            .child(strip)
            .when(!self.panel.controls_fit(), |bar| {
                bar.child(div().flex_none().child(self.terminal_toggle(theme, cx)))
            })
            .child(
                div()
                    .id("editor-toggle-tree")
                    .size(px(28.))
                    .rounded(px(6.))
                    .when(self.tree_shown(), |button| button.bg(theme.selected))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(move |s| s.bg(theme.hover))
                    .child(icons::icon(icons::PANEL, px(14.), theme.secondary))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.toggle_tree(cx))),
            )
    }

    /// The area under the tabs: the code, or the empty editor.
    fn body(&self, theme: Theme, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        match self.active_state() {
            Some(FileState::Ready(_)) => {
                let code = CodeArea {
                    editor: cx.entity(),
                    focus: self.focus.clone(),
                };
                let area =
                    div()
                        .id("editor-code-area")
                        .size_full()
                        .relative()
                        .cursor(CursorStyle::IBeam)
                        .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                            if !*hovered {
                                this.clear_hover(cx);
                            }
                        }))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, event: &MouseDownEvent, window, cx| {
                                this.press_text(event, window, cx)
                            }),
                        )
                        .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                            this.hover_text(event, cx)
                        }))
                        .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, _, cx| {
                            this.scroll_text(event, cx)
                        }))
                        .child(code)
                        .children(self.selection_pill_position(window).map(|at| {
                            div()
                                .absolute()
                                .left(at.x)
                                .top(at.y)
                                .child(crate::chat::surface_selection_pill(theme))
                        }));
                area.when_some(self.hover_popup(theme), |area, popup| area.child(popup))
                    .when_some(self.completion_popup(theme, cx), |area, popup| {
                        area.child(popup)
                    })
                    .into_any_element()
            }
            Some(FileState::Loading) => crate::motion::loading("Opening file", theme)
                .size_full()
                .into_any_element(),
            Some(FileState::NotOpened) => div().into_any_element(),
            None => div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .p(px(24.))
                .child(div().text_size(px(14.)).child("No file open"))
                .child(
                    outline_button(("editor-empty-search", 0usize), "Go to file…", theme).on_click(
                        cx.listener(|this, _: &ClickEvent, window, cx| this.open_quick(window, cx)),
                    ),
                )
                .into_any_element(),
        }
    }
}

/// A pane at most this wide shows the file tree only on request.
const NARROW_PANE: f32 = 600.;

#[derive(Default)]
struct Tree {
    /// The pane's width at the last paint.
    width: Rc<Cell<Pixels>>,
    /// Asked for in a narrow pane.
    shown_narrow: bool,
    /// Closed in a wide pane.
    hidden_wide: bool,
}

impl EditorTab {
    fn narrow_pane(&self) -> bool {
        let width = self.tree.width.get();
        width > px(0.) && width <= px(NARROW_PANE)
    }

    pub(super) fn tree_shown(&self) -> bool {
        if self.narrow_pane() {
            self.tree.shown_narrow || self.files.active().is_none()
        } else {
            !self.tree.hidden_wide
        }
    }

    /// The leader's Editor keys (mock leaderGroups), under the rules of the Files button, Go to
    /// file, the file tabs and the Terminal button.
    pub(crate) fn leader_command(
        &mut self,
        command: crate::navigation::Command,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        use crate::navigation::Command;
        let blocked = self.quick.is_some() || self.close_prompt.is_some();
        match command {
            Command::Files => {
                // A narrow pane with no file open always shows the tree.
                if self.narrow_pane() && self.files.active().is_none() {
                    return;
                }
                self.toggle_tree(cx);
                if self.tree_shown() {
                    self.explorer.read(cx).focus(window);
                } else {
                    self.focus(window);
                }
            }
            Command::GoToFile if !blocked => self.open_quick(window, cx),
            Command::PreviousFile | Command::NextFile if !blocked => {
                let count = self.files.iter().count();
                let Some(at) = self.files.active().filter(|_| count > 1) else {
                    return;
                };
                let next = if command == Command::PreviousFile {
                    (at + count - 1) % count
                } else {
                    (at + 1) % count
                };
                self.activate_file(next, cx);
                self.focus(window);
            }
            Command::CloseFile if !blocked => {
                if let Some(index) = self.files.active() {
                    self.close_file(index, window, cx);
                }
            }
            Command::TerminalBelow => self.toggle_terminal_below(window, cx),
            _ => {}
        }
    }

    pub(super) fn toggle_tree(&mut self, cx: &mut Context<Self>) {
        if self.narrow_pane() {
            self.tree.shown_narrow = !self.tree.shown_narrow;
        } else {
            self.tree.hidden_wide = !self.tree.hidden_wide;
        }
        cx.notify();
    }

    /// Note the pane's width; crossing the narrow line draws again with or without the tree.
    fn measure_width(&self, cx: &Context<Self>) -> impl IntoElement {
        let width = self.tree.width.clone();
        let editor = cx.entity().downgrade();
        canvas(
            move |bounds, window, _| {
                let narrow = |width: Pixels| width > px(0.) && width <= px(NARROW_PANE);
                let previous = width.replace(bounds.size.width);
                if narrow(previous) != narrow(bounds.size.width) {
                    window.on_next_frame(move |_, cx| {
                        let _ = editor.update(cx, |_, cx| cx.notify());
                    });
                }
            },
            |_, _, _, _| {},
        )
        .absolute()
        .size_full()
    }
}

impl Render for EditorTab {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drive_rendered_diagnostics(cx);
        if std::mem::take(&mut self.focus_on_draw) {
            self.focus(window);
        }
        let theme = Theme::for_appearance(window.appearance());
        let active = self.active_file_path();
        self.explorer
            .update(cx, |explorer, cx| explorer.set_active(active, cx));
        let root = div()
            .id("editor-tab")
            .key_context("CodeEditor")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .text_size(px(13.))
            .text_color(theme.text)
            .on_mouse_move(
                cx.listener(|this, event: &MouseMoveEvent, _, cx| this.drag_move(event, cx)),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.finish_pointer(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, cx| this.finish_pointer(cx)),
            );
        let workspace = div()
            .relative()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_row()
            .child(self.file_column(theme, window, cx))
            .when(self.tree_shown(), |row| row.child(self.explorer(theme, cx)))
            .child(self.measure_width(cx));
        input::bind_actions(root, self.reviewing_disk(), cx).child(workspace)
    }
}

fn editor_range(buffer: &Buffer) -> Option<(std::ops::Range<usize>, usize, usize)> {
    let range = buffer.selections().first()?.range();
    if range.is_empty() {
        return None;
    }
    let (first, _) = buffer.position(range.start);
    let (end, column) = buffer.position(range.end);
    let last = if column == 0 && end > first {
        end - 1
    } else {
        end
    };
    Some((range, first, last))
}

fn editor_chip(path: String, buffer: &Buffer) -> Option<ChipKind> {
    let (range, first, last) = editor_range(buffer)?;
    let text = buffer.slice(range);
    if text.trim().is_empty() {
        return None;
    }
    Some(ChipKind::Editor {
        path,
        lines: Some((first as u32 + 1, last as u32 + 1)),
        text,
        note: String::new(),
    })
}

/// The last part of a path: the name a file tab shows.
fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::http::HttpConnection;

    pub(super) fn with_editor_file(
        cx: &mut gpui::TestAppContext,
        test: impl FnOnce(&mut EditorTab, &mut Context<EditorTab>),
    ) {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| {
            cx.set_global(net::Runtime(RUNTIME.handle().clone()));
            crate::toast::install(cx);
        });
        cx.new(|cx| {
            let mut tab = EditorTab::new(
                Session {
                    machine: None,
                    runtime_id: "test".into(),
                    connection: HttpConnection::new("http://localhost:9", "test-token")
                        .unwrap()
                        .into(),
                },
                "project".into(),
                cx,
            );
            let target = FileTarget {
                project_directory_id: tab.project.clone(),
                path: "main.rs".into(),
            };
            let mut buffer = Buffer::open(FileSnapshot {
                target: target.clone(),
                revision: FileRevision("0".repeat(64)),
                content: String::new(),
            })
            .unwrap();
            buffer.insert(buffer.revision(), "draft").unwrap();
            tab.files.open_or_focus(
                FileKey {
                    project: target.project_directory_id,
                    path: target.path,
                },
                || FileState::Ready(Box::new(buffer)),
            );
            tab
        })
        .update(cx, test);
    }

    #[test]
    fn editor_chip_names_only_the_lines_the_selection_touches() {
        let mut buffer = Buffer::open(FileSnapshot {
            target: FileTarget {
                project_directory_id: "project".into(),
                path: "src/pipeline.py".into(),
            },
            revision: FileRevision("0".repeat(64)),
            content: "first\nsecond\nthird".into(),
        })
        .unwrap();
        buffer
            .select(vec![kanto_frontend_shared::editor::Selection {
                anchor: 13,
                head: 0,
            }])
            .unwrap();
        let chip = editor_chip("src/pipeline.py".into(), &buffer).unwrap();
        assert_eq!(chip.label(), "pipeline.py · L1–2");
        assert!(matches!(chip, ChipKind::Editor { text, .. } if text == "first\nsecond\n"));
    }

    #[gpui::test]
    fn a_failed_read_cannot_replace_an_existing_dirty_buffer(cx: &mut gpui::TestAppContext) {
        with_editor_file(cx, |tab, cx| {
            let (key, _) = tab.files.get(0).unwrap();
            tab.file_loaded(
                key.clone(),
                tab.files.number(0).unwrap(),
                Err(String::new()),
                cx,
            );
            assert_eq!(tab.active_buffer().unwrap().source(), "draft");
            assert!(tab.active_buffer().unwrap().dirty());
            assert!(crate::toast::shown(cx).is_none());
        });
    }

    #[gpui::test]
    fn deferred_close_checks_dirty_state_after_save_ack(cx: &mut gpui::TestAppContext) {
        with_editor_file(cx, |tab, cx| {
            let key = tab.files.get(0).unwrap().0.clone();
            let number = tab.files.number(0).unwrap();
            let buffer = tab.active_buffer_mut().unwrap();
            let ticket = buffer.save_ticket().unwrap();
            buffer.undo(buffer.revision()).unwrap();
            assert!(!buffer.dirty());

            tab.pending_saves.insert(number, PendingSave::default());
            tab.request_file_close(0, cx);
            assert_eq!(tab.files.active(), Some(0));
            assert!(tab.close_prompt.is_none());
            let file = FileSnapshot {
                target: ticket.request.target.clone(),
                revision: FileRevision("1".repeat(64)),
                content: ticket.request.content.clone(),
            };
            tab.save_done(
                key.clone(),
                number,
                ticket,
                Ok(SaveOutcome::Saved { file }),
                cx,
            );
            assert!(tab.active_buffer().unwrap().dirty());
            assert_eq!(tab.close_prompt, Some((key, number)));
        });
    }

    #[gpui::test]
    fn comparing_the_old_checkpoint_does_not_clear_an_unconfirmed_save(
        cx: &mut gpui::TestAppContext,
    ) {
        with_editor_file(cx, |tab, cx| {
            let key = tab.files.get(0).unwrap().0.clone();
            let number = tab.files.number(0).unwrap();
            let buffer = tab.active_buffer_mut().unwrap();
            let ticket = buffer.save_ticket().unwrap();
            buffer.undo(buffer.revision()).unwrap();

            let file = FileSnapshot {
                target: ticket.request.target.clone(),
                revision: ticket.request.expected_revision.clone(),
                content: buffer.source(),
            };
            tab.pending_saves.insert(number, PendingSave::default());
            tab.save_done(key.clone(), number, ticket, Err(ClientError::Offline), cx);
            assert!(!tab.active_buffer().unwrap().dirty());
            tab.request_file_close(0, cx);
            assert_eq!(tab.close_prompt, Some((key.clone(), number)));
            tab.cancel_close(cx);

            let Some(SaveIssue { review, .. }) = tab.save_issues.get_mut(&number) else {
                panic!("unconfirmed save should require a disk review");
            };
            *review = DiskReview::Inspecting(file);
            assert!(!tab.adopt_disk_checkpoint(cx));
            tab.request_file_close(0, cx);
            assert_eq!(tab.close_prompt, Some((key, number)));
        });
    }

    #[gpui::test]
    fn a_failed_save_keeps_the_buffer_and_says_so_in_the_toast(cx: &mut gpui::TestAppContext) {
        with_editor_file(cx, |tab, cx| {
            let (key, _) = tab.files.get(0).unwrap();
            let ticket = tab.active_buffer().unwrap().save_ticket().unwrap();
            let key = key.clone();
            let number = tab.files.number(0).unwrap();
            tab.pending_saves.insert(
                number,
                PendingSave {
                    next: None,
                    close: true,
                },
            );
            tab.save_done(key, number, ticket, Err(ClientError::Forbidden), cx);
            assert_eq!(tab.active_buffer().unwrap().source(), "draft");
            assert!(tab.active_buffer().unwrap().dirty());
            assert!(!tab.save_issues.contains_key(&number));
            assert_eq!(
                crate::toast::shown(cx).as_deref(),
                Some("Couldn't save the file.")
            );
        });
    }
}
