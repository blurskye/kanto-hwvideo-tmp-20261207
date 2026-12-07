//! Owned synthetic service/inference check. No real profiles, fixed ports or paid calls.
use dioxus::server::axum::{
    self,
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use kanto_contracts::providers::wire::{
    ChatMessage, ChatRequest, ChatRole, ChatStreamEvent, ToolChoice,
};
use serde_json::{json, Value};
use std::sync::{
    atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering},
    Arc, Mutex,
};

#[test]
fn account_scopes_in_owned_process() {
    if std::env::var_os("KANTO_ACCOUNT_SCOPE_FIXTURE").is_some() {
        tokio::runtime::Runtime::new().unwrap().block_on(check());
        println!("account scope check completed");
        return;
    }
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::temp_dir().join(format!(
        "kanto-account-scope-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let mut command = tokio::process::Command::new(std::env::current_exe().unwrap());
    command
        .args([
            "--exact",
            concat!(module_path!(), "::account_scopes_in_owned_process")
                .split_once("::")
                .unwrap()
                .1,
            "--nocapture",
        ])
        .env("KANTO_ACCOUNT_SCOPE_FIXTURE", "1")
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", &root)
        .env("XDG_DATA_HOME", &root)
        .env("XDG_CACHE_HOME", &root)
        .env("KANTO_DATA_DIR", &root)
        .env_remove("KANTO_DATABASE_URL")
        .env_remove("KANTO_STORAGE_KIND")
        .env_remove("KANTO_STORAGE_PATH")
        .env("NO_PROXY", "127.0.0.1")
        .env("no_proxy", "127.0.0.1")
        .kill_on_drop(true);
    let output = tokio::runtime::Runtime::new().unwrap().block_on(async {
        tokio::time::timeout(std::time::Duration::from_secs(120), command.output())
            .await
            .expect("account scope child timed out")
            .unwrap()
    });
    std::fs::write(root.join("stdout.txt"), &output.stdout).unwrap();
    std::fs::write(root.join("stderr.txt"), &output.stderr).unwrap();
    assert!(
        output.status.success()
            && String::from_utf8_lossy(&output.stdout)
                .lines()
                .any(|line| line == "account scope check completed"),
        "owned fixture failed; evidence: {}\n{}",
        root.display(),
        String::from_utf8_lossy(&output.stderr)
    );
    std::fs::remove_dir_all(&root).unwrap();
    assert!(
        !root.exists(),
        "successful fixture must remove its own home"
    );
}
#[derive(Clone, Default)]
struct Fixture {
    mode: Arc<AtomicU8>,
    a_rotated: Arc<AtomicBool>,
    metadata_calls: Arc<AtomicUsize>,
    entered: Arc<tokio::sync::Notify>,
    body_started: Arc<tokio::sync::Notify>,
    release: Arc<tokio::sync::Notify>,
    calls: Arc<Mutex<Vec<(String, Value)>>>,
}
impl Fixture {
    fn check_credential(&self, account: &str, headers: &HeaderMap) {
        let expected = if account == "a" && self.a_rotated.load(Ordering::SeqCst) {
            "Bearer fixture-a-rotated".into()
        } else {
            format!("Bearer fixture-{account}")
        };
        assert_eq!(
            headers.get("authorization").unwrap().to_str().unwrap(),
            expected
        );
    }
}
async fn models(
    State(state): State<Fixture>,
    Path(account): Path<String>,
    headers: HeaderMap,
) -> Response {
    state.check_credential(&account, &headers);
    state.metadata_calls.fetch_add(1, Ordering::SeqCst);
    match state.mode.load(Ordering::SeqCst) {
        1 => return (StatusCode::BAD_GATEWAY, "synthetic failure").into_response(),
        2 => {
            state.entered.notify_one();
            state.release.notified().await;
        }
        3 => return Json(json!({"data": [{"id":"shared"}, {"id":"shared"}]})).into_response(),
        _ => {}
    }
    Json(json!({"data": [{"id":"shared", "display_name":format!("Account {account}"), "limit":{"context":if account=="a" {1024} else {8192}, "output":if account=="a" {64} else {128}}, "modalities":{"input":["text"],"output":["text"]}, "reasoning":false}]})).into_response()
}
async fn infer(
    State(state): State<Fixture>,
    Path(account): Path<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Response {
    state.check_credential(&account, &headers);
    assert_eq!(body["model"], "shared");
    if account == "b" {
        assert_eq!(
            body["max_tokens"], 128,
            "B must use its own advertised limit and Anthropic lowering"
        );
    }
    state
        .calls
        .lock()
        .unwrap()
        .push((account.clone(), body.clone()));
    if state.mode.load(Ordering::SeqCst) == 4 {
        let body = axum::body::Body::from_stream(futures_util::stream::once(async move {
            state.body_started.notify_one();
            std::future::pending::<Result<&'static str, std::convert::Infallible>>().await
        }));
        return ([("content-type", "application/json")], body).into_response();
    }
    if body["stream"] == true {
        assert_eq!(account, "b");
        return ([("content-type", "text/event-stream")], "data: {\"type\":\"content_block_start\",\"index\":0,\"content_block\":{\"type\":\"text\",\"text\":\"B stream\"}}\n\ndata: {\"type\":\"message_stop\"}\n\n").into_response();
    }
    if account == "a" {
        Json(json!({"choices":[{"message":{"role":"assistant","content":"A answer"}}]}))
            .into_response()
    } else {
        Json(json!({"content":[{"type":"text","text":"B answer"}]})).into_response()
    }
}
fn request(account: &str) -> ChatRequest {
    ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "custom".into(),
        model_id: "shared".into(),
        account_id: Some(account.into()),
        api_key: String::new(),
        messages: vec![ChatMessage::text(ChatRole::User, "fixture")],
        thinking_variant: None,
        speed_variant: None,
        tools: vec![],
        tool_choice: ToolChoice::Auto,
    }
}
async fn call(origin: &str, token: &str, route: &str, body: Value) -> reqwest::Response {
    reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap()
        .post(format!("{origin}{route}"))
        .bearer_auth(token)
        .json(&body)
        .send()
        .await
        .unwrap()
}
async fn refresh<C: kanto_client::providers::ProviderAccountsConnection>(
    connection: &C,
    provider: &str,
    account: &str,
    operation: &str,
) -> Result<
    kanto_contracts::providers::accounts::AccountRefreshView,
    kanto_client::connection::ClientError,
> {
    let rows = connection.list_provider_accounts(provider.into()).await?;
    let expected_revision = rows
        .iter()
        .find(|r| r.id == account)
        .and_then(|r| r.revision)
        .ok_or(kanto_client::connection::ClientError::InvalidResponse)?;
    connection
        .refresh_provider_account(
            kanto_contracts::providers::accounts::RefreshProviderAccountRequest {
                provider_id: provider.into(),
                account_id: account.into(),
                operation_id: operation.into(),
                expected_revision,
            },
        )
        .await
}

async fn wait_for_dispatch<T: std::fmt::Debug>(
    entered: &tokio::sync::Notify,
    mut task: tokio::task::JoinHandle<T>,
) -> Result<tokio::task::JoinHandle<T>, String> {
    tokio::select! {
        _ = entered.notified() => Ok(task),
        result = &mut task => Err(format!("refresh ended before dispatch: {result:?}")),
        _ = tokio::time::sleep(std::time::Duration::from_secs(10)) => {
            task.abort();
            let _ = task.await;
            Err("refresh did not reach dispatch".into())
        }
    }
}

#[tokio::test]
async fn early_refresh_failure_does_not_wait_for_dispatch() {
    let entered = tokio::sync::Notify::new();
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(1),
        wait_for_dispatch(&entered, tokio::spawn(async { Err::<(), _>("refused") })),
    )
    .await
    .unwrap();
    assert!(result.unwrap_err().contains("refused"));
}

async fn check() {
    use crate::{auth::http::HttpState, host};
    use kanto_client::providers::{ProviderAccountsConnection, ProviderCatalogConnection};
    use kanto_runtime::storage::installed::{DurableStore, ProviderAccount};
    let state = Fixture::default();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let remote = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/models/{account}", get(models))
        .route("/{account}/chat/completions", post(infer))
        .route("/{account}/messages", post(infer))
        .with_state(state.clone());
    let provider = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let installation =
        std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("installation");
    let store = DurableStore::connect_at("sqlite::memory:", &installation)
        .await
        .unwrap();
    let resources =
        crate::resources::RuntimeResources::from_store(store.clone(), &installation).unwrap();
    let hash = store
        .identity()
        .hash_password("owned fixture password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("a", "a", &hash, 1)
        .await
        .unwrap();
    if let Some(pool) = store.database.sqlite_pool() {
        sqlx::query("insert into users(id,username,role,enabled,created_at,updated_at) values('b','b','admin',true,1,1)").execute(pool).await.unwrap();
    } else {
        panic!("fixture requires owned SQLite");
    }
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let a = store.identity().issue_session("a", now).await.unwrap();
    let b = store.identity().issue_session("b", now).await.unwrap();
    let owner = store
        .identity()
        .authenticate(&a.token, now)
        .await
        .unwrap()
        .unwrap();
    use kanto_contracts::network_settings::{
        EgressBinding, NetworkConfiguration, SaveNetworkSettingsRequest,
    };
    kanto_runtime::configuration::network::NetworkSettings::new(
        store.database.clone(),
        resources.credentials.clone(),
    )
    .save(
        &kanto_runtime::identity::caller::test_support::caller(&resources, owner.user_id())
            .await
            .unwrap(),
        SaveNetworkSettingsRequest {
            expected_revision: 0,
            configuration: NetworkConfiguration {
                default_egress: EgressBinding::Direct,
                ..Default::default()
            },
        },
    )
    .await
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let security = HttpState::new(&store, installation.clone(), &origin).unwrap();
    let router = host::router(host::headless_frontend(), resources.clone(), security);
    let daemon = tokio::spawn(async move {
        axum::serve(listener, router).await.unwrap();
    });
    let ca = kanto_client::http::HttpConnection::new(&origin, &a.token).unwrap();
    let cb = kanto_client::http::HttpConnection::new(&origin, &b.token).unwrap();
    for (connection, account, protocol) in [
        (&ca, "a", "openai_compatible"),
        (&cb, "b", "anthropic_messages"),
    ] {
        let operation = if protocol == "anthropic_messages" {
            "messages"
        } else {
            "chat/completions"
        };
        connection.connect_provider_account(kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(), operation_id: format!("connect-{account}"), expected_revision: None, id: account.into(), provider_id: "custom".into(), label: account.into(), credential: json!({"api_key":format!("fixture-{account}"), "models_url":format!("{remote}/models/{account}"), "inference_url":format!("{remote}/{account}/{operation}"), "protocol":protocol}).to_string() }).await.unwrap();
    }
    let ac = ca
        .list_provider_models("custom".into(), "a".into())
        .await
        .unwrap();
    let bc = cb
        .list_provider_models("custom".into(), "b".into())
        .await
        .unwrap();
    assert_eq!(ac.models[0].label, "Account a");
    assert_eq!(bc.models[0].label, "Account b");
    assert_ne!(ac.models[0].protocol, bc.models[0].protocol);
    // Credential edit is a same-ID rotation, not a second account or resume.
    let paused = ca
        .update_provider_account(
            kanto_contracts::providers::accounts::UpdateProviderAccountRequest {
                region: String::new(),
                method: String::new(),
                operation_id: "pause-a".into(),
                expected_revision: ca.list_provider_accounts("custom".into()).await.unwrap()[0]
                    .revision
                    .unwrap(),
                id: "a".into(),
                provider_id: "custom".into(),
                label: " 原\r\nlabel ".into(),
                enabled: false,
            },
        )
        .await
        .unwrap();
    assert!(!paused.enabled);
    refresh(&ca, "custom", "a", "refresh-paused").await.unwrap();
    ca.load_provider_usage("custom".into(), "a".into())
        .await
        .unwrap();
    assert!(
        !ca.list_provider_accounts("custom".into()).await.unwrap()[0].enabled,
        "metadata refresh never resumes a paused account"
    );
    assert!(
        ca.list_provider_models("custom".into(), "a".into())
            .await
            .is_err(),
        "paused account remains ineligible for model selection"
    );
    state.a_rotated.store(true, Ordering::SeqCst);
    let replacement = kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(), operation_id: "replace-a".into(), expected_revision: ca.list_provider_accounts("custom".into()).await.unwrap()[0].revision, id: "a".into(), provider_id: "custom".into(), label: paused.label.clone(), credential: json!({"api_key":"fixture-a-rotated", "models_url":format!("{remote}/models/a"), "inference_url":format!("{remote}/a/chat/completions"), "protocol":"openai_compatible"}).to_string() };
    let replaced = ca
        .connect_provider_account(replacement.clone())
        .await
        .unwrap();
    assert_eq!(replaced.id, "a");
    assert!(!replaced.enabled);
    assert_eq!(replaced.label, " 原\r\nlabel ");
    assert!(replaced.credential_present);
    assert_eq!(
        ca.list_provider_accounts("custom".into())
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        cb.list_provider_accounts("custom".into()).await.unwrap()[0].id,
        "b"
    );
    assert!(
        !serde_json::to_string(&replaced)
            .unwrap()
            .contains("fixture-a"),
        "ordinary views never return credential values"
    );
    let calls_before_foreign_edit = state.metadata_calls.load(Ordering::SeqCst);
    assert!(cb.connect_provider_account(replacement).await.is_err());
    assert_eq!(
        state.metadata_calls.load(Ordering::SeqCst),
        calls_before_foreign_edit,
        "foreign edit cannot reach provider metadata"
    );
    ca.update_provider_account(
        kanto_contracts::providers::accounts::UpdateProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "resume-a".into(),
            expected_revision: ca.list_provider_accounts("custom".into()).await.unwrap()[0]
                .revision
                .unwrap(),
            id: "a".into(),
            provider_id: "custom".into(),
            label: "a".into(),
            enabled: true,
        },
    )
    .await
    .unwrap();
    // Cached reads must finish even while an unrelated credential operation
    // holds the installation-wide guard.
    let operation = store.provider_operations.lock().await;
    let reads = async {
        tokio::try_join!(
            ca.list_provider_accounts("custom".into()),
            ca.list_provider_models("custom".into(), "a".into()),
            ca.load_provider_usage("custom".into(), "a".into()),
        )
    };
    let (accounts, catalog, _) = tokio::time::timeout(std::time::Duration::from_secs(5), reads)
        .await
        .expect("cached reads must not wait for credential network work")
        .unwrap();
    drop(operation);
    assert_eq!(accounts.len(), 1);
    assert_eq!(accounts[0].id, "a");
    assert_eq!(catalog.models[0].label, "Account a");
    let parallel = (0..16).map(|_| ca.list_provider_accounts("custom".into()));
    for accounts in futures_util::future::try_join_all(parallel).await.unwrap() {
        assert_eq!(accounts.len(), 1);
        assert_eq!(accounts[0].id, "a");
    }
    assert_eq!(
        ca.list_provider_accounts("custom".into())
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        cb.list_provider_accounts("custom".into())
            .await
            .unwrap()
            .len(),
        1
    );
    assert!(ca
        .list_provider_models("custom".into(), "b".into())
        .await
        .is_err());
    assert!(ca
        .delete_provider_account("custom".into(), "b".into())
        .await
        .is_err());
    assert!(refresh(&ca, "custom", "b", "foreign-refresh")
        .await
        .is_err());
    let other_catalog = cb
        .list_provider_models("custom".into(), "b".into())
        .await
        .unwrap();
    assert_eq!(other_catalog.models[0].label, "Account b");
    assert_eq!(
        ca.list_provider_models("custom".into(), "a".into())
            .await
            .unwrap()
            .models,
        catalog.models
    );
    store
        .upsert_account(
            &resources.credentials,
            &ProviderAccount {
                region: String::new(),
                method: String::new(),
                id: "legacy".into(),
                provider_id: "custom".into(),
                label: "Legacy fixture".into(),
                enabled: true,
                credential_present: false,
            },
            None,
            now,
        )
        .await
        .unwrap();
    assert!(ca
        .list_provider_accounts("custom".into())
        .await
        .unwrap()
        .iter()
        .any(|a| a.id == "legacy" && a.claim_required));
    assert!(
        kanto_runtime::storage::db::queries::providers::account_owner(&store.database, "legacy")
            .await
            .unwrap()
            .is_none()
    );
    assert!(ca
        .list_provider_models("custom".into(), "legacy".into())
        .await
        .is_err());
    ca.claim_provider_account("custom".into(), "legacy".into())
        .await
        .unwrap();
    assert!(
        ca.list_provider_models("custom".into(), "legacy".into())
            .await
            .is_err(),
        "claim must not copy a legacy provider catalog"
    );
    let untouched_a = ca
        .list_provider_models("custom".into(), "a".into())
        .await
        .unwrap();
    for mode in [1, 3] {
        // Separate owned accounts. A retained refresh identity is inspect-only
        // after an unknown response; it must never issue the request again.
        state.mode.store(0, Ordering::SeqCst);
        let probe = format!("refresh-failure-{mode}");
        ca.connect_provider_account(kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
            operation_id: format!("connect-{probe}"), expected_revision: None, id: probe.clone(), provider_id: "custom".into(), label: probe.clone(),
            credential: json!({"api_key":format!("fixture-{probe}"), "models_url":format!("{remote}/models/{probe}"), "inference_url":format!("{remote}/{probe}/chat/completions")}).to_string(),
        }).await.unwrap();
        let probe_before = ca
            .list_provider_models("custom".into(), probe.clone())
            .await
            .unwrap();
        state.mode.store(mode, Ordering::SeqCst);
        assert!(refresh(
            &ca,
            "custom",
            &probe,
            &format!("explicit-metadata-mode-{mode}")
        )
        .await
        .is_err());
        assert_eq!(
            ca.list_provider_models("custom".into(), probe.clone())
                .await
                .unwrap(),
            probe_before,
            "failed/invalid wire preserves the exact previous observation"
        );
        let calls_after_unknown = state.metadata_calls.load(Ordering::SeqCst);
        assert!(refresh(
            &ca,
            "custom",
            &probe,
            &format!("explicit-metadata-mode-{mode}")
        )
        .await
        .is_err());
        assert_eq!(
            state.metadata_calls.load(Ordering::SeqCst),
            calls_after_unknown,
            "the original operation ID cannot replay an unknown account effect"
        );
        let cached = ca
            .list_provider_models("custom".into(), "a".into())
            .await
            .unwrap();
        // A's earlier authorized refresh advanced its revision. A different
        // account's failed observation must preserve ALL of A's current facts,
        // including the actual timestamp and revision; do not normalize either.
        assert!(cached.revision > ac.revision);
        assert_eq!(cached, untouched_a);
        assert_eq!(
            cb.list_provider_models("custom".into(), "b".into())
                .await
                .unwrap(),
            bc
        );
    }
    state.mode.store(2, Ordering::SeqCst);
    let pending_client = ca.clone();
    let pending_refresh =
        tokio::spawn(async move { refresh(&pending_client, "custom", "a", "contended-a").await });
    let pending_refresh = match wait_for_dispatch(&state.entered, pending_refresh).await {
        Ok(task) => task,
        Err(error) => {
            state.release.notify_one();
            daemon.abort();
            provider.abort();
            let _ = daemon.await;
            let _ = provider.await;
            panic!("{error}");
        }
    };
    let held_a = ca
        .list_provider_models("custom".into(), "a".into())
        .await
        .unwrap();
    let calls_before_overlap = state.metadata_calls.load(Ordering::SeqCst);
    assert!(
        refresh(&ca, "custom", "a", "overlapping-a").await.is_err(),
        "the same account cannot refresh while its earlier refresh is held"
    );
    assert_eq!(
        state.metadata_calls.load(Ordering::SeqCst),
        calls_before_overlap,
        "same-account contention must be refused before provider dispatch"
    );
    // Only A's dispatched request stays held; other accounts can now respond.
    state.mode.store(0, Ordering::SeqCst);
    cb.refresh_provider_account(
        kanto_contracts::providers::accounts::RefreshProviderAccountRequest {
            provider_id: "custom".into(),
            account_id: "b".into(),
            operation_id: "independent-b".into(),
            expected_revision: bc.revision,
        },
    )
    .await
    .expect("another account must refresh independently of the held account");
    assert_eq!(
        state.metadata_calls.load(Ordering::SeqCst),
        calls_before_overlap + 1
    );
    assert!(
        !pending_refresh.is_finished(),
        "A must remain held until released"
    );
    assert_eq!(
        ca.list_provider_models("custom".into(), "a".into())
            .await
            .unwrap(),
        held_a,
        "B's refresh must preserve A's exact observation"
    );
    assert!(
        cb.list_provider_models("custom".into(), "b".into())
            .await
            .unwrap()
            .revision
            > bc.revision
    );
    state.release.notify_one();
    pending_refresh.await.unwrap().unwrap();
    assert!(
        ca.list_provider_models("custom".into(), "a".into())
            .await
            .unwrap()
            .revision
            > held_a.revision
    );
    for (token, account, expected) in [(&a.token, "a", "A answer"), (&b.token, "b", "B answer")] {
        let response = call(
            &origin,
            token,
            "/api/provider/chat",
            json!({"request":request(account),"operation_id":format!("scope-chat-{account}"),"elapsed_seconds":60}),
        )
        .await;
        assert!(response.status().is_success());
        assert_eq!(response.json::<Value>().await.unwrap()["text"], expected);
    }
    let denied = call(
        &origin,
        &a.token,
        "/api/provider/chat",
        json!({"request":request("b"),"operation_id":"scope-foreign-account","elapsed_seconds":60}),
    )
    .await;
    assert!(!denied.status().is_success());
    use futures_util::StreamExt;
    use kanto_runtime::providers::inference::admission::IntentBounds;
    let b_caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        b.token.clone(),
    )
    .await
    .unwrap();
    let mut stream = crate::provider_client::stream_chat(
        resources.clone(),
        b_caller,
        IntentBounds::new("scope-b-stream", 60).unwrap(),
        request("b"),
    )
    .await
    .unwrap();
    let mut text = String::new();
    while let Some(event) = stream.next().await {
        if let ChatStreamEvent::Delta { text: delta } = event.unwrap() {
            text.push_str(&delta);
        }
    }
    assert_eq!(text, "B stream");
    assert_eq!(
        state
            .calls
            .lock()
            .unwrap()
            .iter()
            .map(|(a, _)| a.as_str())
            .collect::<Vec<_>>(),
        ["a", "b", "b"]
    );
    let before = kanto_runtime::providers::accounts::scoped::account_observation(
        &store.database,
        "a",
        "custom",
        "a",
    )
    .await
    .unwrap()
    .1
    .model_revision;
    let a_caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        a.token.clone(),
    )
    .await
    .unwrap();
    let (stale, slot) = kanto_runtime::providers::inference::admission::accept(
        &resources,
        &a_caller,
        IntentBounds::new("scope-stale-a", 60).unwrap(),
        &request("a"),
    )
    .await
    .unwrap();
    assert_eq!(stale.catalog_revision(), before);
    kanto_runtime::providers::accounts::scoped::advance_account_epoch(&store.database, "a", "a")
        .await
        .unwrap();
    use kanto_runtime::configuration::network::HttpDispatchGuard;
    assert!(
        stale.authorize().await.is_err(),
        "the ORIGINAL accepted operation cannot cross account revision changes"
    );
    assert!(
        crate::provider_client::stream_chat(
            resources.clone(),
            a_caller,
            IntentBounds::new("scope-stale-a", 60).unwrap(),
            request("a"),
        )
        .await
        .is_err(),
        "observed acceptance cannot be readmitted with today's account revision"
    );
    stale.settle(false).await.unwrap();
    drop(slot);
    assert_eq!(
        state.calls.lock().unwrap().len(),
        3,
        "stale/cross-account inference must never reach a provider"
    );
    if let Some(pool) = store.database.sqlite_pool() {
        sqlx::query("create trigger fail_account_owner before insert on provider_account_scopes when new.account_id='unreserved' begin select raise(abort,'owned reservation fixture'); end").execute(pool).await.unwrap();
    }
    let unreserved = ca.connect_provider_account(kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(), operation_id: "unreserved".into(), expected_revision: None, id: "unreserved".into(), provider_id: "custom".into(), label: "Reservation failure".into(), credential: json!({"api_key":"fixture-a-rotated", "models_url":format!("{remote}/models/a"), "inference_url":format!("{remote}/a/chat/completions")}).to_string() }).await;
    assert!(unreserved.is_err());
    assert!(
        kanto_runtime::storage::db::queries::providers::account_by_id(
            &store.database,
            "unreserved"
        )
        .await
        .unwrap()
        .is_none(),
        "failed owner reservation must roll back account metadata"
    );
    assert!(
        store
            .credential(&resources.credentials, "unreserved")
            .await
            .unwrap()
            .is_none(),
        "no credential may be saved before ownership commits"
    );
    if let Some(pool) = store.database.sqlite_pool() {
        sqlx::query("drop trigger fail_account_owner")
            .execute(pool)
            .await
            .unwrap();
    }
    assert!(cb
        .claim_provider_account("custom".into(), "unreserved".into())
        .await
        .is_err());
    if let Some(pool) = store.database.sqlite_pool() {
        sqlx::query("create trigger fail_partial_catalog before update of observation on provider_account_scopes when new.account_id='partial' and new.observation is not null begin select raise(abort,'owned publication fixture'); end").execute(pool).await.unwrap();
    }
    let partial = ca.connect_provider_account(kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(), operation_id: "partial".into(), expected_revision: None, id: "partial".into(), provider_id: "custom".into(), label: "Partial fixture".into(), credential: json!({"api_key":"fixture-a-rotated", "models_url":format!("{remote}/models/a"), "inference_url":format!("{remote}/a/chat/completions")}).to_string() }).await;
    assert!(partial.is_err());
    let count_after_unknown = state.metadata_calls.load(Ordering::SeqCst);
    assert!(ca.connect_provider_account(kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(), operation_id: "partial".into(), expected_revision: None, id: "partial".into(), provider_id: "custom".into(), label: "Partial fixture".into(), credential: json!({"api_key":"fixture-a-rotated", "models_url":format!("{remote}/models/a"), "inference_url":format!("{remote}/a/chat/completions")}).to_string() }).await.is_err());
    assert_eq!(
        state.metadata_calls.load(Ordering::SeqCst),
        count_after_unknown,
        "uncertain credential publication must reconcile instead of replaying validation"
    );
    let claim = kanto_runtime::storage::db::queries::providers::connection_attempt(
        &store.database,
        "credential-edit:partial",
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(claim.status, "outcome_unknown");
    assert!(
        claim.verification_uri.is_none() && claim.user_code.is_none(),
        "credential values never enter operation status"
    );
    assert!(
        store
            .credential(&resources.credentials, "partial")
            .await
            .unwrap()
            .is_none(),
        "a failed publication commits no credential reference"
    );
    assert!(
        cb.claim_provider_account("custom".into(), "partial".into())
            .await
            .is_err(),
        "partial credential publication must not become another principal's legacy claim"
    );
    assert_eq!(
        kanto_runtime::storage::db::queries::providers::account_owner(&store.database, "partial")
            .await
            .unwrap()
            .as_deref(),
        Some("a")
    );
    ca.delete_provider_account("custom".into(), "a".into())
        .await
        .unwrap();
    assert!(cb
        .delete_provider_account("custom".into(), "a".into())
        .await
        .is_err());
    ca.delete_provider_account("custom".into(), "a".into())
        .await
        .unwrap();
    assert!(
        store
            .upsert_account(
                &resources.credentials,
                &ProviderAccount {
                    region: String::new(),
                    method: String::new(),
                    id: "a".into(),
                    provider_id: "custom".into(),
                    label: "Recreated fixture".into(),
                    enabled: true,
                    credential_present: false
                },
                None,
                now
            )
            .await
            .is_err(),
        "deleted account identity must not be recycled into old run pins"
    );
    state.mode.store(4, Ordering::SeqCst);
    let querying = call(
        &origin,
        &b.token,
        "/api/provider/chat",
        json!({"request": request("b"), "operation_id": "scope-b-held-body", "elapsed_seconds": 60}),
    );
    tokio::pin!(querying);
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        tokio::select! {
            _ = state.body_started.notified() => {}
            response = &mut querying => panic!("chat ended before body collection: {response:?}"),
        }
        store.identity().revoke_session(&b.token).await.unwrap();
        assert!(!querying.await.status().is_success());
    })
    .await
    .expect("revocation must stop waiting for the provider body");

    daemon.abort();
    provider.abort();
    let _ = daemon.await;
    let _ = provider.await;
    println!(
        "A/B isolated; failed/invalid refresh preserved exact snapshots; per-account refresh serialization and independent progress; same-ID distinct protocol/endpoint lowering and streaming; stale inference caused zero extra requests"
    );
}
