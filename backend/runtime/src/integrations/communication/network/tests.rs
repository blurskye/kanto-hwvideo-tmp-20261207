//! Disposable last-boundary probes: stopped, rebound or owner A-B-A connector authority must be
//! refused before any HTTP dial or socket frame.
use super::*;
struct Current(Arc<crate::resources::RuntimeLifecycle>);
impl HttpDispatchGuard for Current {
    fn authorize(&self) -> AdmissionFuture<'_, ()> {
        Box::pin(async {
            anyhow::ensure!(
                !self.0.is_stopping(),
                "Fixture lifecycle stopped; no dispatch."
            );
            Ok(())
        })
    }
}
pub(crate) async fn disposable_transport(
    client: reqwest::Client,
    lifecycle: Arc<crate::resources::RuntimeLifecycle>,
) -> ConnectorTransport {
    CapturedConnectorHttp(client, None)
        .capture("fixture", "fixture", Arc::new(Current(lifecycle)))
        .await
        .unwrap()
}
#[tokio::test]
async fn retained_settings_connector_stop_denies_last_http_and_socket_boundary() {
    let root = std::env::temp_dir().join(format!("kanto-connector-net-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", "unused fixture hash", 1)
        .await
        .unwrap();
    let resources = crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
    let custody = resources.credentials.clone();
    let owner = SettingsConnectorHttp::new(NetworkSettings::new(store.database.clone(), custody));
    let now = super::super::now().unwrap();
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let caller =
        crate::identity::caller::AuthenticatedCaller::from_session(resources, session.token)
            .await
            .unwrap();
    owner
        .settings
        .save(
            &caller,
            kanto_contracts::network_settings::SaveNetworkSettingsRequest {
                expected_revision: 0,
                configuration: kanto_contracts::network_settings::NetworkConfiguration {
                    default_egress: kanto_contracts::network_settings::EgressBinding::Direct,
                    proxies: vec![],
                    overrides: vec![],
                },
            },
        )
        .await
        .unwrap();
    let lifecycle = crate::resources::RuntimeLifecycle::new_shared();
    let capture = owner
        .capture(
            "owner",
            "fixture-connection",
            Arc::new(Current(lifecycle.clone())),
        )
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let request = || capture.post(url.as_str()).bearer_auth("fixture-secret");
    let headers = reqwest::header::HeaderMap::from_iter([(
        reqwest::header::AUTHORIZATION,
        reqwest::header::HeaderValue::from_static("Bearer fixture-secret"),
    )]);
    assert_eq!(
        capture.websocket_headers(headers.clone()).await.unwrap()[reqwest::header::AUTHORIZATION],
        "Bearer fixture-secret"
    );
    let mut peer = tokio::task::JoinSet::new();
    peer.spawn(async move {
        use tokio::io::AsyncWriteExt;
        let (mut socket, _) = listener.accept().await.unwrap();
        let (head, _) = super::super::tests::read_http_request(&mut socket)
            .await
            .unwrap();
        assert!(head.lines().any(|line| {
            line.split_once(':').is_some_and(|(name, value)| {
                name.eq_ignore_ascii_case("authorization")
                    && value.trim() == "Bearer fixture-secret"
            })
        }));
        socket
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        listener
    });
    assert_eq!(
        request().send().await.unwrap().status(),
        reqwest::StatusCode::OK
    );
    let listener = peer.join_next().await.unwrap().unwrap();
    let retained = request();
    lifecycle.request_stop();
    let error = retained.send().await.unwrap_err().to_string();
    assert_eq!(error, "Fixture lifecycle stopped; no dispatch.");
    let error = capture
        .websocket_headers(headers)
        .await
        .unwrap_err()
        .to_string();
    assert_eq!(error, "Fixture lifecycle stopped; no dispatch.");
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), listener.accept())
            .await
            .is_err()
    );
    std::fs::remove_dir_all(root).unwrap();
}

