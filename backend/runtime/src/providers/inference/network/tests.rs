//! Real inference reaches only owned loopback listeners. No external DNS or paid
//! provider; an owned loopback inference address is routed through the proxy.
use super::*;
use crate::providers::adapters::{google, ProviderAdapter as _};
use crate::storage::db::queries::providers::{inference as inference_queries, usage_reporting};
use kanto_contracts::{
    network_settings::*,
    providers::{accounts::ConnectProviderAccountRequest, wire::*},
    secrets::*,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

async fn endpoint(body: String) -> (String, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (mut socket, _) =
            tokio::time::timeout(std::time::Duration::from_secs(10), listener.accept())
                .await
                .unwrap()
                .unwrap();
        let mut data = Vec::new();
        loop {
            let mut chunk = [0u8; 4096];
            let n =
                tokio::time::timeout(std::time::Duration::from_secs(10), socket.read(&mut chunk))
                    .await
                    .unwrap()
                    .unwrap();
            assert!(n > 0 && data.len() + n <= 1024 * 1024);
            data.extend_from_slice(&chunk[..n]);
            if let Some(end) = data.windows(4).position(|v| v == b"\r\n\r\n") {
                let head = std::str::from_utf8(&data[..end]).unwrap();
                let length = head
                    .lines()
                    .filter_map(|line| line.split_once(':'))
                    .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .map(|(_, length)| length.trim().parse::<usize>().unwrap())
                    .unwrap_or(0);
                assert!(length <= 1024 * 1024);
                if data.len() >= end + 4 + length {
                    break;
                }
            }
        }
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        socket.write_all(response.as_bytes()).await.unwrap();
        socket.shutdown().await.unwrap();
        String::from_utf8(data).unwrap()
    });
    (address, task)
}

