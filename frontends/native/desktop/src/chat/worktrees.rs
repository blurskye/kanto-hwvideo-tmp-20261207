//! The chat's worktree: the main checkout runs in the project folder; a linked worktree inside
//! the project keeps the chat's edits on their own branch. The choice is sent with each run and
//! saved there. The strip under the composer names the branch once it is known.
use super::*;
use crate::composer::WorktreeChoice;
use kanto_client::{
    connection::{ClientSession, ResourceContext},
    identity::IdentityConnection,
    projects::git::{GitConnection, GitSelection},
};
use kanto_contracts::projects::git::{
    context::GitHeadState, GitApplyResult, GitOperation, GitOperationState, GitQuery,
    GitQueryRequest, GitQueryResult, GitScope, GitWorktree,
};

const INVENTORY_RETRIES: usize = 2;

/// A pending creation blocks only another creation for the same chat and folder.
pub(super) type CreationKey = (Option<i64>, String);

impl ChatView {
    fn git_scope(&self) -> Option<GitScope> {
        Some(GitScope {
            runtime_id: self.session.runtime_id.clone(),
            project_directory_id: self.project_folder.as_ref()?.0.clone(),
            chat_id: None,
        })
    }

    /// Lists the linked worktrees inside the project folder. Others are outside what the chat
    /// may touch, so they are not offered.
    pub(super) fn load_worktrees(&mut self, cx: &mut Context<Self>) {
        let (Some(scope), Some(folder)) = (self.git_scope(), self.project_folder.clone()) else {
            return;
        };
        let epoch = self.epoch;
        let connection = self.session.connection.clone();
        let request = net::spawn(cx, async move {
            connection
                .git_query(GitQueryRequest {
                    scope,
                    query: GitQuery::Worktrees,
                    expected_state: None,
                })
                .await
        });
        self.tasks.worktrees = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch != epoch
                    || chat.project_folder.as_ref() != Some(&folder)
                    || chat.project_changing()
                    || !chat.composer.read(cx).worktree_picker_open()
                {
                    return;
                }
                match result {
                    Ok(GitQueryResult::Worktrees {
                        worktrees: trees, ..
                    }) => {
                        chat.worktrees = Some(worktree_choices(&trees, &folder.1));
                        chat.sync_composer(cx);
                    }
                    _ => crate::toast::show("Couldn't list worktrees.", cx),
                }
            })
            .ok();
        }));
    }

    pub(super) fn select_worktree(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.cancel_worktree_selection();
        self.worktree = path;
        self.load_branch(cx);
        self.sync_composer(cx);
    }

    /// The branch the chat works on: the worktree's own branch, or the project folder's HEAD.
    /// It is kept with the folder and worktree it was read for, so a stale answer names nothing.
    pub(super) fn load_branch(&mut self, cx: &mut Context<Self>) {
        self.tasks.branch = None;
        let (Some(scope), Some((folder, root))) = (self.git_scope(), self.project_folder.clone())
        else {
            return;
        };
        let worktree = self.worktree.clone();
        let connection = self.session.connection.clone();
        let epoch = self.epoch;
        let key = (folder, worktree.clone());
        let request = net::spawn(cx, async move {
            let query = if worktree.is_some() {
                GitQuery::Worktrees
            } else {
                GitQuery::Context
            };
            let result = connection
                .git_query(GitQueryRequest {
                    scope,
                    query,
                    expected_state: None,
                })
                .await
                .map_err(|error| error.to_string())?;
            Ok::<_, String>(match (result, worktree) {
                (GitQueryResult::Context(context), None) => match context.head {
                    GitHeadState::Attached { reference, .. }
                    | GitHeadState::Unborn { reference } => Some(branch_name(&reference)),
                    GitHeadState::Detached { object_id } => Some(format!(
                        "detached {}",
                        object_id.get(..7).unwrap_or(&object_id)
                    )),
                    GitHeadState::Unavailable => None,
                },
                (
                    GitQueryResult::Worktrees {
                        worktrees: trees, ..
                    },
                    Some(path),
                ) => {
                    let full = format!("{}/{path}", root.trim_end_matches('/'));
                    trees
                        .into_iter()
                        .find(|tree| tree.path == full)
                        .map(|tree| {
                            tree.branch.map_or_else(
                                || "Detached".to_owned(),
                                |branch| branch_name(&branch),
                            )
                        })
                }
                _ => None,
            })
        });
        self.tasks.branch = Some(cx.spawn(async move |this, cx| {
            let result = request.await;
            this.update(cx, |chat, cx| {
                if chat.epoch != epoch
                    || chat.project_folder.as_ref().map(|(folder, _)| folder) != Some(&key.0)
                    || chat.worktree != key.1
                {
                    return;
                }
                // A failed read leaves the branch unknown; a saved worktree still shows.
                chat.branch = result.ok().flatten().map(|branch| (key, branch));
                chat.sync_composer(cx);
            })
            .ok();
        }));
    }

    /// The branch the strip may name now: only one read for this folder and worktree.
    pub(super) fn known_branch(&self) -> Option<String> {
        let ((folder, worktree), branch) = self.branch.as_ref()?;
        (self.project_folder.as_ref().map(|(id, _)| id) == Some(folder)
            && *worktree == self.worktree)
            .then(|| branch.clone())
    }

    fn worktree_creation_key(&self) -> Option<CreationKey> {
        let chat_id = self.chat_id.filter(|id| Some(*id) != self.draft_chat_id);
        Some((chat_id, self.project_folder.as_ref()?.0.clone()))
    }

    pub(super) fn creating_worktree(&self) -> bool {
        self.worktree_creation_key()
            .is_some_and(|key| self.creating_worktrees.contains_key(&key))
    }

    pub(super) fn cancel_worktree_selection(&mut self) {
        if let Some(select) = self
            .worktree_creation_key()
            .and_then(|key| self.creating_worktrees.get_mut(&key))
        {
            *select = false;
        }
    }

    /// Add a worktree from the project's HEAD and select it if still requested.
    pub(super) fn new_worktree(&mut self, branch: String, cx: &mut Context<Self>) {
        let (Some(key), Some(folder)) = (self.worktree_creation_key(), self.project_folder.clone())
        else {
            return;
        };
        if self.creating_worktrees.contains_key(&key) || self.project_changing() {
            return;
        }
        let session = self.session.clone();
        let epoch = self.epoch;
        let directory = folder.0.clone();
        self.creating_worktrees.insert(key.clone(), true);
        self.sync_composer(cx);
        let request = net::spawn(cx, async move {
            let status = session
                .connection
                .auth_status()
                .await
                .map_err(|error| error.to_string())?;
            if status.runtime_id != session.runtime_id {
                return Err(ClientError::StaleContext.to_string());
            }
            if !status.authenticated {
                return Err(ClientError::Unauthorized.to_string());
            }
            let principal_id = status
                .principal_id
                .filter(|id| !id.is_empty() && id.len() <= 256)
                .ok_or_else(|| ClientError::Unauthorized.to_string())?;
            let client = ClientSession::new(
                session.connection,
                ResourceContext {
                    runtime_id: session.runtime_id,
                    principal_id,
                    project_directory_id: Some(directory),
                },
            );
            let branch = create_worktree(&client, branch).await?;
            Ok::<_, String>((client, branch))
        });
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok((client, branch)) => {
                    let mut delay = Duration::from_secs(1);
                    let mut retries = 0;
                    loop {
                        let client = client.clone();
                        let Ok(Some(read)) = this.update(cx, |chat, cx| {
                            if !chat.worktree_creation_current(epoch, &key, &folder)
                                || (retries > 0 && chat.creating_worktrees.get(&key) != Some(&true))
                            {
                                return None;
                            }
                            Some(net::spawn(cx, async move {
                                read_worktree_inventory(&client).await
                            }))
                        }) else {
                            break None;
                        };
                        match read.await {
                            Ok(trees) => break Some(Ok((branch, trees))),
                            Err(ClientError::Offline)
                            | Err(ClientError::Rejected(408 | 425 | 429 | 500..=599))
                            | Err(ClientError::Refused {
                                status: 408 | 425 | 429 | 500..=599,
                                ..
                            }) if retries < INVENTORY_RETRIES => {
                                // Creation already succeeded. Only retry the inventory read.
                                retries += 1;
                                cx.background_executor().timer(delay).await;
                                delay *= 2;
                            }
                            Err(_) => {
                                break Some(Err(
                                    "Created the worktree but couldn't list it.".into()
                                ));
                            }
                        }
                    }
                }
                Err(message) => Some(Err(message)),
            };
            this.update(cx, |chat, cx| {
                chat.on_worktree_created(epoch, key, folder, result, cx)
            })
            .ok();
        })
        .detach();
    }

    fn worktree_creation_current(
        &self,
        epoch: u64,
        key: &CreationKey,
        folder: &(String, String),
    ) -> bool {
        self.epoch == epoch
            && self.project_folder.as_ref() == Some(folder)
            && !self.project_changing()
            && self.worktree_creation_key().as_ref() == Some(key)
    }

    fn on_worktree_created(
        &mut self,
        epoch: u64,
        key: CreationKey,
        folder: (String, String),
        result: Option<Result<(String, Vec<GitWorktree>), String>>,
        cx: &mut Context<Self>,
    ) {
        let select = self.creating_worktrees.remove(&key).unwrap_or(false);
        if !self.worktree_creation_current(epoch, &key, &folder) {
            if self.worktree_creation_key().as_ref() == Some(&key) {
                self.sync_composer(cx);
            }
            return;
        }
        match result {
            Some(Ok((branch, trees))) => {
                self.tasks.worktrees = None;
                self.worktrees = Some(worktree_choices(&trees, &folder.1));
                if select {
                    let mut paths = trees
                        .iter()
                        .filter(|tree| tree.branch.as_deref() == Some(branch.as_str()))
                        .filter_map(|tree| relative_worktree(tree, &folder.1));
                    match (paths.next(), paths.next()) {
                        (Some(path), None) => {
                            self.worktree = Some(path.to_owned());
                            self.load_branch(cx);
                        }
                        _ => crate::toast::show("Couldn't find the new worktree.", cx),
                    }
                }
            }
            Some(Err(message)) if select => crate::toast::show(message, cx),
            _ => {}
        }
        self.sync_composer(cx);
    }
}

