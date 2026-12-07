//! Scripted old-daemon and downgrade replies. Legacy handlers really return
//! successful handles and count executions; no provider or canonical state.
use super::*;
use crate::connection::{ClientSession, ResourceContext, RunSubmissionConnection};
use crate::tasks::TaskConnection;
use axum::{extract::State, http::StatusCode, response::Response, routing::post, Json, Router};
use kanto_contracts::{
    daemon::admission,
    runs::{access::AccessScope, AgentChatIntent, AgentRunMode},
    tasks::SubmitTask,
};
use serde_json::Value;
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Recorded {
    requests: Vec<(String, Value)>,
    legacy_runs: usize,
    legacy_tasks: usize,
}
type Calls = Arc<Mutex<Recorded>>;

async fn legacy_run(State(calls): State<Calls>, Json(body): Json<Value>) -> Json<Value> {
    let mut calls = calls.lock().unwrap();
    calls.legacy_runs += 1;
    calls.requests.push(("/api/agent/run/start".into(), body));
    Json(
        json!({"run_id":"legacy-broad-run","chat_id":7,"title":"Executed without access enforcement"}),
    )
}
async fn legacy_task(State(calls): State<Calls>, Json(body): Json<Value>) -> Json<Value> {
    let mut calls = calls.lock().unwrap();
    calls.legacy_tasks += 1;
    calls.requests.push(("/api/tasks/submit".into(), body));
    Json(json!({"task_id":1,"chat_id":8,"run_id":"legacy-broad-task"}))
}

fn intent(scope: AccessScope, mode: AgentRunMode) -> AgentChatIntent {
    let mut input: AgentChatIntent = serde_json::from_value(run_wire(scope, mode)).unwrap();
    input.access_scope = scope;
    input.mode = mode;
    input
}
fn run_wire(scope: AccessScope, mode: AgentRunMode) -> Value {
    let scope = match scope {
        AccessScope::ReadOnly => "read_only",
        AccessScope::WorkspaceWrite => "workspace_write",
        AccessScope::AutoReview => "auto_review",
        AccessScope::FullAccess => "full_access",
    };
    let mode = match mode {
        AgentRunMode::Build => "build",
        AgentRunMode::Plan => "plan",
    };
    json!({
        "chat_id":7,"prompt":"Exact captured intent","access_scope":scope,"mode":mode,
        "preferred_provider_id":"fixture","preferred_model_id":"model","preferred_account_id":"account",
        "attachment_ids":["captured-file"],"workspace_id":null,"bot_id":null,"agent_id":null,
        "thinking_variant":null,"speed_variant":null
    })
}
fn task_wire(scope: AccessScope, mode: AgentRunMode) -> Value {
    json!({
        "operation_id":"captured-operation","request":run_wire(scope, mode),"acceptance_criteria":["Exact captured evidence"],
        "limits":{"model_attempts":1,"tool_calls":0,"parallel_workers":0,"elapsed_seconds":60}
    })
}
fn task(scope: AccessScope, mode: AgentRunMode) -> SubmitTask {
    let mut input: SubmitTask = serde_json::from_value(task_wire(scope, mode)).unwrap();
    input.request = intent(scope, mode);
    input
}

#[tokio::test]
async fn access_protocol_old_daemon_and_redirect_never_receive_legacy_mutations() {
    for redirect in [false, true] {
        let calls: Calls = Default::default();
        let missing = calls.clone();
        let fallback = move |request: axum::extract::Request| {
            let calls = missing.clone();
            async move {
                let path = request.uri().path().to_owned();
                let bytes = axum::body::to_bytes(request.into_body(), 64 * 1024)
                    .await
                    .unwrap();
                let body: Value = serde_json::from_slice(&bytes).unwrap();
                calls.lock().unwrap().requests.push((path.clone(), body));
                let legacy = if path == admission::START_RUN {
                    "/api/agent/run/start"
                } else {
                    "/api/tasks/submit"
                };
                Response::builder()
                    .status(if redirect {
                        StatusCode::TEMPORARY_REDIRECT
                    } else {
                        StatusCode::NOT_FOUND
                    })
                    .header("location", legacy)
                    .body(axum::body::Body::empty())
                    .unwrap()
            }
        };
        let router = Router::new()
            .route("/api/agent/run/start", post(legacy_run))
            .route("/api/tasks/submit", post(legacy_task))
            .fallback(fallback)
            .with_state(calls.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, router).await.unwrap();
        });
        let client = HttpConnection::new(&origin, "fixture-session").unwrap();
        let context = ResourceContext {
            runtime_id: "runtime-a".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        };
        let captured = ClientSession::new(client.clone(), context.clone());
        let returned = ClientSession::new((), context);
        let expected = if redirect {
            ClientError::Rejected(307)
        } else {
            ClientError::Incompatible
        };
        let mut envelopes: Vec<(String, Value)> = Vec::new();
        for mode in [AgentRunMode::Build, AgentRunMode::Plan] {
            for scope in [
                AccessScope::ReadOnly,
                AccessScope::WorkspaceWrite,
                AccessScope::FullAccess,
            ] {
                envelopes.extend([
                    (
                        admission::START_RUN.into(),
                        json!({"request":run_wire(scope, mode)}),
                    ),
                    (
                        admission::SUBMIT_TASK.into(),
                        json!({"input":task_wire(scope, mode)}),
                    ),
                ]);
                assert_eq!(
                    client.start_run(intent(scope, mode)).await,
                    Err(expected.clone())
                );
                assert_eq!(
                    client.submit_task(task(scope, mode)).await,
                    Err(expected.clone())
                );
            }
        }
        assert_eq!(
            captured
                .start_run(intent(AccessScope::ReadOnly, AgentRunMode::Build))
                .await
                .into_current(&returned),
            Err(ClientError::StaleContext)
        );
        assert_eq!(
            captured
                .submit_task(task(AccessScope::ReadOnly, AgentRunMode::Plan))
                .await
                .into_current(&returned),
            Err(ClientError::StaleContext)
        );
        envelopes.extend([
            (
                admission::START_RUN.into(),
                json!({"request":run_wire(AccessScope::ReadOnly, AgentRunMode::Build)}),
            ),
            (
                admission::SUBMIT_TASK.into(),
                json!({"input":task_wire(AccessScope::ReadOnly, AgentRunMode::Plan)}),
            ),
        ]);
        {
            let recorded = calls.lock().unwrap();
            assert_eq!((recorded.legacy_runs, recorded.legacy_tasks), (0, 0));
            assert_eq!(
                recorded.requests.len(),
                14,
                "one request per explicit admission; no probe, retry or fallback"
            );
            assert_eq!(recorded.requests, envelopes);
        }
        // Positive control AFTER the zero-mutation assertions: this is not a
        // fixture where the old routes are also missing or rejecting requests.
        let positive = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .build()
            .unwrap();
        for (path, body) in [
            (
                "/api/agent/run/start",
                json!({"request":{"prompt":"legacy"}}),
            ),
            (
                "/api/tasks/submit",
                json!({"input":{"request":{"prompt":"legacy"}}}),
            ),
        ] {
            assert!(positive
                .post(format!("{origin}{path}"))
                .json(&body)
                .send()
                .await
                .unwrap()
                .status()
                .is_success());
        }
        {
            let recorded = calls.lock().unwrap();
            assert_eq!((recorded.legacy_runs, recorded.legacy_tasks), (1, 1));
        }
        server.abort();
        let _ = server.await;
    }
}
