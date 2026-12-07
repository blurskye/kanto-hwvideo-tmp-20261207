//! Loopback direct-conversation fixtures: the ingress stream may only close a
//! turn after an upstream terminal frame, never from EOF after partial output.
use super::*;
use dioxus::server::axum::{
    self,
    extract::State,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use futures_util::StreamExt as _;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

type Calls = Arc<Mutex<Vec<Value>>>;
const SHUTDOWN_GRACE: std::time::Duration = std::time::Duration::from_secs(10);

// Shared state for the loopback provider fixture. `held_drops` reports the
// moment the peer releases the `HELD_AFTER_DELTA` body so the disconnect
// fixture can observe upstream cleanup instead of assuming it.
#[derive(Clone)]
struct FixtureState {
    calls: Calls,
    started: Arc<tokio::sync::Notify>,
    held_drops: tokio::sync::mpsc::UnboundedSender<()>,
}

// Delivers one chunk and holds the response open until the client drops it.
struct HeldBody {
    first: Option<String>,
    dropped: tokio::sync::mpsc::UnboundedSender<()>,
}

impl futures_util::Stream for HeldBody {
    type Item = Result<String, std::convert::Infallible>;

    fn poll_next(
        mut self: std::pin::Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Self::Item>> {
        if let Some(first) = self.first.take() {
            return std::task::Poll::Ready(Some(Ok(first)));
        }
        std::task::Poll::Pending
    }
}

impl Drop for HeldBody {
    fn drop(&mut self) {
        let _ = self.dropped.send(());
    }
}

async fn models() -> Json<Value> {
    Json(json!({"data":[{
        "id":"stream-fixture",
        "display_name":"Stream fixture",
        "limit":{"context":100_000,"output":1_000},
        "modalities":{"input":["text"],"output":["text"]},
        "reasoning":false
    }]}))
}

fn chunk(delta: Value, finish_reason: Option<&str>) -> String {
    let choice = json!({
        "index":0,
        "delta":delta,
        "finish_reason":finish_reason,
    });
    format!("data: {}\n\n", json!({"choices":[choice]}))
}

async fn infer(State(state): State<FixtureState>, Json(body): Json<Value>) -> Response {
    state.calls.lock().unwrap().push(body.clone());
    state.started.notify_one();
    let prompt = body["messages"]
        .as_array()
        .and_then(|messages| {
            messages.iter().rev().find_map(|message| {
                message["role"]
                    .as_str()
                    .filter(|role| *role == "user")
                    .and_then(|_| message["content"].as_str())
            })
        })
        .unwrap_or_default();
    if prompt == "HELD_AFTER_DELTA" {
        let body = axum::body::Body::from_stream(HeldBody {
            first: Some(chunk(json!({"content":"held partial"}), None)),
            dropped: state.held_drops.clone(),
        });
        return (
            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
            body,
        )
            .into_response();
    }
    if matches!(prompt, "JSON_OK" | "HELD_JSON") {
        let reply = json!({
            "choices":[{"index":0,"message":{"role":"assistant","content":"complete answer"},"finish_reason":"stop"}],
            "usage":{"prompt_tokens":12,"completion_tokens":3}
        });
        if prompt == "HELD_JSON" {
            let body = axum::body::Body::from_stream(HeldBody {
                first: Some(reply.to_string()),
                dropped: state.held_drops.clone(),
            });
            return ([("content-type", "application/json")], body).into_response();
        }
        return Json(reply).into_response();
    }
    let stream = match prompt {
        // Partial text / function call, then EOF with no upstream terminal.
        "TRUNCATED_TEXT" => chunk(json!({"content":"partial answer"}), None),
        "TRUNCATED_TOOL" => chunk(
            json!({"tool_calls":[{
                "index":0,
                "id":"unfinished-write",
                "type":"function",
                "function":{
                    "name":"write_file",
                    "arguments":"{\"path\":\"never-written.txt\",\"content\":\"tool must not complete\"}"
                }
            }]}),
            None,
        ),
        // The `[DONE]` transport sentinel alone is not a semantic finish reason.
        "MISSING_MARKER" => format!(
            "{}data: [DONE]\n\n",
            chunk(json!({"content":"partial answer"}), None)
        ),
        "LENGTH_CUTOFF" => format!(
            "{}{}data: [DONE]\n\n",
            chunk(json!({"content":"cut off"}), None),
            chunk(json!({}), Some("length"))
        ),
        "UNKNOWN_FINISH" => format!(
            "{}{}data: [DONE]\n\n",
            chunk(json!({"content":"unknown"}), None),
            chunk(json!({}), Some("unrecognized_future_state"))
        ),
        "NORMAL_STOP" | "SETTLEMENT_STOP" => {
            let usage = if prompt == "SETTLEMENT_STOP" {
                format!(
                    "data: {}\n\n",
                    json!({"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":3}})
                )
            } else {
                String::new()
            };
            format!(
                "{}{}{usage}data: [DONE]\n\n",
                chunk(json!({"content":"complete answer"}), None),
                chunk(json!({}), Some("stop")),
            )
        }
        "NORMAL_TOOL" => format!(
            "{}{}data: [DONE]\n\n",
            chunk(
                json!({"tool_calls":[{
                    "index":0,
                    "id":"finished-write",
                    "type":"function",
                    "function":{"name":"write_file","arguments":"{\"path\":\"proof.txt\"}"}
                }]}),
                None,
            ),
            chunk(json!({}), Some("tool_calls"))
        ),
        "PROVIDER_ERROR" => {
            return (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                "provider failed",
            )
                .into_response()
        }
        other => panic!("unexpected stream fixture prompt {other}"),
    };
    ([("content-type", "text/event-stream")], stream).into_response()
}

async fn collect_events(prompt: &str) -> Vec<ChatStreamEvent> {
    // Each framing case is an independent disposable accepted operation, so an
    // earlier truncated or unknown outcome cannot block the next protocol case.
    let fixture = HeldEndpoint::start().await;
    let mut request = fixture.request();
    request.messages = vec![ChatMessage::text(ChatRole::User, prompt)];
    let mut stream = stream_chat(
        fixture.resources.clone(),
        fixture.principal.clone(),
        IntentBounds::new(&uuid::Uuid::new_v4().to_string(), 120).unwrap(),
        request,
    )
    .await
    .unwrap();
    let mut collected = Vec::new();
    while let Some(event) = stream.next().await {
        collected.push(event.unwrap());
    }
    fixture.cleanup().await;
    collected
}

fn is_terminal(event: &ChatStreamEvent) -> bool {
    matches!(
        event,
        ChatStreamEvent::Done | ChatStreamEvent::Finish { .. }
    )
}

async fn framing_unit(forwarded: Vec<ChatStreamEvent>) -> (StreamFraming, Vec<ChatStreamEvent>) {
    let lifecycle = kanto_runtime::resources::RuntimeLifecycle::new_shared();
    let (tx, mut rx) = futures_channel::mpsc::channel(256);
    let (provider_tx, provider_rx) = tokio::sync::mpsc::channel(forwarded.len().max(1));
    for event in forwarded {
        provider_tx.send(event).await.unwrap();
    }
    drop(provider_tx);
    let framing = forward_provider_events(&lifecycle, tx, provider_rx).await;
    let mut observed = Vec::new();
    while let Some(event) = rx.next().await {
        observed.push(event);
    }
    (framing, observed)
}

#[tokio::test]
async fn parser_done_is_not_duplicated_and_errors_never_close_successfully() {
    let (framing, observed) = framing_unit(vec![
        ChatStreamEvent::Finish {
            reason: FinishReason::Stop,
        },
        ChatStreamEvent::Done,
    ])
    .await;
    assert!(
        framing.closing().is_none(),
        "a parser-owned Done must not be duplicated"
    );
    assert_eq!(
        observed
            .iter()
            .filter(|event| matches!(event, ChatStreamEvent::Done))
            .count(),
        1
    );

    let (framing, observed) = framing_unit(vec![
        ChatStreamEvent::Finish {
            reason: FinishReason::Stop,
        },
        ChatStreamEvent::Error {
            message: "upstream failure".into(),
            retryable: false,
        },
    ])
    .await;
    assert!(
        framing.closing().is_none(),
        "an error frame must never be followed by Done"
    );
    assert!(
        !observed
            .iter()
            .any(|event| matches!(event, ChatStreamEvent::Done)),
        "no closing frame may be invented after an error: {observed:?}"
    );

    let (framing, observed) = framing_unit(vec![ChatStreamEvent::Delta {
        text: "truncated".into(),
    }])
    .await;
    assert!(
        framing.closing().is_none(),
        "partial output alone is not a terminal frame"
    );
    assert_eq!(observed.len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_provider_stream_only_frames_an_observed_terminal() {
    for prompt in ["TRUNCATED_TEXT", "TRUNCATED_TOOL", "MISSING_MARKER"] {
        let observed = collect_events(prompt).await;
        assert!(
            observed.iter().any(|event| matches!(
                event,
                ChatStreamEvent::Delta { .. } | ChatStreamEvent::ToolCall { .. }
            )),
            "{prompt}: the partial observation must still reach the subscriber: {observed:?}"
        );
        assert!(
            !observed.iter().any(is_terminal),
            "{prompt}: EOF without an upstream terminal frame must not fabricate Done or Finish: {observed:?}"
        );
    }

    let tool = collect_events("TRUNCATED_TOOL").await;
    assert!(
        tool.iter().any(|event| matches!(
            event,
            ChatStreamEvent::ToolCall { call } if call.name == "write_file"
        )),
        "the truncated call is surfaced for honest reconciliation: {tool:?}"
    );
    assert!(
        !tool.iter().any(is_terminal),
        "zero tool completion on an incomplete turn: {tool:?}"
    );

    for (prompt, reason) in [
        ("LENGTH_CUTOFF", FinishReason::Length),
        ("UNKNOWN_FINISH", FinishReason::Unknown),
        ("NORMAL_STOP", FinishReason::Stop),
        ("NORMAL_TOOL", FinishReason::ToolCalls),
    ] {
        let observed = collect_events(prompt).await;
        assert!(
            observed.iter().any(|event| matches!(
                event,
                ChatStreamEvent::Finish { reason: seen } if *seen == reason
            )),
            "{prompt}: the honest upstream reason must be forwarded: {observed:?}"
        );
        if prompt == "NORMAL_TOOL" {
            assert!(
                observed.iter().any(|event| matches!(
                    event,
                    ChatStreamEvent::ToolCall { call } if call.name == "write_file"
                )),
                "an explicit tool-call completion carries the delivered call: {observed:?}"
            );
        }
        assert_eq!(
            observed.last(),
            Some(&ChatStreamEvent::Done),
            "{prompt}: an observed upstream terminal closes with Done: {observed:?}"
        );
        assert_eq!(
            observed
                .iter()
                .filter(|event| matches!(event, ChatStreamEvent::Done))
                .count(),
            1,
            "{prompt}: Done must be emitted exactly once: {observed:?}"
        );
    }

    let failed = collect_events("PROVIDER_ERROR").await;
    assert!(
        failed
            .iter()
            .any(|event| matches!(event, ChatStreamEvent::Error { .. })),
        "a provider HTTP failure must surface as Error: {failed:?}"
    );
    assert!(
        !failed
            .iter()
            .any(|event| matches!(event, ChatStreamEvent::Done)),
        "a failed provider turn must not be framed as a successful close: {failed:?}"
    );
}

// The relay must observe a closed subscriber while the provider is idle and
// no frame is queued to fail a send with. `futures-channel` exposes no
// awaitable close notification, so the relay bounds the check the same way
// the provider client bounds its own `is_closed` poll.
#[tokio::test]
async fn relay_observes_closed_subscriber_without_another_provider_frame() {
    let lifecycle = kanto_runtime::resources::RuntimeLifecycle::new_shared();
    let relay_lifecycle = lifecycle.clone();
    let (tx, rx) = futures_channel::mpsc::channel(256);
    let (provider_tx, provider_rx) = tokio::sync::mpsc::channel(8);
    let relay =
        tokio::spawn(
            async move { forward_provider_events(&relay_lifecycle, tx, provider_rx).await },
        );
    // The subscriber goes away while the provider has produced nothing.
    drop(rx);
    let framing = tokio::time::timeout(std::time::Duration::from_secs(2), relay)
        .await
        .expect("the relay must not outlive a closed subscriber with an idle provider")
        .expect("the relay task must not panic");
    assert!(
        provider_tx.is_closed(),
        "dropping provider_rx must let the provider client observe cancellation"
    );
    assert!(
        framing.closing().is_none(),
        "a closed subscriber cannot receive a fabricated Done"
    );
}

// First delta observed, subscriber dropped, no subsequent provider frame:
// the relay must still release the provider channel instead of holding the
// upstream body open forever.
#[tokio::test]
async fn relay_releases_idle_provider_after_delta_when_subscriber_closes() {
    let lifecycle = kanto_runtime::resources::RuntimeLifecycle::new_shared();
    let relay_lifecycle = lifecycle.clone();
    let (tx, mut rx) = futures_channel::mpsc::channel(256);
    let (provider_tx, provider_rx) = tokio::sync::mpsc::channel(8);
    provider_tx
        .send(ChatStreamEvent::Delta {
            text: "first".into(),
        })
        .await
        .unwrap();
    let relay =
        tokio::spawn(
            async move { forward_provider_events(&relay_lifecycle, tx, provider_rx).await },
        );
    assert!(matches!(
        rx.next().await,
        Some(ChatStreamEvent::Delta { .. })
    ));
    drop(rx);
    let framing = tokio::time::timeout(std::time::Duration::from_secs(2), relay)
        .await
        .expect("the relay must finish after the subscriber closes with no further frame")
        .expect("the relay task must not panic");
    assert!(
        provider_tx.is_closed(),
        "the held provider channel must be released for the provider client"
    );
    assert!(
        framing.closing().is_none(),
        "truncated output after a closed subscriber must not fabricate Done"
    );
}

// A runtime stop is observed by the relay even while the subscriber is still
// connected and the provider has queued nothing: the provider channel is
// released so the owned task can end cooperatively.
#[tokio::test]
async fn relay_releases_idle_provider_when_runtime_stops() {
    let lifecycle = kanto_runtime::resources::RuntimeLifecycle::new_shared();
    let relay_lifecycle = lifecycle.clone();
    let (tx, _rx) = futures_channel::mpsc::channel(256);
    let (provider_tx, provider_rx) = tokio::sync::mpsc::channel(8);
    let relay =
        tokio::spawn(
            async move { forward_provider_events(&relay_lifecycle, tx, provider_rx).await },
        );
    lifecycle.request_stop();
    let framing = tokio::time::timeout(std::time::Duration::from_secs(2), relay)
        .await
        .expect("the relay must not outlive a stopped runtime with an idle provider")
        .expect("the relay task must not panic");
    assert!(
        provider_tx.is_closed(),
        "a stopped runtime must release the provider channel for cooperative cleanup"
    );
    assert!(
        framing.closing().is_none(),
        "a runtime stop cannot fabricate a terminal frame"
    );
}

// One endpoint fixture for the held direct-provider stream: a real loopback
// provider, installed `RuntimeResources`, and an authenticated principal.
// `held_drops` reports the moment the peer releases the held upstream body.
#[tokio::test]
async fn reply_recording_failure_releases_account_capacity() {
    let fixture = HeldEndpoint::start().await;
    let database = &fixture.resources.store.database;
    sqlx::query("create trigger reject_direct_reply before insert on single_provider_received_events begin select raise(abort,'fixture reply insert rejected'); end")
        .execute(database.sqlite_pool().unwrap()).await.unwrap();
    let mut request = fixture.request();
    request.messages = vec![ChatMessage::text(ChatRole::User, "JSON_OK")];
    assert!(endpoint_scope(
        &fixture.resources,
        &fixture.principal,
        send_provider_chat(request.clone(), "record-fails".into(), 120)
    )
    .await
    .is_err());
    let state: String = sqlx::query_scalar(
        "select state from accepted_single_provider_operations where operation_id='record-fails'",
    )
    .fetch_one(database.sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(state, "unknown");
    sqlx::query("drop trigger reject_direct_reply")
        .execute(database.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert!(endpoint_scope(
        &fixture.resources,
        &fixture.principal,
        send_provider_chat(request, "after-record-failure".into(), 120)
    )
    .await
    .is_ok());
    fixture.cleanup().await;
}

#[tokio::test]
async fn stream_settlement_failure_reports_save_error_without_done() {
    let fixture = HeldEndpoint::start().await;
    let pool = fixture.resources.store.database.sqlite_pool().unwrap();
    let operation = "settlement-fails";
    sqlx::query(
        "create trigger reject_direct_settlement
         before update of settled_at on accepted_single_provider_operations
         when old.operation_id = 'settlement-fails' and new.settled_at is not null
         begin select raise(abort, 'fixture settlement rejected'); end",
    )
    .execute(pool)
    .await
    .unwrap();

    let mut request = fixture.request();
    request.messages = vec![ChatMessage::text(ChatRole::User, "SETTLEMENT_STOP")];
    let mut stream = endpoint_scope(
        &fixture.resources,
        &fixture.principal,
        stream_provider_chat(request, operation.into(), 120),
    )
    .await
    .unwrap();
    let events = tokio::time::timeout(SHUTDOWN_GRACE, async {
        let mut events = Vec::new();
        while let Some(event) = stream.next().await {
            events.push(event.unwrap());
        }
        events
    })
    .await
    .expect("the stream must close after the save error");
    assert!(!events.contains(&ChatStreamEvent::Done), "{events:?}");
    assert!(
        events.contains(&ChatStreamEvent::Finish {
            reason: FinishReason::Stop
        }),
        "{events:?}"
    );
    assert_eq!(
        events.last(),
        Some(&ChatStreamEvent::Error {
            message: "Couldn't save the provider's reply.".into(),
            retryable: false,
        }),
        "{events:?}"
    );

    let recorded: Vec<String> = sqlx::query_scalar(
        "select event_json from single_provider_received_events
         where operation_id = $1 order by sequence",
    )
    .bind(operation)
    .fetch_all(pool)
    .await
    .unwrap();
    let recorded: Vec<ChatStreamEvent> = recorded
        .iter()
        .map(|event| serde_json::from_str(event).unwrap())
        .collect();
    assert_eq!(
        recorded,
        [ChatStreamEvent::Usage {
            input_tokens: Some(12),
            output_tokens: Some(3),
            cache_read_tokens: None,
            cache_write_tokens: None,
        }],
        "settlement failure keeps usage evidence without persisting reply frames"
    );
    let settled: Option<i64> = sqlx::query_scalar(
        "select settled_at from accepted_single_provider_operations where operation_id = $1",
    )
    .bind(operation)
    .fetch_one(pool)
    .await
    .unwrap();
    assert!(settled.is_none());
    fixture.cleanup().await;
}

struct HeldEndpoint {
    resources: kanto_runtime::resources::RuntimeResources,
    principal: kanto_runtime::identity::caller::AuthenticatedCaller,
    token: String,
    calls: Calls,
    started: Arc<tokio::sync::Notify>,
    held_drops: tokio::sync::mpsc::UnboundedReceiver<()>,
    provider: tokio::task::JoinHandle<()>,
    root: Option<crate::test_directory::TestDirectory>,
}

impl Drop for HeldEndpoint {
    fn drop(&mut self) {
        let Some(root) = self.root.take() else {
            return;
        };
        let lifecycle = &self.resources.handles.lifecycle;
        lifecycle.request_stop();
        self.provider.abort();
        let owners = Arc::downgrade(lifecycle);
        let pool = self.resources.store.database.sqlite_pool().unwrap().clone();
        // The test executor can shut down during unwind. Keep the directory
        // outside it until the caller, connections and runtime tasks release it.
        let _cleanup = std::thread::spawn(move || {
            while owners.strong_count() != 0 {
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
            if let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
            {
                runtime.block_on(pool.close());
            }
            drop(pool);
            drop(root);
        });
    }
}

impl HeldEndpoint {
    async fn start() -> Self {
        let calls: Calls = Default::default();
        let started = Arc::new(tokio::sync::Notify::new());
        let (held_drops, held_drop_rx) = tokio::sync::mpsc::unbounded_channel();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let router = Router::new()
            .route("/models", get(models))
            .route("/chat/completions", post(infer))
            .with_state(FixtureState {
                calls: calls.clone(),
                started: started.clone(),
                held_drops,
            });
        let root = crate::test_directory::TestDirectory::new("kanto-stream-endpoint");
        let store = kanto_runtime::storage::installed::DurableStore::connect_at(
            &format!("sqlite://{}", root.join("fixture.sqlite3").display()),
            &root,
        )
        .await
        .unwrap();
        let hash = store
            .identity()
            .hash_password("disposable fixture password")
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", &hash, 1)
            .await
            .unwrap();
        let credential_store =
            kanto_runtime::credentials::store::CredentialStore::open_in(root.to_path_buf())
                .unwrap();
        let resources =
            kanto_runtime::resources::RuntimeResources::from_store_and_credential_store(
                store.clone(),
                credential_store,
                &root,
            )
            .unwrap();
        let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
        let session = store.identity().issue_session("owner", now).await.unwrap();
        let principal = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            session.token.clone(),
        )
        .await
        .unwrap();
        let fixture = Self {
            resources,
            principal,
            token: session.token,
            calls,
            started,
            held_drops: held_drop_rx,
            provider: tokio::spawn(async move { axum::serve(listener, router).await.unwrap() }),
            root: Some(root),
        };
        kanto_runtime::providers::accounts::service::connect_account(
            &store.database,
            &fixture.resources.credentials,
            "owner",
            &kanto_contracts::providers::accounts::ConnectProviderAccountRequest {
                region: String::new(),
                method: String::new(),
                operation_id: "held-endpoint-connect".into(),
                expected_revision: None,
                id: "stream-account".into(),
                provider_id: "custom".into(),
                label: "Stream fixture".into(),
                credential: json!({
                    "api_key":"fixture-only",
                    "models_url":format!("{origin}/models"),
                    "inference_url":format!("{origin}/chat/completions"),
                    "protocol":"openai_compatible"
                })
                .to_string(),
            },
            &fixture.principal,
        )
        .await
        .unwrap();
        fixture
    }

    fn request(&self) -> ChatRequest {
        ChatRequest {
            operation_output_budget: None,
            cache_key: None,
            realtime_call: None,
            realtime_text_only: false,
            provider_id: "custom".into(),
            model_id: "stream-fixture".into(),
            account_id: Some("stream-account".into()),
            api_key: String::new(),
            messages: vec![ChatMessage::text(ChatRole::User, "HELD_AFTER_DELTA")],
            thinking_variant: None,
            speed_variant: None,
            tools: vec![],
            tool_choice: ToolChoice::Auto,
        }
    }

    // Calls the public streaming endpoint inside a request scope carrying the
    // installed resources and the authenticated principal, then consumes its
    // first delta.
    async fn expect_first_delta(&self) -> dioxus::fullstack::JsonStream<ChatStreamEvent> {
        self.expect_first_delta_for(&uuid::Uuid::new_v4().to_string())
            .await
    }

    async fn expect_first_delta_for(
        &self,
        operation: &str,
    ) -> dioxus::fullstack::JsonStream<ChatStreamEvent> {
        let mut stream = endpoint_scope(
            &self.resources,
            &self.principal,
            stream_provider_chat(self.request(), operation.into(), 120),
        )
        .await
        .expect("the endpoint must admit the held stream");
        let first = tokio::time::timeout(std::time::Duration::from_secs(10), stream.next())
            .await
            .expect("the held fixture must deliver its first delta")
            .expect("the ingress endpoint stream must still be open after the delta")
            .expect("the first event must decode");
        assert!(
            matches!(first, ChatStreamEvent::Delta { ref text } if text == "held partial"),
            "the held fixture must deliver its single delta first: {first:?}"
        );
        stream
    }

    async fn wait_for_provider(&self) {
        tokio::time::timeout(SHUTDOWN_GRACE, self.started.notified())
            .await
            .expect("the held request must reach the provider before shutdown");
    }

    async fn cleanup(mut self) {
        let report = self.resources.shutdown_owned_work(SHUTDOWN_GRACE).await;
        self.provider.abort();
        let _ = (&mut self.provider).await;
        assert!(report.clean(), "fixture work must settle: {report:?}");
        self.resources
            .store
            .database
            .sqlite_pool()
            .unwrap()
            .close()
            .await;
        let root = self.root.take();
        drop(self);
        drop(root);
    }
}

async fn assert_unknown_operation(fixture: &HeldEndpoint, operation: &str) {
    let pool = fixture.resources.store.database.sqlite_pool().unwrap();
    let (state, cancelled, settled): (String, Option<i64>, Option<i64>) = sqlx::query_as(
        "select state,cancel_requested_at,settled_at from accepted_single_provider_operations where principal_id='owner' and operation_id=$1"
    ).bind(operation).fetch_one(pool).await.unwrap();
    assert_eq!(
        state, "unknown",
        "joined transport is not proof of remote completion"
    );
    assert!(cancelled.is_some() && settled.is_some());
    let accepted: i64 = sqlx::query_scalar(
        "select count(*) from accepted_single_provider_operations where principal_id='owner' and operation_id=$1"
    ).bind(operation).fetch_one(pool).await.unwrap();
    assert_eq!(
        accepted, 1,
        "the original uncertain identity is retained once"
    );
}

// `stream_provider_chat` extracts its principal from the FullstackContext
// request scope; the endpoint tests supply the same extensions the daemon
// middleware would.
async fn endpoint_scope<T>(
    resources: &kanto_runtime::resources::RuntimeResources,
    principal: &kanto_runtime::identity::caller::AuthenticatedCaller,
    future: impl std::future::Future<Output = T>,
) -> T {
    let (mut parts, ()) = dioxus::fullstack::http::Request::builder()
        .body(())
        .expect("endpoint scope request")
        .into_parts();
    parts.extensions.insert(resources.clone());
    // Axum's `Extension<Principal>` reads `Principal` itself from the request
    // extensions; wrapping it would make every endpoint fail extraction before
    // the handler ever reaches the runtime gate.
    parts.extensions.insert(principal.principal().clone());
    parts.extensions.insert(principal.clone());
    dioxus::fullstack::FullstackContext::new(parts)
        .scope(future)
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn original_session_revocation_and_new_login_never_replay_a_received_unknown_provider_operation(
) {
    let mut fixture = HeldEndpoint::start().await;
    let operation = "revoked-held-original";
    let mut stream = fixture.expect_first_delta_for(operation).await;
    assert_eq!(
        fixture.calls.lock().unwrap().len(),
        1,
        "the original real request reached the provider before revocation"
    );
    fixture
        .resources
        .store
        .identity()
        .revoke_session(&fixture.token)
        .await
        .unwrap();
    let session = fixture
        .resources
        .store
        .identity()
        .issue_session(
            "owner",
            kanto_runtime::storage::unix_timestamp().unwrap() as i64,
        )
        .await
        .unwrap();
    let current = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        fixture.resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    assert_eq!(current.principal(), fixture.principal.principal());
    assert!(current.runtime_matches(&fixture.resources));
    current.verify().await.unwrap();
    assert!(fixture.principal.verify().await.is_err());
    let rejected = endpoint_scope(
        &fixture.resources,
        &fixture.principal,
        stream_provider_chat(fixture.request(), "revoked-fresh-effect".into(), 120),
    )
    .await;
    assert!(
        rejected.is_err(),
        "a later same-principal login cannot refresh the original capture"
    );
    assert_eq!(fixture.calls.lock().unwrap().len(), 1);
    assert!(
        tokio::time::timeout(std::time::Duration::from_secs(10), stream.next())
            .await
            .unwrap()
            .is_none(),
        "revoking the original session must end its existing subscriber"
    );
    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fixture.held_drops.recv(),
    )
    .await
    .unwrap()
    .unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    while fixture.resources.handles.lifecycle.outstanding() != 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the original transport did not join"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_unknown_operation(&fixture, operation).await;
    let before: (String, Option<i64>, Option<i64>) = sqlx::query_as(
        "select state,cancel_requested_at,settled_at from accepted_single_provider_operations where principal_id='owner' and operation_id=$1"
    ).bind(operation).fetch_one(fixture.resources.store.database.sqlite_pool().unwrap()).await.unwrap();
    assert!(
        endpoint_scope(
            &fixture.resources,
            &current,
            stream_provider_chat(fixture.request(), operation.into(), 120)
        )
        .await
        .is_err(),
        "current authentication does not authorize replay of an already received unknown identity"
    );
    let after: (String, Option<i64>, Option<i64>) = sqlx::query_as(
        "select state,cancel_requested_at,settled_at from accepted_single_provider_operations where principal_id='owner' and operation_id=$1"
    ).bind(operation).fetch_one(fixture.resources.store.database.sqlite_pool().unwrap()).await.unwrap();
    assert_eq!(
        after, before,
        "reconciliation refusal cannot reset or settle the uncertain record again"
    );
    assert_eq!(fixture.calls.lock().unwrap().len(), 1);
    assert!(fixture.principal.verify().await.is_err());
    assert!(fixture
        .resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await
        .clean());
    drop(current);
    fixture.cleanup().await;
}

// The public endpoint is the subscriber boundary: when the subscriber drops
// after the first delta, the registered provider task must release the held
// upstream body. No Done or retry may be fabricated.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn endpoint_subscriber_drop_releases_held_upstream_body() {
    let mut fixture = HeldEndpoint::start().await;
    let stream = fixture.expect_first_delta().await;
    drop(stream);

    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fixture.held_drops.recv(),
    )
    .await
    .expect("a dropped endpoint subscriber must release the held upstream body")
    .expect("the held body must report its drop");
    assert_eq!(
        fixture.calls.lock().unwrap().len(),
        1,
        "subscriber cancellation must not send a retry provider request"
    );
    fixture.cleanup().await;
}

// The registered provider task observes runtime stop: a held direct provider
// stream releases its upstream body cooperatively (no abort, no retry), and
// once the gate is closed the endpoint rejects a new stream before any
// provider call is prepared.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn endpoint_held_stream_stops_with_runtime_and_rejects_post_stop_before_provider() {
    let mut fixture = HeldEndpoint::start().await;
    let mut stream = fixture.expect_first_delta().await;
    let report = fixture
        .resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(5))
        .await;

    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fixture.held_drops.recv(),
    )
    .await
    .expect("runtime stop must release the held upstream body")
    .expect("the held body must report its drop");
    let mut observed = Vec::new();
    while let Some(event) = stream.next().await {
        observed.push(event.unwrap());
    }
    assert!(
        !observed
            .iter()
            .any(|event| matches!(event, ChatStreamEvent::Done)),
        "a stopped runtime after partial output must not fabricate Done: {observed:?}"
    );
    assert!(
        report.admission_quiesced,
        "admission must quiesce: {report:?}"
    );
    assert_eq!(
        report.unjoined, 0,
        "the provider task must be joined: {report:?}"
    );
    assert_eq!(
        report.provider_tasks_aborted, 0,
        "the provider task must stop cooperatively, not by abort: {report:?}"
    );
    assert!(!report.lock_poisoned);

    let rejected = endpoint_scope(
        &fixture.resources,
        &fixture.principal,
        stream_provider_chat(fixture.request(), "stopped-stream".into(), 120),
    )
    .await;
    let error = match rejected {
        Ok(_) => panic!("a stopped runtime must reject a new stream before the provider call"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("stopping"),
        "the rejection must name the runtime stop, got: {error}"
    );
    assert_eq!(
        fixture.calls.lock().unwrap().len(),
        1,
        "post-stop rejection or a retry must not reach the provider"
    );
    fixture.cleanup().await;
}

// The non-stream route rejects at the same gate before any provider request
// is prepared or sent.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn send_provider_chat_rejects_post_stop_before_provider() {
    let fixture = HeldEndpoint::start().await;
    fixture.resources.handles.lifecycle.request_stop();
    let rejected = endpoint_scope(
        &fixture.resources,
        &fixture.principal,
        send_provider_chat(fixture.request(), "stopped-send".into(), 120),
    )
    .await;
    let error = match rejected {
        Ok(_) => panic!("a stopped runtime must reject before the provider call"),
        Err(error) => error,
    };
    assert!(
        error.to_string().contains("stopping"),
        "the rejection must name the runtime stop rather than fail elsewhere, got: {error}"
    );
    assert_eq!(
        fixture.calls.lock().unwrap().len(),
        0,
        "a post-stop non-stream request must not reach the provider"
    );
    fixture.cleanup().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn original_session_revocation_cancels_held_nonstream_reply() {
    let mut fixture = HeldEndpoint::start().await;
    let operation = "revoked-nonstream";
    let mut request = fixture.request();
    request.messages = vec![ChatMessage::text(ChatRole::User, "HELD_JSON")];
    let resources = fixture.resources.clone();
    let original = fixture.principal.clone();
    let pending = tokio::spawn(async move {
        endpoint_scope(
            &resources,
            &original,
            send_provider_chat(request, operation.into(), 120),
        )
        .await
    });
    fixture.wait_for_provider().await;

    // Keep another session for this owner live when the original loses access.
    let identity = fixture.resources.store.identity();
    let session = identity
        .issue_session(
            "owner",
            kanto_runtime::storage::unix_timestamp().unwrap() as i64,
        )
        .await
        .unwrap();
    let current = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        fixture.resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    identity.revoke_session(&fixture.token).await.unwrap();
    assert_eq!(current.principal(), fixture.principal.principal());
    current.verify().await.unwrap();

    let result = tokio::time::timeout(SHUTDOWN_GRACE, pending)
        .await
        .expect("revocation must cancel the request without waiting for the held reply")
        .expect("the original endpoint task must not panic");
    assert!(result.is_err(), "the revoked caller received a reply");
    tokio::time::timeout(SHUTDOWN_GRACE, fixture.held_drops.recv())
        .await
        .expect("revocation must release the provider body")
        .expect("the held body must report its drop");
    assert!(!fixture.resources.handles.lifecycle.is_stopping());
    assert_unknown_operation(&fixture, operation).await;
    assert_eq!(fixture.calls.lock().unwrap().len(), 1);
    drop(current);
    fixture.cleanup().await;
}

// The public non-stream endpoint awaits one real runtime-owned provider
// future. With the upstream body held open after its headers, a runtime stop
// must cancel and join that same future, release the held body, retain its
// unknown external outcome and never retry; the endpoint returns the honest stop
// reason instead of a provider timeout.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn endpoint_nonstream_request_is_owned_and_bounded_by_runtime_stop() {
    let mut fixture = HeldEndpoint::start().await;
    let resources = fixture.resources.clone();
    let principal = fixture.principal.clone();
    let request = fixture.request();
    let caller = tokio::spawn(async move {
        endpoint_scope(
            &resources,
            &principal,
            send_provider_chat(request, "stopping-send".into(), 120),
        )
        .await
    });

    fixture.wait_for_provider().await;

    let replay = endpoint_scope(
        &fixture.resources,
        &fixture.principal,
        send_provider_chat(fixture.request(), "stopping-send".into(), 120),
    )
    .await;
    assert!(
        replay.is_err(),
        "an accepted original identity is never another inference"
    );
    assert_eq!(fixture.calls.lock().unwrap().len(), 1);
    let report = fixture
        .resources
        .handles
        .lifecycle
        .shutdown(SHUTDOWN_GRACE)
        .await;
    assert!(
        report.admission_quiesced,
        "admission must quiesce: {report:?}"
    );
    assert_eq!(
        report.unjoined, 0,
        "the original held provider future must be joined: {report:?}"
    );
    assert_eq!(
        report.provider_tasks_aborted, 0,
        "the original controlled non-stream future stops cooperatively: {report:?}"
    );

    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fixture.held_drops.recv(),
    )
    .await
    .expect("runtime stop must drop the held non-stream upstream body")
    .expect("the held body must report its drop");

    assert!(
        report.clean(),
        "local join is confirmed, not remote completion: {report:?}"
    );
    let error = match tokio::time::timeout(std::time::Duration::from_secs(10), caller)
        .await
        .expect("the endpoint call must return once its owned future is cancelled")
        .expect("the endpoint task must not panic")
    {
        Ok(_) => panic!("a stopped runtime cannot return a provider response"),
        Err(error) => error,
    };
    assert!(
        error
            .to_string()
            .contains("The server stopped during the provider request"),
        "the cancelled endpoint must name its owned stop, got: {error}"
    );
    assert_eq!(
        fixture.calls.lock().unwrap().len(),
        1,
        "the cancelled request must not be retried"
    );
    assert!(
        fixture.resources.handles.lifecycle.try_admit().is_none(),
        "no new provider call may be admitted after the stop"
    );
    assert_unknown_operation(&fixture, "stopping-send").await;
    fixture.cleanup().await;
}

