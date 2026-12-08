//! Genuine registered capabilities through the full HTTP router. Discovery is
//! loopback-only; no native engine, inference, alternate runtime or fake proof.
use crate::{
    auth::http::HttpState,
    host::{headless_frontend, router, Router, ENGINE_MCP_PATH},
};
use axum::{
    body::{to_bytes, Body, Bytes},
    http::{Request, StatusCode},
    response::Response,
    routing::{get, post},
    Json,
};
use kanto_contracts::{
    configuration::OrdinaryChatBudget,
    providers::{
        accounts::ConnectProviderAccountRequest,
        wire::{ChatMessage, ChatRole},
    },
    runs::{access::AccessScope, AgentChatIntent, AgentEvent, AgentRunMode, ToolOutcome},
    tools::ToolPresentation,
};
use kanto_runtime::{
    harness_mcp::http::{
        fixture::{owner_held, RegisteredMcp},
        MCP_BODY_LIMIT, MCP_PROTOCOL_VERSION,
    },
    identity::caller::AuthenticatedCaller,
    projects::{effect, Projects},
    providers::accounts::service::connect_account,
    resources::RuntimeResources,
    storage::{
        db::queries::{
            conversations,
            runs::fixture::{execution_facts, ExecutionFacts},
        },
        installed::DurableStore,
    },
};
use serde_json::{json, Value};
use std::{
    future::Future,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    },
    task::Poll,
    time::Duration,
};
use tower::ServiceExt;

const WAIT: Duration = Duration::from_secs(10);
const CHILD: &str = "KANTO_REGISTERED_HTTP_MCP_FIXTURE";
const FILTER: &str = "host::tests::harness_mcp::registered::registered_mcp_uses_original_owner_through_full_http_router";
const PROMPT: &str = "  original 雪 e\u{301}\r\n\r|▎\0\n";
const EXACT: &str = "  原文 e\u{301} 👩‍💻|▎\n末尾\n";

/// `file_patch` arguments that create `path` with EXACT.
fn add_exact(path: &str) -> Value {
    let lines: String = EXACT.lines().map(|line| format!("+{line}\n")).collect();
    json!({"patch": format!("*** Begin Patch\n*** Add File: {path}\n{lines}*** End Patch")})
}

/// What `file_patch` reports after creating `path` with EXACT.
fn created_exact(path: &str) -> String {
    format!("Created {path}:\n1:   原文 e\u{301} 👩‍💻|▎\n2: 末尾")
}

#[test]
fn registered_mcp_uses_original_owner_through_full_http_router() {
    crate::test_directory::run_in_child(CHILD, FILTER, &[], |root| {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(Box::pin(check(root)));
    });
}

async fn bounded<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(WAIT, future)
        .await
        .expect("registered HTTP MCP handshake exceeded 10 seconds")
}

// Only test waiters/the loopback peer are aborted on panic, never the registered
// runtime call owner. A begun blocking mutation has its own release guard.
struct AbortTask<T>(tokio::task::JoinHandle<T>);
impl<T> Drop for AbortTask<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct ReleaseProbe(Arc<effect::Probe>);
impl Drop for ReleaseProbe {
    fn drop(&mut self) {
        self.0.release();
    }
}

