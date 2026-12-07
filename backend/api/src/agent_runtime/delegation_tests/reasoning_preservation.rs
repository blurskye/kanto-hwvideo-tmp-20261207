//! Provider-public reasoning retention through the real runtime and durable
//! history.
//!
//! User-observed "thinking clipping" predates this architecture port. The
//! frontend owner traced the visible crop to `history::replace` rebuilding a
//! just-streamed body from the 4096-character preview; that belongs to the UI,
//! not to storage. These fixtures prove the backend half: the runtime and the
//! authorized transcript projections keep every received reasoning delta
//! through success, tool turns, cancellation and transport EOF, and they never
//! misreport the available length. They drive an owned loopback provider through
//! the real `ensure_run_started` coordinator path into temporary SQLite, then
//! read public history through the same authorized preview/content projections
//! the graphical client uses.
//!
//! Covered boundaries:
//! - long multi-byte reasoning far past the 4096-character transcript preview,
//!   with begin/middle/end markers and exact equality against the received
//!   deltas and against paged reconstruction;
//! - irregular HTTP/UTF-8 chunk boundaries and reasoning interleaved with a real
//!   tool turn across two provider calls;
//! - cancellation and transport EOF mid-turn: reasoning the provider already
//!   delivered must still be readable after the attempt settles;
//! - thirty-second held tail for cancellation. The provider really starts and
//!   delivers bytes before the cancellation request.
use super::super::AdmittedRunRequest;
use dioxus::server::axum::{
    self,
    extract::State,
    routing::{get, post},
    Json, Router,
};

use kanto_contracts::conversations::transcript::{
    ContentRequest, TranscriptRequest, CONTENT_CHARS,
};
use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
use kanto_contracts::runs::{AgentEvent, RunLifecycleState};
use kanto_runtime::conversations::transcript;
use kanto_runtime::credentials::store::CredentialStore;
use kanto_runtime::runs::{coordinator, coordinator::RunContext, events, lifecycle};
use kanto_runtime::storage::db::queries::runs as repository;
use kanto_runtime::storage::db::queries::runs::reasoning::LEGACY_RECOVERY_LABEL;
use kanto_runtime::storage::installed::DurableStore;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures_util::StreamExt as _;

const MARKER_BEGIN: &str = "REASONING-BEGIN";
const MARKER_MIDDLE: &str = "REASONING-MIDDLE";
const MARKER_END: &str = "REASONING-END";
const TOOL_MARKER_FILE: &str = "reasoning-proof.txt";

#[derive(Default)]
struct Loopback {
    calls: Mutex<Vec<Value>>,
    /// Held-tail scenarios (REASONING_HELD*, REASONING_HELD_PROMOTED) stream
    /// their reasoning head immediately, then await this release before the
    /// terminal tail. The test fills it before starting the run.
    hold: tokio::sync::Mutex<Option<tokio::sync::oneshot::Receiver<()>>>,
}

async fn models() -> Json<Value> {
    Json(json!({"data":[{
        "id":"reasoning-fixture-model",
        "limit":{"context":100000,"output":1000},
        "modalities":{"input":["text"],"output":["text"]},
        "tool_call":true,
        "reasoning":true
    }]}))
}

fn delta_frame(text: &str) -> Value {
    json!({"choices":[{"index":0,"delta":{"reasoning_content":text},"finish_reason":null}]})
}

fn answer_frame(text: &str) -> Value {
    json!({"choices":[{"index":0,"delta":{"content":text},"finish_reason":null}]})
}

fn finish_frame(reason: &str) -> Value {
    json!({"choices":[{"index":0,"delta":{},"finish_reason":reason}]})
}

fn sse(events: &[Value], done: bool) -> String {
    let mut body = String::new();
    for event in events {
        body.push_str("data: ");
        body.push_str(&event.to_string());
        body.push_str("\n\n");
    }
    if done {
        body.push_str("data: [DONE]\n\n");
    }
    body
}

/// One SSE frame per delivered reasoning piece, sized irregularly and always on
/// a valid UTF-8 boundary. The transport layer below then re-splits the byte
/// stream itself, including through the middle of a multi-byte scalar.
fn reasoning_frames(text: &str) -> Vec<Value> {
    const SIZES: [usize; 10] = [1, 7, 64, 512, 3, 128, 2048, 5, 333, 17];
    let mut frames = Vec::new();
    let mut current = String::new();
    let mut current_chars = 0usize;
    let mut step = 0usize;
    for character in text.chars() {
        current.push(character);
        current_chars += 1;
        if current_chars >= SIZES[step % SIZES.len()] {
            frames.push(delta_frame(&current));
            current.clear();
            current_chars = 0;
            step += 1;
        }
    }
    if !current.is_empty() {
        frames.push(delta_frame(&current));
    }
    frames
}