// The compatibility route runs on the real authenticated host router and a
// shared executor. A held non-stream provider request actually begins
// upstream; runtime shutdown cancels and joins that same owned future and its
// held body, post-stop compat calls are refused before any provider call, and
// an isolated runtime B still completes an owned non-stream call.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn compat_held_nonstream_request_is_owned_across_http_shutdown() {
    let mut fixture = HeldEndpoint::start().await;
    let isolated = HeldEndpoint::start().await;
    assert!(
        !std::sync::Arc::ptr_eq(
            &fixture.resources.handles.lifecycle,
            &isolated.resources.handles.lifecycle
        ),
        "isolated fixtures must not share a lifecycle"
    );

    let provider = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = provider.local_addr().unwrap();
    let (security, origin) = crate::host::http_security(
        &fixture.resources.store,
        fixture.root.as_deref().unwrap(),
        addr,
        None,
        None,
    )
    .unwrap();
    let app = crate::host::router(
        crate::host::headless_frontend(),
        fixture.resources.clone(),
        security,
    );
    let (stop_http, stopped_http) = tokio::sync::oneshot::channel::<()>();
    let serve = tokio::spawn(async move {
        axum::serve(provider, app)
            .with_graceful_shutdown(async {
                let _ = stopped_http.await;
            })
            .await
    });

    let client = reqwest::Client::builder()
        .no_proxy()
        .build()
        .expect("the loopback compat client must not consult environment proxies");
    let body = serde_json::json!({
        "model": "custom/stream-fixture",
        "account_id": "stream-account",
        "messages": [{"role": "user", "content": "HELD_AFTER_DELTA"}],
    });
    let pending = {
        let client = client.clone();
        let origin = origin.clone();
        let token = fixture.token.clone();
        let body = body.clone();
        tokio::spawn(async move {
            client
                .post(format!("{origin}/v1/chat/completions"))
                .bearer_auth(token)
                .header("x-kanto-operation-id", "compat-held-original")
                .header("x-kanto-elapsed-seconds", "120")
                .json(&body)
                .send()
                .await
        })
    };

    fixture.wait_for_provider().await;

    let report = fixture
        .resources
        .handles
        .lifecycle
        .shutdown(SHUTDOWN_GRACE)
        .await;
    assert!(
        report.admission_quiesced,
        "admission must quiesce: {report:?}"
    );
    assert_eq!(
        report.unjoined, 0,
        "the held provider future drops: {report:?}"
    );
    assert_eq!(
        report.provider_tasks_aborted, 0,
        "the held compat request joins its original controlled transport: {report:?}"
    );

    tokio::time::timeout(
        std::time::Duration::from_secs(10),
        fixture.held_drops.recv(),
    )
    .await
    .expect("runtime stop must drop the held compat upstream body")
    .expect("the held body must report its drop");

    let response = tokio::time::timeout(std::time::Duration::from_secs(10), pending)
        .await
        .expect("the compat call must return once its owned future is cancelled")
        .expect("the compat task must not panic")
        .expect("the compat call must receive an HTTP response");
    assert_eq!(response.status(), reqwest::StatusCode::BAD_GATEWAY);
    drop(response);
    assert!(
        report.clean(),
        "confirmed local join does not complete unknown external work: {report:?}"
    );
    assert_unknown_operation(&fixture, "compat-held-original").await;
    assert_eq!(
        fixture.calls.lock().unwrap().len(),
        1,
        "the cancelled compat request must not be retried"
    );

    let rejected = client
        .post(format!("{origin}/v1/chat/completions"))
        .bearer_auth(&fixture.token)
        .header("x-kanto-operation-id", "compat-held-original")
        .header("x-kanto-elapsed-seconds", "120")
        .json(&body)
        .send()
        .await
        .expect("the post-stop compat call must still get a response");
    assert_eq!(
        rejected.status(),
        reqwest::StatusCode::BAD_REQUEST,
        "compat verifies the captured caller before dispatch; a stopped runtime refuses there"
    );
    let reason: Value = rejected.json().await.unwrap();
    assert_eq!(
        reason["error"],
        "provider caller is no longer authenticated"
    );
    assert_eq!(
        fixture.calls.lock().unwrap().len(),
        1,
        "a post-stop compat call must be refused before the provider"
    );

    // B is isolated on the same executor and still completes an owned
    // non-stream provider call through the same endpoint.
    assert!(!isolated.resources.handles.lifecycle.is_stopping());
    let mut request = isolated.request();
    request.messages = vec![ChatMessage::text(ChatRole::User, "JSON_OK")];
    let response = endpoint_scope(
        &isolated.resources,
        &isolated.principal,
        send_provider_chat(request, "isolated-send".into(), 120),
    )
    .await
    .expect("the isolated runtime must still admit and complete a provider call");
    assert_eq!(response.text, "complete answer");
    assert_eq!(isolated.calls.lock().unwrap().len(), 1);

    drop(client);
    drop(stop_http);
    tokio::time::timeout(SHUTDOWN_GRACE, serve)
        .await
        .expect("compat connections must close")
        .expect("the compat server task must not panic")
        .expect("the compat server must stop cleanly");
    fixture.cleanup().await;
    isolated.cleanup().await;
}
