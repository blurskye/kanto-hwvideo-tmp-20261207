//! Registered ingress with an owned installation/project and no listener/provider.
use super::*;
use crate::{
    projects::tests::{project_fixture, Root},
    resources::RuntimeResources,
};
use dioxus::server::axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use kanto_runtime::{projects::Projects, storage::installed::DurableStore};
use serde_json::json;
use tower::ServiceExt;

mod custody;

type DisclosurePause = (
    tokio::sync::oneshot::Sender<()>,
    tokio::sync::oneshot::Receiver<()>,
);

#[derive(Clone)]
struct PauseBeforeDisclosure(std::sync::Arc<std::sync::Mutex<Option<DisclosurePause>>>);

pub(super) fn pause_before_disclosure(
    revalidate: kanto_runtime::projects::effect::LiveAuthority,
) -> kanto_runtime::projects::effect::LiveAuthority {
    let Some(pause) = dioxus::fullstack::FullstackContext::current()
        .and_then(|context| context.extension::<PauseBeforeDisclosure>())
    else {
        return revalidate;
    };
    let admitted = std::sync::atomic::AtomicBool::new(false);
    std::sync::Arc::new(move || {
        // The first check is before opening the file; the next is after the read.
        let pause = admitted
            .swap(true, std::sync::atomic::Ordering::Relaxed)
            .then(|| pause.0.lock().unwrap().take())
            .flatten();
        let revalidate = revalidate.clone();
        Box::pin(async move {
            if let Some((entered, resume)) = pause {
                entered.send(()).expect("wait for the completed read");
                resume.await.expect("resume disclosure after revocation");
            }
            revalidate().await
        })
    })
}