/// Split a response body at deliberately irregular byte offsets so the client
/// observes chunk boundaries in the middle of UTF-8 scalars and SSE lines.
fn irregular_body(body: &str) -> axum::body::Body {
    const SIZES: [usize; 13] = [1, 7, 1023, 3, 64, 2048, 17, 4096, 5, 333, 2, 900, 1];
    let bytes = body.as_bytes();
    let mut chunks: Vec<Result<axum::body::Bytes, std::convert::Infallible>> = Vec::new();
    let mut index = 0usize;
    let mut step = 0usize;
    while index < bytes.len() {
        let end = (index + SIZES[step % SIZES.len()]).min(bytes.len());
        chunks.push(Ok(axum::body::Bytes::copy_from_slice(&bytes[index..end])));
        index = end;
        step += 1;
    }
    axum::body::Body::from_stream(futures_util::stream::iter(chunks))
}

/// A stream body that delivers the reasoning head immediately and the held
/// terminal tail only after a real delay. The runtime must have committed the
/// head to the durable event log before cancellation closes the turn.
fn paced_body(head: Vec<u8>, delay: Duration, tail: Vec<u8>) -> axum::body::Body {
    let head = head
        .chunks(7)
        .map(|chunk| Ok::<_, std::convert::Infallible>(axum::body::Bytes::copy_from_slice(chunk)))
        .collect::<Vec<_>>();
    let head = futures_util::stream::iter(head);
    let tail = futures_util::stream::once(async move {
        tokio::time::sleep(delay).await;
        Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(tail))
    });
    axum::body::Body::from_stream(head.chain(tail))
}

fn event_stream(body: axum::body::Body) -> axum::response::Response {
    axum::response::Response::builder()
        .header(axum::http::header::CONTENT_TYPE, "text/event-stream")
        .body(body)
        .expect("fixture response builds")
}

fn long_reasoning() -> String {
    format!(
        "{MARKER_BEGIN}|{}|{MARKER_MIDDLE}|{}|{MARKER_END}",
        "界".repeat(3000),
        "🙂".repeat(2000),
    )
}

fn short_reasoning(label: &str) -> String {
    format!(
        "{MARKER_BEGIN}:{label}|{}|{MARKER_END}:{label}",
        "한".repeat(64)
    )
}

async fn infer(
    State(server): State<Arc<Loopback>>,
    Json(body): Json<Value>,
) -> axum::response::Response {
    server.calls.lock().unwrap().push(body.clone());
    assert_eq!(body["model"], "reasoning-fixture-model");
    let users = body["messages"]
        .as_array()
        .expect("messages array")
        .iter()
        .filter(|message| message["role"] == "user")
        .map(|message| message["content"].to_string())
        .collect::<String>();
    let marker = |name: &str| users.contains(name);
    let has_tool_result = body["messages"]
        .as_array()
        .expect("messages array")
        .iter()
        .any(|message| message["role"] == "tool");

    if marker("REASONING_TOOL_TURNS") {
        if has_tool_result {
            let reasoning = short_reasoning("SECOND");
            let mut frames = reasoning_frames(&reasoning);
            frames.push(answer_frame("tool turn complete after reasoning"));
            frames.push(finish_frame("stop"));
            return event_stream(irregular_body(&sse(&frames, true)));
        }
        let reasoning = short_reasoning("FIRST");
        let mut frames = reasoning_frames(&reasoning);
        let arguments =
            json!({"patch": format!("*** Begin Patch\n*** Add File: {TOOL_MARKER_FILE}\n+written after reasoning\n*** End Patch")}).to_string();
        frames.push(json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"reasoning-call","type":"function","function":{"name":"file_patch","arguments":arguments}}]},"finish_reason":null}]}));
        frames.push(finish_frame("tool_calls"));
        return event_stream(irregular_body(&sse(&frames, true)));
    }
    if marker("REASONING_LONG_SUCCESS") {
        let reasoning = long_reasoning();
        let mut frames = reasoning_frames(&reasoning);
        frames.push(answer_frame("final answer after reasoning"));
        frames.push(finish_frame("stop"));
        return event_stream(irregular_body(&sse(&frames, true)));
    }
    if marker("REASONING_PROMOTED") {
        let reasoning = short_reasoning("PROMOTED");
        let mut frames = reasoning_frames(&reasoning);
        // Reasoning with no answer text and an explicit stop: the runtime
        // promotes the orphaned reasoning into the answer.
        frames.push(finish_frame("stop"));
        return event_stream(irregular_body(&sse(&frames, true)));
    }
    if marker("REASONING_EQUAL_SEGMENTS") {
        let reasoning = short_reasoning("EQUAL");
        let mut frames = reasoning_frames(&reasoning);
        if has_tool_result {
            frames.push(answer_frame("equal segments complete"));
            frames.push(finish_frame("stop"));
        } else {
            let arguments =
                json!({"patch": format!("*** Begin Patch\n*** Add File: {TOOL_MARKER_FILE}\n+equal segments\n*** End Patch")}).to_string();
            frames.push(json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"equal-segments-call","type":"function","function":{"name":"file_patch","arguments":arguments}}]},"finish_reason":null}]}));
            frames.push(finish_frame("tool_calls"));
        }
        return event_stream(irregular_body(&sse(&frames, true)));
    }
    if marker("REASONING_CANCEL") {
        let reasoning = short_reasoning("CANCEL");
        let frames = reasoning_frames(&reasoning);
        let head = sse(&frames, false).into_bytes();
        // The run must be cancelled while this tail is still held: it is the
        // only place a completion could come from.
        let tail = sse(&[finish_frame("stop")], true).into_bytes();
        return event_stream(paced_body(head, Duration::from_secs(60), tail));
    }
    if marker("REASONING_EOF") {
        let reasoning = short_reasoning("EOF");
        let frames = reasoning_frames(&reasoning);
        // No finish reason and no terminal frame: a truncated transport, not
        // a completed answer.
        return event_stream(irregular_body(&sse(&frames, false)));
    }
    if marker("REASONING_HELD") || marker("REASONING_HELD_PROMOTED") {
        let promoted = marker("REASONING_HELD_PROMOTED");
        let reasoning = short_reasoning(if promoted { "HELD-PROMOTED" } else { "HELD" });
        let head = sse(&reasoning_frames(&reasoning), false).into_bytes();
        let tail = if promoted {
            sse(&[finish_frame("stop")], true).into_bytes()
        } else {
            sse(&[answer_frame("held answer"), finish_frame("stop")], true).into_bytes()
        };
        // The head really is delivered (and durably ordered by the runtime)
        // before this awaits the test's release.
        let release = server.hold.lock().await.take();
        let tail = async move {
            if let Some(release) = release {
                let _ = release.await;
            }
            Ok::<_, std::convert::Infallible>(axum::body::Bytes::from(tail))
        };
        let head = head
            .chunks(7)
            .map(|chunk| {
                Ok::<_, std::convert::Infallible>(axum::body::Bytes::copy_from_slice(chunk))
            })
            .collect::<Vec<_>>();
        return event_stream(axum::body::Body::from_stream(
            futures_util::stream::iter(head).chain(futures_util::stream::once(tail)),
        ));
    }
    // Every fixture scenario selects its response through a prompt marker; an
    // unclassified request means the transcript did not carry the user turn,
    // and the fixture must fail loudly instead of inventing a body.
    panic!(
        "loopback provider received an unclassified request; user content did not match a fixture marker: {users}"
    );
}

