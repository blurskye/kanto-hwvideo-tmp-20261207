//! Real registered router: round trip, Chat, unknown project and the 204 reply.
use crate::projects::tests::project_fixture;
use dioxus::server::axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use kanto_contracts::{projects::RememberedAccess, runs::access::AccessScope};
use serde_json::{json, Value};
use tower::ServiceExt;

fn request(method: &str, token: &str, body: Option<Value>) -> Request<Body> {
    let builder = Request::builder()
        .method(method)
        .uri("/api/projects/access")
        .header("host", "access.test")
        .header("authorization", format!("Bearer {token}"));
    match body {
        Some(body) => builder
            .header("content-type", "application/json")
            .body(Body::from(body.to_string())),
        None => builder.body(Body::empty()),
    }
    .unwrap()
}

async fn remembered(app: &Router, token: &str) -> RememberedAccess {
    let response = app
        .clone()
        .oneshot(request("GET", token, None))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}

async fn save(app: &Router, token: &str, body: Value) -> StatusCode {
    app.clone()
        .oneshot(request("PUT", token, Some(body)))
        .await
        .unwrap()
        .status()
}

#[tokio::test]
async fn remembered_access_routes_round_trip_and_refuse_an_unknown_project() {
    let (_root, _store, app, _resources, token, project) =
        project_fixture("remembered-access", "https://access.test").await;
    assert_eq!(remembered(&app, &token).await, RememberedAccess::default());
    assert_eq!(
        save(
            &app,
            &token,
            json!({"project_id": null, "access_scope": "read_only"})
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        save(
            &app,
            &token,
            json!({"project_id": project, "access_scope": "full_access"})
        )
        .await,
        StatusCode::NO_CONTENT
    );
    assert_eq!(
        save(
            &app,
            &token,
            json!({"project_id": "missing", "access_scope": "full_access"})
        )
        .await,
        StatusCode::NOT_FOUND
    );
    let saved = remembered(&app, &token).await;
    assert_eq!(saved.chat, Some(AccessScope::ReadOnly));
    assert_eq!(saved.projects.get(&project), Some(&AccessScope::FullAccess));
    assert_eq!(saved.projects.len(), 1);
    assert_eq!(
        serde_json::to_value(&saved).unwrap(),
        json!({"chat": "read_only", "projects": {project.clone(): "full_access"}})
    );
}
