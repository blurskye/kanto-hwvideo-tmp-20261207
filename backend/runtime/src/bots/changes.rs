//! What a bot changed in its own copy of a project, and what the owner does
//! with it: list the changes, throw them away, or merge them into the project.
//! A worktree copy is compared with the point where it left the project, so
//! the bot's commits count too. A plain copy has no history, so it is compared
//! file by file with the project as it is now. Merge needs a worktree copy.
use super::{copies, grants};
use crate::identity::{caller::AuthenticatedCaller, Principal};
use crate::projects::Projects;
use crate::resources::OwnedWork;
use crate::storage::db::{queries, Database};
use anyhow::{bail, ensure, Context, Result};
use kanto_contracts::bots::{Bot, BotChange, BotChangeTarget, BotMerge};
use kanto_contracts::projects::ProjectDirectory;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
#[cfg(unix)]
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt};
#[cfg(unix)]
use tokio::{sync::OwnedMutexGuard, time};

mod review;
pub use review::{review, review_file};

/// Changed files named in one change.
const LISTED_PATHS: usize = 6;
/// Largest file whose lines are counted; a bigger one counts as no lines.
const MAX_COUNTED_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug)]
pub struct ChangeUnavailable(pub(crate) &'static str);

impl std::fmt::Display for ChangeUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ChangeUnavailable {}

/// Changed copies and copies whose changes could not be checked.
pub async fn list(database: &Database, principal: &Principal) -> Result<Vec<BotChange>> {
    Ok(list_with_revision(database, principal, None)
        .await?
        .into_iter()
        .map(|(change, _)| change)
        .collect())
}

/// The same for one of the principal's bots: what it left in its copies.
pub async fn list_for_bot(
    database: &Database,
    principal: &Principal,
    bot_id: &str,
) -> Result<Vec<BotChange>> {
    ensure!(
        queries::bots::by_id(database, principal.user_id(), bot_id)
            .await?
            .is_some(),
        "That bot no longer exists."
    );
    Ok(list_with_revision(database, principal, Some(bot_id))
        .await?
        .into_iter()
        .map(|(change, _)| change)
        .collect())
}

/// `only` scans one bot's copies instead of every bot's.
pub(crate) async fn list_with_revision(
    database: &Database,
    principal: &Principal,
    only: Option<&str>,
) -> Result<Vec<(BotChange, String)>> {
    let user = principal.user_id();
    let projects = Projects::new(database.clone());
    let mut found = Vec::new();
    let bots = queries::bots::list(database, user).await?;
    for bot in bots
        .into_iter()
        .filter(|bot| only.is_none_or(|id| bot.id == id))
    {
        for (project, made) in grants::reachable(&projects, principal, &bot).await? {
            if made {
                continue;
            }
            let Some(_copy) = copies::try_lock_copy(&project.id, &bot.id) else {
                continue;
            };
            let verified = grants::verified_copy_locked(database, &bot.id, &project.id).await;
            let (copy, worktree, scan) = match verified {
                Ok(None) => continue,
                Ok(Some(copy)) => {
                    let worktree = copies::is_worktree(&copy);
                    let scan = match project_root(&projects, user, &project.id).await {
                        Ok(root) if worktree => worktree_tally(&copy, &root).await,
                        Ok(root) => plain_tally(&projects, user, &project.id, &copy, &root).await,
                        Err(error) => Err(error),
                    };
                    (copy, worktree, scan)
                }
                Err(error) => {
                    let Some((path, _, _)) =
                        queries::bots::copy_of(database, &bot.id, &project.id).await?
                    else {
                        continue;
                    };
                    (PathBuf::from(path), false, Err(error))
                }
            };
            let (tally, scan_fault) = match scan {
                Ok(Some(tally)) => (tally, None),
                Ok(None) => continue,
                Err(error) => {
                    let message = if error.is::<MissingMergeBase>() {
                        "The copy and project have no available common commit."
                    } else {
                        "Couldn't check the copy for changes."
                    };
                    let mut tally = Tally::new();
                    tally.touched(&copy);
                    tally.revision.update(message.as_bytes());
                    (tally, Some(message.to_owned()))
                }
            };
            let chat_id =
                queries::bots::newest_project_chat(database, user, &bot.id, &project.id).await?;
            let revision = revision(tally.revision, &bot.id, &project.id)?;
            found.push((
                BotChange {
                    bot_id: bot.id.clone(),
                    project_id: project.id.clone(),
                    path: copy.to_string_lossy().into_owned(),
                    branch: if worktree && scan_fault.is_none() {
                        branch_of(&copy)
                            .await
                            .ok()
                            .filter(|branch| branch != "HEAD")
                    } else {
                        None
                    },
                    comparison_unavailable: scan_fault.is_some(),
                    scan_fault,
                    files: tally.files,
                    added: tally.added,
                    removed: tally.removed,
                    paths: tally.paths,
                    chat_id,
                    updated_at: tally.newest,
                },
                revision,
            ));
        }
    }
    found.sort_by(|(a, _), (b, _)| b.updated_at.cmp(&a.updated_at));
    Ok(found)
}

fn revision(mut hash: Sha256, bot: &str, project: &str) -> Result<String> {
    hash.update(serde_json::to_vec(&(bot, project))?);
    let mut hex = String::with_capacity(64);
    for byte in hash.finalize() {
        write!(&mut hex, "{byte:02x}").expect("writing to a string");
    }
    Ok(hex)
}

/// Restore the copy to the project's current state.
pub async fn discard(
    caller: &AuthenticatedCaller,
    target: BotChangeTarget,
    expected_revision: Option<String>,
) -> Result<()> {
    let caller = caller.clone();
    let lifecycle = caller.resources().handles.lifecycle.clone();
    let task = lifecycle
        .spawn(OwnedWork::Effect, None, async move {
            let _quiet = copies::lock_copy(&target.project_id, &target.bot_id).await;
            let database = &caller.resources().store.database;
            let principal = caller.principal();
            caller.verify().await?;
            let found = open(database, principal, &target).await?;
            ensure_idle(database, &found.bot, &found.project).await?;
            let worktree = copies::is_worktree(&found.copy);
            if let Some(expected) = expected_revision {
                let changed =
                    || anyhow::anyhow!("The copy changed. Review it again before discarding.");
                let tally = if worktree {
                    worktree_tally(&found.copy, &found.root).await?
                } else {
                    let projects = Projects::new(database.clone());
                    plain_tally(
                        &projects,
                        principal.user_id(),
                        &found.project.id,
                        &found.copy,
                        &found.root,
                    )
                    .await?
                }
                .ok_or_else(changed)?;
                ensure!(
                    revision(tally.revision, &found.bot.id, &found.project.id)? == expected,
                    changed()
                );
                ensure_idle(database, &found.bot, &found.project).await?;
            }
            if worktree {
                let head = head_of(&found.root).await?;
                write_git(
                    &found.copy,
                    &["reset", "--hard", "-q", &head],
                    Some(&caller),
                )
                .await?;
                write_git(&found.copy, &["clean", "-fdq"], None).await?;
            } else {
                recopy(&caller, &found).await?;
            }
            database.signals().touch(principal.user_id());
            Ok(())
        })
        .context("Runtime stopped before discard started.")?;
    task.await
        .context("Discard did not finish. Check the copy.")?
}

/// Land the bot's changes in the project as one merge commit.
#[cfg(unix)]
pub async fn merge(caller: &AuthenticatedCaller, target: BotChangeTarget) -> Result<BotMerge> {
    let lifecycle = &caller.resources().handles.lifecycle;
    let (merge, copy_guard, checkout_guard) = tokio::select! {
        biased;
        _ = lifecycle.wait_for_stop() => bail!("Runtime stopped before merge started."),
        prepared = prepare_merge(caller, &target) => prepared?,
    };
    let caller = caller.clone();
    let task = lifecycle
        .spawn(OwnedWork::GitMerge, None, async move {
            let (_copy, _checkout) = (copy_guard, checkout_guard);
            merge.apply(&caller).await
        })
        .context("Runtime stopped before merge started.")?;
    task.await
        .context("Merge did not finish. Check the project.")?
}

#[cfg(not(unix))]
pub async fn merge(_caller: &AuthenticatedCaller, _target: BotChangeTarget) -> Result<BotMerge> {
    bail!("Bot copies are not available on this system yet.")
}

#[cfg(unix)]
struct Merge {
    found: Found,
    project_branch: String,
    before: String,
    files: u32,
    dirty: usize,
    copy_options: Vec<&'static str>,
    project_options: Vec<&'static str>,
}

#[cfg(unix)]
const MERGE_HEAD: &[&str] = &["rev-parse", "--verify", "-q", "MERGE_HEAD"];

#[cfg(unix)]
async fn prepare_merge(
    caller: &AuthenticatedCaller,
    target: &BotChangeTarget,
) -> Result<(Merge, OwnedMutexGuard<()>, OwnedMutexGuard<()>)> {
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    let copy_guard = copies::lock_copy(&target.project_id, &target.bot_id).await;
    caller.verify().await?;
    let found = open(database, principal, target).await?;
    let (device, inode) = found.directory.file_identity()?;
    let checkout_guard = copies::lock_checkout(device, inode).await;
    ensure_idle(database, &found.bot, &found.project).await?;
    let (copy, root) = (&found.copy, &found.root);
    ensure!(
        copies::is_worktree(copy),
        "Merge needs a Git worktree copy."
    );
    ensure!(
        copies::is_git_root(root).await,
        "Merge needs the project to be a Git checkout."
    );
    let project_branch = branch_of(root).await?;
    ensure!(
        project_branch != "HEAD",
        "Check out a branch in the project before merging."
    );
    let mut args = READ_GIT_OPTIONS.to_vec();
    args.extend_from_slice(MERGE_HEAD);
    ensure!(
        !has_merge_head(copies::git_raw(root, &args).await?)?,
        "Finish or undo the project's current merge first."
    );
    ensure!(
        read_git(root, &["status", "--porcelain"])
            .await?
            .trim()
            .is_empty(),
        "The project has uncommitted changes. Commit or stash them, then merge."
    );
    ensure!(
        branch_of(copy).await? != "HEAD",
        "This copy is not on a branch, so it can't be merged."
    );
    let Some(tally) = worktree_tally(copy, root).await? else {
        bail!("This copy has no changes to merge.");
    };
    let dirty = read_git(copy, &["status", "--porcelain"])
        .await?
        .lines()
        .count();
    let before = head_of(root).await?;
    let copy_options = git_write_options(copy).await;
    let project_options = git_write_options(root).await;
    Ok((
        Merge {
            found,
            project_branch,
            before,
            files: tally.files,
            dirty,
            copy_options,
            project_options,
        },
        copy_guard,
        checkout_guard,
    ))
}

#[cfg(unix)]
impl Merge {
    async fn apply(self, caller: &AuthenticatedCaller) -> Result<BotMerge> {
        // Mutation and confirmation share one budget. Undo gets its own budget
        // even if stopping and reaping the merge used up this one.
        let deadline = time::Instant::now() + Duration::from_secs(15);
        let (copy, root) = (&self.found.copy, &self.found.root);
        if self.dirty > 0 {
            time::timeout_at(deadline, verify_git_write(caller)).await??;
            merge_git(copy, &self.copy_options, &["add", "-A"], deadline).await?;
            let message = format!("Bot {}: {} files", self.found.bot.name, self.dirty);
            time::timeout_at(deadline, verify_git_write(caller)).await??;
            merge_git(
                copy,
                &self.copy_options,
                &["commit", "-q", "--no-verify", "-m", &message],
                deadline,
            )
            .await?;
        }
        let copy_head = merge_git(copy, READ_GIT_OPTIONS, &["rev-parse", "HEAD"], deadline)
            .await?
            .trim()
            .to_owned();
        let scope =
            time::timeout_at(deadline, merge_paths(root, &self.before, &copy_head)).await??;
        let untracked = time::timeout_at(deadline, untracked_merge_paths(root, &scope)).await??;
        ensure!(
            time::timeout_at(deadline, head_of(root)).await?? == self.before
                && time::timeout_at(deadline, branch_of(root)).await?? == self.project_branch
                && time::timeout_at(deadline, read_git(root, &["status", "--porcelain"]))
                    .await??
                    .trim()
                    .is_empty()
                && !has_merge_head(
                    copies::git_until(root, READ_GIT_OPTIONS, MERGE_HEAD, deadline).await?
                )?,
            "The project changed while preparing the merge. Try again."
        );
        time::timeout_at(deadline, verify_git_write(caller)).await??;
        let output = copies::git_until(
            root,
            &self.project_options,
            &[
                "merge",
                "--no-ff",
                "--no-edit",
                "--no-overwrite-ignore",
                &copy_head,
            ],
            deadline,
        )
        .await;
        let interrupted = output.is_err();
        let result = match output.and_then(copies::git_stdout) {
            Ok(_) => self.finish(&copy_head, deadline).await,
            Err(error) => {
                self.undo(error, interrupted, &copy_head, &scope, &untracked)
                    .await
            }
        };
        caller
            .resources()
            .store
            .database
            .signals()
            .touch(caller.principal().user_id());
        result
    }

    async fn finish(&self, copy_head: &str, deadline: time::Instant) -> Result<BotMerge> {
        let caught_up = async {
            // Only advance to the commit this merge made, not to an unrelated
            // commit that became HEAD after the command finished.
            let result = merge_git(
                &self.found.root,
                READ_GIT_OPTIONS,
                &["rev-list", "--parents", "-1", "HEAD"],
                deadline,
            )
            .await?;
            let mut commits = result.split_whitespace();
            let head = commits
                .next()
                .context("The merged commit is unavailable.")?;
            ensure!(
                commits.next() == Some(self.before.as_str())
                    && commits.next() == Some(copy_head)
                    && commits.next().is_none(),
                "The project's merged commit could not be confirmed."
            );
            merge_git(
                &self.found.copy,
                &self.copy_options,
                &["merge", "--ff-only", "-q", head],
                deadline,
            )
            .await?;
            Ok::<_, anyhow::Error>(())
        }
        .await;
        let mut message = format!(
            "Merged {} files from {} into {}.",
            self.files, self.found.bot.name, self.project_branch
        );
        if caught_up.is_err() {
            message.push_str(" The bot's copy could not be updated.");
        }
        Ok(BotMerge::Merged { message })
    }

    async fn undo(
        &self,
        failure: anyhow::Error,
        interrupted: bool,
        incoming: &str,
        scope: &[PathBuf],
        untracked: &BTreeSet<PathBuf>,
    ) -> Result<BotMerge> {
        if failure.is::<copies::GitStopUnconfirmed>() {
            tracing::warn!(%failure, "Couldn't confirm that the bot merge stopped");
            return Ok(BotMerge::CleanupFailed);
        }
        let deadline = time::Instant::now() + Duration::from_secs(5);
        let root = &self.found.root;
        if interrupted {
            let parents = merge_git(
                root,
                READ_GIT_OPTIONS,
                &["show", "-s", "--format=%P", "HEAD"],
                deadline,
            )
            .await;
            if parents.is_ok_and(|parents| {
                parents
                    .split_whitespace()
                    .eq([self.before.as_str(), incoming])
            }) {
                return self.finish(incoming, deadline).await;
            }
        }
        let restored = async {
            let pending = || async move {
                has_merge_head(
                    copies::git_until(root, READ_GIT_OPTIONS, MERGE_HEAD, deadline).await?,
                )
            };
            let mut conflicts = String::new();
            if pending().await? {
                conflicts = match merge_git(
                    root,
                    READ_GIT_OPTIONS,
                    &["diff", "--name-only", "--diff-filter=U"],
                    deadline,
                )
                .await
                {
                    Ok(conflicts) => conflicts,
                    Err(error) if error.is::<copies::GitStopUnconfirmed>() => return Err(error),
                    Err(_) => String::new(),
                };
                merge_git(root, &self.project_options, &["merge", "--abort"], deadline).await?;
            } else if interrupted
                && merge_git(root, READ_GIT_OPTIONS, &["rev-parse", "HEAD"], deadline)
                    .await?
                    .trim()
                    == self.before
                && merge_git(
                    root,
                    READ_GIT_OPTIONS,
                    &["rev-parse", "--abbrev-ref", "HEAD"],
                    deadline,
                )
                .await?
                .trim()
                    == self.project_branch
            {
                restore_merge_paths(root, &self.before, scope, untracked).await?;
            }
            let head = merge_git(root, READ_GIT_OPTIONS, &["rev-parse", "HEAD"], deadline).await?;
            let status =
                merge_git(root, READ_GIT_OPTIONS, &["status", "--porcelain"], deadline).await?;
            ensure!(
                !pending().await?
                    && head.trim() == self.before.as_str()
                    && status.trim().is_empty(),
                "The project's previous state could not be confirmed."
            );
            // A killed Git can leave a lock even when HEAD and the files look clean.
            let index_lock = merge_git(
                root,
                READ_GIT_OPTIONS,
                &["rev-parse", "--git-path", "index.lock"],
                deadline,
            )
            .await?;
            let lock = time::timeout_at(
                deadline,
                tokio::fs::symlink_metadata(root.join(index_lock.trim_end_matches('\n'))),
            )
            .await?;
            ensure!(
                matches!(lock, Err(error) if error.kind() == std::io::ErrorKind::NotFound),
                "The project's Git index may still be locked."
            );
            Ok::<_, anyhow::Error>(conflicts)
        }
        .await;
        match restored {
            Ok(conflicts) if !conflicts.trim().is_empty() => bail!(
                "The merge has conflicts in {}. The merge was undone and the bot's work is kept on its branch.",
                conflicts.lines().collect::<Vec<_>>().join(", ")
            ),
            Ok(_) => bail!("The merge didn't go through. {failure}"),
            Err(error) => {
                tracing::warn!(%error, %failure, "Couldn't undo the bot merge");
                Ok(BotMerge::CleanupFailed)
            }
        }
    }
}

#[cfg(unix)]
fn has_merge_head(output: std::process::Output) -> Result<bool> {
    match output.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => bail!("Couldn't check whether a merge is in progress."),
    }
}

