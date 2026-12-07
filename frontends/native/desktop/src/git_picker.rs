//! Branches and worktrees for the editor's checkout.

use crate::{
    dropdown, icons, net,
    theme::{px, Theme, TEXT_SMALL},
};
use gpui::{div, prelude::*, ClickEvent, Context, EventEmitter, Task, Window};
use kanto_client::{
    connection::{ClientError, ClientSession, ResourceContext},
    identity::IdentityConnection,
    native::NativeConnection,
    projects::git::GitSelection,
};
use kanto_contracts::projects::git::{
    context::{GitAvailability, GitCapability, GitRepositoryContext, GitUnavailableReason},
    GitApplyResult, GitOperation, GitOperationState, GitOperationsQuery, GitOperationsResult,
    GitPreview, GitQuery, GitQueryResult, GitRef, GitRefs, GitScope, GitWorktree, SWITCH_MISMATCH,
};
use std::time::Duration;

/// The editor should reread HEAD after a confirmed or uncertain switch.
pub struct GitPickerEvent;

/// The local branches and the worktrees of one project's repository.
pub struct GitPicker {
    connection: NativeConnection,
    scope: GitScope,
    branches: Option<Vec<GitRef>>,
    current: Option<String>,
    worktrees: Option<Vec<GitWorktree>>,
    switching: Option<GitAvailability>,
    // Checkout warnings survive metadata refreshes.
    load_error: Option<String>,
    busy: bool,
    read: Option<Task<()>>,
    pending: Option<PendingSwitch>,
}

#[derive(Clone)]
struct PendingSwitch {
    principal_id: String,
    preview: GitPreview,
}

impl EventEmitter<GitPickerEvent> for GitPicker {}

impl GitPicker {
    pub fn new(connection: NativeConnection, scope: GitScope) -> Self {
        Self {
            connection,
            scope,
            branches: None,
            current: None,
            worktrees: None,
            switching: None,
            load_error: None,
            busy: false,
            read: None,
            pending: None,
        }
    }

    /// Reads the branch and worktree list, superseding any previous read.
    pub fn load(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let connection = self.connection.clone();
        let scope = self.scope.clone();
        let pending = self.pending.clone();
        self.read = Some(cx.spawn(async move |this, cx| {
            let mut first = true;
            let mut delay = Duration::from_secs(1);
            loop {
                let connection = connection.clone();
                let scope = scope.clone();
                let pending = pending.clone();
                let Ok(work) = cx.update(|cx| {
                    net::spawn(cx, async move {
                        let client = git_client(connection, &scope).await?;
                        let selection = GitSelection::new(scope.chat_id);
                        let outcome = match pending {
                            Some(pending) => find_switch(&client, &selection, &pending).await,
                            None => None,
                        };
                        let metadata = if first || outcome.is_some() {
                            let (refs, worktrees, context) = futures_util::join!(
                                client.query_git(&selection, GitQuery::Refs, None),
                                client.query_git(&selection, GitQuery::Worktrees, None),
                                client.query_git(&selection, GitQuery::Context, None),
                            );
                            Some((
                                refs.into_current(&client, &selection),
                                worktrees.into_current(&client, &selection),
                                context.into_current(&client, &selection),
                            ))
                        } else {
                            None
                        };
                        Ok::<_, ClientError>((metadata, outcome))
                    })
                }) else {
                    break;
                };
                let result = work.await;
                let retry = this.update(cx, |picker, cx| {
                    match result {
                        Ok((metadata, outcome)) => {
                            if let Some((refs, worktrees, context)) = metadata {
                                first = false;
                                picker.load_error = picker.show(refs, worktrees, context);
                            }
                            if let Some(message) = outcome {
                                picker.pending = None;
                                if let Some(message) = message {
                                    crate::toast::show(message, cx);
                                }
                                cx.emit(GitPickerEvent);
                            }
                        }
                        Err(error) => {
                            picker.switching = None;
                            picker.load_error = Some(error.to_string());
                        }
                    }
                    let retry = picker.pending.is_some();
                    if !retry {
                        picker.read = None;
                    }
                    cx.notify();
                    retry
                });
                if !retry.unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(delay).await;
                delay = (delay * 2).min(Duration::from_secs(30));
            }
        }));
        cx.notify();
    }

