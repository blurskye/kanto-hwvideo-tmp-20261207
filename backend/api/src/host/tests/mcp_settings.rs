//! MCP settings through the authenticated, registered HTTP API.
use super::*;
use kanto_contracts::mcp_settings::*;
use serde_json::{json, Value};

async fn post(app: &Router, token: &str, path: &str, body: Value) -> (StatusCode, Value) {
    let response = app
        .clone()
        .oneshot(request(path, "POST", Some(token), &body.to_string()))
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 128 * 1024).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

#[tokio::test]
async fn mcp_stdio_settings_round_trip_rejects_inline_credentials_and_stale_updates() {
    let (_root, store, app) = app().await;
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let token = session.token.as_str();
    let definition = json!({"id":"local", "label":"Local server", "transport":{
        "kind":"stdio", "executable":"python3", "arguments":["server.py", "argument with spaces"],
        "project_id":"", "environment":[{"name":"API_KEY", "secret":{"id":"named-key", "revision":1}}]
    }});
    let (status, value) = post(
        &app,
        token,
        "/api/settings/mcp/save",
        json!({"request":{
            "expected_revision":null, "definition":definition
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{value}");
    let saved: McpServerView = serde_json::from_value(value).unwrap();
    assert!(!saved.enabled);
    assert!(saved.allowed_tools.is_empty());
    let (status, listed) = post(&app, token, "/api/settings/mcp/list", json!({"after":null})).await;
    assert_eq!(status, StatusCode::OK);
    let listed: McpPage = serde_json::from_value(listed).unwrap();
    assert_eq!(listed.items, vec![saved.clone()]);

    let mut inline = definition.clone();
    inline["transport"]["environment"] = json!([{"name":"API_KEY", "value":"never-inline"}]);
    let mut argument = definition.clone();
    argument["transport"]["arguments"] = json!(["--token=never-inline"]);
    for definition in [inline, argument] {
        let body = json!({"request":{
            "expected_revision":saved.reference.revision, "definition":definition
        }});
        let response = app
            .clone()
            .oneshot(request(
                "/api/settings/mcp/save",
                "POST",
                Some(token),
                &body.to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("never-inline"));

        let (status, listed) =
            post(&app, token, "/api/settings/mcp/list", json!({"after":null})).await;
        assert_eq!(status, StatusCode::OK);
        let listed: McpPage = serde_json::from_value(listed).unwrap();
        assert_eq!(listed.items, vec![saved.clone()]);
    }
    let (status, configured) = post(
        &app,
        token,
        "/api/settings/mcp/configure",
        json!({"request":{
            "reference":saved.reference, "enabled":true, "policy_revision":0,"allowed_tools":[]
        }}),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{configured}");
    let configured: McpServerView = serde_json::from_value(configured).unwrap();
    assert!(configured.enabled, "stdio no longer has a refusal gate");
    assert_eq!(configured.definition, saved.definition);
    let (status, refusal) = post(
        &app,
        token,
        "/api/settings/mcp/save",
        json!({"request":{
            "expected_revision":saved.reference.revision, "definition":definition
        }}),
    )
    .await;
    assert_eq!(
        status,
        StatusCode::CONFLICT,
        "stale saves must not change a definition"
    );
    let message = "MCP revision changed; reload before retrying.";
    assert_eq!(
        refusal,
        json!({
            "code": 409,
            "message": format!("error running server function: {message} (details: None)"),
            "data": {"ServerError": {"code": 409, "message": message}},
        })
    );
    let (status, _) = post(
        &app,
        token,
        "/api/settings/mcp/remove",
        json!({"reference":configured.reference}),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    let (_, listed) = post(&app, token, "/api/settings/mcp/list", json!({"after":null})).await;
    assert!(serde_json::from_value::<McpPage>(listed)
        .unwrap()
        .items
        .is_empty());
}