async fn start_and_wait(
    context: &RunContext<'_>,
    database: &kanto_runtime::storage::db::Database,
    chat: i64,
    run_id: &str,
    request: &Value,
    prompt: &str,
) -> RunLifecycleState {
    insert_run_with_user_turn(context, chat, run_id, request, prompt).await;
    coordinator::ensure_run_started(context, run_id)
        .await
        .unwrap();
    wait_terminal(database, run_id).await;
    lifecycle::status(database, run_id).await.unwrap().unwrap()
}

/// Actual common preparation/acceptance commits user turn and shared limits
/// together before this fixture drives the original coordinator.
async fn insert_run_with_user_turn(
    context: &RunContext<'_>,
    chat: i64,
    run_id: &str,
    request: &Value,
    prompt: &str,
) {
    let request: AdmittedRunRequest = serde_json::from_value(request.clone()).unwrap();
    assert_eq!(request.prompt(), prompt);
    super::saved_budget::queue(context, run_id, chat, &request).await;
}

async fn wait_terminal(database: &kanto_runtime::storage::db::Database, run_id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    loop {
        let status = lifecycle::status(database, run_id).await.unwrap();
        if status.is_some_and(lifecycle::is_terminal) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "attempt {run_id} did not settle: {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn thinking_events(database: &kanto_runtime::storage::db::Database, run_id: &str) -> String {
    let mut text = String::new();
    for (_, event) in events::events_after(database, run_id, 0).await.unwrap() {
        if let AgentEvent::ThinkingDelta { text: delta } = event {
            text.push_str(&delta);
        }
    }
    text
}

async fn thinking_messages(
    database: &kanto_runtime::storage::db::Database,
    chat: i64,
) -> Vec<String> {
    kanto_runtime::storage::db::queries::conversations::load_chat(database, chat)
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == "thinking")
        .map(|message| message.content)
        .collect()
}

async fn completion_receipts(
    database: &kanto_runtime::storage::db::Database,
    run_id: &str,
) -> usize {
    events::events_after(database, run_id, 0)
        .await
        .unwrap()
        .into_iter()
        .filter(|(_, event)| matches!(event, AgentEvent::ThinkingCompleted))
        .count()
}

