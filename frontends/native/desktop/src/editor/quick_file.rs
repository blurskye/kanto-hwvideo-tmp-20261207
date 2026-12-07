//! Go to file searches the runtime's file listings, never the frontend filesystem.
use super::explorer::retry_read;
use crate::{
    composer::input::{InputEvent, TextInput},
    icons, net,
    session::Session,
    single_line::SingleLine,
    theme::{px, Theme},
};
use gpui::{
    div, prelude::*, ClickEvent, Context, Entity, EventEmitter, Focusable, IntoElement,
    KeyDownEvent, Render, ScrollHandle, Task, Window,
};
use kanto_client::project_files::ProjectFilesConnection;
use kanto_contracts::projects::file_tree::{
    DirectoryListing, DirectoryTarget, EntryKind, ListDirectory, MAX_PAGE_ENTRIES, MAX_SCAN_ENTRIES,
};

use std::collections::{BTreeMap, BTreeSet};

pub enum QuickFileEvent {
    Open(String),
    Close,
}
pub struct QuickFile {
    input: Entity<TextInput>,
    results: FileResults,
    complete: Option<bool>,
    scroll: ScrollHandle,
    reveal: bool,
    focus: bool,
    _scan: Task<()>,
}
impl EventEmitter<QuickFileEvent> for QuickFile {}
impl QuickFile {
    pub fn new(session: Session, project: String, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx, "Go to file…", false, false));
        cx.subscribe(&input, |this: &mut Self, _, event, cx| match event {
            InputEvent::Changed => {
                this.results.search(this.input.read(cx).text());
                this.reveal = true;
                cx.notify();
            }
            InputEvent::Submit => this.pick(cx),
            _ => {}
        })
        .detach();
        let (sender, mut pages) = tokio::sync::mpsc::channel(1);
        let scan = net::spawn(cx, async move {
            let mut directories = vec![String::new()];
            let mut seen = BTreeSet::new();
            let mut scanned = 0;
            let mut complete = true;
            while let Some(dir) = directories.pop() {
                if !seen.insert(dir.clone()) {
                    continue;
                }
                let target = DirectoryTarget {
                    project_directory_id: project.clone(),
                    path: dir.clone(),
                };
                let mut cursor = None;
                let mut restarted = false;
                let mut children = Vec::new();
                let mut files = Vec::new();
                let mut truncated = false;
                loop {
                    let request = ListDirectory {
                        target: target.clone(),
                        cursor,
                        limit: MAX_PAGE_ENTRIES,
                    };
                    let page =
                        match retry_read(|| session.connection.list_directory(request.clone()))
                            .await
                        {
                            Ok(DirectoryListing::Page(page)) => page,
                            Ok(DirectoryListing::StaleCursor) => {
                                children.clear();
                                files.clear();
                                truncated = false;
                                if request.cursor.is_none() || restarted {
                                    complete = false;
                                    break;
                                }
                                restarted = true;
                                cursor = None;
                                continue;
                            }
                            Err(_) => {
                                complete = false;
                                break;
                            }
                        };
                    let remaining = MAX_SCAN_ENTRIES - scanned;
                    truncated |= page.scan_truncated || page.entries.len() > remaining;
                    for entry in page.entries.into_iter().take(remaining) {
                        scanned += 1;
                        if entry.name == ".git" {
                            continue;
                        }
                        let path = if dir.is_empty() {
                            entry.name
                        } else {
                            format!("{dir}/{}", entry.name)
                        };
                        match entry.kind {
                            EntryKind::Directory => children.push(path),
                            EntryKind::File => files.push(path),
                            _ => {}
                        }
                    }
                    cursor = page.next_cursor;
                    if scanned == MAX_SCAN_ENTRIES {
                        complete &= cursor.is_none();
                        break;
                    }
                    if cursor.is_none() {
                        break;
                    }
                }
                // Keep pages from the current revision even if a later read failed.
                directories.extend(children);
                if !files.is_empty() && sender.send(files).await.is_err() {
                    return false;
                }
                complete &= !truncated;
                if scanned == MAX_SCAN_ENTRIES {
                    return complete && directories.is_empty();
                }
            }
            complete
        });
        let scan = cx.spawn(async move |this, cx| {
            while let Some(files) = pages.recv().await {
                if this
                    .update(cx, |this, cx| {
                        let cursor = this.results.cursor;
                        this.results.add(files);
                        this.reveal |= cursor != this.results.cursor;
                        cx.notify();
                    })
                    .is_err()
                {
                    return;
                }
            }
            let complete = scan.await;
            this.update(cx, |this, cx| {
                this.complete = Some(complete);
                cx.notify();
            })
            .ok();
        });
        Self {
            input,
            results: FileResults::default(),
            complete: None,
            scroll: ScrollHandle::new(),
            reveal: false,
            focus: true,
            _scan: scan,
        }
    }
    fn pick(&self, cx: &mut Context<Self>) {
        if let Some(path) = self.results.matches.get(self.results.cursor) {
            cx.emit(QuickFileEvent::Open(path.clone()));
        }
    }
}
#[derive(Default)]
struct FileResults {
    paths: BTreeMap<String, String>,
    query: String,
    matches: Vec<String>,
    cursor: usize,
}

