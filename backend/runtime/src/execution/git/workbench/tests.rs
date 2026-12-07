use super::*;

#[test]
fn parsers_preserve_empty_paths_stages_and_actual_parent_edges() {
    let a = "a".repeat(40);
    let b = "b".repeat(40);
    let c = "c".repeat(40);
    let tree = parse_tree(&format!("100644 blob {a}\tempty.txt\0")).unwrap();
    assert_eq!(tree[0].path, "empty.txt");
    let index = parse_index(&format!("100644 {a} 1\tx\0  ctime: 0:0\n  mtime: 0:0\n  dev: 0\tino: 0\n  uid: 0\tgid: 0\n  size: 0\tflags: 0\n")).unwrap();
    assert_eq!(index[0].stage, 1);
    let commit = parse_commit(&c, &format!("tree {a}\nparent {a}\nparent {b}\nauthor You <you@example.test> 123 +0000\ncommitter You <you@example.test> 123 +0000\n\nMerge\n\nExact body\n")).unwrap();
    assert_eq!(commit.parents, vec![a, b]);
    assert_eq!(commit.timestamp, 123);
    assert_eq!(commit.message, "Merge\n\nExact body\n");
}
#[test]
fn worktree_list_puts_the_main_worktree_first_and_keeps_detached_entries_branchless() {
    let output = concat!(
        "worktree /repo\0HEAD 1111111\0branch refs/heads/main\0\0",
        "worktree /repo/.worktree/topic\0HEAD 2222222\0detached\0\0",
        "worktree /repo/.worktree/feature\0HEAD 3333333\0branch refs/heads/refs/heads/feature/x\0\0",
        "worktree /repo/.worktree/tag\0HEAD 4444444\0branch refs/tags/topic\0\0",
    );
    assert_eq!(
        parse_worktrees(output).unwrap(),
        vec![
            GitWorktree {
                changed_files: None,
                path: "/repo".into(),
                branch: Some("main".into()),
                main: true,
            },
            GitWorktree {
                changed_files: None,
                path: "/repo/.worktree/topic".into(),
                branch: None,
                main: false,
            },
            GitWorktree {
                changed_files: None,
                path: "/repo/.worktree/feature".into(),
                branch: Some("refs/heads/feature/x".into()),
                main: false,
            },
            GitWorktree {
                changed_files: None,
                path: "/repo/.worktree/tag".into(),
                branch: None,
                main: false,
            },
        ]
    );
    assert!(parse_worktrees("branch refs/heads/main\0").is_err());
    let path = "/repo/é\"\\\nspace ";
    assert_eq!(
        parse_worktrees(&format!("worktree {path}\0detached\0\0")).unwrap()[0].path,
        path
    );
}

#[test]
fn index_parser_excludes_empty_and_nonempty_intent_to_add_files() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("empty"), "").unwrap();
    std::fs::write(repo.0.join("nonempty"), "saved only\n").unwrap();
    std::fs::write(repo.0.join("staged"), "staged\n").unwrap();
    repo.git(&["add", "-N", "empty", "nonempty"]);
    repo.git(&["add", "staged"]);
    let index = parse_index(&repo.git(&["ls-files", "--stage", "--debug", "-z"])).unwrap();
    assert_eq!(index.len(), 1);
    assert_eq!(index[0].path, "staged");
    let tree = repo.git(&["write-tree"]);
    assert_eq!(
        parse_tree(&repo.git(&["ls-tree", "-rz", tree.trim()])).unwrap(),
        index
    );
    repo.git(&["add", "empty", "nonempty"]);
    assert_eq!(
        parse_index(&repo.git(&["ls-files", "--stage", "--debug", "-z"]))
            .unwrap()
            .len(),
        3
    );
}

