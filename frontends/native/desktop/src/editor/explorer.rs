//! The Explorer: a project's files as a tree. The editor's side panel and the chat's right sidebar show
//! the same Explorer. A chosen file is reported to its owner, which decides what opening it means there.

use super::tree::{Note, Row, Tree};
use crate::{
    icons, net,
    session::Session,
    single_line::SingleLine,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, AnyElement, ClickEvent, Context, EventEmitter, FocusHandle, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, Render, ScrollHandle, SharedString, Window,
};
use kanto_client::{connection::ClientError, project_files::ProjectFilesConnection};
use kanto_contracts::projects::file_tree::{
    DirectoryListing, EntryKind, ListDirectory, MAX_SCAN_ENTRIES,
};
use std::{future::Future, time::Duration};

/// Retry a read only after a transient transport or service failure.
pub(super) async fn retry_read<T, F: Future<Output = Result<T, ClientError>>>(
    mut read: impl FnMut() -> F,
) -> Result<T, ClientError> {
    for delay in [250, 1000] {
        match read().await {
            Err(
                ClientError::Offline | ClientError::Rejected(408 | 429 | 500 | 502 | 503 | 504),
            ) => {
                tokio::time::sleep(Duration::from_millis(delay)).await;
            }
            result => return result,
        }
    }
    read().await
}

/// The height of one row, and the space each folder level takes.
const ROW_HEIGHT: f32 = 26.;
const INDENT: f32 = 16.;

/// What the Explorer reports to its owner.
pub enum ExplorerEvent {
    /// A file was chosen, by its path in the project.
    Open(String),
}

/// A project's files as a tree, loaded a page at a time.
pub struct Explorer {
    session: Session,
    tree: Tree,
    /// The file the owner shows. Its row is marked.
    active: Option<String>,
    focus: FocusHandle,
    cursor: usize,
    scroll: ScrollHandle,
}

impl EventEmitter<ExplorerEvent> for Explorer {}

impl Explorer {
    pub fn new(session: Session, project: String, cx: &mut Context<Self>) -> Self {
        let mut explorer = Self {
            session,
            tree: Tree::new(project),
            active: None,
            focus: cx.focus_handle().tab_index(0).tab_stop(true),
            cursor: 0,
            scroll: ScrollHandle::new(),
        };
        explorer.load_directory("", cx);
        explorer
    }

    pub fn focus_handle(&self) -> gpui::FocusHandle {
        self.focus.clone()
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus);
    }

    pub fn collapse(&mut self, cx: &mut Context<Self>) {
        self.tree.collapse();
        self.cursor = 0;
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let rows = self.tree.rows();
        let actions: Vec<_> = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| actionable(row))
            .collect();
        if actions.is_empty() {
            return;
        }
        self.cursor = self.cursor.min(actions.len() - 1);
        match event.keystroke.key.as_str() {
            "up" => self.cursor = self.cursor.saturating_sub(1),
            "down" => self.cursor = (self.cursor + 1).min(actions.len() - 1),
            "home" => self.cursor = 0,
            "end" => self.cursor = actions.len() - 1,
            "enter" | "space" => match actions[self.cursor].1 {
                Row::Entry {
                    path,
                    kind: EntryKind::Directory,
                    ..
                } => self.toggle_directory(path.clone(), cx),
                Row::Entry {
                    path,
                    kind: EntryKind::File,
                    ..
                } => self.open_file(path.clone(), cx),
                Row::Note { dir, .. } => self.load_directory(dir, cx),
                _ => {}
            },
            "right" | "left" => {
                if let Row::Entry {
                    path,
                    kind: EntryKind::Directory,
                    open,
                    ..
                } = actions[self.cursor].1
                {
                    if *open == (event.keystroke.key == "left") {
                        self.toggle_directory(path.clone(), cx);
                    }
                }
            }
            _ => return,
        }
        let top = px(2. + actions[self.cursor].0 as f32 * ROW_HEIGHT);
        let bottom = top + px(ROW_HEIGHT);
        let viewport = self.scroll.bounds().size.height;
        let mut offset = self.scroll.offset();
        if top < -offset.y {
            offset.y = -top;
        } else if bottom > -offset.y + viewport {
            offset.y = viewport - bottom;
        }
        self.scroll.set_offset(offset);
        cx.stop_propagation();
        cx.notify();
    }

    /// Marks the file the owner shows.
    pub fn set_active(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if self.active != path {
            self.active = path;
            cx.notify();
        }
    }

    /// Lists the folders above a file, so its row shows in the tree.
    pub fn reveal(&mut self, path: &str, cx: &mut Context<Self>) {
        if let Some(folder) = self.tree.reveal_file(path) {
            self.load_directory(&folder, cx);
        }
        cx.notify();
    }

    /// Lists the next page of `dir`, unless a page is already on its way.
    fn load_directory(&mut self, dir: &str, cx: &mut Context<Self>) {
        if let Some(request) = self.tree.request(dir) {
            self.fetch_directory(dir.to_owned(), request, cx);
        }
        cx.notify();
    }

    fn fetch_directory(&mut self, dir: String, request: ListDirectory, cx: &mut Context<Self>) {
        let connection = self.session.connection.clone();
        net::run(
            cx,
            async move {
                retry_read(|| connection.list_directory(request.clone()))
                    .await
                    .map_err(|err| err.to_string())
            },
            move |explorer, result, cx| explorer.directory_loaded(dir, result, cx),
        );
    }

    fn directory_loaded(
        &mut self,
        dir: String,
        result: Result<DirectoryListing, String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(DirectoryListing::Page(page)) => {
                self.tree.apply(&dir, page);
                if let Some(folder) = self.tree.continue_reveal(false) {
                    self.load_directory(&folder, cx);
                    return;
                }
            }
            Ok(DirectoryListing::StaleCursor) => {
                if let Some(request) = self.tree.restart(&dir) {
                    self.fetch_directory(dir, request, cx);
                    return;
                }
            }
            Err(_) => self.tree.fail(&dir),
        }
        cx.notify();
    }

    fn toggle_directory(&mut self, path: String, cx: &mut Context<Self>) {
        if self.tree.toggle(&path) {
            self.load_directory(&path, cx);
        }
        cx.notify();
    }

    fn open_file(&self, path: String, cx: &mut Context<Self>) {
        cx.emit(ExplorerEvent::Open(path));
    }
}

