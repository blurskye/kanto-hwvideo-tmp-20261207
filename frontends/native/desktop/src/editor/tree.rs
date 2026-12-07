//! The Explorer's state: the directories it has listed, which ones are open, and the rows it
//! shows. The rules are pure, so they are tested apart from the view.

use kanto_contracts::projects::file_tree::{
    DirectoryCursor, DirectoryEntry, DirectoryPage, DirectoryTarget, EntryKind, ListDirectory,
    MAX_PAGE_ENTRIES, MAX_SCAN_ENTRIES,
};
use std::collections::{HashMap, HashSet};

/// Names the Explorer leaves out at every level, as VS Code's default files.exclude does.
const HIDDEN_NAMES: &[&str] = &[".git"];
const MAX_STALE_RESTARTS: u8 = 1;

/// One directory's listing so far.
#[derive(Default)]
struct Directory {
    /// Entries from every page loaded so far: folders first, then by name.
    entries: Vec<ListedEntry>,
    /// Where the next page starts, when there is one.
    next: Option<DirectoryCursor>,
    /// A listing stopped at the scan limit, so the folder may hold more entries.
    truncated: bool,
    replacing: bool,
    state: State,
    accepted: usize,
    stale_restarts: u8,
}

struct ListedEntry {
    entry: DirectoryEntry,
    folded: String,
}

impl ListedEntry {
    fn sort_key(&self) -> (bool, &str) {
        (self.entry.kind != EntryKind::Directory, &self.folded)
    }
}

#[derive(Default)]
enum State {
    /// Not listed yet.
    #[default]
    Idle,
    Loading,
    Ready,
    Failed,
}

/// The Explorer: the project's listed folders and the ones the user has opened.
pub struct Tree {
    project: String,
    directories: HashMap<String, Directory>,
    open: HashSet<String>,
    /// The file whose path is still being revealed.
    revealing: Option<String>,
}

/// One line of the Explorer.
#[derive(Debug, PartialEq, Eq)]
pub enum Row {
    /// A file, a folder, or an entry the editor does not open (a link, or something else).
    Entry {
        depth: usize,
        path: String,
        name: String,
        kind: EntryKind,
        /// Whether the folder shows its entries below it.
        open: bool,
    },
    /// A note under the folder `dir`.
    Note {
        depth: usize,
        dir: String,
        note: Note,
    },
}

/// What a folder's note says.
#[derive(Debug, PartialEq, Eq)]
pub enum Note {
    /// The folder's entries, or its next page, are on their way.
    Loading,
    /// More entries can be loaded.
    More,
    /// The last read failed and can be retried.
    Retry,
    /// The scan stopped at its limit, so the folder is only partly shown.
    Truncated,
}

impl Tree {
    pub fn new(project: String) -> Self {
        Self {
            project,
            directories: HashMap::new(),
            open: HashSet::new(),
            revealing: None,
        }
    }

    /// The request for the next page of `dir`. `None` while a page is already on its way, so a
    /// repeated click does not add the same page twice.
    pub fn request(&mut self, dir: &str) -> Option<ListDirectory> {
        let directory = self.directories.entry(dir.to_owned()).or_default();
        if matches!(directory.state, State::Loading) {
            return None;
        }
        if matches!(directory.state, State::Failed) {
            directory.replacing = true;
            directory.stale_restarts = 0;
        }
        directory.state = State::Loading;
        let cursor = if directory.replacing {
            None
        } else {
            directory.next.clone()
        };
        Some(self.list(dir, cursor))
    }

    /// Restart a stale scan at most once before asking the user to retry.
    pub fn restart(&mut self, dir: &str) -> Option<ListDirectory> {
        let directory = self.directories.entry(dir.to_owned()).or_default();
        if directory.stale_restarts >= MAX_STALE_RESTARTS {
            self.fail(dir);
            return None;
        }
        directory.stale_restarts += 1;
        directory.replacing = true;
        directory.state = State::Loading;
        Some(self.list(dir, None))
    }

