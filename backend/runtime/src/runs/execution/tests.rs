//! Attempt execution tests: send-boundary atomicity, cleanup drain
//! and ownership, runtime stop, and the loopback pre-send cancellation fixture.
use super::capture::AttemptCapture;
use super::stream::ProviderStream;
use super::*;
use crate::accepted_fixture;
use crate::credentials::store::CredentialStore;
use crate::providers::inference::attempt::{AttemptCancelled, AttemptControl};
use crate::resources::OwnedWork;
use crate::storage::db::queries::runs as repo;
use crate::storage::db::test_support::Fixture;
use kanto_contracts::providers::wire::FinishReason;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

// Fixture databases are SQLite; the opaque pool accessor is the public one.
fn sqlite_pool(fixture: &Fixture) -> &sqlx::SqlitePool {
    fixture
        .database
        .sqlite_pool()
        .expect("fixture database uses SQLite")
}

fn answer(
    finish_reason: Option<FinishReason>,
    tool_calls: usize,
    ended: bool,
) -> anyhow::Result<()> {
    validate_completed_answer(&TurnPurpose::Answer, &finish_reason, tool_calls, ended)
}

#[test]
fn explicit_stop_and_announced_tool_calls_are_completions() {
    assert!(answer(Some(FinishReason::Stop), 0, true).is_ok());
    assert!(answer(Some(FinishReason::ToolCalls), 1, true).is_ok());
}

#[test]
fn length_content_filter_error_and_unknown_reasons_stay_incomplete() {
    for reason in [
        FinishReason::Length,
        FinishReason::ContentFilter,
        FinishReason::Error,
        FinishReason::Unknown,
    ] {
        let error = answer(Some(reason.clone()), 0, true).expect_err(&format!(
            "non-completion {reason:?} must not settle a final answer"
        ));
        assert!(
            error.to_string().contains("no completion was accepted"),
            "honest reason is recorded: {error}"
        );
    }
}

#[test]
fn announced_tool_calls_without_calls_stay_incomplete() {
    let error = answer(Some(FinishReason::ToolCalls), 0, true).unwrap_err();
    assert!(error.to_string().contains("delivered none"));
}

#[test]
fn absent_reason_stays_incomplete_even_with_a_terminal_frame() {
    assert!(answer(None, 0, true).is_err());
    assert!(answer(None, 0, false).is_err());
}

#[test]
fn compaction_keeps_its_own_stricter_check() {
    assert!(
        validate_completed_answer(&TurnPurpose::Compaction, &None, 0, false).is_ok(),
        "compaction.rs validates Stop before checkpointing"
    );
}

#[test]
fn cancellation_refuses_new_sends_and_keeps_the_sent_boundary_honest() {
    let control = AttemptControl::new();
    assert!(control.begin_send());
    assert!(control.send_started());
    control.cancel();
    assert!(control.is_cancelled());
    assert!(
        !control.begin_send(),
        "a cancelled attempt can never admit another local send"
    );
    assert!(
        control.send_started(),
        "a request admitted before cancellation stays possibly delivered"
    );
    assert!(control.ensure_active().is_err());

    let fresh = AttemptControl::new();
    fresh.cancel();
    assert!(!fresh.begin_send());
    assert!(
        !fresh.send_started(),
        "a refused request never claims it was sent"
    );
}

// Queued public reasoning must survive a cancelled attempt exactly once:
// the producer already parsed it, so dropping the receiver would lose
// text the provider actually sent. The drain uses the existing durable
// event log and reasoning materializer; queued tools, errors and protected
// native replay are never executed or exposed, and the owned producer task
// is joined before cleanup returns.
#[tokio::test]
async fn cancellation_drains_queued_public_reasoning_once_and_joins_the_producer() {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "stream-run", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let control = AttemptControl::new();
    let producer_control = Arc::clone(&control);
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let burst = "  \nПривет\té 😀\n";
    let finished = Arc::new(AtomicBool::new(false));
    let producer_finished = Arc::clone(&finished);
    let capture = Arc::new(AttemptCapture::new(
        true,
        None,
        crate::resources::RuntimeLifecycle::new_shared(),
        None,
    ));
    let producer_capture = Arc::clone(&capture);
    let producer_database = fixture.database.clone();
    let task = context
        .handles
        .lifecycle
        .spawn(
            OwnedWork::ProviderStream,
            Some("stream-run".into()),
            async move {
                producer_capture
                    .publish(
                        &producer_database,
                        "stream-run",
                        ChatStreamEvent::ThinkingDelta {
                            text: burst.into(),
                        },
                        &tx,
                    )
                    .await.unwrap();
                producer_capture
                    .publish(
                        &producer_database,
                        "stream-run",
                        ChatStreamEvent::ToolCallStart {
                            id: "call-1".into(),
                            name: "noop".into(),
                        },
                        &tx,
                    )
                    .await.unwrap();
                producer_capture
                    .publish(
                        &producer_database,
                        "stream-run",
                        ChatStreamEvent::ToolCall {
                            call: kanto_contracts::providers::wire::ToolCall {
                                id: "call-1".into(),
                                name: "noop".into(),
                                arguments: serde_json::json!({"secret": "not-public"}),
                            },
                        },
                        &tx,
                    )
                    .await.unwrap();
                producer_capture
                    .publish(
                        &producer_database,
                        "stream-run",
                        ChatStreamEvent::NativeReplay {
                            protocol:
                                kanto_contracts::providers::catalog::ModelProtocol::OpenAiCompatible,
                            items: vec![serde_json::json!({"protected": "replay"})],
                        },
                        &tx,
                    )
                    .await.unwrap();
                producer_capture
                    .publish(
                        &producer_database,
                        "stream-run",
                        ChatStreamEvent::Delta {
                            text: "answer".into(),
                        },
                        &tx,
                    )
                    .await.unwrap();
                producer_control.cancelled().await;
                producer_finished.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .expect("the fixture lifecycle must admit the producer");
    let mut stream = ProviderStream {
        rx,
        task: Some(task),
        control,
        _capture: capture,
    };
    let mut thinking = String::new();
    stream
        .quiesce(&TurnPurpose::Answer, &mut thinking)
        .await
        .expect("the queued reasoning must drain cleanly");
    assert_eq!(thinking, burst, "the exact queued burst survives cleanup");
    assert!(
        finished.load(Ordering::SeqCst),
        "quiesce must join the owned producer before returning"
    );
    assert_eq!(context.handles.lifecycle.outstanding(), 0);
    let events: Vec<(String, String)> = sqlx::query_as(
        "select json_extract(event_json,'$.type'), event_json from agent_run_events where run_id='stream-run' order by sequence",
    )
    .fetch_all(sqlite_pool(&fixture))
    .await
    .unwrap();
    let thinking_events: Vec<&(String, String)> = events
        .iter()
        .filter(|(kind, _)| kind == "thinking_delta")
        .collect();
    assert_eq!(thinking_events.len(), 1);
    // Event JSON escapes newlines and tabs, so compare the decoded payload
    // rather than a raw substring of the serialized event.
    let thinking_text = thinking_events
        .iter()
        .map(|(_, raw)| {
            serde_json::from_str::<serde_json::Value>(raw.as_str()).unwrap()["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect::<String>();
    assert_eq!(
        thinking_text, burst,
        "the durable event keeps the exact received text"
    );
    assert!(events.iter().any(|(kind, _)| kind == "assistant_delta"));
    assert!(!events
        .iter()
        .any(|(kind, _)| kind == "tool_started" || kind == "tool_arguments_delta"));
    assert!(
        !events.iter().any(|(_, raw)| raw.contains("protected")
            || raw.contains("not-public")
            || raw.contains("native_replay")),
        "protected replay and unexecuted tools never become public events: {events:?}"
    );
    // The existing owner writes the transcript row and its receipt; this is
    // not a second event store.
    persist_partial_reasoning(&context, "stream-run", &TurnPurpose::Answer).await;
    let rows: Vec<(String, String)> =
        sqlx::query_as("select role, content from messages where chat_id=1 order by id")
            .fetch_all(sqlite_pool(&fixture))
            .await
            .unwrap();
    let thinking_rows: Vec<&(String, String)> =
        rows.iter().filter(|(role, _)| role == "thinking").collect();
    assert_eq!(
        thinking_rows.len(),
        1,
        "one row for the exact received prefix: {rows:?}"
    );
    assert_eq!(thinking_rows[0].1, burst);
    assert!(
        rows.iter().all(|(role, _)| role != "assistant"),
        "no answer row is manufactured: {rows:?}"
    );
    let pending = crate::storage::db::queries::runs::reasoning::materialize_pending_reasoning(
        &fixture.database,
        "stream-run",
    )
    .await
    .unwrap();
    assert!(!pending, "the receipt closed the segment exactly once");
}

// A normally completed producer is still joined, and its queued public
// events are handled exactly once without a cancellation trigger.
#[tokio::test]
async fn quiesce_after_a_completed_stream_joins_and_keeps_events_once() {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "done-run", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let control = AttemptControl::new();
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let burst = "é世界";
    let finished = Arc::new(AtomicBool::new(false));
    let producer_finished = Arc::clone(&finished);
    let capture = Arc::new(AttemptCapture::new(
        true,
        None,
        crate::resources::RuntimeLifecycle::new_shared(),
        None,
    ));
    let producer_capture = Arc::clone(&capture);
    let producer_database = fixture.database.clone();
    let task = context
        .handles
        .lifecycle
        .spawn(
            OwnedWork::ProviderStream,
            Some("done-run".into()),
            async move {
                producer_capture
                    .publish(
                        &producer_database,
                        "done-run",
                        ChatStreamEvent::ThinkingDelta { text: burst.into() },
                        &tx,
                    )
                    .await
                    .unwrap();
                producer_capture
                    .publish(&producer_database, "done-run", ChatStreamEvent::Done, &tx)
                    .await
                    .unwrap();
                producer_finished.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .expect("the fixture lifecycle must admit the producer");
    let mut stream = ProviderStream {
        rx,
        task: Some(task),
        control,
        _capture: capture,
    };
    let mut thinking = String::new();
    stream
        .quiesce(&TurnPurpose::Answer, &mut thinking)
        .await
        .expect("a completed stream must still join cleanly");
    assert_eq!(thinking, burst);
    assert!(finished.load(Ordering::SeqCst));
    assert_eq!(context.handles.lifecycle.outstanding(), 0);
    persist_partial_reasoning(&context, "done-run", &TurnPurpose::Answer).await;
    let rows: Vec<String> = sqlx::query_scalar(
        "select content from messages where chat_id=1 and role='thinking' order by id",
    )
    .fetch_all(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(rows, vec![burst.to_owned()]);
}

// The unwind/abort path: dropping the attempt's stream (as a parent
// future abort does) cancels the send boundary synchronously, so the
// producer cannot start a request when it is released.
#[tokio::test]
async fn dropping_the_attempt_stream_cancels_the_send_boundary() {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "drop-run", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let control = AttemptControl::new();
    let probe = Arc::clone(&control);
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let producer_control = Arc::clone(&control);
    let finished = Arc::new(AtomicBool::new(false));
    let producer_finished = Arc::clone(&finished);
    let task = context
        .handles
        .lifecycle
        .spawn(
            OwnedWork::ProviderStream,
            Some("drop-run".into()),
            async move {
                let _ = tx;
                producer_control.cancelled().await;
                producer_finished.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .expect("the fixture lifecycle must admit the producer");
    let mut stream = ProviderStream {
        rx,
        task: Some(task),
        control,
        _capture: Arc::new(AttemptCapture::new(
            false,
            None,
            crate::resources::RuntimeLifecycle::new_shared(),
            None,
        )),
    };
    let task = stream
        .task
        .take()
        .expect("the fixture stream owns its producer");
    drop(stream);
    assert!(
        probe.is_cancelled(),
        "dropping the stream cancels new sends synchronously"
    );
    task.await
        .expect("the producer must stop once the boundary is cancelled")
        .unwrap();
    assert!(finished.load(Ordering::SeqCst));
    assert_eq!(context.handles.lifecycle.outstanding(), 0);
}

#[tokio::test]
async fn a_stopped_runtime_refuses_to_spawn_a_provider_stream() {
    let fixture = Fixture::sqlite().await;
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    context.handles.lifecycle.request_stop();
    let request = fixture_request();
    let failure = provider_stream(
        &context,
        request,
        "owner",
        None,
        "stream-run",
        Some(1),
        None,
    )
    .err()
    .expect("a stopped runtime must refuse to start a provider stream");
    assert!(failure
        .downcast_ref::<crate::runs::cancellation::RuntimeStopping>()
        .is_some());
    assert_eq!(context.handles.lifecycle.outstanding(), 0);
}

// Minimal owned HTTP wire fixture: one models response, request counters,
// and no inference body. It proves a cancelled attempt never opens the
// provider request at all.
async fn serve_loopback(
    listener: tokio::net::TcpListener,
    requests: Arc<AtomicUsize>,
    posts: Arc<AtomicUsize>,
) {
    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 2048];
        loop {
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
            if buffer.windows(4).any(|window| window == b"\r\n\r\n") || buffer.len() > 64 * 1024 {
                break;
            }
        }
        requests.fetch_add(1, Ordering::SeqCst);
        let head = String::from_utf8_lossy(&buffer);
        if head.starts_with("POST") {
            posts.fetch_add(1, Ordering::SeqCst);
        }
        let body = r#"{"data":[{"id":"fixture-model","display_name":"Fixture","limit":{"context":100000,"output":1000},"modalities":{"input":["text"],"output":["text"]},"reasoning":false}]}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    }
}

// A real loopback wire fixture holds the account's existing operation lock,
// cancels the waiting attempt, and proves that no provider request (and no later
// connection) ever starts; the producer future itself is the settled
// attempt task, so no detached work survives.
#[tokio::test]
async fn a_cancelled_attempt_never_starts_the_provider_request() {
    use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;

    let fixture = Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    crate::storage::db::queries::providers::create_provider_tables(&fixture.database)
        .await
        .unwrap();
    crate::storage::db::queries::providers::migrate_adapter_data(&fixture.database)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let posts = Arc::new(AtomicUsize::new(0));
    let server = tokio::spawn(serve_loopback(
        listener,
        Arc::clone(&requests),
        Arc::clone(&posts),
    ));
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller) = owned_provider_fixture(&fixture, &credential_store).await;
    crate::providers::accounts::service::connect_account(
        &fixture.database,
        &resources.credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "stream-account-connect".into(),
            expected_revision: None,
            id: "stream-account".into(),
            provider_id: "custom".into(),
            label: "Stream fixture".into(),
            credential: serde_json::json!({
                "api_key": "fixture-only",
                "models_url": format!("{origin}/models"),
                "inference_url": format!("{origin}/chat/completions"),
                "protocol": "openai_compatible",
            })
            .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "the fixture discovers models once before the attempt"
    );
    let sessions = resources.store.provider_sessions.clone();
    crate::storage::db::migrations::named_secrets::migrate(&fixture.database)
        .await
        .unwrap();
    let operation = resources.store.provider_operations.clone();
    let credentials = resources.credentials.clone();
    let control = AttemptControl::new();
    let (tx, _rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let request = ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "custom".into(),
        model_id: "fixture-model".into(),
        account_id: Some("stream-account".into()),
        api_key: String::new(),
        messages: vec![ChatMessage::text(
            kanto_contracts::providers::wire::ChatRole::User,
            "Say hello.",
        )],
        thinking_variant: None,
        speed_variant: None,
        tools: Vec::new(),
        tool_choice: Default::default(),
    };
    let (accepted, _admission) = crate::providers::inference::admission::accept(
        &resources,
        &caller,
        crate::providers::inference::admission::IntentBounds::new("cancel-before-send", 120)
            .unwrap(),
        &request,
    )
    .await
    .unwrap();
    let preparation = operation.clone().lock_owned().await;
    let mut attempt = tokio::spawn({
        let database = fixture.database.clone();
        let control = Arc::clone(&control);
        async move {
            crate::providers::inference::client::stream_chat_attempt(
                &database,
                &credentials,
                &sessions,
                &operation,
                request,
                "owner",
                None,
                &control,
                tx,
                Arc::new(accepted),
                None,
            )
            .await
        }
    });
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut attempt)
            .await
            .is_err(),
        "the account operation lock must block preparation"
    );
    control.cancel();
    let outcome = tokio::time::timeout(std::time::Duration::from_secs(10), attempt)
        .await
        .expect("a cancelled pre-send attempt must settle promptly")
        .expect("the producer task must not panic");
    let error = outcome.expect_err("a cancelled attempt must fail before the send");
    assert!(
        error.downcast_ref::<AttemptCancelled>().is_some(),
        "typed cancellation: {error:#}"
    );
    drop(preparation);
    assert_eq!(
        posts.load(Ordering::SeqCst),
        0,
        "no provider request may start after cancellation"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        1,
        "no later connection may reach the loopback provider"
    );
    server.abort();
}

// Streaming loopback fixture: one models response, then a provider POST whose
// SSE body delivers the exact reasoning plus a tool frame and stays open until
// the fixture is dropped. This keeps a real provider attempt pending while the
// test aborts its consumer; the reasoning frame is received before the abort.
#[path = "../admission/delegated_connectors/tests/positive_fixture.rs"]
mod exact_instructions;

async fn serve_streaming_provider(
    listener: tokio::net::TcpListener,
    requests: Arc<AtomicUsize>,
    posts: Arc<AtomicUsize>,
    reasoning: &'static str,
    hold_open: Arc<tokio::sync::Notify>,
) {
    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut buffer = Vec::new();
        let mut chunk = [0u8; 2048];
        loop {
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(read) => buffer.extend_from_slice(&chunk[..read]),
            }
            if buffer.windows(4).any(|window| window == b"\r\n\r\n") || buffer.len() > 64 * 1024 {
                break;
            }
        }
        requests.fetch_add(1, Ordering::SeqCst);
        let head = String::from_utf8_lossy(&buffer);
        if !head.starts_with("POST") {
            // This peer emits real tool-call frames below; discovery now
            // states that support without changing its original ceilings.
            let body =
                serde_json::json!({"data":[exact_instructions::descriptor("fixture-model")]})
                    .to_string();
            let response = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
            continue;
        }
        posts.fetch_add(1, Ordering::SeqCst);
        let reasoning = serde_json::json!({
            "choices": [{"index": 0, "delta": {"reasoning_content": reasoning}, "finish_reason": null}]
        });
        let tool = serde_json::json!({
            "choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0, "id": "abort-tool", "type": "function", "function": {"name": "noop", "arguments": "{\"secret\":\"not-public\"}"}}]}, "finish_reason": null}]
        });
        let stream = format!("data: {reasoning}\n\ndata: {tool}\n\n");
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncache-control: no-cache\r\nconnection: close\r\n\r\n{stream}"
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.flush().await;
        hold_open.notified().await;
        let _ = socket.shutdown().await;
    }
}

