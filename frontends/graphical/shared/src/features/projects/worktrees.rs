//! The composer's branch chip: Agent picks, the checkouts, and the branches no
//! checkout has out, which switch the main checkout (stashing first if asked).
use crate::features::{
    conversations::composer::{RuntimePicker, RuntimePickerOption},
    draft::Edit,
    provider_catalog::state::RuntimePickerView,
    run_view::{self, Source},
    session::Endpoint,
};
use crate::models::AppState;
use crate::primitives::controls::{Button, Div, Input};
use dioxus::prelude::*;
use kanto_client::{
    connection::{ClientError, ClientSession, ResourceContext},
    projects::git::GitSelection,
};
use kanto_contracts::{
    conversations::sessions::ChatRuntimeSelection,
    projects::{
        editor::FileTarget,
        git::{
            context::{GitAvailability, GitCapability, GitHeadState},
            GitApplyResult, GitOperation, GitOperationState, GitQuery, GitQueryResult,
            SWITCH_MISMATCH, WORKTREE_IGNORE_WARNING,
        },
    },
};

/// A worktree the chat can work in, as a path inside the project.
#[derive(Clone, PartialEq)]
struct Worktree {
    path: String,
    branch: Option<String>,
    /// Files changed in it; None when the count couldn't be read.
    changed: Option<u32>,
}

/// A local branch no checkout has out.
#[derive(Clone, PartialEq)]
struct Branch {
    name: String,
    object_id: String,
    upstream: bool,
}

/// What the picker lists for the project.
#[derive(Clone, PartialEq, Default)]
struct Listing {
    main_branch: Option<String>,
    main_changed: Option<u32>,
    trees: Vec<Worktree>,
    /// Empty when the machine can't switch branches here.
    branches: Vec<Branch>,
}

/// Option values that are not worktree paths; paths never hold a NUL.
const MAIN: &str = "\0main";
const BRANCH: &str = "\0branch:";

/// Starts a different chat or project on Main checkout. The returned edit is
/// used to restore the saved choice only if it hasn't been replaced.
pub(crate) fn follow_chat(
    mut app: Signal<AppState>,
    chat: usize,
    project: Option<String>,
) -> Option<Edit> {
    let key = (chat, project);
    let state = app.peek();
    if state.chat.worktree_for.as_ref() == Some(&key) {
        return state
            .chat
            .worktree_restore_pending
            .then(|| state.chat.worktree_edit.clone());
    }
    drop(state);
    let edit = Edit::default();
    app.with_mut(|state| {
        state.chat.worktree = None;
        state.chat.worktree_for = Some(key);
        state.chat.worktree_edit = edit.clone();
        state.chat.worktree_restore_pending = chat != 0;
    });
    Some(edit)
}

/// Shows the worktree the chat last sent with.
pub(crate) fn restore(source: &Source, edit: &Edit, saved: Option<&ChatRuntimeSelection>) {
    if !source.current() || saved.is_some_and(|saved| saved.chat_id != source.chat_id) {
        return;
    }
    let mut app = source.app;
    let state = app.peek();
    if !state.chat.worktree_restore_pending
        || state.chat.worktree_edit != *edit
        || !state
            .chat
            .worktree_for
            .as_ref()
            .is_some_and(|(chat, project)| {
                *chat == source.chat_id as usize
                    && project.as_deref() == source.project_directory_id()
            })
    {
        return;
    }
    let worktree = saved.and_then(|saved| saved.worktree.clone());
    drop(state);
    select(app, worktree);
}

fn select(mut app: Signal<AppState>, path: Option<String>) {
    app.with_mut(|state| {
        state.chat.worktree = path;
        state.chat.worktree_for =
            Some((state.chat.selected_chat, state.projects.selected_id.clone()));
        state.chat.worktree_edit = Edit::default();
        state.chat.worktree_restore_pending = false;
    });
}

#[derive(Clone, PartialEq)]
struct PickerView {
    owner: crate::features::session::OwnerIdentity,
    account: Edit,
    runtime: Edit,
    chat: usize,
    chat_epoch: u64,
    project: String,
    root: String,
}

