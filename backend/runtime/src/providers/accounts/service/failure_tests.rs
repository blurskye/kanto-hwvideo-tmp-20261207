use super::late_authorization_tests::{credential_edit, fixture};
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// One response per catalog request, all on loopback.
async fn catalog_server(
    replies: Vec<(u16, serde_json::Value)>,
) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        for (status, body) in replies {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut header = Vec::new();
            let mut byte = [0];
            while !header.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).await.unwrap();
                header.push(byte[0]);
                assert!(header.len() < 16384);
            }
            let body = body.to_string();
            socket.write_all(format!("HTTP/1.1 {status} Test\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    (url, task)
}

#[tokio::test]
async fn rejected_keys_keep_each_common_provider_message_shape() {
    for body in [
        serde_json::json!({"error":{"message":"  api key revoked \n"}}),
        serde_json::json!({"error":"api key revoked"}),
        serde_json::json!({"message":"api key revoked"}),
        serde_json::json!({"detail":"api key revoked"}),
    ] {
        let (url, server) = catalog_server(vec![(403, body)]).await;
        let response = reqwest::get(&url).await.unwrap();
        let error = crate::providers::discovery::read_catalog_response(response, &url, &[])
            .await
            .unwrap_err();
        assert_eq!(
            error.to_string(),
            "The provider rejected the key: api key revoked"
        );
        server.await.unwrap();
    }
}

#[tokio::test]
async fn provider_messages_scrub_keys_headers_and_long_tokens_before_truncating() {
    let body = serde_json::json!({"message":format!("revoked tiny-key sk-secret ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789\nAuthorization: Bearer private\n{}", "字".repeat(220))});
    let (url, server) = catalog_server(vec![(401, body)]).await;
    let response = reqwest::get(&url).await.unwrap();
    let error = crate::providers::discovery::read_catalog_response(response, &url, &["tiny-key"])
        .await
        .unwrap_err();
    let line = error.to_string();
    assert!(
        line.starts_with(
            "The provider rejected the key: revoked [redacted] [redacted] [redacted] [redacted] "
        ),
        "{line}"
    );
    assert!(line.chars().count() <= "The provider rejected the key: ".len() + 200);
    assert!(!line.contains("private"));
    server.await.unwrap();
}

#[tokio::test]
async fn missing_catalog_names_the_models_url() {
    let (url, server) = catalog_server(vec![(404, serde_json::json!({}))]).await;
    let endpoint = format!("{url}/proxy/openai/compatible/v1/models");
    let response = reqwest::get(&endpoint).await.unwrap();
    let error = crate::providers::discovery::read_catalog_response(response, &endpoint, &[])
        .await
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        format!("Model list not found at {endpoint}")
    );
    server.await.unwrap();
}

#[tokio::test]
async fn missing_catalog_url_scrubs_secrets_without_losing_routing() {
    let (url, server) = catalog_server(vec![(404, serde_json::json!({}))]).await;
    let response = reqwest::get(&url).await.unwrap();
    let endpoint = "https://user:password@api.example.com/proxy/sk-secret/ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789/tiny-key/models?token=private#private";
    let error =
        crate::providers::discovery::read_catalog_response(response, endpoint, &["tiny-key"])
            .await
            .unwrap_err();
    assert_eq!(error.to_string(), "Model list not found at https://api.example.com/proxy/[redacted]/[redacted]/[redacted]/models");
    server.await.unwrap();
}

#[tokio::test]
async fn other_provider_errors_keep_status_and_message() {
    let (url, server) =
        catalog_server(vec![(429, serde_json::json!({"message":"Try later"}))]).await;
    let response = reqwest::get(&url).await.unwrap();
    let error = crate::providers::discovery::read_catalog_response(response, &url, &[])
        .await
        .unwrap_err();
    assert_eq!(error.to_string(), "429 Too Many Requests: Try later");
    server.await.unwrap();
}

#[tokio::test]
async fn failed_add_keeps_reason_but_leaves_no_account() {
    let (_root, resources, caller, _) = fixture().await;
    let db = &resources.store.database;
    let (url, server) = catalog_server(vec![(
        403,
        serde_json::json!({"error":{"message":"api key revoked"}}),
    )])
    .await;
    let request = credential_edit(&url, "rejected-add", "secret", "Fixture", None);
    let error = connect_account(db, &resources.credentials, "owner", &request, &caller)
        .await
        .err()
        .unwrap();
    assert_eq!(
        error.to_string(),
        "The provider rejected the key: api key revoked"
    );
    assert!(list_account_views(db, "owner", "custom")
        .await
        .unwrap()
        .is_empty());
    assert!(
        crate::credentials::service::credential(db, &resources.credentials, "owned")
            .await
            .unwrap()
            .is_none()
    );
    let receipt = account_operation_status(db, "owner", "credential-edit:rejected-add")
        .await
        .unwrap();
    assert_eq!(receipt.status, "failed");
    assert_eq!(
        receipt.error.as_deref(),
        Some("The provider rejected the key: api key revoked")
    );
    server.await.unwrap();
    resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await;
    drop((resources, caller));
}

#[tokio::test]
async fn failed_refresh_keeps_account_and_last_model_list() {
    let (_root, resources, caller, _) = fixture().await;
    let db = &resources.store.database;
    let (url, server) = catalog_server(vec![
        (200, serde_json::json!({"data":[{"id":"old-model"}]})),
        (403, serde_json::json!({"detail":"api key revoked"})),
    ])
    .await;
    let request = credential_edit(&url, "good-add", "secret", "Fixture", None);
    let connected = connect_account(db, &resources.credentials, "owner", &request, &caller)
        .await
        .unwrap();
    let old = provider_queries::publication_payload(db, "owner", "owned")
        .await
        .unwrap();
    let error = refresh_account(
        db,
        &resources.credentials,
        "owner",
        "custom",
        "owned",
        "rejected-refresh",
        connected.revision.unwrap(),
        &caller,
    )
    .await
    .unwrap_err();
    assert_eq!(
        error.to_string(),
        "The provider rejected the key: api key revoked"
    );
    assert_eq!(
        provider_queries::publication_payload(db, "owner", "owned")
            .await
            .unwrap(),
        old
    );
    assert_eq!(
        list_account_views(db, "owner", "custom")
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        account_operation_status(db, "owner", "observation-refresh:rejected-refresh")
            .await
            .unwrap()
            .error
            .as_deref(),
        Some("The provider rejected the key: api key revoked")
    );
    server.await.unwrap();
    resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(1))
        .await;
    drop((resources, caller));
}
