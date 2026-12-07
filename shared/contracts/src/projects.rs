//! Durable project identity. Paths refer to the selected runtime, not the frontend.
pub mod git;
pub mod language;
pub mod terminal;
use serde::{Deserialize, Serialize};
pub mod editor;
pub mod file_tree;
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectDirectory {
    pub id: String,
    pub label: String,
    pub path: String,
    #[serde(default)]
    pub record_id: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ProjectTarget {
    Saved(i64),
    Registered(String),
    Directory(String),
    Create { title: String, path: String },
    Default,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectSelection {
    pub record: Option<crate::conversations::sessions::StoredProject>,
    pub directory: Option<ProjectDirectory>,
}

/// Folders directly inside one folder under the machine's home, for Add project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DirectoryListing {
    /// Absolute path of the listed folder.
    pub path: String,
    /// The folder above, or none at home.
    pub parent: Option<String>,
    pub folders: Vec<BrowsedFolder>,
    /// More folders were there than one listing returns.
    pub truncated: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BrowsedFolder {
    pub name: String,
    pub path: String,
    /// The folder is a git repository.
    pub git: bool,
}

/// Clone a git URL into a new folder `name` inside `parent`, under home.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CloneProject {
    /// An https or ssh git URL.
    pub url: String,
    /// Absolute or `~/` path of an existing folder under home.
    pub parent: String,
    /// The new folder's name; none uses the repository's name.
    pub name: Option<String>,
}

/// A new empty folder `name` inside `parent`, under home, made a git repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewProjectFolder {
    /// Absolute or `~/` path of an existing folder under home.
    pub parent: String,
    /// The new folder's name, without slashes; it must not exist yet.
    pub name: String,
}

/// A repository of the signed-in GitHub account.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubRepo {
    /// owner/name
    pub full_name: String,
    pub description: Option<String>,
    pub private: bool,
    pub clone_url: String,
    /// ISO 8601 time of the last push, as GitHub reports it.
    pub pushed_at: Option<String>,
}

/// Newest push first. `account` is none when no GitHub account is connected.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GithubRepoPage {
    pub account: Option<String>,
    pub repos: Vec<GithubRepo>,
    pub next_page: Option<u32>,
}

/// A committed selection and the exact request it answered, before path resolution.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct OpenedProject {
    pub target: ProjectTarget,
    pub chat_id: Option<i64>,
    pub selection: ProjectSelection,
}

/// Both ends of an existing saved project-to-folder link.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SavedProjectIdentity {
    pub project_id: i64,
    pub directory_id: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RenameProject {
    pub project: SavedProjectIdentity,
    pub expected_title: String,
    pub title: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProjectToolCounts {
    pub project: SavedProjectIdentity,
    /// Non-retired definitions on this project (including disabled).
    pub hooks: u64,
    /// Distinct names with a SKILL.md file in the project's skill roots.
    pub skills: u32,
    /// True if the bounded metadata scan could not inspect every entry.
    pub skills_truncated: bool,
}

/// Update Kanto's registration after moving the directory; never moves files.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RelocateProject {
    pub project: SavedProjectIdentity,
    pub expected_path: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgetProject {
    pub project: SavedProjectIdentity,
    pub expected_visible: bool,
}

impl ForgetProject {
    pub fn valid(&self) -> bool {
        self.expected_visible
            && self.project.project_id > 0
            && !self.project.directory_id.is_empty()
            && self.project.directory_id.len() <= 128
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForgottenProject {
    pub project: SavedProjectIdentity,
    pub visible: bool,
}

/// A first file acquisition creates its chat without sending a message or running a model.
/// Repeating this exact request in the original session/device returns the same chat.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrepareChatWorkspace {
    pub operation_id: String,
    pub chat_id: i64,
}

/// The access level the person last picked per project; new chats there start with it.
/// Without one, a new chat uses the setup default access.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub struct RememberedAccess {
    /// Chats with no project.
    pub chat: Option<crate::runs::access::AccessScope>,
    /// Keyed by project id (`ProjectDirectory::id`).
    pub projects: std::collections::BTreeMap<String, crate::runs::access::AccessScope>,
}

/// `PUT /api/projects/access`: remember one choice. No project id means chats with no project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub struct RememberAccess {
    pub project_id: Option<String>,
    pub access_scope: crate::runs::access::AccessScope,
}

/// The actual authorized scratch location. This is never a selected user project.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChatWorkspace {
    pub chat_id: i64,
    pub directory_id: String,
    pub path: String,
}
