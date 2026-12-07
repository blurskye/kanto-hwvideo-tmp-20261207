//! Descriptor-relative Git repository discovery shared by chat worktree admission
//! and the Linux Git workbench. Git paths never grant filesystem access.

use crate::{
    identity::Principal,
    projects::{Directory, Projects},
};
use anyhow::{bail, ensure, Context, Result};
use kanto_contracts::projects::git::context::GitRepositoryLayout;
use rustix::fs::{openat, Mode, OFlags};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
use std::{
    fs::File,
    io::Read,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

pub(super) const METADATA_LIMIT: usize = 2 * 1024 * 1024;

/// The selected folder holds no Git repository. The runtime does not search parent folders or
/// create one, so the user has to pick a different folder or make the repository.
#[derive(Debug)]
pub struct NotARepository;

impl std::fmt::Display for NotARepository {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("This folder is not a Git repository.")
    }
}

impl std::error::Error for NotARepository {}

pub(super) struct BoundDirectory {
    #[cfg(target_os = "linux")]
    grant_id: String,
    grant: Directory,
    relative: String,
    pub(super) file: File,
    pub(super) path: PathBuf,
}
pub(super) struct Repository {
    pub(super) git: BoundDirectory,
    pub(super) common: BoundDirectory,
    pub(super) layout: GitRepositoryLayout,
    gitfile: Option<Vec<u8>>,
    commondir: Option<Vec<u8>>,
}

#[cfg(target_os = "linux")]
fn at_path(file: &File, expected: &Path) -> Result<bool> {
    let path = std::fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    ensure!(
        path.is_absolute() && !path.as_os_str().as_encoded_bytes().contains(&0),
        "Repository descriptor has no absolute location."
    );
    Ok(path == expected)
}

#[cfg(not(target_os = "linux"))]
fn at_path(file: &File, expected: &Path) -> Result<bool> {
    // Walk the expected path without symlinks and compare it to the open descriptor.
    same_file(file, &Directory::at(expected)?.listing_directory("")?)
}

