//! Disposable real TCP evidence: policy is measured at dispatch, not a source seam.
use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn endpoint() -> (String, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        let mut data = Vec::new();
        loop {
            let mut chunk = [0; 1024];
            let count = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut chunk))
                .await
                .unwrap()
                .unwrap();
            assert!(count > 0 && data.len() + count <= 16 * 1024);
            data.extend_from_slice(&chunk[..count]);
            if data.windows(4).any(|part| part == b"\r\n\r\n") {
                break;
            }
        }
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok")
            .await
            .unwrap();
        String::from_utf8(data)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .to_owned()
    });
    (url, task)
}

#[tokio::test]
async fn mcp_capture_refuses_actual_post_redirect_without_forwarding_bearer() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    crate::storage::db::migrations::canonical::migrate(&database)
        .await
        .unwrap();
    crate::storage::db::queries::identity::create_initial_admin(
        &database, "owner", "owner", "fixture", 1,
    )
    .await
    .unwrap();
    let root = crate::storage::db::test_support::TestDirectory::new();
    let store = crate::storage::installed::DurableStore::from_test_database(
        database.clone(),
        root.to_path_buf(),
    );
    let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let custody = resources.credentials.clone();
    let settings = NetworkSettings::new(database, custody);
    settings
        .save(
            &caller,
            SaveNetworkSettingsRequest {
                expected_revision: 0,
                configuration: NetworkConfiguration {
                    default_egress: EgressBinding::Direct,
                    proxies: vec![],
                    overrides: vec![],
                },
            },
        )
        .await
        .unwrap();
    let captured = settings
        .http_client(
            "owner",
            None,
            &NetworkTarget {
                consumer: Some(NetworkScope::Mcp("disposable".into())),
                ..Default::default()
            },
            1,
        )
        .await
        .unwrap();
    assert!(captured.refuses_redirects());
    assert!(captured.clone().refuses_redirects());
    assert!(!settings
        .http_client("owner", None, &NetworkTarget::default(), 1)
        .await
        .unwrap()
        .refuses_redirects());
    let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let redirect = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/mcp", redirect.local_addr().unwrap());
    let location = format!(
        "http://{}/must-not-receive",
        destination.local_addr().unwrap()
    );
    let server = tokio::spawn(async move {
        let (mut socket, _) = tokio::time::timeout(Duration::from_secs(3), redirect.accept())
            .await
            .unwrap()
            .unwrap();
        let mut bytes = Vec::new();
        loop {
            let mut part = [0; 1024];
            let count = tokio::time::timeout(Duration::from_secs(3), socket.read(&mut part))
                .await
                .unwrap()
                .unwrap();
            assert!(count > 0 && bytes.len() + count <= 16 * 1024);
            bytes.extend_from_slice(&part[..count]);
            if bytes
                .windows(4)
                .position(|p| p == b"\r\n\r\n")
                .is_some_and(|end| bytes.len() >= end + 6)
            {
                break;
            }
        }
        let request = String::from_utf8(bytes).unwrap();
        assert!(request.starts_with("POST /mcp HTTP/1.1\r\n"));
        assert!(request
            .to_ascii_lowercase()
            .contains("authorization: bearer disposable-mcp-bearer\r\n"));
        socket.write_all(format!("HTTP/1.1 302 Found\r\nLocation: {location}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
    });
    let response = tokio::time::timeout(
        Duration::from_secs(3),
        captured
            .for_dispatch(1)
            .await
            .unwrap()
            .post(url)
            .bearer_auth("disposable-mcp-bearer")
            .body("{}")
            .send(),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::FOUND);
    server.await.unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(250), destination.accept())
            .await
            .is_err(),
        "redirect destination must never receive a connection or bearer"
    );
    drop(response);
    drop(captured);
    drop(settings);
}

#[tokio::test]
async fn saved_proxy_reaches_the_proxy_and_exact_bypass_reaches_the_destination() {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    crate::storage::db::migrations::canonical::migrate(&database)
        .await
        .unwrap();
    crate::storage::db::queries::identity::create_initial_admin(
        &database, "owner", "owner", "fixture", 1,
    )
    .await
    .unwrap();
    let root = crate::storage::db::test_support::TestDirectory::new();
    let store = crate::storage::installed::DurableStore::from_test_database(
        database.clone(),
        root.to_path_buf(),
    );
    let resources = crate::resources::RuntimeResources::from_store(store, &root).unwrap();
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let custody = resources.credentials.clone();
    let settings = NetworkSettings::new(database.clone(), custody);
    let (proxy, proxy_received) = endpoint().await;
    let configuration = NetworkConfiguration {
        default_egress: EgressBinding::Proxy("proxy".into()),
        proxies: vec![ProxyEndpoint {
            id: "proxy".into(),
            label: "Disposable proxy".into(),
            url: proxy,
            username: None,
            password: None,
            bypass_hosts: vec!["127.0.0.1".into()],
        }],
        overrides: vec![],
    };
    settings
        .save(
            &caller,
            SaveNetworkSettingsRequest {
                expected_revision: 0,
                configuration,
            },
        )
        .await
        .unwrap();
    let captured = settings
        .http_client("owner", None, &NetworkTarget::default(), 1)
        .await
        .unwrap();
    assert_eq!(
        captured
            .for_dispatch(1)
            .await
            .unwrap()
            .get("http://network-proof.invalid/proof")
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "ok"
    );
    assert_eq!(
        proxy_received.await.unwrap(),
        "GET http://network-proof.invalid/proof HTTP/1.1"
    );
    let (destination, received) = endpoint().await;
    assert_eq!(
        captured
            .for_dispatch(1)
            .await
            .unwrap()
            .get(format!("{destination}/bypass"))
            .send()
            .await
            .unwrap()
            .text()
            .await
            .unwrap(),
        "ok"
    );
    assert_eq!(received.await.unwrap(), "GET /bypass HTTP/1.1");
    // Unsupported WebSocket proxy enforcement refuses before any socket. No
    // direct downgrade, DNS attempt, provider/connector credential or retry.
    assert_eq!(
        settings
            .websocket_support("owner", None, &NetworkTarget::default())
            .await,
        Err(Failure::Unavailable)
    );
    settings
        .save(
            &caller,
            SaveNetworkSettingsRequest {
                expected_revision: 1,
                configuration: NetworkConfiguration {
                    default_egress: EgressBinding::Direct,
                    proxies: vec![],
                    overrides: vec![],
                },
            },
        )
        .await
        .unwrap();
    assert!(settings
        .websocket_support("owner", None, &NetworkTarget::default())
        .await
        .is_ok());
    assert_eq!(
        captured.websocket_support(),
        Err(Failure::Unavailable),
        "a new policy cannot downgrade the already captured proxy route"
    );
    crate::storage::db::queries::settings_fixtures::disable_principal(&database, "owner").await;
    assert!(matches!(
        captured.for_dispatch(2).await,
        Err(Failure::Forbidden)
    ));
    drop(captured);
    drop(settings);
}
