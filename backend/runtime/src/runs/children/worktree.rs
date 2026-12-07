//! Optional Git checkout inside the already-authorized project directory.
#[cfg(unix)]
use crate::projects::{effect::LiveAuthority, Directory};
use crate::{
    runs::{context::AdmittedRunRequest, coordinator::RunContext},
    storage::db::Database,
};
use kanto_contracts::runs::access::AccessScope;
#[cfg(unix)]
use std::{fs::File, path::PathBuf, sync::Arc, time::Duration};

#[cfg(unix)]
const GIT_TIMEOUT_SECONDS: u64 = 30;
#[cfg(unix)]
const PROJECT_WAIT: Duration = Duration::from_secs(60);

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct WorkerWorktree {
    pub path: String,
    pub branch: String,
    pub base: String,
    pub owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub directory_identity: Option<(u64, u64)>,
}

#[cfg(unix)]
impl WorkerWorktree {
    pub(crate) fn open_in(&self, project: &Directory) -> anyhow::Result<Directory> {
        // Old chat snapshots cannot prove which checkout supplied their frozen instructions.
        anyhow::ensure!(
            self.directory_identity.is_some() || !self.owner.starts_with("chat-"),
            "The selected worktree wasn't recorded for this run. Pick it again and retry."
        );
        let checkout = project.subdirectory(&self.path, false)?;
        if let Some(identity) = self.directory_identity {
            anyhow::ensure!(
                checkout.file_identity()? == identity,
                "The selected worktree was replaced. Pick it again."
            );
        }
        Ok(checkout)
    }
}

pub(super) async fn require_live_project(
    _database: &Database,
    request: &AdmittedRunRequest,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        request.bot_id().is_none(),
        "Isolated workers can't start from a bot's project."
    );
    Ok(())
}

#[cfg(unix)]
async fn project(database: &Database, request: &AdmittedRunRequest) -> anyhow::Result<Directory> {
    crate::projects::Projects::new(database.clone())
        .open_frozen(
            request
                .execution_principal
                .as_deref()
                .ok_or_else(|| anyhow::anyhow!("Worker has no project authority."))?,
            request.project_directory_id.as_deref().ok_or_else(|| {
                anyhow::anyhow!("Worktree isolation requires a selected Git project.")
            })?,
        )
        .await
}

#[cfg(unix)]
fn path(directory: &Directory) -> anyhow::Result<PathBuf> {
    crate::projects::files::descriptor_path(&directory.protection_root()?)
}

pub(super) fn require_full_access(request: &AdmittedRunRequest) -> anyhow::Result<()> {
    // Repository-configured helpers run on the host, outside the command sandbox
    // and without auto-review.
    anyhow::ensure!(
        crate::policy::access::captured(request)? == AccessScope::FullAccess,
        "Isolated workers need Full access to prepare or clean up their checkout."
    );
    Ok(())
}