struct Fixture {
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    login: String,
    app: Router,
    project: String,
    project_root: PathBuf,
    models: Arc<AtomicUsize>,
    inference: Arc<AtomicUsize>,
    peer: AbortTask<()>,
}
impl Fixture {
    async fn new(root: &Path) -> Self {
        let models = Arc::new(AtomicUsize::new(0));
        let inference = Arc::new(AtomicUsize::new(0));
        let discovered = models.clone();
        let unexpected = inference.clone();
        let listener = bounded(tokio::net::TcpListener::bind("127.0.0.1:0"))
            .await
            .unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let provider = Router::new()
            .route("/models", get(move || {
                discovered.fetch_add(1, Ordering::SeqCst);
                async { Json(json!({"data":[{"id":"original-model","limit":{"context":100000,"output":1000},
                    "modalities":{"input":["text"],"output":["text"]},"tool_call":true,"reasoning":false}]})) }
            }))
            .route("/chat/completions", post(move || {
                unexpected.fetch_add(1, Ordering::SeqCst);
                async { StatusCode::INTERNAL_SERVER_ERROR }
            }));
        let peer = AbortTask(tokio::spawn(async move {
            axum::serve(listener, provider).await.unwrap();
        }));
        // The isolated config root can hold the fallback vault, outside installation data.
        let data_dir = root.join("data");
        std::fs::create_dir(&data_dir).unwrap();
        let store = bounded(DurableStore::connect_at(
            &format!("sqlite://{}", data_dir.join("fixture.sqlite3").display()),
            &data_dir,
        ))
        .await
        .unwrap();
        let password = bounded(
            store
                .identity()
                .hash_password("disposable registered HTTP fixture password"),
        )
        .await
        .unwrap();
        bounded(
            store
                .identity()
                .create_initial_admin("owner", "Owner", &password, 1),
        )
        .await
        .unwrap();
        let resources = RuntimeResources::from_store(store.clone(), &data_dir).unwrap();
        let login = bounded(
            store
                .identity()
                .issue_session("owner", crate::auth::http::now().unwrap()),
        )
        .await
        .unwrap()
        .token;
        let caller = bounded(AuthenticatedCaller::from_session(
            resources.clone(),
            login.clone(),
        ))
        .await
        .unwrap();
        bounded(caller.verify()).await.unwrap();
        bounded(connect_account(
            &store.database,
            &resources.credentials,
            "owner",
            &ConnectProviderAccountRequest {
                region: String::new(),
                method: String::new(),
                operation_id: "registered-http-connect".into(),
                expected_revision: None,
                id: "original-account".into(),
                provider_id: "custom".into(),
                label: "Disposable registered HTTP fixture".into(),
                credential:
                    json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),
                "inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"})
                    .to_string(),
            },
            &caller,
        ))
        .await
        .unwrap();
        let before = bounded(kanto_runtime::configuration::service::load(
            &store.database,
            caller.principal(),
        ))
        .await
        .unwrap();
        let mut value = before.clone();
        value.preferences.chat_budget = Some(OrdinaryChatBudget {
            model_attempts: 1,
            tool_calls: 1,
            elapsed_seconds: 60,
        });
        let saved = bounded(kanto_runtime::configuration::service::save_verified(
            &resources, &caller, value,
        ))
        .await
        .unwrap();
        let mut preserved = saved;
        preserved.revision = before.revision;
        preserved.preferences.chat_budget = before.preferences.chat_budget;
        assert_eq!(
            preserved, before,
            "only explicit ordinary-chat limits change"
        );
        // A fresh install offers the built-in coding agent as a worker. This test has
        // no worker to delegate to, so its tool list is checked with subagents off.
        // It calls tools directly, so codemode (default Only) is off here too.
        let mut quiet = bounded(kanto_runtime::configuration::service::load(
            &store.database,
            caller.principal(),
        ))
        .await
        .unwrap();
        quiet.preferences.subagents_enabled = false;
        quiet.preferences.model_rules.all.codemode =
            Some(kanto_contracts::configuration::Codemode::Off);
        bounded(kanto_runtime::configuration::service::save_verified(
            &resources, &caller, quiet,
        ))
        .await
        .unwrap();
        let project_root = root.join("project");
        std::fs::create_dir(&project_root).unwrap();
        let project = bounded(
            Projects::new(store.database.clone())
                .register(caller.principal(), project_root.to_str().unwrap()),
        )
        .await
        .unwrap()
        .id;
        // The very same resources registered below are supplied to ALL host
        // middleware and real registered handlers. No proof extension is added.
        let app = router(
            headless_frontend(),
            resources.clone(),
            HttpState::new(&store, resources.data_dir.clone(), "https://kanto.test").unwrap(),
        );
        Self {
            resources,
            caller,
            login,
            app,
            project,
            project_root,
            models,
            inference,
            peer,
        }
    }

    async fn admit(&self, label: &str) -> RegisteredMcp {
        let intent: AgentChatIntent = serde_json::from_value(json!({
            "prompt":PROMPT,"mode":AgentRunMode::Build,"access_scope":AccessScope::WorkspaceWrite,
            "preferred_provider_id":"custom","preferred_model_id":"original-model",
            "preferred_account_id":"original-account","workspace_id":self.project,
        }))
        .unwrap();
        let registered = bounded(RegisteredMcp::admit(
            &self.resources,
            &self.caller,
            intent,
            label,
        ))
        .await
        .unwrap();
        assert!(
            owner_held(&self.resources, registered.run_id()).unwrap(),
            "the existing physical RunOwner is held"
        );
        let request = registered.request();
        assert_eq!(request.prompt().as_bytes(), PROMPT.as_bytes());
        assert_eq!(request.execution_principal(), Some("owner"));
        assert_eq!(request.preferred_provider_id(), Some("custom"));
        assert_eq!(request.preferred_account_id(), Some("original-account"));
        assert_eq!(request.preferred_model_id(), Some("original-model"));
        assert_eq!(request.project_directory_id(), Some(self.project.as_str()));
        assert_eq!(request.access_scope(), Some(AccessScope::WorkspaceWrite));
        assert_eq!(request.mode(), AgentRunMode::Build);
        let facts = bounded(execution_facts(
            &self.resources.store.database,
            registered.run_id(),
        ))
        .await;
        assert!(
            serde_json::from_str::<Value>(&facts.snapshot).unwrap()
                == serde_json::to_value(request).unwrap(),
            "registration retains the exact original admitted snapshot"
        );
        assert_eq!(facts.lifecycle, "running");
        assert_eq!(
            (
                facts.model_used,
                facts.tool_used,
                facts.model_limit,
                facts.tool_limit
            ),
            (0, 0, 1, 1)
        );
        assert!(facts.deadline > crate::auth::http::now().unwrap());
        registered
    }
}

