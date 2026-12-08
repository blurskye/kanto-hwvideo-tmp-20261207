//! The Explorer tree. Each folder keeps the pages the runtime returned for it,
//! and the rows are derived from them. Collapsing a folder keeps its listing.
use super::store::{EditorScope, EditorStore};
use crate::{
    features::{draft::Edit, run_view},
    models::AppState,
};
use dioxus::prelude::*;
use kanto_client::{connection::ClientError, project_files::ProjectFilesConnection};
use kanto_contracts::projects::file_tree::{
    DirectoryCursor, DirectoryEntry, DirectoryListing, DirectoryPage, DirectoryTarget, EntryKind,
    ListDirectory, MAX_PAGE_ENTRIES,
};
use std::collections::BTreeMap;

/// Names the Explorer leaves out, as the desktop tree does.
const HIDDEN_NAMES: &[&str] = &[".git"];
const SEARCH_FOLDERS: usize = 128;
const SEARCH_ENTRIES: usize = 4096;

/// Folders by project-relative path. The project root is the empty path.
#[derive(Clone, Default)]
pub(super) struct Explorer {
    folders: BTreeMap<String, Folder>,
}

#[derive(Clone, Default)]
pub(super) struct Folder {
    pub(super) entries: Vec<DirectoryEntry>,
    pub(super) next: Option<DirectoryCursor>,
    pub(super) loaded: bool,
    pub(super) truncated: bool,
    pub(super) expanded: bool,
    pub(super) loading: Option<Edit>,
    pub(super) error: Option<String>,
}

impl Folder {
    /// Nothing is loaded, requested or failed yet.
    pub(super) fn needs_load(&self) -> bool {
        !self.loaded && self.loading.is_none() && self.error.is_none()
    }
}

/// One line of the tree, in display order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Row {
    Folder {
        path: String,
        name: String,
        depth: usize,
        expanded: bool,
    },
    File {
        path: String,
        name: String,
        depth: usize,
    },
    /// Symlinks and other kinds stay visible but cannot be opened here.
    Plain {
        path: String,
        name: String,
        depth: usize,
    },
    Note {
        path: String,
        text: String,
        depth: usize,
    },
    /// The folder's entries are on their way: the spinner in their place.
    Loading {
        path: String,
        depth: usize,
    },
    Retry {
        path: String,
        depth: usize,
    },
    More {
        path: String,
        depth: usize,
        busy: bool,
    },
}

impl Explorer {
    pub(super) fn folder(&self, path: &str) -> Option<&Folder> {
        self.folders.get(path)
    }

    pub(super) fn folder_mut(&mut self, path: &str) -> &mut Folder {
        self.folders.entry(path.to_owned()).or_default()
    }

