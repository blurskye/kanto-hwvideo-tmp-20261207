//! Disposable composition fixtures. No registry server/provider is launched.
mod ingress;
use super::*;
use crate::test_directory::TestDirectory;
use dioxus::server::axum::{
    body::{to_bytes, Body},
    extract::Extension,
    http::Request,
    routing::get,
};
use kanto_contracts::projects::language::*;
use kanto_runtime::{
    projects::{language::LiveLanguageCaller, selection},
    storage::installed::DurableStore,
};
use tower::ServiceExt;

async fn fixture() -> (
    TestDirectory,
    RuntimeResources,
    HttpState,
    LiveLanguageCaller,
    String,
) {
    let root = TestDirectory::new("kanto-language-composition");
    let project = root.join("project");
    std::fs::create_dir(&project).unwrap();
    std::fs::write(project.join("a.rs"), "fn saved() {}\n").unwrap();
    let store = DurableStore::connect_at("sqlite::memory:", &root)
        .await
        .unwrap();
    let hash = store
        .identity()
        .hash_password("fixture-only")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", &hash, 1)
        .await
        .unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let principal = store
        .identity()
        .authenticate(&session.token, now)
        .await
        .unwrap()
        .unwrap();
    let selected = selection::select(
        &store.database,
        &principal,
        kanto_contracts::projects::ProjectTarget::Directory(project.to_string_lossy().into_owned()),
        None,
    )
    .await
    .unwrap();
    let resources = RuntimeResources::from_store(store, &root).unwrap();
    let security = HttpState::new(
        &resources.store,
        root.to_path_buf(),
        "http://localhost:4178",
    )
    .unwrap();
    let caller = LiveLanguageCaller::from_session(
        security.runtime_id.clone(),
        resources.store.identity().clone(),
        session.token,
    )
    .await
    .unwrap();
    (
        root,
        resources,
        security,
        caller,
        selected.directory.unwrap().id,
    )
}
#[tokio::test]
async fn supplied_router_clones_and_private_ingress_share_one_real_parser_instance() {
    let (_root, resources, security, caller, grant) = fixture().await;
    let owner = LanguageRuntime::new(&resources, &security).unwrap();
    assert!(LanguageRuntime::new(&resources, &security).is_err());
    assert!(Arc::ptr_eq(
        &owner.0.owner,
        resources.handles.language.get().unwrap()
    ));
    let shared = owner.clone();
    assert!(Arc::ptr_eq(&owner.0.owner, &shared.0.owner));
    assert!(Arc::ptr_eq(
        &owner.0.lifecycle,
        &resources.handles.lifecycle
    ));
    let document = owner
        .0
        .owner
        .open(
            &caller,
            OpenDocument {
                scope: LanguageScope {
                    runtime_id: security.runtime_id.clone(),
                    project_directory_id: grant,
                    client_epoch: "fixture-epoch".into(),
                    chat_id: None,
                },
                path: "a.rs".into(),
                language: "rust".into(),
                revision: 3,
                content: "fn unsaved() {}\n".into(),
            },
        )
        .await
        .unwrap();
    let version = shared
        .0
        .owner
        .change(
            &caller,
            ChangeDocument {
                document: document.document.clone(),
                next_revision: 4,
                edits: vec![TextEdit {
                    range: ByteRange { start: 3, end: 10 },
                    text: "retained".into(),
                }],
            },
        )
        .await
        .unwrap();
    let expected = owner.0.owner.clone();
    let routes = Router::new().route(
        "/owner-probe",
        get(move |Extension(actual): Extension<Arc<LanguageService>>| {
            let expected = expected.clone();
            async move { axum::Json(Arc::ptr_eq(&expected, &actual)) }
        }),
    );
    let application = owner.attach(routes);
    // The actual router is what HTTP, Iroh application RPC and in-process SSR
    // clone. No selected-runtime singleton or request-local service is used.
    for ingress in [application.clone(), application.clone(), application] {
        let response = ingress
            .oneshot(
                Request::builder()
                    .uri("/owner-probe")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(response.status(), axum::http::StatusCode::OK);
        assert_eq!(
            &to_bytes(response.into_body(), 32).await.unwrap()[..],
            b"true"
        );
    }
    let syntax = shared
        .0
        .owner
        .syntax(
            &caller,
            SyntaxRequest {
                document: version.clone(),
                range: ByteRange { start: 0, end: 17 },
            },
        )
        .await
        .unwrap();
    assert_eq!(syntax.document, version);
    assert_eq!(syntax.support, SyntaxSupport::TreeSitter);
    assert_eq!(
        std::fs::read_to_string(resources.data_dir.join("project/a.rs")).unwrap(),
        "fn saved() {}\n",
        "parser changes cannot save"
    );
    resources.handles.lifecycle.request_stop();
    owner.shutdown(Duration::from_secs(2)).await.unwrap();
    let report = resources.shutdown_owned_work(Duration::from_secs(2)).await;
    assert!(report.clean());
    assert!(owner
        .0
        .owner
        .syntax(
            &caller,
            SyntaxRequest {
                document: version,
                range: ByteRange { start: 0, end: 1 }
            }
        )
        .await
        .is_err());
}
#[tokio::test]
async fn missing_extension_fails_closed_and_isolated_installations_do_not_share_owner() {
    let (_root_a, a, security_a, _, _) = fixture().await;
    let (_root_b, b, security_b, _, _) = fixture().await;
    let owner_a = LanguageRuntime::new(&a, &security_a).unwrap();
    let owner_b = LanguageRuntime::new(&b, &security_b).unwrap();
    assert!(!Arc::ptr_eq(&owner_a.0.owner, &owner_b.0.owner));
    assert!(
        LanguageRuntime::new(&a, &security_b).is_err(),
        "mismatched installation cannot compose"
    );
    let missing = Router::new().route(
        "/probe",
        get(|Extension(_): Extension<Arc<LanguageService>>| async { "unexpected" }),
    );
    let response = missing
        .oneshot(
            Request::builder()
                .uri("/probe")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        response.status(),
        axum::http::StatusCode::INTERNAL_SERVER_ERROR
    );
}
#[tokio::test]
async fn timed_out_maintenance_cleanup_cannot_become_clean_on_retry() {
    let (_root, resources, security, _, _) = fixture().await;
    let owner = LanguageRuntime::new(&resources, &security).unwrap();
    owner.start().unwrap();
    // Keep the real maintenance owner alive without signalling runtime stop.
    // The cleanup deadline must not detach it and forget an unclean result.
    assert!(owner.shutdown(Duration::from_millis(20)).await.is_err());
    resources.handles.lifecycle.request_stop();
    let report = resources.shutdown_owned_work(Duration::from_secs(2)).await;
    assert_eq!(report.unjoined, 0);
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert!(
        owner
            .clone()
            .shutdown(Duration::from_secs(2))
            .await
            .is_err(),
        "a retry cannot erase an unconfirmed cleanup"
    );
}

#[tokio::test]
async fn forced_maintenance_cleanup_cannot_become_clean_on_retry() {
    let (_root, resources, security, _, _) = fixture().await;
    let owner = LanguageRuntime::new(&resources, &security).unwrap();
    owner.start().unwrap();
    owner.0.maintenance.lock().await.as_ref().unwrap().abort();
    resources.handles.lifecycle.request_stop();
    assert!(owner.shutdown(Duration::from_secs(2)).await.is_err());
    let report = resources.shutdown_owned_work(Duration::from_secs(2)).await;
    assert_eq!(report.unjoined, 0);
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert!(
        owner
            .clone()
            .shutdown(Duration::from_secs(2))
            .await
            .is_err(),
        "a forced join cannot become clean on another clone"
    );
}

#[tokio::test]
async fn concurrent_cleanup_clones_cannot_skip_the_pending_owner() {
    let (_root, resources, security, _, _) = fixture().await;
    let owner = LanguageRuntime::new(&resources, &security).unwrap();
    owner.start().unwrap();
    let mut abandoned = Box::pin(owner.shutdown(Duration::from_secs(2)));
    assert!(futures_util::poll!(&mut abandoned).is_pending());
    drop(abandoned);
    assert!(owner.0.maintenance.lock().await.is_some());

    let other = owner.clone();
    let (first, second) = tokio::join!(
        owner.shutdown(Duration::from_millis(20)),
        other.shutdown(Duration::from_millis(20)),
    );
    assert!(first.is_err());
    assert!(
        second.is_err(),
        "the clone must not skip another pending cleanup"
    );
    resources.handles.lifecycle.request_stop();
    let report = resources.shutdown_owned_work(Duration::from_secs(2)).await;
    assert_eq!(report.unjoined, 0);
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert!(owner.shutdown(Duration::from_secs(2)).await.is_err());
}

#[tokio::test]
async fn maintenance_ownership_error_does_not_skip_service_cleanup() {
    let (_root, resources, security, caller, grant) = fixture().await;
    let owner = LanguageRuntime::new(&resources, &security).unwrap();
    let opened = owner
        .0
        .owner
        .open(
            &caller,
            OpenDocument {
                scope: LanguageScope {
                    runtime_id: security.runtime_id.clone(),
                    project_directory_id: grant,
                    client_epoch: "cleanup-fixture".into(),
                    chat_id: None,
                },
                path: "a.rs".into(),
                language: "rust".into(),
                revision: 1,
                content: "fn retained() {}\n".into(),
            },
        )
        .await
        .unwrap();
    owner.start().unwrap();
    owner.0.maintenance.lock().await.as_ref().unwrap().abort();
    assert!(owner.shutdown(Duration::from_secs(2)).await.is_err());
    assert!(
        !resources.handles.lifecycle.is_stopping(),
        "no runtime stop can mask skipped service cleanup"
    );
    let error = owner
        .0
        .owner
        .syntax(
            &caller,
            SyntaxRequest {
                document: opened.document,
                range: ByteRange { start: 0, end: 1 },
            },
        )
        .await
        .unwrap_err();
    assert!(error.to_string().contains("Language service is stopping"));
    assert!(owner
        .clone()
        .shutdown(Duration::from_secs(2))
        .await
        .is_err());
}

#[tokio::test]
async fn owned_maintenance_starts_once_and_joins_with_runtime_stop() {
    let (_root, resources, security, _, _) = fixture().await;
    let owner = LanguageRuntime::new(&resources, &security).unwrap();
    owner.start().unwrap();
    assert!(owner.clone().start().is_err());
    assert_eq!(resources.handles.lifecycle.outstanding(), 1);
    resources.handles.lifecycle.request_stop();
    let (closed, report) = tokio::join!(
        owner.shutdown(Duration::from_secs(2)),
        resources.shutdown_owned_work(Duration::from_secs(2))
    );
    closed.unwrap();
    assert!(report.clean());
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert!(owner.0.maintenance.lock().await.is_none());
}
