use super::*;
fn config() -> LspServerConfig {
    LspServerConfig {
        id: "fixture".into(),
        language_id: "rust".into(),
        command: std::env::current_exe().unwrap().display().to_string(),
        args: vec!["--fixture-arg".into()],
        env: [(
            "FIXTURE_SECRET".into(),
            "disposable-not-a-credential".into(),
        )]
        .into(),
        file_extensions: vec!["rs".into()],
    }
}
#[tokio::test]
async fn registration_authority_limits_and_protected_roundtrip() {
    use crate::{resources::RuntimeResources, storage::installed::DurableStore};

    let root = std::env::temp_dir().join(format!("kanto-lsp-registry-{}", uuid::Uuid::new_v4()));
    fs::create_dir(&root).unwrap();
    let store = DurableStore::connect_at("sqlite::memory:", &root)
        .await
        .unwrap();
    let identity = store.identity().clone();
    identity
        .create_initial_admin("owner", "owner", "fixture", 1)
        .await
        .unwrap();
    sqlx::query(
        "insert into users(id, username, role, enabled, created_at, updated_at)
         values('member', 'member', 'member', true, 0, 0)",
    )
    .execute(store.database.sqlite_pool().unwrap())
    .await
    .unwrap();
    let resources = RuntimeResources::from_store(store, &root).unwrap();
    let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
    let member = identity.issue_session("member", now).await.unwrap();
    assert!(
        AuthenticatedCaller::from_session(resources.clone(), member.token)
            .await
            .is_err()
    );
    assert!(!registry_path(&root).exists());
    let session = identity.issue_session("owner", now).await.unwrap();
    let caller = AuthenticatedCaller::from_session(resources, session.token.clone())
        .await
        .unwrap();
    register_server(&caller, config()).await.unwrap();
    let saved = read_registry(&root).unwrap().pop().unwrap();
    assert_eq!(saved.env, config().env);
    assert_eq!(saved.args, config().args);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            fs::metadata(registry_path(&root))
                .unwrap()
                .permissions()
                .mode()
                & 0o777,
            0o600
        );
    }
    let mut unsafe_config = config();
    unsafe_config.command = "project-owned-relative-executable".into();
    assert!(register_server(&caller, unsafe_config).await.is_err());
    let mut broken = saved.clone();
    broken.env.insert("PATH".into(), "relative".into());
    for invalid in [vec![saved.clone(), saved.clone()], vec![broken]] {
        fs::write(registry_path(&root), serde_json::to_vec(&invalid).unwrap()).unwrap();
        assert!(read_registry(&root).is_err());
        register_server(&caller, saved.clone()).await.unwrap();
        assert_eq!(read_registry(&root).unwrap(), vec![saved.clone()]);
    }

    let mut legacy = saved.clone();
    legacy.language_id = "c++".into();
    assert!(register_server(&caller, legacy.clone()).await.is_err());
    fs::write(registry_path(&root), serde_json::to_vec(&[legacy]).unwrap()).unwrap();
    upgrade_registry(&root).unwrap();
    let mut upgraded = saved;
    upgraded.language_id = "cpp".into();
    assert_eq!(read_registry(&root).unwrap(), vec![upgraded.clone()]);

    identity.revoke_session(&session.token).await.unwrap();
    let mut replacement = upgraded.clone();
    replacement.args.clear();
    assert!(register_server(&caller, replacement).await.is_err());
    assert_eq!(read_registry(&root).unwrap(), vec![upgraded]);
    fs::remove_dir_all(root).unwrap();
}