    /// Expands the folders above `path`, so an opened file shows in the tree.
    pub(super) fn reveal(&mut self, path: &str) {
        let mut parent = String::new();
        let mut parts = path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                break;
            }
            parent = child_path(&parent, part);
            self.folder_mut(&parent).expanded = true;
        }
    }

    /// Keep loaded pages while closing every folder.
    pub(super) fn collapse_all(&mut self) {
        for folder in self.folders.values_mut() {
            folder.expanded = false;
        }
    }

    /// Search listings already received, including folders currently collapsed.
    pub(super) fn files(&self) -> Vec<String> {
        self.folders
            .iter()
            .take(SEARCH_FOLDERS)
            .flat_map(|(parent, folder)| folder.entries.iter().map(move |entry| (parent, entry)))
            .take(SEARCH_ENTRIES)
            .filter(|(_, entry)| entry.kind == EntryKind::File)
            .map(|(parent, entry)| child_path(parent, &entry.name))
            .collect()
    }

    /// Next page for project-wide quick open, including collapsed folders.
    /// One request at a time keeps a large project from flooding the runtime.
    pub(super) fn search_load(&self) -> Option<(String, Option<DirectoryCursor>)> {
        if self.search_limited() || self.folders.values().any(|folder| folder.loading.is_some()) {
            return None;
        }
        if self.folder("").is_none_or(Folder::needs_load) {
            return Some((String::new(), None));
        }
        for (path, folder) in &self.folders {
            if folder.error.is_some() {
                continue;
            }
            if let Some(cursor) = &folder.next {
                return Some((path.clone(), Some(cursor.clone())));
            }
            for entry in &folder.entries {
                if entry.kind != EntryKind::Directory || HIDDEN_NAMES.contains(&entry.name.as_str())
                {
                    continue;
                }
                let child = child_path(path, &entry.name);
                if self.folder(&child).is_none_or(Folder::needs_load) {
                    return Some((child, None));
                }
            }
        }
        None
    }

    pub(super) fn searching(&self) -> bool {
        !self.search_limited()
            && (self.folders.values().any(|folder| folder.loading.is_some())
                || self.search_load().is_some())
    }

    /// The Explorer still opens any folder explicitly, even after this search stops.
    pub(super) fn search_limited(&self) -> bool {
        self.folders.len() >= SEARCH_FOLDERS
            || self
                .folders
                .values()
                .map(|folder| folder.entries.len())
                .sum::<usize>()
                >= SEARCH_ENTRIES
    }

    #[cfg(test)]
    fn loading(&self) -> bool {
        self.folders.values().any(|folder| folder.loading.is_some())
    }

    fn apply_page(&mut self, parent: &str, after: Option<&str>, page: DirectoryPage) {
        let through = page
            .next_cursor
            .as_ref()
            .map(|cursor| cursor.after.as_str());
        let prefix = child_path(parent, "");
        let removed: Vec<_> = self
            .folders
            .range(prefix.clone()..)
            .map_while(|(path, _)| path.strip_prefix(prefix.as_str()).map(|rest| (path, rest)))
            .filter_map(|(path, rest)| {
                let child = rest.split('/').next()?;
                if child.is_empty() || after.is_some_and(|after| child <= after) {
                    return None;
                }
                let absent = match page
                    .entries
                    .binary_search_by(|entry| entry.name.as_str().cmp(child))
                {
                    Ok(index) => page.entries[index].kind != EntryKind::Directory,
                    // A truncated scan cannot prove absence even within the page's name range.
                    Err(_) => !page.scan_truncated && through.is_none_or(|end| child <= end),
                };
                absent.then(|| path.clone())
            })
            .collect();
        for path in removed {
            self.folders.remove(&path);
        }
        let folder = self.folder_mut(parent);
        if after.is_none() {
            folder.entries = page.entries;
        } else {
            folder.entries.extend(page.entries);
        }
        folder.next = page.next_cursor;
        folder.truncated = page.scan_truncated;
        folder.loaded = true;
    }

    pub(super) fn search_problems(&self) -> Vec<(String, String)> {
        self.folders
            .iter()
            .take(SEARCH_FOLDERS)
            .filter_map(|(path, folder)| {
                folder
                    .error
                    .clone()
                    .or_else(|| {
                        folder
                            .truncated
                            .then(|| "Only the first folder entries could be searched.".into())
                    })
                    .map(|error| (path.clone(), error))
            })
            .collect()
    }

    /// Listings the visible tree needs but does not have, with no request running.
    pub(super) fn wanted_loads(&self) -> Vec<String> {
        let mut wanted = Vec::new();
        self.collect_wanted("", &mut wanted);
        wanted
    }

    fn collect_wanted(&self, path: &str, wanted: &mut Vec<String>) {
        let folder = self.folder(path);
        if folder.is_none_or(Folder::needs_load) {
            wanted.push(path.to_owned());
            return;
        }
        let Some(folder) = folder else {
            return;
        };
        for entry in &folder.entries {
            if entry.kind != EntryKind::Directory {
                continue;
            }
            let child = child_path(path, &entry.name);
            if self.folder(&child).is_some_and(|f| f.expanded) {
                self.collect_wanted(&child, wanted);
            }
        }
    }
}

