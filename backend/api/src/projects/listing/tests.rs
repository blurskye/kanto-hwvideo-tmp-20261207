//! Real registered router, disposable SQLite/project state; no provider/PTY/Git.
use super::*;
use crate::{
    auth::http::HttpState,
    projects::tests::{project_fixture, Root},
};
use dioxus::server::axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use kanto_contracts::projects::file_tree::*;
use kanto_runtime::storage::installed::DurableStore;
use serde_json::json;
use tower::ServiceExt;
async fn fixture() -> (Root, DurableStore, Router, String, ListDirectory) {
    fixture_at("https://files.test").await
}
async fn fixture_at(origin: &str) -> (Root, DurableStore, Router, String, ListDirectory) {
    let (root, store, app, _resources, token, project_directory_id) =
        project_fixture("file-list-ingress", origin).await;
    let project = root.0.join("project");
    std::fs::create_dir(project.join("src")).unwrap();
    std::fs::write(project.join(".hidden"), "").unwrap();
    std::fs::write(project.join("unchanged"), "saved").unwrap();
    let req = ListDirectory {
        target: DirectoryTarget {
            project_directory_id,
            path: "".into(),
        },
        cursor: None,
        limit: 2,
    };
    (root, store, app, token, req)
}
fn request(token: Option<&str>, req: &ListDirectory) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/api/projects/files/list")
        .header("host", "files.test")
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder
        .body(Body::from(json!({"request":req}).to_string()))
        .unwrap()
}
async fn listed(app: &Router, token: &str, req: &ListDirectory) -> DirectoryListing {
    let response = app
        .clone()
        .oneshot(request(Some(token), req))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}
