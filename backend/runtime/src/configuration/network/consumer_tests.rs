//! Disposable loopback behavior probes for the guarded HTTP consumers.
//! No provider is contacted.
use super::*;
use crate::{
    providers::{
        accounts::{observation::Observation, ProviderAccount},
        data::AdapterClient,
    },
    storage::db::queries::providers as accounts,
};
use kanto_contracts::providers::{metadata::Model, usage::ProviderUsage};
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Fixture {
    root: std::path::PathBuf,
    store: crate::storage::installed::DurableStore,
    custody: CredentialCustody,
    caller: crate::identity::caller::AuthenticatedCaller,
    resources: crate::resources::RuntimeResources,
}
impl Fixture {
    async fn new() -> Self {
        let root =
            std::env::temp_dir().join(format!("kanto-http-consumer-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        crate::storage::db::migrations::provider_http_identity::migrate(&store.database)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources =
            crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
        let custody = resources.credentials.clone();
        let caller = crate::identity::caller::test_support::caller(&resources, "owner")
            .await
            .unwrap();
        NetworkSettings::new(store.database.clone(), custody.clone())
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
        Self {
            root,
            store,
            custody,
            caller,
            resources,
        }
    }
    async fn account(&self, id: &str) {
        let account = ProviderAccount {
            region: String::new(),
            method: String::new(),
            id: id.into(),
            provider_id: "custom".into(),
            label: "fixture Ω\r\n".into(),
            enabled: true,
            credential_present: false,
        };
        accounts::reserve_account(&self.store.database, "owner", &account, 1)
            .await
            .unwrap();
        crate::credentials::service::upsert_account(
            &self.store.database,
            &self.custody,
            &account,
            Some("fixture-private-token"),
            1,
        )
        .await
        .unwrap();
        let observation = Observation {
            model_revision: 0,
            models: vec![Model {
                id: "fixture".into(),
                name: "Fixture".into(),
                endpoint: "http://127.0.0.1:1/not-dispatched".into(),
                protocol: kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
                thinking_variants: vec![],
                supports_forced_tool_choice: false,
                operations: vec![
                    kanto_contracts::providers::operations::ProviderOperation::Conversation,
                ],
                capabilities: Default::default(),
                metadata: serde_json::json!({}),
            }],
            usage: ProviderUsage {
                subscription_quota: crate::providers::quota::Status::Unavailable,
                payg: crate::providers::payg::Status::Unavailable,
            },
            cached_at: 1,
            account_label: None,
        };
        crate::providers::accounts::service::publish_observation(
            &self.store.database,
            "owner",
            "custom",
            id,
            &observation,
        )
        .await
        .unwrap();
    }
    async fn capture(&self, id: &str) -> CapturedHttpClient {
        NetworkSettings::new(self.store.database.clone(), self.custody.clone())
            .http_client(
                "owner",
                None,
                &NetworkTarget {
                    provider_id: Some("custom".into()),
                    account_id: Some(id.into()),
                    consumer: None,
                },
                2,
            )
            .await
            .unwrap()
            .require_ready_account()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn listener(status: u16, extra: String) -> (String, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        let (socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
            .await
            .unwrap()
            .unwrap();
        answer(socket, status, &extra).await
    });
    (url, task)
}

async fn answer(mut socket: tokio::net::TcpStream, status: u16, extra: &str) -> String {
    let mut bytes = Vec::new();
    loop {
        let mut part = [0; 4096];
        let count = tokio::time::timeout(Duration::from_secs(5), socket.read(&mut part))
            .await
            .unwrap()
            .unwrap();
        assert!(count > 0 && bytes.len() + count <= 65536);
        bytes.extend_from_slice(&part[..count]);
        if bytes.windows(4).any(|v| v == b"\r\n\r\n") {
            break;
        }
    }
    socket
        .write_all(
            format!(
                "HTTP/1.1 {status} Fixture\r\n{extra}Content-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    String::from_utf8(bytes).unwrap()
}
fn ua(wire: &str) -> &str {
    wire.lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("user-agent"))
                .map(|(_, value)| value.trim())
        })
        .unwrap()
}

#[tokio::test]
async fn actual_account_provider_default_identity_and_edits_stay_isolated_and_frozen() {
    let f = Fixture::new().await;
    f.account("a").await;
    f.account("b").await;
    let caller = crate::identity::caller::test_support::caller(&f.resources, "owner")
        .await
        .unwrap();
    let mut document = user_agent::UserAgentSettings::default();
    document.default = Some("Kanto-default-fixture".into());
    document
        .providers
        .insert("custom".into(), "provider-fixture".into());
    document.accounts.insert(
        "a".into(),
        user_agent::AccountUserAgent {
            provider_id: "custom".into(),
            value: "account-a-fixture".into(),
        },
    );
    user_agent::save(&f.caller, 0, document.clone(), 2)
        .await
        .unwrap();
    let a = f.capture("a").await;
    let b = f.capture("b").await;
    document.accounts.get_mut("a").unwrap().value = "edited-a-fixture".into();
    document.providers.remove("custom");
    user_agent::save(&f.caller, 1, document.clone(), 3)
        .await
        .unwrap();
    assert!(user_agent::save(&f.caller, 1, document, 4).await.is_err());
    let (endpoint, wire) = listener(200, String::new()).await;
    a.get(endpoint)
        .header("User-Agent", "adapter-native-identity")
        .send()
        .await
        .unwrap();
    assert_eq!(ua(&wire.await.unwrap()), "account-a-fixture");
    assert_eq!(a.identity_revision(), Some(1));
    let (endpoint, wire) = listener(200, String::new()).await;
    b.get(endpoint).send().await.unwrap();
    let wire = wire.await.unwrap();
    assert_eq!(ua(&wire), "provider-fixture");
    assert!(!wire.contains("account-a-fixture"));
    let (endpoint, wire) = listener(200, String::new()).await;
    f.capture("b").await.get(endpoint).send().await.unwrap();
    assert_eq!(ua(&wire.await.unwrap()), "Kanto-default-fixture");
    let fresh = f.capture("a").await;
    let (endpoint, wire) = listener(200, String::new()).await;
    fresh.get(endpoint).send().await.unwrap();
    assert_eq!(ua(&wire.await.unwrap()), "edited-a-fixture");
    let (endpoint, wire) = listener(200, String::new()).await;
    let client = AdapterClient::from_captured(
        fresh,
        f.store.database.clone(),
        crate::providers::adapters::find_adapter("custom", "").unwrap(),
    );
    client.public_metadata_get(endpoint).send().await.unwrap();
    assert_eq!(ua(&wire.await.unwrap()), user_agent::kanto_default());
}

struct Deny(Arc<AtomicUsize>);
impl HttpDispatchGuard for Deny {
    fn authorize(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            anyhow::bail!("fixture cancelled")
        })
    }
}
#[tokio::test]
async fn original_session_revoked_after_effect_callback_never_opens_a_socket() {
    let f = Fixture::new().await;
    f.account("a").await;
    let session = f
        .store
        .identity()
        .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let caller = crate::identity::caller::AuthenticatedCaller::from_session(
        f.resources.clone(),
        session.token.clone(),
    )
    .await
    .unwrap();
    let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", destination.local_addr().unwrap());
    let recorded = std::sync::atomic::AtomicBool::new(false);
    let sent = f
        .capture("a")
        .await
        .post(url)
        .guarded(Arc::new(crate::providers::resets::ResetProof::Manual(
            caller,
        )))
        .send_with_guard(|| async {
            recorded.store(true, Ordering::SeqCst);
            f.store.identity().revoke_session(&session.token).await?;
            Ok(())
        })
        .await;
    assert!(
        recorded.load(Ordering::SeqCst),
        "the first callback completed"
    );
    assert!(sent.is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err()
    );
}