// A real consumer abort must not drop already-received public reasoning or
// release the physical run owner before provider cleanup ends. The attempt
// cleanup keeps the file lock, makes the received delta durable, materializes
// it once under the existing receipt boundary, and only then releases. Real
// recovery afterwards settles the interrupted run without replay or a second
// provider request.
#[tokio::test]
async fn an_aborted_consumer_keeps_the_owner_and_captures_reasoning_once() {
    use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;

    const DELTA: &str = " \nПривет\té 😀\n";
    let fixture = Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    crate::storage::db::queries::providers::create_provider_tables(&fixture.database)
        .await
        .unwrap();
    crate::storage::db::queries::providers::migrate_adapter_data(&fixture.database)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let posts = Arc::new(AtomicUsize::new(0));
    let hold_open = Arc::new(tokio::sync::Notify::new());
    let server = tokio::spawn(serve_streaming_provider(
        listener,
        Arc::clone(&requests),
        Arc::clone(&posts),
        DELTA,
        Arc::clone(&hold_open),
    ));
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller) = owned_provider_fixture(&fixture, &credential_store).await;
    crate::providers::accounts::service::connect_account(
        &fixture.database,
        &resources.credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "abort-account-connect".into(),
            expected_revision: None,
            id: "abort-account".into(),
            provider_id: "custom".into(),
            label: "Abort fixture".into(),
            credential: serde_json::json!({
                "api_key": "fixture-only",
                "models_url": format!("{origin}/models"),
                "inference_url": format!("{origin}/chat/completions"),
                "protocol": "openai_compatible",
            })
            .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    assert_eq!(requests.load(Ordering::SeqCst), 1);

    accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
    let context = accepted_fixture::context(&resources, &caller);
    let intent=serde_json::from_value(serde_json::json!({"chat_id":1,"prompt":"abort fixture",
        "access_scope":"read_only","preferred_provider_id":"custom","preferred_model_id":"fixture-model","preferred_account_id":"abort-account"})).unwrap();
    let admitted = accepted_fixture::queue(&resources, &caller, intent, "abort-run").await;
    assert!(
        crate::runs::lifecycle::mark_running(&fixture.database, "abort-run")
            .await
            .unwrap()
    );
    let owner = crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "abort-run")
        .unwrap()
        .expect("the fixture owns the run before the attempt");
    let context = context.with_run_owner(Some(owner));
    let request = ChatRequest {
        operation_output_budget: None,
        cache_key: Some("fixture".into()),
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "custom".into(),
        model_id: "fixture-model".into(),
        account_id: Some("abort-account".into()),
        api_key: String::new(),
        messages: vec![ChatMessage::text(
            kanto_contracts::providers::wire::ChatRole::User,
            "Abort fixture.",
        )],
        thinking_variant: None,
        speed_variant: None,
        tools: Vec::new(),
        tool_choice: Default::default(),
    };
    // The pump is still the original cleanup owner. Attach the exact logical
    // operation receipt/debit and frozen native scope that normal execution uses.
    let runtime = crate::runs::coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("fixture-model"),
        Some("abort-account"),
    )
    .await
    .unwrap()
    .pop()
    .unwrap();
    let operation = stream::operation::LogicalOperation::load(
        &context,
        &runtime,
        "fixture-model",
        "abort-account",
        "abort-run",
        &request.messages,
        &request.tools,
        None,
        TurnPurpose::Answer,
    )
    .await
    .unwrap();
    let (_, receipt) = operation.reserve(&context, "abort-run").await.unwrap();
    crate::tasks::limits::reserve_model(context.database, "abort-run")
        .await
        .unwrap();
    let installation = crate::hooks::HookInstallation {
        events: crate::hooks::NATIVE_EVENTS.to_vec(),
        ..Default::default()
    };
    let hooks = crate::hooks::native::load(&resources, &admitted, "abort-run", &installation)
        .await
        .unwrap();
    context
        .remember_hook_attempt(&admitted, "abort-run", hooks)
        .unwrap();
    let stream = provider_stream(
        &context,
        request,
        "owner",
        admitted.catalog_revision,
        "abort-run",
        Some(1),
        Some(receipt),
    )
    .unwrap();
    // The cleanup task's clone is now the only physical owner holder, exactly
    // like an aborted execution claim that already dropped its own handle.
    let context = context.with_run_owner(None);
    let consumer = tokio::spawn(async move {
        let _stream = stream;
        std::future::pending::<()>().await;
    });

    // Deterministic barrier: the received reasoning is already durable and was
    // forwarded to the consumer that will be aborted before it reads.
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        let delta_events: i64 = sqlx::query_scalar(
            "select count(*) from agent_run_events where run_id='abort-run' and json_extract(event_json,'$.type')='thinking_delta'",
        )
        .fetch_one(sqlite_pool(&fixture))
        .await
        .unwrap();
        if delta_events == 1 {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the received reasoning never became durable"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    assert_eq!(requests.load(Ordering::SeqCst), 2);

    // The run must stay active, the physical owner must stay held, and no
    // transcript row may be committed before cleanup finishes.
    assert_eq!(
        crate::runs::lifecycle::status(&fixture.database, "abort-run")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Running)
    );
    assert!(
        crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "abort-run")
            .unwrap()
            .is_none(),
        "cleanup must still hold the physical run owner"
    );
    // Real recovery cannot settle underneath the live cleanup.
    crate::runs::coordinator::ensure_run_started(&context, "abort-run")
        .await
        .unwrap();
    assert_eq!(
        crate::runs::lifecycle::status(&fixture.database, "abort-run")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Running),
        "a live owner must keep settlement authority"
    );
    let rows_before: Vec<String> = sqlx::query_scalar(
        "select content from messages where chat_id=1 and role='thinking' order by id",
    )
    .fetch_all(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert!(
        rows_before.is_empty(),
        "no transcript row may exist before cleanup finishes: {rows_before:?}"
    );

    consumer.abort();
    let join = consumer
        .await
        .expect_err("the aborted consumer must JoinError");
    assert!(join.is_cancelled());
    let release_deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    let released = loop {
        if let Some(owner) =
            crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "abort-run").unwrap()
        {
            break owner;
        }
        assert!(
            tokio::time::Instant::now() < release_deadline,
            "provider cleanup never released the run owner"
        );
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    };
    // The owner is released only after materialization; the exact received text
    // is one row with one receipt.
    let rows: Vec<String> = sqlx::query_scalar(
        "select content from messages where chat_id=1 and role='thinking' order by id",
    )
    .fetch_all(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(rows, vec![DELTA.to_owned()]);
    let receipts: i64 = sqlx::query_scalar(
        "select count(*) from agent_run_events where run_id='abort-run' and json_extract(event_json,'$.type')='thinking_completed'",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(receipts, 1, "cleanup closes the segment exactly once");
    drop(released);

    // Real recovery settles the interrupted run exactly once, without replay.
    crate::runs::coordinator::ensure_run_started(&context, "abort-run")
        .await
        .unwrap();
    assert_eq!(
        crate::runs::lifecycle::status(&fixture.database, "abort-run")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Interrupted)
    );
    let rows: Vec<String> = sqlx::query_scalar(
        "select content from messages where chat_id=1 and role='thinking' order by id",
    )
    .fetch_all(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(rows, vec![DELTA.to_owned()], "recovery must not duplicate");
    let tool_effects: i64 = sqlx::query_scalar(
        "select count(*) from agent_run_events where run_id='abort-run' and json_extract(event_json,'$.type') in ('tool_started','tool_arguments_delta','native_replay')",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(
        tool_effects, 0,
        "protected replay and tools never become public"
    );
    let tool_rows: i64 =
        sqlx::query_scalar("select count(*) from messages where chat_id=1 and role='tool'")
            .fetch_one(sqlite_pool(&fixture))
            .await
            .unwrap();
    assert_eq!(tool_rows, 0);
    assert_eq!(
        posts.load(Ordering::SeqCst),
        1,
        "the aborted attempt must not send a later provider request"
    );
    assert_eq!(
        requests.load(Ordering::SeqCst),
        2,
        "no later connection may reach the loopback provider"
    );
    hold_open.notify_waiters();
    server.abort();
}

// Loopback provider for a summarizing request: models on GET, and on POST the
// exact `reasoning`, then `summary`, then a normal stop. The whole request is
// read before answering, so closing the socket never resets the response.
async fn serve_summary_provider(
    listener: tokio::net::TcpListener,
    reasoning: &'static str,
    summary: &'static str,
    finish_reason: &'static str,
    mut rejections: usize,
    input_limit: Option<u64>,
) {
    loop {
        let Ok((mut socket, _)) = listener.accept().await else {
            return;
        };
        let mut request = Vec::new();
        let mut chunk = [0u8; 4096];
        let head_end = loop {
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => break None,
                Ok(read) => request.extend_from_slice(&chunk[..read]),
            }
            if let Some(end) = request.windows(4).position(|window| window == b"\r\n\r\n") {
                break Some(end + 4);
            }
        };
        let Some(head_end) = head_end else { continue };
        let head = String::from_utf8_lossy(&request[..head_end]).into_owned();
        let length = head
            .lines()
            .find_map(|line| {
                line.split_once(':')
                    .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                    .and_then(|(_, value)| value.trim().parse::<usize>().ok())
            })
            .unwrap_or(0);
        while request.len() < head_end + length {
            match socket.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(read) => request.extend_from_slice(&chunk[..read]),
            }
        }
        if head.starts_with("POST") && rejections > 0 {
            rejections -= 1;
            let body =
                r#"{"error":{"code":"context_length_exceeded","message":"prompt is too long"}}"#;
            let response = format!("HTTP/1.1 400 Bad Request\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = socket.write_all(response.as_bytes()).await;
            let _ = socket.shutdown().await;
            continue;
        }
        let (kind, body) = if head.starts_with("POST") {
            let frames = [
                serde_json::json!({"choices": [{"index": 0, "delta": {"reasoning_content": reasoning}, "finish_reason": null}]}),
                serde_json::json!({"choices": [{"index": 0, "delta": {"content": summary}, "finish_reason": null}]}),
                serde_json::json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish_reason}]}),
            ];
            let stream: String = frames
                .iter()
                .map(|frame| format!("data: {frame}\n\n"))
                .collect();
            ("text/event-stream", format!("{stream}data: [DONE]\n\n"))
        } else {
            let mut descriptor = exact_instructions::descriptor("fixture-model");
            if let Some(limit) = input_limit {
                descriptor["max_input_tokens"] = limit.into();
            }
            let catalog = serde_json::json!({"data": [descriptor]});
            ("application/json", catalog.to_string())
        };
        let response = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = socket.write_all(response.as_bytes()).await;
        let _ = socket.shutdown().await;
    }
}