fn rpc(id: u64, method: &str, params: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).unwrap()
}
fn mcp_request(token: &str, session: Option<&str>, body: Body) -> Request<Body> {
    let mut builder = Request::builder()
        .uri(ENGINE_MCP_PATH)
        .method("POST")
        .header("host", "kanto.test")
        .header("origin", "https://kanto.test")
        .header("authorization", format!("Bearer {token}"))
        .header("content-type", "application/json")
        .header("accept", "application/json, text/event-stream")
        .header("mcp-protocol-version", MCP_PROTOCOL_VERSION);
    if let Some(session) = session {
        builder = builder.header("mcp-session-id", session);
    }
    builder.body(body).unwrap()
}
async fn send(f: &Fixture, request: Request<Body>) -> Response {
    bounded(f.app.clone().oneshot(request)).await.unwrap()
}
fn assert_session(response: &Response, session: &str) {
    assert_eq!(
        response.headers().get_all("mcp-session-id").iter().count(),
        1
    );
    assert_eq!(
        response.headers()["mcp-session-id"].to_str().unwrap(),
        session
    );
}
async fn json_reply(f: &Fixture, request: Request<Body>, session: &str) -> Value {
    let response = send(f, request).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/json");
    assert_session(&response, session);
    serde_json::from_slice(
        &bounded(to_bytes(response.into_body(), MCP_BODY_LIMIT))
            .await
            .unwrap(),
    )
    .unwrap()
}
async fn ready(f: &Fixture, registered: &RegisteredMcp) -> String {
    let response = send(f, mcp_request(registered.token(), None, Body::from(rpc(1, "initialize", json!({
        "protocolVersion":MCP_PROTOCOL_VERSION,"capabilities":{},"clientInfo":{"name":"original-http-fixture","version":"1"},
    }))))).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()["content-type"], "application/json");
    let session = response.headers()["mcp-session-id"]
        .to_str()
        .unwrap()
        .to_owned();
    assert_eq!(session.len(), 32);
    assert_session(&response, &session);
    let payload: Value = serde_json::from_slice(
        &bounded(to_bytes(response.into_body(), MCP_BODY_LIMIT))
            .await
            .unwrap(),
    )
    .unwrap();
    assert_eq!(
        payload,
        json!({"jsonrpc":"2.0","id":1,"result":{
            "protocolVersion":MCP_PROTOCOL_VERSION,"capabilities":{"tools":{}},
            "serverInfo":{"name":"kanto","version":env!("CARGO_PKG_VERSION")},
        }})
    );
    let response = send(
        f,
        mcp_request(
            registered.token(),
            Some(&session),
            Body::from(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#),
        ),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    assert_session(&response, &session);
    assert!(!response.headers().contains_key("content-type"));
    assert!(bounded(to_bytes(response.into_body(), MCP_BODY_LIMIT))
        .await
        .unwrap()
        .is_empty());
    let catalog = json_reply(
        f,
        mcp_request(
            registered.token(),
            Some(&session),
            Body::from(rpc(2, "tools/list", json!({}))),
        ),
        &session,
    )
    .await;
    assert_eq!(catalog.as_object().unwrap().len(), 3);
    assert_eq!(catalog["jsonrpc"], "2.0");
    assert_eq!(catalog["id"], 2);
    assert_eq!(catalog["result"].as_object().unwrap().len(), 1);
    let tools = catalog["result"]["tools"].as_array().unwrap();
    let mut names = std::collections::BTreeSet::new();
    for tool in tools {
        assert_eq!(tool.as_object().unwrap().len(), 3);
        assert!(names.insert(tool["name"].as_str().unwrap()));
        assert!(!tool["description"].as_str().unwrap().is_empty());
        assert!(tool["inputSchema"].is_object());
    }
    assert!(
        names.contains("list_projects")
            && names.contains("file_read")
            && names.contains("file_patch")
    );
    assert!(
        !names.contains("subagent_start"),
        "native children remain engine-owned"
    );
    let patch = tools
        .iter()
        .find(|tool| tool["name"] == "file_patch")
        .unwrap();
    assert_eq!(patch["inputSchema"]["required"], json!(["patch"]));
    session
}

#[derive(Debug, PartialEq)]
struct CanonicalReplay {
    events: Value,
    messages: Vec<kanto_runtime::conversations::StoredMessage>,
    goal: Value,
}

// Full canonical checkpoint, including event sequence, replay/presentation and
// goal state. ExecutionFacts Debug deliberately does not print the snapshot.
async fn canonical(f: &Fixture, run: &str, chat: i64) -> (ExecutionFacts, CanonicalReplay) {
    let database = &f.resources.store.database;
    let facts = bounded(execution_facts(database, run)).await;
    let events = bounded(kanto_runtime::runs::events::events_after(database, run, 0))
        .await
        .unwrap();
    let messages = bounded(conversations::load_chat(database, chat))
        .await
        .unwrap();
    let goal = bounded(conversations::load_chat_goal(database, chat))
        .await
        .unwrap();
    (
        facts,
        CanonicalReplay {
            events: json!(events),
            messages,
            goal: json!(goal),
        },
    )
}
fn assert_spent(before: &ExecutionFacts, after: &ExecutionFacts) {
    assert!(
        before.snapshot == after.snapshot,
        "original snapshot is not rewritten"
    );
    assert_eq!(before.lifecycle, "running");
    assert_eq!(
        after.lifecycle, "running",
        "tool/input completion is not engine or goal success"
    );
    assert_eq!((before.model_used, before.tool_used), (0, 0));
    assert_eq!((after.model_used, after.tool_used), (0, 1));
    assert_eq!(
        (after.model_limit, after.tool_limit, after.deadline),
        (before.model_limit, before.tool_limit, before.deadline)
    );
}
async fn assert_receipt(
    f: &Fixture,
    run: &str,
    chat: i64,
    name: &str,
    arguments: &Value,
    output: &str,
) {
    let events = bounded(kanto_runtime::runs::events::events_after(
        &f.resources.store.database,
        run,
        0,
    ))
    .await
    .unwrap();
    let started = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolStarted { call_id, name, .. } => Some((call_id, name)),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].1, name);
    let call_id = started[0].0;
    let deltas = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolArgumentsDelta { call_id, delta } => Some((call_id, delta)),
            _ => None,
        })
        .collect::<Vec<_>>();
    let exact_arguments = serde_json::to_string(arguments).unwrap();
    assert_eq!(deltas, vec![(call_id, &exact_arguments)]);
    let tool_events = events
        .iter()
        .filter_map(|(_, event)| {
            matches!(
                event,
                AgentEvent::ToolStarted { .. }
                    | AgentEvent::ToolArgumentsDelta { .. }
                    | AgentEvent::ToolResult { .. }
            )
            .then_some(event)
        })
        .collect::<Vec<_>>();
    assert_eq!(tool_events.len(), 3);
    assert!(matches!(tool_events[0], AgentEvent::ToolStarted { .. }));
    assert!(matches!(
        tool_events[1],
        AgentEvent::ToolArgumentsDelta { .. }
    ));
    assert!(matches!(tool_events[2], AgentEvent::ToolResult { .. }));
    let results = events
        .iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolResult {
                call_id,
                name,
                output,
                ok,
                outcome,
                duration_ms,
                presentation_json,
                ..
            } => Some((
                call_id,
                name,
                output,
                ok,
                outcome,
                duration_ms,
                presentation_json,
            )),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(results.len(), 1);
    let result = results[0];
    assert_eq!((result.0, result.1.as_str()), (call_id, name));
    assert_eq!(result.2.as_bytes(), output.as_bytes());
    assert!(*result.3);
    assert_eq!(*result.4, Some(ToolOutcome::Success));
    assert!(result.5.is_some());
    assert!(
        !events.iter().any(|(_, event)| matches!(
            event,
            AgentEvent::Done
                | AgentEvent::RunCompleted
                | AgentEvent::AssistantDelta { .. }
                | AgentEvent::ThinkingDelta { .. }
                | AgentEvent::TurnStarted { .. }
                | AgentEvent::ContextUsage { .. }
        )),
        "no native/provider loop or goal success was invented"
    );
    let messages = bounded(conversations::load_chat(&f.resources.store.database, chat))
        .await
        .unwrap();
    let users = messages
        .iter()
        .filter(|row| row.role == "user")
        .collect::<Vec<_>>();
    assert_eq!(users.len(), 1);
    assert_eq!(users[0].content.as_bytes(), PROMPT.as_bytes());
    let tools = messages
        .iter()
        .filter(|row| row.role == "tool")
        .collect::<Vec<_>>();
    assert_eq!(tools.len(), 1);
    let row = tools[0];
    assert_eq!(row.content.as_bytes(), output.as_bytes());
    assert_eq!(row.tool_name.as_deref(), Some(name));
    assert_eq!(row.tool_success, Some(true));
    assert_eq!(&row.tool_presentation_json, result.6);
    let replay: ChatMessage =
        serde_json::from_str(row.provider_payload_json.as_deref().unwrap()).unwrap();
    let mut expected = ChatMessage::text(ChatRole::Tool, output);
    expected.tool_call_id = Some(call_id.clone());
    expected.tool_name = Some(name.into());
    assert_eq!(
        replay, expected,
        "exact once provider replay is bound to the original canonical call"
    );
    let presentation: ToolPresentation =
        serde_json::from_str(row.tool_presentation_json.as_deref().unwrap()).unwrap();
    assert_eq!(&presentation.duration_ms, result.5);
    assert_eq!(presentation.arguments, *arguments);
    let goal = bounded(conversations::load_chat_goal(
        &f.resources.store.database,
        chat,
    ))
    .await
    .unwrap();
    assert_eq!(goal.value, None);
    assert_eq!(goal.revision, 0);
    assert_eq!(f.inference.load(Ordering::SeqCst), 0);
}