async fn runtime_fixture() -> (ConnectorRuntime, db::ConnectionRecord, std::path::PathBuf) {
    let database = db::delegation::tests::fixture().await;
    let root = std::env::temp_dir().join(format!("kanto-transport-guard-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let custody =
        crate::credentials::CredentialCustody::open(&root, Arc::new(tokio::sync::Mutex::new(())))
            .unwrap();
    let runtime = ConnectorRuntime::new(
        database,
        custody,
        crate::resources::RuntimeLifecycle::new_shared(),
        Arc::new(CapturedConnectorHttp(
            reqwest::Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()
                .unwrap(),
            None,
        )),
        Arc::new(super::super::UnavailableAdmission),
    );
    let mut tx = runtime.database.transaction().await.unwrap();
    let record = db::get(&mut tx, "owner", "connection")
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    (runtime, record, root)
}
#[tokio::test]
async fn telegram_denial_survives_edits_only_for_the_same_bot() {
    check_telegram_edit(false).await;
    check_telegram_edit(true).await;
}

async fn check_telegram_edit(replace_bot: bool) {
    use crate::integrations::communication::inbound::VerifiedMessage;
    use kanto_contracts::connectors::{CredentialCheck, SwitchConnector};

    let (runtime, record, root) = runtime_fixture().await;
    let guard = CurrentConnector::capture(&runtime, &record, Some(1), None, None)
        .await
        .unwrap();
    let mut draft = record.definition.draft.clone();
    let bot = draft.bot_id.clone();
    let message = VerifiedMessage {
        event_id: "5".into(),
        sender_id: "43".into(),
        destination: draft.access.destinations[0].clone(),
        text: "fixture".into(),
        mentioned: true,
    };
    runtime
        .receive(&guard, Some(message.clone()), r#"{"offset":6}"#)
        .await
        .unwrap();

    // No offset was sent back to Telegram before editing broadened access.
    draft.access.sender_ids.push(message.sender_id.clone());
    let id = &record.definition.id;
    let mut tx = runtime.database.write_transaction().await.unwrap();
    db::save(
        &mut tx,
        "owner",
        id,
        Some(1),
        &draft,
        &record.credentials,
        2,
    )
    .await
    .unwrap();
    let identity = if replace_bot {
        "replacement".to_owned()
    } else {
        record.identity.unwrap()
    };
    db::checked(
        &mut tx,
        "owner",
        id,
        2,
        &CredentialCheck {
            connection_id: id.clone(),
            revision: 2,
            identity: identity.clone(),
            checked_at: 2,
            scopes: vec![],
            explanation: "fixture metadata".into(),
        },
    )
    .await
    .unwrap();
    let binding = db::switch(
        &mut tx,
        "owner",
        &SwitchConnector {
            bot_id: bot,
            expected_binding_revision: 2,
            expected_connection_id: None,
            connection_id: Some(id.clone()),
            expected_connection_revision: Some(2),
        },
        2,
    )
    .await
    .unwrap();
    let current = db::get(&mut tx, "owner", id).await.unwrap().unwrap();
    let cursor: serde_json::Value = serde_json::from_str(&current.cursor).unwrap();
    assert_eq!(cursor["offset"].as_i64(), (!replace_bot).then_some(6));
    tx.commit().await.unwrap();

    let guard = CurrentConnector::capture(&runtime, &current, Some(binding.revision), None, None)
        .await
        .unwrap();
    let mut fresh = message.clone();
    fresh.event_id = "6".into();
    runtime
        .receive(&guard, Some(message), r#"{"offset":6}"#)
        .await
        .unwrap();
    runtime
        .receive(&guard, Some(fresh), r#"{"offset":7}"#)
        .await
        .unwrap();
    // Dispatch only exposes one pending delivery per conversation at a time.
    // Inspect both received rows here; the test is about admission and deduplication.
    let payloads: Vec<String> = sqlx::query_scalar(
        "select payload from connector_inbound where connection_id=$1 and state='received'",
    )
    .bind(id)
    .fetch_all(runtime.database.sqlite_pool().unwrap())
    .await
    .unwrap();
    let mut events = payloads
        .iter()
        .map(|payload| {
            let payload: serde_json::Value = serde_json::from_str(payload).unwrap();
            payload["message"]["event_id"].as_str().unwrap().to_owned()
        })
        .collect::<Vec<_>>();
    events.sort();
    let mut expected = vec![format!("{identity}:6")];
    if replace_bot {
        expected.insert(0, format!("{identity}:5"));
    }
    assert_eq!(events, expected);
}

#[tokio::test]
async fn corrupt_received_row_does_not_stop_admission_pass() {
    let (runtime, _, root) = runtime_fixture().await;
    let database = &runtime.database;
    db::delegation::tests::event(database, "valid").await;
    let mut tx = database.write_transaction().await.unwrap();
    db::receive(
        &mut tx,
        "bad",
        "connection",
        1,
        1,
        "bad-platform-event",
        "another-conversation",
        "42",
        "{",
        true,
        1,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    runtime.admit_pending().await.unwrap();
    // The fixture does not install work admission. Both rows must have been
    // processed and blocked, not left received or claimed.
    assert!(db::pending_inbound(database, "").await.unwrap().is_empty());
    let activity = db::activity(
        database,
        "owner",
        &kanto_contracts::connectors::ConnectorActivityRequest {
            id: "connection".into(),
            after: 0,
            limit: 100,
        },
    )
    .await
    .unwrap();
    let blocked: Vec<_> = activity
        .items
        .iter()
        .filter(|item| item.kind == "blocked")
        .collect();
    assert_eq!(blocked.len(), 2);
    assert!(blocked
        .iter()
        .any(|item| item.explanation == "Saved message data is invalid; no work was started."));
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn actual_binding_guard_rejects_owner_aba_after_capture_without_dial_or_frame() {
    let (runtime, record, root) = runtime_fixture().await;
    let guard = CurrentConnector::capture(&runtime, &record, Some(1), None, None)
        .await
        .unwrap();
    let transport = runtime
        .http
        .capture("owner", "connection", guard.clone())
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let request = transport
        .post(format!("http://{}", listener.local_addr().unwrap()))
        .bearer_auth("protected-loopback-only");
    // Real epoch triggers, not an always-success callback or current role alone.
    for role in ["user", "admin"] {
        db::transport::fixture_role(&runtime.database, role).await;
    }
    assert!(guard.authorize().await.is_err());
    assert!(request.send().await.is_err());
    assert!(transport.socket_effect().await.is_err());
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(30), listener.accept())
            .await
            .is_err()
    );
    std::fs::remove_dir_all(root).unwrap();
}
#[tokio::test]
async fn actual_binding_guard_rejects_disconnect_rebind_and_retained_session_stop() {
    let (runtime, record, root) = runtime_fixture().await;
    let (stop, receiver) = tokio::sync::watch::channel(false);
    let guard = CurrentConnector::capture(&runtime, &record, Some(1), Some(receiver), None)
        .await
        .unwrap();
    let binding_guard = CurrentConnector::capture(&runtime, &record, Some(1), None, None)
        .await
        .unwrap();
    guard.authorize_after_transport().await.unwrap();
    stop.send_replace(true);
    assert!(guard.authorize_after_transport().await.is_err());
    assert!(guard.authorize().await.is_err());
    stop.send_replace(false);
    assert!(guard.authorize().await.is_err()); // Observed stop cannot revive.
                                               // Even a fresh guard for an old durable binding cannot cross rebind A-B-A.
    let mut tx = runtime.database.write_transaction().await.unwrap();
    db::switch(
        &mut tx,
        "owner",
        &kanto_contracts::connectors::SwitchConnector {
            bot_id: "bot".into(),
            expected_binding_revision: 1,
            expected_connection_id: Some("connection".into()),
            connection_id: None,
            expected_connection_revision: None,
        },
        1,
    )
    .await
    .unwrap();
    db::switch(
        &mut tx,
        "owner",
        &kanto_contracts::connectors::SwitchConnector {
            bot_id: "bot".into(),
            expected_binding_revision: 2,
            expected_connection_id: None,
            connection_id: Some("connection".into()),
            expected_connection_revision: Some(1),
        },
        1,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(binding_guard.authorize_after_transport().await.is_err());
    assert!(binding_guard.authorize().await.is_err());
    assert!(guard.authorize().await.is_err());
    std::fs::remove_dir_all(root).unwrap();
}
