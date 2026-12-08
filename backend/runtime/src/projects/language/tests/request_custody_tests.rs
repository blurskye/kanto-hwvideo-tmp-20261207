//! Real disposable fake processes: close/replacement/borrowed stream retirement.
use super::*;
use fixture_server::{assert_stopped as stopped, control, join_stopped as joined, next, receipt};

fn pids(f: &Fixture) -> Vec<i32> {
    fixture_server::single_processes(&f.root.join("project"))
}
fn request(version: &DocumentVersion, server: &str) -> LanguageRequest {
    LanguageRequest {
        document: version.clone(),
        server_id: server.into(),
        request_id: "custody-request".into(),
        operation: LanguageOperation::Hover { offset: 0 },
    }
}
async fn config(f: &Fixture, id: &str, option: Option<&str>) {
    let mut config = f.fixture_config();
    config.id = id.into();
    if let Some(option) = option {
        config.args.push(option.into());
    }
    // Concurrent fake-process forks can momentarily inherit another thread's
    // CLOEXEC registry flock until exec. Only retry this exact pre-write busy
    // outcome; actual registration errors and expired waits still fail.
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            match lsp::register_server(&f.configuration_caller, config.clone()).await {
                Ok(_) => break,
                Err(error)
                    if error
                        .downcast_ref::<std::io::Error>()
                        .is_some_and(|error| error.kind() == std::io::ErrorKind::WouldBlock) =>
                {
                    tokio::task::yield_now().await
                }
                Err(error) => panic!("fake registry registration failed: {error:#}"),
            }
        }
    })
    .await
    .expect("fixture-only registry lease wait");
}
#[tokio::test]
async fn cancelled_close_retains_actual_server_until_it_is_joined() {
    let f = Fixture::new().await;
    f.install_fake();
    let version = f.open("main.rs", "close unsaved", "rust").await.document;
    let (document, pids) = f.cached_fake(&version).await;
    let mut attempts = control(&document).await;
    let caller = f.caller().await;
    let mut close = Box::pin(f.service.close(&caller, version));
    let stop = tokio::select! {
        result = &mut close => panic!("close reported before stop: {result:?}"),
        stop = next(&mut attempts) => stop,
    };
    assert!(f.service.documents.lock().unwrap().is_empty());
    assert_eq!(f.service.servers.available_permits(), 7);
    drop(close);
    assert!(std::path::Path::new(&format!("/proc/{}", pids[0])).exists());
    stop.send(true).unwrap();
    joined(&f.service).await;
    stopped(&pids).await;
    assert_eq!(f.service.servers.available_permits(), 8);
    // The stop was joined, so a later shutdown reports clean, and stays clean.
    assert!(f.service.shutdown().await.is_ok());
    assert!(f.service.shutdown().await.is_ok());
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
        "disk content\n"
    );
    std::fs::remove_dir_all(f.root).unwrap();
}

#[tokio::test]
async fn cancelled_replacement_keeps_old_process_and_never_spawns_the_new_server() {
    let f = Fixture::new().await;
    f.install_fake();
    config(&f, "replacement", None).await;
    let version = f
        .open("main.rs", "replacement unsaved", "rust")
        .await
        .document;
    let (document, original) = f.cached_fake(&version).await;
    let mut attempts = control(&document).await;
    let caller = f.caller().await;
    let mut replacing = Box::pin(f.service.lsp(&caller, request(&version, "replacement")));
    let stop = tokio::select! {
        result = &mut replacing => panic!("replacement reported before retirement: {result:?}"),
        stop = next(&mut attempts) => stop,
    };
    assert_eq!(
        pids(&f),
        original,
        "no replacement process before confirmation"
    );
    assert_eq!(f.service.servers.available_permits(), 7);
    drop(replacing);
    assert!(document.state.lock().await.server.is_none());
    stop.send(true).unwrap();
    joined(&f.service).await;
    stopped(&original).await;
    assert_eq!(pids(&f), original, "cancelled replacement must never spawn");
    assert_eq!(f.service.servers.available_permits(), 8);
    // Nothing was spawned or left running, so a later shutdown reports clean.
    assert!(f.service.shutdown().await.is_ok());
    std::fs::remove_dir_all(f.root).unwrap();
}

