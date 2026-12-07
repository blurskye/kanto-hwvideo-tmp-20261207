//! Scripted HTTP fixtures shared by prompt, goal and original-submission tests.

mod original_tests;
use super::prompt::submit_prompt;
use super::*;
use crate::connection::Session;
use kanto_client::connection::{ClientSession, ResourceContext};
use kanto_client::http::HttpConnection;
use std::io::Read as _;
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

/// Scripted HTTP runtime for the goal wire route. Replies with status and a
/// JSON body or a framed `application/stream+json` body, and can drop or
/// withhold a reply. Records every `(path, body)` seen.
pub(super) enum ScriptReply {
    Json(u16, serde_json::Value),
    Stream(Vec<u8>),
    /// The daemon saw the request and closed without a response, so the
    /// client cannot tell acceptance from rejection.
    Lost,
    /// Leave the request open without blocking other requests on the listener.
    Hold(Arc<tokio::sync::Notify>),
}

pub(super) struct ScriptedDaemon {
    pub(super) origin: String,
    requests: Arc<Mutex<Vec<(String, serde_json::Value)>>>,
}

impl ScriptedDaemon {
    pub(super) fn start(
        script: impl Fn(&str, &serde_json::Value) -> ScriptReply + Send + 'static,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let recorded = Arc::clone(&requests);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut buffer = Vec::new();
                let mut chunk = [0u8; 4096];
                let mut body_start = None;
                let mut content_length = 0usize;
                loop {
                    let Ok(read) = stream.read(&mut chunk) else {
                        break;
                    };
                    if read == 0 {
                        break;
                    }
                    buffer.extend_from_slice(&chunk[..read]);
                    if body_start.is_none() {
                        if let Some(end) = find_bytes(&buffer, b"\r\n\r\n") {
                            body_start = Some(end + 4);
                            for line in String::from_utf8_lossy(&buffer[..end]).lines() {
                                if let Some((name, value)) = line.split_once(':') {
                                    if name.eq_ignore_ascii_case("content-length") {
                                        content_length = value.trim().parse().unwrap_or(0);
                                    }
                                }
                            }
                        }
                    }
                    if let Some(start) = body_start {
                        if buffer.len() >= start + content_length {
                            break;
                        }
                    }
                }
                let start = body_start.unwrap_or(buffer.len());
                let head = String::from_utf8_lossy(&buffer[..start]);
                let path = head
                    .lines()
                    .next()
                    .and_then(|line| line.split_whitespace().nth(1))
                    .unwrap_or("/")
                    .to_owned();
                let end = (start + content_length).min(buffer.len());
                let body: serde_json::Value =
                    serde_json::from_slice(&buffer[start..end]).unwrap_or_default();
                recorded.lock().unwrap().push((path.clone(), body.clone()));
                match script(&path, &body) {
                    ScriptReply::Json(status, payload) => {
                        let payload = serde_json::to_vec(&payload).unwrap();
                        let header = format!(
                            "HTTP/1.1 {status} fixture\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&payload);
                        let _ = stream.flush();
                    }
                    ScriptReply::Stream(payload) => {
                        let header = format!(
                            "HTTP/1.1 200 fixture\r\ncontent-type: application/stream+json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                            payload.len()
                        );
                        let _ = stream.write_all(header.as_bytes());
                        let _ = stream.write_all(&payload);
                        let _ = stream.flush();
                    }
                    ScriptReply::Lost => drop(stream),
                    ScriptReply::Hold(started) => {
                        std::thread::spawn(move || {
                            started.notify_one();
                            let _ = stream.read(&mut [0; 1]);
                        });
                    }
                }
            }
        });
        Self { origin, requests }
    }

    pub(super) fn requests(&self) -> Vec<(String, serde_json::Value)> {
        self.requests.lock().unwrap().clone()
    }
}