/// The tree as rows. Folders list first, as the runtime returns each group in name order.
pub(super) fn rows(explorer: &Explorer) -> Vec<Row> {
    let mut rows = Vec::new();
    push_folder(explorer, "", 0, &mut rows);
    rows
}

fn push_folder(explorer: &Explorer, path: &str, depth: usize, rows: &mut Vec<Row>) {
    let Some(folder) = explorer.folder(path) else {
        rows.push(Row::Loading {
            path: path.into(),
            depth,
        });
        return;
    };
    if let Some(error) = &folder.error {
        rows.push(Row::Note {
            path: path.into(),
            text: error.clone(),
            depth,
        });
        rows.push(Row::Retry {
            path: path.into(),
            depth,
        });
    } else if !folder.loaded {
        rows.push(Row::Loading {
            path: path.into(),
            depth,
        });
    }
    let mut entries: Vec<&DirectoryEntry> = folder.entries.iter().collect();
    entries.sort_by_key(|entry| entry.kind != EntryKind::Directory);
    for entry in entries {
        if HIDDEN_NAMES.contains(&entry.name.as_str()) {
            continue;
        }
        let child = child_path(path, &entry.name);
        match entry.kind {
            EntryKind::Directory => {
                let expanded = explorer.folder(&child).is_some_and(|f| f.expanded);
                rows.push(Row::Folder {
                    path: child.clone(),
                    name: entry.name.clone(),
                    depth,
                    expanded,
                });
                if expanded {
                    push_folder(explorer, &child, depth + 1, rows);
                }
            }
            EntryKind::File => rows.push(Row::File {
                path: child,
                name: entry.name.clone(),
                depth,
            }),
            EntryKind::Symlink | EntryKind::Other => rows.push(Row::Plain {
                path: child,
                name: entry.name.clone(),
                depth,
            }),
        }
    }
    if folder.loaded && folder.truncated {
        rows.push(Row::Note {
            path: path.into(),
            text: "Only the first entries are shown.".into(),
            depth,
        });
    }
    if folder.next.is_some() {
        rows.push(Row::More {
            path: path.into(),
            depth,
            busy: folder.loading.is_some(),
        });
    }
}

fn child_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}/{name}")
    }
}

/// Loads one page of a folder: the first page, or the page after `cursor`.
pub(super) fn list(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: EditorScope,
    path: String,
    cursor: Option<DirectoryCursor>,
) {
    if !scope.current(&app.peek()) {
        return;
    }
    let ticket = Edit::default();
    {
        let mut state = store.write();
        let folder = state.workspace(&scope).explorer.folder_mut(&path);
        if folder.loading.is_some() {
            return;
        }
        folder.loading = Some(ticket.clone());
        folder.error = None;
    }
    let request = ListDirectory {
        target: DirectoryTarget {
            project_directory_id: scope.project_directory_id.clone(),
            path: path.clone(),
        },
        cursor: cursor.clone(),
        limit: MAX_PAGE_ENTRIES,
    };
    let source = run_view::capture(app);
    source.clone().spawn(async move {
        let result = async {
            source.revalidate().await?;
            let listing = source.endpoint()?.list_directory(request).await?;
            source.revalidate().await?;
            Ok::<_, ClientError>(listing)
        }
        .await;
        let Ok(mut state) = store.try_write() else {
            return;
        };
        let Some(workspace) = state.view_mut(&scope) else {
            return;
        };
        let Some(folder) = workspace.explorer.folders.get_mut(&path) else {
            return;
        };
        if folder.loading.as_ref() != Some(&ticket) {
            return;
        }
        folder.loading = None;
        if !source.current() || !app.try_peek().is_ok_and(|s| scope.current(&s)) {
            return;
        }
        match result {
            Ok(DirectoryListing::Page(page)) => {
                workspace.explorer.apply_page(
                    &path,
                    cursor.as_ref().map(|cursor| cursor.after.as_str()),
                    page,
                );
            }
            Ok(DirectoryListing::StaleCursor) => {
                folder.error = Some("The folder changed while loading.".into());
            }
            Err(error) => {
                folder.error = Some(format!("Couldn't load this folder: {error}"));
            }
        }
    });
}