async fn create_worktree(
    client: &ClientSession<NativeConnection>,
    branch: String,
) -> Result<String, String> {
    let selection = GitSelection::new(None);
    let context = client
        .query_git(&selection, GitQuery::Context, None)
        .await
        .into_current(client, &selection)
        .map_err(|error| error.to_string())?;
    let GitQueryResult::Context(context) = context else {
        return Err("Couldn't read the project's Git state.".into());
    };
    let commit = match context.head {
        GitHeadState::Attached { object_id, .. } | GitHeadState::Detached { object_id } => {
            object_id
        }
        _ => return Err("The project has no commit to start a worktree from.".into()),
    };
    let preview = client
        .preview_git(
            &selection,
            GitOperation::AddWorktree {
                branch: branch.clone(),
                commit,
            },
        )
        .await
        .into_current(client, &selection)
        .map_err(|error| error.to_string())?;
    let applied = client
        .apply_git(&selection, preview, false)
        .await
        .into_current(client, &selection)
        .map_err(|error| error.to_string())?;
    match applied {
        GitApplyResult::Applied { .. } => {}
        GitApplyResult::Recorded { operation } => {
            if operation.state != GitOperationState::Succeeded {
                return Err(operation.message);
            }
        }
        GitApplyResult::Uncertain { message } => return Err(message),
    }
    Ok(branch)
}