fn actionable(row: &Row) -> bool {
    matches!(
        row,
        Row::Entry {
            kind: EntryKind::Directory | EntryKind::File,
            ..
        } | Row::Note {
            note: Note::More | Note::Retry,
            ..
        }
    )
}

impl Render for Explorer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let mut list = div()
            .id("editor-tree")
            .track_scroll(&self.scroll)
            .size_full()
            .track_focus(&self.focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, window, _| window.focus(&this.focus)),
            )
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| this.key(event, cx)))
            .overflow_y_scroll()
            .px(px(8.))
            .py(px(2.));
        let mut entry_index = 0;
        for (index, row) in self.tree.rows().into_iter().enumerate() {
            let is_action = actionable(&row);
            let keyboard = is_action && entry_index == self.cursor && self.focus.is_focused(window);
            if is_action {
                entry_index += 1;
            }
            list = list.child(div().when(keyboard, |s| s.bg(theme.hover)).child(tree_row(
                index,
                row,
                self.active.as_deref(),
                theme,
                cx,
            )));
        }
        list
    }
}

pub(super) fn file_icon(path: &str) -> &'static str {
    match kanto_frontend_shared::editor::language_id(path) {
        "python" | "rust" | "javascript" | "typescript" | "json" => icons::CODE,
        _ => icons::FILE,
    }
}