fn counted_body(bytes: Vec<u8>) -> (Body, Arc<AtomicUsize>) {
    let polls = Arc::new(AtomicUsize::new(0));
    let counted = polls.clone();
    let mut bytes = Some(bytes);
    let stream = futures_util::stream::poll_fn(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        Poll::Ready(
            bytes
                .take()
                .map(|bytes| Ok::<_, std::io::Error>(Bytes::from(bytes))),
        )
    });
    (Body::from_stream(stream), polls)
}
fn pending_body() -> (Body, Arc<AtomicUsize>, tokio::sync::oneshot::Receiver<()>) {
    let polls = Arc::new(AtomicUsize::new(0));
    let counted = polls.clone();
    let (polled, received) = tokio::sync::oneshot::channel();
    let mut polled = Some(polled);
    let stream = futures_util::stream::poll_fn(move |_| {
        counted.fetch_add(1, Ordering::SeqCst);
        if let Some(polled) = polled.take() {
            polled
                .send(())
                .expect("body handshake waiter remains owned");
        }
        Poll::<Option<Result<Bytes, std::io::Error>>>::Pending
    });
    (Body::from_stream(stream), polls, received)
}
fn header(request: &mut Request<Body>, name: &'static str, value: &str) {
    request.headers_mut().insert(name, value.parse().unwrap());
}
async fn denied(f: &Fixture, request: Request<Body>, status: StatusCode, body: &[u8]) {
    let response = send(f, request).await;
    assert_eq!(response.status(), status);
    assert!(!response.headers().contains_key("mcp-session-id"));
    assert_eq!(
        bounded(to_bytes(response.into_body(), MCP_BODY_LIMIT))
            .await
            .unwrap()
            .as_ref(),
        body
    );
}
async fn framing_denials(f: &Fixture, registered: &RegisteredMcp, session: &str) {
    let run = registered.run_id();
    let chat = registered.request().chat_id();
    let before = canonical(f, run, chat).await;
    let mut ping = rpc(4, "ping", json!({}));
    ping.resize(MCP_BODY_LIMIT - 1, b' ');
    let reply = json_reply(
        f,
        mcp_request(registered.token(), Some(session), Body::from(ping.clone())),
        session,
    )
    .await;
    assert_eq!(reply, json!({"jsonrpc":"2.0","id":4,"result":{}}));
    ping.push(b' ');
    denied(
        f,
        mcp_request(registered.token(), Some(session), Body::from(ping)),
        StatusCode::PAYLOAD_TOO_LARGE,
        b"",
    )
    .await;
    for params in [
        json!({"name":"file_patch","arguments":[]}),
        json!({"name":"unknown-fixture-tool","arguments":{}}),
    ] {
        let reply = json_reply(
            f,
            mcp_request(
                registered.token(),
                Some(session),
                Body::from(rpc(5, "tools/call", params)),
            ),
            session,
        )
        .await;
        assert_eq!(
            reply,
            json!({"jsonrpc":"2.0","id":5,"error":{"code":-32602,"message":"Invalid MCP tool name or arguments."}})
        );
    }
    assert_eq!(canonical(f, run, chat).await, before);

    let bytes = rpc(
        3,
        "tools/call",
        json!({"name":"file_patch","arguments":add_exact("denied.txt")}),
    );
    for case in [
        "host",
        "origin",
        "missing-bearer",
        "duplicate-bearer",
        "unknown-bearer",
        "login-bearer",
        "login-cookie",
        "duplicate-session",
        "duplicate-protocol",
        "wrong-protocol",
        "missing-protocol",
        "missing-content",
        "duplicate-content",
        "wrong-content",
        "missing-accept",
        "json-only",
        "sse-only",
        "json-zero-q",
        "sse-zero-q",
        "method",
        "query",
    ] {
        let (body, polls) = counted_body(bytes.clone());
        let mut request = mcp_request(registered.token(), Some(session), body);
        let status = match case {
            "host" => {
                header(&mut request, "host", "attacker.test");
                StatusCode::MISDIRECTED_REQUEST
            }
            "origin" => {
                header(&mut request, "origin", "https://attacker.test");
                StatusCode::FORBIDDEN
            }
            "missing-bearer" => {
                request.headers_mut().remove("authorization");
                StatusCode::UNAUTHORIZED
            }
            "duplicate-bearer" => {
                request.headers_mut().append(
                    "authorization",
                    format!("Bearer {}", registered.token()).parse().unwrap(),
                );
                StatusCode::UNAUTHORIZED
            }
            "unknown-bearer" => {
                header(
                    &mut request,
                    "authorization",
                    &format!("Bearer {}", "0".repeat(64)),
                );
                StatusCode::UNAUTHORIZED
            }
            "login-bearer" => {
                header(
                    &mut request,
                    "authorization",
                    &format!("Bearer {}", f.login),
                );
                StatusCode::UNAUTHORIZED
            }
            "login-cookie" => {
                request.headers_mut().remove("authorization");
                header(
                    &mut request,
                    "cookie",
                    &format!("kanto_session={}", f.login),
                );
                StatusCode::UNAUTHORIZED
            }
            "duplicate-session" => {
                request
                    .headers_mut()
                    .append("mcp-session-id", session.parse().unwrap());
                StatusCode::BAD_REQUEST
            }
            "duplicate-protocol" => {
                request.headers_mut().append(
                    "mcp-protocol-version",
                    MCP_PROTOCOL_VERSION.parse().unwrap(),
                );
                StatusCode::BAD_REQUEST
            }
            "wrong-protocol" => {
                header(&mut request, "mcp-protocol-version", "2024-11-05");
                StatusCode::BAD_REQUEST
            }
            "missing-protocol" => {
                request.headers_mut().remove("mcp-protocol-version");
                StatusCode::BAD_REQUEST
            }
            "missing-content" => {
                request.headers_mut().remove("content-type");
                StatusCode::UNSUPPORTED_MEDIA_TYPE
            }
            "duplicate-content" => {
                request
                    .headers_mut()
                    .append("content-type", "application/json".parse().unwrap());
                StatusCode::UNSUPPORTED_MEDIA_TYPE
            }
            "wrong-content" => {
                header(&mut request, "content-type", "text/plain");
                StatusCode::UNSUPPORTED_MEDIA_TYPE
            }
            "missing-accept" => {
                request.headers_mut().remove("accept");
                StatusCode::NOT_ACCEPTABLE
            }
            "json-only" => {
                header(&mut request, "accept", "application/json");
                StatusCode::NOT_ACCEPTABLE
            }
            "sse-only" => {
                header(&mut request, "accept", "text/event-stream");
                StatusCode::NOT_ACCEPTABLE
            }
            "json-zero-q" => {
                header(
                    &mut request,
                    "accept",
                    "application/json;q=0, text/event-stream",
                );
                StatusCode::NOT_ACCEPTABLE
            }
            "sse-zero-q" => {
                header(
                    &mut request,
                    "accept",
                    "application/json, text/event-stream;q=0",
                );
                StatusCode::NOT_ACCEPTABLE
            }
            "method" => {
                *request.method_mut() = axum::http::Method::GET;
                StatusCode::METHOD_NOT_ALLOWED
            }
            "query" => {
                *request.uri_mut() = format!("{ENGINE_MCP_PATH}?replay=1").parse().unwrap();
                StatusCode::BAD_REQUEST
            }
            _ => unreachable!(),
        };
        denied(f, request, status, b"").await;
        assert_eq!(
            polls.load(Ordering::SeqCst),
            0,
            "{case}: denial precedes body polling"
        );
        assert_eq!(
            canonical(f, run, chat).await,
            before,
            "{case}: no canonical change or debit"
        );
        assert!(
            !f.project_root.join("denied.txt").exists(),
            "{case}: no physical effect"
        );
        assert!(owner_held(&f.resources, run).unwrap());
    }
}
async fn duplicate(f: &Fixture, token: &str, session: &str, bytes: Vec<u8>, run: &str, chat: i64) {
    let before = canonical(f, run, chat).await;
    // A different real HTTP waiter, same original RPC ID, not a direct proof.
    denied(
        f,
        mcp_request(token, Some(session), Body::from(bytes)),
        StatusCode::CONFLICT,
        b"The MCP request isn't available.",
    )
    .await;
    assert_eq!(
        canonical(f, run, chat).await,
        before,
        "duplicate cannot append, redebit or refund"
    );
}
async fn owner_retired(f: &Fixture, run: &str) {
    bounded(async {
        while owner_held(&f.resources, run).unwrap() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
}

async fn write_and_read(f: &Fixture) {
    let registered = f.admit("registered-http-write").await;
    let run = registered.run_id().to_owned();
    let chat = registered.request().chat_id();
    let before = canonical(f, &run, chat).await;
    let session = ready(f, &registered).await;
    assert_eq!(
        canonical(f, &run, chat).await,
        before,
        "MCP handshake/catalog are not canonical tools"
    );
    framing_denials(f, &registered, &session).await;
    let arguments = add_exact("original.txt");
    let bytes = rpc(
        3,
        "tools/call",
        json!({"name":"file_patch","arguments":arguments}),
    );
    let output = created_exact("original.txt");
    let payload = json_reply(
        f,
        mcp_request(
            registered.token(),
            Some(&session),
            Body::from(bytes.clone()),
        ),
        &session,
    )
    .await;
    assert_eq!(
        payload,
        json!({"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":output}],"isError":false}})
    );
    assert_eq!(
        std::fs::read(f.project_root.join("original.txt")).unwrap(),
        EXACT.as_bytes()
    );
    assert!(owner_held(&f.resources, &run).unwrap());
    assert_receipt(f, &run, chat, "file_patch", &arguments, &output).await;
    assert_spent(
        &before.0,
        &bounded(execution_facts(&f.resources.store.database, &run)).await,
    );
    duplicate(f, registered.token(), &session, bytes, &run, chat).await;
    assert_eq!(
        std::fs::read(f.project_root.join("original.txt")).unwrap(),
        EXACT.as_bytes()
    );
    let confirmed = canonical(f, &run, chat).await;
    bounded(registered.finish()).await.unwrap();
    owner_retired(f, &run).await;
    assert_eq!(
        canonical(f, &run, chat).await,
        confirmed,
        "closing input is not run/goal completion"
    );

    // A separate admitted one-slot run, SAME router/dispatcher and SAME file.
    // file_read is line-numbered and deliberately rejects NUL, so read the two
    // genuine text lines. The full NUL-containing write remains exact on disk,
    // in canonical argument deltas and in the authorized write presentation.
    let registered = f.admit("registered-http-read").await;
    let run = registered.run_id().to_owned();
    let chat = registered.request().chat_id();
    let before = canonical(f, &run, chat).await;
    let session = ready(f, &registered).await;
    let arguments = json!({"path":"original.txt","offset":1,"limit":2});
    let bytes = rpc(
        3,
        "tools/call",
        json!({"name":"file_read","arguments":arguments}),
    );
    let output = "Read file, lines 1-2. EOF.\n1:   原文 e\u{301} 👩‍💻|▎\n2: 末尾\n";
    let payload = json_reply(
        f,
        mcp_request(
            registered.token(),
            Some(&session),
            Body::from(bytes.clone()),
        ),
        &session,
    )
    .await;
    assert_eq!(
        payload,
        json!({"jsonrpc":"2.0","id":3,"result":{"content":[{"type":"text","text":output}],"isError":false}})
    );
    assert_receipt(f, &run, chat, "file_read", &arguments, output).await;
    assert_spent(
        &before.0,
        &bounded(execution_facts(&f.resources.store.database, &run)).await,
    );
    duplicate(f, registered.token(), &session, bytes, &run, chat).await;
    assert_eq!(
        std::fs::read(f.project_root.join("original.txt")).unwrap(),
        EXACT.as_bytes()
    );
    bounded(registered.finish()).await.unwrap();
    owner_retired(f, &run).await;
}

