//! Authenticated registered requests; fixture SQL never enters production ingress.
use super::*;
use crate::{auth::http::HttpState, host, resources::RuntimeResources};
use dioxus::server::axum::{
    body::Body,
    http::{Request, StatusCode},
};
use kanto_contracts::{
    conversations::sessions::ChatRuntimeSelection, providers::ThinkingVariant,
    runs::access::AccessScope,
};
use kanto_runtime::storage::installed::DurableStore;
use serde_json::json;
use tower::ServiceExt;

struct Root(std::path::PathBuf);
impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
fn request(token: Option<&str>, body: serde_json::Value) -> Request<Body> {
    let mut builder = Request::builder()
        .method("POST")
        .uri("/api/conversations/access")
        .header("host", "access.test")
        .header("content-type", "application/json");
    if let Some(token) = token {
        builder = builder.header("authorization", format!("Bearer {token}"));
    }
    builder.body(Body::from(body.to_string())).unwrap()
}

#[cfg(feature = "iroh")]
async fn paired_chat_writes(
    app: &dioxus::server::axum::Router,
    store: &DurableStore,
    token: &str,
    now: i64,
    chat_id: i64,
    access: serde_json::Value,
) {
    use kanto_iroh_transport::{
        application::{ApplicationRequest, ApplicationService},
        ControlRequest, SecretKey, PROTOCOL_VERSION,
    };

    let owner = store
        .identity()
        .authenticate(token, now)
        .await
        .unwrap()
        .unwrap();
    let machines = store.machines();
    let endpoint = SecretKey::from_bytes(&[4; 32]).public();
    let invite = "invite_ACCESSAAAAAAAAAAAA";
    let device = "dev_ACCESSAAAAAAAAAAAAAA";
    let (_pairing_root, pairing_caller) = crate::test_directory::pairing_caller(&store).await;
    machines
        .create_pairing_invitation(
            &pairing_caller,
            invite,
            &kanto_runtime::machines::secret_hash(&[1; 32]),
            now + 60,
            now,
        )
        .await
        .unwrap();
    machines
        .pair_device(
            invite,
            &[1; 32],
            &endpoint.to_string(),
            device,
            "Access fixture",
            &[2; 32],
            now,
        )
        .await
        .unwrap();
    let rpc = crate::application_rpc::ApplicationRpc::new(
        app.clone(),
        crate::machines::MachineIngress {
            service: machines.clone(),
            endpoint: std::sync::Arc::new(std::sync::OnceLock::new()),
        },
        "https://access.test",
    )
    .unwrap();
    let paired = |path: &str, body: serde_json::Value| ApplicationRequest {
        auth: ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: device.into(),
            device_secret: [2; 32],
        },
        method: "POST".into(),
        path: path.into(),
        content_type: "application/json".into(),
        body: body.to_string().into_bytes(),
    };
    let response = rpc
        .handle(endpoint, paired("/api/conversations/access", access))
        .await;
    assert_eq!(response.head.status, 200);
    let response = rpc
        .handle(
            endpoint,
            paired(
                "/api/conversations/goal/create",
                json!({"value": "Paired goal"}),
            ),
        )
        .await;
    assert_eq!(response.head.status, 200);
    let response = rpc
        .handle(
            endpoint,
            paired(
                "/api/conversations/goal/save",
                json!({
                    "chat_id": chat_id,
                    "expected_revision": 0,
                    "value": "Updated paired goal",
                }),
            ),
        )
        .await;
    assert_eq!(response.head.status, 200);
    let updated = kanto_runtime::conversations::goals::load_chat_goal(&store.database, chat_id)
        .await
        .unwrap();
    assert_eq!(updated.value.as_deref(), Some("Updated paired goal"));
    assert_eq!(updated.revision, 1);
}