    fn show(
        &mut self,
        refs: Result<GitQueryResult, ClientError>,
        worktrees: Result<GitQueryResult, ClientError>,
        context: Result<GitQueryResult, ClientError>,
    ) -> Option<String> {
        let refs_error = match refs {
            Ok(GitQueryResult::Refs(refs)) => {
                self.show_refs(refs);
                None
            }
            Ok(_) => Some(ClientError::InvalidResponse),
            Err(error) => Some(error),
        };
        let worktrees_error = match worktrees {
            Ok(GitQueryResult::Worktrees {
                worktrees: worktrees,
                ..
            }) => {
                self.worktrees = Some(worktrees);
                None
            }
            Ok(_) => Some(ClientError::InvalidResponse),
            Err(error) => Some(error),
        };
        self.switching = None;
        let context_error = match context {
            Ok(GitQueryResult::Context(GitRepositoryContext { capabilities, .. })) => {
                if refs_error.is_none() {
                    self.switching = capabilities
                        .into_iter()
                        .find(|entry| entry.capability == GitCapability::StandaloneMutations)
                        .map(|entry| entry.availability);
                }
                None
            }
            Ok(_) => Some(ClientError::InvalidResponse),
            Err(error) => Some(error),
        };
        refs_error
            .or(worktrees_error)
            .or(context_error)
            .map(|error| error.to_string())
    }

    fn show_refs(&mut self, refs: GitRefs) {
        self.current = refs
            .head_ref
            .as_deref()
            .and_then(|name| name.strip_prefix("refs/heads/"))
            .map(str::to_owned);
        self.branches = Some(
            refs.refs
                .into_iter()
                .filter(|reference| reference.name.starts_with("refs/heads/"))
                .collect(),
        );
    }

    fn can_switch(&self) -> bool {
        !self.busy
            && self.read.is_none()
            && self.pending.is_none()
            && matches!(self.switching, Some(GitAvailability::Available { .. }))
    }

    /// Checks the branch out in the editor's folder without replaying an uncertain apply.
    fn checkout(&mut self, branch: String, object_id: String, cx: &mut Context<Self>) {
        if !self.can_switch() || self.current.as_deref() == Some(branch.as_str()) {
            return;
        }
        self.busy = true;
        cx.notify();
        let connection = self.connection.clone();
        let scope = self.scope.clone();
        let operation = GitOperation::SwitchBranch { branch, object_id };
        net::run(
            cx,
            async move {
                let client = git_client(connection, &scope)
                    .await
                    .map_err(|error| error.to_string())?;
                let selection = GitSelection::new(scope.chat_id);
                let preview = client
                    .preview_git(&selection, operation)
                    .await
                    .into_current(&client, &selection)
                    .map_err(|error| error.to_string())?;
                let result = client
                    .apply_git(&selection, preview.clone(), false)
                    .await
                    .into_current(&client, &selection);
                match result {
                    Ok(GitApplyResult::Applied { .. }) => Ok((None, None)),
                    Ok(GitApplyResult::Recorded { operation })
                        if operation.state == GitOperationState::Succeeded =>
                    {
                        Ok((None, switch_warning(operation.message)))
                    }
                    Ok(GitApplyResult::Recorded { operation })
                        if !matches!(
                            operation.state,
                            GitOperationState::EffectInFlight | GitOperationState::Unknown
                        ) =>
                    {
                        Err(operation.message)
                    }
                    Err(error) if error.definitely_rejected() => Err(error.to_string()),
                    other => {
                        let message = match other {
                            Ok(GitApplyResult::Recorded { operation }) => operation.message,
                            Ok(GitApplyResult::Uncertain { message }) => message,
                            _ => "Couldn't confirm the branch switch.".into(),
                        };
                        Ok((
                            Some(PendingSwitch {
                                principal_id: client.context().principal_id.clone(),
                                preview,
                            }),
                            Some(message),
                        ))
                    }
                }
            },
            |picker, result, cx| {
                picker.busy = false;
                match result {
                    Ok((pending, message)) => {
                        picker.pending = pending;
                        if let Some(message) = message {
                            crate::toast::show(message, cx);
                        }
                        cx.emit(GitPickerEvent);
                        picker.load(cx);
                    }
                    Err(message) => crate::toast::show(message, cx),
                }
                cx.notify();
            },
        );
    }
}