async fn blocked_bodies_close_together(f: &Fixture) {
    let registered = f.admit("registered-http-blocked").await;
    let run = registered.run_id().to_owned();
    let chat = registered.request().chat_id();
    let session = ready(f, &registered).await;
    let token = registered.token().to_owned();
    let before = canonical(f, &run, chat).await;
    let (body, mcp_polls, mcp_polled) = pending_body();
    let request = mcp_request(&token, Some(&session), body);
    let mut mcp = AbortTask(tokio::spawn({
        let app = f.app.clone();
        async move { app.oneshot(request).await.unwrap() }
    }));
    bounded(mcp_polled).await.unwrap();
    assert!(
        mcp_polls.load(Ordering::SeqCst) > 0,
        "actual Body polling proves the auth/framing boundaries were passed"
    );
    assert!(!mcp.0.is_finished());
    assert!(owner_held(&f.resources, &run).unwrap());
    bounded(registered.finish()).await.unwrap();
    for (response, expected) in [(
        bounded(&mut mcp.0).await.unwrap(),
        "The MCP connection closed before the request was confirmed.",
    )] {
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert!(!response.headers().contains_key("mcp-session-id"));
        assert_eq!(
            bounded(to_bytes(response.into_body(), MCP_BODY_LIMIT))
                .await
                .unwrap()
                .as_ref(),
            expected.as_bytes()
        );
    }
    owner_retired(f, &run).await;
    assert_eq!(
        canonical(f, &run, chat).await,
        before,
        "no partial body, tool, debit or canonical observation"
    );
    let fresh = bounded(
        f.resources
            .store
            .identity()
            .issue_session("owner", crate::auth::http::now().unwrap()),
    )
    .await
    .unwrap();
    let caller = bounded(AuthenticatedCaller::from_session(
        f.resources.clone(),
        fresh.token.clone(),
    ))
    .await
    .unwrap();
    bounded(caller.verify()).await.unwrap();
    assert_eq!(caller.principal(), f.caller.principal());
    for bearer in [token.as_str(), fresh.token.as_str()] {
        let (body, polls) = counted_body(b"not JSON".to_vec());
        let request = mcp_request(bearer, Some(&session), body);
        denied(f, request, StatusCode::UNAUTHORIZED, b"").await;
        assert_eq!(
            polls.load(Ordering::SeqCst),
            0,
            "fresh equal-principal login cannot revive the original closed capability"
        );
        assert_eq!(canonical(f, &run, chat).await, before);
    }
}

