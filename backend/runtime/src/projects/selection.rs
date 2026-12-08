//! Auto selects an already registered grant once, then persists it with chat membership.
use crate::identity::{caller::AuthenticatedCaller, Principal};
#[cfg(unix)]
use crate::projects::lease::{bind_selected, selected_id};
use crate::projects::{PreparedDirectory, Projects};
#[cfg(unix)]
use crate::runs::context::AdmittedRunRequest;
use crate::storage::db::{queries::projects as queries, Database, Transaction};
use anyhow::Context;
use kanto_contracts::conversations::sessions::StoredProject;
use kanto_contracts::projects::{ProjectDirectory, ProjectSelection, ProjectTarget};

#[derive(Debug)]
pub struct InvalidProjectInput(pub String);
impl std::fmt::Display for InvalidProjectInput {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for InvalidProjectInput {}

fn validate_directory(path: &str) -> anyhow::Result<()> {
    if !std::path::Path::new(path).is_absolute() {
        return Err(
            InvalidProjectInput("Project directory must be an absolute path.".into()).into(),
        );
    }
    if !std::path::Path::new(path).is_dir() {
        return Err(InvalidProjectInput(format!("Folder {path} doesn't exist or isn't a directory on this machine. Choose an existing folder.")).into());
    }
    Ok(())
}

pub async fn choices(
    database: &Database,
    principal: &str,
    id: Option<i64>,
) -> anyhow::Result<Vec<ProjectSelection>> {
    if crate::identity::IdentityService::new(database.clone())
        .user_role(principal)
        .await?
        .as_deref()
        != Some("admin")
    {
        return Err(crate::conversations::ChatUnavailable.into());
    }
    crate::storage::db::queries::projects::choices(database, principal, id).await
}

/// Authorized project records for a verified principal.
pub async fn list(
    database: &Database,
    principal: &Principal,
) -> anyhow::Result<Vec<StoredProject>> {
    anyhow::ensure!(principal.is_admin(), "Project access is not authorized.");
    list_for_run(database, principal.user_id()).await
}

pub async fn list_for_run(
    database: &Database,
    principal: &str,
) -> anyhow::Result<Vec<StoredProject>> {
    anyhow::ensure!(
        crate::identity::IdentityService::new(database.clone())
            .user_role(principal)
            .await?
            .as_deref()
            == Some("admin"),
        "Project access is not authorized."
    );
    Ok(crate::storage::db::queries::projects::list_authorized(database, principal).await?)
}

/// Directories and their owning project records for the project picker.
pub async fn directories(
    database: &Database,
    principal: &Principal,
) -> anyhow::Result<Vec<ProjectDirectory>> {
    let mut rows = Projects::new(database.clone()).list(principal).await?;
    let links =
        crate::storage::db::queries::projects::directory_links(database, principal.user_id())
            .await?;
    for row in &mut rows {
        row.record_id = links
            .iter()
            .find(|(id, _)| id == &row.id)
            .map(|(_, project)| *project);
    }
    Ok(rows)
}

pub async fn for_chat(
    database: &Database,
    principal: &str,
    chat: i64,
) -> anyhow::Result<ProjectSelection> {
    let id = crate::storage::db::queries::conversations::chat_project_id(database, chat).await?;
    match id {
        Some(id) => choices(database, principal, Some(id))
            .await?
            .pop()
            .ok_or_else(|| crate::conversations::ChatUnavailable.into()),
        None => Ok(ProjectSelection {
            record: None,
            directory: None,
        }),
    }
}

/// Interactive project selection for an original session or paired device.
pub async fn select_for_caller(
    caller: &AuthenticatedCaller,
    target: ProjectTarget,
    chat_id: Option<i64>,
) -> anyhow::Result<ProjectSelection> {
    let database = &caller.resources().store.database;
    // Filesystem resolution may block; verify the caller and the prepared target
    // again under the writer, without repeating the directory walk.
    let target = prepare_target(database, caller.principal(), target, chat_id).await?;
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let selection = select_in(&mut tx, caller.principal(), target, chat_id).await?;
    caller.verify_in_transaction(&mut tx).await?;
    tx.commit().await?;
    Ok(selection)
}

#[cfg(any(test, feature = "test-support"))]
pub async fn select(
    database: &Database,
    principal: &Principal,
    target: ProjectTarget,
    chat_id: Option<i64>,
) -> anyhow::Result<ProjectSelection> {
    anyhow::ensure!(principal.is_admin(), "Project selection is not authorized.");
    let target = prepare_target(database, principal, target, chat_id).await?;
    let mut tx = database.write_transaction().await?;
    let selection = select_in(&mut tx, principal, target, chat_id).await?;
    tx.commit().await?;
    Ok(selection)
}

type Workspace = (ProjectDirectory, String, String);

enum SelectionTarget {
    Default,
    Existing {
        saved: Option<i64>,
        workspace: Workspace,
    },
    Register {
        saved: Option<(i64, String)>,
        directory: PreparedDirectory,
        title: Option<String>,
    },
}

async fn prepare_target(
    database: &Database,
    principal: &Principal,
    target: ProjectTarget,
    chat_id: Option<i64>,
) -> anyhow::Result<SelectionTarget> {
    anyhow::ensure!(chat_id.is_none_or(|id| id > 0), "Invalid chat.");
    let user = principal.user_id();
    match target {
        ProjectTarget::Default => Ok(SelectionTarget::Default),
        ProjectTarget::Saved(id) => {
            let mut tx = database.transaction().await?;
            let location = queries::visible_project_location_in(&mut tx, user, id)
                .await?
                .context("Project is unavailable or not authorized.")?;
            let workspace = queries::visible_workspace_in(&mut tx, user, None, Some(id)).await?;
            tx.commit().await?;
            if let Some(workspace) = workspace {
                open_workspace(&workspace)?;
                return Ok(SelectionTarget::Existing {
                    saved: Some(id),
                    workspace,
                });
            }
            let path = location
                .context("This project has no directory. Set its directory before opening it.")?;
            let directory = Projects::prepare_registration(principal, &path)
                .with_context(|| format!("Cannot open project directory {path} on this machine"))?;
            Ok(SelectionTarget::Register {
                saved: Some((id, path)),
                directory,
                title: None,
            })
        }
        ProjectTarget::Registered(id) => {
            let mut tx = database.transaction().await?;
            let workspace = queries::visible_workspace_in(&mut tx, user, Some(&id), None)
                .await?
                .context("Project directory is not authorized.")?;
            tx.commit().await?;
            open_workspace(&workspace)?;
            Ok(SelectionTarget::Existing {
                saved: None,
                workspace,
            })
        }
        ProjectTarget::Directory(path) => {
            validate_directory(&path)?;
            Ok(SelectionTarget::Register {
                saved: None,
                directory: Projects::prepare_registration(principal, &path)?,
                title: None,
            })
        }
        ProjectTarget::Create { title, path } => {
            let title = project_name(&title)?;
            validate_directory(&path)?;
            Ok(SelectionTarget::Register {
                saved: None,
                directory: Projects::prepare_registration(principal, &path)?,
                title: Some(title),
            })
        }
    }
}

fn open_workspace((directory, device, inode): &Workspace) -> anyhow::Result<()> {
    #[cfg(unix)]
    super::Directory::open(&directory.path, device, inode)?;
    #[cfg(not(unix))]
    let _ = (directory, device, inode);
    Ok(())
}

async fn select_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    target: SelectionTarget,
    chat_id: Option<i64>,
) -> anyhow::Result<ProjectSelection> {
    let user = principal.user_id();
    let (requested, mut project_directory, title) = match target {
        SelectionTarget::Default => (None, None, None),
        SelectionTarget::Existing {
            saved,
            workspace: (opened, device, inode),
        } => {
            if let Some(id) = saved {
                queries::visible_project_location_in(tx, user, id)
                    .await?
                    .context("Project is unavailable or not authorized.")?;
            }
            let directory_id = saved.is_none().then_some(opened.id.as_str());
            let (current, current_device, current_inode) =
                queries::visible_workspace_in(tx, user, directory_id, saved)
                    .await?
                    .context("Project directory is not authorized.")?;
            anyhow::ensure!(
                current.id == opened.id
                    && current.path == opened.path
                    && current_device == device
                    && current_inode == inode
                    && opened
                        .record_id
                        .is_none_or(|record| current.record_id == Some(record)),
                "The project directory changed; open it again."
            );
            (saved.or(current.record_id), Some(current), None)
        }
        SelectionTarget::Register {
            saved,
            directory,
            title,
        } => {
            let requested = if let Some((id, path)) = saved {
                let current = queries::visible_project_location_in(tx, user, id)
                    .await?
                    .flatten();
                anyhow::ensure!(
                    current.as_deref() == Some(path.as_str()),
                    "The project directory changed; open it again."
                );
                if let Some((linked, device, inode)) =
                    queries::visible_workspace_in(tx, user, None, Some(id)).await?
                {
                    anyhow::ensure!(
                        linked.id == directory.directory.id
                            && linked.path == directory.directory.path
                            && registration_identity_matches(&directory, &device, &inode),
                        "The project directory changed; open it again."
                    );
                }
                Some(id)
            } else {
                None
            };
            let directory = Projects::register_in(tx, principal, &directory).await?;
            (requested, Some(directory), title)
        }
    };
    let project = if let Some(ref mut project_directory) = project_directory {
        let project = link(
            tx,
            principal,
            project_directory,
            requested,
            title.as_deref(),
        )
        .await?;
        queries::set_selected_workspace(tx, user, &project_directory.id).await?;
        Some(project)
    } else {
        queries::clear_selected_workspace(tx, user).await?;
        None
    };
    if let Some(chat) = chat_id {
        // The chat's bot, task and project owners decide who may move it. The check
        // runs in this transaction so the membership write cannot race past it.
        crate::storage::db::queries::settings_context_memory::authorize(
            tx,
            principal.user_id(),
            Some(chat),
        )
        .await
        .context("Chat is unavailable or not authorized.")?;
        let changed = crate::storage::db::queries::conversations::set_chat_project(
            tx,
            project.as_ref().map(|p| p.id),
            chat,
        )
        .await?;
        anyhow::ensure!(changed == 1, "Chat no longer exists.");
    }
    Ok(ProjectSelection {
        record: project,
        directory: project_directory,
    })
}