#[test]
fn arguments_config_and_metadata_never_become_commands_or_revisions() {
    for path in [
        "",
        "../outside",
        "/absolute",
        ".git/config",
        "a/.git/HEAD",
        "a//b",
        "./a",
    ] {
        assert!(valid_path(path).is_err(), "{path}");
    }
    for reference in [
        "refs/heads/../x",
        "refs/tags/x.lock",
        "refs/heads/x@{1}",
        "refs/heads/x y",
    ] {
        assert!(valid_ref(reference).is_err());
    }
    assert!(branch_ref("HEAD").is_err());
    for id in ["HEAD", "HEAD~1", "--all", "abc:path"] {
        assert!(valid_oid(id).is_err());
    }
    assert_eq!(quote("a'; touch BAD; '"), "'a'\\''; touch BAD; '\\'''");
    assert!(context::validate_standalone_config("[core]\nrepositoryformatversion = 0\nbare = false\nfilemode = true\n[user]\nname = You\nemail = you@example.test\n").is_ok());
    for config in [
        "[include]\npath=/outside",
        "[core]\nworktree=/outside",
        "[core]\nfsmonitor=evil",
        "[filter \"evil\"]\nclean=evil",
        "[extensions]\npartialclone=origin",
        "[core]\nautocrlf=true",
    ] {
        assert!(context::validate_standalone_config(config).is_err());
    }
}

#[test]
fn every_apply_binds_full_preview_evidence() {
    let state = "unchanged-broad-repository-state";
    let mut preview = GitPreview {
        request_id: "captured-preview-0001".into(),
        scope: GitScope {
            runtime_id: "runtime".into(),
            project_directory_id: "project".into(),
            chat_id: Some(1),
        },
        operation: GitOperation::SwitchBranch {
            branch: "topic".into(),
            object_id: "a".repeat(40),
        },
        expected_state: state.into(),
        summary: "Switch the checked-out branch from refs/heads/main to topic".into(),
        notices: vec!["Saved only".into()],
    };
    preview.expected_state = preview_binding(state, &preview).unwrap();
    let request = GitApplyRequest {
        request_id: preview.request_id.clone(),
        scope: preview.scope.clone(),
        operation: preview.operation.clone(),
        expected_state: preview.expected_state.clone(),
    };
    require_preview(&request, &preview).unwrap();
    assert!(require_preview(
        &GitApplyRequest {
            expected_state: state.into(),
            ..request.clone()
        },
        &preview
    )
    .is_err());
    // A moved target, changed summary or changed notice must stale the binding, even
    // when the old broad state hash remains identical.
    let mut changed = preview.clone();
    changed.operation = GitOperation::SwitchBranch {
        branch: "topic".into(),
        object_id: "b".repeat(40),
    };
    changed.expected_state = preview_binding(state, &changed).unwrap();
    assert_ne!(changed.expected_state, preview.expected_state);
    assert!(require_preview(&request, &changed).is_err());
    changed = preview.clone();
    changed.summary.push_str(" altered");
    assert_ne!(
        preview_binding(state, &changed).unwrap(),
        preview.expected_state
    );
    changed = preview.clone();
    changed.notices.clear();
    assert_ne!(
        preview_binding(state, &changed).unwrap(),
        preview.expected_state
    );
}