async fn read_worktree_inventory(
    client: &ClientSession<NativeConnection>,
) -> Result<Vec<GitWorktree>, ClientError> {
    let selection = GitSelection::new(None);
    match client
        .query_git(&selection, GitQuery::Worktrees, None)
        .await
        .into_current(client, &selection)?
    {
        GitQueryResult::Worktrees {
            worktrees: trees, ..
        } => Ok(trees),
        _ => Err(ClientError::InvalidResponse),
    }
}

fn relative_worktree<'a>(tree: &'a GitWorktree, root: &str) -> Option<&'a str> {
    if tree.main {
        return None;
    }
    let path = tree
        .path
        .strip_prefix(root.trim_end_matches('/'))?
        .strip_prefix('/')?;
    (!path.contains('\\')
        && !path.chars().any(char::is_control)
        && path.split('/').all(|part| !matches!(part, "" | "." | "..")))
    .then_some(path)
}

/// The main checkout and the linked worktrees inside the project, each with its changed count.
fn worktree_choices(trees: &[GitWorktree], root: &str) -> Vec<WorktreeChoice> {
    trees
        .iter()
        .filter_map(|tree| {
            let id = if tree.main {
                String::new()
            } else {
                relative_worktree(tree, root)?.to_owned()
            };
            Some(WorktreeChoice {
                id,
                label: tree
                    .branch
                    .as_deref()
                    .map_or_else(|| "Detached".into(), branch_name),
                changed: tree.changed_files,
                main: tree.main,
            })
        })
        .collect()
}