#[cfg(unix)]
async fn merge_git(
    dir: &Path,
    options: &[&str],
    args: &[&str],
    deadline: time::Instant,
) -> Result<String> {
    copies::git_stdout(copies::git_until(dir, options, args, deadline).await?)
}

// Limit repair to paths implicated by the incoming changes, including
// destinations of live-side renames when the bot changed the old name.
async fn merge_paths(root: &Path, start: &str, incoming: &str) -> Result<Vec<PathBuf>> {
    let base = read_git(root, &["merge-base", start, incoming]).await?;
    let base = base.trim();
    let changed = copies::git_bytes(
        root,
        &[
            "diff-tree",
            "--no-commit-id",
            "-r",
            "--no-renames",
            "--name-only",
            "-z",
            base,
            incoming,
        ],
    )
    .await?;
    let mut paths = copies::nul_records(&changed)
        .map(copies::git_path)
        .collect::<Result<BTreeSet<_>>>()?;
    let renames = copies::git_bytes(
        root,
        &[
            "diff-tree",
            "--no-commit-id",
            "-r",
            "-M",
            "--diff-filter=R",
            "--name-status",
            "-z",
            base,
            start,
        ],
    )
    .await?;
    let mut records = copies::nul_records(&renames);
    while let (Some(_), Some(old), Some(new)) = (records.next(), records.next(), records.next()) {
        if paths.contains(&copies::git_path(old)?) {
            paths.insert(copies::git_path(new)?);
        }
    }
    Ok(paths.into_iter().collect())
}