async fn aborted_http_waiter_keeps_begun_write(f: &Fixture) {
    let registered = f.admit("registered-http-aborted-write").await;
    let run = registered.run_id().to_owned();
    let chat = registered.request().chat_id();
    let session = ready(f, &registered).await;
    let before = canonical(f, &run, chat).await;
    let token = registered.token().to_owned();
    let physical = effect::Probe::new(effect::Stage::Begun);
    let release = ReleaseProbe(physical.clone());
    f.resources
        .handles
        .lifecycle
        .install_file_effect_probe(physical.clone());
    let directory =
        bounded(Projects::new(f.resources.store.database.clone()).open_frozen("owner", &f.project))
            .await
            .unwrap();
    let arguments = add_exact("aborted.txt");
    let bytes = rpc(
        3,
        "tools/call",
        json!({"name":"file_patch","arguments":arguments}),
    );
    let request = mcp_request(&token, Some(&session), Body::from(bytes.clone()));
    let mut waiter = AbortTask(tokio::spawn({
        let app = f.app.clone();
        async move { app.oneshot(request).await.unwrap() }
    }));
    bounded(physical.reached()).await;
    assert!(
        !f.project_root.join("aborted.txt").exists(),
        "begin was reached before publication"
    );
    assert!(owner_held(&f.resources, &run).unwrap());
    let begun = canonical(f, &run, chat).await;
    assert_spent(&before.0, &begun.0);
    let accepted = bounded(kanto_runtime::runs::events::events_after(
        &f.resources.store.database,
        &run,
        0,
    ))
    .await
    .unwrap();
    assert_eq!(accepted.iter().filter(|(_, event)| matches!(event, AgentEvent::ToolStarted { name, .. } if name == "file_patch")).count(), 1);
    assert_eq!(accepted.iter().filter(|(_, event)| matches!(event, AgentEvent::ToolArgumentsDelta { delta, .. } if delta == &serde_json::to_string(&arguments).unwrap())).count(), 1);
    assert!(!accepted.iter().any(|(_, event)| matches!(
        event,
        AgentEvent::ToolResult { .. } | AgentEvent::Done | AgentEvent::RunCompleted
    )));
    waiter.0.abort();
    assert!(
        matches!(bounded(&mut waiter.0).await, Err(error) if error.is_cancelled()),
        "abort the HTTP waiter, never the registered call owner"
    );
    duplicate(f, &token, &session, bytes, &run, chat).await;
    assert_eq!(canonical(f, &run, chat).await, begun);
    let mut finish = Box::pin(registered.finish());
    assert!(
        futures_util::poll!(&mut finish).is_pending(),
        "original scope must close but join the actual mutation"
    );
    assert!(
        owner_held(&f.resources, &run).unwrap(),
        "same physical RunOwner survives the HTTP waiter and intake closure"
    );
    let error = match directory.mutation_lease() {
        Ok(_) => panic!("begun effect released its project mutation lease before retirement"),
        Err(error) => error,
    };
    assert_eq!(
        error.downcast_ref::<rustix::io::Errno>(),
        Some(&rustix::io::Errno::WOULDBLOCK)
    );
    let (body, polls) = counted_body(b"not JSON".to_vec());
    denied(
        f,
        mcp_request(&token, Some(&session), body),
        StatusCode::UNAUTHORIZED,
        b"",
    )
    .await;
    assert_eq!(polls.load(Ordering::SeqCst), 0);
    assert_eq!(canonical(f, &run, chat).await, begun);
    assert!(futures_util::poll!(&mut finish).is_pending());
    drop(release);
    // The internal call owner confirms its canonical result/transport-sized
    // response even though HTTP observation was abandoned. Clean finish is
    // truthful here; HTTP delivery is NOT canonical delivery or cancellation.
    bounded(finish).await.unwrap();
    owner_retired(f, &run).await;
    drop(
        directory
            .mutation_lease()
            .expect("real mutation retired its lease"),
    );
    assert_eq!(
        std::fs::read(f.project_root.join("aborted.txt")).unwrap(),
        EXACT.as_bytes()
    );
    let output = created_exact("aborted.txt");
    assert_receipt(f, &run, chat, "file_patch", &arguments, &output).await;
    assert_spent(
        &before.0,
        &bounded(execution_facts(&f.resources.store.database, &run)).await,
    );
    let confirmed = canonical(f, &run, chat).await;
    let (body, polls) = counted_body(rpc(
        3,
        "tools/call",
        json!({"name":"file_patch","arguments":arguments}),
    ));
    denied(
        f,
        mcp_request(&token, Some(&session), body),
        StatusCode::UNAUTHORIZED,
        b"",
    )
    .await;
    assert_eq!(polls.load(Ordering::SeqCst), 0);
    assert_eq!(
        canonical(f, &run, chat).await,
        confirmed,
        "closed original ID cannot replay/refund"
    );
    assert_eq!(
        std::fs::read(f.project_root.join("aborted.txt")).unwrap(),
        EXACT.as_bytes()
    );
}

