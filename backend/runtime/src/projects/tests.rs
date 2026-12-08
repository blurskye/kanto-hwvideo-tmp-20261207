use super::*;

#[cfg(unix)]
#[test]
fn file_existence_checks_the_registered_descriptor_without_following_links() {
    use std::{fs, os::unix::fs::symlink};
    let root = tempfile::tempdir().unwrap();
    let outside = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("notes")).unwrap();
    fs::write(root.path().join("notes/prompt.md"), "prompt").unwrap();
    fs::write(outside.path().join("secret"), "outside").unwrap();
    symlink(outside.path(), root.path().join("linked")).unwrap();
    symlink(outside.path().join("secret"), root.path().join("leaf.md")).unwrap();
    let dir = Directory::at(root.path()).unwrap();
    assert!(dir.regular_file_exists("notes/prompt.md").unwrap());
    for path in ["notes", "missing/prompt.md", "linked/secret", "leaf.md"] {
        assert!(!dir.regular_file_exists(path).unwrap(), "{path}");
    }
    assert!(dir.regular_file_exists("../outside").is_err());
}

#[cfg(unix)]
async fn create_project(
    database: &Database,
    principal: &Principal,
    title: &str,
    path: &str,
) -> Result<ProjectSelection> {
    let (title, directory) = selection::prepare_creation(principal, title, path)?;
    let mut tx = database.write_transaction().await?;
    let selection = selection::create_in(&mut tx, principal, &title, &directory).await?;
    tx.commit().await?;
    Ok(selection)
}

#[cfg(unix)]
async fn saved_project() -> (
    crate::storage::db::test_support::TestDirectory,
    Projects,
    AuthenticatedCaller,
    AuthenticatedCaller,
    ProjectSelection,
    SavedProjectIdentity,
) {
    use crate::storage::db::test_support::{seed_user, TestDirectory};

    let folder = TestDirectory::new();
    let install = folder.join("install");
    let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &install)
        .await
        .unwrap();
    let database = store.database.clone();
    seed_user(&database, "owner").await;
    seed_user(&database, "other").await;
    let resources = crate::resources::RuntimeResources::from_store(store, &install).unwrap();
    let owner = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let other = crate::identity::caller::test_support::caller(&resources, "other")
        .await
        .unwrap();
    let saved = selection::create(
        &database,
        owner.principal(),
        "Before",
        folder.to_str().unwrap(),
    )
    .await
    .unwrap();
    let project = SavedProjectIdentity {
        project_id: saved.record.as_ref().unwrap().id,
        directory_id: saved.directory.as_ref().unwrap().id.clone(),
    };
    (
        folder,
        Projects::new(database),
        owner,
        other,
        saved,
        project,
    )
}

#[cfg(unix)]
#[tokio::test]
async fn relocate_keeps_the_directory_id_and_refuses_a_replacement_root() {
    use kanto_contracts::projects::RelocateProject;
    let (root, service, owner, other, _, _) = saved_project().await;
    let from = root.join("before");
    let to = root.join("after");
    let unrelated = root.join("unrelated");
    std::fs::create_dir(&from).unwrap();
    std::fs::create_dir(&unrelated).unwrap();
    std::fs::write(from.join("note"), "keep").unwrap();
    let saved = create_project(
        &service.database,
        owner.principal(),
        "Moved",
        from.to_str().unwrap(),
    )
    .await
    .unwrap();
    let directory = saved.directory.unwrap();
    let project = SavedProjectIdentity {
        project_id: saved.record.unwrap().id,
        directory_id: directory.id.clone(),
    };
    let request = RelocateProject {
        project: project.clone(),
        expected_path: directory.path,
        path: unrelated.to_str().unwrap().to_owned(),
    };
    assert!(Projects::relocate(&owner, request.clone()).await.is_err());
    std::fs::rename(&from, &to).unwrap();
    let request = RelocateProject {
        path: to.to_str().unwrap().into(),
        ..request
    };
    assert!(Projects::relocate(&other, request.clone()).await.is_err());
    let result = Projects::relocate(&owner, request.clone()).await.unwrap();
    assert_eq!(result.directory.as_ref().unwrap().id, project.directory_id);
    assert_eq!(
        result.record.as_ref().unwrap().location.as_deref(),
        to.to_str()
    );
    assert!(Projects::relocate(&owner, request).await.is_err());
    let registered = service
        .register(owner.principal(), to.to_str().unwrap())
        .await
        .unwrap();
    assert_eq!(registered.id, project.directory_id);
    assert_eq!(std::fs::read_to_string(to.join("note")).unwrap(), "keep");
}

