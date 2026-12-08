//! Owns registered project directories, access checks, selection and protected file operations.
//! `Projects::register`, `list`, `authorize` and `open_frozen` bind
//! operations to a user's registered directory and its recorded filesystem identity.
//! It does not run shell commands or plan agent work; `execution` and `runs`
//! own those jobs.
use crate::storage::db::queries::projects as project_queries;
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{Database, Transaction},
};
use anyhow::{ensure, Context, Result};
use kanto_contracts::{
    events::{AppEvent, ChangeDomain},
    projects::{
        ForgetProject, ForgottenProject, ProjectDirectory, ProjectSelection, RenameProject,
        SavedProjectIdentity,
    },
};
#[cfg(unix)]
use sha2::{Digest, Sha256};
use std::path::Path;

#[cfg(unix)]
pub mod files;
#[cfg(unix)]
pub use files::Directory;
#[cfg(unix)]
pub(crate) use files::ExpectedFile;
#[cfg(unix)]
pub mod editor;
pub mod edits;
pub mod effect;
#[cfg(unix)]
pub mod listing;
pub mod read;

#[cfg(test)]
mod tests;

pub mod access;
#[cfg(unix)]
pub mod language;
pub mod lease;
pub mod scratch;
pub mod selection;
pub mod service;
pub mod sources;

/// The one refusal where Kanto has no safe way to open project folders yet.
#[cfg(not(unix))]
pub const FILES_UNAVAILABLE: &str = "Project files are not available on this system yet.";