    /// Add one page of `dir`'s listing.
    pub fn apply(&mut self, dir: &str, page: DirectoryPage) {
        let directory = self.directories.entry(dir.to_owned()).or_default();
        let accepted = if directory.replacing {
            0
        } else {
            directory.accepted
        };
        let total = accepted + page.entries.len();
        if total > MAX_SCAN_ENTRIES {
            self.fail(dir);
            return;
        }
        if std::mem::take(&mut directory.replacing) {
            directory.entries.clear();
            directory.truncated = false;
        }
        directory.accepted = total;
        let mut entries: Vec<_> = page
            .entries
            .into_iter()
            .filter(|entry| !HIDDEN_NAMES.contains(&entry.name.as_str()))
            .map(|entry| ListedEntry {
                folded: entry.name.to_lowercase(),
                entry,
            })
            .collect();
        entries.sort_by(|a, b| a.sort_key().cmp(&b.sort_key()));
        if directory.entries.is_empty() {
            directory.entries = entries;
        } else {
            let old = std::mem::take(&mut directory.entries);
            let mut merged = Vec::with_capacity(old.len() + entries.len());
            let mut old = old.into_iter().peekable();
            let mut new = entries.into_iter().peekable();
            while let (Some(a), Some(b)) = (old.peek(), new.peek()) {
                if a.sort_key() <= b.sort_key() {
                    merged.extend(old.next());
                } else {
                    merged.extend(new.next());
                }
            }
            merged.extend(old);
            merged.extend(new);
            directory.entries = merged;
        }
        directory.next = page.next_cursor;
        directory.truncated |= page.scan_truncated;
        directory.state = State::Ready;
        if total == MAX_SCAN_ENTRIES && directory.next.is_some() {
            self.fail(dir);
        }
    }

    pub fn fail(&mut self, dir: &str) {
        self.directories.entry(dir.to_owned()).or_default().state = State::Failed;
    }

    /// Open or close a folder. Returns `true` when the folder must be listed now.
    pub fn toggle(&mut self, path: &str) -> bool {
        if self.open.remove(path) {
            if self.revealing.as_ref().is_some_and(|file| {
                file.strip_prefix(path)
                    .is_some_and(|rest| rest.starts_with('/'))
            }) {
                self.revealing = None;
            }
            return false;
        }
        self.open.insert(path.to_owned());
        match self.directories.get(path) {
            None => true,
            Some(directory) => matches!(directory.state, State::Idle | State::Failed),
        }
    }

    /// Open the folders along a file's path as their rows become known.
    pub fn reveal_file(&mut self, path: &str) -> Option<String> {
        self.revealing = Some(path.to_owned());
        self.continue_reveal(true)
    }

    /// Find the first missing child. Read only its parent and only if more entries may exist.
    pub fn continue_reveal(&mut self, retry_failed: bool) -> Option<String> {
        let mut parts = self.revealing.as_deref()?.split('/').peekable();
        let mut dir = String::new();
        while let Some(name) = parts.next() {
            let last = parts.peek().is_none();
            let kind = if last {
                EntryKind::File
            } else {
                EntryKind::Directory
            };
            let Some(directory) = self.directories.get(&dir) else {
                return Some(dir);
            };
            let found = !directory.replacing
                && directory
                    .entries
                    .iter()
                    .any(|item| item.entry.name == name && item.entry.kind == kind);
            if !found {
                match directory.state {
                    State::Loading => return None,
                    State::Idle => return Some(dir),
                    State::Failed if retry_failed => return Some(dir),
                    State::Failed => return None,
                    State::Ready if directory.next.is_some() => return Some(dir),
                    State::Ready => break,
                }
            }
            if !last {
                dir = child_path(&dir, name);
                self.open.insert(dir.clone());
            }
        }
        self.revealing = None;
        None
    }

    pub fn collapse(&mut self) {
        self.open.clear();
        self.revealing = None;
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        self.push_rows("", 0, &mut rows);
        rows
    }

    fn list(&self, dir: &str, cursor: Option<DirectoryCursor>) -> ListDirectory {
        ListDirectory {
            target: DirectoryTarget {
                project_directory_id: self.project.clone(),
                path: dir.to_owned(),
            },
            cursor,
            limit: MAX_PAGE_ENTRIES,
        }
    }

    fn push_rows(&self, dir: &str, depth: usize, rows: &mut Vec<Row>) {
        let Some(directory) = self.directories.get(dir) else {
            return;
        };
        for ListedEntry { entry, .. } in &directory.entries {
            let path = child_path(dir, &entry.name);
            let open = entry.kind == EntryKind::Directory && self.open.contains(&path);
            rows.push(Row::Entry {
                depth,
                path: path.clone(),
                name: entry.name.clone(),
                kind: entry.kind,
                open,
            });
            if open {
                self.push_rows(&path, depth + 1, rows);
            }
        }
        let mut notes = Vec::new();
        // A first listing or a next page shows the spinner; a refresh keeps the old entries.
        if matches!(directory.state, State::Loading)
            && (directory.entries.is_empty() || directory.next.is_some())
        {
            notes.push(Note::Loading);
        } else if matches!(directory.state, State::Failed) {
            notes.push(Note::Retry);
        } else if matches!(directory.state, State::Ready) && directory.next.is_some() {
            notes.push(Note::More);
        }
        if directory.truncated {
            notes.push(Note::Truncated);
        }
        rows.extend(notes.into_iter().map(|note| Row::Note {
            depth,
            dir: dir.to_owned(),
            note,
        }));
    }
}

