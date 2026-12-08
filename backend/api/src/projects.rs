//! Exposes project registration, selection and project editor, Git, listing and language requests.
//! `list_projects`, `register_project` and `open_project` are
//! the main entry points for choosing an authorized project on this runtime.
//! It does not implement directory access rules or file revision checks;
//! `kanto_runtime::projects` owns those rules.
// Existing directory RPC paths remain wire-compatible; domain code uses projects.
#[cfg(feature = "server")]
pub(crate) mod access;
pub mod editor;
pub mod git;
pub mod language;
pub mod listing;

#[cfg(all(test, feature = "server", unix))]
mod tests;

use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::projects::{
    ForgetProject, ForgottenProject, OpenedProject, ProjectDirectory, ProjectSelection,
    RenameProject, SavedProjectIdentity,
};
#[cfg(feature = "server")]
use kanto_runtime::identity::Principal;

#[cfg(feature = "server")]
pub(crate) async fn service() -> Result<kanto_runtime::projects::Projects, ServerFnError> {
    let store = crate::resources::store().await.map_err(error)?;
    Ok(kanto_runtime::projects::Projects::new(
        store.database.clone(),
    ))
}
#[post("/api/workspaces/list", principal: Extension<Principal>)]
pub async fn list_projects() -> Result<Vec<ProjectDirectory>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        kanto_runtime::projects::Projects::new(store.database.clone())
            .list(&principal)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}
#[post("/api/workspaces/register", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn register_project(path: String) -> Result<ProjectDirectory, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::projects::Projects::register_for_caller(&caller, &path)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}
#[post("/api/workspaces/selected", principal: Extension<Principal>)]
pub async fn selected_project() -> Result<Option<String>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        service().await?.selected(&principal).await.map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}
#[post("/api/projects/open", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn open_project(
    target: kanto_contracts::projects::ProjectTarget,
    chat_id: Option<i64>,
) -> Result<OpenedProject, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let store = crate::resources::store().await.map_err(error)?;
        let principal = caller.principal();
        // Selecting a project rebinds the chat's membership, so the chat's own
        // owners decide first: an administrator cannot unbind another's chat.
        if let Some(chat) = chat_id {
            crate::conversations::access::authorize_chat(&store.database, principal, chat).await?;
        }
        let resolved = resolve_target(target.clone()).map_err(error)?;
        let selection =
            kanto_runtime::projects::selection::select_for_caller(&caller, resolved, chat_id)
                .await
                .map_err(error)?;
        Ok(OpenedProject {
            target,
            chat_id,
            selection,
        })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Folders inside one folder under home (none means home), for Add project.