#[cfg(unix)]
#[test]
fn known_servers_are_found_only_as_executables_on_absolute_search_path_entries() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!(
        "kanto-known-servers-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let server = dir.join("kanto-test-language-server");
    std::fs::write(&server, "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(&server, std::fs::Permissions::from_mode(0o755)).unwrap();
    let inert = dir.join("kanto-test-inert-file");
    std::fs::write(&inert, "not a program\n").unwrap();
    let relative_dir = tempfile::tempdir_in(".").unwrap();
    let relative_path = Path::new(relative_dir.path().file_name().unwrap());
    let relative_name = format!("kanto-relative-server-{:032x}", rand::random::<u128>());
    let relative_server = relative_dir.path().join(&relative_name);
    fs::write(&relative_server, "#!/bin/sh\n").unwrap();
    fs::set_permissions(&relative_server, fs::Permissions::from_mode(0o755)).unwrap();
    let search_path = std::env::join_paths([dir.as_path(), relative_path]).unwrap();
    assert_eq!(find_on_path(&relative_name, &search_path), None);
    assert_eq!(
        find_on_path("kanto-test-language-server", &search_path),
        Some(server)
    );
    assert_eq!(find_on_path("kanto-test-inert-file", &search_path), None);
    assert_eq!(find_on_path("kanto-test-missing", &search_path), None);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn an_empty_pull_takes_the_report_pushed_for_the_same_version() {
    // rust-analyzer answers a pull with nothing and publishes the error as a notification.
    assert_eq!(
        pulled_messages(&["--pull", "--push", "--empty-pull"]).await,
        ["oops"]
    );
    // A nonempty pull takes precedence over the push for the same version.
    assert_eq!(pulled_messages(&["--pull", "--push"]).await, ["pull: oops"]);
}

#[cfg(target_os = "linux")]
async fn opened_fixture(flags: &[&str]) -> (DocumentServer, PathBuf) {
    use std::os::unix::fs::MetadataExt;
    let dir =
        std::env::temp_dir().join(format!("kanto-lsp-fixture-{:032x}", rand::random::<u128>()));
    fs::create_dir_all(&dir).unwrap();
    crate::projects::language::fixture_server::register(&dir, flags);
    let config = read_registry(&dir).unwrap().pop().unwrap();
    let metadata = fs::metadata(&dir).unwrap();
    let directory = crate::projects::Directory::open(
        dir.to_str().unwrap(),
        &metadata.dev().to_string(),
        &metadata.ino().to_string(),
    )
    .unwrap();
    let root = ProjectRoot::new(dir.clone(), &directory).unwrap();
    let mut server = DocumentServer::spawn(&config, root, "main.rs", "rust", 1).unwrap();
    server.initialize("rust", "oops").await.unwrap();
    (server, dir)
}

#[cfg(target_os = "linux")]
async fn operate(
    server: &mut DocumentServer,
    operation: &kanto_contracts::projects::language::LanguageOperation,
) -> kanto_contracts::projects::language::LanguageResult {
    use kanto_contracts::projects::language::{DocumentVersion, LanguageScope};
    let document = DocumentVersion {
        scope: LanguageScope {
            runtime_id: "test-runtime".into(),
            project_directory_id: "test-project".into(),
            client_epoch: "test-epoch".into(),
            chat_id: None,
        },
        document_id: "test-document".into(),
        revision: 1,
    };
    let read: ReadFile = std::sync::Arc::new(|_| anyhow::bail!("no other file is read"));
    let allowed = |_: &str| true;
    server
        .operation(
            &document,
            "main.rs",
            "oops",
            CheckedOperation::new(operation, "oops").unwrap(),
            &read,
            &allowed,
        )
        .await
        .unwrap()
}

#[cfg(target_os = "linux")]
async fn pulled_messages(flags: &[&str]) -> Vec<String> {
    use kanto_contracts::projects::language::{LanguageOperation, LanguageResult};
    let (mut server, dir) = opened_fixture(flags).await;
    let result = operate(&mut server, &LanguageOperation::Diagnostics).await;
    server.stop().await.unwrap();
    fs::remove_dir_all(&dir).unwrap();
    match result {
        LanguageResult::Diagnostics { items, .. } => {
            items.into_iter().map(|item| item.message).collect()
        }
        other => panic!("expected diagnostics, got {other:?}"),
    }
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn a_save_reaches_only_a_server_that_asks_for_it() {
    use kanto_contracts::projects::language::LanguageOperation;
    // A hover after the save is answered after the server has read the save, so the receipt is
    // there or it never will be.
    let (mut quiet, quiet_dir) = opened_fixture(&["--push"]).await;
    quiet.saved("oops").await.unwrap();
    operate(&mut quiet, &LanguageOperation::Hover { offset: 0 }).await;
    assert!(!quiet_dir.join("saved.json").exists());
    quiet.stop().await.unwrap();
    fs::remove_dir_all(&quiet_dir).unwrap();

    for flags in [&["--save"][..], &["--save", "--include-text"][..]] {
        let (mut asks, asks_dir) = opened_fixture(flags).await;
        asks.saved("oops").await.unwrap();
        operate(&mut asks, &LanguageOperation::Hover { offset: 0 }).await;
        let receipt: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(asks_dir.join("saved.json")).unwrap())
                .unwrap();
        let uri = url::Url::from_file_path(asks_dir.join("main.rs")).unwrap();
        assert_eq!(receipt["textDocument"]["uri"], uri.as_str());
        if flags.contains(&"--include-text") {
            assert_eq!(receipt["text"], "oops");
        } else {
            assert!(receipt.get("text").is_none());
        }
        asks.stop().await.unwrap();
        fs::remove_dir_all(&asks_dir).unwrap();
    }
}
