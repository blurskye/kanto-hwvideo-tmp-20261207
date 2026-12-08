//! Pairing is verified before desktop requests reach the selected runtime.
use super::*;
use crate::{application_rpc::ApplicationRpc, machines::MachineIngress};
use futures_util::StreamExt;
use kanto_contracts::desktops::{DesktopReply, DesktopState};
use kanto_iroh_transport::{
    application::{ApplicationRequest, ApplicationService},
    ControlRequest, SecretKey, PROTOCOL_VERSION,
};
use serde_json::json;
use std::sync::{Arc, OnceLock};

const CONTROL: &str = "/api/conversations/desktop";
const VIDEO: &str = "/api/conversations/desktop/stream";

#[tokio::test]
async fn paired_device_uses_the_same_desktop_routes_until_revoked() {
    let (_root, store, app) = app().await;
    let chat: i64 = sqlx::query_scalar("insert into chats(title) values('desktop') returning id")
        .fetch_one(store.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    let now = crate::auth::http::now().unwrap();
    let (_pairing_root, owner) = crate::test_directory::pairing_caller(&store).await;
    let peer = SecretKey::from_bytes(&[5; 32]).public();
    let wrong_peer = SecretKey::from_bytes(&[6; 32]).public();
    let device = "dev_DESKTOPAAAAAAAAAAAAA";
    let invite = "invite_DESKTOPAAAAAAAAAA";
    let machines = store.machines();
    machines
        .create_pairing_invitation(
            &owner,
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
            &peer.to_string(),
            device,
            "Desktop control fixture",
            &[3; 32],
            now,
        )
        .await
        .unwrap();
    let ingress = MachineIngress {
        service: machines.clone(),
        endpoint: Arc::new(OnceLock::new()),
    };

    let view = json!({"request": {"chat_id": chat, "action": {"kind": "view"}}});
    let stream = json!({"request": {"chat_id": chat, "session_id": "absent"}});
    for (path, body) in [(CONTROL, &view), (VIDEO, &stream)] {
        let response = app
            .clone()
            .oneshot(request(path, "POST", None, &body.to_string()))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    let rpc = ApplicationRpc::new(app, ingress, "https://kanto.test").unwrap();
    let call = |path: &str, body: &serde_json::Value| ApplicationRequest {
        auth: ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: device.into(),
            device_secret: [3; 32],
        },
        method: "POST".into(),
        path: path.into(),
        content_type: "application/json".into(),
        body: serde_json::to_vec(body).unwrap(),
    };
    let mut response = rpc.handle(peer, call(CONTROL, &view)).await;
    assert_eq!(response.head.status, 200);
    let mut body = Vec::new();
    while let Some(chunk) = response.body.next().await {
        body.extend(chunk.unwrap());
        assert!(body.len() <= 4096);
    }
    let reply: DesktopReply = serde_json::from_slice(&body).unwrap();
    assert_eq!(reply.view.state, DesktopState::Stopped);
    assert!(reply.view.session_id.is_none() && reply.view.lease.is_none());

    assert_eq!(
        rpc.handle(peer, call(VIDEO, &stream)).await.head.status,
        409,
        "verified viewer reached the video route but had no live session"
    );
    for (path, body) in [(CONTROL, &view), (VIDEO, &stream)] {
        assert_eq!(
            rpc.handle(wrong_peer, call(path, body)).await.head.status,
            401,
            "another endpoint cannot reuse the device proof on {path}"
        );
    }
    machines.revoke_device(&owner, device).await.unwrap();
    for (path, body) in [(CONTROL, &view), (VIDEO, &stream)] {
        assert_eq!(
            rpc.handle(peer, call(path, body)).await.head.status,
            401,
            "revoked caller cannot use {path}"
        );
    }
}