#[cfg(unix)]
async fn lock_project(
    context: &RunContext<'_>,
    directory: &Directory,
    authority: &LiveAuthority,
) -> anyhow::Result<File> {
    tokio::time::timeout(PROJECT_WAIT, async {
        loop {
            tokio::select! {
                biased;
                _ = context.handles.lifecycle.wait_for_stop() => {
                    return Err(crate::runs::cancellation::RuntimeStopping.into());
                }
                result = authority() => result?,
            }
            match directory.mutation_lease() {
                Err(error)
                    if error.downcast_ref::<rustix::io::Errno>()
                        == Some(&rustix::io::Errno::WOULDBLOCK) =>
                {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                result => return result,
            }
        }
    })
    .await
    .map_err(|_| anyhow::anyhow!("Project is busy. No checkout operation started."))?
}

#[cfg(unix)]
fn authority(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    run: &str,
    directory: Arc<Directory>,
) -> LiveAuthority {
    let database = context.database.clone();
    let lifecycle = context.handles.lifecycle.clone();
    let owner = context.run_owner();
    let request = request.clone();
    let run = run.to_owned();
    let tool = crate::tools::dispatch::current_effect_authority();
    Arc::new(move || {
        let database = database.clone();
        let lifecycle = lifecycle.clone();
        let owner = owner.clone();
        let request = request.clone();
        let run = run.clone();
        let directory = directory.clone();
        let tool = tool.clone();
        Box::pin(async move {
            // Retain the actual run claim through the command owner's cleanup.
            let _owner = owner;
            crate::runs::cancellation::ensure_not_cancelled(&database, &run, &lifecycle).await?;
            require_full_access(&request)?;
            crate::policy::access::require_bound(&database, &request, &run, request.chat_id)
                .await?;
            if let Some(tool) = tool {
                tool().await?;
            }
            crate::tools::dispatch::authorize(&database, &request, request.chat_id).await?;
            require_live_project(&database, &request).await?;
            let current = project(&database, &request).await?;
            anyhow::ensure!(
                directory.same_directory(&current)?,
                "Worktree project directory changed."
            );
            crate::runs::cancellation::ensure_not_cancelled(&database, &run, &lifecycle).await
        })
    })
}

#[cfg(target_os = "linux")]
fn git_error(error: anyhow::Error) -> anyhow::Error {
    // Tool results use Display, not anyhow's alternate cause-chain formatting.
    let message = format!("Git worktree command failed: {error:#}");
    error.context(message)
}

#[cfg(unix)]
async fn git(
    context: &RunContext<'_>,
    lease: &File,
    cwd: &str,
    args: &[&str],
    authority: &LiveAuthority,
) -> anyhow::Result<String> {
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (context, lease, cwd, args, authority);
        anyhow::bail!("Worktree isolation requires Linux command supervision.");
    }
    #[cfg(target_os = "linux")]
    {
        use crate::execution::command::{run_authorized, system_tool, CheckedCommand};
        use kanto_contracts::tools::project::RunCommand;

        authority().await?;
        let executable = system_tool("git")?;
        let executable = executable
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("System Git path must be UTF-8."))?;
        // Literal argv only. Unlike workbench inspection, an explicitly full-access
        // checkout must retain the repository's configured clean/smudge filters.
        let command = std::iter::once(executable)
            .chain(["-c", "core.hooksPath=/dev/null"])
            .chain(args.iter().copied())
            .map(|arg| format!("'{}'", arg.replace('\'', "'\\''")))
            .collect::<Vec<_>>()
            .join(" ");
        let lifecycle = context.handles.lifecycle.clone();
        let live = authority.clone();
        let stopped = async move {
            loop {
                live().await?;
                tokio::select! {
                    _ = lifecycle.wait_for_stop() => return Ok(()),
                    _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                }
            }
        };
        let request = CheckedCommand::new(RunCommand {
            command,
            cwd: cwd.into(),
            timeout_seconds: Some(GIT_TIMEOUT_SECONDS),
            background: false,
            notify: None,
        })
        .map_err(git_error)?;
        let output = run_authorized(
            &context.handles.lifecycle,
            lease.try_clone()?,
            &request,
            authority.clone(),
            crate::execution::engine::host(),
            stopped,
        )
        .await
        .map_err(git_error)?;
        // Do not let a racing stop hide an unconfirmed process-tree cleanup.
        anyhow::ensure!(
            output.outcome.cleanup_confirmed,
            "Git worktree process cleanup was not confirmed: {}",
            output.render()
        );
        authority().await?;
        anyhow::ensure!(
            output.ok() && !output.outcome.output_lossy && !output.outcome.output_truncated,
            "Git worktree operation did not complete: {}",
            output.render()
        );
        Ok(output.stdout.trim().to_owned())
    }
}

/// The admitted run identity also names a checkout whose creation lost its ACK.
/// Recovery can report it without running repository programs or granting work.
fn location(owner: &str) -> anyhow::Result<(String, String)> {
    anyhow::ensure!(
        !owner.is_empty()
            && owner.len() <= 128
            && owner
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-'),
        "Invalid checkout run identity."
    );
    Ok((
        format!(".kanto/worktrees/run-{owner}"),
        format!("kanto/run-{owner}"),
    ))
}

/// Probe only through the original authorized directory descriptor.
/// A revoked grant cannot block settlement or authorize Git cleanup.
#[cfg(unix)]
async fn checkout_exists(database: &Database, request: &AdmittedRunRequest, path: &str) -> bool {
    let Ok(directory) = project(database, request).await else {
        return false;
    };
    directory.subdirectory(path, false).is_ok()
}

