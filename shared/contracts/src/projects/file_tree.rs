//! Direct-child listing of an exact granted directory, not an ambient file tree.
use serde::{Deserialize, Serialize};

pub const MAX_PAGE_ENTRIES: u16 = 128;
/// Even with 255-byte names that double when JSON-escaped, the response fits 4 MiB.
pub const BULK_PAGE_ENTRIES: u16 = 7500;
pub const MAX_SCAN_ENTRIES: usize = 8192;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryTarget {
    pub project_directory_id: String,
    /// Empty means the granted root. Otherwise a canonical relative path.
    pub path: String,
}
impl DirectoryTarget {
    pub fn valid(&self) -> bool {
        valid_project_directory_id(&self.project_directory_id)
            && (self.path.is_empty() || valid_relative_path(&self.path))
    }
    pub fn child(&self, name: &str) -> Option<String> {
        if !valid_name(name) {
            return None;
        }
        let path = if self.path.is_empty() {
            name.into()
        } else {
            format!("{}/{name}", self.path)
        };
        (path.len() <= 4096).then_some(path)
    }
}
pub(super) fn valid_project_directory_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 256 && !id.chars().any(char::is_control)
}

pub(super) fn valid_relative_path(path: &str) -> bool {
    path.len() <= 4096 && path.split('/').all(valid_name)
}

pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.chars().any(char::is_control)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DirectoryRevision(pub String);
impl DirectoryRevision {
    pub fn valid(&self) -> bool {
        self.0.len() == 64 && self.0.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

/// A progress marker, never a permission. Bound to target and observed revision.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryCursor {
    pub target: DirectoryTarget,
    pub revision: DirectoryRevision,
    pub after: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ListDirectory {
    pub target: DirectoryTarget,
    pub cursor: Option<DirectoryCursor>,
    pub limit: u16,
}
impl ListDirectory {
    pub fn valid(&self) -> bool {
        self.target.valid()
            && ((1..=MAX_PAGE_ENTRIES).contains(&self.limit) || self.limit == BULK_PAGE_ENTRIES)
            && self.cursor.as_ref().is_none_or(|c| {
                c.target == self.target && c.revision.valid() && valid_name(&c.after)
            })
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EntryKind {
    Directory,
    File,
    Symlink,
    Other,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryEntry {
    pub name: String,
    pub kind: EntryKind,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DirectoryPage {
    pub target: DirectoryTarget,
    pub revision: DirectoryRevision,
    /// Sorted by exact UTF-8 name; only direct children, including hidden files.
    pub entries: Vec<DirectoryEntry>,
    pub next_cursor: Option<DirectoryCursor>,
    /// Only the first MAX_SCAN_ENTRIES raw children were examined. No complete
    /// directory claim is valid, even when next_cursor is None.
    pub scan_truncated: bool,
    /// Omission counts cover this bounded scan, not the whole project.
    pub skipped_non_utf8: u32,
    pub skipped_unsafe_names: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "outcome",
    content = "page",
    rename_all = "snake_case",
    deny_unknown_fields
)]
// Nearly every listing is a page, so a box would add an allocation to almost every one.
#[allow(clippy::large_enum_variant)]
pub enum DirectoryListing {
    Page(DirectoryPage),
    StaleCursor,
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn file_tree_intent_accepts_root_but_never_traversal_or_caller_authority() {
        let target = |path: &str| DirectoryTarget {
            project_directory_id: "grant".into(),
            path: path.into(),
        };
        assert!(target("").valid());
        assert!(target("src/日本").valid());
        for path in ["/", "../x", "a/../x", "./a", "a//x", "a/", "a\0b"] {
            assert!(!target(path).valid());
        }
        for name in ["", ".", "..", "a/b", "a\nb"] {
            assert!(!valid_name(name));
        }
        let request = ListDirectory {
            target: target(""),
            cursor: None,
            limit: 128,
        };
        assert!(request.valid());
        let mut value = serde_json::to_value(&request).unwrap();
        value["principal"] = "other".into();
        assert!(serde_json::from_value::<ListDirectory>(value).is_err());
        assert!(!ListDirectory {
            limit: 129,
            ..request
        }
        .valid());
    }
}