fn path_batches(paths: &[PathBuf]) -> impl Iterator<Item = &[PathBuf]> {
    let mut rest = paths;
    std::iter::from_fn(move || {
        if rest.is_empty() {
            return None;
        }
        // Keep native arguments well below the Windows and Unix command limits.
        let mut size = 0;
        let end = rest
            .iter()
            .take_while(|path| {
                size += path.as_os_str().len() + 4;
                size <= 8 * 1024
            })
            .count()
            .max(1);
        let (batch, tail) = rest.split_at(end);
        rest = tail;
        Some(batch)
    })
}

async fn merge_path_output(root: &Path, command: &[&str], batch: &[PathBuf]) -> Result<Vec<u8>> {
    let args: Vec<_> = ["-c", "core.fsmonitor=false", "--literal-pathspecs"]
        .into_iter()
        .chain(command.iter().copied())
        .chain(["--"])
        .map(OsStr::new)
        .chain(batch.iter().map(|path| path.as_os_str()))
        .collect();
    copies::git_bytes(root, &args).await
}

async fn untracked_merge_paths(root: &Path, paths: &[PathBuf]) -> Result<BTreeSet<PathBuf>> {
    let mut found = BTreeSet::new();
    for batch in path_batches(paths) {
        // Without exclude flags, ls-files includes ignored files.
        let names = merge_path_output(root, &["ls-files", "-z", "--others"], batch).await?;
        for name in copies::nul_records(&names) {
            let path = copies::git_path(name)?;
            if batch.binary_search(&path).is_ok() {
                found.insert(path);
            }
        }
    }
    Ok(found)
}