async fn fixture() -> (
    Root,
    DurableStore,
    Router,
    RuntimeResources,
    String,
    FileTarget,
) {
    let (root, store, router, resources, token, project_directory_id) =
        project_fixture("editor-ingress", "https://editor.test").await;
    std::fs::write(root.0.join("project/file"), "original 日本\r\n").unwrap();
    (
        root,
        store,
        router,
        resources,
        token,
        FileTarget {
            project_directory_id,
            path: "file".into(),
        },
    )
}
fn request(path: &str, token: Option<&str>, body: serde_json::Value) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri(path)
        .header("host", "editor.test")
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::from(body.to_string())).unwrap()
}
async fn opened(app: &Router, token: &str, target: &FileTarget) -> FileSnapshot {
    let response = app
        .clone()
        .oneshot(request(
            "/api/projects/editor/open",
            Some(token),
            json!({"target": target}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

#[tokio::test]
async fn editor_routes_preserve_revision_conflicts_empty_files_and_absence() {
    let (root, _store, app, _resources, token, target) = fixture().await;
    let file = opened(&app, &token, &target).await;
    assert_eq!(file.content, "original 日本\r\n");
    std::fs::write(root.0.join("project/file"), "external").unwrap();
    let mut save = SaveFile {
        target: target.clone(),
        expected_revision: file.revision,
        content: "mine".into(),
    };
    let response = app
        .clone()
        .oneshot(request(
            "/api/projects/editor/save",
            Some(&token),
            json!({"request": save}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let result: SaveOutcome =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert!(matches!(result, SaveOutcome::Conflict { .. }));
    assert_eq!(
        std::fs::read_to_string(root.0.join("project/file")).unwrap(),
        "external"
    );
    save.expected_revision = opened(&app, &token, &target).await.revision;
    save.content.clear();
    let response = app
        .clone()
        .oneshot(request(
            "/api/projects/editor/save",
            Some(&token),
            json!({"request": save}),
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let result: SaveOutcome =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert!(matches!(result, SaveOutcome::Saved { file } if file.content.is_empty()));
    let empty = opened(&app, &token, &target).await;
    assert!(empty.content.is_empty());
    std::fs::remove_file(root.0.join("project/file")).unwrap();
    save.expected_revision = empty.revision;
    for (path, body) in [
        ("/api/projects/editor/open", json!({"target": target})),
        ("/api/projects/editor/save", json!({"request": save})),
    ] {
        assert_eq!(
            app.clone()
                .oneshot(request(path, Some(&token), body))
                .await
                .unwrap()
                .status(),
            StatusCode::GONE
        );
    }
    assert!(!root.0.join("project/file").exists());
}

#[tokio::test]
async fn retired_workspace_writer_is_not_registered() {
    let (root, _store, app, _resources, token, target) = fixture().await;
    for path in ["file", "legacy-new-file"] {
        let response = app.clone().oneshot(request("/api/workspace/write-file", Some(&token), json!({
            "project_directory_id": target.project_directory_id, "path": path, "content": "must not publish",
        }))).await.unwrap();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
        assert_eq!(
            std::fs::read_to_string(root.0.join("project/file")).unwrap(),
            "original 日本\r\n"
        );
        assert!(!root.0.join("project/legacy-new-file").exists());
    }
    assert_eq!(
        std::fs::read_dir(root.0.join("project")).unwrap().count(),
        1,
        "no publication temp or compatibility write"
    );
}

#[tokio::test]
async fn editor_routes_reject_missing_forged_foreign_and_revoked_authority() {
    let (root, store, app, _resources, token, target) = fixture().await;
    let file = opened(&app, &token, &target).await;
    let save = SaveFile {
        target: target.clone(),
        expected_revision: file.revision,
        content: "forged".into(),
    };
    let pool = store.database.sqlite_pool().unwrap();
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',true,1,1),('member','member','member',true,1,1)").execute(pool).await.unwrap();
    let now = crate::auth::http::now().unwrap();
    let other = store.identity().issue_session("other", now).await.unwrap();
    let member = store.identity().issue_session("member", now).await.unwrap();
    for (path, body) in [
        ("/api/projects/editor/open", json!({"target": target})),
        ("/api/projects/editor/save", json!({"request": save})),
    ] {
        for (credential, status) in [
            (None, StatusCode::UNAUTHORIZED),
            (Some(other.token.as_str()), StatusCode::FORBIDDEN),
            (Some(member.token.as_str()), StatusCode::FORBIDDEN),
        ] {
            let mut forged = request(path, credential, body.clone());
            forged
                .headers_mut()
                .insert("x-kanto-device-id", "owner".parse().unwrap());
            assert_eq!(app.clone().oneshot(forged).await.unwrap().status(), status);
        }
    }
    // Hold this request after the file was read but before it can disclose bytes.
    let (entered, reading) = tokio::sync::oneshot::channel();
    let (resume, paused) = tokio::sync::oneshot::channel();
    let mut call = request(
        "/api/projects/editor/open",
        Some(&token),
        json!({"target": target}),
    );
    call.extensions_mut()
        .insert(PauseBeforeDisclosure(std::sync::Arc::new(
            std::sync::Mutex::new(Some((entered, paused))),
        )));
    let open = tokio::spawn(app.clone().oneshot(call));
    let bound = std::time::Duration::from_secs(5);
    tokio::time::timeout(bound, reading)
        .await
        .expect("the admitted open reached the disclosure check")
        .unwrap();
    store.identity().revoke_session(&token).await.unwrap();
    resume.send(()).unwrap();
    let response = tokio::time::timeout(bound, open)
        .await
        .expect("the editor open returned after the read")
        .unwrap()
        .unwrap();
    assert!(!response.status().is_success());
    let body = to_bytes(response.into_body(), 4096).await.unwrap();
    let body = std::str::from_utf8(&body).unwrap();
    assert!(body.contains("A live revocable HTTP session or verified paired device is required."));
    assert!(!body.contains("original"));

    assert_eq!(
        app.oneshot(request(
            "/api/projects/editor/save",
            Some(&token),
            json!({"request": save})
        ))
        .await
        .unwrap()
        .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        std::fs::read_to_string(root.0.join("project/file")).unwrap(),
        "original 日本\r\n"
    );
}

#[tokio::test]
async fn principal_only_in_process_calls_cannot_open_or_save_editor_files() {
    let (root, store, app, _resources, token, target) = fixture().await;
    let owner = store
        .identity()
        .authenticate(&token, crate::auth::http::now().unwrap())
        .await
        .unwrap()
        .unwrap();
    let call = request(
        "/api/projects/editor/open",
        Some(&token),
        json!({"target": target}),
    );
    let response = app.clone().oneshot(call).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let snapshot: FileSnapshot =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert_eq!(snapshot.target, target);
    assert_eq!(snapshot.content, "original 日本\r\n");
    for (path, body) in [
        ("/api/projects/editor/open", json!({"target": target})),
        (
            "/api/projects/editor/save",
            json!({"request": SaveFile {
                target, expected_revision: snapshot.revision, content: "in-process saved".into(),
            }}),
        ),
    ] {
        let mut call = request(path, None, body);
        call.extensions_mut().insert(owner.clone());
        let response = app.clone().oneshot(call).await.unwrap();
        assert!(
            !response.status().is_success(),
            "principal-only composition cannot mint live authority for {path}"
        );
    }
    assert_eq!(
        std::fs::read_to_string(root.0.join("project/file")).unwrap(),
        "original 日本\r\n"
    );
}

#[cfg(feature = "iroh")]
#[tokio::test]
async fn device_rpc_calls_real_editor_and_access_routes_without_http_credentials() {
    use crate::{application_rpc::ApplicationRpc, machines::MachineIngress};
    use futures_util::StreamExt;
    use kanto_iroh_transport::{
        application::{ApplicationRequest, ApplicationService},
        ControlRequest, SecretKey, PROTOCOL_VERSION,
    };
    use std::sync::{Arc, OnceLock};
    let (root, store, app, _resources, _token, target) = fixture().await;
    let now = crate::auth::http::now().unwrap();
    let (_pairing_root, pairing_caller) = crate::test_directory::pairing_caller(&store).await;
    let peer = SecretKey::from_bytes(&[5; 32]).public();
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
            "Phone",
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
        "https://editor.test",
    )
    .unwrap();
    let call = |path: &str, body: serde_json::Value| ApplicationRequest {
        auth: ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: id.into(),
            device_secret: [3; 32],
        },
        method: "POST".into(),
        path: path.into(),
        content_type: "application/json".into(),
        body: body.to_string().into_bytes(),
    };
    let mut response = rpc
        .handle(
            peer,
            call("/api/projects/editor/open", json!({"target": target})),
        )
        .await;
    assert_eq!(response.head.status, 200);
    let mut bytes = Vec::new();
    while let Some(chunk) = response.body.next().await {
        bytes.extend(chunk.unwrap());
    }
    let file: FileSnapshot = serde_json::from_slice(&bytes).unwrap();
    let save = SaveFile {
        target: target.clone(),
        expected_revision: file.revision,
        content: "remote saved".into(),
    };
    let response = rpc
        .handle(
            peer,
            call("/api/projects/editor/save", json!({"request": save})),
        )
        .await;
    assert_eq!(response.head.status, 200);
    assert_eq!(
        std::fs::read_to_string(root.0.join("project/file")).unwrap(),
        "remote saved"
    );
    let chat_id = store.create_chat("Remote choice").await.unwrap();
    let selection = kanto_contracts::conversations::sessions::ChatRuntimeSelection {
        chat_id,
        model_selection: None,
        agent_id: "agent".into(),
        provider_id: "fixture-provider".into(),
        model_id: "fixture-model".into(),
        thinking_variant: kanto_contracts::providers::ThinkingVariant::High,
        access_scope: None,
        worktree: None,
    };
    assert_eq!(
        rpc.handle(
            peer,
            call(
                "/api/app/chat/runtime/save",
                json!({"selection": selection})
            ),
        )
        .await
        .head
        .status,
        200
    );
    assert_eq!(
        rpc.handle(
            peer,
            call(
                "/api/conversations/access",
                json!({"request": {"chat_id": chat_id, "access_scope": "read_only"}})
            )
        )
        .await
        .head
        .status,
        200
    );
    let actual = kanto_runtime::conversations::service::load_chat_runtime(&store.database, chat_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(actual.model_id, selection.model_id);
    assert_eq!(
        actual.access_scope,
        Some(kanto_contracts::runs::access::AccessScope::ReadOnly)
    );
    store
        .machines()
        .revoke_device(&pairing_caller, id)
        .await
        .unwrap();
    for (path, body) in [
        ("/api/projects/editor/open", json!({"target": target})),
        ("/api/projects/editor/save", json!({"request": save})),
        (
            "/api/conversations/access",
            json!({"request": {"chat_id": chat_id, "access_scope": "full_access"}}),
        ),
    ] {
        assert_eq!(rpc.handle(peer, call(path, body)).await.head.status, 401);
    }
    assert_eq!(
        std::fs::read_to_string(root.0.join("project/file")).unwrap(),
        "remote saved"
    );
}

#[tokio::test]
async fn editor_rejects_cross_runtime_expectations_without_touching_the_file() {
    let (root, _store, app, _resources, token, target) = fixture().await;
    let file = opened(&app, &token, &target).await;
    let mut wrong = request(
        "/api/projects/editor/save",
        Some(&token),
        json!({"request": SaveFile {
            target, expected_revision: file.revision, content: "wrong runtime".into(),
        }}),
    );
    wrong
        .headers_mut()
        .insert("x-kanto-runtime", "another-runtime".parse().unwrap());
    assert_eq!(
        app.oneshot(wrong).await.unwrap().status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(
        std::fs::read_to_string(root.0.join("project/file")).unwrap(),
        "original 日本\r\n"
    );
}
