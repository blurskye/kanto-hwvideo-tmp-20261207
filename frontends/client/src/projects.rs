pub mod git;
use crate::connection::ClientError;
use kanto_contracts::projects::{
    ForgetProject, ForgottenProject, ProjectDirectory, ProjectSelection, RenameProject,
    SavedProjectIdentity,
};
use std::future::Future;
pub mod language;
pub trait ProjectConnection {
    /// Where chats with no project work, e.g. `/tmp/kanto`.
    fn temp_folder(&self) -> impl Future<Output = Result<String, ClientError>>;
    /// The access level last picked per project, and for chats with no project.
    fn remembered_access(
        &self,
    ) -> impl Future<Output = Result<kanto_contracts::projects::RememberedAccess, ClientError>>;
    /// Remember one choice. `None` is chats with no project.
    fn remember_access(
        &self,
        project_id: Option<&str>,
        scope: kanto_contracts::runs::access::AccessScope,
    ) -> impl Future<Output = Result<(), ClientError>>;
    fn chat_workspace(
        &self,
        chat_id: i64,
    ) -> impl Future<Output = Result<Option<kanto_contracts::projects::ChatWorkspace>, ClientError>>;
    fn prepare_chat_workspace(
        &self,
        request: kanto_contracts::projects::PrepareChatWorkspace,
    ) -> impl Future<Output = Result<kanto_contracts::projects::ChatWorkspace, ClientError>>;
    fn open_project(
        &self,
        target: kanto_contracts::projects::ProjectTarget,
        chat_id: Option<i64>,
    ) -> impl Future<Output = Result<kanto_contracts::projects::ProjectSelection, ClientError>>;
    fn forget_project(
        &self,
        request: ForgetProject,
    ) -> impl Future<Output = Result<ForgottenProject, ClientError>>;
    fn relocate_project(
        &self,
        request: kanto_contracts::projects::RelocateProject,
    ) -> impl Future<Output = Result<ProjectSelection, ClientError>>;
    fn rename_project(
        &self,
        request: RenameProject,
    ) -> impl Future<Output = Result<ProjectSelection, ClientError>>;
    fn project_tool_counts(
        &self,
        project: SavedProjectIdentity,
    ) -> impl Future<Output = Result<kanto_contracts::projects::ProjectToolCounts, ClientError>>;
    fn projects(&self) -> impl Future<Output = Result<Vec<ProjectDirectory>, ClientError>>;
    fn register_project(
        &self,
        path: String,
    ) -> impl Future<Output = Result<ProjectDirectory, ClientError>>;
    fn selected_project(&self) -> impl Future<Output = Result<Option<String>, ClientError>>;
    /// Folders inside `path` (absolute or `~/`), or inside home when none.
    fn browse_folders(
        &self,
        path: Option<String>,
    ) -> impl Future<Output = Result<kanto_contracts::projects::DirectoryListing, ClientError>>;
    /// Clone into a new folder under home and return its path; open it with
    /// `open_project(ProjectTarget::Directory(path), chat_id)`.
    fn clone_project(
        &self,
        request: kanto_contracts::projects::CloneProject,
    ) -> impl Future<Output = Result<String, ClientError>>;
    /// Make a new folder under home with `git init` and return its path; open it
    /// with `open_project(ProjectTarget::Directory(path), chat_id)`.
    fn new_project_folder(
        &self,
        request: kanto_contracts::projects::NewProjectFolder,
    ) -> impl Future<Output = Result<String, ClientError>>;
    /// One page (from 1) of the connected GitHub account's repositories.
    fn github_repos(
        &self,
        page: u32,
    ) -> impl Future<Output = Result<kanto_contracts::projects::GithubRepoPage, ClientError>>;
}