#[tokio::test]
async fn native_listing_to_revision_bound_editor_open_save_preserves_the_local_buffer() {
    use kanto_client::{
        http::HttpConnection, project_editor::EditorConnection,
        project_files::ProjectFilesConnection,
    };
    use kanto_contracts::projects::editor::{FileTarget, SaveOutcome};
    use kanto_frontend_shared::editor::Buffer;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (root, _store, app, token, mut req) = fixture_at(&origin).await;
    std::fs::write(root.0.join("project/src/main.rs"), "saved source\n").unwrap();
    let server = tokio::spawn(async move {
        dioxus::server::axum::serve(listener, app).await.unwrap();
    });
    let client = HttpConnection::new(&origin, &token).unwrap();
    req.limit = MAX_PAGE_ENTRIES;
    let DirectoryListing::Page(page) = client.list_directory(req.clone()).await.unwrap() else {
        panic!("page")
    };
    assert_eq!(
        page.entries.iter().find(|e| e.name == "src").unwrap().kind,
        EntryKind::Directory
    );
    req.target.path = "src".into();
    let DirectoryListing::Page(page) = client.list_directory(req.clone()).await.unwrap() else {
        panic!("page")
    };
    let child = req.target.child(&page.entries[0].name).unwrap();
    let target = FileTarget {
        project_directory_id: req.target.project_directory_id,
        path: child,
    };
    let mut buffer = Buffer::open(client.open_file(target.clone()).await.unwrap()).unwrap();
    buffer.insert(buffer.revision(), "local ").unwrap();
    // Browsing again and reading the same file never adopts remote bytes into
    // the existing local model. UI reuse is separately exercised by CLI tests.
    assert_eq!(
        client.open_file(target).await.unwrap().content,
        "saved source\n"
    );
    assert_eq!(buffer.source(), "local saved source\n");
    assert!(buffer.can_undo());
    let ticket = buffer.save_ticket().unwrap();
    let SaveOutcome::Saved { file } = client.save_file(ticket.request.clone()).await.unwrap()
    else {
        panic!("saved")
    };
    assert!(buffer.acknowledge(&ticket, &file));
    assert!(!buffer.dirty());
    assert!(buffer.can_undo());
    assert_eq!(
        std::fs::read_to_string(root.0.join("project/src/main.rs")).unwrap(),
        "local saved source\n"
    );
    buffer.undo(buffer.revision()).unwrap();
    assert_eq!(buffer.source(), "saved source\n");
    assert!(buffer.dirty());
    server.abort();
    let _ = server.await;
}
#[tokio::test]
async fn files_route_lists_root_hidden_and_unchanged_files_with_revision_bound_pages() {
    let (root, _store, app, token, mut req) = fixture().await;
    let DirectoryListing::Page(first) = listed(&app, &token, &req).await else {
        panic!("page")
    };
    assert_eq!(
        first
            .entries
            .iter()
            .map(|e| e.name.as_str())
            .collect::<Vec<_>>(),
        [".hidden", "src"]
    );
    req.cursor = first.next_cursor;
    let DirectoryListing::Page(last) = listed(&app, &token, &req).await else {
        panic!("page")
    };
    assert_eq!(
        last.entries,
        [DirectoryEntry {
            name: "unchanged".into(),
            kind: EntryKind::File,
        }]
    );
    assert_eq!(last.target, req.target);
    assert_eq!(last.revision, first.revision);
    assert!(last.next_cursor.is_none());
    assert!(!last.scan_truncated);
    std::fs::write(root.0.join("project/new"), "").unwrap();
    assert_eq!(
        listed(&app, &token, &req).await,
        DirectoryListing::StaleCursor
    );
    req.cursor = None;
    req.target.path = "src".into();
    let DirectoryListing::Page(empty) = listed(&app, &token, &req).await else {
        panic!("page")
    };
    assert!(empty.entries.is_empty());
}
#[tokio::test]
async fn files_route_rejects_missing_foreign_revoked_and_cross_runtime_authority() {
    let (_root, store, app, token, req) = fixture().await;
    assert_eq!(
        app.clone()
            .oneshot(request(None, &req))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',true,1,1)")
        .execute(store.database.sqlite_pool().unwrap()).await.unwrap();
    let other = store
        .identity()
        .issue_session("other", crate::auth::http::now().unwrap())
        .await
        .unwrap();
    assert_eq!(
        app.clone()
            .oneshot(request(Some(&other.token), &req))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    let mut wrong = request(Some(&token), &req);
    wrong
        .headers_mut()
        .insert("x-kanto-runtime", "foreign-runtime".parse().unwrap());
    assert_eq!(
        app.clone().oneshot(wrong).await.unwrap().status(),
        StatusCode::PRECONDITION_FAILED
    );
    store.identity().revoke_session(&token).await.unwrap();
    assert_eq!(
        app.oneshot(request(Some(&token), &req))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
}
#[tokio::test]
async fn files_route_never_follows_symlinks_traversal_or_a_replaced_root() {
    use std::os::unix::fs::symlink;
    let (root, _store, app, token, req) = fixture().await;
    symlink("src", root.0.join("project/link")).unwrap();
    let mut all = req.clone();
    all.limit = MAX_PAGE_ENTRIES;
    let DirectoryListing::Page(page) = listed(&app, &token, &all).await else {
        panic!("page")
    };
    assert_eq!(
        page.entries.iter().find(|e| e.name == "link").unwrap().kind,
        EntryKind::Symlink
    );
    let mut unsafe_req = req.clone();
    unsafe_req.target.path = "../outside".into();
    assert_eq!(
        app.clone()
            .oneshot(request(Some(&token), &unsafe_req))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    unsafe_req.target.path = "link".into();
    assert!(!app
        .clone()
        .oneshot(request(Some(&token), &unsafe_req))
        .await
        .unwrap()
        .status()
        .is_success());
    std::fs::rename(root.0.join("project"), root.0.join("moved")).unwrap();
    std::fs::create_dir(root.0.join("project")).unwrap();
    assert!(!app
        .oneshot(request(Some(&token), &req))
        .await
        .unwrap()
        .status()
        .is_success());
}
#[tokio::test]
async fn ssr_cookie_dispatch_can_list_but_a_principal_label_cannot_mint_live_disclosure() {
    let (root, store, app, token, req) = fixture().await;
    let runtime_id = HttpState::new(&store, root.0.join("installation"), "https://files.test")
        .unwrap()
        .runtime_id;
    let owner = store
        .identity()
        .authenticate(&token, crate::auth::http::now().unwrap())
        .await
        .unwrap()
        .unwrap();
    let mut call = request(None, &req);
    call.headers_mut()
        .insert("cookie", format!("kanto_session={token}").parse().unwrap());
    call.headers_mut()
        .insert("origin", "https://files.test".parse().unwrap());
    call.headers_mut()
        .insert("x-kanto-runtime", runtime_id.parse().unwrap());
    call.headers_mut()
        .insert("x-kanto-principal", "owner".parse().unwrap());
    call.headers_mut().insert(
        "x-kanto-session",
        kanto_runtime::identity::session_binding(&token)
            .parse()
            .unwrap(),
    );
    assert_eq!(
        app.clone().oneshot(call).await.unwrap().status(),
        StatusCode::OK
    );
    let mut call = request(None, &req);
    call.extensions_mut().insert(owner);
    assert!(!app.oneshot(call).await.unwrap().status().is_success());
}
#[cfg(feature = "iroh")]
#[tokio::test]
async fn iroh_dispatch_uses_registered_listing_and_rechecks_paired_device_authority() {
    use crate::{application_rpc::ApplicationRpc, machines::MachineIngress};
    use futures_util::StreamExt;
    use kanto_iroh_transport::{
        application::{ApplicationRequest, ApplicationService},
        ControlRequest, SecretKey, PROTOCOL_VERSION,
    };
    use std::sync::{Arc, OnceLock};
    let (_root, store, app, _token, req) = fixture().await;
    let now = crate::auth::http::now().unwrap();
    let (_pairing_root, pairing_caller) = crate::test_directory::pairing_caller(&store).await;
    let peer = SecretKey::from_bytes(&[9; 32]).public();
    let id = "dev_AAAAAAAAAAAAAAAAAAAA";
    store
        .machines()
        .create_pairing_invitation(
            &pairing_caller,
            "invite_AAAAAAAAAAAAAAAAAAAA",
            &kanto_runtime::machines::secret_hash(&[1; 32]),
            now + 60,
            now,
        )
        .await
        .unwrap();
    store
        .machines()
        .pair_device(
            "invite_AAAAAAAAAAAAAAAAAAAA",
            &[1; 32],
            &peer.to_string(),
            id,
            "Files fixture",
            &[3; 32],
            now,
        )
        .await
        .unwrap();
    let rpc = ApplicationRpc::new(
        app,
        MachineIngress {
            service: store.machines().clone(),
            endpoint: Arc::new(OnceLock::new()),
        },
        "https://files.test",
    )
    .unwrap();
    let call = || ApplicationRequest {
        auth: ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: id.into(),
            device_secret: [3; 32],
        },
        method: "POST".into(),
        path: "/api/projects/files/list".into(),
        content_type: "application/json".into(),
        body: json!({"request":req}).to_string().into_bytes(),
    };
    let mut response = rpc.handle(peer, call()).await;
    assert_eq!(response.head.status, 200);
    let mut bytes = vec![];
    while let Some(chunk) = response.body.next().await {
        bytes.extend(chunk.unwrap());
    }
    let DirectoryListing::Page(page) = serde_json::from_slice(&bytes).unwrap() else {
        panic!("page")
    };
    assert_eq!(page.target, req.target);
    store
        .machines()
        .revoke_device(&pairing_caller, id)
        .await
        .unwrap();
    assert_eq!(rpc.handle(peer, call()).await.head.status, 401);
}