/// A branch reference without its `refs/heads/` prefix.
fn branch_name(reference: &str) -> String {
    reference
        .strip_prefix("refs/heads/")
        .unwrap_or(reference)
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{AppContext, TestAppContext};

    #[test]
    fn the_picker_lists_the_main_checkout_and_inside_worktrees_with_their_counts() {
        let tree = |path: &str, main: bool, changed| GitWorktree {
            changed_files: changed,
            path: path.into(),
            branch: Some(if main { "main" } else { "topic" }.into()),
            main,
        };
        let choices = worktree_choices(
            &[
                tree("/project", true, Some(2)),
                tree("/project/.kanto/worktrees/topic", false, Some(0)),
                tree("/elsewhere", false, Some(5)),
            ],
            "/project",
        );
        assert_eq!(
            choices,
            vec![
                WorktreeChoice {
                    id: String::new(),
                    label: "main".into(),
                    changed: Some(2),
                    main: true,
                },
                WorktreeChoice {
                    id: ".kanto/worktrees/topic".into(),
                    label: "topic".into(),
                    changed: Some(0),
                    main: false,
                },
            ]
        );
    }

    #[gpui::test]
    fn worktree_creation_keeps_a_newer_checkout(cx: &mut TestAppContext) {
        static RUNTIME: std::sync::LazyLock<tokio::runtime::Runtime> =
            std::sync::LazyLock::new(|| tokio::runtime::Runtime::new().unwrap());
        cx.update(|cx| cx.set_global(net::Runtime(RUNTIME.handle().clone())));
        let chat = cx.new(|cx| ChatView::new(super::super::tests::session(), cx));
        chat.update(cx, |chat, cx| {
            let folder = ("project".to_owned(), "/project".to_owned());
            chat.project_folder = Some(folder.clone());
            chat.worktree = Some("another-checkout".into());
            let key = chat.worktree_creation_key().unwrap();
            chat.creating_worktrees.insert(key.clone(), true);
            chat.cancel_worktree_selection();
            chat.on_worktree_created(
                chat.epoch,
                key,
                folder,
                Some(Ok((
                    "topic".into(),
                    vec![GitWorktree {
                        changed_files: None,
                        path: "/project/created-by-git".into(),
                        branch: Some("topic".into()),
                        main: false,
                    }],
                ))),
                cx,
            );
            assert_eq!(chat.worktree.as_deref(), Some("another-checkout"));
            assert_eq!(chat.worktrees.as_ref().unwrap()[0].id, "created-by-git");
            assert!(!chat.creating_worktree());

            let old_folder = chat.project_folder.clone().unwrap();
            let old_key = chat.worktree_creation_key().unwrap();
            chat.creating_worktrees.insert(old_key.clone(), true);
            chat.cancel_worktree_selection();
            chat.project_folder = Some(("other".into(), "/other".into()));
            assert!(!chat.creating_worktree());
            let new_key = chat.worktree_creation_key().unwrap();
            chat.creating_worktrees.insert(new_key.clone(), true);

            chat.on_worktree_created(chat.epoch, old_key.clone(), old_folder, None, cx);
            assert!(!chat.creating_worktrees.contains_key(&old_key));
            assert_eq!(chat.creating_worktrees.get(&new_key), Some(&true));

            let epoch = chat.epoch;
            chat.adopt_created_chat(42, "Files".into(), epoch, true, cx);
            assert_eq!(chat.chat_id, Some(42));
            assert!(chat.creating_worktree());
            let folder = chat.project_folder.clone().unwrap();
            chat.on_worktree_created(
                epoch,
                new_key,
                folder,
                Some(Ok((
                    "topic".into(),
                    vec![
                        GitWorktree {
                            changed_files: None,
                            path: "/other".into(),
                            branch: Some("main".into()),
                            main: true,
                        },
                        GitWorktree {
                            changed_files: None,
                            path: "/other/created-by-git".into(),
                            branch: Some("topic".into()),
                            main: false,
                        },
                    ],
                ))),
                cx,
            );
            assert_eq!(chat.worktree.as_deref(), Some("created-by-git"));
            assert!(!chat.creating_worktree());
        });
    }
}