#[post("/api/projects/browse", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn browse_folders(
    path: Option<String>,
) -> Result<kanto_contracts::projects::DirectoryListing, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::projects::sources::browse(&caller, path)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Clone a git URL into a new folder under home; returns the folder's path.
#[post("/api/projects/clone", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn clone_project(
    request: kanto_contracts::projects::CloneProject,
) -> Result<String, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::projects::sources::clone(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Make a new folder under home and run `git init` in it; returns its path.
#[post("/api/projects/new", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn new_project_folder(
    request: kanto_contracts::projects::NewProjectFolder,
) -> Result<String, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::projects::sources::new_folder(&caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

/// Repositories of the connected GitHub account, one page at a time from 1.
#[post("/api/projects/github/repos", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn github_repos(
    page: u32,
) -> Result<kanto_contracts::projects::GithubRepoPage, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::projects::sources::github_repos(&caller, page)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[post("/api/projects/rename", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn rename_project(request: RenameProject) -> Result<ProjectSelection, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::projects::Projects::rename(&caller, request)
            .await
            .map_err(project_settings_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[post("/api/projects/relocate", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn relocate_project(
    request: kanto_contracts::projects::RelocateProject,
) -> Result<ProjectSelection, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        kanto_runtime::projects::Projects::relocate(&caller, request)
            .await
            .map_err(project_settings_error)
    }
    #[cfg(not(all(feature = "server", unix)))]
    Err(ServerFnError::new(
        "Project relocation is unavailable on this runtime.",
    ))
}

#[post("/api/projects/tool-counts", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn project_tool_counts(
    project: SavedProjectIdentity,
) -> Result<kanto_contracts::projects::ProjectToolCounts, ServerFnError> {
    #[cfg(all(feature = "server", unix))]
    {
        kanto_runtime::projects::Projects::tool_counts(&caller, project)
            .await
            .map_err(project_settings_error)
    }
    #[cfg(not(all(feature = "server", unix)))]
    Err(ServerFnError::new(
        "Project tool counts are unavailable on this runtime.",
    ))
}

#[post("/api/projects/forget", caller: Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn forget_project(request: ForgetProject) -> Result<ForgottenProject, ServerFnError> {
    #[cfg(feature = "server")]
    {
        kanto_runtime::projects::Projects::forget_for_caller(&caller, request)
            .await
            .map_err(project_settings_error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[cfg(feature = "server")]
fn project_settings_error(err: anyhow::Error) -> ServerFnError {
    if err.is::<kanto_runtime::projects::selection::InvalidProjectInput>() {
        error(err)
    } else {
        ServerFnError::new("Open the project again.")
    }
}

/// User-supplied directory input is expanded and bounded at the ingress that
/// understands the machine's home directory. Database-stored locations are
/// already canonical absolute paths from `Projects::register`.
#[cfg(feature = "server")]
fn resolve_target(
    target: kanto_contracts::projects::ProjectTarget,
) -> anyhow::Result<kanto_contracts::projects::ProjectTarget> {
    use kanto_contracts::projects::ProjectTarget;
    use kanto_runtime::projects::selection::resolve_directory;
    Ok(match target {
        ProjectTarget::Directory(path) => ProjectTarget::Directory(resolve_directory(&path)?),
        ProjectTarget::Create { title, path } => ProjectTarget::Create {
            title,
            path: resolve_directory(&path)?,
        },
        other => other,
    })
}

#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    if let Some(input) =
        error.downcast_ref::<kanto_runtime::projects::selection::InvalidProjectInput>()
    {
        return ServerFnError::ServerError {
            code: 400,
            message: input.to_string(),
            details: None,
        };
    }
    ServerFnError::new(format!("{error:#}"))
}

#[cfg(all(feature = "server", unix))]
fn file_error(failure: anyhow::Error) -> ServerFnError {
    if failure.is::<kanto_runtime::projects::ProjectAccessDenied>() {
        return ServerFnError::ServerError {
            code: 403,
            message: "Project file access is not authorized.".into(),
            details: None,
        };
    }
    if failure.is::<kanto_runtime::projects::editor::FileUnavailable>() {
        let message = failure.to_string();
        dioxus::fullstack::FullstackContext::commit_http_status(
            dioxus::fullstack::StatusCode::GONE,
            Some(message.clone()),
        );
        return ServerFnError::ServerError {
            code: kanto_contracts::projects::editor::FILE_UNAVAILABLE_STATUS,
            message,
            details: None,
        };
    }
    if failure.is::<kanto_runtime::projects::editor::UnsupportedFile>() {
        return ServerFnError::ServerError {
            code: 415,
            message: failure.to_string(),
            details: None,
        };
    }
    error(failure)
}

/// Where chats with no project work, e.g. `/tmp/kanto`; each chat has its own folder in it.
#[post("/api/workspaces/temp", principal: Extension<Principal>)]
pub async fn temp_folder() -> Result<String, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let _ = &principal;
        let resources = crate::resources::current().map_err(error)?;
        Ok(kanto_runtime::projects::scratch::temp_folder(
            &resources.data_dir,
        ))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("the client invokes the authenticated backend")
}

#[post("/api/workspaces/chat/read", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn chat_workspace(
    chat_id: i64,
) -> Result<Option<kanto_contracts::projects::ChatWorkspace>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(error)?;
        kanto_runtime::projects::scratch::read(&resources, &caller, chat_id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}

#[post("/api/workspaces/chat/prepare", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn prepare_chat_workspace(
    request: kanto_contracts::projects::PrepareChatWorkspace,
) -> Result<kanto_contracts::projects::ChatWorkspace, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current().map_err(error)?;
        kanto_runtime::projects::scratch::prepare(&resources, &caller, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated client transport")
}