// A running chat run (`compact-run` in chat 1) on a connected account whose
// provider is the summary loopback above, ready for `compaction::compact`.
async fn compaction_run(
    fixture: &Fixture,
    credential_store: &CredentialStore,
    reasoning: &'static str,
    summary: &'static str,
    finish_reason: &'static str,
    rejections: usize,
    input_limit: Option<u64>,
) -> (
    crate::resources::RuntimeResources,
    crate::identity::caller::AuthenticatedCaller,
    crate::runs::context::AdmittedRunRequest,
) {
    use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;

    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    crate::storage::db::queries::providers::create_provider_tables(&fixture.database)
        .await
        .unwrap();
    crate::storage::db::queries::providers::migrate_adapter_data(&fixture.database)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    // Dropped with the test runtime; the single summarizing request is all it serves.
    tokio::spawn(serve_summary_provider(
        listener,
        reasoning,
        summary,
        finish_reason,
        rejections,
        input_limit,
    ));
    let (resources, caller) = owned_provider_fixture(fixture, credential_store).await;
    crate::providers::accounts::service::connect_account(
        &fixture.database,
        &resources.credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "compact-account-connect".into(),
            expected_revision: None,
            id: "compact-account".into(),
            provider_id: "custom".into(),
            label: "Compaction fixture".into(),
            credential: serde_json::json!({
                "api_key": "fixture-only",
                "models_url": format!("{origin}/models"),
                "inference_url": format!("{origin}/chat/completions"),
                "protocol": "openai_compatible",
            })
            .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
    let intent = serde_json::from_value(serde_json::json!({"chat_id":1,"prompt":"compact fixture",
        "access_scope":"read_only","preferred_provider_id":"custom","preferred_model_id":"fixture-model","preferred_account_id":"compact-account"})).unwrap();
    let admitted = accepted_fixture::queue(&resources, &caller, intent, "compact-run").await;
    assert!(
        crate::runs::lifecycle::mark_running(&fixture.database, "compact-run")
            .await
            .unwrap()
    );
    (resources, caller, admitted)
}

#[tokio::test]
async fn provider_attempt_exhaustion_records_task_limit_and_cancels_root() {
    let fixture = Fixture::sqlite().await;
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller, admitted) =
        compaction_run(&fixture, &credential_store, "", "Summary", "stop", 0, None).await;
    let db = &fixture.database;
    crate::storage::db::test_support::seed_task(db, 71, "Bounded task").await;
    crate::storage::db::test_support::attach_task_execution(
        db,
        71,
        "bounded-model",
        "compact-run",
        1,
    )
    .await;
    sqlx::query("delete from accepted_settings_chat_effect_budgets where run_id='compact-run'")
        .execute(sqlite_pool(&fixture))
        .await
        .unwrap();
    let limits = kanto_contracts::tasks::TaskLimits {
        model_attempts: 1,
        tool_calls: 1,
        parallel_workers: 1,
        elapsed_seconds: 60,
    };
    sqlx::query("update task_executions set limits_json=$1 where task_id=71")
        .bind(serde_json::to_string(&limits).unwrap())
        .execute(sqlite_pool(&fixture))
        .await
        .unwrap();
    let context = accepted_fixture::context(&resources, &caller);
    let runtime = crate::runs::coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("fixture-model"),
        Some("compact-account"),
    )
    .await
    .unwrap()
    .pop()
    .unwrap();
    let (messages, _) = crate::runs::context::transcript(
        db,
        &context.data_dir,
        &context.handles.blobs,
        &admitted,
        "Fixture context".into(),
    )
    .await
    .unwrap();
    crate::runs::compaction::compact(&context, &admitted, &runtime, &[], &messages, "compact-run")
        .await
        .unwrap();
    assert!(crate::runs::compaction::compact(
        &context,
        &admitted,
        &runtime,
        &[],
        &messages,
        "compact-run"
    )
    .await
    .is_err());
    let status = crate::tasks::inspect(db, caller.principal(), 71)
        .await
        .unwrap();
    assert_eq!(
        status.limit_reason.as_deref(),
        Some("Model-attempt limit reached")
    );
    assert_eq!(
        crate::runs::lifecycle::status(db, "compact-run")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Cancelling)
    );
    let used: i64 = sqlx::query_scalar("select model_used from task_executions where task_id=71")
        .fetch_one(sqlite_pool(&fixture))
        .await
        .unwrap();
    assert_eq!(used, 1);
}

#[tokio::test]
async fn rejected_compaction_keeps_received_reasoning_in_inspection() {
    const REASONING: &str = "Сначала 原文 é 😀\r\n";
    let fixture = Fixture::sqlite().await;
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller, admitted) = compaction_run(
        &fixture,
        &credential_store,
        REASONING,
        "Incomplete summary",
        "length",
        0,
        None,
    )
    .await;
    let context = accepted_fixture::context(&resources, &caller);
    let runtime = crate::runs::coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("fixture-model"),
        Some("compact-account"),
    )
    .await
    .unwrap()
    .pop()
    .unwrap();
    let (messages, _) = crate::runs::context::transcript(
        context.database,
        &context.data_dir,
        &context.handles.blobs,
        &admitted,
        "Fixture context".into(),
    )
    .await
    .unwrap();
    assert!(crate::runs::compaction::compact(
        &context,
        &admitted,
        &runtime,
        &[],
        &messages,
        "compact-run"
    )
    .await
    .unwrap_err()
    .to_string()
    .contains("did not finish"));
    let captures: Vec<String> = sqlx::query_scalar("select content from messages where chat_id=1 and role='runtime_injection' and tool_title='Compaction reasoning' order by id")
        .fetch_all(sqlite_pool(&fixture)).await.unwrap();
    assert_eq!(captures.concat(), REASONING);
    assert!(thinking_rows(&fixture, 1).await.is_empty());
    let checkpoints: i64 =
        sqlx::query_scalar("select count(*) from messages where role='runtime_compaction'")
            .fetch_one(sqlite_pool(&fixture))
            .await
            .unwrap();
    assert_eq!(checkpoints, 0);
    let (rebuilt, _) = crate::runs::context::transcript(
        context.database,
        &context.data_dir,
        &context.handles.blobs,
        &admitted,
        "Fixture context".into(),
    )
    .await
    .unwrap();
    assert!(!rebuilt
        .iter()
        .any(|message| message.content.contains(REASONING)));
}