/// The current principal no longer has access to a registered directory.
#[derive(Debug)]
pub struct ProjectAccessDenied(&'static str);

impl std::fmt::Display for ProjectAccessDenied {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for ProjectAccessDenied {}

fn workspace_for_registration(
    principal: &Principal,
    path: &str,
) -> Result<(ProjectDirectory, String, String)> {
    ensure!(
        principal.is_admin(),
        "Project registration is not authorized."
    );
    ensure!(path.len() <= 4096, "Project path exceeds 4096 bytes.");
    ensure!(
        Path::new(path).is_absolute(),
        "Choose an absolute directory on this runtime."
    );
    #[cfg(not(unix))]
    anyhow::bail!(FILES_UNAVAILABLE);
    #[cfg(unix)]
    {
        let path = std::fs::canonicalize(path)?;
        let path = path
            .to_str()
            .context("Project path must be UTF-8.")?
            .to_owned();
        let (device, inode) = Directory::identity(&path)?;
        let id = data_encoding::HEXLOWER.encode(&Sha256::digest(format!(
            "{}\0{path}\0{device}\0{inode}",
            principal.user_id()
        )));
        let label = Path::new(&path)
            .file_name()
            .and_then(|v| v.to_str())
            .unwrap_or(&path)
            .to_owned();
        Ok((
            ProjectDirectory {
                id,
                label,
                path,
                record_id: None,
            },
            device,
            inode,
        ))
    }
}

pub struct Projects {
    database: Database,
}

pub(super) struct PreparedDirectory {
    directory: ProjectDirectory,
    device: String,
    inode: String,
}
impl Projects {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
    pub async fn migrate(&self) -> Result<()> {
        crate::storage::db::queries::projects::migrate_workspaces(&self.database).await
    }
    pub async fn register(&self, principal: &Principal, path: &str) -> Result<ProjectDirectory> {
        let prepared = Self::prepare_registration(principal, path)?;
        let mut tx = self.database.write_transaction().await?;
        let directory = Self::register_in(&mut tx, principal, &prepared).await?;
        tx.commit().await?;
        Ok(directory)
    }

    pub async fn register_for_caller(
        caller: &AuthenticatedCaller,
        path: &str,
    ) -> Result<ProjectDirectory> {
        let prepared = Self::prepare_registration(caller.principal(), path)?;
        let mut tx = caller
            .resources()
            .store
            .database
            .write_transaction()
            .await?;
        caller.verify_in_transaction(&mut tx).await?;
        let directory = Self::register_in(&mut tx, caller.principal(), &prepared).await?;
        caller.verify_in_transaction(&mut tx).await?;
        tx.commit().await?;
        Ok(directory)
    }

    pub(super) fn prepare_registration(
        principal: &Principal,
        path: &str,
    ) -> Result<PreparedDirectory> {
        let (directory, device, inode) = workspace_for_registration(principal, path)?;
        Ok(PreparedDirectory {
            directory,
            device,
            inode,
        })
    }

    pub(super) async fn register_in(
        tx: &mut Transaction<'_>,
        principal: &Principal,
        prepared: &PreparedDirectory,
    ) -> Result<ProjectDirectory> {
        #[cfg(not(unix))]
        {
            let _ = (tx, principal, prepared);
            anyhow::bail!(FILES_UNAVAILABLE);
        }
        #[cfg(unix)]
        {
            let mut directory = prepared.directory.clone();
            if let Some(id) = project_queries::registered_at(
                tx,
                principal.user_id(),
                &directory.path,
                &prepared.device,
                &prepared.inode,
            )
            .await?
            {
                directory.id = id;
            }
            project_queries::upsert_workspace_in(
                tx,
                &directory.id,
                principal.user_id(),
                &directory.label,
                &directory.path,
                &prepared.device,
                &prepared.inode,
            )
            .await?;
            Ok(directory)
        }
    }

    pub(crate) async fn bot_made_directories(
        &self,
        principal: &Principal,
        bot: &str,
    ) -> Result<Vec<String>> {
        let mut tx = self.database.transaction().await?;
        project_queries::bot_made_directories(&mut tx, principal.user_id(), bot).await
    }

    pub async fn list(&self, principal: &Principal) -> Result<Vec<ProjectDirectory>> {
        ensure!(principal.is_admin(), "Project access is not authorized.");
        project_queries::list_workspaces(&self.database, principal.user_id()).await
    }
    pub async fn selected(&self, principal: &Principal) -> Result<Option<String>> {
        ensure!(principal.is_admin(), "Project access is not authorized.");
        crate::storage::db::queries::projects::selected_workspace(
            &self.database,
            principal.user_id(),
        )
        .await
    }
    /// Recheck the current role and grant, then open its recorded identity once.
    #[cfg(unix)]
    pub async fn open_authorized(&self, principal: &Principal, id: &str) -> Result<Directory> {
        if !principal.is_admin()
            || crate::identity::IdentityService::new(self.database.clone())
                .user_role(principal.user_id())
                .await?
                .as_deref()
                != Some("admin")
        {
            return Err(ProjectAccessDenied("Project access is no longer authorized.").into());
        }
        self.open_frozen(principal.user_id(), id).await
    }
    pub async fn authorize(&self, principal: &Principal, id: &str) -> Result<()> {
        ensure!(principal.is_admin(), "Project access is not authorized.");
        self.record(principal.user_id(), id).await?;
        Ok(())
    }
    #[cfg(unix)]
    pub async fn relocate(
        caller: &AuthenticatedCaller,
        request: kanto_contracts::projects::RelocateProject,
    ) -> Result<ProjectSelection> {
        let invalid = |message: &str| selection::InvalidProjectInput(message.into());
        if request.project.project_id <= 0
            || request.project.directory_id.is_empty()
            || request.project.directory_id.len() > 128
            || request.expected_path.len() > 4096
        {
            return Err(invalid("Choose an existing project.").into());
        }
        caller.verify().await?;
        let path = selection::resolve_directory(&request.path)?;
        let principal = caller.principal().clone();
        let prepared =
            tokio::task::spawn_blocking(move || Self::prepare_registration(&principal, &path))
                .await?
                .map_err(|_| invalid("Choose the existing project directory at its new path."))?;
        let mut tx = caller
            .resources()
            .store
            .database
            .write_transaction()
            .await?;
        caller.verify_in_transaction(&mut tx).await?;
        // The same device and inode must still be present at the new path. Connector and
        // run authority epochs are bumped by the existing workspaces path-update trigger.
        Directory::open(&prepared.directory.path, &prepared.device, &prepared.inode)
            .map_err(|_| invalid("The new project path changed. Try again."))?;
        if let Some((_, _, Some(bot))) = project_queries::authorized_project_origin(
            &mut tx,
            request.project.project_id,
            caller.principal().user_id(),
        )
        .await?
        {
            crate::execution::engine::require_bot_project_home(
                &caller.resources().data_dir,
                &bot,
                Path::new(&prepared.directory.path),
            )
            .map_err(|_| invalid("A bot-made project must stay inside that bot's home folder."))?;
        }
        let saved = project_queries::relocate_owned_project(
            &mut tx,
            caller.principal().user_id(),
            &request,
            &prepared.directory,
            &prepared.device,
            &prepared.inode,
        )
        .await?
        .ok_or_else(|| {
            invalid("The project changed or the new path is not the same unclaimed folder.")
        })?;
        tx.publish(
            caller.principal().user_id(),
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar,
            },
        );
        tx.commit().await?;
        Ok(saved)
    }

    #[cfg(unix)]
    pub async fn tool_counts(
        caller: &AuthenticatedCaller,
        project: SavedProjectIdentity,
    ) -> Result<kanto_contracts::projects::ProjectToolCounts> {
        ensure!(
            project.project_id > 0
                && !project.directory_id.is_empty()
                && project.directory_id.len() <= 128,
            "Choose a saved project."
        );
        let database = &caller.resources().store.database;
        let owner = caller.principal().user_id();
        let mut tx = database.transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        let identity = project_queries::visible_workspace_in(
            &mut tx,
            owner,
            Some(&project.directory_id),
            None,
        )
        .await?
        .filter(|(dir, _, _)| dir.record_id == Some(project.project_id))
        .context("Project is not authorized.")?;
        tx.commit().await?;
        let (directory, device, inode) = identity.clone();
        let (skills, skills_truncated) = tokio::task::spawn_blocking(move || -> Result<_> {
            let root = Directory::open(&directory.path, &device, &inode)?;
            Ok(crate::skills::count_project_skill_manifests(
                directory.path.into(),
                root,
            ))
        })
        .await??;
        let mut tx = database.transaction().await?;
        caller.verify_in_transaction(&mut tx).await?;
        ensure!(
            project_queries::visible_workspace_in(
                &mut tx,
                owner,
                Some(&project.directory_id),
                None
            )
            .await?
            .as_ref()
                == Some(&identity),
            "Project changed while reading tool counts."
        );
        let hooks = crate::storage::db::queries::hooks::count_for_project(
            &mut tx,
            owner,
            &project.directory_id,
        )
        .await?;
        tx.commit().await?;
        Ok(kanto_contracts::projects::ProjectToolCounts {
            project,
            hooks,
            skills,
            skills_truncated,
        })
    }

    pub async fn rename(
        caller: &AuthenticatedCaller,
        request: RenameProject,
    ) -> Result<ProjectSelection> {
        let principal = caller.principal();
        let title = request.title.trim();
        if title.is_empty() {
            return Err(selection::InvalidProjectInput("Enter a project name.".into()).into());
        }
        if title.len() > 256 {
            return Err(
                selection::InvalidProjectInput("Choose a shorter project name.".into()).into(),
            );
        }
        let mut tx = caller
            .resources()
            .store
            .database
            .write_transaction()
            .await?;
        caller.verify_in_transaction(&mut tx).await?;
        let saved = project_queries::rename_owned_project(
            &mut tx,
            principal.user_id(),
            &request.project,
            &request.expected_title,
            title,
        )
        .await?
        .context("The project changed or is no longer accessible.")?;
        tx.publish(
            principal.user_id(),
            AppEvent::DataChanged {
                domain: ChangeDomain::Sidebar,
            },
        );
        tx.commit().await?;
        Ok(saved)
    }

    pub async fn forget_for_caller(
        caller: &AuthenticatedCaller,
        request: ForgetProject,
    ) -> Result<ForgottenProject> {
        ensure!(request.valid(), "Choose a project from the list.");
        let mut tx = caller
            .resources()
            .store
            .database
            .write_transaction()
            .await?;
        caller.verify_in_transaction(&mut tx).await?;
        let principal = caller.principal();
        let changed =
            project_queries::forget_owned_project(&mut tx, principal.user_id(), &request.project)
                .await?
                .context("The project changed or is no longer accessible.")?;
        if changed {
            tx.publish(
                principal.user_id(),
                AppEvent::DataChanged {
                    domain: ChangeDomain::Sidebar,
                },
            );
        }
        tx.commit().await?;
        Ok(ForgottenProject {
            project: request.project,
            visible: false,
        })
    }

    async fn record(&self, principal: &str, id: &str) -> Result<(String, String, String)> {
        crate::storage::db::queries::projects::workspace_identity(&self.database, principal, id)
            .await?
            .ok_or_else(|| {
                ProjectAccessDenied("Project is not authorized for this principal.").into()
            })
    }
    /// The authorized project root path, after its recorded identity is checked
    /// against the directory on disk. External engines start in this directory.
    #[cfg(unix)]
    pub async fn frozen_root(&self, principal: &str, id: &str) -> Result<std::path::PathBuf> {
        Ok(self.open_frozen_at(principal, id).await?.0)
    }
    /// Principal and ID here must come from backend-persisted frozen run intent,
    /// never from agent tool arguments or an ambient selection/environment.
    #[cfg(unix)]
    pub async fn open_frozen(&self, principal: &str, id: &str) -> Result<Directory> {
        Ok(self.open_frozen_at(principal, id).await?.1)
    }

    #[cfg(unix)]
    pub(crate) async fn open_frozen_at(
        &self,
        principal: &str,
        id: &str,
    ) -> Result<(std::path::PathBuf, Directory)> {
        let (path, device, inode) = self.record(principal, id).await?;
        let directory = Directory::open(&path, &device, &inode)?;
        Ok((path.into(), directory))
    }
}
