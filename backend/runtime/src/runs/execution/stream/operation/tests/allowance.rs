use super::*;
use crate::storage::db::queries::providers::{
    self as provider_queries,
    pools::tests::{model, seed_account},
};
use kanto_contracts::providers::{catalog::ModelProtocol, pools::*};

struct Peers {
    inference: tokio::task::JoinHandle<()>,
    proxy: tokio::task::JoinHandle<()>,
    refreshes: tokio::sync::mpsc::UnboundedReceiver<String>,
    posts: Arc<AtomicUsize>,
}
impl Drop for Peers {
    fn drop(&mut self) {
        self.inference.abort();
        self.proxy.abort();
    }
}

async fn setup_pool(f: &original_fixture::Fixture) -> (AgentChatIntent, Peers) {
    let database = &f.resources.store.database;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let posts = Arc::new(AtomicUsize::new(0));
    let count = posts.clone();
    let inference = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut bytes = Vec::new();
            let mut chunk = [0; 4096];
            let end = loop {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
                if let Some(end) = bytes.windows(4).position(|v| v == b"\r\n\r\n") {
                    break end + 4;
                }
            };
            let headers = std::str::from_utf8(&bytes[..end]).unwrap();
            assert!(headers.starts_with("POST /responses "));
            let length = headers
                .lines()
                .find_map(|line| {
                    line.split_once(':')
                        .filter(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                        .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            while bytes.len() < end + length {
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0);
                bytes.extend_from_slice(&chunk[..n]);
            }
            let input: serde_json::Value =
                serde_json::from_slice(&bytes[end..end + length]).unwrap();
            if !serde_json::to_string(&input)
                .unwrap()
                .contains("Write a title")
            {
                count.fetch_add(1, Ordering::SeqCst);
            }
            let body = concat!(
                "data: {\"type\":\"response.output_text.delta\",\"delta\":\"Done\"}\n\n",
                "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"resp_fixture\",\"output\":[{\"type\":\"message\",\"role\":\"assistant\",\"content\":[{\"type\":\"output_text\",\"text\":\"Done\"}]}],\"usage\":{\"input_tokens\":10,\"output_tokens\":1}}}\n\n"
            );
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        }
    });
    for (provider, account, protocol) in [
        ("openai", "allowance-a", ModelProtocol::OpenAiResponses),
        ("claude", "allowance-b", ModelProtocol::AnthropicMessages),
    ] {
        let mut model = model("allowance-model", protocol);
        model.endpoint = endpoint.clone();
        seed_account(database, "owner", provider, account, model).await;
        let mut saved = provider_queries::account_by_id(database, account)
            .await
            .unwrap()
            .unwrap();
        let mut credential = serde_json::json!({
            "access_token": "fixture-only",
            "refresh_token": "fixture-only",
            "expires_at": i64::MAX,
        });
        if provider == "openai" {
            // Only the Codex sign-in refreshes its allowance from chatgpt.com.
            saved.method = "codex_signin".into();
            credential["kind"] = "openai_codex_oauth".into();
        }
        // The pool seed has a placeholder, not a decryptable prior credential.
        crate::credentials::service::upsert_account(
            database,
            &f.resources.credentials,
            &saved,
            Some(&credential.to_string()),
            0,
        )
        .await
        .unwrap();
    }
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let proxy_url = format!("http://{}", listener.local_addr().unwrap());
    let (sent, refreshes) = tokio::sync::mpsc::unbounded_channel();
    let proxy = tokio::spawn(async move {
        let mut requests = tokio::task::JoinSet::new();
        let second = Arc::new(tokio::sync::Notify::new());
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let sent = sent.clone();
            let second = second.clone();
            requests.spawn(async move {
                let mut bytes = Vec::new();
                let mut chunk = [0; 2048];
                while !bytes.windows(4).any(|v| v == b"\r\n\r\n") {
                    let n = socket.read(&mut chunk).await.unwrap();
                    if n == 0 { return; }
                    bytes.extend_from_slice(&chunk[..n]);
                }
                let line = std::str::from_utf8(&bytes).unwrap().lines().next().unwrap().to_owned();
                sent.send(line.clone()).unwrap();
                if line.contains("api.anthropic.com") {
                    second.notify_one();
                    // No TLS response: this refresh hangs until the turn's cap cancels it.
                    let _ = socket.read(&mut chunk).await;
                } else {
                    assert!(line.contains("chatgpt.com"));
                    // This request cannot fail until the other refresh has started.
                    // A sequential implementation never reaches the second account.
                    second.notified().await;
                    let _ = socket.write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").await;
                }
            });
        }
    });
    use kanto_contracts::network_settings::*;
    let network = crate::configuration::network::NetworkSettings::new(
        database.clone(),
        f.resources.credentials.clone(),
    );
    let revision = network.load(f.caller.principal()).await.unwrap().revision;
    network
        .save(
            &f.caller,
            SaveNetworkSettingsRequest {
                expected_revision: revision,
                configuration: NetworkConfiguration {
                    default_egress: EgressBinding::Proxy("allowance-proxy".into()),
                    proxies: vec![ProxyEndpoint {
                        id: "allowance-proxy".into(),
                        label: "Disposable allowance proxy".into(),
                        url: proxy_url,
                        username: None,
                        password: None,
                        bypass_hosts: vec!["127.0.0.1".into()],
                    }],
                    overrides: vec![],
                },
            },
        )
        .await
        .unwrap();
    let pool = pools::save(
        &f.caller,
        SavePool {
            pool_id: None,
            expected_revision: 0,
            draft: PoolDraft {
                slug: "allowance-pool".into(),
                label: "Allowance pool".into(),
                strategy: RoutingStrategy::Ordered,
                members: ["openai", "claude"]
                    .into_iter()
                    .zip(["allowance-a", "allowance-b"])
                    .enumerate()
                    .map(|(i, (provider, account))| PoolMember {
                        provider_id: provider.into(),
                        account_id: account.into(),
                        enabled: true,
                        priority: i as u16,
                        weight: 1,
                    })
                    .collect(),
                aliases: vec![AliasDraft {
                    id: None,
                    slug: "allowance-model".into(),
                    label: "Allowance model".into(),
                    declared_identity: "Test model".into(),
                    requirements: Default::default(),
                    targets: [
                        ("openai", "allowance-a", ModelProtocol::OpenAiResponses),
                        ("claude", "allowance-b", ModelProtocol::AnthropicMessages),
                    ]
                    .into_iter()
                    .map(|(provider, account, protocol)| TargetDraft {
                        id: None,
                        provider_id: provider.into(),
                        account_id: account.into(),
                        model_id: "allowance-model".into(),
                        protocol,
                        enabled: true,
                        priority: None,
                        weight: None,
                    })
                    .collect(),
                }],
                ..Default::default()
            },
        },
    )
    .await
    .unwrap();
    let mut intent = original_fixture::intent();
    intent.preferred_account_id = None;
    intent.preferred_provider_id = None;
    intent.preferred_model_id = None;
    intent.model_selection = Some(ModelSelection::PoolAlias {
        pool_id: pool.id,
        alias_id: pool.configuration.aliases[0].id.clone().unwrap(),
        revision: pool.revision,
    });
    (
        intent,
        Peers {
            inference,
            proxy,
            refreshes,
            posts,
        },
    )
}