/// Every filesystem/Git fixture is owned and disposable. No ambient HOME/Git config.
pub(super) struct Repo(pub(super) PathBuf, pub(super) PathBuf);
impl Repo {
    pub(super) fn new() -> Self {
        Self::with_options("sha1", false)
    }
    pub(super) fn with_format(format: &str) -> Self {
        Self::with_options(format, false)
    }
    pub(super) fn with_options(format: &str, bare: bool) -> Self {
        let parent =
            std::env::temp_dir().join(format!("kanto-git-core-{:032x}", rand::random::<u128>()));
        std::fs::create_dir(&parent).unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = parent.join("repository");
        std::fs::create_dir(&root).unwrap();
        let repo = Self(root, parent);
        let format = format!("--object-format={format}");
        let mut args = vec!["init", "--initial-branch=main", &format];
        if bare {
            args.push("--bare");
        }
        args.push(".");
        repo.git(&args);
        if !bare {
            std::fs::write(repo.0.join(".git/info/exclude"), "/runtime/\n/linked/\n").unwrap();
        }
        repo
    }
    pub(super) fn git(&self, args: &[&str]) -> String {
        self.input(args, None)
    }
    pub(super) fn git_at(&self, directory: &std::path::Path, args: &[&str]) -> String {
        self.input_at(directory, args, None)
    }
    pub(super) fn input(&self, args: &[&str], input: Option<&[u8]>) -> String {
        self.input_at(&self.0, args, input)
    }
    fn input_at(&self, directory: &std::path::Path, args: &[&str], input: Option<&[u8]>) -> String {
        use std::{io::Write, process::Stdio};
        let git = crate::execution::command::system_tool("git").unwrap();
        let mut child = std::process::Command::new(git)
            .env_clear()
            .env("PATH", "/run/current-system/sw/bin:/usr/bin:/bin")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env("HOME", &self.1)
            .env("GIT_AUTHOR_DATE", "1234567890 +0000")
            .env("GIT_COMMITTER_DATE", "1234567890 +0000")
            .env("GIT_NO_REPLACE_OBJECTS", "1")
            .env("GIT_NO_LAZY_FETCH", "1")
            .env("GIT_AUTHOR_NAME", "Fixture")
            .env("GIT_AUTHOR_EMAIL", "fixture@example.test")
            .env("GIT_COMMITTER_NAME", "Fixture")
            .env("GIT_COMMITTER_EMAIL", "fixture@example.test")
            .env("GIT_TERMINAL_PROMPT", "0")
            .current_dir(directory)
            .args(args)
            .stdin(if input.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(input) = input {
            child.stdin.take().unwrap().write_all(input).unwrap();
        }
        let out = child.wait_with_output().unwrap();
        assert!(
            out.status.success(),
            "{:?}: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}
impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.1);
    }
}
pub(super) async fn resources(repo: &Repo) -> (RuntimeResources, Principal, GitScope) {
    repo.backend(&repo.0).await
}
impl Repo {
    pub(super) async fn backend(
        &self,
        root: &std::path::Path,
    ) -> (RuntimeResources, Principal, GitScope) {
        let store = crate::storage::installed::DurableStore::connect("sqlite::memory:")
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .identity()
            .create_initial_admin("owner", "Owner", "unused-test-hash", 1)
            .await
            .unwrap();
        let owner = Principal::verified("owner".into(), "admin".into());
        let project = Projects::new(store.database.clone())
            .register(&owner, root.to_str().unwrap())
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store, &self.1.join("runtime")).unwrap();
        let scope = GitScope {
            runtime_id: "test-machine".into(),
            project_directory_id: project.id,
            chat_id: None,
        };
        (resources, owner, scope)
    }
}
async fn apply_preview(
    resources: &RuntimeResources,
    owner: &Principal,
    preview: GitPreview,
) -> Result<GitApplyResult> {
    apply(
        resources,
        "test-machine",
        owner,
        GitApplyRequest {
            request_id: preview.request_id,
            scope: preview.scope,
            operation: preview.operation,
            expected_state: preview.expected_state,
        },
        || async { Ok(()) },
    )
    .await
}

#[tokio::test]
async fn checkout_picker_reads_real_refs_without_a_command_runner() {
    let repo = Repo::new();
    repo.git(&["commit", "--allow-empty", "-m", "Seed the checkout"]);
    repo.git(&["worktree", "add", "-b", "review/notes", "linked"]);
    let (resources, owner, scope) = resources(&repo).await;
    let request = GitQueryRequest {
        scope: scope.clone(),
        query: GitQuery::Checkout,
        expected_state: None,
    };

    let names = query(
        &resources,
        "test-machine",
        &owner,
        request.clone(),
        || async { Ok(()) },
    )
    .await
    .unwrap();
    let GitQueryResult::Checkout {
        scope: returned,
        checkouts,
    } = names
    else {
        panic!("Expected real checkout names, got {names:?}");
    };
    assert_eq!(returned, scope);
    assert_eq!(checkouts.len(), 2);
    assert!(checkouts[0].main);
    assert_eq!(checkouts[0].branch.as_deref(), Some("main"));
    assert_eq!(checkouts[1].path, repo.0.join("linked").to_str().unwrap());
    assert!(!checkouts[1].main);
    assert_eq!(checkouts[1].branch.as_deref(), Some("review/notes"));

    let denied = query(
        &resources,
        "test-machine",
        &owner,
        request.clone(),
        || async { anyhow::bail!("Session no longer owns this project.") },
    )
    .await
    .unwrap_err();
    assert_eq!(denied.to_string(), "Session no longer owns this project.");

    // This reproduces the old picker's dependency on supervised Git. On a
    // runner with a user manager the old Context request can still succeed.
    let context = query(
        &resources,
        "test-machine",
        &owner,
        GitQueryRequest {
            query: GitQuery::Context,
            ..request
        },
        || async { Ok(()) },
    )
    .await;
    match context {
        Ok(GitQueryResult::Context(_)) => {}
        Err(error) => eprintln!("Old Context query before checkout names: {error:#}"),
        other => panic!("Unexpected old Context result: {other:?}"),
    }
}