impl FileResults {
    fn add(&mut self, paths: Vec<String>) {
        let selected = self.matches.get(self.cursor).cloned();
        for path in paths {
            let folded = path.to_lowercase();
            self.paths.insert(path, folded);
        }
        self.filter();
        self.cursor = selected
            .and_then(|selected| self.matches.iter().position(|path| *path == selected))
            .unwrap_or_else(|| self.cursor.min(self.matches.len().saturating_sub(1)));
    }

    fn search(&mut self, query: &str) {
        self.query = query.trim().to_lowercase();
        self.filter();
        self.cursor = 0;
    }

    fn filter(&mut self) {
        self.matches = self
            .paths
            .iter()
            .filter(|(_, folded)| folded.contains(&self.query))
            .take(80)
            .map(|(path, _)| path.clone())
            .collect();
    }
}
impl Render for QuickFile {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        if self.focus {
            self.focus = false;
            window.focus(&self.input.focus_handle(cx));
        }
        if std::mem::take(&mut self.reveal) && !self.results.matches.is_empty() {
            self.scroll.scroll_to_item(self.results.cursor);
        }
        let mut list = div()
            .id("quick-file-results")
            .max_h(px(320.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .py(px(4.));
        for (index, path) in self.results.matches.iter().enumerate() {
            let path = path.clone();
            list = list.child(
                div()
                    .id(("quick-file", index))
                    .flex_none()
                    .h(px(32.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .when(self.results.cursor == index, |s| s.bg(theme.selected))
                    .hover(move |s| s.bg(theme.hover))
                    .child(icons::icon(icons::FILE, px(14.), theme.secondary))
                    .child(div().min_w_0().single_line().child(path.clone()))
                    .on_click(cx.listener(move |_, _: &ClickEvent, _, cx| {
                        cx.emit(QuickFileEvent::Open(path.clone()))
                    })),
            );
        }
        let searching = self.complete.is_none() && self.results.matches.is_empty();
        let note = match self.complete {
            None => None,
            Some(false) => Some("Not all files were searched."),
            Some(true) if self.results.matches.is_empty() => Some("No matching files."),
            Some(true) => None,
        };
        div()
            .id("quick-file")
            .w_full()
            .flex()
            .flex_col()
            .rounded(px(10.))
            .border_1()
            .border_color(theme.line)
            .bg(theme.raised)
            .overflow_hidden()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                match event.keystroke.key.as_str() {
                    "escape" => cx.emit(QuickFileEvent::Close),
                    "up" => {
                        this.results.cursor = this.results.cursor.saturating_sub(1);
                        this.reveal = true;
                    }
                    "down" => {
                        this.results.cursor = (this.results.cursor + 1)
                            .min(this.results.matches.len().saturating_sub(1));
                        this.reveal = true;
                    }
                    _ => return,
                }
                cx.stop_propagation();
                cx.notify();
            }))
            .child(
                div()
                    .h(px(38.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(theme.line)
                    .child(self.input.clone()),
            )
            .child(list)
            .when(searching, |list| {
                list.child(crate::motion::loading("Searching project files", theme))
            })
            .children(note.map(|note| div().p(px(12.)).text_color(theme.muted).child(note)))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn search_matches_the_path_case_insensitively() {
        let mut results = FileResults::default();
        results.add(
            ["README.md", "src/main.rs", "tests/main.rs"]
                .map(String::from)
                .into(),
        );
        results.search(" SRC/MAIN ");
        assert_eq!(results.matches, ["src/main.rs"]);
        results.search("main");
        assert_eq!(results.matches, ["src/main.rs", "tests/main.rs"]);
        results.search("missing");
        assert!(results.matches.is_empty());
    }

    #[test]
    fn later_file_results_preserve_the_selected_path() {
        let mut results = FileResults::default();
        results.search("src");
        results.add(vec!["src/old.rs".into()]);
        results.add(Vec::new());
        assert_eq!(results.matches[results.cursor], "src/old.rs");
        results.add(vec!["src/new.rs".into()]);
        assert_eq!(results.matches, ["src/new.rs", "src/old.rs"]);
        assert_eq!(results.matches[results.cursor], "src/old.rs");
    }
}