fn registration_identity_matches(directory: &PreparedDirectory, device: &str, inode: &str) -> bool {
    #[cfg(unix)]
    {
        directory.device == device && directory.inode == inode
    }
    #[cfg(not(unix))]
    {
        let _ = (directory, device, inode);
        false
    }
}

#[cfg(any(test, feature = "test-support"))]
pub async fn create(
    database: &Database,
    principal: &Principal,
    title: &str,
    path: &str,
) -> anyhow::Result<ProjectSelection> {
    let (title, directory) = prepare_creation(principal, title, path)?;
    let mut tx = database.write_transaction().await?;
    let selection = create_in(&mut tx, principal, &title, &directory).await?;
    tx.commit().await?;
    Ok(selection)
}

/// Agent-facing creation leaves the user's selected project and every chat unchanged.
pub(crate) async fn create_for_run(
    database: &Database,
    run: &str,
    data_dir: &std::path::Path,
    bot: Option<&str>,
    principal: &Principal,
    title: &str,
    path: &str,
) -> anyhow::Result<ProjectSelection> {
    use crate::storage::db::queries::runs::{lifecycle, original_authority};

    let private;
    let path = if let Some(bot) = bot {
        private = crate::execution::engine::bot_project_path(data_dir, bot, path)?;
        private.to_str().context("Project path must be UTF-8.")?
    } else {
        path
    };
    let (title, directory) = prepare_creation(principal, title, path)?;
    if let Some(bot) = bot {
        crate::execution::engine::require_bot_project_home(
            data_dir,
            bot,
            std::path::Path::new(&directory.directory.path),
        )?;
    }
    let mut tx = database.write_transaction().await?;
    anyhow::ensure!(
        lifecycle::running_in(&mut tx, run).await?,
        "Run stopped; no project was created."
    );
    original_authority::require_current_run_in(&mut tx, run).await?;
    let mut directory = Projects::register_in(&mut tx, principal, &directory).await?;
    let project = link_with_origin(
        &mut tx,
        principal,
        &mut directory,
        None,
        Some(&title),
        Some(run),
    )
    .await?;
    let selection = ProjectSelection {
        record: Some(project),
        directory: Some(directory),
    };
    tx.commit().await?;
    Ok(selection)
}