#[tokio::test]
#[ignore = "requires disposable Git plus backend command supervision"]
async fn history_and_authority_guards_are_backend_owned() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("x"), "base\n").unwrap();
    repo.git(&["add", "x"]);
    repo.git(&["commit", "-m", "Base"]);
    let base = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["branch", "review"]);
    let (resources, owner, scope) = resources(&repo).await;
    let request = GitQueryRequest {
        scope: scope.clone(),
        query: GitQuery::Graph {
            cursor: None,
            limit: 10,
        },
        expected_state: None,
    };
    let GitQueryResult::Graph(page) = query(
        &resources,
        "test-machine",
        &owner,
        request.clone(),
        || async { Ok(()) },
    )
    .await
    .unwrap() else {
        panic!("history")
    };
    assert_eq!(page.commits[0].object_id, base);
    assert!(query(
        &resources,
        "other-machine",
        &owner,
        request.clone(),
        || async { Ok(()) }
    )
    .await
    .is_err());
    let other = Principal::verified("not-owner".into(), "admin".into());
    assert!(query(
        &resources,
        "test-machine",
        &other,
        request.clone(),
        || async { Ok(()) }
    )
    .await
    .is_err());
    assert!(
        query(&resources, "test-machine", &owner, request, || async {
            bail!("session revoked")
        })
        .await
        .is_err()
    );
    // An external conflict marker is exposed as active recovery, never auto-continued.
    std::fs::write(repo.0.join(".git/MERGE_HEAD"), format!("{base}\n")).unwrap();
    assert!(preview(
        &resources,
        "test-machine",
        &owner,
        GitPreviewRequest {
            scope,
            operation: GitOperation::SwitchBranch {
                branch: "review".into(),
                object_id: base,
            }
        },
        || async { Ok(()) }
    )
    .await
    .is_err());
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}

#[tokio::test]
#[ignore = "requires disposable Git and non-root systemd command supervision"]
async fn switch_branch_moves_head_and_git_refusal_is_recorded() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("x"), "base\n").unwrap();
    repo.git(&["add", "x"]);
    repo.git(&["commit", "-m", "Base"]);
    let base_branch = repo.git(&["branch", "--show-current"]).trim().to_owned();
    let base_tip = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["switch", "-c", "topic"]);
    std::fs::write(repo.0.join("x"), "topic\n").unwrap();
    repo.git(&["commit", "-am", "Topic"]);
    let topic_tip = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["switch", base_branch.as_str()]);
    let (resources, owner, scope) = resources(&repo).await;
    let p = preview(
        &resources,
        "test-machine",
        &owner,
        GitPreviewRequest {
            scope: scope.clone(),
            operation: GitOperation::SwitchBranch {
                branch: "topic".into(),
                object_id: topic_tip,
            },
        },
        || async { Ok(()) },
    )
    .await
    .unwrap();
    assert!(matches!(
        apply_preview(&resources, &owner, p).await.unwrap(),
        GitApplyResult::Applied { .. }
    ));
    assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "topic");

    // Keep the diagnostic without claiming a nonzero exit proves no writes.
    std::fs::write(repo.0.join("x"), "local\n").unwrap();
    let p = preview(
        &resources,
        "test-machine",
        &owner,
        GitPreviewRequest {
            scope: scope.clone(),
            operation: GitOperation::SwitchBranch {
                branch: base_branch.clone(),
                object_id: base_tip.clone(),
            },
        },
        || async { Ok(()) },
    )
    .await
    .unwrap();
    let GitApplyResult::Recorded { operation } =
        apply_preview(&resources, &owner, p).await.unwrap()
    else {
        panic!("Git's refusal should be recorded");
    };
    assert_eq!(operation.state, GitOperationState::Unknown);
    assert!(
        operation.message.contains("would be overwritten"),
        "{}",
        operation.message
    );
    assert_eq!(repo.git(&["branch", "--show-current"]).trim(), "topic");
    assert_eq!(
        std::fs::read_to_string(repo.0.join("x")).unwrap(),
        "local\n"
    );
    std::fs::write(repo.0.join("new"), "untracked work").unwrap();
    let p = preview(
        &resources,
        "test-machine",
        &owner,
        GitPreviewRequest {
            scope,
            operation: GitOperation::SwitchBranchWithStash {
                branch: base_branch.clone(),
                object_id: base_tip,
            },
        },
        || async { Ok(()) },
    )
    .await
    .unwrap();
    assert!(matches!(
        apply_preview(&resources, &owner, p).await.unwrap(),
        GitApplyResult::Applied { .. }
    ));
    assert_eq!(repo.git(&["branch", "--show-current"]).trim(), base_branch);
    assert!(!repo.0.join("new").exists());
    assert_eq!(repo.git(&["show", "stash@{0}:x"]), "local\n");
    assert_eq!(repo.git(&["show", "stash@{0}^3:new"]), "untracked work");
}