async fn run_events(
    database: &kanto_runtime::storage::db::Database,
    run_id: &str,
) -> Vec<AgentEvent> {
    events::events_after(database, run_id, 0)
        .await
        .unwrap()
        .into_iter()
        .map(|(_, event)| event)
        .collect()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scenario {
    Settled,
    Cancelled,
    Truncated,
}

async fn check(scenario: Scenario) {
    for key in ["NO_PROXY", "no_proxy"] {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, "localhost,127.0.0.1,::1");
        }
    }
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::temp_dir().join(format!(
        "kanto-reasoning-retention-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let project_path = root.join("project");
    std::fs::create_dir(&project_path).unwrap();

    let server = Arc::new(Loopback::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/models", get(models))
        .route("/chat/completions", post(infer))
        .with_state(server.clone());
    let provider = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    let database_url = format!("sqlite://{}", root.join("fixture.sqlite3").display());
    let store = DurableStore::connect(&database_url).await.unwrap();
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
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let session = store.identity().issue_session("owner", now).await.unwrap();
    let owner = store
        .identity()
        .authenticate(&session.token, now)
        .await
        .unwrap()
        .unwrap();
    let selected = kanto_runtime::projects::selection::select(
        &store.database,
        &owner,
        kanto_contracts::projects::ProjectTarget::Directory(
            project_path.to_string_lossy().into_owned(),
        ),
        None,
    )
    .await
    .unwrap();
    let grant = selected.directory.unwrap().id;

    let credential_store = CredentialStore::open_in(&root).unwrap();
    let resources = kanto_runtime::resources::RuntimeResources::from_store_and_credential_store(
        store.clone(),
        credential_store.clone(),
        &root,
    )
    .unwrap();
    let credentials = resources.credentials.clone();
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    kanto_runtime::providers::accounts::service::connect_account(
        &store.database,
        &credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "reasoning-fixture-connect".into(),
            expected_revision: None,
            id: "reasoning-fixture-account".into(),
            provider_id: "custom".into(),
            label: "Reasoning retention fixture".into(),
            credential: json!({
                "api_key": "fixture-only",
                "models_url": format!("{origin}/models"),
                "inference_url": format!("{origin}/chat/completions"),
                "protocol": "openai_compatible"
            })
            .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();

    let context = resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    // Fixtures test direct tool calls; the default codemode is Only, so pin Off here.
    assert!(caller.runtime_matches(&resources));
    caller.verify().await.unwrap();
    let mut pinned =
        kanto_runtime::configuration::service::load(&resources.store.database, caller.principal())
            .await
            .unwrap();
    pinned.preferences.model_rules.all.codemode =
        Some(kanto_contracts::configuration::Codemode::Off);
    kanto_runtime::configuration::service::save_verified(&resources, &caller, pinned)
        .await
        .unwrap();
    let configuration = super::saved_budget::save(
        &resources,
        &caller,
        kanto_contracts::configuration::OrdinaryChatBudget {
            model_attempts: 3,
            tool_calls: 2,
            elapsed_seconds: 120,
        },
    )
    .await;
    let revision = coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("reasoning-fixture-model"),
        Some("reasoning-fixture-account"),
    )
    .await
    .unwrap()[0]
        .catalog_revision;
    kanto_runtime::storage::db::migrations::bots::migrate(&store.database)
        .await
        .unwrap();
    let request_value = |chat: i64, prompt: &str| -> Value {
        json!({
            "chat_id": chat,
            "prompt": prompt,
            "instructions": "Frozen reasoning-retention fixture rules.",
            "execution_principal": "owner",
            "access_scope": "full_access",
            "preferred_provider_id": "custom",
            "preferred_model_id": "reasoning-fixture-model",
            "preferred_account_id": "reasoning-fixture-account",
            "catalog_revision": revision,
            "workspace_id": grant,
            "configuration": configuration,
        })
    };
    let start = |chat: i64, prompt: &str| -> AdmittedRunRequest {
        serde_json::from_value(request_value(chat, prompt)).unwrap()
    };

    if scenario == Scenario::Settled {
        // Long multi-byte reasoning far past the transcript preview must survive
        // success exactly, including authorized full paging.
        let expected = long_reasoning();
        let chat = store.create_chat("Reasoning success").await.unwrap();
        let prompt = "REASONING_LONG_SUCCESS deliver long reasoning";
        let status = start_and_wait(
            &context,
            &store.database,
            chat,
            "reasoning-long",
            &request_value(chat, prompt),
            prompt,
        )
        .await;
        assert_eq!(status, RunLifecycleState::Completed);
        assert_eq!(
            server.calls.lock().unwrap().len(),
            1,
            "the long-reasoning turn must reach the provider exactly once"
        );
        assert_eq!(
            thinking_events(&store.database, "reasoning-long").await,
            expected,
            "every received reasoning delta must be durable"
        );
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec![expected.clone()],
            "the completed turn must persist the exact reasoning text once"
        );
        let page = transcript::page(
            &store.database,
            &owner,
            &TranscriptRequest {
                chat_id: chat,
                before: None,
                through: i64::MAX,
                limit: 20,
            },
            None,
        )
        .await
        .unwrap();
        let entry = page
            .entries
            .iter()
            .find(|entry| entry.message.role == "thinking")
            .expect("the thinking entry is part of public history");
        assert_eq!(
            entry.content_chars,
            expected.chars().count() as u64,
            "the preview must report the true available length"
        );
        assert_eq!(
            entry.message.content,
            expected
                .chars()
                .take(CONTENT_CHARS as usize)
                .collect::<String>(),
            "the preview is a bounded prefix, never a substitute for the full text"
        );
        let mut rebuilt = String::new();
        let mut offset = 0u32;
        loop {
            let content = transcript::content(
                &store.database,
                &owner,
                &ContentRequest {
                    chat_id: chat,
                    message_id: entry.message.id,
                    offset,
                },
            )
            .await
            .unwrap()
            .expect("authorized content page");
            assert_eq!(content.total_chars, expected.chars().count() as u64);
            if content.text.is_empty() {
                break;
            }
            rebuilt.push_str(&content.text);
            offset = offset.saturating_add(content.text.chars().count() as u32);
            if u64::from(offset) >= content.total_chars {
                break;
            }
        }
        assert_eq!(
            rebuilt, expected,
            "content paging must reconstruct the exact reasoning text"
        );

        // Reasoning interleaved with a real tool turn: both turns remain readable
        // in order and the tool really ran.
        let first = short_reasoning("FIRST");
        let second = short_reasoning("SECOND");
        let chat = store.create_chat("Reasoning tool turns").await.unwrap();
        let before = server.calls.lock().unwrap().len();
        let prompt = "REASONING_TOOL_TURNS reason, call the tool, reason again";
        let status = start_and_wait(
            &context,
            &store.database,
            chat,
            "reasoning-tool",
            &request_value(chat, prompt),
            prompt,
        )
        .await;
        assert_eq!(status, RunLifecycleState::Completed);
        assert_eq!(
            server.calls.lock().unwrap().len(),
            before + 2,
            "the tool turn requires exactly one follow-up provider call"
        );
        assert_eq!(
            std::fs::read_to_string(project_path.join(TOOL_MARKER_FILE)).unwrap(),
            "written after reasoning\n"
        );
        std::fs::remove_file(project_path.join(TOOL_MARKER_FILE)).unwrap();
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec![first.clone(), second.clone()],
            "each turn keeps its own exact reasoning"
        );
        assert_eq!(
            thinking_events(&store.database, "reasoning-tool").await,
            format!("{first}{second}")
        );

        // Two distinct segments with identical reasoning text stay two official
        // facts; no content-based provenance guess may collapse them.
        let equal = short_reasoning("EQUAL");
        let chat = store.create_chat("Reasoning equal segments").await.unwrap();
        let before = server.calls.lock().unwrap().len();
        let prompt = "REASONING_EQUAL_SEGMENTS repeat identical reasoning across a tool turn";
        let status = start_and_wait(
            &context,
            &store.database,
            chat,
            "reasoning-equal",
            &request_value(chat, prompt),
            prompt,
        )
        .await;
        assert_eq!(status, RunLifecycleState::Completed);
        assert_eq!(
            server.calls.lock().unwrap().len(),
            before + 2,
            "the equal-segment tool turn requires exactly one follow-up provider call"
        );
        std::fs::remove_file(project_path.join(TOOL_MARKER_FILE)).unwrap();
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec![equal.clone(), equal.clone()],
            "identical text from two live segments is two facts"
        );
        assert_eq!(
            completion_receipts(&store.database, "reasoning-equal").await,
            2,
            "each live segment records its own receipt"
        );
    }

    if scenario == Scenario::Cancelled {
        // Cancellation wins a held turn; reasoning already delivered stays readable.
        let chat = store.create_chat("Reasoning cancelled").await.unwrap();
        let prompt = "REASONING_CANCEL hold the completion while the user stops";
        insert_run_with_user_turn(
            &context,
            chat,
            "reasoning-cancel",
            &request_value(chat, prompt),
            prompt,
        )
        .await;
        let before = server.calls.lock().unwrap().len();
        coordinator::ensure_run_started(&context, "reasoning-cancel")
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let expected = short_reasoning("CANCEL");
        loop {
            if thinking_events(&store.database, "reasoning-cancel")
                .await
                .contains(MARKER_END)
            {
                break;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the held provider never delivered reasoning before cancellation"
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(
            server.calls.lock().unwrap().len(),
            before + 1,
            "the held turn reached the provider exactly once"
        );
        kanto_runtime::runs::cancellation::request_cancellation(
            &store.database,
            "reasoning-cancel",
        )
        .await
        .unwrap();
        wait_terminal(&store.database, "reasoning-cancel").await;
        assert_eq!(
            lifecycle::status(&store.database, "reasoning-cancel")
                .await
                .unwrap(),
            Some(RunLifecycleState::Cancelled)
        );
        let received = thinking_events(&store.database, "reasoning-cancel").await;
        assert_eq!(
            received, expected,
            "the provider really delivered the full reasoning before cancellation"
        );
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec![received],
            "cancellation must not drop reasoning the user already received"
        );
    }

    if scenario == Scenario::Truncated {
        // Transport EOF after reasoning is incomplete, not a completion; the
        // received reasoning still has to be readable.
        let chat = store.create_chat("Reasoning EOF").await.unwrap();
        let before = server.calls.lock().unwrap().len();
        let prompt = "REASONING_EOF truncate after reasoning";
        let status = start_and_wait(
            &context,
            &store.database,
            chat,
            "reasoning-eof",
            &request_value(chat, prompt),
            prompt,
        )
        .await;
        assert_eq!(
            status,
            RunLifecycleState::Failed,
            "a truncated transport must not complete"
        );
        assert_eq!(
            server.calls.lock().unwrap().len(),
            before + 1,
            "the truncated turn must reach the provider exactly once"
        );
        let received = thinking_events(&store.database, "reasoning-eof").await;
        assert_eq!(
            received,
            short_reasoning("EOF"),
            "the provider really delivered the full reasoning before EOF"
        );
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec![received],
            "a failed turn must keep the reasoning it actually received"
        );
    }

    if scenario == Scenario::Settled {
        // Normal multi-turn success leaves no recoverable segment: each turn's
        // receipt is durable with its row, so recovery has nothing to duplicate.
        assert!(
            !kanto_runtime::storage::db::queries::runs::reasoning::materialize_pending_reasoning(
                &store.database,
                "reasoning-long",
            )
            .await
            .unwrap(),
            "a committed turn must not be re-materialized"
        );

        // Orphaned-thinking promotion writes the assistant row and both receipts
        // atomically: the promotion marker is never durable without the text.
        let chat = store.create_chat("Reasoning promoted").await.unwrap();
        let promoted_text = short_reasoning("PROMOTED");
        let before = server.calls.lock().unwrap().len();
        let prompt = "REASONING_PROMOTED return only reasoning";
        let status = start_and_wait(
            &context,
            &store.database,
            chat,
            "reasoning-promoted",
            &request_value(chat, prompt),
            prompt,
        )
        .await;
        assert_eq!(status, RunLifecycleState::Completed);
        assert_eq!(
            server.calls.lock().unwrap().len(),
            before + 1,
            "the promoted turn reached the provider exactly once"
        );
        let messages =
            kanto_runtime::storage::db::queries::conversations::load_chat(&store.database, chat)
                .await
                .unwrap();
        assert!(
            messages
                .iter()
                .any(|message| message.role == "assistant" && message.content == promoted_text),
            "the promoted reasoning must be durable as the assistant answer"
        );
        assert!(
            thinking_messages(&store.database, chat).await.is_empty(),
            "the promoted segment is not duplicated as reasoning"
        );
        let events = run_events(&store.database, "reasoning-promoted").await;
        assert!(
            events
                .iter()
                .any(|event| matches!(event, AgentEvent::ThinkingPromotedToAnswer)),
            "the promotion receipt is durable"
        );
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event, AgentEvent::ThinkingCompleted))
                .count(),
            1,
            "the promoted segment has exactly one completion receipt"
        );
        assert!(
            !kanto_runtime::storage::db::queries::runs::reasoning::materialize_pending_reasoning(
                &store.database,
                "reasoning-promoted",
            )
            .await
            .unwrap(),
            "the committed promotion leaves nothing for recovery to duplicate"
        );

        // A running attempt killed by a restart: recovery materializes the received
        // reasoning, settles Interrupted exactly once, and never retries the
        // provider or tools.
        let chat = store.create_chat("Reasoning recovery").await.unwrap();
        let request = start(chat, "RECOVERY_MATERIALIZE no provider effect");
        super::saved_budget::queue(&context, "reasoning-recovery", chat, &request).await;
        lifecycle::mark_running(&store.database, "reasoning-recovery")
            .await
            .unwrap();
        for part in ["RECOVER-", "界", "-TEXT"] {
            events::append_event(
                &store.database,
                "reasoning-recovery",
                &AgentEvent::ThinkingDelta {
                    text: part.to_owned(),
                },
            )
            .await
            .unwrap();
        }
        let before = server.calls.lock().unwrap().len();
        coordinator::ensure_run_started(&context, "reasoning-recovery")
            .await
            .unwrap();
        assert_eq!(
            lifecycle::status(&store.database, "reasoning-recovery")
                .await
                .unwrap(),
            Some(RunLifecycleState::Interrupted)
        );
        assert_eq!(
            server.calls.lock().unwrap().len(),
            before,
            "restart recovery must not replay an ambiguous provider attempt"
        );
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec!["RECOVER-界-TEXT".to_owned()],
            "received reasoning reaches the transcript before settlement"
        );
        assert_eq!(
            completion_receipts(&store.database, "reasoning-recovery").await,
            1,
            "materialization records exactly one segment receipt"
        );
        assert!(
            !run_events(&store.database, "reasoning-recovery")
                .await
                .iter()
                .any(|event| matches!(event, AgentEvent::RunStarted { .. })),
            "a restart-interrupted attempt must not start a new turn"
        );
        // Repeated recovery of the settled run is a no-op, not a duplicate row.
        coordinator::ensure_run_started(&context, "reasoning-recovery")
            .await
            .unwrap();
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec!["RECOVER-界-TEXT".to_owned()]
        );
        assert_eq!(
            completion_receipts(&store.database, "reasoning-recovery").await,
            1
        );

        // Pre-atomic legacy crash: a split write saved the thinking row but not its
        // receipt, and an intervening public row means content can never identify
        // it. The run predates the atomic protocol (reasoning_protocol=0), so the
        // reconstruction is labeled user-visibly instead of presented as an
        // ordinary provider fact; the legacy row stays untouched and the event log
        // remains the evidence of record.
        let chat = store.create_chat("Reasoning legacy crash").await.unwrap();
        let request = start(chat, "RECOVERY_LEGACY_ROW no provider effect");
        super::saved_budget::queue(&context, "reasoning-legacy", chat, &request).await;
        sqlx::query("update agent_runs set reasoning_protocol=0 where id=$1")
            .bind("reasoning-legacy")
            .execute(store.database.sqlite_pool().unwrap())
            .await
            .unwrap();
        lifecycle::mark_running(&store.database, "reasoning-legacy")
            .await
            .unwrap();
        coordinator::persist_message(&store.database, chat, "thinking", "LEGACY-ROW", None)
            .await
            .unwrap();
        coordinator::persist_message(&store.database, chat, "user", "INTERVENING", None)
            .await
            .unwrap();
        events::append_event(
            &store.database,
            "reasoning-legacy",
            &AgentEvent::ThinkingDelta {
                text: "LEGACY-ROW".to_owned(),
            },
        )
        .await
        .unwrap();
        coordinator::ensure_run_started(&context, "reasoning-legacy")
            .await
            .unwrap();
        assert_eq!(
        thinking_messages(&store.database, chat).await,
        vec![
            "LEGACY-ROW".to_owned(),
            format!("{LEGACY_RECOVERY_LABEL}LEGACY-ROW")
        ],
        "the pre-atomic row is untouched; the received segment is durable and labeled uncertain"
    );
        assert!(
            kanto_runtime::storage::db::queries::conversations::load_chat(&store.database, chat)
                .await
                .unwrap()
                .iter()
                .any(|message| message.role == "user" && message.content == "INTERVENING"),
            "the intervening public row is preserved"
        );
        assert_eq!(
            completion_receipts(&store.database, "reasoning-legacy").await,
            1,
            "recovery records the receipt the legacy crash missed"
        );

        // Materialization writes to the conversation the run row owns, never to a
        // chat id supplied by a stored snapshot.
        let chat = store.create_chat("Reasoning run chat").await.unwrap();
        let other = store.create_chat("Reasoning other chat").await.unwrap();
        let request = start(chat, "RECOVERY_WRONG_CHAT no provider effect");
        let accepted =
            super::saved_budget::queue(&context, "reasoning-wrong-chat", chat, &request).await;
        // Corrupt only the snapshot chat field AFTER genuine original acceptance
        // to probe the recovery owner's canonical row target. Never admit a forged
        // snapshot or fabricate a historical run/ledger to bypass authority.
        let mut corrupt = serde_json::to_value(accepted).unwrap();
        corrupt["chat_id"] = json!(other);
        sqlx::query("update agent_runs set request_json=$1 where id=$2")
            .bind(serde_json::to_string(&corrupt).unwrap())
            .bind("reasoning-wrong-chat")
            .execute(store.database.sqlite_pool().unwrap())
            .await
            .unwrap();
        lifecycle::mark_running(&store.database, "reasoning-wrong-chat")
            .await
            .unwrap();
        events::append_event(
            &store.database,
            "reasoning-wrong-chat",
            &AgentEvent::ThinkingDelta {
                text: "RUN-CHAT-TEXT".to_owned(),
            },
        )
        .await
        .unwrap();
        coordinator::ensure_run_started(&context, "reasoning-wrong-chat")
            .await
            .unwrap();
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec!["RUN-CHAT-TEXT".to_owned()],
            "the run row decides the transcript target"
        );
        assert!(
            thinking_messages(&store.database, other).await.is_empty(),
            "the snapshot chat must not receive recovered text"
        );

        // Competing recoveries converge on exactly one row and one receipt.
        let chat = store.create_chat("Reasoning competing").await.unwrap();
        let request = start(chat, "RECOVERY_COMPETING no provider effect");
        super::saved_budget::queue(&context, "reasoning-competing", chat, &request).await;
        lifecycle::mark_running(&store.database, "reasoning-competing")
            .await
            .unwrap();
        events::append_event(
            &store.database,
            "reasoning-competing",
            &AgentEvent::ThinkingDelta {
                text: "COMPETE".to_owned(),
            },
        )
        .await
        .unwrap();
        let (first, second) = tokio::join!(
            kanto_runtime::storage::db::queries::runs::reasoning::materialize_pending_reasoning(
                &store.database,
                "reasoning-competing",
            ),
            kanto_runtime::storage::db::queries::runs::reasoning::materialize_pending_reasoning(
                &store.database,
                "reasoning-competing",
            ),
        );
        first.unwrap();
        second.unwrap();
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec!["COMPETE".to_owned()],
            "competing recoveries must not duplicate the segment"
        );
        assert_eq!(
            completion_receipts(&store.database, "reasoning-competing").await,
            1
        );

        // Durable cancellation outranks restart ambiguity and still materializes
        // the reasoning the user already received.
        let chat = store
            .create_chat("Reasoning cancelled recovery")
            .await
            .unwrap();
        let request = start(chat, "RECOVERY_CANCELLED no provider effect");
        super::saved_budget::queue(&context, "reasoning-cancelled-recovery", chat, &request).await;
        lifecycle::mark_running(&store.database, "reasoning-cancelled-recovery")
            .await
            .unwrap();
        events::append_event(
            &store.database,
            "reasoning-cancelled-recovery",
            &AgentEvent::ThinkingDelta {
                text: "CANCELLED-TEXT".to_owned(),
            },
        )
        .await
        .unwrap();
        kanto_runtime::runs::cancellation::request_cancellation(
            &store.database,
            "reasoning-cancelled-recovery",
        )
        .await
        .unwrap();
        coordinator::ensure_run_started(&context, "reasoning-cancelled-recovery")
            .await
            .unwrap();
        assert_eq!(
            lifecycle::status(&store.database, "reasoning-cancelled-recovery")
                .await
                .unwrap(),
            Some(RunLifecycleState::Cancelled)
        );
        assert_eq!(
            thinking_messages(&store.database, chat).await,
            vec!["CANCELLED-TEXT".to_owned()],
            "cancellation recovery keeps the received reasoning"
        );

        // The original owner has durably emitted its reasoning prefix while the
        // provider tail is held. Compete with an independent execution registry
        // over the same disposable installation, forcing the owner-lock path.
        let mut competing = resources.clone();
        competing.handles =
            kanto_runtime::resources::RuntimeHandles::new(resources.handles.blobs.clone());
        competing.handles.provider_operations = resources.handles.provider_operations.clone();
        let external = competing.run_context();
        for (run_id, promoted, label) in [
            ("reasoning-held", false, "HELD"),
            ("reasoning-held-promoted", true, "HELD-PROMOTED"),
        ] {
            let chat = store
                .create_chat(if promoted {
                    "Reasoning held promoted"
                } else {
                    "Reasoning held"
                })
                .await
                .unwrap();
            let prompt = if promoted {
                "REASONING_HELD_PROMOTED hold the tail until the barrier passes"
            } else {
                "REASONING_HELD hold the tail until the barrier passes"
            };
            let (release, held) = tokio::sync::oneshot::channel();
            *server.hold.lock().await = Some(held);
            insert_run_with_user_turn(&context, chat, run_id, &request_value(chat, prompt), prompt)
                .await;
            let before = server.calls.lock().unwrap().len();
            coordinator::ensure_run_started(&context, run_id)
                .await
                .unwrap();
            // Deterministic barrier: resume only after the live owner's prefix is
            // durably ordered in the run event log.
            let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
            loop {
                if thinking_events(&store.database, run_id)
                    .await
                    .contains(MARKER_END)
                {
                    break;
                }
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the live owner never delivered its reasoning prefix for {run_id}"
                );
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
            // B resumes with an empty registry: only the held owner lock stands
            // between it and the live prefix.
            assert!(!external
                .handles
                .running_runs
                .lock()
                .unwrap()
                .contains(run_id));
            coordinator::ensure_run_started(&external, run_id)
                .await
                .unwrap();
            assert!(
                thinking_messages(&store.database, chat).await.is_empty(),
                "a second caller must not materialize a live owner's prefix: {run_id}"
            );
            assert_eq!(
                completion_receipts(&store.database, run_id).await,
                0,
                "a second caller must not close the live owner's segment: {run_id}"
            );
            release.send(()).unwrap();
            wait_terminal(&store.database, run_id).await;
            let expected = short_reasoning(label);
            assert_eq!(
                thinking_events(&store.database, run_id).await,
                expected,
                "the full held segment must be durable exactly once: {run_id}"
            );
            if promoted {
                let messages = kanto_runtime::storage::db::queries::conversations::load_chat(
                    &store.database,
                    chat,
                )
                .await
                .unwrap();
                assert_eq!(
                    messages
                        .iter()
                        .filter(|message| message.role == "assistant")
                        .map(|message| message.content.clone())
                        .collect::<Vec<_>>(),
                    vec![expected.clone()],
                    "the held orphaned reasoning promotes to exactly one answer row"
                );
                assert!(thinking_messages(&store.database, chat).await.is_empty());
            } else {
                assert_eq!(
                    thinking_messages(&store.database, chat).await,
                    vec![expected.clone()],
                    "the held segment finishes as exactly one reasoning row"
                );
            }
            assert_eq!(completion_receipts(&store.database, run_id).await, 1);
            assert_eq!(
                server.calls.lock().unwrap().len(),
                before + 1,
                "the held segment must reach the provider exactly once: {run_id}"
            );
            coordinator::ensure_run_started(&external, run_id)
                .await
                .unwrap();
            assert_eq!(
                server.calls.lock().unwrap().len(),
                before + 1,
                "an already-terminal run must never replay: {run_id}"
            );
        }
    } else {
        // Cancellation and EOF leave actual external custody Unknown. Preserve
        // its account pressure; a new scenario uses a separately owned disposable
        // installation, never a refunded/re-admitted operation or larger capacity.
        let unknown: i64 = sqlx::query_scalar(
            "select count(*) from provider_route_reservations where state in ('unknown','partial')",
        )
        .fetch_one(store.database.sqlite_pool().unwrap())
        .await
        .unwrap();
        assert_eq!(
            unknown, 1,
            "the received prefix retains original Unknown pressure"
        );
        let run = if scenario == Scenario::Cancelled {
            "reasoning-cancel"
        } else {
            "reasoning-eof"
        };
        let before = server.calls.lock().unwrap().len();
        coordinator::ensure_run_started(&context, run)
            .await
            .unwrap();
        assert_eq!(
            server.calls.lock().unwrap().len(),
            before,
            "Unknown work is never replayed"
        );
    }
    assert!(resources
        .shutdown_owned_work(Duration::from_secs(5))
        .await
        .clean());
    provider.abort();
    let _ = provider.await;
    std::fs::remove_dir_all(&root).ok();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn reasoning_is_retained_through_success_tools_cancel_and_eof() {
    for scenario in [Scenario::Settled, Scenario::Cancelled, Scenario::Truncated] {
        check(scenario).await;
    }
}