// Reasoning the provider returns while summarizing is a received fact. A
// completed compaction keeps it beside the checkpoint, readable through the
// marker's paged inspection, and nowhere in the conversation flow, the model
// checkpoint payload or any rebuilt model transcript.
#[tokio::test]
async fn compaction_reasoning_is_kept_on_the_marker_not_in_the_conversation_or_model_context() {
    const REASONING: &str = " \nСначала сводка\té 😀\n";
    const SUMMARY: &str = "Goal: finish the fixture task.";
    let fixture = Fixture::sqlite().await;
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller, admitted) = compaction_run(
        &fixture,
        &credential_store,
        REASONING,
        SUMMARY,
        "stop",
        0,
        None,
    )
    .await;
    let context = accepted_fixture::context(&resources, &caller);
    let runtime = crate::runs::coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("fixture-model"),
        Some("compact-account"),
    )
    .await
    .unwrap()
    .pop()
    .unwrap();
    // The run's own transcript seeds the instruction baseline a checkpoint needs.
    let (messages, _) = crate::runs::context::transcript(
        context.database,
        &context.data_dir,
        &context.handles.blobs,
        &admitted,
        "Fixture context".into(),
    )
    .await
    .unwrap();

    let next = crate::runs::compaction::compact(
        &context,
        &admitted,
        &runtime,
        &[],
        &messages,
        "compact-run",
    )
    .await
    .expect("the summarizing request completes");

    // The marker's paged inspection reads the full reasoning and bounded preview.
    let marker: i64 = sqlx::query_scalar(
        "select id from messages where chat_id=1 and role='runtime_injection' and tool_title='Compaction · Harness'",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    let mut shown = String::new();
    loop {
        let page = crate::conversations::inspection::page(
            &fixture.database,
            &kanto_contracts::inspection::InspectionRequest {
                chat_id: 1,
                message_id: Some(marker),
                offset: shown.chars().count() as u32,
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let record = &page.injections[0];
        assert!(!record.text.is_empty(), "paging made no progress");
        shown.push_str(&record.text);
        if shown.chars().count() as u64 >= record.total_chars {
            break;
        }
    }
    let (reasoning, preview) = shown.split_once("\n\n").unwrap();
    let display: serde_json::Value = serde_json::from_str(reasoning).unwrap();
    assert_eq!(display["thinking"], REASONING);
    let preview: serde_json::Value = serde_json::from_str(preview).unwrap();
    assert!(preview.get("thinking").is_none());
    assert!(
        shown.contains(SUMMARY),
        "the continuation itself is still displayed"
    );

    // Not a conversation segment: no reasoning row, event or receipt.
    assert!(thinking_rows(&fixture, 1).await.is_empty());
    assert_eq!(durable_thinking_text(&fixture, "compact-run").await, "");
    assert_eq!(thinking_receipts(&fixture, "compact-run").await, 0);

    // Never model context: not in the checkpoint, not in a rebuilt transcript.
    assert!(!next
        .iter()
        .any(|message| message.content.contains(REASONING)));
    let checkpoint: String = sqlx::query_scalar(
        "select provider_payload_json from messages where chat_id=1 and role='runtime_compaction'",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert!(!checkpoint.contains("Сначала сводка"));
    let (rebuilt, _) = crate::runs::context::transcript(
        context.database,
        &context.data_dir,
        &context.handles.blobs,
        &admitted,
        "Fixture context".into(),
    )
    .await
    .unwrap();
    assert_eq!(rebuilt, next, "reload rebuilds the checkpoint without it");
}

// A panicking provider cleanup surfaces a real JoinError instead of claiming a
// clean stop; the received public text is still kept for materialization.
#[tokio::test]
async fn a_panicking_provider_task_reports_a_join_error() {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "panic-run", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let control = AttemptControl::new();
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let task = context
        .handles
        .lifecycle
        .spawn(
            OwnedWork::ProviderStream,
            Some("panic-run".into()),
            async move {
                let _ = tx
                    .send(ChatStreamEvent::ThinkingDelta {
                        text: "received-before-panic".into(),
                    })
                    .await;
                panic!("fixture provider cleanup panic");
            },
        )
        .expect("the fixture lifecycle must admit the producer");
    let mut stream = ProviderStream {
        rx,
        task: Some(task),
        control,
        _capture: Arc::new(AttemptCapture::new(
            true,
            None,
            crate::resources::RuntimeLifecycle::new_shared(),
            None,
        )),
    };
    let mut thinking = String::new();
    let error = stream
        .quiesce(&TurnPurpose::Answer, &mut thinking)
        .await
        .expect_err("a panicking provider task must fail cleanup");
    assert!(
        format!("{error:#}").contains("did not stop cleanly"),
        "the join error is reported honestly: {error:#}"
    );
    assert_eq!(
        thinking, "received-before-panic",
        "received text stays available for materialization"
    );
}

// Cleanup waits a bounded time. A provider task that does not stop is reported
// as unclean but never aborted: the runtime still owns it, so a credential
// rotation it is persisting is not cut off.
#[tokio::test]
async fn cleanup_stops_waiting_for_a_provider_task_that_does_not_stop() {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "stuck-run", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let control = AttemptControl::new();
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let release = Arc::new(tokio::sync::Notify::new());
    let parked = Arc::clone(&release);
    let finished = Arc::new(AtomicBool::new(false));
    let producer_finished = Arc::clone(&finished);
    let task = context
        .handles
        .lifecycle
        .spawn(
            OwnedWork::ProviderStream,
            Some("stuck-run".into()),
            async move {
                // Holding the sender keeps the consumer's queue open, like a
                // pump that has not stopped yet.
                let _tx = tx;
                parked.notified().await;
                producer_finished.store(true, Ordering::SeqCst);
                Ok(())
            },
        )
        .expect("the fixture lifecycle must admit the producer");
    let mut stream = ProviderStream {
        rx,
        task: Some(task),
        control,
        _capture: Arc::new(AttemptCapture::new(
            true,
            None,
            crate::resources::RuntimeLifecycle::new_shared(),
            None,
        )),
    };
    let mut thinking = String::new();
    let error = stream
        .quiesce_within(
            std::time::Duration::from_millis(100),
            &TurnPurpose::Answer,
            &mut thinking,
        )
        .await
        .expect_err("a task that does not stop must fail cleanup");
    assert!(
        error.to_string().contains("did not stop within"),
        "the unbounded wait is reported honestly: {error:#}"
    );
    assert!(
        !finished.load(Ordering::SeqCst),
        "giving up the wait must not finish the task"
    );
    assert_eq!(
        context.handles.lifecycle.outstanding(),
        1,
        "the runtime still owns the provider task; it was not aborted"
    );
    release.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while context.handles.lifecycle.outstanding() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the provider task ends on its own once it is released");
    assert!(finished.load(Ordering::SeqCst));
}

// A durable append fault is surfaced by the explicit cleanup: the attempt may
// never report a clean capture, no delta row is claimed as retained, and the
// chunk whose append failed is never forwarded to the consumer.
#[tokio::test]
async fn a_failed_durable_append_is_never_reported_as_a_clean_capture() {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "append-run", 1, "{}")
        .await
        .unwrap();
    crate::storage::db::test_support::execute(
        &fixture.database,
        "create trigger fixture_reject_thinking_delta before insert on agent_run_events when new.event_json like '%thinking_delta%' begin select raise(abort,'fixture append fault'); end",
    )
    .await
    .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let control = AttemptControl::new();
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let capture = Arc::new(AttemptCapture::new(
        true,
        None,
        crate::resources::RuntimeLifecycle::new_shared(),
        None,
    ));
    let producer_capture = Arc::clone(&capture);
    let producer_database = fixture.database.clone();
    let task = context
        .handles
        .lifecycle
        .spawn(
            OwnedWork::ProviderStream,
            Some("append-run".into()),
            async move {
                producer_capture
                    .publish(
                        &producer_database,
                        "append-run",
                        ChatStreamEvent::ThinkingDelta {
                            text: " \n\tfault-bound ".into(),
                        },
                        &tx,
                    )
                    .await
            },
        )
        .expect("the fixture lifecycle must admit the producer");
    let mut stream = ProviderStream {
        rx,
        task: Some(task),
        control,
        _capture: capture,
    };
    let mut thinking = String::new();
    let error = stream
        .quiesce(&TurnPurpose::Answer, &mut thinking)
        .await
        .expect_err("a failed durable append must fail the capture");
    assert!(error
        .to_string()
        .starts_with("Kanto couldn't save the model's output: "));
    assert!(error.to_string().contains("fixture append fault"));
    assert!(
        thinking.is_empty(),
        "a chunk that could not be persisted must not reach the consumer: {thinking:?}"
    );
    let delta_events: i64 = sqlx::query_scalar(
        "select count(*) from agent_run_events where run_id='append-run' and json_extract(event_json,'$.type')='thinking_delta'",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(delta_events, 0, "a failed append retains nothing durable");
}

// Decoded durable thinking deltas for one run in sequence order.
async fn durable_thinking_text(fixture: &Fixture, run_id: &str) -> String {
    let rows: Vec<String> = sqlx::query_scalar(
        "select event_json from agent_run_events where run_id=$1 and json_extract(event_json,'$.type')='thinking_delta' order by sequence",
    )
    .bind(run_id)
    .fetch_all(sqlite_pool(fixture))
    .await
    .unwrap();
    rows.iter()
        .map(|raw| {
            serde_json::from_str::<serde_json::Value>(raw).unwrap()["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

// Exact transcript thinking rows for one chat in insertion order.
async fn thinking_rows(fixture: &Fixture, chat_id: i64) -> Vec<String> {
    sqlx::query_scalar(
        "select content from messages where chat_id=$1 and role='thinking' order by id",
    )
    .bind(chat_id)
    .fetch_all(sqlite_pool(fixture))
    .await
    .unwrap()
}

async fn thinking_receipts(fixture: &Fixture, run_id: &str) -> i64 {
    sqlx::query_scalar(
        "select count(*) from agent_run_events where run_id=$1 and json_extract(event_json,'$.type')='thinking_completed'",
    )
    .bind(run_id)
    .fetch_one(sqlite_pool(fixture))
    .await
    .unwrap()
}

async fn owned_provider_fixture(
    fixture: &Fixture,
    credential_store: &CredentialStore,
) -> (
    crate::resources::RuntimeResources,
    crate::identity::caller::AuthenticatedCaller,
) {
    let store = crate::storage::installed::DurableStore::from_test_database(
        fixture.database.clone(),
        fixture.root.clone(),
    );
    let resources = crate::resources::RuntimeResources::from_store_and_credential_store(
        store.clone(),
        credential_store.clone(),
        &fixture.root,
    )
    .unwrap();
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let caller = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    (resources, caller)
}

fn stream_resources(fixture: &Fixture) -> crate::resources::RuntimeResources {
    let store = crate::storage::installed::DurableStore::from_test_database(
        fixture.database.clone(),
        fixture.root.clone(),
    );
    crate::resources::RuntimeResources::from_store_and_credential_store(
        store,
        CredentialStore::open_in(&fixture.root).unwrap(),
        &fixture.root,
    )
    .unwrap()
}

fn fixture_request() -> ChatRequest {
    ChatRequest {
        operation_output_budget: None,
        cache_key: Some("fixture".into()),
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "custom".into(),
        model_id: "fixture-model".into(),
        account_id: None,
        api_key: String::new(),
        messages: Vec::new(),
        thinking_variant: None,
        speed_variant: None,
        tools: Vec::new(),
        tool_choice: Default::default(),
    }
}

#[tokio::test]
async fn output_write_retries_preserve_order_for_live_and_dropped_consumers() {
    for abandoned in [false, true] {
        let fixture = Fixture::sqlite().await;
        repo::submissions::fixture::insert_agent_run(&fixture.database, "retry", 1, "{}")
            .await
            .unwrap();
        crate::storage::db::test_support::execute(&fixture.database,
            "create trigger reject_output before insert on agent_run_events when new.event_json like '%EARLIER%' begin select raise(abort,'temporary write failure'); end").await.unwrap();
        let capture = AttemptCapture::new(
            true,
            None,
            crate::resources::RuntimeLifecycle::new_shared(),
            None,
        );
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        if abandoned {
            rx.close();
        }
        let publish = async {
            for text in ["prefix ", "EARLIER\nП", "later\t😀"] {
                capture
                    .publish(
                        &fixture.database,
                        "retry",
                        ChatStreamEvent::ThinkingDelta { text: text.into() },
                        &tx,
                    )
                    .await?;
            }
            capture.finish(&fixture.database, "retry", &tx).await
        };
        tokio::pin!(publish);
        tokio::select! {
            retry = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                capture.write_retry.notified(),
            ) => {
                retry.expect("The rejected output write did not enter retry");
                // Confirm the prefix is committed and the rejected write has not escaped.
                assert_eq!(durable_thinking_text(&fixture, "retry").await, "prefix ");
            }
            result = &mut publish => panic!("Output completed before the retry: {result:?}"),
        }
        crate::storage::db::test_support::execute(&fixture.database, "drop trigger reject_output")
            .await
            .unwrap();
        publish.await.unwrap();
        let expected = "prefix EARLIER\nПlater\t😀";
        assert_eq!(durable_thinking_text(&fixture, "retry").await, expected);
        if abandoned {
            assert_eq!(thinking_rows(&fixture, 1).await, vec![expected.to_owned()]);
            assert_eq!(thinking_receipts(&fixture, "retry").await, 1);
            assert!(
                !crate::storage::db::queries::runs::reasoning::materialize_pending_reasoning(
                    &fixture.database,
                    "retry"
                )
                .await
                .unwrap()
            );
        } else {
            for expected in ["prefix ", "EARLIER\nП", "later\t😀"] {
                assert!(
                    matches!(rx.recv().await, Some(ChatStreamEvent::ThinkingDelta { text }) if text == expected)
                );
            }
        }
    }
}

#[tokio::test]
async fn output_retry_stops_when_the_runtime_stops() {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "stop-retry", 1, "{}")
        .await
        .unwrap();
    crate::storage::db::test_support::execute(&fixture.database,
        "create trigger reject_output before insert on agent_run_events begin select raise(abort,'write failure'); end").await.unwrap();
    let lifecycle = crate::resources::RuntimeLifecycle::new_shared();
    let capture = AttemptCapture::new(true, None, lifecycle.clone(), None);
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let publish = capture.publish(
        &fixture.database,
        "stop-retry",
        ChatStreamEvent::ThinkingDelta {
            text: "not saved".into(),
        },
        &tx,
    );
    tokio::pin!(publish);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut publish)
            .await
            .is_err()
    );
    lifecycle.request_stop();
    let error = tokio::time::timeout(std::time::Duration::from_secs(1), publish)
        .await
        .unwrap()
        .unwrap_err();
    assert!(rx.try_recv().is_err());
    assert!(error.to_string().contains("write failure"));
    assert_eq!(durable_thinking_text(&fixture, "stop-retry").await, "");
}

// The consumer's queue is bounded. With no room left, `publish` waits for the
// consumer instead of buffering without limit, and resumes as soon as the
// consumer reads. Each chunk is durable before it is forwarded.
#[tokio::test]
async fn a_full_consumer_queue_makes_publish_wait_for_the_consumer() {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "full-run", 1, "{}")
        .await
        .unwrap();
    let capture = AttemptCapture::new(
        true,
        None,
        crate::resources::RuntimeLifecycle::new_shared(),
        None,
    );
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    capture
        .publish(
            &fixture.database,
            "full-run",
            ChatStreamEvent::ThinkingDelta {
                text: "first".into(),
            },
            &tx,
        )
        .await
        .unwrap();
    let second = capture.publish(
        &fixture.database,
        "full-run",
        ChatStreamEvent::ThinkingDelta {
            text: "second".into(),
        },
        &tx,
    );
    tokio::pin!(second);
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(200), &mut second)
            .await
            .is_err(),
        "publish must wait while the consumer's queue is full"
    );
    assert!(matches!(
        rx.recv().await,
        Some(ChatStreamEvent::ThinkingDelta { text }) if text == "first"
    ));
    second.await.unwrap();
    assert!(matches!(
        rx.recv().await,
        Some(ChatStreamEvent::ThinkingDelta { text }) if text == "second"
    ));
    assert_eq!(
        durable_thinking_text(&fixture, "full-run").await,
        "firstsecond"
    );
}

