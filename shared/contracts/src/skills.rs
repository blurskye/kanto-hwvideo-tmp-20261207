//! Skills and agents stored as files. A skill is a folder with a `SKILL.md`; an
//! agent file is a Claude Code style markdown file. Both live either in the
//! user's own folders ("Just me") or in the project ("This project").
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillScope {
    /// The personal skills and agents folders: every project, only this user.
    Personal,
    /// The project's own folders, committed with the repository.
    Project,
}

/// Project identifiers here are registered directory IDs, like those in `SkillTarget`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillListingScope {
    Personal,
    Project(String),
    AllProjects,
}

impl SkillListingScope {
    pub fn first_page(self) -> SkillListingRequest {
        SkillListingRequest {
            scope: self,
            limit: 100,
            cursor: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillListingRequest {
    pub scope: SkillListingScope,
    /// Maximum number of copies on this page, between 1 and 100.
    pub limit: u16,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillListingEntry {
    pub target: SkillTarget,
    /// Saved project ID, when the registered directory is linked to one.
    pub project_id: Option<i64>,
    pub path: String,
    /// Lower wins within a project: 0 for project copies, 1 for personal copies.
    pub precedence: u8,
    pub description: String,
    pub enabled: bool,
    pub updatable: bool,
    /// Personal copy shadowed by this project entry in an All Projects listing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub personal_copy: Option<SkillCopy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillListingPage {
    pub entries: Vec<SkillListingEntry>,
    /// A page may contain fewer than `limit` entries, even when there is more to read.
    pub next_cursor: Option<String>,
}

impl SkillListingPage {
    /// Groups a Personal or Project page for views that display one row per
    /// skill. Copies arrive in name order, with the winning copy first.
    pub fn into_skill_views(self) -> Vec<SkillView> {
        let mut views: Vec<SkillView> = Vec::new();
        for entry in self.entries {
            let copy = SkillCopy {
                scope: entry.target.scope,
                path: entry.path,
                updatable: entry.updatable,
            };
            if let Some(view) = views
                .last_mut()
                .filter(|view| view.name == entry.target.name)
            {
                view.copies.push(copy);
            } else {
                views.push(SkillView {
                    name: entry.target.name,
                    description: entry.description,
                    enabled: entry.enabled,
                    copies: std::iter::once(copy).chain(entry.personal_copy).collect(),
                });
            }
        }
        views
    }
}

/// One folder holding a skill, in one of the two places.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillCopy {
    pub scope: SkillScope,
    /// Absolute path of the skill folder.
    pub path: String,
    /// Whether the install source was recorded, so Update can fetch it again.
    pub updatable: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillView {
    pub name: String,
    pub description: String,
    pub enabled: bool,
    /// Where the skill is found. When both places hold it, the project copy wins.
    pub copies: Vec<SkillCopy>,
}

/// Every request that touches a project names it by its directory id; personal
/// operations ignore it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillTarget {
    pub name: String,
    pub scope: SkillScope,
    #[serde(default)]
    pub project_directory_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetSkillEnabled {
    pub name: String,
    pub enabled: bool,
}

/// A git URL (https or ssh) or an absolute folder on the machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSource {
    pub source: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillFilePreview {
    pub path: String,
    pub bytes: u64,
}

/// What a skill contains, shown before anything is installed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPreview {
    pub name: String,
    /// Commit of the Git checkout used for this preview; absent for a local folder.
    pub git_commit: Option<String>,
    pub description: String,
    pub files: Vec<SkillFilePreview>,
    /// The start of `SKILL.md`, so the person can read what the agent will be told.
    pub instructions: String,
    /// True when the folder holds anything other than markdown and plain text.
    /// Complete file count; `files` contains only the first preview entries.
    pub total_files: usize,
    pub has_scripts: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallSkill {
    pub source: String,
    /// Git installs must match the checkout the user previewed.
    pub git_commit: Option<String>,
    /// The skill's name, as listed by the preview.
    pub name: String,
    pub scope: SkillScope,
    #[serde(default)]
    pub project_directory_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransferSkill {
    pub name: String,
    pub from: SkillScope,
    pub to: SkillScope,
    #[serde(default)]
    pub project_directory_id: Option<String>,
    /// Move removes the original; copy keeps it.
    pub remove_original: bool,
}

/// An agent loaded from a markdown file. Read-only in Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileAgent {
    pub id: String,
    pub name: String,
    pub description: String,
    /// Claude Code tool names as written in the file; None means every tool.
    pub tools: Option<Vec<String>>,
    /// The model as written in the file, such as `sonnet` or `inherit`.
    pub model: Option<String>,
    pub prompt: String,
    pub path: String,
    pub scope: SkillScope,
}