async fn session_denial_precedes_body(f: &Fixture) {
    let registered = f.admit("registered-http-session-preflight").await;
    let run = registered.run_id().to_owned();
    let chat = registered.request().chat_id();
    for (id, params) in [(10, json!({})), (11, json!({"protocolVersion": 1}))] {
        let response = send(
            f,
            mcp_request(
                registered.token(),
                None,
                Body::from(rpc(id, "initialize", params)),
            ),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert!(!response.headers().contains_key("mcp-session-id"));
        let bytes = bounded(to_bytes(response.into_body(), MCP_BODY_LIMIT))
            .await
            .unwrap();
        let payload: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(payload["id"], id);
        assert_eq!(payload["error"]["code"], -32602);
    }
    let session = ready(f, &registered).await;
    assert_ne!(session, "foreign-session");
    let before = canonical(f, &run, chat).await;
    let mut denied_polls = Vec::new();
    for supplied in [None, Some("foreign-session")] {
        let (body, polls) = counted_body(rpc(
            3,
            "tools/call",
            json!({"name":"file_patch","arguments":add_exact("session-denied.txt")}),
        ));
        denied(
            f,
            mcp_request(registered.token(), supplied, body),
            StatusCode::CONFLICT,
            b"The MCP request isn't available.",
        )
        .await;
        assert_eq!(canonical(f, &run, chat).await, before);
        assert!(!f.project_root.join("session-denied.txt").exists());
        denied_polls.push((supplied, polls.load(Ordering::SeqCst)));
    }
    // A ready scope already knows its original session. Neither absence nor a
    // different session may cause body intake; None is for fresh initialize.
    // Both real denials are observed before checking their poll counts.
    assert_eq!(
        denied_polls,
        vec![(None, 0), (Some("foreign-session"), 0)],
        "missing/foreign session denial must precede body consumption"
    );
    bounded(registered.finish()).await.unwrap();
    owner_retired(f, &run).await;
}

async fn blocked_bodies_wake_on_original_runtime_stop(f: &Fixture) {
    let registered = f.admit("registered-http-stopped-bodies").await;
    let run = registered.run_id().to_owned();
    let chat = registered.request().chat_id();
    let session = ready(f, &registered).await;
    let before = canonical(f, &run, chat).await;
    let (body, _, polled) = pending_body();
    let request = mcp_request(registered.token(), Some(&session), body);
    let mut mcp = AbortTask(tokio::spawn({
        let app = f.app.clone();
        async move { app.oneshot(request).await.unwrap() }
    }));
    bounded(polled).await.unwrap();
    assert!(!mcp.0.is_finished());
    f.resources.handles.lifecycle.request_stop();
    for (response, expected) in [(
        bounded(&mut mcp.0).await.unwrap(),
        "The MCP connection closed before the request was confirmed.",
    )] {
        assert_eq!(response.status(), StatusCode::CONFLICT);
        assert_eq!(
            bounded(to_bytes(response.into_body(), MCP_BODY_LIMIT))
                .await
                .unwrap()
                .as_ref(),
            expected.as_bytes()
        );
    }
    assert_eq!(
        canonical(f, &run, chat).await,
        before,
        "stop accepts neither partial body nor effect/debit"
    );
    bounded(registered.finish()).await.unwrap();
    owner_retired(f, &run).await;
}

async fn check(root: &Path) {
    let mut f = Fixture::new(root).await;
    let memory = bounded(
        kanto_runtime::memory::service::MemoryService::for_principal(
            &f.resources.store.database,
            &f.resources.data_dir,
            &f.resources.credential_store,
            f.caller.principal(),
            None,
        ),
    )
    .await
    .unwrap();
    let memory_before = bounded(memory.settings_snapshot()).await.unwrap();
    assert!(
        !memory_before.settings.layers.agent,
        "memory remains disabled unless explicitly opted in"
    );
    let configuration = bounded(kanto_runtime::configuration::service::load(
        &f.resources.store.database,
        f.caller.principal(),
    ))
    .await
    .unwrap();
    write_and_read(&f).await;
    blocked_bodies_close_together(&f).await;
    aborted_http_waiter_keeps_begun_write(&f).await;
    session_denial_precedes_body(&f).await;
    assert_eq!(
        bounded(memory.settings_snapshot()).await.unwrap(),
        memory_before
    );
    assert_eq!(
        bounded(kanto_runtime::configuration::service::load(
            &f.resources.store.database,
            f.caller.principal()
        ))
        .await
        .unwrap(),
        configuration
    );
    assert!(
        f.models.load(Ordering::SeqCst) > 0,
        "actual account/model discovery ran"
    );
    assert_eq!(
        f.inference.load(Ordering::SeqCst),
        0,
        "any unexpected inference is counted and rejected"
    );
    blocked_bodies_wake_on_original_runtime_stop(&f).await;
    assert_eq!(f.inference.load(Ordering::SeqCst), 0);
    assert!(bounded(f.resources.shutdown_owned_work(WAIT)).await.clean());
    assert_eq!(f.resources.handles.lifecycle.outstanding(), 0);
    f.peer.0.abort();
    assert!(matches!(bounded(&mut f.peer.0).await, Err(error) if error.is_cancelled()));
}