async fn git_client(
    connection: NativeConnection,
    scope: &GitScope,
) -> Result<ClientSession<NativeConnection>, ClientError> {
    let status = connection.auth_status().await?;
    if !status.authenticated {
        return Err(ClientError::Unauthorized);
    }
    if status.runtime_id != scope.runtime_id {
        return Err(ClientError::StaleContext);
    }
    let principal_id = status
        .principal_id
        .filter(|id| !id.is_empty())
        .ok_or(ClientError::InvalidResponse)?;
    Ok(ClientSession::new(
        connection,
        ResourceContext {
            runtime_id: scope.runtime_id.clone(),
            principal_id,
            project_directory_id: Some(scope.project_directory_id.clone()),
        },
    ))
}

/// None means the original request still needs checking. A known outcome can carry a refusal.
async fn find_switch(
    client: &ClientSession<NativeConnection>,
    selection: &GitSelection,
    pending: &PendingSwitch,
) -> Option<Option<String>> {
    if client.context().principal_id != pending.principal_id {
        return None;
    }
    let preview = &pending.preview;
    let result = client
        .query_git(
            selection,
            GitQuery::Operations(GitOperationsQuery::Get {
                request_id: preview.request_id.clone(),
            }),
            None,
        )
        .await
        .into_current(client, selection)
        .ok()?;
    let GitQueryResult::Operations(GitOperationsResult::Record { record, .. }) = result else {
        return None;
    };
    // The owned apply can still be in preflight when the first lookup comes back empty.
    let record = record?;
    if record.operation.as_ref() != Some(&preview.operation)
        || record.preview_fingerprint != preview.expected_state
    {
        return None;
    }
    match record.state {
        GitOperationState::EffectInFlight => None,
        GitOperationState::Succeeded => Some(switch_warning(record.message)),
        _ => Some(Some(record.message)),
    }
}

fn switch_warning(message: String) -> Option<String> {
    (message == SWITCH_MISMATCH).then_some(message)
}