async fn restore_merge_paths(
    root: &Path,
    start: &str,
    paths: &[PathBuf],
    before: &BTreeSet<PathBuf>,
) -> Result<()> {
    let created: Vec<_> = untracked_merge_paths(root, paths)
        .await?
        .difference(before)
        .cloned()
        .collect();
    // Remove newly written untracked files before restoring tracked paths:
    // a file replaced with a directory can otherwise block restoration.
    for batch in path_batches(&created) {
        merge_path_output(root, &["clean", "-f", "-x", "-q"], batch).await?;
    }
    for batch in path_batches(paths) {
        let status = merge_path_output(
            root,
            &[
                "status",
                "--porcelain=v1",
                "-z",
                "--no-renames",
                "--untracked-files=no",
            ],
            batch,
        )
        .await?;
        let mut tracked = Vec::new();
        for record in copies::nul_records(&status) {
            let [_, _, b' ', path @ ..] = record else {
                bail!("Git returned an invalid status record.");
            };
            let path = copies::git_path(path)?;
            if batch.binary_search(&path).is_ok() && !before.contains(&path) {
                tracked.push(path);
            }
        }
        if !tracked.is_empty() {
            merge_path_output(
                root,
                &["restore", "--source", start, "--staged", "--worktree"],
                &tracked,
            )
            .await?;
        }
    }
    Ok(())
}

/// A bot's copy of one project, checked against the grant and the recorded folder.
struct Found {
    bot: Bot,
    project: ProjectDirectory,
    copy: PathBuf,
    root: PathBuf,
    #[cfg(unix)]
    directory: crate::projects::Directory,
}

async fn open(
    database: &Database,
    principal: &Principal,
    target: &BotChangeTarget,
) -> Result<Found> {
    let user = principal.user_id();
    let bot = queries::bots::by_id(database, user, &target.bot_id)
        .await?
        .ok_or(ChangeUnavailable("This bot is not available."))?;
    let projects = Projects::new(database.clone());
    let (project, made) =
        grants::find_grant(&projects, principal, &bot, &target.project_id).await?;
    ensure!(!made, "This bot made {}, so it has no copy.", project.label);
    let copy = grants::verified_copy_locked(database, &bot.id, &project.id)
        .await?
        .ok_or(ChangeUnavailable("This bot has not made its copy yet."))?;
    #[cfg(unix)]
    let directory = projects.open_frozen(user, &project.id).await?;
    let root = project_root(&projects, user, &project.id).await?;
    Ok(Found {
        bot,
        project,
        copy,
        root,
        #[cfg(unix)]
        directory,
    })
}