#[tokio::test]
#[ignore = "requires disposable Git and non-root systemd command supervision"]
async fn switch_branch_rejects_forged_evidence_and_a_moved_branch() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("x"), "base\n").unwrap();
    repo.git(&["add", "x"]);
    repo.git(&["commit", "-m", "Base"]);
    let base_branch = repo.git(&["branch", "--show-current"]).trim().to_owned();
    repo.git(&["switch", "-c", "topic"]);
    std::fs::write(repo.0.join("x"), "topic\n").unwrap();
    repo.git(&["commit", "-am", "Topic"]);
    let topic_tip = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["switch", base_branch.as_str()]);
    let (resources, owner, scope) = resources(&repo).await;
    let GitQueryResult::Snapshot(snapshot) = query(
        &resources,
        "test-machine",
        &owner,
        GitQueryRequest {
            scope: scope.clone(),
            query: GitQuery::Snapshot,
            expected_state: None,
        },
        || async { Ok(()) },
    )
    .await
    .unwrap() else {
        panic!("snapshot")
    };
    let switch = |object_id: String| GitPreviewRequest {
        scope: scope.clone(),
        operation: GitOperation::SwitchBranch {
            branch: "topic".into(),
            object_id,
        },
    };
    let p = preview(
        &resources,
        "test-machine",
        &owner,
        switch(topic_tip),
        || async { Ok(()) },
    )
    .await
    .unwrap();
    // Caller-edited evidence is rebound to the same snapshot, but must still be refused.
    let mut forged = p.clone();
    forged.summary = "Switch nothing".into();
    forged.expected_state = preview_binding(&snapshot.state, &forged).unwrap();
    assert!(apply_preview(&resources, &owner, forged).await.is_err());
    assert_eq!(
        repo.git(&["branch", "--show-current"]).trim(),
        base_branch.as_str()
    );
    // The branch moves after review: the reviewed preview is refused and nothing switches.
    repo.git(&["switch", "topic"]);
    std::fs::write(repo.0.join("x"), "moved\n").unwrap();
    repo.git(&["commit", "-am", "Moved"]);
    let moved_tip = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["switch", base_branch.as_str()]);
    assert!(apply_preview(&resources, &owner, p).await.is_err());
    assert_eq!(
        repo.git(&["branch", "--show-current"]).trim(),
        base_branch.as_str()
    );
    let p = preview(
        &resources,
        "test-machine",
        &owner,
        switch(moved_tip.clone()),
        || async { Ok(()) },
    )
    .await
    .unwrap();
    assert!(matches!(
        apply_preview(&resources, &owner, p).await.unwrap(),
        GitApplyResult::Applied { .. }
    ));
    assert_eq!(repo.git(&["rev-parse", "HEAD"]).trim(), moved_tip);
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}