#[cfg(unix)]
#[tokio::test]
async fn giving_a_personal_secret_keeps_the_original_and_can_be_undone_per_project() {
    use crate::credentials::named::{Failure, NamedSecrets};
    use kanto_contracts::secrets::*;
    let (_root, service, owner, other, _, project) = saved_project().await;
    let store = NamedSecrets::new(service.database.clone(), owner.custody());
    let save = SaveSecretRequest {
        id: "personal-secret".into(),
        expected_revision: None,
        definition: SecretDefinition {
            name: "EXAMPLE_TOKEN".into(),
            metadata: None,
            owner: kanto_contracts::secrets::SecretOwner::You,
            consumers: vec![SecretConsumer::shell()],
            expires_at: None,
        },
        replacement: Some(SecretInput::new("fixture value".into())),
    };
    let original = store.save(owner.principal(), save, 1).await.unwrap();
    let request = SetProjectSecretGrant {
        reference: original.reference.clone(),
        project: project.clone(),
        granted: true,
    };
    let scoped_names = || {
        crate::storage::db::queries::projects::secret_names(
            &service.database,
            project.project_id,
            "owner",
            &project.directory_id,
        )
    };
    let names = vec!["EXAMPLE_TOKEN".to_owned()];
    assert!(scoped_names().await.unwrap().is_empty());
    assert!(store
        .command_environment("owner", Some(&project.directory_id), &names, Some(&names))
        .await
        .is_err());
    let mut stale = request.clone();
    stale.reference.revision += 1;
    assert!(matches!(
        NamedSecrets::set_project_grant(&owner, stale).await,
        Err(Failure::Conflict)
    ));
    assert!(matches!(
        NamedSecrets::set_project_grant(&other, request.clone()).await,
        Err(Failure::Forbidden)
    ));
    assert_eq!(
        NamedSecrets::set_project_grant(&owner, request.clone())
            .await
            .unwrap(),
        request
    );
    assert_eq!(
        NamedSecrets::set_project_grant(&owner, request.clone())
            .await
            .unwrap(),
        request
    );
    assert_eq!(
        store
            .list(owner.principal(), None, None, 2)
            .await
            .unwrap()
            .items,
        [original.clone()]
    );
    assert_eq!(
        store
            .list(owner.principal(), Some(&project.directory_id), None, 2)
            .await
            .unwrap()
            .items,
        [original.clone()]
    );
    assert_eq!(scoped_names().await.unwrap(), names);
    assert!(store
        .command_environment("owner", Some(&project.directory_id), &names, Some(&names))
        .await
        .is_ok());
    let audit = store
        .audit(owner.principal(), &original.reference.id, None)
        .await
        .unwrap();
    assert_eq!(
        audit
            .entries
            .iter()
            .filter(|row| row.action == SecretAuditAction::ProjectGranted)
            .count(),
        1
    );
    NamedSecrets::set_project_grant(
        &owner,
        SetProjectSecretGrant {
            granted: false,
            ..request
        },
    )
    .await
    .unwrap();
    assert!(scoped_names().await.unwrap().is_empty());
    // A previously admitted run's frozen name is no longer enough to resolve.
    assert!(store
        .command_environment("owner", Some(&project.directory_id), &names, Some(&names))
        .await
        .is_err());
    assert!(store
        .list(owner.principal(), Some(&project.directory_id), None, 2)
        .await
        .unwrap()
        .items
        .is_empty());
    assert_eq!(
        store
            .list(owner.principal(), None, None, 2)
            .await
            .unwrap()
            .items,
        [original]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn tool_counts_only_read_the_selected_project() {
    use crate::storage::db::test_support::execute;
    let (root, service, owner, other, _, project) = saved_project().await;
    for folder in [
        ".agents/skills/one",
        ".claude/skills/one",
        ".agents/skills/broken",
    ] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    for folder in [".agents/skills/one", ".claude/skills/one"] {
        // A metadata count does not parse or read the instructions.
        std::fs::write(root.join(folder).join("SKILL.md"), b"\xff").unwrap();
    }
    // A directory above the skill manifest can itself be a link; skip it.
    std::os::unix::fs::symlink(
        root.join(".agents/skills/one"),
        root.join(".agents/skills/linked"),
    )
    .unwrap();
    execute(&service.database,
        "insert into hook_definitions(id,principal_id,revision,activation,enabled,retired,scope_kind,scope_id,event_kind,sort_order,payload)
         select 'project-count','owner',1,1,0,0,'project',directory_id,'fixture',0,'{}' from project_directories limit 1",
    ).await.unwrap();
    assert!(Projects::tool_counts(&other, project.clone())
        .await
        .is_err());
    let counts = Projects::tool_counts(&owner, project.clone())
        .await
        .unwrap();
    assert_eq!(
        (
            counts.project,
            counts.hooks,
            counts.skills,
            counts.skills_truncated
        ),
        (project, 1, 1, false)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn rename_changes_only_the_owned_title_and_rejects_stale_or_foreign_updates() {
    use crate::storage::db::queries::conversations;
    let (_folder, service, owner, other, mut saved, project) = saved_project().await;
    let chat =
        conversations::create_chat_in_project(&service.database, "Chat", Some(project.project_id))
            .await
            .unwrap();
    let mut events = service.database.signals().subscribe();
    let request = RenameProject {
        project,
        expected_title: "Before".into(),
        title: " After ".into(),
    };
    assert!(Projects::rename(&other, request.clone()).await.is_err());
    assert!(events.try_recv().is_err());
    saved.record.as_mut().unwrap().title = "After".into();
    assert_eq!(
        Projects::rename(&owner, request.clone()).await.unwrap(),
        saved
    );
    let event = events.try_recv().unwrap();
    assert_eq!(event.principal, owner.principal().user_id());
    assert_eq!(
        event.event,
        AppEvent::DataChanged {
            domain: ChangeDomain::Sidebar
        }
    );
    assert!(Projects::rename(&owner, request).await.is_err());
    assert_eq!(
        selection::for_chat(&service.database, owner.principal().user_id(), chat)
            .await
            .unwrap(),
        saved
    );
    assert!(events.try_recv().is_err());
}

#[cfg(unix)]
#[cfg(unix)]
#[tokio::test]
async fn revoked_project_open_cannot_register_or_select_a_directory() {
    use kanto_contracts::projects::ProjectTarget;

    let (folder, service, owner, _, _, _) = saved_project().await;
    let identity = owner.resources().store.identity();
    let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
    let session = identity.issue_session("owner", now).await.unwrap();
    let revoked =
        AuthenticatedCaller::from_session(owner.resources().clone(), session.token.clone())
            .await
            .unwrap();
    identity.revoke_session(&session.token).await.unwrap();

    let path = folder.join("another");
    std::fs::create_dir(&path).unwrap();
    let path = path.to_str().unwrap();
    assert!(Projects::register_for_caller(&revoked, path).await.is_err());
    assert!(
        selection::select_for_caller(&revoked, ProjectTarget::Directory(path.into()), None)
            .await
            .is_err()
    );
    assert!(service.selected(owner.principal()).await.unwrap().is_none());
    assert_eq!(service.list(owner.principal()).await.unwrap().len(), 1);
}

#[tokio::test]
#[cfg(unix)]
async fn forgotten_project_keeps_its_directory_and_can_be_registered_again() {
    use kanto_contracts::projects::ProjectTarget;
    let root = crate::storage::db::test_support::TestDirectory::new();
    let install = root.join("install");
    let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &install)
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&store.database, "owner").await;
    crate::storage::db::test_support::seed_user(&store.database, "other").await;
    let service = Projects::new(store.database.clone());
    let resources = crate::resources::RuntimeResources::from_store(store, &install).unwrap();
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let other = crate::identity::caller::test_support::caller(&resources, "other")
        .await
        .unwrap();
    let owner = caller.principal();
    let path = root.to_str().unwrap();
    let work = selection::select(
        &service.database,
        owner,
        ProjectTarget::Directory(path.into()),
        None,
    )
    .await
    .unwrap();
    let project = SavedProjectIdentity {
        project_id: work.record.unwrap().id,
        directory_id: work.directory.unwrap().id,
    };
    let request = ForgetProject {
        project: project.clone(),
        expected_visible: true,
    };
    assert!(Projects::forget_for_caller(&other, request.clone())
        .await
        .is_err());
    assert!(
        !Projects::forget_for_caller(&caller, request.clone())
            .await
            .unwrap()
            .visible
    );
    assert!(
        !Projects::forget_for_caller(&caller, request)
            .await
            .unwrap()
            .visible
    );
    assert!(service.list(owner).await.unwrap().is_empty());
    assert!(selection::list(&service.database, owner)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(service.selected(owner).await.unwrap(), None);
    assert!(service
        .open_frozen(owner.user_id(), &project.directory_id)
        .await
        .is_ok());
    assert_eq!(
        service.register(owner, path).await.unwrap().id,
        project.directory_id
    );
    assert_eq!(
        selection::list(&service.database, owner).await.unwrap()[0].id,
        project.project_id
    );
}

#[test]
#[cfg(unix)]
fn overlapping_directory_grants_cannot_publish_under_separate_root_locks() {
    let root = std::env::temp_dir().join(format!("kanto-overlap-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(root.join("child")).unwrap();
    std::fs::write(root.join("child/file"), "original").unwrap();
    let parent = Directory::at(&root).unwrap();
    let child = Directory::at(&root.join("child")).unwrap();
    let parent_lock = parent.mutation_lease().unwrap();
    let child_lock = child.mutation_lease().unwrap();
    assert!(parent
        .write_locked("child/file", "first", ExpectedFile::Content("original"))
        .is_err());
    child
        .write_locked("file", "second", ExpectedFile::Content("original"))
        .unwrap();
    drop(child_lock);
    assert!(parent
        .write_locked("child/file", "first", ExpectedFile::Content("original"))
        .is_err());
    assert_eq!(parent.read("child/file").unwrap(), "second");
    drop(parent_lock);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
#[cfg(unix)]
async fn frozen_project_is_authorized_and_cannot_follow_selection_or_symlinks() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let directory = crate::storage::db::test_support::TestDirectory::new();
    let root = directory.to_path_buf();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    for name in ["a", "b"] {
        std::fs::create_dir(root.join(name)).unwrap();
    }
    let store = crate::storage::installed::DurableStore::connect("sqlite::memory:")
        .await
        .unwrap();
    crate::storage::db::test_support::seed_user(&store.database, "owner").await;
    let service = Projects::new(store.database);
    let owner = Principal::verified("owner".into(), "admin".into());
    let other = Principal::verified("other".into(), "admin".into());
    let a = service
        .register(&owner, root.join("a").to_str().unwrap())
        .await
        .unwrap();
    let b = service
        .register(&owner, root.join("b").to_str().unwrap())
        .await
        .unwrap();
    let selected = selection::select(
        &service.database,
        &owner,
        kanto_contracts::projects::ProjectTarget::Registered(a.id.clone()),
        None,
    )
    .await
    .unwrap();
    assert_eq!(
        selected.directory.unwrap().record_id,
        selected.record.map(|p| p.id)
    );
    let frozen = service.open_frozen(owner.user_id(), &a.id).await.unwrap();
    selection::select(
        &service.database,
        &owner,
        kanto_contracts::projects::ProjectTarget::Registered(b.id.clone()),
        None,
    )
    .await
    .unwrap();
    frozen.write("nested/proof.txt", "frozen in A").unwrap();
    assert_eq!(frozen.read("nested/proof.txt").unwrap(), "frozen in A");
    assert!(!root.join("b/nested/proof.txt").exists());
    assert!(service.authorize(&other, &a.id).await.is_err());
    assert!(service.list(&other).await.unwrap().is_empty());
    symlink(root.join("b"), root.join("a/escape")).unwrap();
    assert!(frozen.write("escape/blocked.txt", "blocked").is_err());
    assert!(frozen.read("../b/blocked.txt").is_err());
    let range = read::PageRange::try_from(&kanto_contracts::tools::project::ReadFile {
        path: String::new(),
        offset: 1,
        limit: 1,
    })
    .unwrap();
    assert_eq!(
        frozen.read_page("nested/proof.txt", range).unwrap().content,
        "frozen in A"
    );
    for path in [
        "escape/blocked.txt",
        "../b/blocked.txt",
        "/etc/passwd",
        "nested",
    ] {
        assert!(frozen.read_page(path, range).is_err());
    }
    frozen
        .write("src/lib.rs", "alpha\nNeedle42 here\n")
        .unwrap();
    frozen.write("src/lib.py", "needle42 in python\n").unwrap();
    assert_eq!(
        frozen
            .read_page("src/lib.r", range)
            .unwrap_err()
            .to_string(),
        "File not found: src/lib.r."
    );
    frozen
        .write("src/public.txt.private-backup", "private")
        .unwrap();
    let missing = frozen
        .read_page("src/public.txt", range)
        .unwrap_err()
        .to_string();
    assert_eq!(missing, "File not found: src/public.txt.");
    assert!(!missing.contains("private-backup"));
    // Search must skip repository metadata created outside the file tools.
    std::fs::create_dir(root.join("a/.git")).unwrap();
    std::fs::write(root.join("a/.git/hidden.rs"), "Needle42 hidden\n").unwrap();
    frozen
        .write("node_modules/noise.rs", "Needle42 dependency\n")
        .unwrap();
    std::fs::write(root.join("a/src/binary.rs"), [0xff, 0, b'N']).unwrap();
    std::fs::write(root.join("b/secret.rs"), "Needle42 secret").unwrap();
    symlink(root.join("b/secret.rs"), root.join("a/src/link.rs")).unwrap();
    let found = frozen
        .find_files(&kanto_contracts::tools::project::FindFiles {
            pattern: "**/*.rs".into(),
            path: ".".into(),
            max_results: 500,
            max_depth: None,
        })
        .unwrap();
    assert!(found.contains("src/lib.rs"));
    assert!(
        !found.contains("hidden.rs") && !found.contains("noise.rs") && !found.contains("link.rs")
    );
    let searched = frozen
        .search_files(&kanto_contracts::tools::project::SearchFiles {
            pattern: "needle[0-9]+".into(),
            path: ".".into(),
            include: Some("*.rs".into()),
            max_results: 200,
            case_insensitive: true,
        })
        .unwrap();
    assert!(searched.contains("src/lib.rs:2:Needle42 here"));
    assert!(
        !searched.contains("lib.py")
            && !searched.contains("binary.rs")
            && !searched.contains("secret")
    );
    let searched_file = frozen
        .search_files(&kanto_contracts::tools::project::SearchFiles {
            pattern: "Needle42".into(),
            path: "src/lib.rs".into(),
            include: Some("*.rs".into()),
            max_results: 1,
            case_insensitive: false,
        })
        .unwrap();
    assert!(searched_file.contains("src/lib.rs:2:Needle42 here"));
    assert!(frozen
        .search_files(&kanto_contracts::tools::project::SearchFiles {
            pattern: "[".into(),
            path: ".".into(),
            include: None,
            max_results: 200,
            case_insensitive: false,
        })
        .is_err());
    assert!(frozen.write("/absolute", "blocked").is_err());
    std::fs::rename(root.join("a"), root.join("original-a")).unwrap();
    std::fs::create_dir(root.join("a")).unwrap();
    assert!(service.open_frozen(owner.user_id(), &a.id).await.is_err());
    // An already frozen directory descriptor still refers to the authorized resource.
    frozen.write("still-a.txt", "same directory").unwrap();
    assert!(root.join("original-a/still-a.txt").exists());
    drop(frozen);
    drop(service);
    drop(directory);
    assert!(!root.exists());
}

#[tokio::test]
async fn interactive_selection_rejects_non_admin_before_any_directory_work() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    let member = Principal::verified("member".into(), "member".into());
    let error = crate::projects::selection::select(
        &database,
        &member,
        kanto_contracts::projects::ProjectTarget::Default,
        None,
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("not authorized"), "{error}");
}

#[tokio::test]
#[cfg(unix)]
async fn agent_creation_keeps_selection_and_refuses_conflicts_and_revocation() {
    use crate::storage::db::test_support::{self, Fixture};
    use kanto_contracts::projects::ProjectTarget;
    let fixture = Fixture::sqlite().await;
    test_support::seed_user(&fixture.database, "owner").await;
    let owner = Principal::verified("owner".into(), "admin".into());
    let service = Projects::new(fixture.database.clone());
    service.migrate().await.unwrap();
    let first = fixture.root.join("first");
    let second = fixture.root.join("second");
    std::fs::create_dir(&first).unwrap();
    std::fs::create_dir(&second).unwrap();
    let selected = selection::select(
        &fixture.database,
        &owner,
        ProjectTarget::Create {
            title: "First".into(),
            path: first.to_str().unwrap().into(),
        },
        None,
    )
    .await
    .unwrap();
    create_project(
        &fixture.database,
        &owner,
        "Second",
        second.to_str().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(
        service.selected(&owner).await.unwrap(),
        selected.directory.map(|d| d.id)
    );
    assert!(create_project(
        &fixture.database,
        &owner,
        "Different",
        second.to_str().unwrap()
    )
    .await
    .is_err());
    assert_eq!(
        selection::list(&fixture.database, &owner)
            .await
            .unwrap()
            .len(),
        2
    );
    test_support::execute(
        &fixture.database,
        "update users set enabled=false where id='owner'",
    )
    .await
    .unwrap();
    assert!(create_project(
        &fixture.database,
        &owner,
        "Revoked",
        second.to_str().unwrap()
    )
    .await
    .unwrap_err()
    .to_string()
    .contains("no longer authorized"));
    std::fs::remove_dir_all(&fixture.root).unwrap();
}