async fn ensure_idle(database: &Database, bot: &Bot, project: &ProjectDirectory) -> Result<()> {
    ensure!(
        !queries::bots::has_active_run(database, &bot.id, &project.id).await?,
        "The bot is still working here. Try again when it finishes."
    );
    Ok(())
}

async fn project_root(projects: &Projects, user: &str, id: &str) -> Result<PathBuf> {
    #[cfg(unix)]
    return projects.frozen_root(user, id).await;
    #[cfg(not(unix))]
    {
        let _ = (projects, user, id);
        bail!("Bot copies are not available on this system yet.")
    }
}

/// The files a copy changed.
struct Tally {
    files: u32,
    added: u32,
    removed: u32,
    paths: Vec<String>,
    path_limit: usize,
    newest: i64,
    revision: Sha256,
}

impl Tally {
    fn new() -> Self {
        Self::with_path_limit(LISTED_PATHS)
    }

    fn with_path_limit(path_limit: usize) -> Self {
        Self {
            files: 0,
            added: 0,
            removed: 0,
            paths: Vec::new(),
            path_limit,
            newest: 0,
            revision: Sha256::new(),
        }
    }

    fn file(&mut self, path: &Path, added: u32, removed: u32) {
        let bytes = path.as_os_str().as_encoded_bytes();
        self.revision.update((bytes.len() as u64).to_le_bytes());
        self.revision.update(bytes);
        self.revision.update(added.to_le_bytes());
        self.revision.update(removed.to_le_bytes());
        self.files = self.files.saturating_add(1);
        self.added = self.added.saturating_add(added);
        self.removed = self.removed.saturating_add(removed);
        if self.paths.len() < self.path_limit {
            if self.path_limit == LISTED_PATHS {
                self.paths.push(path.to_string_lossy().into_owned());
            } else if let Some(path) = path.to_str().filter(|path| review::valid_path(path)) {
                self.paths.push(path.to_owned());
            }
        }
    }

    fn touched(&mut self, path: &Path) {
        self.touched_metadata(std::fs::symlink_metadata(path).ok());
    }

    fn touched_metadata(&mut self, metadata: Option<std::fs::Metadata>) {
        let stamp = metadata
            .as_ref()
            .and_then(|m| m.modified().ok())
            .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok());
        self.revision.update([u8::from(metadata.is_some())]);
        if let Some(stamp) = stamp {
            self.revision.update(stamp.as_nanos().to_le_bytes());
            self.newest = self.newest.max(i64::try_from(stamp.as_secs()).unwrap_or(0));
        }
        if let Some(metadata) = metadata {
            self.revision.update(metadata.len().to_le_bytes());
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                self.revision.update(metadata.ctime().to_le_bytes());
                self.revision.update(metadata.ctime_nsec().to_le_bytes());
            }
        }
    }

    fn done(mut self, copy: &Path) -> Option<Self> {
        if self.files == 0 {
            return None;
        }
        if self.newest == 0 {
            self.touched(copy);
        }
        Some(self)
    }
}

#[derive(Debug)]
struct MissingMergeBase;

impl std::fmt::Display for MissingMergeBase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Couldn't find a common commit for the copy and project.")
    }
}

impl std::error::Error for MissingMergeBase {}

/// The worktree's files that differ from where it left the project: the bot's
/// commits, its uncommitted edits and the files it added.
async fn worktree_tally(copy: &Path, root: &Path) -> Result<Option<Tally>> {
    let base = merge_base(copy, root).await?;
    worktree_tally_at(copy, &base, LISTED_PATHS).await
}

async fn merge_base(copy: &Path, root: &Path) -> Result<String> {
    let project_head = head_of(root).await?;
    let base = read_git(copy, &["merge-base", "HEAD", &project_head])
        .await
        .context(MissingMergeBase)?;
    let base = base.trim();
    ensure!(
        matches!(base.len(), 40 | 64) && base.bytes().all(|b| b.is_ascii_hexdigit()),
        MissingMergeBase
    );
    Ok(base.into())
}

async fn worktree_tally_at(copy: &Path, base: &str, path_limit: usize) -> Result<Option<Tally>> {
    let mut tally = Tally::with_path_limit(path_limit);
    let numbers = copies::git_bytes(
        copy,
        &[
            "-c",
            "core.fsmonitor=false",
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
            "--numstat",
            "-z",
            base,
            "--",
        ],
    )
    .await?;
    for entry in copies::nul_records(&numbers) {
        let mut columns = entry.splitn(3, |byte| *byte == b'\t');
        let (Some(added), Some(removed), Some(path)) =
            (columns.next(), columns.next(), columns.next())
        else {
            continue;
        };
        let path = copies::git_path(path)?;
        tally.file(&path, count(added), count(removed));
        tally.touched(&copy.join(path));
    }
    let untracked = copies::git_bytes(
        copy,
        &[
            "-c",
            "core.fsmonitor=false",
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
        ],
    )
    .await?;
    #[cfg(unix)]
    let directory = crate::projects::Directory::at(copy)?;
    for path in copies::nul_records(&untracked) {
        let path = copies::git_path(path)?;
        let file = copy.join(&path);
        #[cfg(unix)]
        let lines = match directory.copy_entry(&path, None) {
            Ok(Some(crate::projects::files::CopyEntry::File(file))) => {
                let metadata = file.metadata()?;
                file_lines(tokio::fs::File::from_std(file), &metadata).await
            }
            _ => 0,
        };
        #[cfg(not(unix))]
        let lines = 0;
        tally.file(&path, lines, 0);
        tally.touched(&file);
    }
    let own_head = head_of(copy).await?;
    tally.revision.update(base.as_bytes());
    tally.revision.update(own_head.as_bytes());
    if tally.files > 0 && own_head != base {
        if let Some(seconds) = read_git(copy, &["log", "-1", "--format=%ct"])
            .await
            .ok()
            .and_then(|text| text.trim().parse::<i64>().ok())
        {
            tally.newest = tally.newest.max(seconds);
        }
    }
    Ok(tally.done(copy))
}

