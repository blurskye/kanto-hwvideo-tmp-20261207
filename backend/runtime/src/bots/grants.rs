//! Project access always uses the bot’s copy, or a project it made itself.
use super::copies;
use crate::identity::Principal;
use crate::projects::Projects;
use crate::storage::db::{queries, Database};
use anyhow::{bail, Context, Result};
use kanto_contracts::bots::Bot;
use kanto_contracts::projects::ProjectDirectory;
use std::path::{Path, PathBuf};

/// One project a bot can reach, with a path in its own system.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantedRoot {
    pub project_id: String,
    pub name: String,
    pub path: PathBuf,
    pub made: bool,
}

/// Where a bot's copy of one project lives.
pub fn copy_path(data_dir: &Path, bot_id: &str, project_id: &str) -> PathBuf {
    data_dir
        .join("bots")
        .join(bot_id)
        .join("projects")
        .join(project_id)
}

/// The principal for a user's project reads, with the role read now.
pub(crate) async fn principal_of(database: &Database, user_id: &str) -> Result<Principal> {
    let role = crate::identity::IdentityService::new(database.clone())
        .user_role(user_id)
        .await?
        .context("Project access is not authorized.")?;
    Ok(Principal::verified(user_id.to_owned(), role))
}

/// Each project a bot's grants reach, with its live record. A grant to a project
/// that no longer exists reaches nothing, so no cleanup is needed.
pub(crate) async fn reachable(
    projects: &Projects,
    principal: &Principal,
    bot: &Bot,
) -> Result<Vec<(ProjectDirectory, bool)>> {
    let available = projects.list(principal).await?;
    let fixed = projects.bot_made_directories(principal, &bot.id).await?;
    Ok(available
        .into_iter()
        .filter_map(|project| {
            let made = fixed.binary_search(&project.id).is_ok();
            (made || bot.projects.reaches(&project.id)).then_some((project, made))
        })
        .collect())
}

/// The one reachable project with this id, or the refusal a run receives.
pub(super) async fn find_grant(
    projects: &Projects,
    principal: &Principal,
    bot: &Bot,
    project_id: &str,
) -> Result<(ProjectDirectory, bool)> {
    let project = projects
        .list(principal)
        .await?
        .into_iter()
        .find(|project| project.id == project_id)
        .ok_or(super::changes::ChangeUnavailable(
            "This bot can't use that project.",
        ))?;
    let fixed = projects.bot_made_directories(principal, &bot.id).await?;
    let made = fixed.binary_search(&project.id).is_ok();
    anyhow::ensure!(
        made || bot.projects.reaches(&project.id),
        "This bot can't use {}.",
        project.label
    );
    Ok((project, made))
}

/// The folders this bot can read and write, for its grants right now. Copy
/// paths are named here; the copies themselves are made on first use.
pub async fn granted_roots(
    projects: &Projects,
    principal: &Principal,
    bot: &Bot,
    data_dir: &Path,
) -> Result<Vec<GrantedRoot>> {
    Ok(reachable(projects, principal, bot)
        .await?
        .into_iter()
        .map(|(project, made)| GrantedRoot {
            path: if made {
                PathBuf::from(&project.path)
            } else {
                copy_path(data_dir, &bot.id, &project.id)
            },
            project_id: project.id,
            name: project.label,
            made,
        })
        .collect())
}

/// Refuse ungranted access; return whether the bot made the project.
pub async fn ensure_granted(
    database: &Database,
    principal: &Principal,
    bot: &Bot,
    project_id: &str,
) -> Result<bool> {
    let projects = Projects::new(database.clone());
    let (_, made) = find_grant(&projects, principal, bot, project_id).await?;
    Ok(made)
}

/// The folder a run starts in for one granted project. A copy grant makes the
/// copy on first use and records its identity, so later calls can check it.
#[cfg(unix)]
pub async fn start_directory(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    bot: &Bot,
    project_id: &str,
) -> Result<crate::projects::Directory> {
    let principal = principal_of(database, user_id).await?;
    let projects = Projects::new(database.clone());
    let (project, made) = find_grant(&projects, &principal, bot, project_id).await?;
    start_granted_directory(
        database,
        data_dir,
        user_id,
        bot,
        &project,
        made,
        Provision::Run,
    )
    .await
}