// A stream whose producer logged `first`, then waits for `resume`, logs
// `second`, waits for `finish` and ends its capture the way the pump does.
// Holding its sender keeps the consumer's queue open, like a pump that has not
// stopped when the cleanup bound runs out.
async fn parked_stream(
    context: &RunContext<'_>,
    fixture: &Fixture,
    run_id: &'static str,
    first: &'static str,
    second: &'static str,
    answer: bool,
) -> (
    ProviderStream,
    Arc<tokio::sync::Notify>,
    Arc<tokio::sync::Notify>,
) {
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let capture = Arc::new(AttemptCapture::new(
        true,
        None,
        crate::resources::RuntimeLifecycle::new_shared(),
        None,
    ));
    let resume = Arc::new(tokio::sync::Notify::new());
    let finish = Arc::new(tokio::sync::Notify::new());
    let (ready, first_logged) = tokio::sync::oneshot::channel();
    let producer = (
        Arc::clone(&capture),
        fixture.database.clone(),
        Arc::clone(&resume),
        Arc::clone(&finish),
    );
    let task = context
        .handles
        .lifecycle
        .spawn(OwnedWork::ProviderStream, Some(run_id.into()), async move {
            let (capture, database, resume, finish) = producer;
            let logged = |text: &'static str| {
                if answer {
                    ChatStreamEvent::Delta { text: text.into() }
                } else {
                    ChatStreamEvent::ThinkingDelta { text: text.into() }
                }
            };
            capture
                .publish(&database, run_id, logged(first), &tx)
                .await
                .unwrap();
            let _ = ready.send(());
            resume.notified().await;
            capture
                .publish(&database, run_id, logged(second), &tx)
                .await
                .unwrap();
            finish.notified().await;
            capture.finish(&database, run_id, &tx).await
        })
        .expect("the fixture lifecycle must admit the producer");
    // The cleanup timeout exercises a parked producer, not how soon the
    // executor schedules its first SQLite write under the full suite's load.
    tokio::time::timeout(std::time::Duration::from_secs(10), first_logged)
        .await
        .expect("the producer must log its initial prefix")
        .expect("the producer must remain alive");
    let stream = ProviderStream {
        rx,
        task: Some(task),
        control: AttemptControl::new(),
        _capture: capture,
    };
    (stream, resume, finish)
}

// The cleanup bound can run out while the producer still appends to the
// segment. A suffix it logs before the consumer writes its receipt must not be
// skipped by a receipt covering only the prefix this side happened to read.
#[tokio::test]
async fn a_cleanup_timeout_never_hides_a_logged_suffix_behind_a_receipt() {
    const FIRST: &str = "read-before-the-timeout ";
    const SECOND: &str = "logged-after-it\t😀";
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "timeout-run", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let (mut stream, resume, finish) =
        parked_stream(&context, &fixture, "timeout-run", FIRST, SECOND, false).await;
    let mut thinking = String::new();
    let error = stream
        .quiesce_within(
            std::time::Duration::from_millis(100),
            &TurnPurpose::Answer,
            &mut thinking,
        )
        .await
        .expect_err("the parked producer outlives the bound");
    assert!(error.to_string().contains("did not stop within"));
    assert_eq!(thinking, FIRST, "the consumer only read the prefix");
    // The producer is still running: it logs a suffix the consumer never read
    // before the consumer's failure path writes its receipt.
    resume.notify_one();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while durable_thinking_text(&fixture, "timeout-run").await != format!("{FIRST}{SECOND}") {
        assert!(
            std::time::Instant::now() < deadline,
            "the producer never logged its suffix"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    persist_partial_reasoning(&context, "timeout-run", &TurnPurpose::Answer).await;
    assert_eq!(
        thinking_rows(&fixture, 1).await,
        vec![format!("{FIRST}{SECOND}")],
        "the receipt covers everything the log holds, not only what was read"
    );
    assert_eq!(thinking_receipts(&fixture, "timeout-run").await, 1);
    finish.notify_one();
    stream
        .task
        .take()
        .expect("the timed-out cleanup keeps its producer")
        .await
        .expect("the producer ends on its own")
        .unwrap();
    assert_eq!(
        thinking_rows(&fixture, 1).await,
        vec![format!("{FIRST}{SECOND}")],
        "the producer's own cleanup finds nothing left to write"
    );
    assert_eq!(thinking_receipts(&fixture, "timeout-run").await, 1);
}

// After a cleanup timeout the queue is closed, which tells the still running
// producer that its consumer is gone: text it logs after the consumer's
// materialization is materialized by its own cleanup, never left behind.
#[tokio::test]
async fn text_logged_after_a_cleanup_timeout_is_materialized_by_the_producer() {
    const FIRST: &str = "read-before-the-timeout ";
    const SECOND: &str = "logged-after-it\t😀";
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "late-run", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let (mut stream, resume, finish) =
        parked_stream(&context, &fixture, "late-run", FIRST, SECOND, false).await;
    let mut thinking = String::new();
    stream
        .quiesce_within(
            std::time::Duration::from_millis(100),
            &TurnPurpose::Answer,
            &mut thinking,
        )
        .await
        .expect_err("the parked producer outlives the bound");
    persist_partial_reasoning(&context, "late-run", &TurnPurpose::Answer).await;
    assert_eq!(thinking_rows(&fixture, 1).await, vec![FIRST.to_owned()]);
    resume.notify_one();
    finish.notify_one();
    stream
        .task
        .take()
        .expect("the timed-out cleanup keeps its producer")
        .await
        .expect("the producer ends on its own")
        .unwrap();
    assert_eq!(
        thinking_rows(&fixture, 1).await,
        vec![FIRST.to_owned(), SECOND.to_owned()],
        "the producer materialized what it logged after the timeout"
    );
    assert_eq!(thinking_receipts(&fixture, "late-run").await, 2);
}

#[tokio::test]
async fn late_answer_after_cleanup_timeout_is_materialized_once() {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "late-answer", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let (mut stream, resume, finish) = parked_stream(
        &context,
        &fixture,
        "late-answer",
        "prefix 原文 ",
        "suffix 😀",
        true,
    )
    .await;
    let error = stream
        .quiesce_within(
            std::time::Duration::from_millis(100),
            &TurnPurpose::Answer,
            &mut String::new(),
        )
        .await
        .unwrap_err();
    assert!(error.downcast_ref::<stream::CleanupPending>().is_some());
    crate::runs::events::materialize_received_text(&fixture.database, "late-answer", true)
        .await
        .unwrap();
    resume.notify_one();
    finish.notify_one();
    stream.task.take().unwrap().await.unwrap().unwrap();
    crate::runs::events::materialize_received_text(&fixture.database, "late-answer", true)
        .await
        .unwrap();
    let rows = crate::storage::db::queries::conversations::load_chat(&fixture.database, 1)
        .await
        .unwrap();
    let answers: Vec<_> = rows
        .iter()
        .filter(|row| row.role == "assistant")
        .map(|row| row.content.as_str())
        .collect();
    assert_eq!(answers, vec!["prefix 原文 ", "suffix 😀"]);
}

// A forced shutdown with only the real attempt pump left (consumer gone)
// physically aborts the provider task. The report must say so instead of
// claiming clean: the aborted pump drops uncommitted capture state and its
// physical owner clone. The already committed prefix stays recoverable.
#[tokio::test]
async fn forced_shutdown_reports_an_aborted_provider_pump_as_unclean() {
    const PREFIX: &str = "forced-prefix\t😀";
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "forced-run", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let owner = crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "forced-run")
        .unwrap()
        .expect("the fixture owns the run before the attempt");
    let context = context.with_run_owner(Some(owner));
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let capture = Arc::new(AttemptCapture::new(
        true,
        context.run_owner(),
        context.handles.lifecycle.clone(),
        None,
    ));
    let producer = capture.clone();
    let database = fixture.database.clone();
    let release = Arc::new(tokio::sync::Notify::new());
    let parked = release.clone();
    let task = context
        .handles
        .lifecycle
        .spawn(
            OwnedWork::ProviderStream,
            Some("forced-run".into()),
            async move {
                producer
                    .publish(
                        &database,
                        "forced-run",
                        ChatStreamEvent::ThinkingDelta {
                            text: PREFIX.into(),
                        },
                        &tx,
                    )
                    .await?;
                parked.notified().await;
                producer.finish(&database, "forced-run", &tx).await
            },
        )
        .unwrap();
    let mut stream = ProviderStream {
        rx,
        task: Some(task),
        control: AttemptControl::new(),
        _capture: capture,
    };
    // Only the pump's capture keeps the physical owner now, exactly like an
    // aborted consumer that already dropped its own claim.
    let context = context.with_run_owner(None);
    let capture = Arc::clone(&stream._capture);
    let task = stream
        .task
        .take()
        .expect("the attempt pump owns its producer task");
    drop(stream);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if !durable_thinking_text(&fixture, "forced-run")
            .await
            .is_empty()
        {
            break;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the pump never committed the received prefix"
        );
        tokio::task::yield_now().await;
    }
    assert!(
        crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "forced-run")
            .unwrap()
            .is_none(),
        "the pending pump still holds the physical run owner"
    );
    let report = context
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_millis(50))
        .await;
    assert!(
        report.forced_stop,
        "the parked pump needed a physical abort"
    );
    assert_eq!(report.provider_tasks_aborted, 1);
    assert!(
        !report.clean(),
        "an abort of the attempt pump is never a clean shutdown: {report:?}"
    );
    assert_eq!(report.unjoined, 0);
    assert!(task.await.is_err(), "the parked pump was aborted");
    drop(capture);
    // The abort released the physical owner only at drop; the committed prefix
    // is still exactly recoverable once (no receipt was written by the abort).
    let owner = crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "forced-run")
        .unwrap()
        .expect("the aborted pump released its owner clone");
    drop(owner);
    assert_eq!(durable_thinking_text(&fixture, "forced-run").await, PREFIX);
    assert_eq!(thinking_receipts(&fixture, "forced-run").await, 0);
    crate::storage::db::queries::runs::reasoning::materialize_pending_reasoning(
        &fixture.database,
        "forced-run",
    )
    .await
    .unwrap();
    assert_eq!(thinking_rows(&fixture, 1).await, vec![PREFIX.to_owned()]);
    assert_eq!(thinking_receipts(&fixture, "forced-run").await, 1);
    release.notify_one();
}

