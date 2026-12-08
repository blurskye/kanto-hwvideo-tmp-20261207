//! Scratch workspace, upload and Saved-copy behavior.
use super::*;
use crate::{
    attachments::service as attachments,
    identity::caller::{test_support::caller, AuthenticatedCaller},
    resources::RuntimeResources,
    storage::{
        db::{queries::projects::fixture_set_workspace_owner, test_support::Fixture},
        installed::DurableStore,
    },
};
use kanto_contracts::{
    attachments::{CopyAttachment, UploadAttachment},
    projects::PrepareChatWorkspace,
};

async fn fixture() -> (Fixture, RuntimeResources, AuthenticatedCaller) {
    let fixture = Fixture::sqlite().await;
    let store = DurableStore::from_test_database(fixture.database.clone(), fixture.root.clone());
    store
        .identity()
        .create_initial_admin("owner", "owner", "fixture", 1)
        .await
        .unwrap();
    let resources = RuntimeResources::from_store(store, &fixture.root).unwrap();
    let caller = caller(&resources, "owner").await.unwrap();
    (fixture, resources, caller)
}

#[tokio::test]
async fn upload_reuses_workspace_after_reconnect_and_saved_copy_keeps_original() {
    let (fixture, resources, caller) = fixture().await;
    let request = PrepareChatWorkspace {
        operation_id: "files-first".into(),
        chat_id: 0,
    };
    let workspace = prepare(&resources, &caller, request.clone()).await.unwrap();
    assert!(workspace.chat_id > 0);
    assert_eq!(
        prepare(&resources, &caller, request.clone()).await.unwrap(),
        workspace
    );
    assert_eq!(
        read(&resources, &caller, workspace.chat_id).await.unwrap(),
        Some(workspace.clone())
    );
    assert!(Projects::new(fixture.database.clone())
        .list(caller.principal())
        .await
        .unwrap()
        .is_empty());
    assert!(Projects::new(fixture.database.clone())
        .selected(caller.principal())
        .await
        .unwrap()
        .is_none());
    let original = crate::attachments::tests::upload(
        &fixture.database,
        &resources.data_dir,
        &resources.handles.blobs,
        caller.principal(),
        UploadAttachment {
            project_directory_id: workspace.directory_id.clone(),
            chat_id: Some(workspace.chat_id),
            name: "notes.txt".into(),
            content_type: "text/plain".into(),
            data_base64: "a2VlcA==".into(),
        },
    )
    .await
    .unwrap();
    let saved = attachments::list(
        &fixture.database,
        caller.principal(),
        &workspace.directory_id,
        None,
    )
    .await
    .unwrap();
    assert_eq!(saved, vec![original.clone()]);
    let path = fixture.root.join("destination");
    std::fs::create_dir(&path).unwrap();
    let destination = Projects::new(fixture.database.clone())
        .register(caller.principal(), path.to_str().unwrap())
        .await
        .unwrap();
    let copy_request = CopyAttachment {
        source_directory_id: workspace.directory_id.clone(),
        id: original.file.id.clone(),
        target_directory_id: destination.id.clone(),
    };
    fixture_set_workspace_owner(&fixture.database, &destination.id, "withdrawn")
        .await
        .unwrap();
    let refused = attachments::copy(&resources, &caller, copy_request.clone())
        .await
        .unwrap_err();
    assert!(matches!(
        refused.downcast_ref::<crate::attachments::Failure>(),
        Some(crate::attachments::Failure::Forbidden)
    ));
    // Independently exercise the same writer check without the early service lookup.
    let mut tx = fixture.database.write_transaction().await.unwrap();
    let refused = crate::storage::db::queries::attachments::copy_in(
        &mut tx,
        caller.principal().user_id(),
        &copy_request,
        "fixture-copy",
    )
    .await
    .unwrap_err();
    assert!(matches!(
        refused.downcast_ref::<crate::attachments::Failure>(),
        Some(crate::attachments::Failure::Forbidden)
    ));
    tx.rollback().await.unwrap();

    fixture_set_workspace_owner(
        &fixture.database,
        &destination.id,
        caller.principal().user_id(),
    )
    .await
    .unwrap();
    assert!(
        attachments::list(&fixture.database, caller.principal(), &destination.id, None)
            .await
            .unwrap()
            .is_empty()
    );

    let copied = attachments::copy(&resources, &caller, copy_request.clone())
        .await
        .unwrap();
    assert_ne!(copied.file.id, original.file.id);
    assert_eq!(copied.sha256, original.sha256);
    assert_eq!(
        attachments::copy(&resources, &caller, copy_request)
            .await
            .unwrap(),
        copied
    );
    assert_eq!(
        attachments::scoped(
            &fixture.database,
            caller.principal(),
            &workspace.directory_id,
            &original.file.id
        )
        .await
        .unwrap(),
        original
    );
    assert!(attachments::scoped(
        &fixture.database,
        caller.principal(),
        &destination.id,
        &original.file.id
    )
    .await
    .is_err());
    let (size, bytes) = attachments::read_bytes(
        &fixture.database,
        &resources.data_dir,
        &resources.handles.blobs,
        caller.principal(),
        &destination.id,
        &copied.file.id,
        0,
    )
    .await
    .unwrap();
    assert_eq!(size, 4);
    assert_eq!(bytes, b"keep");
    assert_eq!(
        attachments::list(&fixture.database, caller.principal(), &destination.id, None)
            .await
            .unwrap(),
        vec![copied]
    );
    // Reconnecting as the same owner must not create another workspace.
    let another = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    assert_eq!(
        prepare(&resources, &another, request.clone())
            .await
            .unwrap(),
        workspace
    );
    assert!(prepare(
        &resources,
        &another,
        PrepareChatWorkspace {
            operation_id: request.operation_id,
            chat_id: workspace.chat_id,
        }
    )
    .await
    .is_err());
    let pool = fixture.database.sqlite_pool().unwrap();
    let runs: i64 = sqlx::query_scalar("select count(*) from agent_runs")
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(
        runs, 0,
        "preparing files and copying never start a model run"
    );
    let report = resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await;
    assert!(report.clean());
}