/// A project message may provision its exact Copy grant only after the
/// effect owner has rechecked that message under the per-copy lock.
#[cfg(unix)]
pub(crate) async fn start_copy_for_message(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    bot: &Bot,
    project: &ProjectDirectory,
    authority: &crate::projects::effect::LiveAuthority,
) -> Result<crate::projects::Directory> {
    start_granted_directory(
        database,
        data_dir,
        user_id,
        bot,
        project,
        false,
        Provision::ProjectMessage(authority),
    )
    .await
}

/// Bind an already protected source to the live bot grant. A delegated
/// connector can make a plain copy, but it may not provision a Git worktree.
#[cfg(unix)]
pub(crate) async fn start_connector_directory(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    bot_id: &str,
    project_id: &str,
    source: crate::projects::Directory,
    authorize: &crate::projects::effect::LiveAuthority,
) -> Result<(crate::projects::Directory, bool)> {
    let principal = principal_of(database, user_id).await?;
    let bot = queries::bots::by_id(database, user_id, bot_id)
        .await?
        .context("This bot is not available.")?;
    let (project, made) = find_grant(
        &Projects::new(database.clone()),
        &principal,
        &bot,
        project_id,
    )
    .await?;
    let directory = start_granted_directory(
        database,
        data_dir,
        user_id,
        &bot,
        &project,
        made,
        Provision::Connector { source, authorize },
    )
    .await?;
    Ok((directory, made))
}

#[cfg(unix)]
enum Provision<'a> {
    Run,
    ProjectMessage(&'a crate::projects::effect::LiveAuthority),
    Connector {
        source: crate::projects::Directory,
        authorize: &'a crate::projects::effect::LiveAuthority,
    },
}

#[cfg(unix)]
async fn start_granted_directory(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    bot: &Bot,
    project: &ProjectDirectory,
    made: bool,
    provision: Provision<'_>,
) -> Result<crate::projects::Directory> {
    let projects = Projects::new(database.clone());
    if made {
        crate::execution::engine::require_bot_project_home(
            data_dir,
            &bot.id,
            Path::new(&project.path),
        )?;
        projects.open_frozen(user_id, &project.id).await
    } else {
        let _creating = copies::lock_copy(&project.id, &bot.id).await;
        // A recorded copy is reopened only if it is still the folder recorded for it.
        if let Some((path, device, inode)) =
            queries::bots::copy_of(database, &bot.id, &project.id).await?
        {
            return open_copy_path(&path, &device, &inode).await;
        }
        // The registered project itself must still be the folder it was registered as.
        let source = projects.open_frozen(user_id, &project.id).await?;
        #[cfg(any(target_os = "linux", target_os = "macos"))]
        crate::execution::engine::require_project_outside_ssh(
            &crate::projects::files::descriptor_path(&source.protection_root()?)?,
        )?;
        // A recorded-copy lookup shouldn't carry Git and file-copy futures
        // inline just because it can also provision a missing copy.
        let path = match provision {
            Provision::Run => Box::pin(copies::create(data_dir, bot, project, source)).await?,
            Provision::ProjectMessage(authorize) => {
                authorize().await?;
                Box::pin(copies::create(data_dir, bot, project, source)).await?
            }
            Provision::Connector {
                source: guarded,
                authorize,
            } => {
                anyhow::ensure!(
                    guarded.same_directory(&source)?,
                    "The delegated project changed before its bot copy was made."
                );
                authorize().await?;
                Box::pin(copies::create_for_connector(
                    data_dir, bot, project, guarded, authorize,
                ))
                .await?
            }
        };
        let path = copies::utf8(&path)?;
        let (device, inode) = crate::projects::Directory::identity(path)?;
        queries::bots::save_copy(
            database,
            user_id,
            &bot.id,
            &project.id,
            (path, device.as_str(), inode.as_str()),
        )
        .await?;
        crate::projects::Directory::open(path, &device, &inode)
    }
}

/// The folder a run starts in for one project: the project's own checked
/// directory, or for a bot run the folder its grant names (its copy is made on
/// first use).
#[cfg(unix)]
pub async fn frozen_directory(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    request: &crate::runs::context::AdmittedRunRequest,
    project_id: &str,
) -> Result<crate::projects::Directory> {
    let Some(bot_id) = request.bot_id.as_deref() else {
        return Projects::new(database.clone())
            .open_frozen(user_id, project_id)
            .await;
    };
    let bot = queries::bots::by_id(database, user_id, bot_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("This bot is not available."))?;
    // Making a copy runs git, which runs the checkout programs the repository names,
    // so only a run that may run commands can make one.
    let principal = principal_of(database, user_id).await?;
    let projects = Projects::new(database.clone());
    let (project, made) = find_grant(&projects, &principal, &bot, project_id).await?;
    require_run_grant(request, made)?;
    if !made
        && queries::bots::copy_of(database, &bot.id, &project.id)
            .await?
            .is_none()
    {
        let scope = crate::policy::access::captured(request)?;
        anyhow::ensure!(
            crate::policy::access::permits(scope, crate::policy::access::Effect::HostCommand),
            "This bot's copy of the project can't be made by a run without command access. Start a run that can run commands there."
        );
    }
    start_granted_directory(
        database,
        data_dir,
        user_id,
        &bot,
        &project,
        made,
        Provision::Run,
    )
    .await
}