impl PickerView {
    fn capture(state: &AppState) -> Option<Self> {
        let project = state.projects.selected_id.clone()?;
        let directory = state.projects.registered.iter().find(|d| d.id == project)?;
        Some(Self {
            owner: state.auth.owner_identity()?,
            account: state.auth.selection_epoch.clone(),
            runtime: state.runtime.selection_epoch.clone(),
            chat: state.chat.selected_chat,
            chat_epoch: state.chat.attachment_epoch,
            project,
            root: directory.path.trim_end_matches('/').to_owned(),
        })
    }

    fn current(&self, app: Signal<AppState>) -> bool {
        app.try_peek().is_ok_and(|state| {
            !state.chat.loading_chat
                && state.projects.pending.is_none()
                && Self::capture(&state).as_ref() == Some(self)
        })
    }
}

fn client(source: &Source) -> Result<ClientSession<Endpoint>, ClientError> {
    let owner = source.identity().ok_or(ClientError::Unauthorized)?;
    Ok(ClientSession::new(
        source.endpoint()?.clone(),
        ResourceContext {
            runtime_id: owner.runtime_id.clone(),
            principal_id: owner.principal_id.clone(),
            project_directory_id: source.project_directory_id().map(str::to_owned),
        },
    ))
}

/// One project-level Git read, checked against the picker's view on both sides.
async fn read(
    source: &Source,
    view: &PickerView,
    query: GitQuery,
) -> Result<GitQueryResult, ClientError> {
    source.revalidate().await?;
    if !view.current(source.app) {
        return Err(ClientError::StaleContext);
    }
    let client = client(source)?;
    let selection = GitSelection::new(None);
    let result = client
        .query_git(&selection, query, None)
        .await
        .into_current(&client, &selection)?;
    source.revalidate().await?;
    if !view.current(source.app) {
        return Err(ClientError::StaleContext);
    }
    Ok(result)
}

async fn checkouts(
    source: &Source,
    view: &PickerView,
) -> Result<Option<Vec<kanto_contracts::projects::git::GitWorktree>>, ClientError> {
    match read(source, view, GitQuery::Checkout).await? {
        GitQueryResult::Checkout { checkouts, .. } => Ok(Some(checkouts)),
        GitQueryResult::NoRepository { .. } => Ok(None),
        _ => Err(ClientError::InvalidResponse),
    }
}

/// The checkouts inside the project folder, and the local branches none of
/// them has out when the machine can switch branches here.
async fn load(source: &Source, view: &PickerView) -> Result<Listing, ClientError> {
    let Some(checkouts) = checkouts(source, view).await? else {
        return Ok(Listing::default());
    };
    let prefix = format!("{}/", view.root);
    // The counts come from the worktree list; without them rows just show the branch.
    let counts = match read(source, view, GitQuery::Worktrees).await {
        Ok(GitQueryResult::Worktrees { worktrees, .. }) => worktrees,
        Err(ClientError::StaleContext) => return Err(ClientError::StaleContext),
        _ => Vec::new(),
    };
    let changed = |path: &str| {
        counts
            .iter()
            .find(|tree| tree.path == path)
            .and_then(|tree| tree.changed_files)
    };
    let main_branch = checkouts
        .iter()
        .find(|tree| tree.main)
        .and_then(|tree| tree.branch.clone());
    let main_changed = checkouts
        .iter()
        .find(|tree| tree.main)
        .and_then(|tree| changed(&tree.path));
    let taken = checkouts
        .iter()
        .filter_map(|tree| tree.branch.clone())
        .collect::<Vec<_>>();
    let trees = checkouts
        .into_iter()
        .filter(|tree| !tree.main)
        .filter_map(|tree| {
            let target = FileTarget {
                project_directory_id: view.project.clone(),
                path: tree.path.strip_prefix(&prefix)?.to_owned(),
            };
            target.valid().then(|| Worktree {
                changed: changed(&tree.path),
                path: target.path,
                branch: tree.branch,
            })
        })
        .collect();
    let switchable = match read(source, view, GitQuery::Context).await? {
        GitQueryResult::Context(context) => context.capabilities.iter().any(|entry| {
            entry.capability == GitCapability::StandaloneMutations
                && matches!(entry.availability, GitAvailability::Available { .. })
        }),
        GitQueryResult::NoRepository { .. } => false,
        _ => return Err(ClientError::InvalidResponse),
    };
    let branches = if switchable {
        match read(source, view, GitQuery::Refs).await? {
            GitQueryResult::Refs(refs) => free_branches(refs.refs, &taken),
            GitQueryResult::NoRepository { .. } => Vec::new(),
            _ => return Err(ClientError::InvalidResponse),
        }
    } else {
        Vec::new()
    };
    Ok(Listing {
        main_branch,
        main_changed,
        trees,
        branches,
    })
}