/// A plain copy has no history, so each file is compared with the project's now.
async fn plain_tally(
    projects: &Projects,
    user: &str,
    project_id: &str,
    copy: &Path,
    root: &Path,
) -> Result<Option<Tally>> {
    plain_tally_with_paths(projects, user, project_id, copy, root, LISTED_PATHS).await
}

#[cfg(unix)]
async fn plain_tally_with_paths(
    projects: &Projects,
    user: &str,
    project_id: &str,
    copy: &Path,
    root: &Path,
    path_limit: usize,
) -> Result<Option<Tally>> {
    use crate::projects::files::{CopyEntry, Directory};
    use tokio::io::AsyncSeekExt as _;

    let scratch = copy.with_file_name(format!(
        "{}.compare-{}",
        copy.file_name().unwrap_or_default().to_string_lossy(),
        uuid::Uuid::new_v4().simple()
    ));
    tokio::fs::DirBuilder::new()
        .mode(0o700)
        .create(&scratch)
        .await?;
    let scratch = PlainComparison(scratch);
    // Copies live in data/bots/<bot>/projects/<project>.
    let private = copy.ancestors().nth(4).context("Invalid bot copy path.")?;
    let private = tokio::fs::canonicalize(private).await?;
    let excluded = private.strip_prefix(root).ok().map(Path::to_owned);
    let live = projects.open_frozen(user, project_id).await?;
    let live = std::sync::Arc::new(copies::protected_source(root, live, private).await?);
    let local = std::sync::Arc::new(Directory::at(copy)?);
    let rules = scratch.0.join("rules");
    let mut paths = copies::listed_files(root, &rules, excluded.as_deref()).await?;
    paths.extend(copies::listed_files(copy, &rules, None).await?);
    paths.sort_unstable();
    paths.dedup();

    let old = scratch.0.join("old");
    let new = scratch.0.join("new");
    let mut tally = Tally::with_path_limit(path_limit);
    for relative in paths {
        let (theirs, ours, relative) = {
            let live = live.clone();
            let local = local.clone();
            let protected = excluded
                .as_ref()
                .is_some_and(|path| relative.starts_with(path));
            tokio::task::spawn_blocking(move || {
                let theirs = if protected {
                    None
                } else {
                    live.0.copy_entry(&relative, Some(&live.1))?
                };
                let ours = local.copy_entry(&relative, None)?;
                Ok::<_, anyhow::Error>((theirs, ours, relative))
            })
            .await??
        };
        match (theirs, ours) {
            (Some(CopyEntry::File(theirs)), Some(CopyEntry::File(ours))) => {
                let (mut theirs, mut ours) = (
                    tokio::fs::File::from_std(theirs),
                    tokio::fs::File::from_std(ours),
                );
                use std::os::unix::fs::PermissionsExt as _;
                let old_meta = theirs.metadata().await?;
                let new_meta = ours.metadata().await?;
                let executable_changed =
                    (old_meta.permissions().mode() ^ new_meta.permissions().mode()) & 0o111 != 0;
                let content_changed = !same_bytes(&mut theirs, &mut ours).await?;
                if content_changed || executable_changed {
                    let mut counts = (0, 0);
                    if content_changed && old_meta.len().max(new_meta.len()) <= MAX_COUNTED_BYTES {
                        // Git must not reopen paths in the live checkout after
                        // the checked descriptor walk.
                        theirs.rewind().await?;
                        ours.rewind().await?;
                        snapshot_file(&mut theirs, &old).await?;
                        snapshot_file(&mut ours, &new).await?;
                        counts = line_changes(copy, &old, &new).await;
                    }
                    tally.file(&relative, counts.0, counts.1);
                    tally.touched_metadata(Some(old_meta));
                    tally.touched_metadata(Some(new_meta));
                }
            }
            (_, Some(CopyEntry::File(ours))) => {
                let ours = tokio::fs::File::from_std(ours);
                let metadata = ours.metadata().await?;
                tally.file(&relative, file_lines(ours, &metadata).await, 0);
                tally.touched_metadata(Some(metadata));
            }
            (Some(CopyEntry::File(theirs)), _) => {
                let theirs = tokio::fs::File::from_std(theirs);
                let metadata = theirs.metadata().await?;
                tally.file(&relative, 0, file_lines(theirs, &metadata).await);
                tally.touched_metadata(Some(metadata));
            }
            (Some(CopyEntry::Symlink(theirs)), Some(CopyEntry::Symlink(ours))) => {
                // Copy creation rewrites links to paths relative to the copy root.
                let parent = relative.parent().unwrap_or(Path::new(""));
                let theirs = copies::normalize_link(root, parent, &theirs);
                let ours = copies::normalize_link(copy, parent, &ours);
                if theirs != ours {
                    tally.file(&relative, 0, 0);
                }
            }
            (Some(CopyEntry::Symlink(_)), _) | (_, Some(CopyEntry::Symlink(_))) => {
                tally.file(&relative, 0, 0);
            }
            _ => {}
        }
    }
    let Some(tally) = tally.done(copy) else {
        return Ok(None);
    };
    #[cfg(unix)]
    let tally = {
        let copy = copy.to_owned();
        tokio::task::spawn_blocking(move || {
            let mut tally = tally;
            record_copy_entries(&copy, &mut tally.revision)?;
            Ok::<_, std::io::Error>(tally)
        })
        .await??
    };
    Ok(Some(tally))
}