// No project folder opens here, so no checkout was ever made.
#[cfg(not(unix))]
async fn checkout_exists(_: &Database, _: &AdmittedRunRequest, _: &str) -> bool {
    false
}

pub(crate) async fn interrupted_checkout(
    database: &Database,
    request: &AdmittedRunRequest,
    run: &str,
) -> anyhow::Result<String> {
    let (path, branch) = match request.worktree.as_ref().filter(|tree| tree.owner == run) {
        Some(tree) => (tree.path.clone(), tree.branch.clone()),
        None => {
            let (path, branch) = location(run)?;
            if !checkout_exists(database, request, &path).await {
                return Ok(String::new());
            }
            (path, branch)
        }
    };
    // No Git inspection is safe here: authority may have been revoked and its
    // configured programs must not run during settlement. Keep the deterministic
    // location inspectable even if the crash preceded snapshot attachment.
    Ok(format!(
        " Checkout retained at {path} (branch {branch}) in the selected project; it was not replayed or removed during recovery."
    ))
}

#[cfg(unix)]
pub(super) async fn create(
    context: &RunContext<'_>,
    parent: &AdmittedRunRequest,
    parent_run: &str,
    owner: &str,
    agent: &str,
    previous_base: Option<&str>,
) -> anyhow::Result<WorkerWorktree> {
    let (relative, branch) = location(owner)?;
    crate::runs::events::append_event(
        context.database,
        parent_run,
        &kanto_contracts::runs::AgentEvent::ChildRunProgress {
            run_id: owner.into(),
            agent_id: agent.into(),
            status: "preparing_checkout".into(),
            detail: serde_json::json!({"path":relative,"branch":branch}).to_string(),
        },
    )
    .await?;
    let directory = Arc::new(project(context.database, parent).await?);
    let parent_authority = authority(context, parent, parent_run, directory.clone());
    let database = context.database.clone();
    let lifecycle = context.handles.lifecycle.clone();
    let child = owner.to_owned();
    let authority: LiveAuthority = Arc::new(move || {
        let parent_authority = parent_authority.clone();
        let database = database.clone();
        let lifecycle = lifecycle.clone();
        let child = child.clone();
        Box::pin(async move {
            parent_authority().await?;
            crate::runs::cancellation::ensure_not_cancelled(&database, &child, &lifecycle).await
        })
    });
    let lease = lock_project(context, &directory, &authority).await?;
    let root = path(&directory)?;
    let base = if let Some(base) = previous_base {
        let commit = format!("{base}^{{commit}}");
        git(
            context,
            &lease,
            ".",
            &["rev-parse", "--verify", "--end-of-options", &commit],
            &authority,
        )
        .await
        .map_err(|error| {
            let message =
                format!("The worker's original base {base} could not be opened: {error:#}");
            error.context(message)
        })?
    } else {
        git(
            context,
            &lease,
            parent
                .worktree
                .as_ref()
                .map_or(".", |tree| tree.path.as_str()),
            &["rev-parse", "--verify", "HEAD"],
            &authority,
        )
        .await?
    };
    authority().await?;
    directory.subdirectory(".kanto/worktrees", true)?;
    let target = root.join(&relative);
    let target = target
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("Project path is not UTF-8."))?;
    let common = git(
        context,
        &lease,
        ".",
        &["rev-parse", "--git-common-dir"],
        &authority,
    )
    .await?;
    let common = root.join(common);
    // Exclude updates share the project directory lock with other file mutations.
    authority().await?;
    let relative_common = common.strip_prefix(&root).map_err(|_| anyhow::anyhow!("Git metadata is outside the authorized project. Select the repository root for worktree isolation."))?;
    let metadata = directory.subdirectory(
        relative_common
            .to_str()
            .ok_or_else(|| anyhow::anyhow!("Git metadata path is not UTF-8."))?,
        false,
    )?;
    crate::projects::effect::mutate_with_lease(
        context.handles.lifecycle.clone(),
        Some(owner.to_owned()),
        metadata,
        lease.try_clone()?,
        authority.clone(),
        Directory::exclude_worktrees,
    )
    .await?;
    // The base captured above is the commit the isolation check and the baseline use.
    git(
        context,
        &lease,
        ".",
        &["worktree", "add", "-b", &branch, target, &base],
        &authority,
    )
    .await
    .map_err(|error| {
        let message = format!(
            "Checkout may remain at {target} on branch {branch}; inspect it before retrying. {error:#}"
        );
        error.context(message)
    })?;
    Ok(WorkerWorktree {
        path: relative,
        branch,
        base,
        owner: owner.to_owned(),
        directory_identity: None,
    })
}

