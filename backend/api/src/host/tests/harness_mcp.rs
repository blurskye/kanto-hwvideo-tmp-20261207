use super::*;
use crate::host::ENGINE_MCP_PATH;
mod registered;

#[tokio::test]
async fn engine_mcp_never_uses_a_login_cookie_or_unauthenticated_body_as_tool_authority() {
    let (_root, store, app) = crate::host::tests::app().await;
    let session = store
        .identity()
        .issue_session("owner", crate::auth::http::now().unwrap())
        .await
        .unwrap();
    for token in [None, Some("a".repeat(64)), Some(session.token.clone())] {
        let response = app
            .clone()
            .oneshot(crate::host::tests::request(
                ENGINE_MCP_PATH,
                "POST",
                token.as_deref(),
                "not JSON",
            ))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "capability purpose authentication must precede MCP decode/effect"
        );
    }
    let request = Request::builder()
        .uri(ENGINE_MCP_PATH)
        .method("POST")
        .header("host", "kanto.test")
        .header("origin", "https://kanto.test")
        .header("cookie", format!("kanto_session={}", session.token))
        .body(Body::from("not JSON"))
        .unwrap();
    assert_eq!(
        app.clone().oneshot(request).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let request = Request::builder()
        .uri(ENGINE_MCP_PATH)
        .method("POST")
        .header("host", "attacker.test")
        .header("authorization", format!("Bearer {}", "a".repeat(64)))
        .body(Body::from("{}"))
        .unwrap();
    assert_eq!(
        app.oneshot(request).await.unwrap().status(),
        StatusCode::MISDIRECTED_REQUEST
    );
}