pub(super) fn composer_ack(body: &serde_json::Value, run_id: &str) -> ScriptReply {
    ScriptReply::Json(
        200,
        serde_json::json!({
            "receipt": {"reference": body["submitted"]["reference"],
                "run": {"run_id": run_id, "chat_id": 7, "title": "fixture"},
                "user_message_id": 1, "accepted_at": 1, "draft": {"disposition": "not_submitted"}},
            "startup": "boundary_returned"
        }),
    )
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// One Dioxus stream frame carrying a single JSON event.
pub(crate) fn stream_frame(event: impl serde::Serialize) -> Vec<u8> {
    let payload = serde_json::to_vec(&event).unwrap();
    let mut frame = vec![0x82];
    if payload.len() < 126 {
        frame.push(u8::try_from(payload.len()).unwrap());
    } else if let Ok(size) = u16::try_from(payload.len()) {
        frame.push(126);
        frame.extend(size.to_be_bytes());
    } else {
        frame.push(127);
        frame.extend(u64::try_from(payload.len()).unwrap().to_be_bytes());
    }
    frame.extend(payload);
    frame
}

pub(super) fn local_target() -> crate::connection::Target {
    crate::connection::Target::ThisComputer {
        installation_id: "1234567890abcdef1234567890abcdef".into(),
    }
}

pub(super) fn fixture_session(origin: &str) -> Session {
    ClientSession::new(
        HttpConnection::new(origin, "fixture-token").unwrap().into(),
        ResourceContext {
            runtime_id: "1234567890abcdef1234567890abcdef".into(),
            principal_id: "fixture".into(),
            project_directory_id: Some("project-fixture".into()),
        },
    )
}

pub(super) fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap()
}

pub(super) fn access_options(
    chat_id: i64,
    access: Option<kanto_contracts::runs::access::AccessScope>,
) -> PromptOptions {
    PromptOptions {
        files: Vec::new(),
        prompt: "inspect".into(),
        chat_id,
        agent: None,
        provider: None,
        model: None,
        account: None,
        thinking: None,
        access,
        codemode: kanto_contracts::configuration::Codemode::Only,
        json: false,
    }
}

#[test]
fn human_chat_and_workflow_lists_strip_terminal_controls_from_titles() {
    let title = "Model title\u{1b}]52;c;cHduZWQ=\u{7}\u{1b}[2J\rspoof";
    let daemon = ScriptedDaemon::start(move |path, _| {
        if path == "/api/workflows/definitions/list" {
            ScriptReply::Json(
                200,
                serde_json::json!({"workflows": [{
                "reference": {"id": "workflow", "revision": 1}, "retired": false,
                "definition": {"title": title, "description": "", "code": "pass"}
            }], "next_after": null}),
            )
        } else {
            ScriptReply::Json(
                200,
                serde_json::json!({"chats": [{"id": 7, "title": title, "updated_at": "today", "order": {"bucket":0,"position":0}}], "next": null, "revision": 1}),
            )
        }
    });
    let session = fixture_session(&daemon.origin);
    let runtime = runtime();
    let mut chats = Vec::new();
    runtime
        .block_on(dispatch::list_sessions(&session, &mut chats))
        .unwrap();
    let mut workflows_output = Vec::new();
    runtime
        .block_on(workflows::run(
            &session,
            crate::cli::WorkflowCommand::List { after: None },
            None,
            &mut &b""[..],
            &mut workflows_output,
            &mut Vec::new(),
        ))
        .unwrap();
    for output in [chats, workflows_output] {
        let text = String::from_utf8(output).unwrap();
        assert!(text.contains("Model title"));
        assert!(text.chars().all(|c| !c.is_control() || c == '\n'));
    }
}

#[test]
fn sessions_prints_chats_beyond_the_first_page() {
    use kanto_client::connection::ClientError;
    use serde_json::{json, Value};
    use std::sync::atomic::{AtomicUsize, Ordering};

    for cyclic in [false, true] {
        let requests = AtomicUsize::new(0);
        let daemon = ScriptedDaemon::start(move |path, body| {
            assert_eq!(path, "/api/conversations/page");
            let a = json!({"bucket":0,"position":0,"updated_at":"today","id":101,"revision":1});
            let b = json!({"bucket":0,"position":0,"updated_at":"today","id":100,"revision":1});
            let (expected, ids, next) = match requests.fetch_add(1, Ordering::SeqCst) {
                0 => (Value::Null, 101..=200, a),
                1 => (a, 100..=100, if cyclic { b } else { Value::Null }),
                2 if cyclic => (b, 99..=99, a),
                _ => panic!("unexpected chat page"),
            };
            assert_eq!(body["request"]["after"], expected);
            ScriptReply::Json(
                200,
                json!({
                    "chats": ids.rev().map(|id|
                        json!({"id": id, "title": format!("Chat {id}"), "updated_at": "today",
                            "order": {"bucket": 0, "position": 0}})
                    ).collect::<Vec<_>>(),
                    "next": next,
                    "revision":1,
                }),
            )
        });
        let mut output = Vec::new();
        let result = runtime().block_on(dispatch::list_sessions(
            &fixture_session(&daemon.origin),
            &mut output,
        ));
        if cyclic {
            let failure = result.unwrap_err();
            assert_eq!(
                failure.downcast_ref::<ClientError>(),
                Some(&ClientError::InvalidResponse)
            );
            assert!(output.is_empty());
            assert_eq!(daemon.requests().len(), 3);
        } else {
            result.unwrap();
            let text = String::from_utf8(output).unwrap();
            assert_eq!(text.lines().count(), 101);
            assert!(text.contains("100 · Chat 100 · today"));
            assert_eq!(daemon.requests().len(), 2);
        }
    }
}