pub(super) fn prepare_creation(
    principal: &Principal,
    title: &str,
    path: &str,
) -> anyhow::Result<(String, PreparedDirectory)> {
    let title = project_name(title)?;
    let path = resolve_directory(path)?;
    anyhow::ensure!(
        std::path::Path::new(&path).is_dir(),
        "Folder {path} doesn't exist on this machine. Create it first, then try again."
    );
    Ok((title, Projects::prepare_registration(principal, &path)?))
}

pub(super) async fn create_in(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    title: &str,
    prepared: &PreparedDirectory,
) -> anyhow::Result<ProjectSelection> {
    let mut directory = Projects::register_in(tx, principal, prepared).await?;
    let project = link(tx, principal, &mut directory, None, Some(title)).await?;
    Ok(ProjectSelection {
        record: Some(project),
        directory: Some(directory),
    })
}

/// Expands `~` and `~/…` to this machine's home directory. Other paths are returned trimmed; the
/// directory grant itself requires an absolute path.
pub fn resolve_directory(path: &str) -> anyhow::Result<String> {
    let path = path.trim();
    if path.len() > 4096 {
        return Err(InvalidProjectInput("Project directory exceeds 4096 bytes.".into()).into());
    }
    if path == "~" || path.starts_with("~/") {
        let home = dirs::home_dir()
            .context("This machine's home directory is unavailable; use an absolute path.")?;
        let path = if path == "~" {
            home
        } else {
            let suffix = std::path::Path::new(path[2..].trim_start_matches('/'));
            if suffix.components().any(|part| {
                matches!(
                    part,
                    std::path::Component::Prefix(_) | std::path::Component::RootDir
                )
            }) {
                return Err(InvalidProjectInput("Choose a path relative to home.".into()).into());
            }
            home.join(suffix)
        };
        return Ok(path
            .to_str()
            .context("Project directory must be UTF-8.")?
            .to_owned());
    }
    Ok(path.to_owned())
}