/// Recopy removes the whole old tree, not just the files Git lists.
/// Include metadata for every entry without opening files or following links.
#[cfg(unix)]
fn record_copy_entries(copy: &Path, hash: &mut Sha256) -> std::io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let mut pending = vec![PathBuf::new()];
    while let Some(relative) = pending.pop() {
        let path = copy.join(&relative);
        let metadata = std::fs::symlink_metadata(&path)?;
        let name = relative.as_os_str().as_encoded_bytes();
        hash.update((name.len() as u64).to_le_bytes());
        hash.update(name);
        hash.update(metadata.dev().to_le_bytes());
        hash.update(metadata.ino().to_le_bytes());
        hash.update(metadata.mode().to_le_bytes());
        hash.update(metadata.len().to_le_bytes());
        hash.update(metadata.mtime().to_le_bytes());
        hash.update(metadata.mtime_nsec().to_le_bytes());
        hash.update(metadata.ctime().to_le_bytes());
        hash.update(metadata.ctime_nsec().to_le_bytes());
        if metadata.is_symlink() {
            let target = std::fs::read_link(&path)?;
            let target = target.as_os_str().as_encoded_bytes();
            hash.update((target.len() as u64).to_le_bytes());
            hash.update(target);
        } else if metadata.is_dir() {
            let mut children = std::fs::read_dir(&path)?
                .map(|entry| entry.map(|entry| entry.file_name()))
                .collect::<std::io::Result<Vec<_>>>()?;
            children.sort_unstable();
            pending.extend(children.into_iter().rev().map(|name| relative.join(name)));
        }
    }
    Ok(())
}

#[cfg(not(unix))]
async fn plain_tally_with_paths(
    _projects: &Projects,
    _user: &str,
    _project_id: &str,
    _copy: &Path,
    _root: &Path,
    _path_limit: usize,
) -> Result<Option<Tally>> {
    bail!("Bot copies are not available on this system yet.")
}

#[cfg(unix)]
struct PlainComparison(PathBuf);

#[cfg(unix)]
impl Drop for PlainComparison {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[cfg(unix)]
async fn same_bytes(left: &mut tokio::fs::File, right: &mut tokio::fs::File) -> Result<bool> {
    use tokio::io::AsyncReadExt as _;

    let size = left.metadata().await?.len();
    if size != right.metadata().await?.len() {
        return Ok(false);
    }
    let mut left = tokio::io::BufReader::new(left);
    let mut right = tokio::io::BufReader::new(right);
    let (mut a, mut b) = (vec![0; 8192], vec![0; 8192]);
    let mut remaining = size;
    while remaining > 0 {
        let count = remaining.min(a.len() as u64) as usize;
        tokio::try_join!(
            left.read_exact(&mut a[..count]),
            right.read_exact(&mut b[..count])
        )?;
        if a[..count] != b[..count] {
            return Ok(false);
        }
        remaining -= count as u64;
    }
    // Either file could have grown since the size check.
    Ok(left.read_u8().await.is_err() && right.read_u8().await.is_err())
}

#[cfg(unix)]
async fn snapshot_file(file: &mut tokio::fs::File, path: &Path) -> Result<()> {
    use tokio::io::AsyncWriteExt as _;

    let mut snapshot = tokio::fs::File::create(path).await?;
    let bytes = tokio::io::copy(&mut file.take(MAX_COUNTED_BYTES + 1), &mut snapshot).await?;
    ensure!(
        bytes <= MAX_COUNTED_BYTES,
        "A compared file grew beyond the preview limit."
    );
    snapshot.flush().await?;
    Ok(())
}

/// Added and removed lines between two files, from git's own counting.
#[cfg(unix)]
async fn line_changes(dir: &Path, old: &Path, new: &Path) -> (u32, u32) {
    // Exit code 1 only means the files differ.
    let args = [
        "-c",
        "core.fsmonitor=false",
        "diff",
        "--no-index",
        "--no-ext-diff",
        "--no-textconv",
        "--numstat",
        "--",
    ];
    let args: Vec<_> = args
        .into_iter()
        .map(OsStr::new)
        .chain([old.as_os_str(), new.as_os_str()])
        .collect();
    let Ok(output) = copies::git_raw(dir, &args).await else {
        return (0, 0);
    };
    let mut columns = output.stdout.split(|byte| *byte == b'\t');
    let added = columns.next().map_or(0, count);
    let removed = columns.next().map_or(0, count);
    (added, removed)
}

pub(super) async fn preview_bytes(
    reader: impl AsyncRead + Unpin,
) -> std::io::Result<Option<Vec<u8>>> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_COUNTED_BYTES + 1)
        .read_to_end(&mut bytes)
        .await?;
    Ok((bytes.len() as u64 <= MAX_COUNTED_BYTES).then_some(bytes))
}

/// A numstat column; a binary file shows `-` and counts no lines.
fn count(column: &[u8]) -> u32 {
    std::str::from_utf8(column)
        .ok()
        .and_then(|text| text.trim().parse().ok())
        .unwrap_or(0)
}

/// Lines in a checked text file. A binary or very large file counts none.
#[cfg(unix)]
async fn file_lines(file: tokio::fs::File, metadata: &std::fs::Metadata) -> u32 {
    use tokio::io::AsyncReadExt as _;

    if !metadata.is_file() || metadata.len() > MAX_COUNTED_BYTES {
        return 0;
    }
    let mut bytes = Vec::new();
    if file
        .take(MAX_COUNTED_BYTES + 1)
        .read_to_end(&mut bytes)
        .await
        .is_err()
        || bytes.len() as u64 > MAX_COUNTED_BYTES
    {
        return 0;
    }
    if bytes.iter().take(8000).any(|byte| *byte == 0) {
        return 0;
    }
    let newlines = bytes.iter().filter(|byte| **byte == b'\n').count();
    let open_line = usize::from(bytes.last().is_some_and(|byte| *byte != b'\n'));
    u32::try_from(newlines + open_line).unwrap_or(u32::MAX)
}

