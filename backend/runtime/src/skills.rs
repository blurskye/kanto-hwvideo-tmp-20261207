//! Skills: folders with a `SKILL.md` (a name, a one-line description, then the
//! full instructions) in the open Agent Skills format that Claude Code, Codex
//! and Pi also read. Only each skill's name, description and file path go into
//! the agent's prompt; the agent reads `SKILL.md` with the normal read tool.
//! `store` installs, moves, copies and removes skill folders.
pub(crate) mod files;
mod locations;
pub mod settings;
#[cfg(unix)]
pub mod store;
#[cfg(windows)]
#[path = "skills/store/windows.rs"]
pub mod store;

pub use locations::Locations;

use files::Root;

use kanto_contracts::skills::{SkillCopy, SkillScope, SkillView};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// File inside an installed skill that remembers where it came from.
pub(crate) const SOURCE_FILE: &str = ".kanto-source";
/// An installation without an update source still belongs in Settings.
const INSTALLED_FILE: &str = ".kanto-installed";
/// Most skills named in a prompt; the rest are still managed in Settings.
const MAX_LISTED: usize = 128;
const MAX_DISCOVERED: usize = 1024;
const MAX_DESCRIPTION: usize = 400;

/// One skill folder found on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    pub scope: SkillScope,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub(crate) struct SkillFolder {
    path: PathBuf,
    device: u64,
    inode: u64,
    // Use birth time when the filesystem provides it, in case it reuses an inode.
    created: Option<std::time::Duration>,
    #[serde(skip)]
    root: Option<Root>,
}

impl PartialEq for SkillFolder {
    fn eq(&self, other: &Self) -> bool {
        self.path == other.path
            && self.device == other.device
            && self.inode == other.inode
            && self.created == other.created
    }
}

impl Eq for SkillFolder {}

impl SkillFolder {
    fn from_root(root: &Root) -> Option<Self> {
        // A path that cannot be named in the prompt cannot be frozen in a run.
        root.path().to_str()?;
        let directory = root.directory().ok()?;
        let metadata = directory.metadata().ok()?;
        #[cfg(unix)]
        let (device, inode) = {
            use std::os::unix::fs::MetadataExt;
            (metadata.dev(), metadata.ino())
        };
        #[cfg(windows)]
        let (device, inode) = {
            let identity = kanto_platform::private_file::file_identity(&directory).ok()?;
            (identity.volume, identity.index)
        };
        Some(Self {
            path: root.path().to_owned(),
            device,
            inode,
            created: metadata
                .created()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()),
            root: Some(root.clone()),
        })
    }

    pub(crate) fn reopen(&mut self) {
        // An inode alone can be reused after its live descriptor is dropped.
        if self.root.is_none() && self.created.is_some() {
            self.root = Root::exact(&self.path)
                .filter(|root| Self::from_root(root).is_some_and(|current| current == *self));
        }
    }
}

impl Found {
    pub fn file(&self) -> PathBuf {
        self.dir.join("SKILL.md")
    }
}

/// A password or token in the URL would be written into the skill's source file.
pub(crate) fn embeds_credentials(source: &str) -> bool {
    let Some((scheme, rest)) = source.split_once("://") else {
        return false;
    };
    let authority = rest.split('/').next().unwrap_or_default();
    match authority.rsplit_once('@') {
        // An ssh user name is not a secret, but an https user name is often a token.
        Some((user, _)) => scheme == "https" || user.contains(':'),
        None => false,
    }
}

pub fn valid_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A project card needs only names with a manifest, never descriptions or instructions.
#[cfg(unix)]
pub(crate) fn count_project_skill_manifests(
    path: PathBuf,
    directory: crate::projects::Directory,
) -> (u32, bool) {
    let locations = Locations {
        data_dir: PathBuf::new(),
        home: None,
        project: None,
        opened_project: Some(Root::from_directory(path, directory)),
    };
    let mut names = HashSet::new();
    let mut truncated = false;
    for (root, _) in locations.skill_roots(SkillScope::Project) {
        let Ok(listing) = root.list_limited(MAX_DISCOVERED) else {
            truncated = true;
            continue;
        };
        truncated |= listing.truncated;
        for name in listing.dirs {
            if valid_name(&name)
                && !names.contains(&name)
                && root
                    .child(&name)
                    .is_some_and(|child| child.is_file("SKILL.md"))
            {
                names.insert(name);
            }
        }
    }
    (names.len() as u32, truncated)
}

/// Skill folders of one scope. The first folder wins when a name repeats. A
/// linked folder or file is not a skill and is left out.
pub fn discover(locations: &Locations, scope: SkillScope) -> Vec<Found> {
    discover_with(locations, scope, false, |skill, _| Some(skill))
}

fn discover_with<T>(
    locations: &Locations,
    scope: SkillScope,
    include_broken: bool,
    mut map: impl FnMut(Found, &Root) -> Option<T>,
) -> Vec<T> {
    let mut found = Vec::new();
    let mut broken = Vec::new();
    let mut names = HashSet::new();
    let mut remaining = MAX_DISCOVERED;
    for (root, installed) in locations.skill_roots(scope) {
        let Ok(listing) = root.list_limited(remaining) else {
            continue;
        };
        remaining = remaining
            .saturating_sub(listing.dirs.len() + listing.files.len() + listing.skipped_links);
        for name in listing.dirs {
            if !valid_name(&name) || names.contains(&name) {
                continue;
            }
            let Some(dir) = root.child(&name) else {
                continue;
            };
            let description = description(&dir);
            let valid = description.is_some();
            if !valid && !(include_broken && broken_install(&dir, installed)) {
                continue;
            }
            let skill = Found {
                name: name.clone(),
                description: description.unwrap_or_else(|| "Cannot read SKILL.md.".into()),
                dir: dir.path().to_owned(),
                scope,
            };
            if let Some(entry) = map(skill, &dir) {
                if valid {
                    names.insert(name);
                    found.push(entry);
                } else {
                    broken.push((name, entry));
                }
            }
        }
    }
    found.extend(
        broken
            .into_iter()
            .filter_map(|(name, entry)| names.insert(name).then_some(entry)),
    );
    found
}

