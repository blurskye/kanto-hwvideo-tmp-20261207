use super::*;

#[tokio::test]
async fn metadata_safety_scan_runs_off_thread_and_rejects_unsafe_metadata_entries() {
    let parent = std::env::temp_dir().join(format!(
        "kanto-metadata-scan-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir(&parent).unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
    let root = parent.join("repository");
    let fixture = Fixture(root, parent);
    let metadata = fixture.0.join(".git");
    std::fs::create_dir_all(metadata.join("objects")).unwrap();
    std::fs::create_dir_all(metadata.join("refs")).unwrap();
    std::fs::write(metadata.join("HEAD"), "ref: refs/heads/main\n").unwrap();
    std::fs::write(metadata.join("config"), "[core]\nbare=false\n").unwrap();
    // Real descriptor walks, not a sleep or a production fault-injection hook.
    for index in 0..8192 {
        File::create(metadata.join("objects").join(format!("entry-{index}"))).unwrap();
    }
    let root = fixture.0.canonicalize().unwrap();
    let (resources, owner, scope) = fixture.backend(&root).await;
    let projects = Projects::new(resources.store.database.clone());
    let directory = projects
        .open_frozen(owner.user_id(), &scope.project_directory_id)
        .await
        .unwrap();
    let lease = directory.mutation_lease().unwrap();
    let repository = std::sync::Arc::new(
        Repository::resolve(&projects, &owner, &root, &lease)
            .await
            .unwrap(),
    );
    let scan = repository.safety(&root, &lease, LayoutCheck::Inspection);
    tokio::pin!(scan);
    assert!(
        futures_util::poll!(&mut scan).is_pending(),
        "the filesystem walk must yield instead of completing on the async worker"
    );
    // This is the only async worker: the timer must be polled while the blocking
    // executor owns the walk. No wall-clock latency threshold is needed.
    tokio::time::sleep(std::time::Duration::ZERO).await;
    assert!(!scan.await.unwrap().bare);

    std::os::unix::fs::symlink("/outside", metadata.join("objects/escape")).unwrap();
    assert!(repository
        .safety(&root, &lease, LayoutCheck::Inspection)
        .await
        .is_err());
    std::fs::remove_file(metadata.join("objects/escape")).unwrap();
    std::fs::hard_link(
        metadata.join("objects/entry-0"),
        metadata.join("objects/alias"),
    )
    .unwrap();
    assert!(repository
        .safety(&root, &lease, LayoutCheck::Inspection)
        .await
        .is_err());
}

#[test]
fn locations_are_lexical_candidates_not_implicit_authority() {
    use crate::execution::git::repository::{gitfile_location, location};

    assert_eq!(
        gitfile_location(
            Path::new("/owned/checkout"),
            b"gitdir: ../main/.git/worktrees/topic\n"
        )
        .unwrap(),
        Path::new("/owned/main/.git/worktrees/topic")
    );
    assert_eq!(
        location(Path::new("/owned/main/.git/worktrees/topic"), "../..").unwrap(),
        Path::new("/owned/main/.git")
    );
    for value in [
        b"gitdir: \n".as_slice(),
        b"gitdir: /outside\nsecond\n",
        b"/outside",
        b"gitdir: /outside\0",
        b"gitdir: /outside\r\n",
    ] {
        assert!(gitfile_location(Path::new("/owned"), value).is_err());
    }
    assert!(location(Path::new("/owned"), "../../escape").is_err());
}
#[test]
fn version_policy_accepts_supported_patch_and_distribution_builds() {
    for version in [
        "git version 2.54.0\n",
        "git version 2.54.1\n",
        "git version 3.0.0\n",
        "git version 2.54.0.vendor\n",
        "git version 2.54.1 (distribution build)\n",
    ] {
        assert_eq!(version_policy(version), GitVersionPolicy::Git254OrNewer);
    }
    for version in [
        "git version 2.53.9\n",
        "git version unknown\n",
        "git version 2.54.0",
        "git version 2.54.0\nextra\n",
    ] {
        assert!(matches!(
            version_policy(version),
            GitVersionPolicy::Unsupported { .. }
        ));
    }
    assert_eq!(parse_format("sha256\n").unwrap(), GitObjectFormat::Sha256);
    for output in ["true", "true\nfalse\n", "TRUE\n", "yes\n"] {
        assert!(parse_bool(output).is_err());
    }
    assert!(probe_path("/alias\n", Path::new("/authorized")).is_err());
}
#[test]
fn per_worktree_metadata_is_not_confused_with_shared_refs_or_index() {
    for path in [
        "config",
        "packed-refs",
        "shallow",
        "objects/ab/cdef",
        "refs/heads/main",
        "refs/remotes/origin/main",
        "info/attributes",
        "worktrees/other/HEAD",
    ] {
        assert!(common_path(path), "{path}");
    }
    for path in [
        "HEAD",
        "index",
        "config.worktree",
        "MERGE_HEAD",
        "refs/worktree/current",
        "refs/bisect/good",
        "refs/rewritten/topic",
        "info/sparse-checkout",
    ] {
        assert!(!common_path(path), "{path}");
    }
}
#[test]
fn each_read_only_config_extension_is_named_and_executable_or_redirecting_config_stays_denied() {
    let facts = parse_config("[core]\nrepositoryformatversion=1\nbare=false\n[extensions]\nobjectformat=sha256\nworktreeConfig=true\npartialClone=Origin\n[remote \"other\"]\npromisor=true\npartialclonefilter=blob:none\nurl=https://example.invalid/repo\n", false).unwrap();
    assert_eq!(facts.format, Some(GitObjectFormat::Sha256));
    assert_eq!(
        facts.promisor.into_iter().collect::<Vec<_>>(),
        ["Origin", "other"]
    );
    assert!(facts.worktree_config);
    let sparse = parse_config(
        "[core]\nsparseCheckout=true\nsparseCheckoutCone=false\n[index]\nsparse=true\n",
        true,
    )
    .unwrap();
    assert_eq!(sparse.sparse_override, Some(true));
    assert_eq!(sparse.cone_override, Some(false));
    assert!(sparse.sparse_index);
    for config in [
        "[alias]\nstatus=!touch /bad",
        "[include]\npath=/outside",
        "[includeIf \"gitdir:/\"]\npath=/outside",
        "[core]\nworktree=/outside",
        "[core]\nfsmonitor=evil",
        "[core]\nhooksPath=/outside",
        "[core]\nautocrlf=true",
        "[filter \"x\"]\nclean=evil",
        "[extensions]\nrefstorage=reftable",
        "[extensions]\nobjectformat=sha512",
        "[core]\nbare=true\\\nworktree=/outside",
        "[core]\nbare=\"true\" suffix",
    ] {
        assert!(parse_config(config, false).is_err(), "{config}");
    }
    assert!(parse_config("[extensions]\nworktreeConfig=true", true).is_err());
    // Read policy deliberately does not replace the original standalone writer policy.
    assert!(validate_standalone_config("[core]\nbare=true\n").is_err());
    assert!(validate_standalone_config("[extensions]\npartialClone=Origin\n").is_err());
}
#[test]
fn availability_separates_bare_linked_sparse_partial_and_unimplemented_effects() {
    let facts = GitRepositoryFacts {
        object_format: GitObjectFormat::Sha256,
        shallow: true,
        promisor_remotes: vec![],
        promisor_packs: false,
        sparse_checkout: false,
        sparse_cone: None,
        sparse_index: false,
        worktree_config: false,
        has_linked_worktrees: false,
    };
    let availability = |layout, facts: &GitRepositoryFacts, capability| {
        capabilities(
            layout,
            &GitVersionPolicy::Git254OrNewer,
            Some(facts),
            true,
            false,
        )
        .into_iter()
        .find(|entry| entry.capability == capability)
        .unwrap()
        .availability
    };
    assert!(matches!(
        availability(
            GitRepositoryLayout::Bare,
            &facts,
            GitCapability::LocalHistory
        ),
        GitAvailability::Available { .. }
    ));
    assert!(matches!(
        availability(
            GitRepositoryLayout::Bare,
            &facts,
            GitCapability::SavedIndexSnapshot
        ),
        GitAvailability::Unavailable {
            reason: GitUnavailableReason::NoWorkingTree,
            ..
        }
    ));
    assert!(matches!(
        availability(
            GitRepositoryLayout::LinkedWorktree,
            &facts,
            GitCapability::StandaloneMutations
        ),
        GitAvailability::Unavailable {
            reason: GitUnavailableReason::RequiresSharedRepositoryLease,
            ..
        }
    ));
    let mut sparse = facts.clone();
    sparse.sparse_index = true;
    assert!(matches!(
        availability(
            GitRepositoryLayout::Ordinary,
            &sparse,
            GitCapability::SavedIndexSnapshot
        ),
        GitAvailability::Unavailable {
            reason: GitUnavailableReason::SparseSnapshotUnsupported,
            ..
        }
    ));
    let mut partial = facts;
    partial.promisor_packs = true;
    assert!(matches!(
        availability(
            GitRepositoryLayout::Ordinary,
            &partial,
            GitCapability::SavedIndexSnapshot
        ),
        GitAvailability::Unavailable {
            reason: GitUnavailableReason::PartialSnapshotUnsupported,
            ..
        }
    ));
    for capability in [
        GitCapability::Init,
        GitCapability::SparseConfiguration,
        GitCapability::FetchMissingObjects,
    ] {
        assert!(matches!(
            availability(GitRepositoryLayout::Ordinary, &partial, capability),
            GitAvailability::Unavailable {
                reason: GitUnavailableReason::NotImplemented,
                ..
            }
        ));
    }
}

use super::super::tests::Repo as Fixture;

impl Fixture {
    fn context_commit(&self) -> String {
        std::fs::write(self.0.join("file"), "exact CRLF\r\nlast without LF").unwrap();
        self.git(&["add", "file"]);
        self.git(&["commit", "-m", "Fixture"]);
        self.git(&["rev-parse", "HEAD"]).trim().into()
    }
}

async fn inspect(
    resources: &RuntimeResources,
    owner: &Principal,
    scope: &GitScope,
) -> Result<GitRepositoryContext> {
    match query(
        resources,
        "test-machine",
        owner,
        GitQueryRequest {
            scope: scope.clone(),
            query: GitQuery::Context,
            expected_state: None,
        },
        || async { Ok(()) },
    )
    .await?
    {
        GitQueryResult::Context(view) => Ok(view),
        _ => bail!("Unexpected context reply"),
    }
}
async fn graph(
    resources: &RuntimeResources,
    owner: &Principal,
    scope: &GitScope,
) -> Result<GitHistoryPage> {
    match query(
        resources,
        "test-machine",
        owner,
        GitQueryRequest {
            scope: scope.clone(),
            query: GitQuery::Graph {
                cursor: None,
                limit: 10,
            },
            expected_state: None,
        },
        || async { Ok(()) },
    )
    .await?
    {
        GitQueryResult::Graph(page) => Ok(page),
        _ => bail!("Unexpected graph reply"),
    }
}

#[tokio::test]
async fn plain_project_context_needs_no_git_command_supervisor() {
    let fixture = Fixture::new();
    let folder = fixture.1.join("plain");
    std::fs::create_dir(&folder).unwrap();
    let (resources, owner, scope) = fixture.backend(&folder).await;
    let reply = query(
        &resources,
        "test-machine",
        &owner,
        GitQueryRequest {
            scope: scope.clone(),
            query: GitQuery::Context,
            expected_state: None,
        },
        || async { Ok(()) },
    )
    .await
    .unwrap();
    assert_eq!(reply, GitQueryResult::NoRepository { scope });
}

#[tokio::test]
#[ignore = "requires disposable Git 2.54.0 and a protected non-root systemd supervisor"]
async fn ordinary_unborn_detached_sha256_and_large_working_inventory_have_independent_context() {
    for format in ["sha1", "sha256"] {
        let fixture = Fixture::with_options(format, false);
        let (resources, owner, scope) = fixture.backend(&fixture.0).await;
        let unborn = inspect(&resources, &owner, &scope).await.unwrap();
        assert_eq!(unborn.layout, GitRepositoryLayout::Ordinary);
        assert!(matches!(unborn.head, GitHeadState::Unborn { .. }));
        assert_eq!(unborn.git_directory.id, unborn.common_directory.id);
        let oid = fixture.context_commit();
        fixture.git_at(&fixture.0, &["checkout", "--detach", &oid]);
        for n in 0..300 {
            std::fs::write(fixture.0.join(format!("untracked-{n}")), "bytes").unwrap();
        }
        let detached = inspect(&resources, &owner, &scope).await.unwrap();
        assert_eq!(
            detached.head,
            GitHeadState::Detached {
                object_id: oid.clone()
            }
        );
        assert_eq!(
            detached.facts.unwrap().object_format,
            if format == "sha1" {
                GitObjectFormat::Sha1
            } else {
                GitObjectFormat::Sha256
            }
        );
        assert_eq!(
            graph(&resources, &owner, &scope).await.unwrap().commits[0].object_id,
            oid
        );
        assert!(query(
            &resources,
            "test-machine",
            &owner,
            GitQueryRequest {
                scope,
                query: GitQuery::Snapshot,
                expected_state: None
            },
            || async { Ok(()) }
        )
        .await
        .is_err());
        resources
            .shutdown_owned_work(std::time::Duration::from_secs(3))
            .await;
    }
}
#[tokio::test]
#[ignore = "requires disposable Git 2.54.0 and protected command supervision"]
async fn bare_context_and_graph_never_invent_an_empty_worktree_snapshot() {
    let fixture = Fixture::with_options("sha256", true);
    let (resources, owner, scope) = fixture.backend(&fixture.0).await;
    let context = inspect(&resources, &owner, &scope).await.unwrap();
    assert_eq!(context.layout, GitRepositoryLayout::Bare);
    assert!(context.worktree.is_none());
    assert_eq!(
        context.index.display_path,
        fixture.0.join("index").to_str().unwrap()
    );
    assert!(matches!(context.head, GitHeadState::Unborn { .. }));
    assert!(graph(&resources, &owner, &scope)
        .await
        .unwrap()
        .commits
        .is_empty());
    assert!(query(
        &resources,
        "test-machine",
        &owner,
        GitQueryRequest {
            scope,
            query: GitQuery::Snapshot,
            expected_state: None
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
#[ignore = "requires disposable linked Git repositories and protected command supervision"]
async fn linked_common_metadata_requires_its_own_grant_and_occupancy_never_enables_writes() {
    let fixture = Fixture::with_options("sha1", false);
    let oid = fixture.context_commit();
    let linked = fixture.1.join("linked");
    fixture.git_at(
        &fixture.0,
        &["worktree", "add", "-b", "topic", linked.to_str().unwrap()],
    );
    std::fs::write(linked.join("file"), "dirty linked bytes\r\n").unwrap();
    let (resources, owner, linked_scope) = fixture.backend(&linked).await;
    assert!(
        inspect(&resources, &owner, &linked_scope).await.is_err(),
        "a .git pointer is not a grant to shared metadata"
    );
    let project = Projects::new(resources.store.database.clone())
        .register(&owner, fixture.0.to_str().unwrap())
        .await
        .unwrap();
    let main_scope = GitScope {
        project_directory_id: project.id,
        ..linked_scope.clone()
    };
    let main = inspect(&resources, &owner, &main_scope).await.unwrap();
    let other = inspect(&resources, &owner, &linked_scope).await.unwrap();
    assert_eq!(other.layout, GitRepositoryLayout::LinkedWorktree);
    assert_eq!(main.common_directory.id, other.common_directory.id);
    assert_ne!(main.git_directory.id, other.git_directory.id);
    assert_ne!(main.index, other.index);
    assert!(
        matches!(other.head, GitHeadState::Attached { reference, .. } if reference == "refs/heads/topic")
    );
    assert_eq!(
        graph(&resources, &owner, &linked_scope)
            .await
            .unwrap()
            .commits[0]
            .object_id,
        oid
    );
    for scope in [&linked_scope, &main_scope] {
        assert!(preview(
            &resources,
            "test-machine",
            &owner,
            GitPreviewRequest {
                scope: scope.clone(),
                operation: GitOperation::AddWorktree {
                    branch: "refused".into(),
                    commit: oid.clone()
                }
            },
            || async { Ok(()) }
        )
        .await
        .is_err());
    }
    assert_eq!(
        std::fs::read(linked.join("file")).unwrap(),
        b"dirty linked bytes\r\n"
    );
    // --all otherwise examines other worktrees by default. Their private HEADs
    // must not silently broaden this checkout's history scope.
    fixture.git_at(&linked, &["checkout", "--detach"]);
    fixture.git_at(&linked, &["commit", "-am", "Private detached commit"]);
    let private = fixture
        .git_at(&linked, &["rev-parse", "HEAD"])
        .trim()
        .to_owned();
    assert!(!graph(&resources, &owner, &main_scope)
        .await
        .unwrap()
        .commits
        .iter()
        .any(|commit| commit.object_id == private));
    assert!(graph(&resources, &owner, &linked_scope)
        .await
        .unwrap()
        .commits
        .iter()
        .any(|commit| commit.object_id == private));
    let before = std::fs::read(fixture.0.join(".git/refs/heads/main")).unwrap();
    assert!(query(
        &resources,
        "test-machine",
        &owner,
        GitQueryRequest {
            scope: linked_scope.clone(),
            query: GitQuery::Context,
            expected_state: None
        },
        || async { bail!("revoked") }
    )
    .await
    .is_err());
    assert_eq!(
        std::fs::read(fixture.0.join(".git/refs/heads/main")).unwrap(),
        before
    );
    // Revoke the persisted covering grant by changing its actual directory identity.
    std::fs::rename(&fixture.0, fixture.1.join("moved-main")).unwrap();
    assert!(inspect(&resources, &owner, &linked_scope).await.is_err());
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}
#[tokio::test]
#[ignore = "requires disposable metadata relocation and protected command supervision"]
async fn relocated_metadata_is_read_only_and_replacement_or_symlink_alias_is_rejected() {
    let fixture = Fixture::with_options("sha1", false);
    fixture.context_commit();
    std::fs::rename(fixture.0.join(".git"), fixture.0.join("retained-metadata")).unwrap();
    std::fs::write(fixture.0.join(".git"), "gitdir: retained-metadata\n").unwrap();
    let (resources, owner, scope) = fixture.backend(&fixture.0).await;
    assert_eq!(
        inspect(&resources, &owner, &scope).await.unwrap().layout,
        GitRepositoryLayout::Relocated
    );
    let bench = Workbench::open(
        &resources,
        "test-machine",
        &owner,
        scope.clone(),
        || async { Ok(()) },
    )
    .await
    .unwrap();
    assert!(bench.require_standalone_mutation().await.is_err());
    std::fs::rename(
        fixture.0.join("retained-metadata"),
        fixture.0.join("old-metadata"),
    )
    .unwrap();
    std::fs::create_dir(fixture.0.join("retained-metadata")).unwrap();
    assert!(bench.authorize().await.is_err());
    drop(bench);
    std::fs::remove_file(fixture.0.join(".git")).unwrap();
    std::os::unix::fs::symlink("old-metadata", fixture.0.join(".git")).unwrap();
    assert!(inspect(&resources, &owner, &scope).await.is_err());
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}
#[tokio::test]
#[ignore = "requires disposable Git metadata aliases and protected command supervision"]
async fn commondir_and_hardlink_aliases_fail_before_any_repository_command() {
    let fixture = Fixture::with_options("sha1", false);
    fixture.context_commit();
    let linked = fixture.1.join("linked");
    fixture.git_at(
        &fixture.0,
        &["worktree", "add", "-b", "topic", linked.to_str().unwrap()],
    );
    let (resources, owner, scope) = fixture.backend(&linked).await;
    Projects::new(resources.store.database.clone())
        .register(&owner, fixture.0.to_str().unwrap())
        .await
        .unwrap();
    let common_pointer = fixture.0.join(".git/worktrees/linked/commondir");
    let retained = common_pointer.with_file_name("retained-commondir");
    std::fs::rename(&common_pointer, &retained).unwrap();
    std::os::unix::fs::symlink("retained-commondir", &common_pointer).unwrap();
    assert!(inspect(&resources, &owner, &scope).await.is_err());
    std::fs::remove_file(&common_pointer).unwrap();
    std::fs::rename(&retained, &common_pointer).unwrap();
    std::fs::hard_link(fixture.0.join(".git/HEAD"), fixture.1.join("head-alias")).unwrap();
    assert!(inspect(&resources, &owner, &scope).await.is_err());
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}
#[tokio::test]
#[ignore = "requires disposable config mutation between checked commands"]
async fn a_read_only_config_extension_cannot_widen_an_existing_standalone_writer() {
    let fixture = Fixture::with_options("sha1", false);
    fixture.context_commit();
    let (resources, owner, scope) = fixture.backend(&fixture.0).await;
    let mut bench = Workbench::open(&resources, "test-machine", &owner, scope, || async {
        Ok(())
    })
    .await
    .unwrap();
    bench.standalone_write = true;
    bench.metadata_safety().await.unwrap();
    let config_path = fixture.0.join(".git/config");
    let mut config = std::fs::read_to_string(&config_path).unwrap();
    config.push_str("\n[core]\nsparseCheckout=true\n");
    std::fs::write(&config_path, config).unwrap();
    assert!(
        bench.metadata_safety().await.is_err(),
        "read support cannot relax checks before the writer's next command"
    );
    drop(bench);
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}
#[tokio::test]
#[ignore = "requires disposable sparse/promisor config; no network; protected command supervision"]
async fn sparse_partial_shallow_are_facts_and_do_not_enable_snapshot_or_fetch() {
    let fixture = Fixture::with_options("sha256", false);
    let oid = fixture.context_commit();
    let (resources, owner, scope) = fixture.backend(&fixture.0).await;
    fixture.git_at(&fixture.0, &["config", "extensions.worktreeConfig", "true"]);
    fixture.git_at(
        &fixture.0,
        &["config", "--worktree", "core.sparseCheckout", "true"],
    );
    fixture.git_at(
        &fixture.0,
        &["config", "--worktree", "index.sparse", "true"],
    );
    fixture.git_at(&fixture.0, &["config", "remote.offline.promisor", "true"]);
    fixture.git_at(
        &fixture.0,
        &[
            "config",
            "remote.offline.url",
            "https://must-not-contact.invalid/repo",
        ],
    );
    std::fs::write(fixture.0.join(".git/shallow"), format!("{oid}\n")).unwrap();
    let context = inspect(&resources, &owner, &scope).await.unwrap();
    let facts = context.facts.unwrap();
    assert!(facts.sparse_checkout && facts.sparse_index && facts.shallow && facts.worktree_config);
    assert_eq!(facts.promisor_remotes, ["offline"]);
    assert!(query(
        &resources,
        "test-machine",
        &owner,
        GitQueryRequest {
            scope: scope.clone(),
            query: GitQuery::Snapshot,
            expected_state: None
        },
        || async { Ok(()) }
    )
    .await
    .is_err());
    assert_eq!(
        graph(&resources, &owner, &scope).await.unwrap().shallow,
        [oid]
    );
    assert!(!serde_json::to_string(&context.capabilities)
        .unwrap()
        .contains("must-not-contact"));
    resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await;
}