/// A clone may download a large repository; the backend stops it after ten minutes.
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
const CLONE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(660);

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{ServiceConnection, Transport};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use kanto_contracts::projects::{OpenedProject, ProjectTarget};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use serde_json::json;
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> ProjectConnection for ServiceConnection<T> {
    async fn remembered_access(
        &self,
    ) -> Result<kanto_contracts::projects::RememberedAccess, ClientError> {
        use crate::service::{Deadline, MAX_RESPONSE, UNARY_DEADLINE};
        self.request_json(
            "GET",
            "/api/projects/access",
            serde_json::Value::Null,
            Deadline::Unary(UNARY_DEADLINE),
            MAX_RESPONSE,
        )
        .await
    }
    async fn remember_access(
        &self,
        project_id: Option<&str>,
        scope: kanto_contracts::runs::access::AccessScope,
    ) -> Result<(), ClientError> {
        use crate::service::{Body, Deadline, UNARY_DEADLINE};
        if project_id.is_some_and(str::is_empty) {
            return Err(ClientError::InvalidRequest);
        }
        let request = kanto_contracts::projects::RememberAccess {
            project_id: project_id.map(str::to_owned),
            access_scope: scope,
        };
        // The runtime answers 204 with no body.
        let mut body = self
            .0
            .request(
                "PUT",
                "/api/projects/access",
                json!(request),
                Deadline::Unary(UNARY_DEADLINE),
            )
            .await?;
        while body.chunk().await?.is_some() {}
        Ok(())
    }
    async fn temp_folder(&self) -> Result<String, ClientError> {
        let path: String = self.json("/api/workspaces/temp", json!({})).await?;
        if path.is_empty() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(path)
    }
    async fn chat_workspace(
        &self,
        chat_id: i64,
    ) -> Result<Option<kanto_contracts::projects::ChatWorkspace>, ClientError> {
        let view: Option<kanto_contracts::projects::ChatWorkspace> = self
            .json("/api/workspaces/chat/read", json!({"chat_id":chat_id}))
            .await?;
        if view.as_ref().is_some_and(|view| {
            view.chat_id != chat_id || view.directory_id.is_empty() || view.path.is_empty()
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn prepare_chat_workspace(
        &self,
        request: kanto_contracts::projects::PrepareChatWorkspace,
    ) -> Result<kanto_contracts::projects::ChatWorkspace, ClientError> {
        let view: kanto_contracts::projects::ChatWorkspace = self
            .json("/api/workspaces/chat/prepare", json!({"request":request}))
            .await?;
        if view.chat_id <= 0
            || (request.chat_id > 0 && view.chat_id != request.chat_id)
            || view.directory_id.is_empty()
            || view.path.is_empty()
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(view)
    }
    async fn open_project(
        &self,
        target: kanto_contracts::projects::ProjectTarget,
        chat_id: Option<i64>,
    ) -> Result<kanto_contracts::projects::ProjectSelection, ClientError> {
        let opened: OpenedProject = self
            .json(
                "/api/projects/open",
                json!({"target":target,"chat_id":chat_id}),
            )
            .await?;
        if opened.target != target || opened.chat_id != chat_id {
            return Err(ClientError::InvalidResponse);
        }
        let selection = opened.selection;
        let matches = match (&target, &selection.record, &selection.directory) {
            (ProjectTarget::Default, None, None) => true,
            (ProjectTarget::Default, ..) => false,
            (target, Some(record), Some(directory))
                if record.id > 0
                    && directory.record_id == Some(record.id)
                    && !directory.id.is_empty()
                    && !directory.path.is_empty() =>
            {
                match target {
                    ProjectTarget::Saved(id) => record.id == *id,
                    ProjectTarget::Registered(id) => directory.id == *id,
                    ProjectTarget::Directory(_) | ProjectTarget::Create { .. } => true,
                    ProjectTarget::Default => false,
                }
            }
            _ => false,
        };
        if !matches {
            return Err(ClientError::InvalidResponse);
        }
        Ok(selection)
    }
    async fn forget_project(
        &self,
        request: ForgetProject,
    ) -> Result<ForgottenProject, ClientError> {
        if !request.valid() {
            return Err(ClientError::InvalidRequest);
        }
        let saved: ForgottenProject = self
            .json("/api/projects/forget", json!({"request": request}))
            .await?;
        check_forgotten(&request, saved)
    }

    async fn relocate_project(
        &self,
        request: kanto_contracts::projects::RelocateProject,
    ) -> Result<ProjectSelection, ClientError> {
        let reply: ProjectSelection = self
            .json("/api/projects/relocate", json!({"request":request}))
            .await?;
        if reply
            .record
            .as_ref()
            .zip(reply.directory.as_ref())
            .is_none_or(|(record, dir)| {
                record.id != request.project.project_id
                    || dir.id != request.project.directory_id
                    || record.location.as_deref() != Some(dir.path.as_str())
                    || dir.record_id != Some(record.id)
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(reply)
    }
    async fn rename_project(
        &self,
        request: RenameProject,
    ) -> Result<ProjectSelection, ClientError> {
        let saved: ProjectSelection = self
            .json("/api/projects/rename", json!({"request":request}))
            .await?;
        if !saved.record.as_ref().is_some_and(|record| {
            record.id == request.project.project_id && record.title == request.title.trim()
        }) || !saved.directory.as_ref().is_some_and(|directory| {
            directory.id == request.project.directory_id
                && directory.record_id == Some(request.project.project_id)
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(saved)
    }
    async fn project_tool_counts(
        &self,
        project: SavedProjectIdentity,
    ) -> Result<kanto_contracts::projects::ProjectToolCounts, ClientError> {
        let reply: kanto_contracts::projects::ProjectToolCounts = self
            .json("/api/projects/tool-counts", json!({"project":project}))
            .await?;
        if reply.project != project {
            return Err(ClientError::InvalidResponse);
        }
        Ok(reply)
    }
    async fn projects(&self) -> Result<Vec<ProjectDirectory>, ClientError> {
        self.json("/api/workspaces/list", json!({})).await
    }
    async fn register_project(&self, path: String) -> Result<ProjectDirectory, ClientError> {
        self.json("/api/workspaces/register", json!({"path":path}))
            .await
    }
    async fn selected_project(&self) -> Result<Option<String>, ClientError> {
        self.json("/api/workspaces/selected", json!({})).await
    }
    async fn browse_folders(
        &self,
        path: Option<String>,
    ) -> Result<kanto_contracts::projects::DirectoryListing, ClientError> {
        let listing: kanto_contracts::projects::DirectoryListing = self
            .json("/api/projects/browse", json!({"path":path}))
            .await?;
        if listing.path.is_empty()
            || listing.folders.iter().any(|folder| {
                folder.name.is_empty()
                    || folder
                        .path
                        .strip_prefix(listing.path.as_str())
                        .is_none_or(|rest| rest.trim_start_matches(['/', '\\']) != folder.name)
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(listing)
    }
    async fn clone_project(
        &self,
        request: kanto_contracts::projects::CloneProject,
    ) -> Result<String, ClientError> {
        if request.url.trim().is_empty() || request.parent.trim().is_empty() {
            return Err(ClientError::InvalidRequest);
        }
        let path: String = self
            .json_with(
                "/api/projects/clone",
                json!({"request":request}),
                crate::service::Deadline::Unary(CLONE_DEADLINE),
                crate::service::MAX_RESPONSE,
            )
            .await?;
        if path.is_empty() {
            return Err(ClientError::InvalidResponse);
        }
        Ok(path)
    }
    async fn new_project_folder(
        &self,
        request: kanto_contracts::projects::NewProjectFolder,
    ) -> Result<String, ClientError> {
        if request.name.trim().is_empty() || request.parent.trim().is_empty() {
            return Err(ClientError::InvalidRequest);
        }
        let name = request.name.trim().to_owned();
        let path: String = self
            .json("/api/projects/new", json!({"request":request}))
            .await?;
        if path.rsplit(['/', '\\']).next() != Some(name.as_str()) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(path)
    }
    async fn github_repos(
        &self,
        page: u32,
    ) -> Result<kanto_contracts::projects::GithubRepoPage, ClientError> {
        if page == 0 {
            return Err(ClientError::InvalidRequest);
        }
        let repos: kanto_contracts::projects::GithubRepoPage = self
            .json("/api/projects/github/repos", json!({"page":page}))
            .await?;
        if (repos.account.is_none() && (!repos.repos.is_empty() || repos.next_page.is_some()))
            || repos.next_page.is_some_and(|next| next != page + 1)
            || repos
                .repos
                .iter()
                .any(|repo| repo.full_name.is_empty() || !repo.clone_url.starts_with("https://"))
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(repos)
    }
}

#[cfg(all(test, feature = "in-process-client"))]
mod tests {
    use super::*;
    use crate::in_process::{InProcessBody, InProcessConnection};
    use kanto_contracts::conversations::sessions::StoredProject;

    fn replying(route: &'static str, reply: serde_json::Value) -> InProcessConnection {
        InProcessConnection::from_dispatch(move |path, _, _| {
            assert_eq!(path, route);
            let bytes = serde_json::to_vec(&reply).unwrap();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        })
    }

    #[tokio::test]
    async fn folder_listings_must_hold_children_of_the_listed_folder() {
        let child = json!({"name":"tool","path":"/home/me/dev/tool","git":true});
        let listing = |folder: serde_json::Value| json!({"path":"/home/me/dev","parent":"/home/me","folders":[folder],"truncated":false});
        let connection = replying("/api/projects/browse", listing(child));
        assert_eq!(
            connection
                .browse_folders(Some("~/dev".into()))
                .await
                .unwrap()
                .folders[0]
                .name,
            "tool"
        );
        let outside = json!({"name":"tool","path":"/etc/tool","git":false});
        let connection = replying("/api/projects/browse", listing(outside));
        assert_eq!(
            connection.browse_folders(None).await,
            Err(ClientError::InvalidResponse)
        );
    }

    #[tokio::test]
    async fn github_pages_follow_on_and_need_an_account() {
        let repo = json!({"full_name":"me/tool","description":null,"private":false,"clone_url":"https://github.com/me/tool.git","pushed_at":null});
        let connection = replying(
            "/api/projects/github/repos",
            json!({"account":"GitHub Copilot (me)","repos":[repo],"next_page":3}),
        );
        assert_eq!(connection.github_repos(2).await.unwrap().repos.len(), 1);
        let connection = replying(
            "/api/projects/github/repos",
            json!({"account":null,"repos":[repo],"next_page":null}),
        );
        assert_eq!(
            connection.github_repos(1).await,
            Err(ClientError::InvalidResponse)
        );
        assert_eq!(
            connection.github_repos(0).await,
            Err(ClientError::InvalidRequest)
        );
        let connection = replying("/api/projects/clone", json!("/home/me/dev/tool"));
        assert_eq!(
            connection
                .clone_project(kanto_contracts::projects::CloneProject {
                    url: "https://github.com/me/tool.git".into(),
                    parent: "~/dev".into(),
                    name: None,
                })
                .await
                .unwrap(),
            "/home/me/dev/tool"
        );
    }

    #[tokio::test]
    async fn a_new_folder_comes_back_as_its_path() {
        use kanto_contracts::projects::NewProjectFolder;
        let request = |name: &str| NewProjectFolder {
            parent: "~/dev".into(),
            name: name.into(),
        };
        let connection = InProcessConnection::from_dispatch(|path, body, _| {
            assert_eq!(path, "/api/projects/new");
            assert_eq!(body, json!({"request":{"parent":"~/dev","name":"fresh"}}));
            Box::pin(async {
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&json!("/home/me/dev/fresh")).unwrap(),
                ))
            })
        });
        assert_eq!(
            connection
                .new_project_folder(request("fresh"))
                .await
                .unwrap(),
            "/home/me/dev/fresh"
        );
        assert_eq!(
            connection.new_project_folder(request(" ")).await,
            Err(ClientError::InvalidRequest)
        );
        for other in ["/home/me/dev/other", "/home/me/dev/afresh"] {
            let elsewhere = replying("/api/projects/new", json!(other));
            assert_eq!(
                elsewhere.new_project_folder(request("fresh")).await,
                Err(ClientError::InvalidResponse)
            );
        }
    }

    #[tokio::test]
    async fn explicit_directory_requires_an_acknowledgement_for_its_request() {
        for (reply_chat, expected_error) in [
            (Some(4), None),
            (Some(5), Some(ClientError::InvalidResponse)),
            (None, Some(ClientError::Forbidden)),
        ] {
            let connection = InProcessConnection::from_dispatch(move |route, body, _| {
                assert_eq!(route, "/api/projects/open");
                assert_eq!(body, json!({"target":{"Directory":"~/work"},"chat_id":4}));
                Box::pin(async move {
                    if reply_chat.is_none() {
                        return Err(ClientError::Forbidden);
                    }
                    let opened = OpenedProject {
                        target: ProjectTarget::Directory("~/work".into()),
                        chat_id: reply_chat,
                        selection: ProjectSelection {
                            record: Some(StoredProject {
                                made_by: None,
                                id: 8,
                                title: "Work".into(),
                                location: None,
                            }),
                            directory: Some(ProjectDirectory {
                                id: "dir".into(),
                                label: "Work".into(),
                                path: "/home/me/work".into(),
                                record_id: Some(8),
                            }),
                        },
                    };
                    Ok(InProcessBody::from_bytes(
                        serde_json::to_vec(&opened).unwrap(),
                    ))
                })
            });
            let opened = connection
                .open_project(ProjectTarget::Directory("~/work".into()), Some(4))
                .await;
            match expected_error {
                Some(error) => assert_eq!(opened, Err(error)),
                None => assert_eq!(opened.unwrap().directory.unwrap().path, "/home/me/work"),
            }
        }
    }
}

fn check_forgotten(
    request: &ForgetProject,
    saved: ForgottenProject,
) -> Result<ForgottenProject, ClientError> {
    if saved.project != request.project || saved.visible {
        return Err(ClientError::InvalidResponse);
    }
    Ok(saved)
}

#[cfg(test)]
mod forget_tests {
    use super::*;

    #[test]
    fn forget_acknowledges_the_exact_hidden_link() {
        let project = SavedProjectIdentity {
            project_id: 7,
            directory_id: "original".into(),
        };
        let request = ForgetProject {
            project: project.clone(),
            expected_visible: true,
        };
        let mut response = ForgottenProject {
            project,
            visible: false,
        };
        assert!(check_forgotten(&request, response.clone()).is_ok());
        response.visible = true;
        assert!(check_forgotten(&request, response.clone()).is_err());
        response.visible = false;
        response.project.directory_id = "other".into();
        assert!(check_forgotten(&request, response).is_err());
    }
}