#[tokio::test]
async fn actual_inference_applies_account_proxy_and_shared_password_custody_without_deadlock() {
    let root =
        std::env::temp_dir().join(format!("kanto-inference-egress-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", "owned fixture", 1)
        .await
        .unwrap();
    crate::storage::db::migrations::provider_http_identity::migrate(&store.database)
        .await
        .unwrap();
    let resources = crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let caller = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    let principal = caller.principal().clone();
    let custody = resources.credentials.clone();
    // Keep an owned, unserved destination: successful JSON can come only from
    // the configured proxy. Configured providers correctly refuse remote HTTP.
    let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let inference = format!(
        "http://{}/chat/completions",
        destination.local_addr().unwrap()
    );
    let (models, discovery) = endpoint(serde_json::json!({"data":[{"id":"fixture-model","display_name":"Fixture","limit":{"context":100000,"output":1000},"modalities":{"input":["text"],"output":["text"]},"reasoning":false}]}).to_string()).await;
    crate::providers::accounts::service::connect_account(&store.database, &custody, "owner", &ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
        operation_id: "proxy-account-connect".into(), expected_revision: None,
        id: "fixture-account".into(), provider_id: "custom".into(), label: "Owned fixture".into(),
        credential: serde_json::json!({"api_key":"fixture-only","models_url":format!("{models}/models"),"inference_url":inference,"protocol":"openai_compatible"}).to_string(),
    }, &caller).await.unwrap();
    assert!(discovery
        .await
        .unwrap()
        .starts_with("GET /models HTTP/1.1\r\n"));
    let (proxy, received) = endpoint(serde_json::json!({"choices":[{"message":{"role":"assistant","content":"confirmed"},"finish_reason":"stop"}],"usage":{"prompt_tokens":1,"completion_tokens":1,"total_tokens":2}}).to_string()).await;
    let reference =
        crate::credentials::named::NamedSecrets::new(store.database.clone(), custody.clone())
            .save(
                &principal,
                SaveSecretRequest {
                    id: "proxy-password".into(),
                    expected_revision: None,
                    definition: SecretDefinition {
                        owner: kanto_contracts::secrets::SecretOwner::You,
                        metadata: None,
                        name: "Owned proxy".into(),
                        consumers: vec![SecretConsumer {
                            kind: SecretConsumerKind::ProxyPassword,
                            id: "proxy".into(),
                            slot: "password".into(),
                        }],
                        expires_at: None,
                    },
                    replacement: Some(SecretInput::new("fixture-password".into())),
                },
                1,
            )
            .await
            .unwrap()
            .reference;
    let settings = NetworkSettings::new(store.database.clone(), custody.clone());
    settings
        .save(
            &caller,
            SaveNetworkSettingsRequest {
                expected_revision: 0,
                configuration: NetworkConfiguration {
                    default_egress: EgressBinding::Direct,
                    proxies: vec![ProxyEndpoint {
                        id: "proxy".into(),
                        label: "Owned proxy".into(),
                        url: proxy,
                        username: Some("fixture".into()),
                        password: Some(reference),
                        bypass_hosts: vec![],
                    }],
                    overrides: vec![NetworkOverride {
                        scope: NetworkScope::Account("fixture-account".into()),
                        binding: EgressBinding::Proxy("proxy".into()),
                    }],
                },
            },
        )
        .await
        .unwrap();
    let mut identity = crate::configuration::network::user_agent::UserAgentSettings::default();
    identity.accounts.insert(
        "fixture-account".into(),
        crate::configuration::network::user_agent::AccountUserAgent {
            provider_id: "custom".into(),
            value: "Kanto-owned-account-fixture".into(),
        },
    );
    crate::configuration::network::user_agent::save(&caller, 0, identity, 2)
        .await
        .unwrap();
    let exact = "Ω\r\n你好\n\n";
    let request = ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "custom".into(),
        model_id: "fixture-model".into(),
        account_id: Some("fixture-account".into()),
        api_key: String::new(),
        messages: vec![ChatMessage::text(ChatRole::User, exact)],
        thinking_variant: None,
        speed_variant: None,
        tools: vec![],
        tool_choice: Default::default(),
    };
    let (accepted, _admission) = crate::providers::inference::admission::accept(
        &resources,
        &caller,
        crate::providers::inference::admission::IntentBounds::new("owned-proxy-inference", 120)
            .unwrap(),
        &request,
    )
    .await
    .unwrap();
    let mut different = request.clone();
    different.messages = vec![ChatMessage::text(ChatRole::User, "Different intent")];
    for (intent, expected) in [
        (&request, "This provider request was already sent."),
        (
            &different,
            "Provider operation identity has different intent.",
        ),
    ] {
        let result = crate::providers::inference::admission::accept(
            &resources,
            &caller,
            crate::providers::inference::admission::IntentBounds::new("owned-proxy-inference", 120)
                .unwrap(),
            intent,
        )
        .await;
        let Err(error) = result else {
            panic!("An existing provider operation must not be accepted again");
        };
        assert_eq!(error.to_string(), expected);
    }
    // Adapter-owned authentication POSTs must check Current without consuming
    // the accepted operation's one generation claim.
    let (auth_url, auth_request) = endpoint("{}".into()).await;
    let auxiliary_capture = capture(
        &store.database,
        &custody,
        &store.provider_operations,
        "owner",
        "custom",
        None,
    )
    .await
    .unwrap();
    let adapter = crate::providers::adapters::find_adapter("custom", "").unwrap();
    let auxiliary = crate::providers::data::AdapterClient::from_captured(
        auxiliary_capture,
        store.database.clone(),
        adapter,
    )
    .with_dispatch_guard(std::sync::Arc::new(accepted.clone()));
    auxiliary
        .post(format!("{auth_url}/token"))
        .json(&serde_json::json!({"grant_type":"refresh_token"}))
        .send()
        .await
        .unwrap();
    assert!(auth_request
        .await
        .unwrap()
        .starts_with("POST /token HTTP/1.1"));
    let account_lock = custody.lock_account("fixture-account").await;
    let sending = crate::providers::inference::client::send_chat(
        &store.database,
        &custody,
        &store.provider_operations,
        request,
        "owner",
        std::sync::Arc::new(accepted.clone()),
    );
    tokio::pin!(sending);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut sending)
            .await
            .is_err()
    );
    assert!(
        store.provider_operations.try_lock().is_ok(),
        "waiting for one account must not hold the global lock"
    );
    drop(account_lock);
    let mut response = tokio::time::timeout(std::time::Duration::from_secs(10), &mut sending)
        .await
        .expect("shared credential custody must not deadlock")
        .unwrap();
    // Gemini parses usage itself, bypassing the shared protocol parsers.
    let gemini_model = crate::providers::discovery::model_from_metadata(
        &serde_json::json!({}),
        "gemini-fixture",
        "Gemini",
        "https://test:generateContent",
        crate::providers::ModelProtocol::OpenAiCompatible,
    );
    let mut parser = google::ADAPTER.stream_parser(&gemini_model, Vec::new());
    let streamed_usage = serde_json::json!({
        "usageMetadata": {"promptTokenCount": 17, "cachedContentTokenCount": u64::MAX}
    });
    let mut frames = parser.push(&format!("data: {streamed_usage}\n\n")).unwrap();
    let [frame] = frames.as_mut_slice() else {
        panic!("expected one Gemini usage frame");
    };
    accepted.record(frame).await.unwrap();
    assert!(matches!(
        frame,
        ChatStreamEvent::Usage {
            input_tokens: Some(17),
            cache_read_tokens: None,
            ..
        }
    ));
    let gemini = google::ADAPTER
        .parse_response(
            &gemini_model,
            &serde_json::json!({
                "candidates": [{"content": {"parts": [{"text": "ok"}]}, "finishReason": "STOP"}],
                "usageMetadata": {"promptTokenCount": u64::MAX, "candidatesTokenCount": 3}
            }),
            &[],
        )
        .unwrap();
    response.usage = gemini.usage;
    accepted.record_response(&mut response).await.unwrap();
    accepted.settle(true).await.unwrap();
    assert_eq!(response.text, "confirmed");

    let mut tx = store.database.transaction().await.unwrap();
    let id = inference_queries::usage_attempt_id("owner", "owned-proxy-inference").unwrap();
    let attempt = usage_reporting::attempt_in(&mut tx, "owner", &id)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(attempt.tokens.input, Some(17));
    assert_eq!(attempt.tokens.output, Some(3));
    assert_eq!(attempt.tokens.cached_input, None);
    let evidence =
        inference_queries::tests::received_events(&store.database, "owned-proxy-inference").await;
    assert_eq!(
        evidence.len(),
        1,
        "only the cumulative usage sample is retained"
    );
    let saved: ChatStreamEvent = serde_json::from_str(evidence.last().unwrap()).unwrap();
    assert!(matches!(
        saved,
        ChatStreamEvent::Usage {
            input_tokens: Some(17),
            output_tokens: Some(3),
            cache_read_tokens: None,
            ..
        }
    ));
    let usage = response.usage.unwrap();
    assert_eq!(usage.input_tokens, None);
    assert_eq!(usage.output_tokens, Some(3));
    let wire = received.await.unwrap();
    assert!(wire.starts_with(&format!("POST {inference} HTTP/1.1\r\n")));
    assert!(wire
        .to_ascii_lowercase()
        .contains("proxy-authorization: basic "));
    assert!(wire.contains("user-agent: Kanto-owned-account-fixture\r\n"));
    let (_, body) = wire.split_once("\r\n\r\n").unwrap();
    let body: serde_json::Value = serde_json::from_str(body).unwrap();
    assert_eq!(body["messages"][0]["content"], exact);
    drop(destination);
    drop(settings);
    std::fs::remove_dir_all(root).unwrap();
}