#[tokio::test]
async fn revoked_caller_during_replacement_retirement_cannot_start_another_process() {
    let f = Fixture::new().await;
    f.install_fake();
    config(&f, "replacement", None).await;
    let version = f
        .open("main.rs", "replacement unsaved", "rust")
        .await
        .document;
    let (document, original) = f.cached_fake(&version).await;
    let mut attempts = control(&document).await;
    let caller = f.caller().await;
    let replacing = f.service.lsp(&caller, request(&version, "replacement"));
    let revoke = async {
        let stop = next(&mut attempts).await;
        f.identity.revoke_session(&f.token).await.unwrap();
        stop.send(true).unwrap();
    };
    let (result, _) = tokio::join!(replacing, revoke);
    assert!(result.is_err());
    f.service.shutdown().await.unwrap();
    stopped(&original).await;
    assert_eq!(
        pids(&f),
        original,
        "retirement wait does not renew captured session authority"
    );
    assert_eq!(f.service.servers.available_permits(), 8);
    std::fs::remove_dir_all(f.root).unwrap();
}

#[tokio::test]
async fn dropped_request_during_initialize_or_operation_keeps_capacity_and_exact_lifecycle() {
    for initialize in [true, false] {
        let f = Fixture::new().await;
        f.install_fake();
        if initialize {
            config(&f, "fixture", Some("--stall-initialize")).await;
        }
        let version = f.open("main.rs", "STALL", "rust").await.document;
        let document = f
            .service
            .document(&f.caller().await, &version)
            .await
            .unwrap();
        let mut attempts = control(&document).await;
        let permits = f.service.servers.clone();
        let weak = Arc::downgrade(&f.service.lifecycle);
        let caller = f.caller().await;
        let mut running = Box::pin(f.service.lsp(&caller, request(&version, "fixture")));
        tokio::select! {
            result = &mut running => panic!("fake stall returned: {result:?}"),
            _ = receipt(&f.root, if initialize { "stalled-initialize" } else { "stalled" }) => {}
        }
        let physical = pids(&f);
        assert_eq!(permits.available_permits(), 7);
        drop(running); // Aborted/dropped ingress must use actual retirement.
        let stop = next(&mut attempts).await;
        assert!(document.state.lock().await.server.is_none());
        assert!(std::path::Path::new(&format!("/proc/{}", physical[0])).exists());
        f.service.lifecycle.request_stop();
        drop(f.configuration_caller);
        drop(f.resources);
        drop(f.service); // No composition handle remains to hold these leases.
        assert!(
            weak.upgrade().is_some(),
            "actual request retirement retains the supplied lifecycle"
        );
        assert_eq!(permits.available_permits(), 7);
        stop.send(true).unwrap();
        stopped(&physical).await;
        tokio::time::timeout(Duration::from_secs(3), async {
            while weak.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(permits.available_permits(), 8);
        assert_eq!(
            std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
            "disk content\n"
        );
        std::fs::remove_dir_all(f.root).unwrap();
    }
}

#[tokio::test]
async fn aborted_initialization_retains_real_installation_database_and_custody_leases() {
    use crate::resources::{InstallationLease, RuntimeResources};
    use crate::storage::db::{FileLease, StoreLease};
    // Do not allow an environment-selected real database to enter this fixture.
    assert!(std::env::var_os("KANTO_DATABASE_URL").is_none());
    let root =
        std::env::temp_dir().join(format!("kanto-language-installed-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let installation = root.join("installation");
    std::fs::create_dir(&installation).unwrap();
    let lock_path = installation.join("daemon.lock");
    let open_lock = || {
        std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .unwrap()
    };
    let lease = Arc::new(InstallationLease::try_lock(open_lock()).unwrap());
    let resources = RuntimeResources::open_exclusive(&installation, lease)
        .await
        .unwrap();
    let url = format!(
        "sqlite://{}",
        resources.store.sqlite_file().unwrap().display()
    );
    let custody_path = resources.credentials.path().to_owned();
    // Installed credential custody shares the canonical database's physical lease.
    assert_eq!(resources.store.sqlite_file(), Some(custody_path.as_path()));
    let database = resources.store.database.clone();
    let identity = resources.store.identity().clone();
    identity
        .create_initial_admin("owner", "Owner", "unused fixture PHC", 1)
        .await
        .unwrap();
    let session = identity
        .issue_session("owner", auth_now().unwrap())
        .await
        .unwrap();
    let principal = identity
        .authenticate(&session.token, auth_now().unwrap())
        .await
        .unwrap()
        .unwrap();
    let project = root.join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("main.rs"), "disk content\n").unwrap();
    let selected = Projects::new(database.clone())
        .register(&principal, project.to_str().unwrap())
        .await
        .unwrap();
    let scope = LanguageScope {
        runtime_id: "installed-fixture".into(),
        project_directory_id: selected.id,
        client_epoch: "fixture-epoch".into(),
        chat_id: None,
    };
    let service = LanguageService::new(
        scope.runtime_id.clone(),
        database,
        installation.clone(),
        resources.handles.lifecycle.clone(),
    );
    let configuration_caller = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token.clone(),
    )
    .await
    .unwrap();
    let f = Fixture {
        root,
        service,
        principal,
        identity,
        token: session.token,
        resources: resources.clone(),
        configuration_caller,
        scope,
    };
    fixture_server::register(&installation, &["--stall-initialize"]);
    let version = f.open("main.rs", "unsaved", "rust").await.document;
    let document = f
        .service
        .document(&f.caller().await, &version)
        .await
        .unwrap();
    let mut attempts = control(&document).await;
    let caller = f.caller().await;
    let mut running = Box::pin(f.service.lsp(&caller, request(&version, "fixture")));
    tokio::select! {
        result = &mut running => panic!("initialization stall returned: {result:?}"),
        _ = receipt(&f.root, "stalled-initialize") => {}
    }
    let physical = pids(&f);
    let permits = f.service.servers.clone();
    drop(running);
    let stop = next(&mut attempts).await;
    f.service.lifecycle.request_stop();
    drop(caller);
    drop(document);
    drop(f.identity);
    drop(f.configuration_caller);
    drop(f.resources);
    drop(f.service);
    drop(resources);
    assert_eq!(permits.available_permits(), 7);
    assert!(InstallationLease::try_lock(open_lock()).is_err());
    assert!(StoreLease::try_acquire(&url).await.is_err());
    assert!(FileLease::try_acquire(&custody_path).is_err());
    stop.send(true).unwrap();
    stopped(&physical).await;
    let reclaimed = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if let (Ok(installation), Ok(store)) = (
                InstallationLease::try_lock(open_lock()),
                StoreLease::try_acquire(&url).await,
            ) {
                assert!(store.covers_sqlite_file(&custody_path));
                break (installation, store);
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("only physically retired server releases every installed lease");
    assert_eq!(permits.available_permits(), 8);
    drop(reclaimed);
    assert_eq!(
        std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
        "disk content\n"
    );
    std::fs::remove_dir_all(f.root).unwrap();
}

#[tokio::test]
async fn malformed_initialize_retains_physical_server_until_explicit_stop_confirmation() {
    let f = Fixture::new().await;
    f.install_fake();
    config(&f, "fixture", Some("--bad-initialize")).await;
    let version = f.open("main.rs", "not sent", "rust").await.document;
    let document = f
        .service
        .document(&f.caller().await, &version)
        .await
        .unwrap();
    let mut attempts = control(&document).await;
    let result = f
        .service
        .lsp(&f.caller().await, request(&version, "fixture"))
        .await;
    assert!(result.is_err());
    let stop = next(&mut attempts).await;
    let physical = pids(&f);
    assert!(std::path::Path::new(&format!("/proc/{}", physical[0])).exists());
    assert_eq!(f.service.servers.available_permits(), 7);
    stop.send(true).unwrap();
    f.service.shutdown().await.unwrap();
    stopped(&physical).await;
    assert_eq!(f.service.servers.available_permits(), 8);
    std::fs::remove_dir_all(f.root).unwrap();
}

#[tokio::test]
async fn shutdown_observes_the_actual_stream_transferred_by_its_cancelled_active_request() {
    let f = Fixture::new().await;
    f.install_fake();
    let version = f.open("main.rs", "STALL", "rust").await.document;
    let document = f
        .service
        .document(&f.caller().await, &version)
        .await
        .unwrap();
    let mut attempts = control(&document).await;
    let caller = f.caller().await;
    let mut running = Box::pin(f.service.lsp(&caller, request(&version, "fixture")));
    tokio::select! {
        result = &mut running => panic!("operation stall returned: {result:?}"),
        _ = receipt(&f.root, "stalled") => {}
    }
    let physical = pids(&f);
    let mut shutdown = Box::pin(f.service.shutdown());
    std::future::poll_fn(|cx| {
        assert!(std::future::Future::poll(shutdown.as_mut(), cx).is_pending());
        std::task::Poll::Ready(())
    })
    .await;
    assert!(f.service.documents.lock().unwrap().is_empty());
    assert!(running
        .await
        .unwrap_err()
        .to_string()
        .contains("language server is stopping"));
    let stop = next(&mut attempts).await;
    std::future::poll_fn(|cx| {
        assert!(
            std::future::Future::poll(shutdown.as_mut(), cx).is_pending(),
            "drained editor document cannot certify its request-owned process"
        );
        std::task::Poll::Ready(())
    })
    .await;
    assert_eq!(f.service.servers.available_permits(), 7);
    assert!(std::path::Path::new(&format!("/proc/{}", physical[0])).exists());
    stop.send(true).unwrap();
    shutdown.await.unwrap();
    stopped(&physical).await;
    assert_eq!(f.service.servers.available_permits(), 8);
    f.service.shutdown().await.unwrap();
    std::fs::remove_dir_all(f.root).unwrap();
}

#[tokio::test]
async fn captured_cache_error_cannot_skip_any_physical_cleanup() {
    for shutdown in [true, false] {
        let f = Fixture::new().await;
        f.install_fake();
        let a = f.open("main.rs", "A", "rust").await.document;
        let b = f.open("two.rs", "B", "rust").await.document;
        let (_, a_pids) = f.cached_fake(&a).await;
        let (_, b_pids) = f.cached_fake(&b).await;
        assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _captured = f.service.captured.lock().unwrap();
            panic!("disposable captured-cache poison");
        }))
        .is_err());
        if !shutdown {
            f.identity.revoke_session(&f.token).await.unwrap();
        }
        let result = if shutdown {
            f.service.shutdown().await
        } else {
            f.service.maintenance().await
        };
        assert!(result
            .unwrap_err()
            .to_string()
            .contains("Captured syntax cache unavailable"));
        stopped(&a_pids).await;
        stopped(&b_pids).await;
        assert_eq!(f.service.servers.available_permits(), 8);
        assert!(
            f.service.shutdown().await.is_err(),
            "cache error cannot be clean on retry"
        );
        assert_eq!(
            std::fs::read_to_string(f.root.join("project/main.rs")).unwrap(),
            "disk content\n"
        );
        std::fs::remove_dir_all(f.root).unwrap();
    }
}