#[tokio::test]
async fn project_chat_cannot_acquire_scratch() {
    let (fixture, resources, caller) = fixture().await;
    let path = fixture.root.join("project");
    std::fs::create_dir(&path).unwrap();
    let selection = crate::projects::selection::select(
        &fixture.database,
        caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(path.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    let chat = crate::conversations::service::create_chat_in_project(
        &fixture.database,
        "Project chat",
        Some(selection.record.unwrap().id),
    )
    .await
    .unwrap();
    assert!(prepare(
        &resources,
        &caller,
        PrepareChatWorkspace {
            operation_id: "files-project".into(),
            chat_id: chat
        }
    )
    .await
    .is_err());
    let report = resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await;
    assert!(report.clean());
}

#[tokio::test]
async fn a_projectless_bot_chat_is_asked_to_choose_a_project_without_creating_scratch() {
    let (fixture, resources, caller) = fixture().await;
    let bot = crate::bots::create(
        &fixture.database,
        caller.principal(),
        &kanto_contracts::bots::NewBot {
            name: "Reviewer".into(),
            icon: "agent".into(),
            agent_id: "agent".into(),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let chat = crate::conversations::service::create_chat(&fixture.database, "Bot chat")
        .await
        .unwrap();
    crate::bots::chat_bots::add(&fixture.database, caller.principal(), chat, &bot.id)
        .await
        .unwrap();
    let error = prepare(
        &resources,
        &caller,
        PrepareChatWorkspace {
            operation_id: "files-bot".into(),
            chat_id: chat,
        },
    )
    .await
    .unwrap_err();
    assert!(error.is::<crate::projects::selection::InvalidProjectInput>());
    assert!(read(&resources, &caller, chat).await.unwrap().is_none());
    assert!(resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await
        .clean());
}

async fn assert_single_scratch(fixture: &Fixture, resources: &RuntimeResources) {
    // The database fixture already contains its initial chat.
    for (query, expected) in [
        ("select count(*) from workspaces", 1),
        ("select count(*) from scratch_folders", 1),
        ("select count(*) from chats", 2),
    ] {
        let count: i64 = sqlx::query_scalar(query)
            .fetch_one(fixture.database.sqlite_pool().unwrap())
            .await
            .unwrap();
        assert_eq!(count, expected, "unexpected count for {query}");
    }
    assert_eq!(
        std::fs::read_dir(resources.data_dir.join("scratch"))
            .unwrap()
            .count(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_new_chat_preparations_remove_the_unused_folder() {
    let (fixture, resources, caller) = fixture().await;
    let request = PrepareChatWorkspace {
        operation_id: "concurrent-files".into(),
        chat_id: 0,
    };
    let (first, second) = tokio::join!(
        prepare(&resources, &caller, request.clone()),
        prepare(&resources, &caller, request),
    );
    assert_eq!(first.unwrap(), second.unwrap());
    assert_single_scratch(&fixture, &resources).await;
    assert!(resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await
        .clean());
}

#[tokio::test]
async fn unused_cleanup_preserves_files_and_bound_workspaces() {
    let (fixture, resources, caller) = fixture().await;
    let directory = chat_folder(
        &fixture.database,
        &resources.data_dir,
        caller.principal(),
        0,
    )
    .await
    .unwrap();
    let path = Projects::new(fixture.database.clone())
        .frozen_root("owner", &directory)
        .await
        .unwrap();
    std::fs::write(path.join("keep.txt"), "user data").unwrap();
    remove_unused(&fixture.database, caller.principal(), &directory)
        .await
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(path.join("keep.txt")).unwrap(),
        "user data"
    );
    std::fs::remove_file(path.join("keep.txt")).unwrap();
    let chat = crate::conversations::service::create_chat(&fixture.database, "Files")
        .await
        .unwrap();
    let mut tx = fixture.database.write_transaction().await.unwrap();
    chat_tools::attach_scratch(&mut tx, &directory, chat)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    remove_unused(&fixture.database, caller.principal(), &directory)
        .await
        .unwrap();
    assert!(path.is_dir());
    assert_single_scratch(&fixture, &resources).await;
    assert!(resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await
        .clean());
}

/// Simultaneous file/run/media preparations must capture the same folder before
/// either starts freezing instructions or grants.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_preparations_of_an_existing_chat_return_its_same_folder() {
    let (fixture, resources, caller) = fixture().await;
    let chat = crate::conversations::service::create_chat(&fixture.database, "Shared files")
        .await
        .unwrap();
    let (first, second) = tokio::join!(
        chat_folder(
            &fixture.database,
            &resources.data_dir,
            caller.principal(),
            chat
        ),
        chat_folder(
            &fixture.database,
            &resources.data_dir,
            caller.principal(),
            chat
        ),
    );
    let first = first.unwrap();
    assert_eq!(first, second.unwrap());
    let bound = read(&resources, &caller, chat).await.unwrap().unwrap();
    assert_eq!(bound.directory_id, first);
    assert_single_scratch(&fixture, &resources).await;
    assert!(Projects::new(fixture.database.clone())
        .list(caller.principal())
        .await
        .unwrap()
        .is_empty());
    let report = resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await;
    assert!(report.clean());
}

#[cfg(unix)]
fn mode(path: &std::path::Path) -> u32 {
    use std::os::unix::fs::PermissionsExt;
    std::fs::symlink_metadata(path)
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

#[cfg(unix)]
#[test]
fn the_temp_folder_is_shared_and_each_chat_folder_is_private() {
    assert_eq!(
        temp_root(),
        std::env::temp_dir().canonicalize().unwrap().join("kanto")
    );
    let temp = tempfile::tempdir().unwrap();
    let parent = temp.path().join("kanto");
    ensure_parent(&parent).unwrap();
    ensure_parent(&parent).unwrap();
    assert_eq!(mode(&parent), 0o1777);
    let chat = parent.join(uuid::Uuid::new_v4().simple().to_string());
    create_private(&chat).unwrap();
    assert_eq!(mode(&chat), 0o700);
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&parent, &link).unwrap();
    assert!(ensure_parent(&link).is_err());
}

#[cfg(unix)]
#[test]
fn copying_a_folder_keeps_files_folders_and_links_as_they_are() {
    let temp = tempfile::tempdir().unwrap();
    let (from, to) = (temp.path().join("from"), temp.path().join("to"));
    std::fs::create_dir_all(from.join("inner")).unwrap();
    std::fs::write(from.join("inner/notes.txt"), "kept").unwrap();
    std::os::unix::fs::symlink("inner/notes.txt", from.join("link")).unwrap();
    std::fs::create_dir(&to).unwrap();
    copy_tree(&from, &to).unwrap();
    assert_eq!(
        std::fs::read_to_string(to.join("inner/notes.txt")).unwrap(),
        "kept"
    );
    assert_eq!(
        std::fs::read_link(to.join("link")).unwrap(),
        std::path::PathBuf::from("inner/notes.txt")
    );
}

/// Upgrade step: folders made in `<data>/scratch` move into the temp folder with
/// their files, and a move cut short after the rename is finished, not redone.
#[cfg(unix)]
#[tokio::test]
async fn upgrade_moves_data_folders_into_the_temp_folder_with_their_files() {
    let (fixture, resources, caller) = fixture().await;
    let projects = Projects::new(fixture.database.clone());
    let mut folders = Vec::new();
    for title in ["First", "Second"] {
        let chat = crate::conversations::service::create_chat(&fixture.database, title)
            .await
            .unwrap();
        let directory = chat_folder(
            &fixture.database,
            &resources.data_dir,
            caller.principal(),
            chat,
        )
        .await
        .unwrap();
        let old = projects.frozen_root("owner", &directory).await.unwrap();
        std::fs::write(old.join("keep.txt"), title).unwrap();
        folders.push((chat, directory, old));
    }
    let parent = resources.data_dir.join("temp-kanto");
    std::fs::create_dir(&parent).unwrap();
    // The first folder was renamed by a run that stopped before saving its new place.
    let (_, _, first_old) = &folders[0];
    std::fs::rename(first_old, parent.join(first_old.file_name().unwrap())).unwrap();

    move_folders(&fixture.database, &resources.data_dir, &parent)
        .await
        .unwrap();
    for ((chat, directory, old), title) in folders.iter().zip(["First", "Second"]) {
        let moved = projects.frozen_root("owner", directory).await.unwrap();
        assert_eq!(moved, parent.join(old.file_name().unwrap()));
        assert_eq!(
            std::fs::read_to_string(moved.join("keep.txt")).unwrap(),
            title
        );
        assert_eq!(mode(&moved), 0o700);
        assert!(!old.exists());
        assert_eq!(
            read(&resources, &caller, *chat)
                .await
                .unwrap()
                .unwrap()
                .path,
            moved.to_str().unwrap()
        );
    }
    assert_eq!(mode(&parent), 0o1777);
    assert!(!resources.data_dir.join("scratch").exists());

    // Running it again leaves every folder where it is.
    move_folders(&fixture.database, &resources.data_dir, &parent)
        .await
        .unwrap();
    for (_, directory, old) in &folders {
        assert_eq!(
            projects.frozen_root("owner", directory).await.unwrap(),
            parent.join(old.file_name().unwrap())
        );
    }
    assert!(resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await
        .clean());
}

/// The system temp folder is emptied on restart: the chat keeps its folder's place.
#[cfg(unix)]
#[tokio::test]
async fn a_temp_folder_emptied_by_a_restart_is_made_again_in_place() {
    let (fixture, resources, caller) = fixture().await;
    let workspace = prepare(
        &resources,
        &caller,
        PrepareChatWorkspace {
            operation_id: "before-restart".into(),
            chat_id: 0,
        },
    )
    .await
    .unwrap();
    let path = std::path::Path::new(&workspace.path);
    assert_eq!(mode(path), 0o700);

    std::fs::remove_dir(path).unwrap();
    assert_eq!(
        read(&resources, &caller, workspace.chat_id).await.unwrap(),
        Some(workspace.clone())
    );
    assert_eq!(mode(path), 0o700);

    std::fs::remove_dir(path).unwrap();
    let again = PrepareChatWorkspace {
        operation_id: "after-restart".into(),
        chat_id: workspace.chat_id,
    };
    assert_eq!(
        prepare(&resources, &caller, again).await.unwrap(),
        workspace
    );

    std::fs::remove_dir(path).unwrap();
    assert_eq!(
        chat_folder(
            &fixture.database,
            &resources.data_dir,
            caller.principal(),
            workspace.chat_id
        )
        .await
        .unwrap(),
        workspace.directory_id
    );
    Projects::new(fixture.database.clone())
        .frozen_root("owner", &workspace.directory_id)
        .await
        .unwrap();
    assert_single_scratch(&fixture, &resources).await;
    assert!(resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await
        .clean());
}