#[tokio::test]
#[ignore = "requires a disposable Git fixture"]
async fn root_lease_symlink_and_external_git_directory_are_rejected() {
    let repo = Repo::new();
    let (resources, owner, scope) = resources(&repo).await;
    let bench = Workbench::open(
        &resources,
        "test-machine",
        &owner,
        scope.clone(),
        || async { Ok(()) },
    )
    .await
    .unwrap();
    assert!(Workbench::open(
        &resources,
        "test-machine",
        &owner,
        scope.clone(),
        || async { Ok(()) }
    )
    .await
    .is_err());
    let outside = Repo::new();
    std::fs::write(outside.0.join("secret"), "private").unwrap();
    std::os::unix::fs::symlink(outside.0.join("secret"), repo.0.join("escape")).unwrap();
    assert!(files::saved_bytes(&bench.lease, "escape").is_err());
    assert!(files::saved_bytes(&bench.lease, "../secret").is_err());
    drop(bench);
    std::fs::rename(repo.0.join(".git"), repo.0.join("retained-git")).unwrap();
    std::fs::write(
        repo.0.join(".git"),
        format!("gitdir: {}\n", outside.0.join(".git").display()),
    )
    .unwrap();
    assert!(
        Workbench::open(&resources, "test-machine", &owner, scope, || async {
            Ok(())
        })
        .await
        .is_err()
    );
}

#[tokio::test]
#[ignore = "requires disposable Git and non-root systemd command supervision"]
async fn executable_repository_hooks_refuse_switches_and_worktrees_without_running() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("x"), "base\n").unwrap();
    repo.git(&["add", "x"]);
    repo.git(&["commit", "-m", "Base"]);
    let base = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["branch", "topic"]);
    let hook = repo.0.join(".git/hooks/reference-transaction");
    std::fs::write(&hook, "#!/bin/sh\nprintf ran > HOOK-RAN\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (resources, owner, scope) = resources(&repo).await;
    // Assert the hook refusal itself: a bare error would also pass when the
    // command supervisor is missing, before any hook check runs.
    let switch_error = preview(
        &resources,
        "test-machine",
        &owner,
        GitPreviewRequest {
            scope: scope.clone(),
            operation: GitOperation::SwitchBranch {
                branch: "topic".into(),
                object_id: base.clone(),
            },
        },
        || async { Ok(()) },
    )
    .await
    .unwrap_err();
    assert!(
        switch_error
            .to_string()
            .contains("Executable repository hooks"),
        "{switch_error:#}"
    );
    let worktree_error = preview(
        &resources,
        "test-machine",
        &owner,
        GitPreviewRequest {
            scope,
            operation: GitOperation::AddWorktree {
                branch: "hooked".into(),
                commit: base,
            },
        },
        || async { Ok(()) },
    )
    .await
    .unwrap_err();
    assert!(
        worktree_error
            .to_string()
            .contains("Executable repository hooks"),
        "{worktree_error:#}"
    );
    assert!(!repo.0.join("HOOK-RAN").exists());
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}

#[tokio::test]
#[ignore = "requires disposable Git and non-root systemd command supervision"]
async fn switch_branch_refuses_when_saved_bytes_change_after_review() {
    let repo = Repo::new();
    std::fs::write(repo.0.join("x"), "base\n").unwrap();
    repo.git(&["add", "x"]);
    repo.git(&["commit", "-m", "Base"]);
    let base_branch = repo.git(&["branch", "--show-current"]).trim().to_owned();
    let base_tip = repo.git(&["rev-parse", "HEAD"]).trim().to_owned();
    repo.git(&["branch", "topic"]);
    // An untracked saved file that the switch never touches: only its bytes change.
    std::fs::write(repo.0.join("notes.txt"), "reviewed saved bytes").unwrap();
    let (resources, owner, scope) = resources(&repo).await;
    let p = preview(
        &resources,
        "test-machine",
        &owner,
        GitPreviewRequest {
            scope,
            operation: GitOperation::SwitchBranch {
                branch: "topic".into(),
                object_id: base_tip,
            },
        },
        || async { Ok(()) },
    )
    .await
    .unwrap();
    std::fs::write(repo.0.join("notes.txt"), "different saved bytes").unwrap();
    assert!(apply_preview(&resources, &owner, p).await.is_err());
    assert_eq!(
        repo.git(&["branch", "--show-current"]).trim(),
        base_branch.as_str()
    );
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}
