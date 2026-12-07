//! Retained, bounded projection of authorized direct-child listings. Paths are
//! opaque project-relative identities; this owner never consults the local FS.
use super::*;
use std::{cell::Cell, collections::BTreeMap};

const MAX_DIRECTORIES: usize = 256;
const MAX_DEPTH: usize = 32;
const MAX_CACHED_ENTRIES: usize = MAX_SCAN_ENTRIES;
const CACHE_FULL: &str = "File limit reached. Collapse or refresh another folder.";

#[derive(Default)]
struct Directory {
    entries: Vec<DirectoryEntry>,
    revision: Option<DirectoryRevision>,
    next_cursor: Option<DirectoryCursor>,
    scan_truncated: bool,
    omitted: u32,
    stale: bool,
    cache_full: bool,
    pending: Option<(u64, ListDirectory)>,
    expanded: bool,
    retry: Option<(ListDirectory, std::time::Instant)>,
    retried: bool,
}
#[derive(Clone)]
pub(super) struct Row {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub kind: Option<EntryKind>,
    pub guides: String,
}
pub(super) struct Browser {
    pub target: Option<DirectoryTarget>,
    directories: BTreeMap<String, Directory>,
    rows: Vec<Row>,
    row_indices: BTreeMap<String, usize>,
    pub selected: String,
    pub focused: bool,
    pub error: Option<String>,
    pub width: u16,
    scroll: Cell<usize>,
    height: Cell<usize>,
}
impl Default for Browser {
    fn default() -> Self {
        Self {
            target: None,
            directories: BTreeMap::new(),
            rows: vec![root_row()],
            row_indices: BTreeMap::from([(String::new(), 0)]),
            selected: String::new(),
            focused: true,
            error: None,
            width: 28,
            scroll: Cell::new(0),
            height: Cell::new(1),
        }
    }
}
impl Browser {
    pub fn bind(&mut self, project: &str) {
        if self
            .target
            .as_ref()
            .is_some_and(|t| t.project_directory_id == project)
        {
            return;
        }
        self.directories.clear();
        self.directories.insert(
            String::new(),
            Directory {
                expanded: true,
                ..Default::default()
            },
        );
        self.target = Some(DirectoryTarget {
            project_directory_id: project.into(),
            path: String::new(),
        });
        self.selected.clear();
        self.error = None;
        self.scroll.set(0);
        self.rebuild_rows();
    }
    /// Revoke presentation only; unsaved buffers and unknown-save custody remain
    /// with Files and the parent workbench's original session owner.
    pub fn revoke(&mut self) {
        self.directories.clear();
        self.directories.insert(String::new(), Directory::default());
        self.selected.clear();
        self.scroll.set(0);
        self.rebuild_rows();
    }
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }
    fn rebuild_rows(&mut self) {
        let mut rows = vec![root_row()];
        self.children("", 1, "", &mut rows);
        self.row_indices = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| row.kind.is_some())
            .map(|(index, row)| (row.path.clone(), index))
            .collect();
        self.rows = rows;
    }
    fn children(&self, path: &str, depth: usize, guides: &str, rows: &mut Vec<Row>) {
        let Some(node) = self.directories.get(path).filter(|n| n.expanded) else {
            return;
        };
        // Wire order stays untouched for cursor validation. Presentation puts
        // directories first, then exact UTF-8 names, without changing identity.
        let mut entries: Vec<_> = node.entries.iter().collect();
        entries.sort_by(|a, b| {
            (a.kind != EntryKind::Directory, &a.name)
                .cmp(&(b.kind != EntryKind::Directory, &b.name))
        });
        let notice = if node.cache_full {
            Some(CACHE_FULL.into())
        } else if node.stale {
            Some("Listing not current · r refresh".into())
        } else if node.next_cursor.is_some() {
            Some("m next page".into())
        } else if node.revision.is_some()
            && node.entries.is_empty()
            && !node.scan_truncated
            && node.omitted == 0
        {
            Some("Empty directory".into())
        } else {
            None
        };
        for (index, entry) in entries.iter().enumerate() {
            let child = child_path(path, &entry.name);
            let last = index + 1 == entries.len() && notice.is_none();
            rows.push(Row {
                path: child.clone(),
                name: entry.name.clone(),
                depth,
                kind: Some(entry.kind),
                guides: format!("{guides}{}", if last { "└─" } else { "├─" }),
            });
            if entry.kind == EntryKind::Directory {
                let guides = format!("{guides}{}", if last { "  " } else { "│ " });
                self.children(&child, depth + 1, &guides, rows);
            }
        }
        if let Some(name) = notice {
            rows.push(Row {
                path: path.into(),
                name,
                depth,
                kind: None,
                guides: format!("{guides}└─"),
            });
        }
    }
    pub fn selected_row(&self) -> Option<&Row> {
        self.row_indices
            .get(&self.selected)
            .map(|&index| &self.rows[index])
    }
    pub fn selected_directory(&self) -> &str {
        match self.selected_row() {
            Some(row) if row.kind == Some(EntryKind::Directory) => &row.path,
            _ => parent_path(&self.selected),
        }
    }
    pub fn listing_summary(&self) -> Option<String> {
        let node = self.directories.get(self.selected_directory())?;
        if !node.expanded || node.stale || node.cache_full || node.next_cursor.is_some() {
            return None;
        }
        match (node.scan_truncated, node.omitted) {
            (true, 0) => Some("Listing truncated".into()),
            (true, omitted) => Some(format!("Truncated · {omitted} skipped")),
            (false, 0) => None,
            (false, 1) => Some("1 name skipped".into()),
            (false, omitted) => Some(format!("{omitted} names skipped")),
        }
    }
    pub fn has_next_page(&self) -> bool {
        self.directories
            .get(self.selected_directory())
            .is_some_and(|node| !node.cache_full && !node.stale && node.next_cursor.is_some())
    }
    pub fn expanded(&self, path: &str) -> bool {
        self.directories.get(path).is_some_and(|node| node.expanded)
    }
    pub fn navigate(&mut self, delta: isize) {
        let index = self.row_indices.get(&self.selected).copied().unwrap_or(0);
        let selectable = |row: &&Row| row.kind.is_some();
        let steps = delta.unsigned_abs() + 1;
        let row = if delta < 0 {
            self.rows[..=index]
                .iter()
                .rev()
                .filter(selectable)
                .take(steps)
                .last()
        } else {
            self.rows[index..]
                .iter()
                .filter(selectable)
                .take(steps)
                .last()
        };
        if let Some(row) = row {
            self.selected.clone_from(&row.path);
        }
        self.error = None;
    }
    pub fn page(&mut self, forward: bool) {
        let delta = self.height.get().max(1) as isize;
        self.navigate(if forward { delta } else { -delta });
    }
    pub fn top(&mut self) {
        self.selected.clear();
        self.scroll.set(0);
    }
    pub fn end(&mut self) {
        if let Some(row) = self.rows.iter().rev().find(|r| r.kind.is_some()) {
            self.selected.clone_from(&row.path);
        }
    }
    pub fn parent(&mut self) {
        let path = self.selected.clone();
        if self.expanded(&path) {
            self.collapse(&path);
        } else {
            self.selected = parent_path(&path).into();
        }
    }
    pub fn collapse(&mut self, path: &str) {
        for (key, node) in &mut self.directories {
            if key == path || descendant(key, path) {
                node.pending = None;
                node.retry = None;
            }
            node.cache_full = false;
        }
        if let Some(node) = self.directories.get_mut(path) {
            node.expanded = false;
        }
        if descendant(&self.selected, path) {
            self.selected = path.into();
        }
        self.error = None;
        self.rebuild_rows();
    }
    fn evict_collapsed(&mut self, keep: &str) {
        let collapsed: Vec<_> = self
            .directories
            .iter()
            .filter(|(path, node)| {
                !node.expanded && path.as_str() != keep && !descendant(keep, path)
            })
            .map(|(path, _)| path.clone())
            .collect();
        self.directories.retain(|path, _| {
            !collapsed
                .iter()
                .any(|root| path == root || descendant(path, root))
        });
    }
    /// Expanding a loaded node is entirely local. Only the explicitly opened
    /// directory may issue a request; descendants never recursively preload.
    pub fn expand(&mut self, path: &str) -> bool {
        if self.ancestor_refreshing(path) {
            return false;
        }
        if !self.directories.contains_key(path) {
            if path.split('/').count() > MAX_DEPTH {
                self.error = Some("Folder depth limit reached.".into());
                return false;
            }
            if self.directories.len() >= MAX_DIRECTORIES {
                self.evict_collapsed(path);
                if self.directories.len() >= MAX_DIRECTORIES {
                    self.error =
                        Some("Folder limit reached. Collapse a folder, then retry.".into());
                    return false;
                }
            }
            self.directories.insert(path.into(), Directory::default());
        }
        let node = self.directories.get_mut(path).expect("directory inserted");
        let changed = !node.expanded;
        node.expanded = true;
        let load = (node.revision.is_none() || node.stale) && node.pending.is_none();
        if changed {
            self.rebuild_rows();
        }
        load
    }
    pub fn first_child(&mut self, path: &str) {
        if let Some(row) = self
            .rows
            .iter()
            .find(|r| r.kind.is_some() && r.path != path && parent_path(&r.path) == path)
        {
            self.selected.clone_from(&row.path);
        }
    }
    fn ancestor_refreshing(&self, path: &str) -> bool {
        self.directories.iter().any(|(parent, node)| {
            descendant(path, parent)
                && node
                    .pending
                    .as_ref()
                    .is_some_and(|(_, request)| request.cursor.is_none())
        })
    }
    pub fn begin(
        &mut self,
        id: u64,
        project: String,
        path: String,
        more: bool,
    ) -> Option<FileRequest> {
        let target = DirectoryTarget {
            project_directory_id: project,
            path: path.clone(),
        };
        if !target.valid() {
            return None;
        }
        self.bind(&target.project_directory_id);
        if self.ancestor_refreshing(&path) {
            return None;
        }
        // Requests must originate from a current directory row, not arbitrary
        // string concatenation or a stale selected name.
        if !self
            .row_indices
            .get(&path)
            .is_some_and(|&index| self.rows[index].kind == Some(EntryKind::Directory))
        {
            return None;
        }
        if !self.directories.contains_key(&path) && !self.expand(&path) {
            return None;
        }
        let node = self.directories.get(&path)?;
        let cursor = if more {
            if node.pending.is_some() || node.retry.is_some() || node.stale {
                return None;
            }
            Some(node.next_cursor.clone()?)
        } else {
            None
        };
        let request = ListDirectory {
            target,
            cursor,
            limit: MAX_PAGE_ENTRIES,
        };
        if !request.valid() {
            return None;
        }
        if !more {
            // Cancel descendant requests, not the authorized rows they already published.
            for (child, node) in &mut self.directories {
                if descendant(child, &path) {
                    node.pending = None;
                    node.retry = None;
                }
            }
        }
        let node = self.directories.get_mut(&path)?;
        let changed = !node.expanded;
        node.expanded = true;
        node.pending = Some((id, request.clone()));
        node.retry = None;
        node.retried = false;
        self.error = None;
        if changed {
            self.rebuild_rows();
        }
        Some(FileRequest::List { id, request })
    }
    pub fn retry(&mut self, id: u64) -> Option<FileRequest> {
        let now = std::time::Instant::now();
        let node = self.directories.values_mut().find(|node| {
            node.expanded
                && node.pending.is_none()
                && node.retry.as_ref().is_some_and(|(_, time)| now >= *time)
        })?;
        let (request, _) = node.retry.take()?;
        node.retried = true;
        node.pending = Some((id, request.clone()));
        Some(FileRequest::List { id, request })
    }
    pub fn apply(
        &mut self,
        id: u64,
        request: ListDirectory,
        result: Result<DirectoryListing, ClientError>,
    ) -> Result<(), ClientError> {
        let path = &request.target.path;
        if self
            .target
            .as_ref()
            .is_none_or(|t| t.project_directory_id != request.target.project_directory_id)
            || self
                .directories
                .get(path)
                .and_then(|node| node.pending.as_ref())
                .is_none_or(|(pending_id, pending)| *pending_id != id || pending != &request)
        {
            return Err(ClientError::StaleContext);
        }
        self.directories
            .get_mut(path)
            .expect("matched node")
            .pending = None;
        self.error = None;
        if matches!(
            &result,
            Err(ClientError::Unauthorized | ClientError::Forbidden)
        ) {
            self.revoke();
            return Ok(());
        }
        match result {
            Ok(DirectoryListing::StaleCursor) => {
                let node = self.directories.get_mut(path).expect("matched node");
                node.next_cursor = None;
                if !node.retried {
                    node.retry = Some((
                        ListDirectory {
                            cursor: None,
                            ..request.clone()
                        },
                        std::time::Instant::now(),
                    ));
                } else {
                    self.read_failed(path);
                }
            }
            Ok(DirectoryListing::Page(page)) => {
                // ServiceConnection::list_directory already validates the page.
                // Check the request identity and consistency with retained rows.
                let node = self.directories.get(path).expect("matched node");
                let invalid = request.cursor.is_some()
                    && (node.revision.as_ref() != Some(&page.revision)
                        || node.entries.last().is_some_and(|e| {
                            page.entries.first().is_some_and(|n| n.name <= e.name)
                        }));
                if invalid {
                    return Err(ClientError::InvalidResponse);
                }
                let keep = |key: &str| {
                    if request.cursor.is_some() || !descendant(key, path) {
                        return true;
                    }
                    let relative = if path.is_empty() {
                        key
                    } else {
                        &key[path.len() + 1..]
                    };
                    let name = relative.split('/').next().unwrap_or_default();
                    page.entries
                        .binary_search_by(|entry| entry.name.as_str().cmp(name))
                        .is_ok_and(|index| page.entries[index].kind == EntryKind::Directory)
                };
                let count = |directories: &BTreeMap<String, Directory>| {
                    directories
                        .iter()
                        .filter(|(key, _)| {
                            keep(key) && (key.as_str() != path || request.cursor.is_some())
                        })
                        .map(|(_, node)| node.entries.len())
                        .sum::<usize>()
                        + page.entries.len()
                };
                if count(&self.directories) > MAX_CACHED_ENTRIES {
                    self.evict_collapsed(path);
                    if count(&self.directories) > MAX_CACHED_ENTRIES {
                        self.directories
                            .get_mut(path)
                            .expect("matched node")
                            .cache_full = true;
                        self.error = Some(CACHE_FULL.into());
                        self.rebuild_rows();
                        return Ok(());
                    }
                }
                self.directories.retain(|key, _| keep(key));
                let node = self.directories.get_mut(path).expect("matched node");
                if request.cursor.is_none() {
                    node.entries = page.entries;
                } else {
                    node.entries.extend(page.entries);
                }
                node.revision = Some(page.revision);
                node.scan_truncated = page.scan_truncated;
                node.omitted = page.skipped_non_utf8 + page.skipped_unsafe_names;
                node.stale = false;
                node.cache_full = false;
                node.next_cursor = page.next_cursor;
            }
            Err(error) => {
                let node = self.directories.get_mut(path).expect("matched node");
                if !node.retried && !matches!(error, ClientError::InvalidResponse) {
                    node.retry = Some((
                        request.clone(),
                        std::time::Instant::now() + std::time::Duration::from_millis(200),
                    ));
                    return Ok(());
                }
                self.read_failed(path);
            }
        }
        self.rebuild_rows();
        self.repair_selection();
        Ok(())
    }
    fn read_failed(&mut self, path: &str) {
        self.directories.get_mut(path).expect("matched node").stale = true;
        self.error = Some("Couldn't read the folder. Press r to refresh.".into());
    }
    fn repair_selection(&mut self) {
        while !self.row_indices.contains_key(&self.selected) {
            self.selected = parent_path(&self.selected).into();
        }
    }
    pub fn viewport_top(&self, height: usize) -> usize {
        self.height.set(height.max(1));
        let selected = self
            .row_indices
            .get(&self.selected)
            .copied()
            .unwrap_or(0)
            .saturating_sub(1);
        let rows = self.rows.len().saturating_sub(1);
        let mut top = self.scroll.get().min(rows.saturating_sub(height));
        if selected < top {
            top = selected;
        } else if selected >= top.saturating_add(height) {
            top = selected.saturating_sub(height.saturating_sub(1));
        }
        self.scroll.set(top);
        top
    }
}
fn root_row() -> Row {
    Row {
        path: String::new(),
        name: "/".into(),
        depth: 0,
        kind: Some(EntryKind::Directory),
        guides: String::new(),
    }
}
fn descendant(path: &str, parent: &str) -> bool {
    path != parent
        && (parent.is_empty()
            || path
                .strip_prefix(parent)
                .is_some_and(|suffix| suffix.starts_with('/')))
}
fn parent_path(path: &str) -> &str {
    path.rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("")
}
fn child_path(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.into()
    } else {
        format!("{parent}/{name}")
    }
}