impl Render for GitPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let mut list = div().flex_none().flex().flex_col();
        if let Some(worktrees) = &self.worktrees {
            list = list.child(dropdown::section("Worktrees", theme));
            for worktree in worktrees {
                let name = if worktree.main {
                    "Main checkout".to_owned()
                } else {
                    folder_name(&worktree.path).to_owned()
                };
                let branch = worktree.branch.as_deref();
                let here = branch.is_some() && branch == self.current.as_deref();
                let line = checkout_line(branch.unwrap_or("detached"), worktree.changed_files);
                list = list.child(
                    dropdown::item(theme)
                        .child(dropdown::row_icon(icons::FORK, theme))
                        .child(dropdown::label(name, Some(line.into()), theme))
                        .when(here, |row| row.child(dropdown::row_check(theme))),
                );
            }
        }
        match &self.branches {
            None => {}
            Some(branches) => {
                list = list.child(dropdown::section("Branches", theme));
                if branches.is_empty() {
                    list = list.child(
                        dropdown::item(theme)
                            .text_color(theme.muted)
                            .child("No local branches"),
                    );
                }
                for (index, reference) in branches.iter().enumerate() {
                    let name = local_branch_name(&reference.name).to_owned();
                    let current = self.current.as_deref() == Some(name.as_str());
                    let label = dropdown::label(name.clone(), None, theme);
                    if current || !self.can_switch() {
                        list = list.child(
                            dropdown::item(theme)
                                .child(dropdown::row_icon(icons::BRANCH, theme))
                                .child(label)
                                .when(current, |row| row.child(dropdown::row_check(theme))),
                        );
                    } else {
                        let branch = name;
                        let object_id = reference.object_id.clone();
                        list = list.child(
                            dropdown::row(("git-branch", index), theme)
                                .child(dropdown::row_icon(icons::BRANCH, theme))
                                .child(label)
                                .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    this.checkout(branch.clone(), object_id.clone(), cx);
                                })),
                        );
                    }
                }
            }
        }
        let remedy = match &self.switching {
            Some(GitAvailability::Unavailable { reason, .. }) => Some(match reason {
                GitUnavailableReason::RequiresSharedRepositoryLease => {
                    "Switching is off while this project has linked worktrees."
                }
                GitUnavailableReason::NoWorkingTree => "This repository has no checkout.",
                GitUnavailableReason::ActiveOperation => "Finish the current Git operation first.",
                GitUnavailableReason::UnsupportedGitVersion => "Update Git to switch branches.",
                _ => "This checkout is read-only.",
            }),
            _ => None,
        };
        let notes = [
            self.busy.then_some(("Switching branch…", theme.muted)),
            self.load_error
                .as_deref()
                .map(|message| (message, theme.danger)),
            remedy.map(|remedy| (remedy, theme.muted)),
        ];
        let mut notes = notes.into_iter().flatten().peekable();
        if notes.peek().is_some() {
            list = list.child(dropdown::separator(theme));
        }
        for (note, color) in notes {
            list = list.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(TEXT_SMALL))
                    .text_color(color)
                    .child(note.to_owned()),
            );
        }
        list
    }
}

/// A checkout's line in a picker: its branch, then how many files changed there, or clean.
/// An uncounted checkout shows the branch alone.
pub(crate) fn checkout_line(branch: &str, changed: Option<u32>) -> String {
    match changed {
        Some(0) => format!("{branch} · clean"),
        Some(count) => format!("{branch} · {count} changed"),
        None => branch.to_owned(),
    }
}

/// The last folder of a worktree's path, which names it in the list.
fn folder_name(path: &str) -> &str {
    // A POSIX path can contain literal backslashes, even when viewed on Windows.
    let is_separator = |ch| ch == '/' || (!path.starts_with('/') && ch == '\\');
    path.trim_end_matches(is_separator)
        .rsplit(is_separator)
        .next()
        .filter(|name| !name.is_empty())
        .unwrap_or(path)
}

fn local_branch_name(reference: &str) -> &str {
    reference.strip_prefix("refs/heads/").unwrap_or(reference)
}

#[cfg(test)]
mod tests {
    use super::{checkout_line, folder_name, local_branch_name};

    #[test]
    fn branch_names_strip_exactly_one_namespace() {
        assert_eq!(local_branch_name("refs/heads/topic"), "topic");
        assert_eq!(
            local_branch_name("refs/heads/refs/heads/topic"),
            "refs/heads/topic"
        );
    }

    #[test]
    fn a_checkout_says_how_many_files_changed_when_known() {
        assert_eq!(checkout_line("main", Some(3)), "main · 3 changed");
        assert_eq!(checkout_line("topic", Some(0)), "topic · clean");
        assert_eq!(checkout_line("topic", None), "topic");
    }

    #[test]
    fn a_worktree_is_named_by_its_last_folder() {
        assert_eq!(folder_name("/home/me/repo-topic"), "repo-topic");
        assert_eq!(folder_name("/home/me/repo-topic/"), "repo-topic");
        assert_eq!(folder_name(r"/home/me/repo\topic"), r"repo\topic");
        assert_eq!(folder_name(r"C:\work\repo"), "repo");
        assert_eq!(folder_name("/"), "/");
    }
}