// Actual root recovery claim: `ensure_run_started` starts a queued run behind
// the real RunClaim and provider pump. While received reasoning is pending the
// matching lease stays held, a second recovery cannot project underneath it,
// and after a forced execution abort the next recovery materializes the exact
// prefix once without replaying provider work.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn actual_root_ensure_claim_keeps_its_lease_until_provider_cleanup() {
    use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
    use kanto_contracts::runs::AgentChatIntent;

    const DELTA: &str = "ROOT-ACTUAL \nП\t😀";
    let fixture = Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    crate::storage::db::queries::providers::create_provider_tables(&fixture.database)
        .await
        .unwrap();
    crate::storage::db::queries::providers::migrate_adapter_data(&fixture.database)
        .await
        .unwrap();
    crate::storage::db::queries::todos::migrate_chat_todos(&fixture.database)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let posts = Arc::new(AtomicUsize::new(0));
    let hold_open = Arc::new(tokio::sync::Notify::new());
    let server = tokio::spawn(serve_streaming_provider(
        listener,
        Arc::clone(&requests),
        Arc::clone(&posts),
        DELTA,
        Arc::clone(&hold_open),
    ));
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller) = owned_provider_fixture(&fixture, &credential_store).await;
    crate::providers::accounts::service::connect_account(
        &fixture.database,
        &resources.credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "root-account-connect".into(),
            expected_revision: None,
            id: "root-account".into(),
            provider_id: "custom".into(),
            label: "Root fixture".into(),
            credential: serde_json::json!({
                "api_key": "fixture-only",
                "models_url": format!("{origin}/models"),
                "inference_url": format!("{origin}/chat/completions"),
                "protocol": "openai_compatible",
            })
            .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
    let context = accepted_fixture::context(&resources, &caller);
    let intent = AgentChatIntent {
        codemode: None,
        model_selection: None,
        project_directory_id: None,
        preferred_account_id: Some("root-account".into()),
        chat_id: 1,
        bot_id: None,
        access_scope: kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
        mode: kanto_contracts::runs::AgentRunMode::Build,
        prompt: "Root recovery fixture".into(),
        agent_id: None,
        preferred_provider_id: Some("custom".into()),
        preferred_model_id: Some("fixture-model".into()),
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        worktree: None,
    };
    let mut configuration =
        crate::configuration::service::load(&fixture.database, caller.principal())
            .await
            .unwrap();
    configuration.set_primary_agent_prompt_text(exact_instructions::CUSTOM.into());
    crate::configuration::service::save_verified(&resources, &caller, configuration)
        .await
        .unwrap();
    let request = accepted_fixture::queue(&resources, &caller, intent, "root-run").await;
    let frozen = request.configuration.as_ref().unwrap();
    assert_eq!(
        frozen.primary_agent_prompt_text().as_bytes(),
        exact_instructions::CUSTOM.as_bytes()
    );
    assert_eq!(
        request.instructions.as_deref().unwrap().as_bytes(),
        exact_instructions::root_instructions(&[exact_instructions::CUSTOM]).as_bytes()
    );

    crate::runs::coordinator::ensure_run_started(&context, "root-run")
        .await
        .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        if posts.load(Ordering::SeqCst) == 1
            && !durable_thinking_text(&fixture, "root-run").await.is_empty()
        {
            break;
        }
        if let Some(state) = crate::runs::lifecycle::status(&fixture.database, "root-run")
            .await
            .unwrap()
            .filter(|state| crate::runs::lifecycle::is_terminal(*state))
        {
            let events = crate::runs::events::events_after(&fixture.database, "root-run", 0)
                .await
                .unwrap();
            panic!("the recovered root attempt settled {state:?} before its provider request: {events:?}");
        }
        assert!(
            std::time::Instant::now() < deadline,
            "the recovered root attempt never reached its provider"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(
        crate::runs::lifecycle::status(&fixture.database, "root-run")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Running)
    );
    assert!(
        crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "root-run")
            .unwrap()
            .is_none(),
        "the RunClaim must hold the real lease while capture is pending"
    );
    // A second recovery observes the live RunClaim and must not project.
    crate::runs::coordinator::ensure_run_started(&context, "root-run")
        .await
        .unwrap();
    assert_eq!(
        crate::runs::lifecycle::status(&fixture.database, "root-run")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Running)
    );
    // Force the RunClaim's execution task down; its provider cleanup must
    // finish the received prefix before the lease is released.
    assert!(context
        .handles
        .lifecycle
        .abort_execution_for_run("root-run"));
    let release_deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while context.handles.lifecycle.owns_provider_stream("root-run")
        || crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "root-run")
            .unwrap()
            .is_none()
    {
        assert!(
            std::time::Instant::now() < release_deadline,
            "provider cleanup did not release the run owner"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(
        durable_thinking_text(&fixture, "root-run").await,
        DELTA,
        "the received prefix is durable before recovery settles"
    );
    crate::runs::coordinator::ensure_run_started(&context, "root-run")
        .await
        .unwrap();
    let terminal_deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !crate::runs::lifecycle::status(&fixture.database, "root-run")
        .await
        .unwrap()
        .is_some_and(crate::runs::lifecycle::is_terminal)
    {
        assert!(
            std::time::Instant::now() < terminal_deadline,
            "the aborted root attempt was never settled"
        );
        tokio::task::yield_now().await;
    }
    assert_eq!(
        crate::runs::lifecycle::status(&fixture.database, "root-run")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Interrupted)
    );
    assert_eq!(thinking_rows(&fixture, 1).await, vec![DELTA.to_owned()]);
    assert_eq!(thinking_receipts(&fixture, "root-run").await, 1);
    let run_starts: i64 = sqlx::query_scalar(
        "select count(*) from agent_run_events where run_id='root-run' and json_extract(event_json,'$.type')='run_started'",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(run_starts, 1, "recovery must not restart provider work");
    // The fixture provider announces a tool call in the same stream. The
    // forced abort must never execute or replay it: recovery may only close
    // the announced call with an Unknown result. The consumer may be aborted
    // before it persists the announcement, so zero or one Unknown closure are
    // both honest; an executed or replayed result is never.
    let tool_results: i64 = sqlx::query_scalar(
        "select count(*) from agent_run_events where run_id='root-run' and json_extract(event_json,'$.type')='tool_result' and coalesce(json_extract(event_json,'$.outcome'),'')<>'unknown'",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(
        tool_results, 0,
        "a queued tool call must never execute or replay"
    );
    let tool_rows: Vec<String> =
        sqlx::query_scalar("select content from messages where role='tool' order by id")
            .fetch_all(sqlite_pool(&fixture))
            .await
            .unwrap();
    assert!(
        tool_rows.len() <= 1
            && tool_rows
                .iter()
                .all(|row| row.starts_with("Result unknown:")),
        "an announced but aborted tool may only be settled as unfinished, never replayed: {tool_rows:?}"
    );
    assert_eq!(
        posts.load(Ordering::SeqCst),
        1,
        "no later provider request may start"
    );
    hold_open.notify_waiters();
    server.abort();
}

// Persistent output-write failure ends the actual root as Failed, with the
// storage cause visible and the already-durable prefix intact after reload.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn persistent_output_write_failure_fails_the_root_and_keeps_the_durable_prefix() {
    use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
    use kanto_contracts::runs::AgentChatIntent;

    const PREFIX: &str = "durable-prefix \nП\t😀";
    const ANSWER: &str = "saved-answer \n雪\t😀";
    const DELTA: &str = "ROOT-REFUSED";
    let fixture = Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    crate::storage::db::queries::providers::create_provider_tables(&fixture.database)
        .await
        .unwrap();
    crate::storage::db::queries::providers::migrate_adapter_data(&fixture.database)
        .await
        .unwrap();
    crate::storage::db::queries::todos::migrate_chat_todos(&fixture.database)
        .await
        .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let requests = Arc::new(AtomicUsize::new(0));
    let posts = Arc::new(AtomicUsize::new(0));
    let hold_open = Arc::new(tokio::sync::Notify::new());
    let server = tokio::spawn(serve_streaming_provider(
        listener,
        Arc::clone(&requests),
        Arc::clone(&posts),
        DELTA,
        Arc::clone(&hold_open),
    ));
    let credential_store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller) = owned_provider_fixture(&fixture, &credential_store).await;
    crate::providers::accounts::service::connect_account(
        &fixture.database,
        &resources.credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "held-account-connect".into(),
            expected_revision: None,
            id: "held-account".into(),
            provider_id: "custom".into(),
            label: "Held fixture".into(),
            credential: serde_json::json!({
                "api_key": "fixture-only",
                "models_url": format!("{origin}/models"),
                "inference_url": format!("{origin}/chat/completions"),
                "protocol": "openai_compatible",
            })
            .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
    let context = accepted_fixture::context(&resources, &caller);
    let intent = AgentChatIntent {
        codemode: None,
        model_selection: None,
        project_directory_id: None,
        preferred_account_id: Some("held-account".into()),
        chat_id: 1,
        bot_id: None,
        access_scope: kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
        mode: kanto_contracts::runs::AgentRunMode::Build,
        prompt: "Held text fixture".into(),
        agent_id: None,
        preferred_provider_id: Some("custom".into()),
        preferred_model_id: Some("fixture-model".into()),
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: Vec::new(),
        worktree: None,
    };
    accepted_fixture::queue(&resources, &caller, intent, "held-root").await;
    crate::storage::db::queries::runs::reasoning::persist_answer_segment(
        &fixture.database,
        "held-root",
        "earlier answer",
        None,
    )
    .await
    .unwrap();
    crate::runs::events::append_event(
        &fixture.database,
        "held-root",
        &AgentEvent::AssistantDelta {
            text: ANSWER.into(),
        },
    )
    .await
    .unwrap();
    crate::runs::events::append_event(
        &fixture.database,
        "held-root",
        &AgentEvent::ThinkingDelta {
            text: PREFIX.into(),
        },
    )
    .await
    .unwrap();
    crate::storage::db::test_support::execute(
        &fixture.database,
        "create trigger fixture_reject_root_delta before insert on agent_run_events when new.event_json like '%thinking_delta%' or new.event_json like '%assistant_delta%' begin select raise(abort,'fixture root delta fault'); end",
    )
    .await
    .unwrap();
    crate::runs::events::append_event(
        &fixture.database,
        "held-root",
        &AgentEvent::AssistantDelta { text: DELTA.into() },
    )
    .await
    .expect_err("the refused answer chunk must not reach the transcript");

    crate::runs::coordinator::ensure_run_started(&context, "held-root")
        .await
        .unwrap();
    // The provider's new output remains refused through all bounded retries.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while resources
        .handles
        .running_runs
        .lock()
        .unwrap()
        .contains("held-root")
    {
        assert!(
            std::time::Instant::now() < deadline,
            "the root attempt never made its settlement decision"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    let events = crate::runs::events::events_after(&fixture.database, "held-root", 0)
        .await
        .unwrap();
    assert_eq!(
        crate::runs::lifecycle::status(&fixture.database, "held-root")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Failed),
        "persistent output-write failure must be terminal: {events:?}"
    );
    assert!(
        events.iter().any(|(_, event)| matches!(event,
            AgentEvent::RunFailed { message, .. }
            if message.starts_with("Kanto couldn't save the model's output: ")
                && message.contains("fixture root delta fault")
        )),
        "the terminal error must expose the storage cause: {events:?}"
    );
    assert!(!events
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)));
    assert_eq!(durable_thinking_text(&fixture, "held-root").await, PREFIX);
    crate::runs::coordinator::ensure_run_started(&context, "held-root")
        .await
        .unwrap();
    assert_eq!(
        thinking_rows(&fixture, 1).await,
        vec![PREFIX.to_owned()],
        "reload preserves only the durable prefix, without a fallback row"
    );
    let answers: Vec<String> = sqlx::query_scalar(
        "select content from messages where chat_id=1 and role='assistant' order by id",
    )
    .fetch_all(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(answers, ["earlier answer", ANSWER]);
    let notes: Vec<String> =
        sqlx::query_scalar("select content from messages where chat_id=1 and role='error'")
            .fetch_all(sqlite_pool(&fixture))
            .await
            .unwrap();
    assert!(
        notes.len() == 1 && notes[0].starts_with("Kanto couldn't save the model's output: "),
        "the failure is saved as one error note, not an answer: {notes:?}"
    );
    assert!(answers.iter().all(|answer| !answer.contains(DELTA)));
    assert_eq!(
        events
            .iter()
            .filter(|(_, event)| matches!(event, AgentEvent::AssistantMessageCompleted))
            .count(),
        2,
        "the completed answer must not be materialized again"
    );
    assert_eq!(
        posts.load(Ordering::SeqCst),
        1,
        "no later provider request may start"
    );
    hold_open.notify_waiters();
    server.abort();
}

#[tokio::test]
async fn native_tool_stream_redacts_split_arguments_without_changing_dispatch() {
    use crate::providers::{Model, ModelProtocol, ProviderAdapter, ThinkingVariant};
    use kanto_contracts::providers::wire::ChatRole;
    use serde_json::json;

    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "tool-stream", 1, "{}")
        .await
        .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    for delta in [r#"{"path":"fixture-"#, r#"secret-token"}"#] {
        tx.send(ChatStreamEvent::ToolCallArgumentsDelta {
            id: "call".into(),
            delta: delta.into(),
        })
        .await
        .unwrap();
    }
    let arguments = json!({"path": "fixture-secret-token"});
    tx.send(ChatStreamEvent::ToolCall {
        call: ToolCall {
            id: "call".into(),
            name: "file_read".into(),
            arguments: arguments.clone(),
        },
    })
    .await
    .unwrap();
    tx.send(ChatStreamEvent::NativeReplay {
        protocol: ModelProtocol::OpenAiCompatible,
        items: vec![json!({"type": "gemini_parts", "parts": [{
            "functionCall": {"id": "call", "name": "file_read", "args": arguments},
            "thoughtSignature": "fixture-signature"
        }]})],
    })
    .await
    .unwrap();
    drop(tx);
    let mut stream = ProviderStream {
        rx,
        task: None,
        control: AttemptControl::new(),
        _capture: Arc::new(AttemptCapture::new(
            true,
            None,
            crate::resources::RuntimeLifecycle::new_shared(),
            None,
        )),
    };
    let model = Model {
        name: "Gemini fixture".into(),
        id: "fixture-model".into(),
        endpoint: "https://provider.test/models/fixture-model:generateContent".into(),
        protocol: ModelProtocol::OpenAiCompatible,
        thinking_variants: vec![ThinkingVariant::Default],
        supports_forced_tool_choice: false,
        operations: Vec::new(),
        capabilities: Default::default(),
        metadata: serde_json::Value::Null,
    };
    let runtime = RuntimeCandidate {
        principal_id: "owner".into(),
        catalog_revision: 1,
        models: vec![model.clone()],
        provider_id: "google".into(),
        model_ids: vec![model.id.clone()],
        accounts: Vec::new(),
    };
    let secrets = Scrubber::new([("TOKEN", "fixture-secret-token")]);
    let mut state = AttemptStreamState::default();
    drive_attempt(
        &context,
        "tool-stream",
        &TurnPurpose::Answer,
        &runtime,
        "fixture-model",
        "cache",
        std::time::Instant::now(),
        None,
        &mut stream,
        &secrets,
        &mut state,
    )
    .await
    .unwrap();

    let events = crate::runs::events::events_after(&fixture.database, "tool-stream", 0)
        .await
        .unwrap();
    let deltas: Vec<_> = events
        .into_iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolArgumentsDelta { delta, .. } => Some(delta),
            _ => None,
        })
        .collect();
    let public = json!({"path": "[secret TOKEN]"});
    assert_eq!(deltas, [public.to_string()]);
    assert_eq!(state.public_tool_calls[0].arguments, public);
    assert_eq!(state.tool_calls[0].arguments, arguments);

    let mut replay = state.native_replay.unwrap();
    secrets.replay_items(&mut replay.items);
    assert!(replay.items.is_empty(), "Signed replay must be dropped");
    let mut assistant = ChatMessage::text(ChatRole::Assistant, "");
    assistant.tool_calls = state.public_tool_calls;
    assistant.native = (!replay.items.is_empty()).then_some(replay);
    let payload = serde_json::to_string(&assistant).unwrap();
    repo::reasoning::persist_answer_segment(&fixture.database, "tool-stream", "", Some(&payload))
        .await
        .unwrap();
    let saved: String = sqlx::query_scalar(
        "select provider_payload_json from messages where chat_id=1 and role='assistant'",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert!(!saved.contains("fixture-secret-token"));
    assert!(!saved.contains("fixture-signature"));

    let mut reply = ChatMessage::text(ChatRole::Tool, "fixture result");
    reply.tool_call_id = Some("call".into());
    reply.tool_name = Some("file_read".into());
    let request = ChatRequest {
        provider_id: "google".into(),
        model_id: model.id.clone(),
        cache_key: Some("cache".into()),
        operation_output_budget: None,
        realtime_call: None,
        realtime_text_only: false,
        account_id: None,
        api_key: String::new(),
        messages: vec![serde_json::from_str(&saved).unwrap(), reply],
        thinking_variant: None,
        speed_variant: None,
        tools: Vec::new(),
        tool_choice: Default::default(),
    };
    let prepared = crate::providers::adapters::google::ADAPTER
        .prepare_request(&model, &request, false)
        .unwrap();
    assert_eq!(
        prepared.body["contents"][0]["parts"][0],
        json!({
            "functionCall": {"id": "call", "name": "file_read", "args": public}
        })
    );
}

