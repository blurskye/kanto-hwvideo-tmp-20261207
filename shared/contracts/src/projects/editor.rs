//! Revision-bound human editor operations. Expected revisions are not grants.
use super::file_tree::{valid_project_directory_id, valid_relative_path};
use serde::{Deserialize, Serialize};
mod retained;
pub use retained::RetainedDocumentCapture;

pub const MAX_FILE_BYTES: usize = 256 * 1024;
/// Editor ingress status for an authorized target that cannot be opened as text.
pub const FILE_UNAVAILABLE_STATUS: u16 = 410;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileTarget {
    pub project_directory_id: String,
    pub path: String,
}
impl FileTarget {
    pub fn valid(&self) -> bool {
        valid_project_directory_id(&self.project_directory_id) && valid_relative_path(&self.path)
    }
}

/// Opaque content revision, computed by the runtime from exact UTF-8 bytes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FileRevision(pub String);
impl FileRevision {
    pub fn valid(&self) -> bool {
        self.0.len() == 64 && self.0.bytes().all(|b| b.is_ascii_hexdigit())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileSnapshot {
    pub target: FileTarget,
    pub revision: FileRevision,
    pub content: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SaveFile {
    pub target: FileTarget,
    pub expected_revision: FileRevision,
    pub content: String,
}
impl SaveFile {
    pub fn valid(&self) -> bool {
        self.target.valid()
            && self.expected_revision.valid()
            && self.content.len() <= MAX_FILE_BYTES
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
pub enum SaveOutcome {
    Saved { file: FileSnapshot },
    Conflict { current_revision: FileRevision },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths_and_revision_are_bounded_not_authority() {
        let target = |path: &str| FileTarget {
            project_directory_id: "grant".into(),
            path: path.into(),
        };
        assert!(target("src/日本.rs").valid());
        for path in [
            "",
            "/etc/passwd",
            "../x",
            "a/../x",
            "./a",
            "a//x",
            "a/",
            "a\0b",
        ] {
            assert!(!target(path).valid(), "{path:?}");
        }
        assert!(FileRevision("ab".repeat(32)).valid());
        assert!(!FileRevision("unknown".into()).valid());
    }
    #[test]
    fn save_intent_cannot_carry_caller_authority() {
        let value = serde_json::json!({"target":{"project_directory_id":"grant","path":"a"},
            "expected_revision":"ab".repeat(32),"content":"","principal":"other"});
        assert!(serde_json::from_value::<SaveFile>(value).is_err());
    }
}