pub(super) fn same_file(a: &File, b: &File) -> Result<bool> {
    let a = a.metadata()?;
    let b = b.metadata()?;
    Ok(a.dev() == b.dev() && a.ino() == b.ino())
}
pub(super) fn node(parent: &File, name: &std::ffi::OsStr) -> Result<Option<File>> {
    open_node(parent, name, false)
}
pub(super) fn open_node(
    parent: &File,
    name: &std::ffi::OsStr,
    shared_object: bool,
) -> Result<Option<File>> {
    match openat(
        parent,
        name,
        OFlags::RDONLY | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC,
        Mode::empty(),
    ) {
        Ok(fd) => {
            let file = File::from(fd);
            let meta = file.metadata()?;
            ensure!(
                meta.is_file() || meta.is_dir(),
                "Special/symlink Git metadata is unsupported."
            );
            ensure!(
                !meta.is_file() || meta.nlink() == 1 || shared_object,
                "Hard-linked Git metadata aliases require separate support."
            );
            Ok(Some(file))
        }
        Err(rustix::io::Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
pub(super) fn child_file(root: &File, path: &str) -> Result<Option<File>> {
    let parts = Directory::parts(path)?;
    let (name, parents) = parts.split_last().context("Choose a metadata file")?;
    let mut parent = root.try_clone()?;
    for part in parents {
        let Some(next) = node(&parent, part)? else {
            return Ok(None);
        };
        ensure!(
            next.metadata()?.is_dir(),
            "Metadata parent is not a directory."
        );
        parent = next;
    }
    let file = node(&parent, name)?;
    if let Some(file) = &file {
        ensure!(
            file.metadata()?.is_file(),
            "Metadata is not a regular file."
        );
    }
    Ok(file)
}
pub(super) fn bytes(file: File, limit: usize) -> Result<Vec<u8>> {
    ensure!(
        file.metadata()?.is_file() && file.metadata()?.len() <= limit as u64,
        "Git metadata exceeds its exact read bound."
    );
    let mut value = Vec::new();
    file.take(limit as u64 + 1).read_to_end(&mut value)?;
    ensure!(
        value.len() <= limit,
        "Git metadata grew beyond its exact read bound."
    );
    Ok(value)
}
pub(super) fn read_at(root: &File, path: &str) -> Result<Option<Vec<u8>>> {
    child_file(root, path)?
        .map(|file| bytes(file, METADATA_LIMIT))
        .transpose()
}
pub(super) fn line(value: &[u8]) -> Result<&str> {
    let value = std::str::from_utf8(value).context("Git metadata location must be exact UTF-8")?;
    let value = value.strip_suffix('\n').unwrap_or(value);
    ensure!(
        !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control),
        "Invalid Git metadata location line."
    );
    Ok(value)
}
/// Lexical resolution only. A normalized path is NOT authority: bind_directory
/// must still walk it from a frozen principal grant without following symlinks.
pub(super) fn location(base: &Path, value: &str) -> Result<PathBuf> {
    ensure!(
        !value.is_empty() && value.len() <= 4096 && !value.chars().any(char::is_control),
        "Invalid metadata location."
    );
    let joined = base.join(value);
    let mut result = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::RootDir => result.push("/"),
            Component::Normal(name) => result.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                ensure!(result.pop(), "Metadata location escapes filesystem root.");
            }
            _ => bail!("Unsupported Git location."),
        }
    }
    ensure!(result.is_absolute(), "Metadata location is not absolute.");
    Ok(result)
}
pub(super) fn gitfile_location(root: &Path, value: &[u8]) -> Result<PathBuf> {
    location(
        root,
        line(value)?
            .strip_prefix("gitdir: ")
            .context("Invalid .git file; expected gitdir: location")?,
    )
}
async fn bind_directory(
    projects: &Projects,
    principal: &Principal,
    target: &Path,
) -> Result<BoundDirectory> {
    let mut grants = projects.list(principal).await?;
    ensure!(
        grants.len() <= 1024,
        "Too many project grants for bounded metadata resolution."
    );
    grants.retain(|grant| target.starts_with(Path::new(&grant.path)));
    grants.sort_by_key(|grant| std::cmp::Reverse(grant.path.len()));
    let grant = grants.first().context("Git metadata is outside authorized projects. Register its owning repository directory explicitly; a .git/commondir path is not a grant.")?;
    projects.authorize(principal, &grant.id).await?;
    let directory = projects.open_frozen(principal.user_id(), &grant.id).await?;
    let relative = target
        .strip_prefix(&grant.path)?
        .to_str()
        .context("Metadata path must be UTF-8")?
        .to_owned();
    let file = directory.listing_directory(&relative)?;
    ensure!(
        at_path(&file, target)?,
        "Git metadata location changed or contains a symlink alias."
    );
    Ok(BoundDirectory {
        #[cfg(target_os = "linux")]
        grant_id: grant.id.clone(),
        grant: directory,
        relative,
        file,
        path: target.into(),
    })
}
impl BoundDirectory {
    #[cfg(target_os = "linux")]
    async fn authorize(&self, projects: &Projects, principal: &Principal) -> Result<()> {
        projects.authorize(principal, &self.grant_id).await?;
        let current = projects
            .open_frozen(principal.user_id(), &self.grant_id)
            .await?;
        ensure!(
            self.grant.same_directory(&current)?,
            "Git metadata grant changed."
        );
        self.revalidate()
    }
    fn revalidate(&self) -> Result<()> {
        let current = self.grant.listing_directory(&self.relative)?;
        ensure!(
            same_file(&self.file, &current)?
                && at_path(&self.file, &self.path)?
                && at_path(&current, &self.path)?,
            "Resolved Git metadata was moved/replaced; reopen the repository."
        );
        Ok(())
    }
}
/// Open a confined linked checkout and verify its common metadata belongs
/// to the selected project, not just to any repository with a Git pointer.
pub(crate) async fn linked_checkout(
    projects: &Projects,
    principal: &Principal,
    root: &Path,
    directory: &Directory,
    relative: &str,
) -> Result<(String, Directory)> {
    ensure!(relative.len() <= 512, "Pick a worktree inside the project.");
    let relative: PathBuf = Directory::parts(relative)?.into_iter().collect();
    ensure!(
        !relative.as_os_str().is_empty(),
        "Pick a worktree inside the project."
    );
    let relative = relative.to_str().context("Worktree path must be UTF-8.")?;
    let checkout = directory
        .subdirectory(relative, false)
        .context("The selected worktree is gone. Pick another one.")?;
    let root_lease = directory.listing_directory("")?;
    let checkout_lease = checkout.listing_directory("")?;
    let checkout_path = root.join(relative);
    ensure!(
        at_path(&root_lease, root)? && at_path(&checkout_lease, &checkout_path)?,
        "The project or worktree moved. Pick it again."
    );
    let project = Repository::resolve(projects, principal, root, &root_lease).await?;
    let linked = Repository::resolve(projects, principal, &checkout_path, &checkout_lease).await?;
    project.revalidate_links(root, &root_lease)?;
    linked.revalidate_links(&checkout_path, &checkout_lease)?;
    ensure!(
        linked.layout == GitRepositoryLayout::LinkedWorktree
            && same_file(&linked.common.file, &project.common.file)?,
        "The selected worktree does not belong to this project."
    );
    ensure!(
        at_path(&root_lease, root)? && at_path(&checkout_lease, &checkout_path)?,
        "The project or worktree moved. Pick it again."
    );
    Ok((relative.to_owned(), checkout))
}

