//! Checkout observations from authorized Git descriptors. Optional counts use the supervised runner.
use super::super::repository::{line, location, node, read_at, same_file};
use super::*;
use kanto_contracts::projects::git::context::GitRepositoryLayout;
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::Path, time::Duration};
use tokio::time::Instant;

const MAX_CHECKOUTS: usize = 256;

fn branch_name(directory: &File) -> Result<Option<String>> {
    let data = read_at(directory, "HEAD")?.context("Git HEAD is missing.")?;
    let head = line(&data)?;
    if let Some(reference) = head.strip_prefix("ref: ") {
        valid_ref(reference)?;
        return Ok(reference.strip_prefix("refs/heads/").map(str::to_owned));
    }
    valid_oid(head)?;
    Ok(None)
}

fn checkout(path: &Path, directory: &File, main: bool) -> Result<GitWorktree> {
    Ok(GitWorktree {
        changed_files: None,
        path: path
            .to_str()
            .context("Checkout path must be UTF-8.")?
            .into(),
        branch: branch_name(directory)?,
        main,
    })
}

fn candidates(
    root: &Path,
    common: &super::super::repository::BoundDirectory,
) -> Result<Vec<PathBuf>> {
    let Some(directory) = node(&common.file, OsStr::new("worktrees"))? else {
        return Ok(Vec::new());
    };
    ensure!(directory.metadata()?.is_dir(), "Invalid worktree registry.");
    let registry = common.path.join("worktrees");
    let mut paths = BTreeSet::new();
    for (index, entry) in rustix::fs::Dir::read_from(&directory)?.enumerate() {
        ensure!(index < MAX_CHECKOUTS + 2, "Too many linked checkouts.");
        let entry = entry?;
        let name = entry.file_name().to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        let name = OsStr::from_bytes(name);
        let Some(item) = node(&directory, name)? else {
            continue;
        };
        if !item.metadata()?.is_dir() {
            continue;
        }
        let Some(backlink) = read_at(&item, "gitdir")? else {
            continue;
        };
        let marker = location(&registry.join(name), line(&backlink)?)?;
        if marker.file_name() == Some(OsStr::new(".git")) {
            if let Some(path) = marker
                .parent()
                .filter(|p| p.starts_with(root) && *p != root)
            {
                paths.insert(path.to_owned());
            }
        }
    }
    Ok(paths.into_iter().collect())
}

impl<'a, A, F> Workbench<'a, A>
where
    A: Fn() -> F + Send + Sync + 'static,
    F: Future<Output = Result<()>> + Send,
{
    pub(super) async fn checkouts(&self, include_counts: bool) -> Result<Vec<GitWorktree>> {
        self.authorize().await?;
        let repository = self.repository.clone();
        let root = self.root.clone();
        let (main, paths) = tokio::task::spawn_blocking(move || -> Result<_> {
            let main = checkout(&root, &repository.git.file, true)?;
            Ok((main, candidates(&root, &repository.common)?))
        })
        .await??;
        let projects = Projects::new(self.resources.store.database.clone());
        let mut result = vec![main];
        let deadline = Instant::now() + Duration::from_secs(3);
        if include_counts {
            result[0].changed_files = self.changed_file_count(deadline).await;
        }
        for path in paths {
            let Some(relative) = path.strip_prefix(&self.root)?.to_str() else {
                continue;
            };
            // A registry entry is a hint, never a grant. Require its reciprocal
            // .git pointer under the open project and the same common directory.
            let Ok(lease) = self.directory.listing_directory(relative) else {
                continue;
            };
            let Ok(linked) = Repository::resolve(&projects, self.principal, &path, &lease).await
            else {
                continue;
            };
            if linked.layout == GitRepositoryLayout::LinkedWorktree
                && same_file(&linked.common.file, &self.repository.common.file)?
            {
                linked.authorize(&projects, self.principal).await?;
                linked.revalidate_links(&path, &lease)?;
                let mut row = checkout(&path, &linked.git.file, false)?;
                if include_counts && result.len() < 16 && Instant::now() < deadline {
                    let bench = Self {
                        resources: self.resources,
                        principal: self.principal,
                        scope: self.scope.clone(),
                        directory: projects
                            .open_frozen(self.principal.user_id(), &self.scope.project_directory_id)
                            .await?,
                        lease,
                        root: path,
                        repository: std::sync::Arc::new(linked),
                        git_version: self.git_version.clone(),
                        standalone_write: false,
                        authority: self.authority.clone(),
                        git_gate: None,
                        policy_revision: None,
                    };
                    row.changed_files = bench.changed_file_count(deadline).await;
                }
                result.push(row);
            }
        }
        self.metadata_safety().await?;
        Ok(result)
    }

    async fn changed_file_count(&self, deadline: Instant) -> Option<u32> {
        if self.repository.layout == GitRepositoryLayout::Bare {
            return None;
        }
        let end = deadline.min(Instant::now() + Duration::from_millis(750));
        let status = tokio::time::timeout_at(
            end,
            self.fixed(&[
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                "--untracked-files=all",
                "--ignore-submodules=all",
            ]),
        )
        .await
        .ok()?
        .ok()?;
        count_paths(&status)
    }
}

fn count_paths(status: &str) -> Option<u32> {
    if status.is_empty() {
        return Some(0);
    }
    let paths = status.strip_suffix('\0')?.split('\0');
    let mut count = 0u32;
    for path in paths {
        if path.len() < 4 || path.as_bytes()[2] != b' ' {
            return None;
        }
        count = count.checked_add(1)?;
    }
    Some(count)
}

#[cfg(test)]
mod count_tests {
    use super::count_paths;

    #[test]
    fn count_paths_never_splits_on_newlines_or_double_counts_staged_and_unstaged() {
        assert_eq!(count_paths("MM two\nlines\0?? new\0 D old\0"), Some(3));
        assert_eq!(count_paths(""), Some(0));
        assert_eq!(count_paths("?? incomplete"), None);
    }
}
