//! Registered-router tests: actual Dioxus JSON/frame responses, no provider,
//! application process, paid inference or canonical user data.
use super::*;
use crate::{auth::http::HttpState, resources::RuntimeResources};
use dioxus::server::axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    response::Response,
    Router,
};
use futures_util::StreamExt;
use kanto_runtime::storage::installed::DurableStore;
use serde_json::{json, Value};
use tower::ServiceExt;

struct Fixture {
    resources: RuntimeResources,
    app: Router,
    security: HttpState,
    token: String,
    chat: i64,
    _root: crate::test_directory::TestDirectory,
}
impl Fixture {
    async fn new() -> Self {
        let root = crate::test_directory::TestDirectory::new("kanto-composer-ingress");
        // File-backed: continuation revalidation uses the same live store but
        // another pooled connection while the writer reservation is held.
        let store = DurableStore::connect(&format!(
            "sqlite://{}",
            root.join("fixture.sqlite3").display()
        ))
        .await
        .unwrap();
        store.migrate().await.unwrap();
        let identity = store.identity();
        identity
            .create_initial_admin("owner", "owner", "fixture-hash", 0)
            .await
            .unwrap();
        let token = identity.issue_session("owner", now()).await.unwrap().token;
        let chat = store.create_chat("Fixture").await.unwrap();
        let resources = RuntimeResources::from_store(store, &root).unwrap();
        let security =
            HttpState::new(&resources.store, root.to_path_buf(), "http://localhost").unwrap();
        let app = crate::host::router(
            crate::host::headless_frontend(),
            resources.clone(),
            security.clone(),
        );
        Self {
            resources,
            app,
            security,
            token,
            chat,
            _root: root,
        }
    }
    fn request(&self, path: &str, body: Value) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(path)
            .header("host", "localhost")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", self.token))
            .body(Body::from(serde_json::to_vec(&body).unwrap()))
            .unwrap()
    }
    async fn post(&self, path: &str, body: Value) -> Response {
        self.app
            .clone()
            .oneshot(self.request(path, body))
            .await
            .unwrap()
    }
    async fn save(&self, expected: u64, text: &str) -> Response {
        self.post(
            "/api/conversations/draft/save",
            json!({"request": {"chat_id": self.chat, "expected_revision": expected, "text": text}}),
        )
        .await
    }
}
fn now() -> i64 {
    kanto_runtime::storage::unix_timestamp()
        .unwrap()
        .try_into()
        .unwrap()
}
async fn snapshot(response: Response) -> ComposerDraft {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(
        &to_bytes(response.into_body(), 2 * 1024 * 1024)
            .await
            .unwrap(),
    )
    .unwrap()
}