/// Admits the send, then refuses at the read-only check after transport, as an owner
/// whose authority was revoked during the wait would. It counts how often it is asked.
struct RevokedAfterTransport(Arc<AtomicUsize>);
impl HttpDispatchGuard for RevokedAfterTransport {
    fn authorize(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
    fn authorize_after_transport(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.0.fetch_add(1, Ordering::SeqCst);
            anyhow::bail!("fixture revoked after transport")
        })
    }
}

#[tokio::test]
async fn attempt_wrapper_forwards_a_late_inner_refusal_before_any_socket() {
    use crate::providers::inference::{attempt::AttemptControl, network::AttemptDispatch};
    let f = Fixture::new().await;
    f.account("a").await;
    let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", destination.local_addr().unwrap());
    // The inner owner's late refusal must reach the request through the wrapper.
    let inner = Arc::new(AtomicUsize::new(0));
    let forwarded = Arc::new(AttemptDispatch {
        control: AttemptControl::new(),
        effect: Arc::new(RevokedAfterTransport(inner.clone())),
    });
    assert!(f
        .capture("a")
        .await
        .post(&url)
        .guarded(forwarded)
        .send()
        .await
        .is_err());
    assert_eq!(inner.load(Ordering::SeqCst), 1);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err()
    );
}

/// Its read-only check parks until the test releases it. A cancel can land while the check
/// is still waiting, as it does when the runtime stops during a database writer.
struct ParkedAfterTransport {
    entered: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
}
impl HttpDispatchGuard for ParkedAfterTransport {
    fn authorize(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async { Ok(()) })
    }
    fn authorize_after_transport(
        &self,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.entered.notify_one();
            self.release.notified().await;
            Ok(())
        })
    }
}