fn child_path(dir: &str, name: &str) -> String {
    if dir.is_empty() {
        name.to_owned()
    } else {
        format!("{dir}/{name}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::projects::file_tree::DirectoryRevision;

    fn page(
        dir: &str,
        entries: &[(&str, EntryKind)],
        next: Option<DirectoryCursor>,
    ) -> DirectoryPage {
        DirectoryPage {
            target: DirectoryTarget {
                project_directory_id: "p".to_owned(),
                path: dir.to_owned(),
            },
            revision: DirectoryRevision("0".repeat(64)),
            entries: entries
                .iter()
                .map(|(name, kind)| DirectoryEntry {
                    name: (*name).to_owned(),
                    kind: *kind,
                })
                .collect(),
            next_cursor: next,
            scan_truncated: false,
            skipped_non_utf8: 0,
            skipped_unsafe_names: 0,
        }
    }

    fn names(rows: &[Row]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| match row {
                Row::Entry { name, .. } => Some(name.as_str()),
                Row::Note { .. } => None,
            })
            .collect()
    }

    #[test]
    fn folders_come_first_and_names_sort_within_each_group() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        tree.apply(
            "",
            page(
                "",
                &[
                    ("b.txt", EntryKind::File),
                    ("Src", EntryKind::Directory),
                    ("a", EntryKind::Directory),
                ],
                None,
            ),
        );
        assert_eq!(names(&tree.rows()), ["a", "Src", "b.txt"]);
    }

    #[test]
    fn an_open_folder_shows_its_entries_under_it() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        tree.apply(
            "",
            page(
                "",
                &[("src", EntryKind::Directory), ("README", EntryKind::File)],
                None,
            ),
        );
        assert_eq!(names(&tree.rows()), ["src", "README"]);
        // Opening a folder that was never listed asks for its listing.
        assert!(tree.toggle("src"));
        tree.request("src");
        tree.apply("src", page("src", &[("main.rs", EntryKind::File)], None));
        assert_eq!(names(&tree.rows()), ["src", "main.rs", "README"]);
        // Closing it hides the entries again, and no new listing is needed.
        assert!(!tree.toggle("src"));
        assert_eq!(names(&tree.rows()), ["src", "README"]);
    }

    #[test]
    fn a_folder_with_more_pages_offers_them_from_its_cursor() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        let cursor = DirectoryCursor {
            target: DirectoryTarget {
                project_directory_id: "p".to_owned(),
                path: String::new(),
            },
            revision: DirectoryRevision("0".repeat(64)),
            after: "a".to_owned(),
        };
        tree.apply(
            "",
            page("", &[("a", EntryKind::File)], Some(cursor.clone())),
        );
        assert_eq!(
            tree.rows().last(),
            Some(&Row::Note {
                depth: 0,
                dir: String::new(),
                note: Note::More,
            })
        );
        let next = tree.request("").expect("the next page is requested");
        assert_eq!(next.cursor, Some(cursor));
    }

    #[test]
    fn a_second_request_while_a_page_is_loading_is_skipped() {
        let mut tree = Tree::new("p".to_owned());
        assert!(tree.request("").is_some());
        assert!(tree.request("").is_none());
    }

    #[test]
    fn a_folder_on_its_way_shows_the_spinner_row_until_its_page_arrives() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        assert_eq!(
            tree.rows(),
            [Row::Note {
                depth: 0,
                dir: String::new(),
                note: Note::Loading,
            }]
        );
        tree.apply("", page("", &[("a", EntryKind::File)], None));
        assert!(!tree.rows().iter().any(|row| matches!(
            row,
            Row::Note {
                note: Note::Loading,
                ..
            }
        )));
    }

    #[test]
    fn a_failed_folder_is_listed_again_when_opened() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        tree.apply("", page("", &[("src", EntryKind::Directory)], None));
        tree.fail("src");
        assert!(tree.toggle("src"));
    }

    #[test]
    fn a_stale_listing_starts_over_from_its_first_page() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        tree.apply("", page("", &[("a", EntryKind::File)], None));
        let request = tree.restart("").expect("first stale scan can restart");
        assert_eq!(request.cursor, None);
        assert_eq!(names(&tree.rows()), ["a"]);
    }

    #[test]
    fn a_failed_refresh_keeps_an_expanded_directory_and_its_children() {
        let mut tree = Tree::new("p".into());
        tree.apply("", page("", &[("src", EntryKind::Directory)], None));
        assert!(tree.toggle("src"));
        tree.apply("src", page("src", &[("old.rs", EntryKind::File)], None));
        let mut expected = tree.rows();
        assert!(tree.restart("src").is_some());
        tree.fail("src");
        expected.push(Row::Note {
            depth: 1,
            dir: "src".into(),
            note: Note::Retry,
        });
        assert_eq!(tree.rows(), expected);
        assert_eq!(tree.request("src").unwrap().cursor, None);
    }

    #[test]
    fn later_pages_join_the_listing_in_name_order() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        let cursor = DirectoryCursor {
            target: DirectoryTarget {
                project_directory_id: "p".to_owned(),
                path: String::new(),
            },
            revision: DirectoryRevision("0".repeat(64)),
            after: "b".to_owned(),
        };
        tree.apply("", page("", &[("b", EntryKind::File)], Some(cursor)));
        tree.request("");
        tree.apply(
            "",
            page("", &[("a", EntryKind::File), ("c", EntryKind::File)], None),
        );
        assert_eq!(names(&tree.rows()), ["a", "b", "c"]);
        let more = Row::Note {
            depth: 0,
            dir: String::new(),
            note: Note::More,
        };
        assert!(!tree.rows().contains(&more));
    }

    #[test]
    fn a_restarted_listing_replaces_the_old_entries() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        tree.apply("", page("", &[("old", EntryKind::File)], None));
        assert!(tree.restart("").is_some());
        tree.apply("", page("", &[("new", EntryKind::File)], None));
        assert_eq!(names(&tree.rows()), ["new"]);
    }

    #[test]
    fn collapse_hides_children_without_discarding_loaded_folders() {
        let mut tree = Tree::new("p".into());
        tree.apply("", page("", &[("src", EntryKind::Directory)], None));
        assert!(tree.toggle("src"));
        tree.apply("src", page("src", &[("main.rs", EntryKind::File)], None));
        tree.collapse();
        assert_eq!(names(&tree.rows()), ["src"]);
        assert!(!tree.toggle("src"));
        assert_eq!(names(&tree.rows()), ["src", "main.rs"]);
    }

    #[test]
    fn git_folders_are_left_out_of_the_listing() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        tree.apply(
            "",
            page(
                "",
                &[
                    (".git", EntryKind::Directory),
                    ("src", EntryKind::Directory),
                ],
                None,
            ),
        );
        assert_eq!(names(&tree.rows()), ["src"]);
    }

    #[test]
    fn a_folder_is_only_listed_until_the_file_is_found() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        tree.apply("", page("", &[("src", EntryKind::Directory)], None));
        assert_eq!(tree.reveal_file("src/main.rs").as_deref(), Some("src"));
        tree.request("src");
        let cursor = DirectoryCursor {
            target: DirectoryTarget {
                project_directory_id: "p".to_owned(),
                path: "src".to_owned(),
            },
            revision: DirectoryRevision("0".repeat(64)),
            after: "a".to_owned(),
        };
        tree.apply(
            "src",
            page("src", &[("a.rs", EntryKind::File)], Some(cursor.clone())),
        );
        assert_eq!(tree.continue_reveal(false).as_deref(), Some("src"));
        tree.request("src");
        tree.apply(
            "src",
            page("src", &[("main.rs", EntryKind::File)], Some(cursor)),
        );
        assert_eq!(tree.continue_reveal(false), None);
        assert_eq!(names(&tree.rows()), ["src", "a.rs", "main.rs"]);
    }

    #[test]
    fn a_file_missing_from_the_first_root_page_requests_the_next_page() {
        let mut tree = Tree::new("p".to_owned());
        tree.request("");
        let cursor = DirectoryCursor {
            target: DirectoryTarget {
                project_directory_id: "p".to_owned(),
                path: String::new(),
            },
            revision: DirectoryRevision("0".repeat(64)),
            after: "a".to_owned(),
        };
        tree.apply("", page("", &[("a", EntryKind::File)], Some(cursor)));
        assert_eq!(tree.reveal_file("main.rs").as_deref(), Some(""));
    }
}