/// Current container mounts. Copy grants mount their checked private checkout,
/// never the live project's source. Only a command that passed the effect
/// gate may provision a copy.
#[cfg(target_os = "linux")]
pub(crate) async fn container_mounts(
    database: &Database,
    data_dir: &Path,
    user_id: &str,
    request: &crate::runs::context::AdmittedRunRequest,
    provision: bool,
) -> Result<Vec<crate::execution::engine::podman::Mount>> {
    use crate::execution::engine::podman::Mount;
    let principal = principal_of(database, user_id).await?;
    let projects = Projects::new(database.clone());
    let bot_id = request.bot_id().context("Container commands need a bot.")?;
    let bot = queries::bots::by_id(database, user_id, bot_id)
        .await?
        .context("This bot is not available.")?;
    let policy = crate::policy::settings::ToolPolicies::new(database.clone());
    let mut mounts = Vec::new();
    let mut grants = reachable(&projects, &principal, &bot).await?;
    grants.sort_by(|(a, _), (b, _)| a.id.cmp(&b.id));
    for (project, made) in grants {
        policy
            .require(
                user_id,
                request.tool_policy_revision.unwrap_or(0),
                "command_run",
                &crate::policy::settings::MeasuredEffect {
                    project: Some(&project.id),
                    path: None,
                    program: Some("/bin/sh"),
                    host: None,
                    path_confined: false,
                    program_confined: false,
                    network_confined: false,
                },
            )
            .await?;
        let dir = if made || provision {
            start_granted_directory(
                database,
                data_dir,
                user_id,
                &bot,
                &project,
                made,
                Provision::Run,
            )
            .await?
        } else {
            let _quiet = copies::lock_copy(&project.id, bot_id).await;
            let (path, device, inode) = queries::bots::copy_of(database, bot_id, &project.id)
                .await?
                .context("A bot project copy changed.")?;
            open_copy_path(&path, &device, &inode).await?
        };
        mounts.push(Mount::from_directory(&dir)?);
    }
    Ok(mounts)
}

/// The checked physical checkout and path for one run's project.
#[cfg(unix)]
pub(crate) struct RunCheckout {
    pub(crate) path: PathBuf,
    pub(crate) directory: crate::projects::Directory,
    pub(crate) is_copy: bool,
}

/// Reopens the current grant without provisioning or falling back to the source.
/// Callers must compare it with their accepted directory before a live effect.
#[cfg(unix)]
pub(crate) async fn current_checkout(
    database: &Database,
    user_id: &str,
    project_id: &str,
    request: &crate::runs::context::AdmittedRunRequest,
) -> Result<RunCheckout> {
    anyhow::ensure!(
        request
            .project_directory_id()
            .is_none_or(|id| id == project_id),
        "Project does not match the admitted run."
    );
    let mut checkout = if let Some(bot_id) = request.bot_id() {
        let checkout = current_project(database, user_id, bot_id, project_id).await?;
        require_run_grant(request, !checkout.is_copy)?;
        checkout
    } else {
        let (path, directory) = Projects::new(database.clone())
            .open_frozen_at(user_id, project_id)
            .await?;
        RunCheckout {
            path,
            directory,
            is_copy: false,
        }
    };
    if let Some(tree) = &request.worktree {
        checkout.directory = tree.open_in(&checkout.directory)?;
        checkout.path.push(&tree.path);
    }
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        let path = crate::projects::files::descriptor_path(&checkout.directory.protection_root()?)?;
        crate::execution::engine::require_project_outside_vault(&path)?;
        if request.bot_id().is_some()
            || !request
                .access_scope()
                .is_some_and(kanto_contracts::runs::access::AccessScope::permits_unconfined_tools)
        {
            crate::execution::engine::require_project_outside_ssh(&path)?;
        }
    }
    Ok(checkout)
}