#[tokio::test]
async fn streamed_reuse_cannot_reopen_a_settled_tool_call_during_cleanup() {
    const RUN: &str = "reused-call";
    const ID: &str = "call-1";
    let fixture = Fixture::sqlite().await;
    let db = &fixture.database;
    repo::submissions::fixture::insert_agent_run(db, RUN, 1, "{}")
        .await
        .unwrap();
    let assistant = serde_json::json!({
        "role": "assistant",
        "content": "",
        "tool_calls": [{"id": ID, "name": "file_read", "arguments": {"path": "first"}}]
    });
    repo::reasoning::persist_answer_segment(db, RUN, "", Some(&assistant.to_string()))
        .await
        .unwrap();
    let start = AgentEvent::ToolStarted {
        call_id: ID.into(),
        name: "file_read".into(),
        target: None,
        presentation_json: None,
    };
    crate::runs::events::append_event(db, RUN, &start)
        .await
        .unwrap();
    crate::runs::events::persist_unfinished_tools(
        db,
        1,
        RUN,
        crate::runs::lifecycle::TerminalStatus::Interrupted,
        "Interrupted",
    )
    .await
    .unwrap();

    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let runtime = RuntimeCandidate {
        principal_id: "owner".into(),
        catalog_revision: 1,
        models: Vec::new(),
        provider_id: "custom".into(),
        model_ids: vec!["fixture-model".into()],
        accounts: Vec::new(),
    };
    let accepted = HashSet::from([ID.to_owned()]);
    for frame in [
        ChatStreamEvent::ToolCallStart {
            id: ID.into(),
            name: "file_read".into(),
        },
        ChatStreamEvent::ToolCallArgumentsDelta {
            id: ID.into(),
            delta: r#"{"path":"second"}"#.into(),
        },
        ChatStreamEvent::ToolCall {
            call: kanto_contracts::providers::wire::ToolCall {
                id: ID.into(),
                name: "file_read".into(),
                arguments: serde_json::json!({"path": "second"}),
            },
        },
    ] {
        let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
        tx.send(frame).await.unwrap();
        drop(tx);
        let mut stream = ProviderStream {
            rx,
            task: None,
            control: AttemptControl::new(),
            _capture: Arc::new(AttemptCapture::new(
                true,
                None,
                crate::resources::RuntimeLifecycle::new_shared(),
                None,
            )),
        };
        let mut state = AttemptStreamState::default();
        let error = drive_attempt(
            &context,
            RUN,
            &TurnPurpose::Answer,
            &runtime,
            "fixture-model",
            "cache",
            std::time::Instant::now(),
            Some(&accepted),
            &mut stream,
            &Scrubber::default(),
            &mut state,
        )
        .await
        .unwrap_err();
        assert_eq!(error.to_string(), "Provider reused a tool call ID.");
        stream
            .quiesce(&TurnPurpose::Answer, &mut state.thinking)
            .await
            .unwrap();
        crate::runs::events::persist_unfinished_tools(
            db,
            1,
            RUN,
            crate::runs::lifecycle::TerminalStatus::Interrupted,
            "Interrupted",
        )
        .await
        .unwrap();
    }
    let log = crate::runs::events::events_after(db, RUN, 0).await.unwrap();
    assert_eq!(
        log.iter()
            .filter(|(_, event)| matches!(event, AgentEvent::ToolStarted { .. }))
            .count(),
        1
    );
    assert!(!log
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::ToolArgumentsDelta { .. })));
    let replay_results: i64 = sqlx::query_scalar(
        "select count(*) from messages where chat_id=1 and role='tool' and provider_payload_json is not null",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(
        replay_results, 1,
        "cleanup must not append a second replay result"
    );
}