async fn publish_sample(f: &original_fixture::Fixture, provider: &str, account: &str, time: i64) {
    let database = &f.resources.store.database;
    let (revision, mut observation) = crate::providers::accounts::observation::account_observation(
        database, "owner", provider, account,
    )
    .await
    .unwrap();
    observation.cached_at = time;
    let mut sample = crate::providers::accounts::observation::quota_reporting_snapshot(
        provider,
        account,
        revision as u64,
        &observation,
    );
    sample.ordinary_usage_allowed = Some(true);
    crate::providers::usage_reporting::UsageReporting::new(database.clone())
        .record_quota("owner", &sample)
        .await
        .unwrap();
}

async fn send(
    f: &original_fixture::Fixture,
    intent: AgentChatIntent,
    label: &str,
) -> crate::runs::admission::AdmittedChatRun {
    let accepted = f.queue_intent(intent, label).await;
    crate::runs::coordinator::ensure_run_started(&f.context(), &accepted.run_id)
        .await
        .unwrap();
    original_fixture::terminal(&f.resources.store.database, &accepted.run_id).await;
    assert_eq!(
        crate::runs::lifecycle::status(&f.resources.store.database, &accepted.run_id)
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed),
        "events: {:?}",
        crate::runs::events::events_after(&f.resources.store.database, &accepted.run_id, 0)
            .await
            .unwrap()
    );
    accepted
}