#[test]
fn memory_command_reads_scoped_records_through_the_daemon() {
    let daemon = ScriptedDaemon::start(|path, _| match path {
        "/api/settings/context/memory/inspect" => ScriptReply::Json(
            200,
            serde_json::json!({
                "records": [{
                    "id": "memory-1", "version": 1, "scope": "session", "scope_id": 7,
                    "owner_id": "", "title": "Release checklist", "folder": "", "kind": "fact",
                    "when": null, "content": "Ask before tagging.", "pinned": false,
                    "lifecycle": "active", "provenance": "manual", "sources": [],
                    "updated_at": "today"
                }],
                "more": true
            }),
        ),
        _ => ScriptReply::Json(404, serde_json::Value::Null),
    });
    let session = fixture_session(&daemon.origin);
    let mut output = Vec::new();
    runtime()
        .block_on(dispatch::run_memory(
            &session,
            7,
            vec!["private".into()],
            &mut output,
        ))
        .unwrap();
    let requests = daemon.requests();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].0, "/api/settings/context/memory/inspect");
    assert_eq!(
        requests[0].1,
        serde_json::json!({"chat_id": 7, "query": "private", "after": null})
    );
    let text = String::from_utf8(output).unwrap();
    assert!(text.contains("Release checklist"));
    assert!(text.contains("Ask before tagging."));
    assert!(text.contains("More memories match; narrow the search."));
}

#[test]
fn a_refused_sign_in_tells_the_person_to_run_kanto_login() {
    let refused = anyhow::Error::from(kanto_client::connection::ClientError::Unauthorized);
    assert_eq!(
        crate::app::failure_message(&refused),
        "Not signed in to Kanto. Run `kanto login USERNAME`, then try again."
    );
    let wrapped = refused.context("Couldn't open chats");
    assert!(crate::app::failure_message(&wrapped).contains("kanto login USERNAME"));
    assert_eq!(
        crate::app::failure_message(&anyhow::anyhow!("Something else")),
        "error: Something else"
    );
}