/// Recognize broken skills in the managed root without treating markers as provenance.
pub(super) fn broken_install(dir: &Root, installed: bool) -> bool {
    installed
        && (dir.state("SKILL.md") != files::Entry::Missing
            || dir.is_file(SOURCE_FILE)
            || dir.state(INSTALLED_FILE) != files::Entry::Missing)
}

/// The description from a skill folder's `SKILL.md`; None when the file (a
/// regular file, not a link) or the description is missing.
pub(crate) fn description(dir: &Root) -> Option<String> {
    let (bytes, total) = dir.read_limited("SKILL.md", 64 * 1024)?;
    let text = match std::str::from_utf8(&bytes) {
        Ok(text) => text,
        // Only an incomplete character at the artificial read boundary is omitted.
        Err(error) if error.error_len().is_none() && total > bytes.len() as u64 => {
            std::str::from_utf8(&bytes[..error.valid_up_to()]).ok()?
        }
        Err(_) => return None,
    };
    Some(
        crate::frontmatter::parse(&text)?
            .text("description")?
            .chars()
            .take(MAX_DESCRIPTION)
            .collect(),
    )
}

/// The skills an agent is told about and the total before the prompt cap.
pub(crate) fn active(
    locations: &Locations,
    disabled: &HashSet<String>,
) -> (Vec<(Found, SkillFolder)>, usize) {
    let mut skills = BTreeMap::new();
    let mut names = HashSet::new();
    for scope in [SkillScope::Project, SkillScope::Personal] {
        discover_with(locations, scope, false, |skill, root| {
            if disabled.contains(&skill.name) || names.contains(&skill.name) {
                return None;
            }
            let folder = SkillFolder::from_root(root)?;
            names.insert(skill.name.clone());
            skills.insert(skill.name.clone(), (skill, folder));
            // Hold descriptors only for skills that can still make the prompt.
            if skills.len() > MAX_LISTED {
                skills.pop_last();
            }
            Some(())
        });
    }
    (skills.into_values().collect(), names.len())
}

/// Every skill with where it is found, for the Skills panel.
pub fn list(locations: &Locations, disabled: &HashSet<String>) -> Vec<SkillView> {
    list_scopes(
        locations,
        disabled,
        &[SkillScope::Project, SkillScope::Personal],
    )
}

fn list_scopes(
    locations: &Locations,
    disabled: &HashSet<String>,
    scopes: &[SkillScope],
) -> Vec<SkillView> {
    let mut views = BTreeMap::new();
    for (skill, copy) in list_copies(locations, scopes) {
        let view = views
            .entry(skill.name)
            .or_insert_with_key(|name| SkillView {
                enabled: !disabled.contains(name),
                name: name.clone(),
                description: skill.description,
                copies: Vec::new(),
            });
        view.copies.push(copy);
    }
    views.into_values().collect()
}

fn list_copies(locations: &Locations, scopes: &[SkillScope]) -> Vec<(Found, SkillCopy)> {
    let mut copies = Vec::new();
    for &scope in scopes {
        copies.extend(discover_with(locations, scope, true, |skill, dir| {
            let copy = SkillCopy {
                scope,
                path: skill.dir.display().to_string(),
                updatable: dir.is_file(SOURCE_FILE),
            };
            Some((skill, copy))
        }));
    }
    copies.sort_by(|(a, _), (b, _)| {
        a.name
            .cmp(&b.name)
            .then_with(|| (a.scope == SkillScope::Personal).cmp(&(b.scope == SkillScope::Personal)))
    });
    copies
}

const PROMPT_HEADER: &str = "Skills are folders of instructions for particular jobs. When the task matches a skill's description, read its SKILL.md with file_read using the absolute path below, then follow it. Paths written inside a skill are relative to its folder. Reading files inside a skill's folder is always allowed.";

/// The prompt text that lists the skills.
pub fn prompt(skills: &[Found]) -> String {
    if skills.is_empty() {
        return String::new();
    }
    let mut text = PROMPT_HEADER.to_owned();
    for skill in skills.iter() {
        let description = skill
            .description
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let description: String = description.chars().take(400).collect();
        text.push_str(&format!(
            "\n- {}: {} ({})",
            skill.name,
            description,
            skill.file().display()
        ));
    }
    text
}

/// The skill folder and the path inside it to read when `path` lies inside one
/// of the run's skill folders. Skill folders may be read from any chat,
/// including read-only chats and chats without a project; nothing else outside
/// the project may be. A replacement at the same path grants nothing.
pub(crate) fn readable_skill_file(folders: &[SkillFolder], path: &str) -> Option<(Root, PathBuf)> {
    let path = Path::new(path);
    if !path.is_absolute() {
        return None;
    }
    folders.iter().find_map(|folder| {
        let rel = path.strip_prefix(&folder.path).ok()?;
        let root = folder.root.as_ref()?;
        let current = Root::exact(&folder.path)?;
        (root.same_directory(&current).ok()? && root.is_file(rel))
            .then(|| (root.clone(), rel.to_owned()))
    })
}

#[cfg(all(test, unix))]
mod tests;