#[tokio::test]
async fn access_requests_preserve_model_agent_effort_and_reject_foreign_revoked_or_forged_choices()
{
    let root =
        Root(std::env::temp_dir().join(format!("kanto-access-ingress-{}", uuid::Uuid::new_v4())));
    use std::os::unix::fs::PermissionsExt;
    std::fs::create_dir(&root.0).unwrap();
    std::fs::set_permissions(&root.0, std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    store.migrate().await.unwrap();
    store
        .identity()
        .create_initial_admin("owner", "Owner", "unused-fixture-hash", 1)
        .await
        .unwrap();
    let pool = store.database.sqlite_pool().unwrap();
    sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('other','other','admin',true,1,1),('member','member','member',true,1,1)").execute(pool).await.unwrap();
    sqlx::query("insert into bots(id,principal_id,name,icon,agent_id,created_at) values('owned-bot','owner','Bot','B','agent',1)").execute(pool).await.unwrap();
    let chat_id = store.create_chat("Owned chat").await.unwrap();
    let fresh = store.create_chat("No saved runtime").await.unwrap();
    sqlx::query("insert into chat_bots(chat_id,bot_id,position) values($1,'owned-bot',0)")
        .bind(chat_id)
        .execute(pool)
        .await
        .unwrap();
    let mut selection = ChatRuntimeSelection {
        chat_id,
        model_selection: None,
        agent_id: "selected-agent".into(),
        provider_id: "fixture-provider".into(),
        model_id: "selected-model".into(),
        thinking_variant: ThinkingVariant::High,
        access_scope: None,
        worktree: None,
    };
    let now = crate::auth::http::now().unwrap();
    let owner = store.identity().issue_session("owner", now).await.unwrap();
    let other = store.identity().issue_session("other", now).await.unwrap();
    let member = store.identity().issue_session("member", now).await.unwrap();
    let owner_principal = store
        .identity()
        .authenticate(&owner.token, now)
        .await
        .unwrap()
        .unwrap();
    let other_principal = store
        .identity()
        .authenticate(&other.token, now)
        .await
        .unwrap()
        .unwrap();
    authorize_chat(&store.database, &owner_principal, chat_id)
        .await
        .unwrap();
    assert!(matches!(
        authorize_chat(&store.database, &other_principal, chat_id).await,
        Err(ServerFnError::ServerError { code: 404, message, details: None })
            if message == "Chat is unavailable."
    ));
    let resources =
        RuntimeResources::from_store(store.clone(), &root.0.join("installation")).unwrap();
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        owner.token.clone(),
    )
    .await
    .unwrap();
    kanto_runtime::conversations::service::save_chat_runtime(&caller, &selection)
        .await
        .unwrap();
    let state = HttpState::new(&store, resources.data_dir.clone(), "https://access.test").unwrap();
    let app = host::router(host::headless_frontend(), resources.clone(), state);
    let body =
        json!({"request": ChatAccessChoice { chat_id, access_scope: AccessScope::ReadOnly }});
    assert_eq!(
        app.clone()
            .oneshot(request(None, body.clone()))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        app.clone()
            .oneshot(request(Some(&member.token), body.clone()))
            .await
            .unwrap()
            .status(),
        StatusCode::FORBIDDEN
    );
    assert!(!app
        .clone()
        .oneshot(request(Some(&other.token), body.clone()))
        .await
        .unwrap()
        .status()
        .is_success());
    assert_eq!(
        app.clone()
            .oneshot(request(Some(&owner.token), body.clone()))
            .await
            .unwrap()
            .status(),
        StatusCode::OK
    );
    let saved = kanto_runtime::conversations::service::load_chat_runtime(&store.database, chat_id)
        .await
        .unwrap()
        .unwrap();
    selection.access_scope = Some(AccessScope::ReadOnly);
    assert_eq!(saved, selection, "only access_scope changed");

    #[cfg(feature = "iroh")]
    paired_chat_writes(&app, &store, &owner.token, now, chat_id, body.clone()).await;

    for forged in [
        json!({"request": {"chat_id": chat_id, "access_scope": "full_access", "principal": "owner"}}),
        json!({"request": {"chat_id": chat_id, "access_scope": "full_access", "model_id": "stale-model"}}),
        json!({"request": {"chat_id": chat_id, "access_scope": "admin"}}),
        json!({"request": {"chat_id": chat_id}}),
        json!({"request": {"chat_id": 0, "access_scope": "read_only"}}),
        json!({"request": {"chat_id": fresh, "access_scope": "read_only"}}),
    ] {
        assert!(!app
            .clone()
            .oneshot(request(Some(&owner.token), forged))
            .await
            .unwrap()
            .status()
            .is_success());
    }
    assert!(
        kanto_runtime::conversations::service::load_chat_runtime(&store.database, fresh)
            .await
            .unwrap()
            .is_none()
    );
    // Keep the proof held by a request that authenticated before revocation.
    let in_flight = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        owner.token.clone(),
    )
    .await
    .unwrap();
    store.identity().revoke_session(&owner.token).await.unwrap();
    assert!(kanto_runtime::policy::access::save_chat_access(
        &resources,
        &in_flight,
        chat_id,
        AccessScope::FullAccess,
    )
    .await
    .is_err());
    assert_eq!(
        app.clone()
            .oneshot(request(Some(&owner.token), body.clone()))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let renewed = store.identity().issue_session("owner", now).await.unwrap();
    sqlx::query("update users set enabled=false where id='owner'")
        .execute(pool)
        .await
        .unwrap();
    assert_eq!(
        app.oneshot(request(Some(&renewed.token), body))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(
        kanto_runtime::conversations::service::load_chat_runtime(&store.database, chat_id)
            .await
            .unwrap()
            .unwrap(),
        saved
    );
    // Keep authentication out of this check so it exercises the failed scope read.
    pool.close().await;
    assert!(matches!(
        authorize_chat(&store.database, &owner_principal, chat_id).await,
        Err(ServerFnError::ServerError { code: 503, message, details: None })
            if message == "Chat storage is temporarily unavailable."
    ));
}
