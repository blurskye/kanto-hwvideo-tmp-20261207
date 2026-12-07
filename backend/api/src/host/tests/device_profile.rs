//! Real registered routes and Iroh ingress, with disposable pairing proofs.
use super::*;
use crate::{application_rpc::ApplicationRpc, machines::MachineIngress};
use futures_util::StreamExt;
use kanto_iroh_transport::{
    application::{ApplicationRequest, ApplicationService},
    ControlRequest, SecretKey, PROTOCOL_VERSION,
};
use std::sync::{Arc, OnceLock};

#[tokio::test]
async fn pairing_ticket_inspection_is_not_an_http_route() {
    let (_root, store, app) = app().await;
    let session = store
        .identity()
        .issue_session("owner", crate::auth::http::now().unwrap())
        .await
        .unwrap();
    let response = app
        .oneshot(request(
            "/api/iroh/ticket/inspect",
            "POST",
            Some(&session.token),
            r#"{"ticket":"not a ticket"}"#,
        ))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn only_verified_device_can_rename_itself_without_changing_pairing() {
    let (_root, store, app) = app().await;
    let now = crate::auth::http::now().unwrap();
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let (_pairing_root, pairing_caller) = crate::test_directory::pairing_caller(&store).await;
    let owner = pairing_caller.principal();
    let peer = SecretKey::from_bytes(&[5; 32]).public();
    let victim_peer = SecretKey::from_bytes(&[6; 32]).public();
    let own = "dev_AAAAAAAAAAAAAAAAAAAA";
    let victim = "dev_BBBBBBBBBBBBBBBBBBBB";
    for (id, endpoint, name) in [(own, peer, "Phone"), (victim, victim_peer, "Other phone")] {
        let invite = format!("invite_{id}");
        store
            .machines()
            .create_pairing_invitation(
                &pairing_caller,
                &invite,
                &kanto_runtime::machines::secret_hash(&[1; 32]),
                now + 60,
                now,
            )
            .await
            .unwrap();
        store
            .machines()
            .pair_device(
                &invite,
                &[1; 32],
                &endpoint.to_string(),
                id,
                name,
                &[3; 32],
                now,
            )
            .await
            .unwrap();
    }
    let ingress = MachineIngress {
        service: store.machines().clone(),
        endpoint: Arc::new(OnceLock::new()),
    };
    let app = app.layer(Extension(ingress.clone()));
    let body = format!(r#"{{"expected":"Phone","name":"My phone","device_id":"{victim}"}}"#);
    // Even an authenticated owner cannot manufacture a device proof using JSON/headers.
    let mut forged = request(
        "/api/machines/device/name/save",
        "POST",
        Some(&session.token),
        &body,
    );
    forged
        .headers_mut()
        .insert("x-kanto-device-id", own.parse().unwrap());
    let response = app.clone().oneshot(forged).await.unwrap();
    assert!(!response.status().is_success());
    assert_eq!(
        store.machines().device_name(owner, own).await.unwrap(),
        "Phone"
    );
    let rpc = ApplicationRpc::new(app, ingress, "https://kanto.test").unwrap();
    let request = |body: &str| ApplicationRequest {
        auth: ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: own.into(),
            device_secret: [3; 32],
        },
        method: "POST".into(),
        path: "/api/machines/device/name/save".into(),
        content_type: "application/json".into(),
        body: body.as_bytes().to_vec(),
    };
    let before = store.machines().iroh_device(own).await.unwrap().unwrap();
    let response = rpc.handle(peer, request(&body)).await;
    assert_eq!(response.head.status, 200);
    assert_eq!(
        store.machines().device_name(owner, own).await.unwrap(),
        "My phone"
    );
    assert_eq!(
        store.machines().device_name(owner, victim).await.unwrap(),
        "Other phone"
    );
    let after = store.machines().iroh_device(own).await.unwrap().unwrap();
    assert_eq!(before.auth_secret_hash, after.auth_secret_hash);
    assert_eq!(before.endpoint_id, after.endpoint_id);
    let mut stale = rpc
        .handle(peer, request(r#"{"expected":"Phone","name":"Stale name"}"#))
        .await;
    assert_eq!(stale.head.status, 409, "stale expected device name");
    let mut bytes = Vec::new();
    while let Some(chunk) = stale.body.next().await {
        bytes.extend(chunk.unwrap());
        assert!(bytes.len() <= 4096);
    }
    assert!(String::from_utf8_lossy(&bytes).contains("Device changed or is unavailable"));
    let after_stale = store.machines().iroh_device(own).await.unwrap().unwrap();
    assert_eq!(after_stale.device_name, "My phone");
    assert_eq!(after_stale.auth_secret_hash, before.auth_secret_hash);
    assert_eq!(after_stale.endpoint_id, before.endpoint_id);
    assert_eq!(after_stale.user_id, before.user_id);
    assert_eq!(
        rpc.handle(victim_peer, request(&body)).await.head.status,
        401,
        "foreign endpoint"
    );
    store
        .machines()
        .revoke_device(&pairing_caller, own)
        .await
        .unwrap();
    assert_eq!(
        rpc.handle(peer, request(&body)).await.head.status,
        401,
        "revoked proof"
    );
}