#[tokio::test]
async fn attempt_cancelled_while_its_final_check_is_parked_never_opens_a_socket() {
    use crate::providers::inference::{
        attempt::{AttemptCancelled, AttemptControl},
        network::AttemptDispatch,
    };
    let f = Fixture::new().await;
    f.account("a").await;
    let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", destination.local_addr().unwrap());
    let control = AttemptControl::new();
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let guard = Arc::new(AttemptDispatch {
        control: control.clone(),
        effect: Arc::new(ParkedAfterTransport {
            entered: entered.clone(),
            release: release.clone(),
        }),
    });
    let send = f.capture("a").await.post(&url).guarded(guard).send();
    // The runtime stops only once the final check has started and is parked.
    let runtime_stop = async {
        entered.notified().await;
        control.cancel();
        release.notify_one();
    };
    let (sent, ()) = tokio::join!(send, runtime_stop);
    let error = sent.expect_err("a cancel during the parked final check refuses the send");
    assert!(
        error.downcast_ref::<AttemptCancelled>().is_some(),
        "{error:#}"
    );
    assert!(
        tokio::time::timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn last_effect_guard_denies_without_socket_and_borrowed_callback_runs_once() {
    let f = Fixture::new().await;
    f.account("a").await;
    let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", destination.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let request = f
        .capture("a")
        .await
        .post(&url)
        .bearer_auth("fixture-secret")
        .guarded(Arc::new(Deny(count.clone())));
    assert!(request.send().await.is_err());
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err()
    );
    let mut borrowed = 0;
    assert!(f
        .capture("a")
        .await
        .get(url)
        .send_with_guard(|| async {
            borrowed += 1;
            anyhow::bail!("borrowed stop")
        })
        .await
        .is_err());
    assert_eq!(borrowed, 1);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn actual_guarded_http_never_follows_redirect_or_retries_an_error_status() {
    let f = Fixture::new().await;
    f.account("a").await;
    let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let (endpoint, received) = listener(
        307,
        format!(
            "Location: http://{}/forbidden\r\n",
            destination.local_addr().unwrap()
        ),
    )
    .await;
    let response = f
        .capture("a")
        .await
        .post(endpoint)
        .bearer_auth("fixture-token")
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 307);
    assert!(received.await.unwrap().contains("fixture-token"));
    assert!(
        tokio::time::timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err()
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}", listener.local_addr().unwrap());
    let (done, mut stop) = tokio::sync::oneshot::channel();
    let received = tokio::spawn(async move {
        let mut requests = Vec::new();
        loop {
            tokio::select! {
                biased;
                accepted = listener.accept() => {
                    let (socket, _) = accepted.unwrap();
                    let status = if requests.is_empty() { 503 } else { 200 };
                    requests.push(answer(socket, status, "").await);
                }
                _ = &mut stop => return requests,
            }
        }
    });
    let response = f
        .capture("a")
        .await
        .get(endpoint)
        .timeout(Duration::from_secs(5))
        .send()
        .await
        .unwrap();
    done.send(()).unwrap();
    let requests = received.await.unwrap();
    assert_eq!(response.status().as_u16(), 503);
    assert_eq!(requests.len(), 1);
    assert!(requests[0].starts_with("GET / HTTP/1.1"));
}

#[tokio::test]
async fn account_pause_resume_aba_and_credential_revoke_deny_old_transport_before_socket() {
    let f = Fixture::new().await;
    f.account("a").await;
    let captured = f.capture("a").await;
    let caller = crate::identity::caller::test_support::caller(&f.resources, "owner")
        .await
        .unwrap();
    for enabled in [false, true] {
        let expected_revision = crate::providers::accounts::service::list_account_views(
            &f.store.database,
            "owner",
            "custom",
        )
        .await
        .unwrap()
        .into_iter()
        .find(|row| row.id == "a")
        .unwrap()
        .revision
        .unwrap();
        crate::providers::accounts::service::update_account(
            &f.store.database,
            "owner",
            &kanto_contracts::providers::accounts::UpdateProviderAccountRequest {
                region: String::new(),
                method: String::new(),
                operation_id: if enabled { "resume-a" } else { "pause-a" }.into(),
                expected_revision,
                id: "a".into(),
                provider_id: "custom".into(),
                label: "fixture Ω\r\n".into(),
                enabled,
            },
            &caller,
        )
        .await
        .unwrap();
    }
    assert!(matches!(
        captured.for_dispatch(5).await,
        Err(Failure::Conflict)
    ));
    let captured = f.capture("a").await;
    crate::providers::accounts::service::delete_account(
        &f.store.database,
        &f.custody,
        &caller,
        "custom",
        "a",
        &f.resources.data_dir,
    )
    .await
    .unwrap();
    let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    assert!(captured
        .get(format!("http://{}", destination.local_addr().unwrap()))
        .send()
        .await
        .is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err()
    );
}

#[tokio::test]
async fn storage_only_adapter_client_cannot_send_http() {
    let f = Fixture::new().await;
    let destination = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let client = AdapterClient::new(
        f.store.database.clone(),
        crate::providers::adapters::find_adapter("custom", "").unwrap(),
    );
    assert!(client
        .get(format!("http://{}", destination.local_addr().unwrap()))
        .bearer_auth("fixture-token")
        .send()
        .await
        .is_err());
    assert!(
        tokio::time::timeout(Duration::from_millis(100), destination.accept())
            .await
            .is_err()
    );
}