#[cfg(unix)]
pub(super) async fn exists(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    tree: &WorkerWorktree,
) -> anyhow::Result<bool> {
    let directory = project(context.database, request).await?;
    match directory.subdirectory(&tree.path, false) {
        Ok(_) => Ok(true),
        Err(error)
            if error.downcast_ref::<rustix::io::Errno>() == Some(&rustix::io::Errno::NOENT) =>
        {
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
pub(super) async fn finish(
    context: &RunContext<'_>,
    request: &AdmittedRunRequest,
    tree: &WorkerWorktree,
) -> anyhow::Result<String> {
    require_full_access(request)?;
    let directory = Arc::new(project(context.database, request).await?);
    let authority: LiveAuthority = if request.worktree.as_ref() == Some(tree) {
        authority(context, request, &tree.owner, directory.clone())
    } else {
        // Failed child admission never created a run to authorize. Its parent
        // may still clean up under the original live tool effect, not a new grant.
        let tool = crate::tools::dispatch::current_effect_authority().ok_or_else(|| {
            anyhow::anyhow!("Worktree cleanup requires its original parent effect.")
        })?;
        let owner = context.run_owner();
        Arc::new(move || {
            let tool = tool.clone();
            let owner = owner.clone();
            Box::pin(async move {
                let _owner = owner;
                tool().await
            })
        })
    };
    // A stopped/revoked worker leaves its checkout for inspection. Cleanup must
    // not start fresh repository programs under the old authority.
    let lease = lock_project(context, &directory, &authority).await?;
    let checkout = directory.subdirectory(&tree.path, false)?;
    let target = path(&checkout)?;
    let changed = !git(
        context,
        &lease,
        &tree.path,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--ignored",
        ],
        &authority,
    )
    .await?
    .is_empty()
        || git(
            context,
            &lease,
            &tree.path,
            &["rev-parse", "HEAD"],
            &authority,
        )
        .await?
            != tree.base;
    let busy = crate::storage::db::queries::runs::children::worktree_in_use(
        context.database,
        &tree.owner,
        &tree.path,
    )
    .await?;
    if changed || busy {
        return Ok(format!(
            "Worktree kept at {}\nBranch: {}",
            target.display(),
            tree.branch
        ));
    }
    git(
        context,
        &lease,
        ".",
        &[
            "worktree",
            "remove",
            target
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Worktree path is not UTF-8."))?,
        ],
        &authority,
    )
    .await?;
    if let Err(error) = git(
        context,
        &lease,
        ".",
        &["branch", "-d", &tree.branch],
        &authority,
    )
    .await
    {
        return Ok(format!(
            "Worktree removed at {}. Branch {} cleanup failed: {error:#}",
            target.display(),
            tree.branch
        ));
    }
    Ok(String::new())
}

// Worker checkouts live in project folders, which don't open here yet.
#[cfg(not(unix))]
pub(super) async fn create(
    _context: &RunContext<'_>,
    _parent: &AdmittedRunRequest,
    _parent_run: &str,
    _owner: &str,
    _agent: &str,
    _previous_base: Option<&str>,
) -> anyhow::Result<WorkerWorktree> {
    anyhow::bail!(crate::projects::FILES_UNAVAILABLE)
}

#[cfg(not(unix))]
pub(super) async fn exists(
    _context: &RunContext<'_>,
    _request: &AdmittedRunRequest,
    _tree: &WorkerWorktree,
) -> anyhow::Result<bool> {
    Ok(false)
}

#[cfg(not(unix))]
pub(super) async fn finish(
    _context: &RunContext<'_>,
    _request: &AdmittedRunRequest,
    _tree: &WorkerWorktree,
) -> anyhow::Result<String> {
    anyhow::bail!(crate::projects::FILES_UNAVAILABLE)
}

#[cfg(all(test, target_os = "linux"))]
mod tests;