/// A checkout's line under its name: "main · 3 changed", "main · clean", or
/// just the branch when the count couldn't be read.
fn tree_detail(branch: String, changed: Option<u32>) -> String {
    match changed {
        Some(0) => format!("{branch} · clean"),
        Some(count) => format!("{branch} · {count} changed"),
        None => branch,
    }
}

/// Local branches that no checkout has out.
fn free_branches(
    refs: Vec<kanto_contracts::projects::git::GitRef>,
    taken: &[String],
) -> Vec<Branch> {
    refs.into_iter()
        .filter_map(|reference| {
            let name = reference.name.strip_prefix("refs/heads/")?.to_owned();
            (!taken.contains(&name)).then(|| Branch {
                name,
                object_id: reference.object_id,
                upstream: reference.upstream.is_some(),
            })
        })
        .collect()
}

/// Switches the main checkout to a branch, stashing its changes first when
/// asked. An unconfirmed switch is reported, never replayed.
async fn switch(
    source: &Source,
    view: &PickerView,
    branch: Branch,
    stash: bool,
) -> Result<Option<String>, String> {
    let check = || async {
        source
            .revalidate()
            .await
            .map_err(|error| error.to_string())?;
        if view.current(source.app) {
            Ok(())
        } else {
            Err(ClientError::StaleContext.to_string())
        }
    };
    check().await?;
    let client = client(source).map_err(|error| error.to_string())?;
    let selection = GitSelection::new(None);
    let operation = if stash {
        GitOperation::SwitchBranchWithStash {
            branch: branch.name,
            object_id: branch.object_id,
        }
    } else {
        GitOperation::SwitchBranch {
            branch: branch.name,
            object_id: branch.object_id,
        }
    };
    let preview = client
        .preview_git(&selection, operation)
        .await
        .into_current(&client, &selection)
        .map_err(|error| error.to_string())?;
    check().await?;
    match client
        .apply_git(&selection, preview, false)
        .await
        .into_current(&client, &selection)
    {
        Ok(GitApplyResult::Applied { .. }) => Ok(None),
        Ok(GitApplyResult::Recorded { operation })
            if operation.state == GitOperationState::Succeeded =>
        {
            Ok((operation.message == SWITCH_MISMATCH).then_some(operation.message))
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
        _ => Err("Couldn't confirm the switch. Check the branch before trying again.".into()),
    }
}

/// No repository is distinct from a known repository without a branch name.
async fn head(
    client: &ClientSession<Endpoint>,
    selection: &GitSelection,
) -> Result<Option<GitHeadState>, ClientError> {
    let result = client
        .query_git(selection, GitQuery::Context, None)
        .await
        .into_current(client, selection)?;
    match result {
        GitQueryResult::Context(context) => Ok(Some(context.head)),
        GitQueryResult::NoRepository { .. } => Ok(None),
        _ => Err(ClientError::InvalidResponse),
    }
}

async fn branch(
    source: &Source,
    view: &PickerView,
    worktree: Option<&str>,
) -> Result<Option<String>, ClientError> {
    let Some(trees) = checkouts(source, view).await? else {
        return Ok(None);
    };
    let selected_path = worktree.map(|path| format!("{}/{path}", view.root));
    let tree = trees.into_iter().find(|tree| match &selected_path {
        Some(path) => !tree.main && tree.path == *path,
        None => tree.main,
    });
    Ok(Some(match tree {
        Some(tree) => tree.branch.unwrap_or_else(|| {
            if worktree.is_some() {
                "Detached".into()
            } else {
                "Main checkout".into()
            }
        }),
        None => "Worktree unavailable".into(),
    }))
}

fn choice_current(source: &Source, view: &PickerView, choice: &Edit) -> bool {
    source.current() && view.current(source.app) && source.app.peek().chat.worktree_edit == *choice
}

/// Adds a worktree on a new branch from the originating project's HEAD.
async fn create(
    source: &Source,
    view: &PickerView,
    choice: &Edit,
    branch: String,
) -> Result<(String, Option<String>), String> {
    let check = || async {
        source
            .revalidate()
            .await
            .map_err(|error| error.to_string())?;
        if choice_current(source, view, choice) {
            Ok(())
        } else {
            Err(ClientError::StaleContext.to_string())
        }
    };
    check().await?;
    let client = client(source).map_err(|error| error.to_string())?;
    let selection = GitSelection::new(None);
    let commit = match head(&client, &selection)
        .await
        .map_err(|error| error.to_string())?
    {
        Some(GitHeadState::Attached { object_id, .. } | GitHeadState::Detached { object_id }) => {
            object_id
        }
        _ => return Err("The project has no commit to start a worktree from.".into()),
    };
    check().await?;
    let preview = client
        .preview_git(
            &selection,
            GitOperation::AddWorktree {
                branch: branch.clone(),
                commit,
            },
        )
        .await
        .into_current(&client, &selection)
        .map_err(|error| error.to_string())?;
    check().await?;
    let result = client
        .apply_git(&selection, preview, false)
        .await
        .into_current(&client, &selection)
        .map_err(|error| error.to_string())?;
    let warning = match result {
        GitApplyResult::Applied { .. } => None,
        GitApplyResult::Recorded { operation }
            if operation.state == GitOperationState::Succeeded =>
        {
            (operation.message == WORKTREE_IGNORE_WARNING).then_some(operation.message)
        }
        GitApplyResult::Recorded { operation } => return Err(operation.message),
        GitApplyResult::Uncertain { message } => return Err(message),
    };
    check().await?;
    Ok((
        format!(".kanto/worktrees/{}", branch.replace('/', "-")),
        warning,
    ))
}

fn label(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_owned()
}

#[component]
pub(crate) fn WorktreePicker(app: Signal<AppState>) -> Element {
    let mut open = use_signal(|| None::<PickerView>);
    let mut listing = use_signal(|| None::<(PickerView, Result<Listing, ClientError>)>);
    let mut name = use_signal(String::new);
    let mut busy = use_signal(|| false);
    let mut stash = use_signal(|| true);
    let mut switched = use_signal(|| 0u32);
    let state = app.read();
    let view = PickerView::capture(&state);
    let selected = state.chat.worktree.clone();
    let running = state.chat.pending_run_chat_id.is_some()
        || state.chat.loading_chat
        || state.projects.pending.is_some();
    drop(state);
    // Reload after each run: it may have switched branches. Keep the last
    // answer visible while the run is active, only for this chat and checkout.
    let switches = switched();
    let head_branch = use_resource(use_reactive!(
        |view, selected, running, switches| async move {
            let _ = switches;
            let view = view.filter(|_| !running)?;
            let source = run_view::capture(app);
            let found = branch(&source, &view, selected.as_deref()).await;
            (source.current() && view.current(app)).then_some((view, selected, found))
        }
    ));
    let mut shown = use_signal(|| {
        None::<(
            PickerView,
            Option<String>,
            Result<Option<String>, ClientError>,
        )>
    });
    use_effect(move || {
        if let Some(Some(next)) = head_branch() {
            if shown.peek().as_ref() != Some(&next) {
                shown.set(Some(next));
            }
        }
    });
    let Some(view) = view else {
        return rsx! {};
    };
    let current =
        match shown().filter(|(owner, worktree, _)| owner == &view && *worktree == selected) {
            Some((_, _, Ok(Some(branch)))) => branch,
            Some((_, _, Err(_))) => "Branch".into(),
            _ => return rsx! {},
        };
    let listed = listing().filter(|(owner, _)| owner == &view);
    let worktree = |value: String, label: String, detail: String| RuntimePickerOption {
        provider_id: None,
        value,
        label,
        detail,
        notice: None,
        group: Some("Worktrees"),
    };
    // Nothing pinned: the agent starts on the current branch and makes its
    // own worktree if it wants one. Main checkout pins the same folder.
    let mut options = vec![
        worktree(
            String::new(),
            "Agent picks".into(),
            "Starts on the current branch".into(),
        ),
        worktree(
            MAIN.into(),
            "Main checkout".into(),
            listed
                .as_ref()
                .and_then(|(_, list)| list.as_ref().ok())
                .map_or_else(
                    || "Project folder".into(),
                    |list| {
                        list.main_branch.clone().map_or_else(
                            || "Project folder".into(),
                            |branch| tree_detail(branch, list.main_changed),
                        )
                    },
                ),
        ),
    ];
    if let Some((_, Ok(list))) = &listed {
        options.extend(list.trees.iter().map(|tree| {
            worktree(
                tree.path.clone(),
                label(&tree.path),
                tree_detail(
                    tree.branch.clone().unwrap_or_else(|| "Detached".into()),
                    tree.changed,
                ),
            )
        }));
    }
    if let Some(path) = selected
        .as_ref()
        .filter(|path| !options.iter().any(|option| &option.value == *path))
    {
        options.push(worktree(path.clone(), label(path), String::new()));
    }
    if let Some((_, Ok(list))) = &listed {
        options.extend(list.branches.iter().map(|branch| RuntimePickerOption {
            provider_id: None,
            value: format!("{BRANCH}{}", branch.name),
            label: branch.name.clone(),
            detail: if branch.upstream {
                "origin".into()
            } else {
                String::new()
            },
            notice: None,
            group: Some("Branches"),
        }));
    }
    let visible = open().as_ref() == Some(&view);
    let note = selected.is_some().then(|| "· own worktree".to_owned());
    let create_view = view.clone();
    let mut submit = move || {
        let branch = name.peek().trim().to_owned();
        if branch.is_empty() || *busy.peek() || !create_view.current(app) {
            return;
        }
        let source = run_view::capture(app);
        let choice = app.peek().chat.worktree_edit.clone();
        let view = create_view.clone();
        busy.set(true);
        spawn(async move {
            let result = create(&source, &view, &choice, branch).await;
            if choice_current(&source, &view, &choice) {
                match result {
                    Ok((path, warning)) => {
                        select(app, Some(path));
                        name.set(String::new());
                        open.set(None);
                        listing.set(None);
                        if let Some(warning) = warning {
                            crate::features::notice::show(app, warning);
                        }
                    }
                    Err(message) => crate::features::notice::show(app, message),
                }
            }
            busy.set(false);
        });
    };
    let toggle_view = view.clone();
    rsx! {
        RuntimePicker {
            kind: RuntimePickerView::Worktree, label: current, aria_label: "Choose branch and worktree",
            trigger_note: note,
            open: visible, disabled: running,
            options, selected_value: selected.unwrap_or_default(),
            on_toggle: move |_| {
                if !toggle_view.current(app) { return; }
                if open.peek().as_ref() == Some(&toggle_view) {
                    open.set(None);
                } else {
                    let source = run_view::capture(app);
                    let view = toggle_view.clone();
                    listing.set(None);
                    open.set(Some(view.clone()));
                    spawn(async move {
                        let result = load(&source, &view).await;
                        if source.current() && view.current(app) {
                            listing.set(Some((view, result)));
                        }
                    });
                }
            },
            on_close: move |_| open.set(None),
            on_select: move |path: String| {
                if !view.current(app)
                    || !run_view::capture(app).current()
                    || open.peek().as_ref() != Some(&view)
                {
                    return;
                }
                if let Some(name) = path.strip_prefix(BRANCH) {
                    let found = listing.peek().as_ref().and_then(|(owner, list)| {
                        (owner == &view).then_some(())?;
                        list.as_ref().ok()?.branches.iter().find(|branch| branch.name == name).cloned()
                    });
                    let Some(branch) = found.filter(|_| !*busy.peek()) else { return; };
                    let source = run_view::capture(app);
                    let view = view.clone();
                    let stash = *stash.peek();
                    busy.set(true);
                    spawn(async move {
                        let result = switch(&source, &view, branch, stash).await;
                        busy.set(false);
                        if !source.current() || !view.current(app) {
                            return;
                        }
                        match result {
                            Ok(notice) => {
                                // Show the new branch on the chip and in the list.
                                select(app, None);
                                switched += 1;
                                open.set(None);
                                listing.set(None);
                                if let Some(notice) = notice {
                                    crate::features::notice::show(app, notice);
                                }
                            }
                            Err(message) => crate::features::notice::show(app, message),
                        }
                    });
                    return;
                }
                let path = if path == MAIN { String::new() } else { path };
                if path.is_empty() || listing.peek().as_ref().is_some_and(|(owner, list)| {
                    owner == &view && list.as_ref().is_ok_and(|list| list.trees.iter().any(|tree| tree.path == path))
                }) {
                    select(app, (!path.is_empty()).then_some(path));
                    open.set(None);
                }
            },
            selection_disabled: busy(),
            footer: rsx! {
                Div { class: "composer-worktree-stash flex items-center justify-between gap-3 border-t border-kanto-border px-2 py-1.5 text-[13px]",
                    span { "Stash changes when switching" }
                    crate::features::settings::kit::SkSwitch { label: "Stash changes when switching", value: stash(), disabled: busy(),
                        on_change: move |on: bool| stash.set(on) }
                }
                Div { class: "composer-worktree-new border-t border-kanto-border px-1 pt-1.5",
                    form {
                        class: "flex items-center gap-2",
                        onsubmit: move |event: FormEvent| { event.prevent_default(); submit(); },
                        Input {
                            class: "kanto-field min-w-0 flex-1",
                            aria_label: "New worktree branch", placeholder: "New branch name",
                            value: "{name}", disabled: busy(),
                            oninput: move |event: FormEvent| name.set(event.value()),
                        }
                        Button { r#type: "submit", class: "kanto-button", disabled: busy() || name().trim().is_empty(), "New worktree" }
                    }
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::projects::git::GitRef;

    #[test]
    fn a_checkout_says_how_many_files_changed_when_known() {
        assert_eq!(tree_detail("main".into(), Some(3)), "main · 3 changed");
        assert_eq!(tree_detail("main".into(), Some(0)), "main · clean");
        assert_eq!(tree_detail("main".into(), None), "main");
    }

    #[test]
    fn only_local_branches_no_checkout_has_out_are_listed() {
        let reference = |name: &str, upstream: bool| GitRef {
            name: name.into(),
            object_id: format!("{name}-tip"),
            peeled_object_id: None,
            upstream: upstream.then(|| "refs/remotes/origin/x".into()),
        };
        let branches = free_branches(
            vec![
                reference("refs/heads/main", true),
                reference("refs/heads/topic", true),
                reference("refs/heads/fix/a", false),
                reference("refs/remotes/origin/main", false),
                reference("refs/tags/v1", false),
            ],
            &["main".to_owned(), "fix/a".to_owned()],
        );
        assert!(
            branches
                == vec![Branch {
                    name: "topic".into(),
                    object_id: "refs/heads/topic-tip".into(),
                    upstream: true
                }]
        );
    }
}