/// Loads the page after a folder's last loaded entry.
pub(super) fn list_next(
    app: Signal<AppState>,
    store: Signal<EditorStore>,
    scope: EditorScope,
    path: String,
) {
    let cursor = store
        .peek()
        .view(&scope)
        .and_then(|w| w.explorer.folder(&path))
        .and_then(|folder| folder.next.clone());
    if cursor.is_some() {
        list(app, store, scope, path, cursor);
    }
}

/// Expands or collapses a folder. The first expand loads its listing.
pub(super) fn toggle(
    app: Signal<AppState>,
    mut store: Signal<EditorStore>,
    scope: EditorScope,
    path: String,
) {
    if !scope.current(&app.peek()) {
        return;
    }
    let load = {
        let mut state = store.write();
        let folder = state.workspace(&scope).explorer.folder_mut(&path);
        folder.expanded = !folder.expanded;
        folder.expanded && !folder.loaded && folder.loading.is_none()
    };
    if load {
        list(app, store, scope, path, None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: EntryKind) -> DirectoryEntry {
        DirectoryEntry {
            name: name.into(),
            kind,
        }
    }

    #[test]
    fn opening_a_file_expands_its_folders_and_git_stays_hidden() {
        let mut explorer = loaded_root(vec![
            entry(".git", EntryKind::Directory),
            entry("src", EntryKind::Directory),
        ]);
        explorer.reveal("src/lib/main.rs");
        assert!(explorer.folder("src").is_some_and(|f| f.expanded));
        assert!(explorer.folder("src/lib").is_some_and(|f| f.expanded));
        assert!(!explorer
            .folder("src/lib/main.rs")
            .is_some_and(|f| f.expanded));
        let rows = rows(&explorer);
        assert!(rows
            .iter()
            .all(|row| !matches!(row, Row::Folder { name, .. } if name == ".git")));
    }

    fn loaded_root(entries: Vec<DirectoryEntry>) -> Explorer {
        let mut explorer = Explorer::default();
        let root = explorer.folder_mut("");
        root.entries = entries;
        root.loaded = true;
        explorer
    }

    #[test]
    fn folders_come_first_and_collapsed_folders_hide_their_children() {
        let mut explorer = loaded_root(vec![
            entry("a.rs", EntryKind::File),
            entry("src", EntryKind::Directory),
        ]);
        assert_eq!(
            rows(&explorer),
            vec![
                Row::Folder {
                    path: "src".into(),
                    name: "src".into(),
                    depth: 0,
                    expanded: false,
                },
                Row::File {
                    path: "a.rs".into(),
                    name: "a.rs".into(),
                    depth: 0,
                },
            ]
        );
        explorer.folder_mut("src").expanded = true;
        let expanded = rows(&explorer);
        assert_eq!(
            expanded[1],
            Row::Loading {
                path: "src".into(),
                depth: 1,
            }
        );
        explorer.folder_mut("src").loaded = true;
        explorer.folder_mut("src").entries = vec![entry("main.rs", EntryKind::File)];
        assert!(rows(&explorer).contains(&Row::File {
            path: "src/main.rs".into(),
            name: "main.rs".into(),
            depth: 1,
        }));
    }

    #[test]
    fn a_failed_folder_offers_a_retry_and_a_partial_folder_offers_more() {
        let mut explorer = loaded_root(vec![entry("src", EntryKind::Directory)]);
        explorer.folder_mut("src").error = Some("Couldn't load this folder.".into());
        explorer.folder_mut("src").expanded = true;
        let failed = rows(&explorer);
        assert!(failed.contains(&Row::Retry {
            path: "src".into(),
            depth: 1,
        }));

        let mut explorer = loaded_root(vec![entry("a.rs", EntryKind::File)]);
        explorer.folder_mut("").next = Some(DirectoryCursor {
            target: kanto_contracts::projects::file_tree::DirectoryTarget {
                project_directory_id: "p".into(),
                path: String::new(),
            },
            revision: kanto_contracts::projects::file_tree::DirectoryRevision("ab".repeat(32)),
            after: "a.rs".into(),
        });
        assert_eq!(
            rows(&explorer).last(),
            Some(&Row::More {
                path: String::new(),
                depth: 0,
                busy: false,
            })
        );
    }

    #[test]
    fn collapsing_folders_keeps_loaded_entries_for_reopening() {
        let mut explorer = loaded_root(vec![entry("src", EntryKind::Directory)]);
        let folder = explorer.folder_mut("src");
        folder.loaded = true;
        folder.expanded = true;
        folder.entries = vec![entry("main.rs", EntryKind::File)];
        explorer.collapse_all();
        assert!(!explorer.folder("src").unwrap().expanded);
        assert!(explorer.folder("src").unwrap().loaded);
        assert_eq!(explorer.folder("src").unwrap().entries.len(), 1);
        explorer.folder_mut("src").expanded = true;
        assert!(rows(&explorer)
            .iter()
            .any(|row| matches!(row, Row::File { path, .. } if path == "src/main.rs")));
    }

    #[test]
    fn quick_open_searches_collapsed_directories_but_never_git_or_symlinks() {
        let mut explorer = loaded_root(vec![
            entry(".git", EntryKind::Directory),
            entry("link", EntryKind::Symlink),
            entry("src", EntryKind::Directory),
        ]);
        assert_eq!(explorer.search_load(), Some(("src".into(), None)));
        let folder = explorer.folder_mut("src");
        folder.loading = Some(Edit::default());
        assert!(explorer.loading());
        assert_eq!(explorer.search_load(), None);
        let folder = explorer.folder_mut("src");
        folder.loading = None;
        folder.loaded = true;
        folder.entries = vec![entry("main.rs", EntryKind::File)];
        assert_eq!(explorer.files(), ["src/main.rs"]);
        assert!(!explorer.folder("src").unwrap().expanded);
        assert!(!explorer.loading());
        assert_eq!(explorer.search_load(), None);
    }

    #[test]
    fn quick_open_continues_pages_and_reports_incomplete_searches() {
        let mut explorer = loaded_root(vec![entry("src", EntryKind::Directory)]);
        let cursor = DirectoryCursor {
            target: DirectoryTarget {
                project_directory_id: "p".into(),
                path: String::new(),
            },
            revision: kanto_contracts::projects::file_tree::DirectoryRevision("ab".repeat(32)),
            after: "src".into(),
        };
        explorer.folder_mut("").next = Some(cursor.clone());
        assert_eq!(explorer.search_load(), Some((String::new(), Some(cursor))));
        explorer.folder_mut("").next = None;
        explorer.folder_mut("src").error = Some("Permission denied".into());
        explorer.folder_mut("").truncated = true;
        assert!(!explorer.loading());
        assert_eq!(explorer.search_load(), None);
        assert_eq!(explorer.search_problems().len(), 2);
        assert_eq!(
            explorer.search_problems()[1],
            ("src".into(), "Permission denied".into())
        );
    }

    #[test]
    fn symlinks_are_listed_but_not_openable() {
        let explorer = loaded_root(vec![entry("link", EntryKind::Symlink)]);
        assert_eq!(
            rows(&explorer),
            vec![Row::Plain {
                path: "link".into(),
                name: "link".into(),
                depth: 0,
            }]
        );
    }
}