#[test]
fn account_refresh_waits_for_original_outcome_then_reports_model_count() {
    let polls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = polls.clone();
    let daemon = ScriptedDaemon::start(move |path, body| match path {
        "/api/provider/accounts/list" => ScriptReply::Json(
            200,
            serde_json::json!([{"id":"a","provider_id":"custom","label":"Fixture","enabled":true,"credential_present":true,"revision":2}]),
        ),
        "/api/provider/accounts/refresh" => ScriptReply::Lost,
        "/api/provider/accounts/operation" => {
            let n = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            ScriptReply::Json(
                200,
                serde_json::json!({"kind":"observation_refresh","id":body["id"],"provider_id":"custom","account_id":"a","status":if n == 0 {"outcome_unknown"} else {"connected"}}),
            )
        }
        "/api/provider/models" => ScriptReply::Json(
            200,
            serde_json::json!({"provider_id":"custom","account_id":"a","revision":3,"models":(0..14).map(|n| serde_json::json!({"id":format!("m{n}"),"label":"Fixture","protocol":"OpenAiCompatible","supports_forced_tool_choice":false,"operations":["conversation"],"capabilities":kanto_contracts::providers::catalog::ModelCapabilities::default(),"cached_at":1})).collect::<Vec<_>>()}),
        ),
        _ => ScriptReply::Json(404, serde_json::Value::Null),
    });
    let mut output = Vec::new();
    runtime()
        .block_on(super::dispatch::refresh_account(
            &fixture_session(&daemon.origin),
            "custom",
            "a".into(),
            &mut output,
        ))
        .unwrap();
    assert!(String::from_utf8(output)
        .unwrap()
        .ends_with("Refresh complete.\n14 models\n"));
    assert_eq!(polls.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert_eq!(
        daemon
            .requests()
            .iter()
            .filter(|(path, _)| path == "/api/provider/accounts/refresh")
            .count(),
        1
    );
}

#[test]
fn account_refresh_prints_the_stored_provider_reason() {
    let daemon = ScriptedDaemon::start(|path, body| match path {
        "/api/provider/accounts/list" => ScriptReply::Json(
            200,
            serde_json::json!([{"id":"a","provider_id":"custom","label":"Fixture","enabled":true,"credential_present":true,"revision":2}]),
        ),
        "/api/provider/accounts/refresh" => ScriptReply::Lost,
        "/api/provider/accounts/operation" => ScriptReply::Json(
            200,
            serde_json::json!({"kind":"observation_refresh","id":body["id"],"provider_id":"custom","account_id":"a","status":"failed","error":"The provider rejected the key: api key revoked"}),
        ),
        _ => ScriptReply::Json(404, serde_json::Value::Null),
    });
    let error = runtime()
        .block_on(dispatch::refresh_account(
            &fixture_session(&daemon.origin),
            "custom",
            "a".into(),
            &mut Vec::new(),
        ))
        .unwrap_err();
    assert_eq!(
        super::failure_message(&error),
        "error: The provider rejected the key: api key revoked"
    );
}

#[tokio::test]
async fn account_refresh_polls_after_unconfirmed_provider_reply_without_replaying() {
    use std::{
        sync::atomic::{AtomicUsize, Ordering},
        time::Duration,
    };

    for blocked in [false, true] {
        let polls = Arc::new(AtomicUsize::new(0));
        let seen = polls.clone();
        let held = Arc::new(tokio::sync::Notify::new());
        let started = held.clone();
        let daemon = ScriptedDaemon::start(move |path, body| match path {
            "/api/provider/accounts/list" => ScriptReply::Json(
                200,
                serde_json::json!([{"id":"a","provider_id":"custom","label":"Fixture","enabled":true,"credential_present":true,"revision":2}]),
            ),
            "/api/provider/accounts/refresh" if blocked => ScriptReply::Hold(started.clone()),
            "/api/provider/accounts/refresh" => ScriptReply::Json(
                500,
                serde_json::json!({"data":{"ServerError":{"code":500,"message":"Couldn't confirm the provider change. Reload to check before trying again."}}}),
            ),
            "/api/provider/accounts/operation" => {
                let pending = seen.fetch_add(1, Ordering::SeqCst) == 0;
                ScriptReply::Json(
                    200,
                    serde_json::json!({"kind":"observation_refresh","id":body["id"],"provider_id":"custom","account_id":"a","status":if pending {"outcome_unknown"} else {"failed"},"error":if pending {None} else {Some("The provider didn't answer in 30 s")}}),
                )
            }
            _ => ScriptReply::Json(404, serde_json::Value::Null),
        });

        let session = fixture_session(&daemon.origin);
        let mut output = Vec::new();
        let refresh = dispatch::refresh_account(&session, "custom", "a".into(), &mut output);
        tokio::pin!(refresh);
        if blocked {
            tokio::select! {
                () = held.notified() => {},
                result = &mut refresh => panic!("refresh returned before the client deadline: {result:?}"),
            }
            // The POST is still open. Advance only the client clock, leaving time
            // for the independent status requests to complete on the loopback.
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(45)).await;
            tokio::time::resume();
        }
        let error = refresh.await.unwrap_err();
        assert_eq!(
            super::failure_message(&error),
            "error: The provider didn't answer in 30 s"
        );
        assert_eq!(polls.load(Ordering::SeqCst), 2);
        let requests = daemon.requests();
        let refreshes: Vec<_> = requests
            .iter()
            .filter(|(path, _)| path == "/api/provider/accounts/refresh")
            .collect();
        assert_eq!(refreshes.len(), 1);
        let operation_id = refreshes[0].1["request"]["operation_id"]
            .as_str()
            .filter(|id| !id.is_empty())
            .expect("refresh operation ID");
        let receipt_id = format!("observation-refresh:{operation_id}");
        for (_, body) in requests
            .iter()
            .filter(|(path, _)| path == "/api/provider/accounts/operation")
        {
            assert_eq!(body["id"], receipt_id);
        }
    }
}
