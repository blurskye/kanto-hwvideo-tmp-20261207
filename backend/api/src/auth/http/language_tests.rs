use super::*;
use dioxus::server::axum::{
    body::Body, http::Request, middleware, routing::post, Extension, Router,
};
use kanto_runtime::projects::language::LiveLanguageCaller;
use std::os::unix::fs::PermissionsExt;
use tower::ServiceExt;

#[tokio::test]
async fn language_effect_context_requires_live_session_or_real_paired_proof() {
    async fn inspect(
        Extension(caller): Extension<LiveLanguageCaller>,
        Extension(principal): Extension<Principal>,
    ) -> StatusCode {
        assert_eq!(caller.principal(), &principal);
        StatusCode::NO_CONTENT
    }
    fn request() -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri("/api/projects/language/lsp")
            .header("host", "language.test")
            .header("content-type", "application/json")
            .body(Body::from("{}"))
            .unwrap()
    }
    let root = std::env::temp_dir().join(format!("kanto-language-auth-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    store.migrate().await.unwrap();
    store
        .identity()
        .create_initial_admin("owner", "Owner", "unused fixture hash", 1)
        .await
        .unwrap();
    let timestamp = now().unwrap();
    let session = store
        .identity()
        .issue_session("owner", timestamp)
        .await
        .unwrap();
    let owner = store
        .identity()
        .authenticate(&session.token, timestamp)
        .await
        .unwrap()
        .unwrap();
    let state = HttpState::new(&store, root.clone(), "https://language.test").unwrap();
    let app = Router::new()
        .route("/api/projects/language/lsp", post(inspect))
        .layer(middleware::from_fn_with_state(state, gate));
    let mut forged = request();
    forged
        .headers_mut()
        .insert("x-kanto-principal", "owner".parse().unwrap());
    assert_eq!(
        app.clone().oneshot(forged).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let mut principal_only = request();
    principal_only.extensions_mut().insert(owner.clone());
    assert_eq!(
        app.clone().oneshot(principal_only).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let bearer = || {
        let mut request = request();
        request.headers_mut().insert(
            "authorization",
            format!("Bearer {}", session.token).parse().unwrap(),
        );
        request
    };
    assert_eq!(
        app.clone().oneshot(bearer()).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    store
        .identity()
        .revoke_session(&session.token)
        .await
        .unwrap();
    assert_eq!(
        app.clone().oneshot(bearer()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let (_pairing_root, pairing_caller) = crate::test_directory::pairing_caller(&store).await;
    let endpoint = "a".repeat(64);
    let id = "dev_AAAAAAAAAAAAAAAAAAAA";
    store
        .machines()
        .create_pairing_invitation(
            &pairing_caller,
            "invite_AAAAAAAAAAAAAAAAAAAA",
            &kanto_runtime::machines::secret_hash(&[1; 32]),
            timestamp + 60,
            timestamp,
        )
        .await
        .unwrap();
    store
        .machines()
        .pair_device(
            "invite_AAAAAAAAAAAAAAAAAAAA",
            &[1; 32],
            &endpoint,
            id,
            "Phone",
            &[3; 32],
            timestamp,
        )
        .await
        .unwrap();
    let proof = store
        .machines()
        .authenticate_device_authority(&endpoint, id, &[3; 32], timestamp)
        .await
        .unwrap();
    let paired = || {
        let mut request = request();
        request
            .extensions_mut()
            .insert(VerifiedDevice::from_device(proof.clone()));
        request
    };
    assert_eq!(
        app.clone().oneshot(paired()).await.unwrap().status(),
        StatusCode::NO_CONTENT
    );
    store
        .machines()
        .revoke_device(&pairing_caller, id)
        .await
        .unwrap();
    assert_eq!(
        app.clone().oneshot(paired()).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    drop(app);
    drop(store);
    std::fs::remove_dir_all(root).unwrap();
}