fn project_name(title: &str) -> anyhow::Result<String> {
    let title = title.trim();
    if title.is_empty() || title.len() > 256 {
        return Err(InvalidProjectInput("Project name must be 1–256 bytes.".into()).into());
    }
    Ok(title.to_owned())
}

/// Links an authorized directory to its project, creating an owned project record when the
/// directory has none. A directory already linked to a differently named project is refused.
pub(crate) async fn link(
    tx: &mut crate::storage::db::Transaction<'_>,
    principal: &Principal,
    directory: &mut ProjectDirectory,
    requested: Option<i64>,
    title: Option<&str>,
) -> anyhow::Result<StoredProject> {
    link_with_origin(tx, principal, directory, requested, title, None).await
}

async fn link_with_origin(
    tx: &mut Transaction<'_>,
    principal: &Principal,
    directory: &mut ProjectDirectory,
    requested: Option<i64>,
    title: Option<&str>,
    run: Option<&str>,
) -> anyhow::Result<StoredProject> {
    use crate::storage::db::queries::projects as project_queries;
    crate::storage::db::queries::settings_context_memory::authorize(tx, principal.user_id(), None)
        .await
        .context("Project access is no longer authorized.")?;
    let linked = project_queries::linked_project(tx, principal.user_id(), &directory.id).await?;
    if let (Some(requested), Some(linked)) = (requested, linked) {
        anyhow::ensure!(
            requested == linked,
            "This directory already belongs to another project."
        );
    }
    let id = if let Some(id) = requested.or(linked) {
        id
    } else {
        let id = project_queries::create_owned_project(
            tx,
            title.unwrap_or(&directory.label),
            &directory.path,
            principal.user_id(),
        )
        .await?;
        if let Some(run) = run {
            project_queries::set_created_by_run(tx, id, principal.user_id(), run).await?;
        }
        id
    };
    let row = project_queries::authorized_project_origin(tx, id, principal.user_id())
        .await?
        .context("You no longer have access to this project.")?;
    anyhow::ensure!(
        title.is_none_or(|title| title == row.0),
        "This directory already belongs to project {}. Open that project instead.",
        row.0
    );
    project_queries::bind_directory(tx, principal.user_id(), id, &directory.id).await?;
    directory.record_id = Some(id);
    Ok(StoredProject {
        id,
        title: row.0,
        location: row.1,
        made_by: row.2,
    })
}