#[tokio::test]
async fn registered_draft_routes_exact_text_cas_private_auth_and_no_missing_empty_success() {
    let f = Fixture::new().await;
    let absent = snapshot(
        f.post("/api/conversations/draft/load", json!({"chat_id": f.chat}))
            .await,
    )
    .await;
    assert_eq!(
        absent,
        ComposerDraft {
            chat_id: f.chat,
            revision: 0,
            text: String::new()
        }
    );
    let text = "  \r\n雪 e\u{301} 👩‍💻\0\n";
    let saved = snapshot(f.save(0, text).await).await;
    assert_eq!(saved.text.as_bytes(), text.as_bytes());
    assert_eq!(snapshot(f.save(0, text).await).await, saved);
    // The daemon's authenticated in-process bridge forwards the real cookie,
    // origin and captured scope headers through this same registered router.
    let mut cookie = f.request("/api/conversations/draft/load", json!({"chat_id": f.chat}));
    cookie.headers_mut().remove("authorization");
    for (name, value) in [
        (
            "cookie",
            format!("{}={}", crate::auth::http::SESSION_COOKIE, f.token),
        ),
        ("origin", f.security.origin().to_string()),
        ("x-kanto-runtime", f.security.runtime_id.clone()),
        ("x-kanto-principal", "owner".to_string()),
        (
            "x-kanto-session",
            kanto_runtime::identity::session_binding(&f.token),
        ),
    ] {
        cookie.headers_mut().insert(name, value.parse().unwrap());
    }
    assert_eq!(
        snapshot(f.app.clone().oneshot(cookie).await.unwrap()).await,
        saved
    );
    assert_eq!(
        f.save(0, "concurrent loser").await.status(),
        StatusCode::CONFLICT
    );
    assert_eq!(
        snapshot(
            f.post("/api/conversations/draft/load", json!({"chat_id": f.chat}))
                .await
        )
        .await,
        saved
    );
    assert_eq!(
        f.post("/api/conversations/draft/load", json!({"chat_id": 999999}))
            .await
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        f.post("/api/conversations/draft/load", json!({"chat_id": -1}))
            .await
            .status(),
        StatusCode::BAD_REQUEST
    );
    let oversized =
        "x".repeat(kanto_contracts::conversations::drafts::MAX_COMPOSER_DRAFT_BYTES + 1);
    assert_eq!(
        f.save(1, &oversized).await.status(),
        StatusCode::BAD_REQUEST
    );
    let mut foreign = f.request("/api/conversations/draft/load", json!({"chat_id": f.chat}));
    foreign
        .headers_mut()
        .insert("x-kanto-principal", "other".parse().unwrap());
    assert_eq!(
        f.app.clone().oneshot(foreign).await.unwrap().status(),
        StatusCode::PRECONDITION_FAILED
    );
    for path in [
        "/api/conversations/draft/load",
        "/api/conversations/draft/save",
        "/api/conversations/draft/stream",
    ] {
        let mut anonymous = f.request(path, json!({"chat_id": f.chat}));
        anonymous.headers_mut().remove("authorization");
        assert_eq!(
            f.app.clone().oneshot(anonymous).await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
    }
    let cleared = snapshot(f.save(1, "").await).await;
    assert_eq!(cleared.revision, 2);
    assert_eq!(f.save(1, text).await.status(), StatusCode::CONFLICT);
    assert_eq!(
        snapshot(
            f.post("/api/conversations/draft/load", json!({"chat_id": f.chat}))
                .await
        )
        .await,
        cleared
    );
}

#[tokio::test]
async fn registered_stream_is_framed_initial_snapshot_then_commit_and_revocation_eof() {
    let f = Fixture::new().await;
    let response = f
        .post(
            "/api/conversations/draft/stream",
            json!({"chat_id": f.chat, "after_revision": 0}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers()["content-type"]
        .to_str()
        .unwrap()
        .starts_with("application/stream+json"));
    assert_eq!(response.headers()["cache-control"], "no-store");
    let mut body = response.into_body().into_data_stream();
    let chunk = tokio::time::timeout(std::time::Duration::from_secs(3), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        dioxus::fullstack::decode_stream_frame::<ComposerDraft, dioxus::fullstack::JsonEncoding>(
            chunk
        )
        .unwrap(),
        ComposerDraft {
            chat_id: f.chat,
            revision: 0,
            text: String::new()
        }
    );
    let saved = snapshot(f.save(0, "persisted before publish\r\n").await).await;
    let chunk = tokio::time::timeout(std::time::Duration::from_secs(3), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(
        dioxus::fullstack::decode_stream_frame::<ComposerDraft, dioxus::fullstack::JsonEncoding>(
            chunk
        )
        .unwrap(),
        saved
    );
    f.resources
        .store
        .identity()
        .revoke_session(&f.token)
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(3), body.next())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(
        f.save(1, "revoked").await.status(),
        StatusCode::UNAUTHORIZED
    );
}

#[tokio::test]
async fn an_open_draft_stream_ends_when_shutdown_starts() {
    let f = Fixture::new().await;
    let response = f
        .post(
            "/api/conversations/draft/stream",
            json!({"chat_id": f.chat, "after_revision": 0}),
        )
        .await;
    assert_eq!(response.status(), StatusCode::OK);
    let mut body = response.into_body().into_data_stream();
    tokio::time::timeout(std::time::Duration::from_secs(3), body.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    f.resources.handles.lifecycle.request_stop();
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(3), body.next())
            .await
            .expect("the stream stayed open after shutdown started")
            .is_none()
    );
}

#[tokio::test]
async fn verified_principal_label_is_not_live_in_process_device_authority() {
    let f = Fixture::new().await;
    let principal = f
        .resources
        .store
        .identity()
        .authenticate(&f.token, now())
        .await
        .unwrap()
        .unwrap();
    let mut request = f.request("/api/conversations/draft/load", json!({"chat_id": 0}));
    request.headers_mut().remove("authorization");
    request.extensions_mut().insert(principal);
    // Existing in-process composition may attach a principal but not mint a
    // revocable device proof. The draft domain requires the real session.
    assert_eq!(
        f.app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
}

#[cfg(feature = "iroh")]
mod paired {
    use super::*;
    use crate::{application_rpc::ApplicationRpc, machines::MachineIngress};
    use kanto_iroh_transport::{
        application::{ApplicationRequest, ApplicationService},
        ControlRequest, SecretKey, PROTOCOL_VERSION,
    };
    use std::sync::{Arc, OnceLock};

    #[tokio::test]
    async fn paired_router_draft_stream_rechecks_real_device_revocation() {
        let f = Fixture::new().await;
        let pairing_caller =
            kanto_runtime::identity::caller::test_support::caller(&f.resources, "owner")
                .await
                .unwrap();
        let machines = f.resources.store.machines();
        let peer = SecretKey::from_bytes(&[7; 32]).public();
        let device = "dev_AAAAAAAAAAAAAAAAAAAA";
        let invite = "invite_AAAAAAAAAAAAAAAAAAAA";
        machines
            .create_pairing_invitation(
                &pairing_caller,
                invite,
                &kanto_runtime::machines::secret_hash(&[1; 32]),
                now() + 60,
                now(),
            )
            .await
            .unwrap();
        machines
            .pair_device(
                invite,
                &[1; 32],
                &peer.to_string(),
                device,
                "Fixture phone",
                &[3; 32],
                now(),
            )
            .await
            .unwrap();
        let rpc = ApplicationRpc::new(
            f.app.clone(),
            MachineIngress {
                service: machines.clone(),
                endpoint: Arc::new(OnceLock::new()),
            },
            f.security.origin(),
        )
        .unwrap();
        let auth = ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: device.into(),
            device_secret: [3; 32],
        };
        let mut response = rpc
            .handle(
                peer,
                ApplicationRequest {
                    auth: auth.clone(),
                    method: "POST".into(),
                    path: "/api/conversations/draft/stream".into(),
                    content_type: "application/json".into(),
                    body: serde_json::to_vec(&json!({"chat_id": 0, "after_revision": 0})).unwrap(),
                },
            )
            .await;
        assert_eq!(response.head.status, 200);
        assert!(response
            .head
            .content_type
            .starts_with("application/stream+json"));
        let bytes = response.body.next().await.unwrap().unwrap();
        assert_eq!(dioxus::fullstack::decode_stream_frame::<ComposerDraft, dioxus::fullstack::JsonEncoding>(bytes.into()).unwrap().revision, 0);
        machines
            .revoke_device(&pairing_caller, device)
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_secs(3), response.body.next())
                .await
                .unwrap()
                .is_none()
        );
        assert_eq!(rpc.authorized(peer, &auth).await, Err(401));
    }
}