#[tokio::test]
async fn allowance_discovery_before_reservation_does_not_authorize_generation() {
    let f = original_fixture::fixture().await;
    let accepted = f.queue("allowance-authority").await;
    let database = &f.resources.store.database;
    crate::runs::lifecycle::mark_running(database, &accepted.run_id)
        .await
        .unwrap();
    let request = crate::runs::service::load_execution(database, &accepted.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    let guard = crate::runs::execution::dispatch::provider_http_guard_with_receipt(
        &f.context(),
        &request,
        &accepted.run_id,
        None,
    );
    guard.authorize().await.unwrap();
    assert!(guard
        .authorize_effect(crate::configuration::network::HttpDispatchEffect::Generation)
        .await
        .is_err());
    crate::runs::cancellation::request_cancellation(database, &accepted.run_id)
        .await
        .unwrap();
    assert!(guard.authorize().await.is_err());
    drop(guard);
    f.close().await;
}

#[tokio::test]
async fn eligible_preferred_account_sends_without_refreshing_stale_member() {
    let f = original_fixture::fixture().await;
    let (mut intent, mut peers) = setup_pool(&f).await;
    let now = crate::providers::usage_reporting::now();
    for (provider, account) in [("openai", "allowance-a"), ("claude", "allowance-b")] {
        publish_sample(&f, provider, account, now).await;
    }
    let first = send(&f, intent.clone(), "first-allowance").await;
    // The first real request establishes continuity. Only the idle member expires.
    sqlx::query("update provider_quota_samples set observed_at=100,fresh_until=160,payload=json_set(payload,'$.observed_at',100,'$.fresh_until',160) where account_id='allowance-b'")
        .execute(f.resources.store.database.sqlite_pool().unwrap()).await.unwrap();
    intent.chat_id = first.chat_id;
    send(&f, intent, "preferred-allowance").await;
    assert_eq!(peers.posts.load(Ordering::SeqCst), 2);
    assert!(
        peers.refreshes.try_recv().is_err(),
        "a stale idle member must not trigger refresh on a continuing chat"
    );
    drop(peers);
    f.close().await;
}

#[tokio::test]
async fn stale_accounts_refresh_concurrently_and_hanging_refresh_does_not_stop_send() {
    let f = original_fixture::fixture().await;
    let (intent, mut peers) = setup_pool(&f).await;
    // The proxy never answers Claude, and will only fail Codex once Claude
    // starts. A completed send with both requests proves overlap and progress
    // despite the hang. The exact cap is tested with a paused clock in quota.rs.
    send(&f, intent.clone(), "stale-allowance").await;
    let first = peers
        .refreshes
        .try_recv()
        .expect("Codex and Claude refresh concurrently");
    let second = peers
        .refreshes
        .try_recv()
        .expect("Codex and Claude refresh concurrently");
    assert!(first.contains("chatgpt.com") || second.contains("chatgpt.com"));
    assert!(first.contains("api.anthropic.com") || second.contains("api.anthropic.com"));
    assert!(peers.refreshes.try_recv().is_err());
    assert_eq!(peers.posts.load(Ordering::SeqCst), 1);
    // A second new chat still has stale quota, but neither failed/hung refresh
    // may be retried before the sample timestamp's minimum interval.
    send(&f, intent, "stale-allowance-retry").await;
    assert_eq!(peers.posts.load(Ordering::SeqCst), 2);
    assert!(peers.refreshes.try_recv().is_err());
    drop(peers);
    f.close().await;
}