#[cfg(unix)]
pub async fn choose(
    database: &Database,
    request: &AdmittedRunRequest,
    run: &str,
    id: i64,
) -> anyhow::Result<ProjectSelection> {
    let principal = request
        .execution_principal
        .as_deref()
        .context("Run has no project authority.")?;
    let selection = choices(database, principal, Some(id))
        .await?
        .pop()
        .context("Project is unavailable or not authorized.")?;
    let directory = selection.directory.as_ref().context(
        "This project has no registered directory. Open it once in Project to authorize its directory.",
    )?;
    anyhow::ensure!(
        selected_id()?
            .as_ref()
            .is_none_or(|current| current == &directory.id),
        "This run already chose a project. It cannot switch directories."
    );
    let (_, original, _, _, _) =
        crate::storage::db::queries::runs::agent_run_execution(database, run)
            .await?
            .context("Run is unavailable.")?;
    let frozen = AdmittedRunRequest::decode_stored_snapshot(&original)?;
    anyhow::ensure!(
        frozen.execution_principal == request.execution_principal
            && frozen.chat_id == request.chat_id,
        "Run authority does not match."
    );
    anyhow::ensure!(
        frozen
            .project_directory_id
            .as_ref()
            .is_none_or(|current| current == &directory.id),
        "This run already chose a project. It cannot switch directories."
    );
    anyhow::ensure!(
        frozen.project_directory_id.is_some(),
        "Select this project before starting a new run so its hooks, instructions and Skills are captured."
    );
    let opened = Projects::new(database.clone())
        .open_frozen(principal, &directory.id)
        .await?;
    bind_selected(directory.id.clone(), opened)?;
    Ok(selection)
}

#[cfg(test)]
#[path = "selection_tests.rs"]
mod tests;

#[cfg(test)]
mod input_tests {
    use super::*;
    #[test]
    fn invalid_names_and_folders_have_distinct_safe_input_errors() {
        let name = project_name(&"é".repeat(129)).unwrap_err();
        assert!(name.is::<InvalidProjectInput>());
        assert_eq!(name.to_string(), "Project name must be 1–256 bytes.");
        let missing = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let folder = validate_directory(missing.to_str().unwrap()).unwrap_err();
        assert!(folder.is::<InvalidProjectInput>());
        assert!(folder.to_string().contains("Choose an existing folder"));
    }
}