#[cfg(unix)]
fn require_run_grant(request: &crate::runs::context::AdmittedRunRequest, made: bool) -> Result<()> {
    anyhow::ensure!(
        request
            .project_message_grant
            .is_none_or(|captured| captured == made),
        "The project message grant changed."
    );
    anyhow::ensure!(
        made || request.worktree.is_none(),
        "This bot uses its own project copy and can't use the selected worktree."
    );
    Ok(())
}

/// Reopens a bot's current grant to its own project or its recorded copy.
#[cfg(unix)]
pub(crate) async fn current_project(
    database: &Database,
    user_id: &str,
    bot_id: &str,
    project_id: &str,
) -> Result<RunCheckout> {
    let principal = principal_of(database, user_id).await?;
    let bot = queries::bots::by_id(database, user_id, bot_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("This bot is not available."))?;
    let projects = Projects::new(database.clone());
    let (project, made) = find_grant(&projects, &principal, &bot, project_id).await?;
    let (path, directory) = if made {
        projects.open_frozen_at(user_id, &project.id).await?
    } else {
        open_recorded_copy(database, bot_id, &project.id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("This bot's copy of the project is missing."))?
    };
    Ok(RunCheckout {
        path,
        directory,
        is_copy: !made,
    })
}

/// The folder of one recorded copy, when it is still the folder recorded for it.
#[cfg(unix)]
pub async fn verified_copy(
    database: &Database,
    bot_id: &str,
    project_id: &str,
) -> Result<Option<PathBuf>> {
    let _quiet = copies::lock_copy(project_id, bot_id).await;
    verified_copy_locked(database, bot_id, project_id).await
}

#[cfg(unix)]
pub(super) async fn verified_copy_locked(
    database: &Database,
    bot_id: &str,
    project_id: &str,
) -> Result<Option<PathBuf>> {
    Ok(recorded_copy_locked(database, bot_id, project_id)
        .await?
        .map(|(path, _)| path))
}

#[cfg(unix)]
pub(crate) async fn open_recorded_copy(
    database: &Database,
    bot_id: &str,
    project_id: &str,
) -> Result<Option<(PathBuf, crate::projects::Directory)>> {
    let _quiet = copies::lock_copy(project_id, bot_id).await;
    recorded_copy_locked(database, bot_id, project_id).await
}

#[cfg(unix)]
async fn recorded_copy_locked(
    database: &Database,
    bot_id: &str,
    project_id: &str,
) -> Result<Option<(PathBuf, crate::projects::Directory)>> {
    let Some((path, device, inode)) = queries::bots::copy_of(database, bot_id, project_id).await?
    else {
        return Ok(None);
    };
    let directory = open_copy_path(&path, &device, &inode)
        .await
        .context("This bot's copy is no longer the folder it was made as.")?;
    Ok(Some((PathBuf::from(path), directory)))
}

/// A discard may have stopped between the directory swaps and the database
/// commit. Only remove or restore an aside when one side has the recorded inode.
#[cfg(unix)]
async fn open_copy_path(
    path: &str,
    device: &str,
    inode: &str,
) -> Result<crate::projects::Directory> {
    use crate::projects::Directory;
    let live = Path::new(path);
    let aside = copies::discarded_path(live);
    match Directory::open(path, device, inode) {
        Ok(directory) => Ok(directory),
        Err(error) => {
            if Directory::open(path_text(&aside)?, device, inode).is_err() {
                return Err(error);
            }
            // Do not remove an unrecorded occupant. Move it back out of the
            // way before restoring the recorded original.
            let replacement = copies::replacement_path(live);
            match tokio::fs::symlink_metadata(live).await {
                Ok(_) => {
                    match tokio::fs::symlink_metadata(&replacement).await {
                        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                        Err(error) => return Err(error.into()),
                        Ok(_) => bail!("The bot's replacement folder is already occupied."),
                    }
                    tokio::fs::rename(live, replacement).await?;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
            tokio::fs::rename(aside, live).await?;
            Directory::open(path, device, inode)
        }
    }
}

#[cfg(not(unix))]
pub async fn verified_copy(
    _database: &Database,
    _bot_id: &str,
    _project_id: &str,
) -> Result<Option<PathBuf>> {
    bail!("Bot copies are not available on this system yet.")
}

#[cfg(not(unix))]
pub(super) async fn verified_copy_locked(
    database: &Database,
    bot_id: &str,
    project_id: &str,
) -> Result<Option<PathBuf>> {
    verified_copy(database, bot_id, project_id).await
}

#[cfg(unix)]
fn path_text(path: &Path) -> Result<&str> {
    path.to_str().context("Bot copy paths must be UTF-8.")
}