// b4 retained the popped thinking chunk before the fallible runtime-selected
// announce. With only `RuntimeSelected` rejected, the two queued chunks P+S
// must commit as the full prefix once: a suffix-only receipt would mean the
// popped chunk was stranded outside the transcript.
#[tokio::test]
async fn runtime_selected_failure_keeps_the_popped_prefix_exactly_once() {
    const P: &str = " \nП";
    const S: &str = "refix\t😀";
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "ps-run", 1, "{}")
        .await
        .unwrap();
    crate::storage::db::test_support::execute(
        &fixture.database,
        "create trigger fixture_reject_runtime_selected before insert on agent_run_events when new.event_json like '%runtime_selected%' begin select raise(abort,'fixture runtime-selected fault'); end",
    )
    .await
    .unwrap();
    let resources = stream_resources(&fixture);
    let context = resources.run_context();
    let control = AttemptControl::new();
    let (tx, rx) = tokio::sync::mpsc::channel(STREAM_QUEUE);
    let capture = Arc::new(AttemptCapture::new(
        true,
        None,
        crate::resources::RuntimeLifecycle::new_shared(),
        None,
    ));
    // The production capture appended both received chunks before forwarding,
    // exactly like the attempt pump on the live path.
    capture
        .publish(
            &fixture.database,
            "ps-run",
            ChatStreamEvent::ThinkingDelta { text: P.into() },
            &tx,
        )
        .await
        .unwrap();
    capture
        .publish(
            &fixture.database,
            "ps-run",
            ChatStreamEvent::ThinkingDelta { text: S.into() },
            &tx,
        )
        .await
        .unwrap();
    // The production pump owns the sender and drops it before cleanup; the
    // fixture must do the same or `quiesce` waits forever on a still-open
    // channel after draining S.
    drop(tx);
    let mut stream = ProviderStream {
        rx,
        task: None,
        control,
        _capture: Arc::clone(&capture),
    };
    let runtime = RuntimeCandidate {
        principal_id: "owner".into(),
        catalog_revision: 1,
        models: Vec::new(),
        provider_id: "custom".into(),
        model_ids: vec!["fixture-model".into()],
        accounts: Vec::new(),
    };
    let mut state = AttemptStreamState::default();
    let error = drive_attempt(
        &context,
        "ps-run",
        &TurnPurpose::Answer,
        &runtime,
        "fixture-model",
        "cache",
        std::time::Instant::now(),
        None,
        &mut stream,
        &Scrubber::default(),
        &mut state,
    )
    .await
    .expect_err("the rejected runtime-selected append must fail the attempt");
    assert!(
        format!("{error:#}").contains("fixture runtime-selected fault"),
        "unexpected failure: {error:#}"
    );
    assert_eq!(
        state.thinking, P,
        "the popped chunk is retained before the fallible announce"
    );
    stream
        .quiesce(&TurnPurpose::Answer, &mut state.thinking)
        .await
        .expect("cleanup drains the remaining received chunk");
    assert_eq!(state.thinking, " \nПrefix\t😀");
    persist_partial_reasoning(&context, "ps-run", &TurnPurpose::Answer).await;
    assert_eq!(
        durable_thinking_text(&fixture, "ps-run").await,
        " \nПrefix\t😀",
        "both chunks are durable"
    );
    assert_eq!(
        thinking_rows(&fixture, 1).await,
        vec![" \nПrefix\t😀".to_owned()],
        "the full P+S prefix, never a suffix-only row"
    );
    assert_eq!(thinking_receipts(&fixture, "ps-run").await, 1);
    let pending = crate::storage::db::queries::runs::reasoning::materialize_pending_reasoning(
        &fixture.database,
        "ps-run",
    )
    .await
    .unwrap();
    assert!(!pending, "one receipt covers the whole prefix");
}

#[tokio::test]
async fn overflow_rejection_compacts_and_readmits_once() {
    let fixture = Fixture::sqlite().await;
    let store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller, admitted) =
        compaction_run(&fixture, &store, "", "Summary", "stop", 1, None).await;
    let context = accepted_fixture::context(&resources, &caller);
    let result = crate::runs::coordinator::run(&context, admitted, "compact-run", 1)
        .await
        .unwrap();
    assert_eq!(result.answer, "Summary");
    let attempts: i64 = sqlx::query_scalar(
        "select count(*) from provider_route_reservations where run_id='compact-run'",
    )
    .fetch_one(sqlite_pool(&fixture))
    .await
    .unwrap();
    assert_eq!(attempts, 3);
}

#[tokio::test]
async fn overflow_summary_shrinks_without_changing_original_history() {
    let fixture = Fixture::sqlite().await;
    let store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller, admitted) =
        compaction_run(&fixture, &store, "", "Summary", "stop", 1, None).await;
    let context = accepted_fixture::context(&resources, &caller);
    let runtime = crate::runs::coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("fixture-model"),
        Some("compact-account"),
    )
    .await
    .unwrap()
    .remove(0);
    crate::runs::context::transcript(
        &fixture.database,
        &context.data_dir,
        &context.handles.blobs,
        &admitted,
        "Fixture context".into(),
    )
    .await
    .unwrap();
    for text in ["Old task", "Latest request"] {
        crate::runs::coordinator::persist_message(
            &fixture.database,
            admitted.chat_id,
            "user",
            text,
            None,
        )
        .await
        .unwrap();
    }
    let before =
        crate::storage::db::queries::conversations::load_chat(&fixture.database, admitted.chat_id)
            .await
            .unwrap();
    let messages = vec![
        ChatMessage::text(crate::providers::ChatRole::User, "Old task"),
        ChatMessage::text(crate::providers::ChatRole::User, "Latest request"),
    ];
    let next = crate::runs::compaction::compact(
        &context,
        &admitted,
        &runtime,
        &[],
        &messages,
        "compact-run",
    )
    .await
    .unwrap();
    assert!(next.iter().any(|m| m.content == "Latest request"));
    let history =
        crate::storage::db::queries::conversations::load_chat(&fixture.database, admitted.chat_id)
            .await
            .unwrap();
    let user_rows = |rows: Vec<crate::conversations::StoredMessage>| {
        rows.into_iter()
            .filter(|row| row.role == "user")
            .map(|row| (row.id, row.content))
            .collect::<Vec<_>>()
    };
    assert_eq!(user_rows(history), user_rows(before));
}

#[tokio::test]
async fn overflow_unmeasured_pending_history_triggers_compaction() {
    let fixture = Fixture::sqlite().await;
    let store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller, admitted) =
        compaction_run(&fixture, &store, "", "Summary", "stop", 0, None).await;
    crate::runs::coordinator::persist_message(
        &fixture.database,
        1,
        "user",
        &"x".repeat(330000),
        None,
    )
    .await
    .unwrap();
    crate::runs::coordinator::persist_message(&fixture.database, 1, "user", "Latest request", None)
        .await
        .unwrap();
    let context = accepted_fixture::context(&resources, &caller);
    crate::runs::coordinator::run(&context, admitted, "compact-run", 1)
        .await
        .unwrap();
    let checkpoints: i64 =
        sqlx::query_scalar("select count(*) from messages where role='runtime_compaction'")
            .fetch_one(sqlite_pool(&fixture))
            .await
            .unwrap();
    assert_eq!(checkpoints, 1);
}

#[tokio::test]
async fn overflow_separate_input_limit_triggers_compaction() {
    let fixture = Fixture::sqlite().await;
    let store = CredentialStore::open_in(&fixture.root).unwrap();
    let (resources, caller, admitted) =
        compaction_run(&fixture, &store, "", "Summary", "stop", 0, Some(20000)).await;
    crate::runs::coordinator::persist_message(
        &fixture.database,
        1,
        "user",
        &"x".repeat(70000),
        None,
    )
    .await
    .unwrap();
    crate::runs::coordinator::persist_message(&fixture.database, 1, "user", "Latest request", None)
        .await
        .unwrap();
    let context = accepted_fixture::context(&resources, &caller);
    crate::runs::coordinator::run(&context, admitted, "compact-run", 1)
        .await
        .unwrap();
    let checkpoints: i64 =
        sqlx::query_scalar("select count(*) from messages where role='runtime_compaction'")
            .fetch_one(sqlite_pool(&fixture))
            .await
            .unwrap();
    assert_eq!(checkpoints, 1);
}

#[tokio::test]
async fn overflow_retained_continuation_fits_without_restoring_large_tool_bodies() {
    let fixture = Fixture::sqlite().await;
    let store = CredentialStore::open_in(&fixture.root).unwrap();
    let summary = Box::leak("Summary ".repeat(3000).into_boxed_str());
    let (resources, caller, admitted) =
        compaction_run(&fixture, &store, "", summary, "stop", 0, Some(20000)).await;
    let context = accepted_fixture::context(&resources, &caller);
    let runtime = crate::runs::coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("fixture-model"),
        Some("compact-account"),
    )
    .await
    .unwrap()
    .remove(0);
    let mut call = ChatMessage::text(crate::providers::ChatRole::Assistant, "Read the file");
    call.tool_calls.push(crate::providers::ToolCall {
        id: "read-1".into(),
        name: "file_read".into(),
        arguments: serde_json::json!({"path":"x".repeat(40000)}),
    });
    let body = "x".repeat(100000);
    let mut tool = ChatMessage::text(crate::providers::ChatRole::Tool, &body);
    tool.tool_call_id = Some("read-1".into());
    tool.tool_name = Some("file_read".into());
    for (role, message) in [("assistant", &call), ("tool", &tool)] {
        crate::runs::coordinator::persist_message(
            &fixture.database,
            1,
            role,
            &message.content,
            Some(message),
        )
        .await
        .unwrap();
    }
    let (messages, _) = crate::runs::context::transcript(
        &fixture.database,
        &context.data_dir,
        &context.handles.blobs,
        &admitted,
        "Fixture context".into(),
    )
    .await
    .unwrap();
    let next = crate::runs::compaction::compact(
        &context,
        &admitted,
        &runtime,
        &[],
        &messages,
        "compact-run",
    )
    .await
    .unwrap();
    assert!(next.iter().any(|m| m.content == admitted.prompt));
    assert!(next.iter().all(|m| m.content != body));
    assert!(crate::runs::compaction::estimate(&next, &[]) <= 20000);
    assert!(messages.iter().any(|m| m.content == body));
    let (reloaded, _) = crate::runs::context::transcript(
        &fixture.database,
        &context.data_dir,
        &context.handles.blobs,
        &admitted,
        "Fixture context".into(),
    )
    .await
    .unwrap();
    assert_eq!(reloaded, next);
    assert!(
        crate::storage::db::queries::conversations::load_chat(&fixture.database, 1)
            .await
            .unwrap()
            .iter()
            .any(|row| row.content == body)
    );
}