pub(super) fn file_color(path: &str, theme: Theme) -> gpui::Hsla {
    match kanto_frontend_shared::editor::language_id(path) {
        "python" | "typescript" | "json" => gpui::rgb(0x70a8df).into(),
        "javascript" => gpui::rgb(0xe7bb72).into(),
        _ => theme.muted,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::http::HttpConnection;
    use kanto_contracts::projects::file_tree::{
        DirectoryEntry, DirectoryPage, DirectoryRevision, DirectoryTarget,
    };

    #[gpui::test]
    fn a_recovered_directory_read_replaces_rows_without_a_notice(cx: &mut gpui::TestAppContext) {
        let view = cx.new(|cx| Explorer {
            session: Session {
                machine: None,
                runtime_id: "r".into(),
                connection: HttpConnection::new("http://localhost:9", "test-token")
                    .unwrap()
                    .into(),
            },
            tree: Tree::new("p".into()),
            active: None,
            focus: cx.focus_handle(),
            cursor: 0,
            scroll: ScrollHandle::new(),
        });
        view.update(cx, |view, cx| {
            let page = |name: &str| {
                Ok(DirectoryListing::Page(DirectoryPage {
                    target: DirectoryTarget {
                        project_directory_id: "p".into(),
                        path: "".into(),
                    },
                    revision: DirectoryRevision("0".repeat(64)),
                    entries: vec![DirectoryEntry {
                        name: name.into(),
                        kind: EntryKind::File,
                    }],
                    next_cursor: None,
                    scan_truncated: false,
                    skipped_non_utf8: 0,
                    skipped_unsafe_names: 0,
                }))
            };
            view.directory_loaded("".into(), page("old"), cx);
            assert!(view.tree.restart("").is_some());
            view.directory_loaded("".into(), Err("read interrupted".into()), cx);
            assert_eq!(
                view.tree.rows().last(),
                Some(&Row::Note {
                    depth: 0,
                    dir: String::new(),
                    note: Note::Retry,
                })
            );
            assert!(view.tree.request("").is_some());
            view.directory_loaded("".into(), page("new"), cx);
            assert!(
                matches!(view.tree.rows().as_slice(), [Row::Entry { name, .. }] if name == "new")
            );
        });
    }
}

/// One row of the tree: a folder that opens and closes, a file that opens, a note, or an entry that
/// is listed but cannot be opened yet.
fn tree_row(
    index: usize,
    row: Row,
    active: Option<&str>,
    theme: Theme,
    cx: &mut Context<Explorer>,
) -> AnyElement {
    match row {
        Row::Entry {
            depth,
            path,
            name,
            kind,
            open,
        } => {
            let indent = px(INDENT * depth as f32 + 4.);
            let selected = kind == EntryKind::File && active == Some(path.as_str());
            let line = div()
                .id(SharedString::from(format!("editor-row-{index}")))
                .flex_none()
                .h(px(ROW_HEIGHT))
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.))
                .rounded(px(6.))
                .text_color(theme.secondary)
                .pl(indent)
                .pr(px(8.))
                .text_size(px(13.))
                .when(selected, |line| {
                    line.bg(theme.selected).text_color(theme.text)
                });
            match kind {
                EntryKind::Directory => {
                    let chevron = if open {
                        icons::CHEVRON_DOWN
                    } else {
                        icons::CHEVRON_RIGHT
                    };
                    line.cursor_pointer()
                        .hover(move |style| style.bg(theme.hover))
                        .child(div().flex_none().w(px(8.)).child(icons::icon(
                            chevron,
                            px(8.),
                            theme.secondary,
                        )))
                        .child(icons::icon(icons::FOLDER, px(14.), theme.secondary))
                        .child(div().min_w_0().single_line().child(name))
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.toggle_directory(path.clone(), cx)
                        }))
                        .into_any_element()
                }
                EntryKind::File => line
                    .cursor_pointer()
                    .hover(move |style| style.bg(theme.hover))
                    .child(div().flex_none().w(px(8.)))
                    .child(icons::icon(
                        file_icon(&path),
                        px(14.),
                        file_color(&path, theme),
                    ))
                    .child(div().min_w_0().single_line().child(name))
                    .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                        this.open_file(path.clone(), cx)
                    }))
                    .into_any_element(),
                // Links and other entries are listed but cannot be opened yet.
                EntryKind::Symlink | EntryKind::Other => line
                    .text_color(theme.muted)
                    .child(div().flex_none().w(px(8.)))
                    .child(icons::icon(icons::FILE, px(14.), theme.muted))
                    .child(div().min_w_0().single_line().child(name))
                    .into_any_element(),
            }
        }
        Row::Note { depth, dir, note } => {
            let indent = px(INDENT * depth as f32 + 8. + 16.);
            let line = div()
                .id(SharedString::from(format!("editor-note-{index}")))
                .flex_none()
                .h(px(ROW_HEIGHT))
                .w_full()
                .flex()
                .flex_row()
                .items_center()
                .pl(indent)
                .pr(px(8.))
                .text_size(px(12.))
                .text_color(theme.muted);
            match note {
                Note::Loading => line
                    .child(crate::motion::loading_mark("Loading folder", theme))
                    .into_any_element(),
                Note::Truncated => line
                    .child(format!(
                        "Only the first {MAX_SCAN_ENTRIES} entries are shown."
                    ))
                    .into_any_element(),
                Note::More | Note::Retry => {
                    line.cursor_pointer()
                        .hover(move |style| style.text_color(theme.text))
                        .active(move |style| style.text_color(theme.text))
                        .child(if note == Note::More {
                            "Show more"
                        } else {
                            "Retry folder"
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            this.load_directory(&dir, cx)
                        }))
                        .into_any_element()
                }
            }
        }
    }
}