/// Build a replacement before moving the old copy. Recovery uses the recorded
/// inode to tell an interrupted swap from one whose new folder was committed.
#[cfg(unix)]
async fn recopy(caller: &AuthenticatedCaller, found: &Found) -> Result<()> {
    let database = &caller.resources().store.database;
    let user = caller.principal().user_id();
    let aside = copies::discarded_path(&found.copy);
    let replacement = copies::replacement_path(&found.copy);
    // Open already verified the live identity, so any old aside is retired.
    // Clear the recovery slot without depending on deleting that tree.
    copies::move_discarded(&aside).await?;
    copies::remove_if_present(&replacement).await?;
    let source = Projects::new(database.clone())
        .open_frozen(user, &found.project.id)
        .await?;
    copies::plain_copy(
        &found.root,
        source,
        &replacement,
        &caller.resources().data_dir,
    )
    .await?;
    let path = copies::utf8(&found.copy)?;
    let (device, inode) = crate::projects::Directory::identity(copies::utf8(&replacement)?)?;
    if let Err(error) = caller.verify().await {
        copies::remove_if_present(&replacement).await?;
        return Err(error);
    }
    tokio::fs::rename(&found.copy, &aside).await?;
    let publish = async {
        tokio::fs::rename(&replacement, &found.copy).await?;
        queries::bots::save_copy(
            database,
            user,
            &found.bot.id,
            &found.project.id,
            (path, device.as_str(), inode.as_str()),
        )
        .await
    }
    .await;
    if let Err(error) = publish {
        // Even a failed commit may have published the new identity. Look up
        // the recorded row instead of guessing which folder to preserve.
        grants::verified_copy_locked(database, &found.bot.id, &found.project.id).await?;
        return Err(error);
    }
    if let Err(error) = copies::move_discarded(&aside).await {
        tracing::warn!(%error, "Couldn't move the discarded bot copy out of its recovery slot");
    }
    copies::retire_discarded(&aside, &caller.resources().handles.lifecycle);
    Ok(())
}

#[cfg(not(unix))]
async fn recopy(_caller: &AuthenticatedCaller, _found: &Found) -> Result<()> {
    bail!("Bot copies are not available on this system yet.")
}

async fn head_of(dir: &Path) -> Result<String> {
    Ok(read_git(dir, &["rev-parse", "HEAD"])
        .await?
        .trim()
        .to_owned())
}

/// The branch a folder has checked out, or `HEAD` when it has none.
async fn branch_of(dir: &Path) -> Result<String> {
    Ok(read_git(dir, &["rev-parse", "--abbrev-ref", "HEAD"])
        .await?
        .trim()
        .to_owned())
}

const READ_GIT_OPTIONS: &[&str] = &["--no-optional-locks", "-c", "core.fsmonitor=false"];

/// A read-only git call. Don't refresh the index or run a file system monitor.
async fn read_git(dir: &Path, args: &[&str]) -> Result<String> {
    let mut full = READ_GIT_OPTIONS.to_vec();
    full.extend_from_slice(args);
    copies::git(dir, &full).await
}

async fn write_git(
    dir: &Path,
    args: &[&str],
    caller: Option<&AuthenticatedCaller>,
) -> Result<String> {
    let mut full = git_write_options(dir).await;
    full.extend_from_slice(args);
    if let Some(caller) = caller {
        verify_git_write(caller).await?;
    }
    copies::git(dir, &full).await
}

/// Hooks and signing are off, and a machine with no Git identity still gets
/// a name for the commits.
async fn git_write_options(dir: &Path) -> Vec<&'static str> {
    let mut options = vec![
        "-c",
        "core.fsmonitor=false",
        "-c",
        "core.hooksPath=/dev/null",
        "-c",
        "commit.gpgsign=false",
    ];
    let named = read_git(dir, &["config", "user.email"])
        .await
        .is_ok_and(|email| !email.trim().is_empty());
    if !named {
        options.extend(["-c", "user.name=Kanto", "-c", "user.email=kanto@localhost"]);
    }
    options
}

async fn verify_git_write(caller: &AuthenticatedCaller) -> Result<()> {
    caller.verify().await?;
    ensure!(
        !caller.resources().handles.lifecycle.is_stopping(),
        "The runtime is stopping."
    );
    Ok(())
}

async fn configured_identity(dir: &Path, key: &str) -> Option<String> {
    copies::git_setting(dir, None, key, false)
        .await
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .filter(|value| !value.trim().is_empty())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::bots::projects_tests::{run_git, Fixture};

    #[tokio::test]
    async fn markerless_merge_cleanup_only_restores_merge_paths() {
        let fixture = Fixture::new().await;
        let root = fixture.folder("partial-merge", true);
        let start = head_of(&root).await.unwrap();
        let paths = ["README.md", "added.txt", "src/main.rs"].map(PathBuf::from);
        let before = untracked_merge_paths(&root, &paths).await.unwrap();

        // Model Git writing one index entry and two worktree entries before
        // stopping without creating MERGE_HEAD.
        std::fs::write(root.join("README.md"), "index update\n").unwrap();
        run_git(&root, &["add", "README.md"]);
        std::fs::write(root.join("added.txt"), "worktree addition\n").unwrap();
        std::fs::write(root.join("src/main.rs"), "worktree update\n").unwrap();
        std::fs::write(root.join("owner.txt"), "owner edit\n").unwrap();
        run_git(&root, &["add", "owner.txt"]);

        let mut args = READ_GIT_OPTIONS.to_vec();
        args.extend_from_slice(MERGE_HEAD);
        assert!(!has_merge_head(copies::git_raw(&root, &args).await.unwrap()).unwrap());
        restore_merge_paths(&root, &start, &paths, &before)
            .await
            .unwrap();
        assert_eq!(run_git(&root, &["status", "--porcelain"]), "A  owner.txt\n");
        assert_eq!(
            std::fs::read_to_string(root.join("owner.txt")).unwrap(),
            "owner edit\n"
        );
    }
}