impl Repository {
    pub(super) async fn resolve(
        projects: &Projects,
        principal: &Principal,
        root: &Path,
        lease: &File,
    ) -> Result<Self> {
        let marker = node(lease, std::ffi::OsStr::new(".git"))?;
        let (git_path, gitfile, mut layout) = match marker {
            Some(file) if file.metadata()?.is_dir() => {
                (root.join(".git"), None, GitRepositoryLayout::Ordinary)
            }
            Some(file) => {
                let value = bytes(file, 4096)?;
                (
                    gitfile_location(root, &value)?,
                    Some(value),
                    GitRepositoryLayout::Relocated,
                )
            }
            None => (root.to_owned(), None, GitRepositoryLayout::Bare),
        };
        let git = bind_directory(projects, principal, &git_path).await?;
        let commondir = read_at(&git.file, "commondir")?;
        let common_path = match &commondir {
            Some(value) => location(&git.path, line(value)?)?,
            None => git.path.clone(),
        };
        let common = bind_directory(projects, principal, &common_path).await?;
        ensure!(
            read_at(&common.file, "commondir")?.is_none(),
            "Chained/cyclic common directories are unsupported."
        );
        if commondir.is_some() {
            ensure!(
                gitfile.is_some(),
                "Linked metadata needs an authorized worktree .git file."
            );
            let relative = git
                .path
                .strip_prefix(common.path.join("worktrees"))
                .context("Linked Git directory is not common/worktrees/<id>")?;
            ensure!(
                relative.components().count() == 1
                    && matches!(relative.components().next(), Some(Component::Normal(_))),
                "Invalid linked Git directory."
            );
            let backlink =
                read_at(&git.file, "gitdir")?.context("Linked Git directory has no backlink")?;
            ensure!(location(&git.path, line(&backlink)?)? == root.join(".git"), "Worktree backlink does not identify the authorized checkout; explicit repair is required.");
            layout = GitRepositoryLayout::LinkedWorktree;
        }
        if child_file(&git.file, "HEAD")?.is_none() {
            return Err(NotARepository.into());
        }
        for name in ["objects", "refs"] {
            let file = node(&common.file, std::ffi::OsStr::new(name))?
                .context("Git common metadata is incomplete")?;
            ensure!(
                file.metadata()?.is_dir(),
                "Git common metadata is not a directory."
            );
        }
        Ok(Self {
            git,
            common,
            layout,
            gitfile,
            commondir,
        })
    }
    /// Pointer bytes captured during discovery, for the workbench context guard.
    #[cfg(target_os = "linux")]
    pub(super) fn metadata_pointers(&self) -> (Option<&[u8]>, Option<&[u8]>) {
        (self.gitfile.as_deref(), self.commondir.as_deref())
    }

    #[cfg(target_os = "linux")]
    pub(super) async fn authorize(&self, projects: &Projects, principal: &Principal) -> Result<()> {
        self.git.authorize(projects, principal).await?;
        self.common.authorize(projects, principal).await
    }
    pub(super) fn revalidate_links(&self, root: &Path, lease: &File) -> Result<()> {
        self.git.revalidate()?;
        self.common.revalidate()?;
        match self.layout {
            GitRepositoryLayout::Ordinary => {
                let file =
                    node(lease, std::ffi::OsStr::new(".git"))?.context(".git disappeared")?;
                ensure!(same_file(&file, &self.git.file)?, ".git changed.");
            }
            GitRepositoryLayout::Bare => {
                ensure!(
                    node(lease, std::ffi::OsStr::new(".git"))?.is_none()
                        && same_file(lease, &self.git.file)?,
                    "Bare repository location changed."
                );
            }
            GitRepositoryLayout::Relocated | GitRepositoryLayout::LinkedWorktree => {
                ensure!(
                    read_at(lease, ".git")? == self.gitfile,
                    "Worktree .git pointer changed."
                );
            }
        }
        ensure!(
            read_at(&self.git.file, "commondir")? == self.commondir,
            "Repository common directory changed."
        );
        if self.layout == GitRepositoryLayout::LinkedWorktree {
            let value = read_at(&self.git.file, "gitdir")?
                .context("Linked worktree backlink disappeared")?;
            ensure!(
                location(&self.git.path, line(&value)?)? == root.join(".git"),
                "Worktree backlink changed."
            );
        }
        Ok(())
    }
}
