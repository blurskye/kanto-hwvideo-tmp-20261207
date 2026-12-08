//! Where skills, agent files and instruction files are looked for.
#[cfg(unix)]
use super::files::Entry;
use super::files::Root;
#[cfg(unix)]
use anyhow::Context;
use kanto_contracts::skills::SkillScope;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct Locations {
    /// Kanto's own data folder; holds its personal skills, agents and instructions.
    pub data_dir: PathBuf,
    pub home: Option<PathBuf>,
    /// The project's folder, when the chat has one.
    pub project: Option<PathBuf>,
    pub(crate) opened_project: Option<Root>,
}

impl Locations {
    /// The locations of the person running the daemon.
    pub fn current(data_dir: &Path, project: Option<PathBuf>) -> Self {
        Self {
            data_dir: data_dir.to_owned(),
            home: home_folder().filter(|home| home.is_absolute()),
            project,
            opened_project: None,
        }
    }

    /// The project's folder, resolved once.
    pub fn project_root(&self) -> Option<Root> {
        self.opened_project
            .clone()
            .or_else(|| self.project.as_deref().and_then(Root::new))
    }

    /// Existing folders holding skills, best first. The first one is where
    /// Kanto installs and is marked true. A linked project folder is left out.
    pub(super) fn skill_roots(&self, scope: SkillScope) -> Vec<(Root, bool)> {
        match scope {
            SkillScope::Personal => {
                let mut paths = vec![self.data_dir.join("skills")];
                if let Some(home) = &self.home {
                    paths.push(home.join(".claude/skills"));
                    paths.push(home.join(".agents/skills"));
                }
                paths
                    .iter()
                    .enumerate()
                    .filter_map(|(index, path)| Some((Root::new(path)?, index == 0)))
                    .collect()
            }
            SkillScope::Project => self
                .project_root()
                .into_iter()
                .flat_map(|project| {
                    [".agents/skills", ".claude/skills"]
                        .into_iter()
                        .enumerate()
                        .filter_map(move |(index, path)| Some((project.child(path)?, index == 0)))
                })
                .collect(),
        }
    }

    pub fn agent_roots(&self, scope: SkillScope) -> Vec<Root> {
        match scope {
            SkillScope::Personal => {
                let mut paths = vec![self.data_dir.join("agents")];
                if let Some(home) = &self.home {
                    paths.push(home.join(".claude/agents"));
                }
                paths.iter().filter_map(|path| Root::new(path)).collect()
            }
            SkillScope::Project => self.project_folders([".claude/agents"]),
        }
    }

    fn project_folders<const N: usize>(&self, folders: [&str; N]) -> Vec<Root> {
        let Some(project) = self.project_root() else {
            return Vec::new();
        };
        folders
            .into_iter()
            .filter_map(|folder| project.child(folder))
            .collect()
    }

    /// Reject an unavailable project destination before fetching, without creating it.
    #[cfg(unix)]
    pub(super) fn check_project_install_root(&self) -> anyhow::Result<()> {
        use rustix::fs::{accessat, Access, AtFlags};

        let mut parent = self
            .project_root()
            .context("Choose a project first to use This project.")?;
        for name in [".agents", "skills"] {
            match parent.state(name) {
                Entry::Missing => break,
                Entry::Dir => {
                    parent = parent
                        .child(name)
                        .with_context(|| format!("{name} is not an accessible folder."))?;
                }
                _ => anyhow::bail!("{name} is a link or not an accessible folder."),
            }
        }
        #[cfg(not(target_os = "android"))]
        let flags = AtFlags::EACCESS;
        #[cfg(target_os = "android")]
        let flags = AtFlags::empty();
        accessat(
            parent.directory()?,
            ".",
            Access::WRITE_OK | Access::EXEC_OK,
            flags,
        )
        .with_context(|| {
            format!(
                "Cannot create a skill folder in {}.",
                parent.path().display()
            )
        })
    }

    /// The folder new skills of this scope are written to, created when missing.
    #[cfg(unix)]
    pub fn install_root(&self, scope: SkillScope) -> anyhow::Result<Root> {
        match scope {
            SkillScope::Personal => {
                let folder = self.data_dir.join("skills");
                std::fs::create_dir_all(&folder)?;
                Root::new(&folder).context("Kanto's skills folder is not available.")
            }
            SkillScope::Project => self
                .project_root()
                .context("Choose a project first to use This project.")?
                .ensure_child(".agents/skills"),
        }
    }
}

/// The signed-in person's home folder.
fn home_folder() -> Option<PathBuf> {
    #[cfg(unix)]
    {
        std::env::var_os("HOME").map(PathBuf::from)
    }
    #[cfg(windows)]
    {
        dirs::home_dir()
    }
}
