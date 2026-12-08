//! Scripted provider and real HTTP sockets exercise the native dispatch loop.
use super::http_fixture::text as answer;
use crate::resources::RuntimeResources;
use crate::runs::{cancellation, events, lifecycle};
use crate::storage::db::test_support::{self, Fixture};
use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
use kanto_contracts::runs::{
    access::AccessScope, AgentChatIntent, AgentEvent, AgentRunMode, RunLifecycleState,
};
use serde_json::{json, Value};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::sync::{mpsc, watch};

use crate::accepted_fixture;

const RUN: &str = "parallel-run";
const HTML: &str = "<h1>Hello 世界</h1><p>Read <a href='/link'>docs</a>.</p><ul><li>One</li><li>Two</li></ul><pre>let x = 1;\n  x + 2</pre><script>hidden()</script>";

fn local_server_only(ip: IpAddr) -> bool {
    ip == IpAddr::from([127, 0, 0, 1]) || crate::tools::web_fetch::public_only(ip)
}

struct Script {
    calls: Mutex<Vec<Value>>,
    requests: Mutex<Vec<Value>>,
    arrived: mpsc::UnboundedSender<String>,
    closed: mpsc::UnboundedSender<String>,
    gate: watch::Sender<bool>,
    page_requests: Mutex<Vec<String>>,
    /// Requests that were held open for a worker; the others are in `requests`.
    held: Mutex<Vec<Value>>,
}

async fn connection(mut socket: tokio::net::TcpStream, script: Arc<Script>) {
    let (head, body) = super::http_fixture::request(&mut socket).await.unwrap();
    let mut chunk = [0; 4096];
    let path = head.split_whitespace().nth(1).unwrap().to_owned();
    let mut status = "200 OK";
    let mut extra = String::new();
    let (kind, body) = if path == "/models" {
        (
            "application/json",
            json!({"data":[{"id":"fixture","limit":{"context":100000,"output":1000},
            "modalities":{"input":["text"],"output":["text"]},"tool_call":true,"reasoning":false}]})
            .to_string(),
        )
    } else if path == "/chat/completions" {
        let input: Value = serde_json::from_slice(&body).unwrap();
        // Like the other scripted providers: any user message can carry the hold.
        let hold = input["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "user")
            .filter_map(|m| m["content"].as_str())
            .find(|content| content.starts_with("/hold/"))
            .map(str::to_owned);
        if let Some(task) = hold {
            script.held.lock().unwrap().push(input.clone());
            script.arrived.send(task.to_owned()).unwrap();
            let mut gate = script.gate.subscribe();
            tokio::select! {
                _ = gate.wait_for(|open| *open) => {},
                read = socket.read(&mut chunk) => {
                    assert_eq!(read.unwrap(), 0, "cancelled worker closes its connection");
                    script.closed.send(task.to_owned()).unwrap();
                    return;
                }
            }
            let body = if let Some(path) = task.strip_prefix("/hold/read-skill ") {
                match input["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|message| message["role"] == "tool")
                {
                    Some(result) => answer(result["content"].as_str().unwrap()),
                    None => tool_calls(&[call(0, "file_read", json!({"path":path}))]),
                }
            } else {
                answer(&task)
            };
            let _ = super::http_fixture::response(
                &mut socket,
                "200 OK",
                "text/event-stream",
                "",
                &body,
            )
            .await;
            return;
        }
        let body = if input["messages"]
            .as_array()
            .unwrap()
            .last()
            .and_then(|m| m["content"].as_str())
            .is_some_and(|text| {
                text.starts_with("Summarize the conversation so this same agent can continue")
            }) {
            answer("Checkpoint")
        } else {
            let mut requests = script.requests.lock().unwrap();
            requests.push(input);
            if requests.len() == 1 {
                tool_calls(&script.calls.lock().unwrap())
            } else {
                answer("Finished")
            }
        };
        ("text/event-stream", body)
    } else {
        script.page_requests.lock().unwrap().push(head.clone());
        script.arrived.send(path.clone()).unwrap();
        if path.starts_with("/hold/") {
            let mut gate = script.gate.subscribe();
            tokio::select! {
                _ = gate.wait_for(|open| *open) => {},
                read = socket.read(&mut chunk) => {
                    assert_eq!(read.unwrap(), 0, "cancelled fetch closes its connection");
                    script.closed.send(path).unwrap();
                    return;
                }
            }
        }
        if path == "/redirect-private" {
            status = "302 Found";
            extra = "location: http://127.0.0.2/private\r\n".into();
        } else if path.starts_with("/redirect/") {
            let remaining: usize = path.trim_start_matches("/redirect/").parse().unwrap();
            status = "302 Found";
            extra = if remaining == 0 {
                "location: /html\r\n".into()
            } else {
                format!("location: /redirect/{}\r\n", remaining - 1)
            };
        }
        let body = if path == "/large" {
            "界".repeat(60_000)
        } else if path == "/oversize" {
            "x".repeat(10 * 1024 * 1024 + 1)
        } else if path.starts_with("/hold/") {
            path.clone()
        } else {
            HTML.into()
        };
        (
            if path == "/large" || path == "/oversize" {
                "text/plain"
            } else {
                "text/html"
            },
            body,
        )
    };
    let _ = super::http_fixture::response(&mut socket, status, kind, &extra, &body).await;
}

fn tool_calls(calls: &[Value]) -> String {
    format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"index":0,"delta":{"tool_calls":calls},"finish_reason":null}]}),
        json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]})
    )
}

struct Harness {
    fixture: Fixture,
    resources: RuntimeResources,
    caller: crate::identity::caller::AuthenticatedCaller,
    origin: String,
    script: Arc<Script>,
    arrived: mpsc::UnboundedReceiver<String>,
    closed: mpsc::UnboundedReceiver<String>,
    server: tokio::task::JoinHandle<()>,
}
impl Harness {
    async fn new() -> Self {
        let fixture = Fixture::sqlite().await;
        test_support::seed_user(&fixture.database, "owner").await;
        let (resources, caller) = accepted_fixture::resources(&fixture).await;
        // These loops drive direct tool calls; the default codemode is Only, so pin Off.
        let mut configuration =
            crate::configuration::service::load(&fixture.database, caller.principal())
                .await
                .unwrap();
        configuration.preferences.model_rules.all.codemode =
            Some(kanto_contracts::configuration::Codemode::Off);
        crate::configuration::service::save_verified(&resources, &caller, configuration)
            .await
            .unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let (arrived_tx, arrived) = mpsc::unbounded_channel();
        let (closed_tx, closed) = mpsc::unbounded_channel();
        let script = Arc::new(Script {
            calls: Mutex::new(vec![]),
            requests: Mutex::new(vec![]),
            arrived: arrived_tx,
            closed: closed_tx,
            gate: watch::channel(false).0,
            page_requests: Mutex::new(vec![]),
            held: Mutex::new(vec![]),
        });
        let server_script = script.clone();
        let server = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let (socket, _) = accepted.unwrap();
                        connections.spawn(connection(socket, server_script.clone()));
                    }
                    Some(result) = connections.join_next(), if !connections.is_empty() => { result.unwrap(); }
                }
            }
        });
        crate::providers::accounts::service::connect_account(
            &fixture.database,
            &resources.credentials,
            "owner",
            &ConnectProviderAccountRequest {
                region: String::new(),
                method: String::new(),
                operation_id: "connect-loop".into(),
                expected_revision: None,
                id: "loop-account".into(),
                provider_id: "custom".into(),
                label: "Loop fixture".into(),
                credential:
                    json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),
                    "inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"})
                    .to_string(),
            },
            &caller,
        )
        .await
        .unwrap();
        let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
        crate::providers::pools::seed_capacity(
            &fixture.database,
            "loop-account",
            crate::providers::pools::CapacityFacts {
                key: String::new(),
                revision: 0,
                max_concurrent: 8,
                quota_blocked: None,
                quota_observed_at: None,
                comparison_group: None,
                remaining_ppm: None,
                next_reset_at: None,
                recovery_at: None,
                quota_account: None,
                quota_revision: None,
                cooldown_until: None,
                observed_at: now as f64,
                valid_until: now + 3600,
            },
            None,
            0,
        )
        .await
        .unwrap();
        accepted_fixture::consent(&resources, &caller, 14, 24, 120).await;
        let mut configuration =
            crate::configuration::service::load(&fixture.database, caller.principal())
                .await
                .unwrap();
        configuration.preferences.subagents_enabled = true;
        configuration
            .agents
            .push(kanto_contracts::configuration::StoredAgent {
                tools: None,
                id: "worker".into(),
                name: "Worker".into(),
                is_main_agent: false,
                is_subagent: true,
                description: "Read the requested source".into(),
                icon: String::new(),
                provider: "custom".into(),
                model: "fixture".into(),
                default_thinking_variant: "Default".into(),
                prompt: String::new(),
                tail: None,
                model_selection: None,
            });
        crate::configuration::service::save_verified(&resources, &caller, configuration)
            .await
            .unwrap();
        Self {
            fixture,
            resources,
            caller,
            origin,
            script,
            arrived,
            closed,
            server,
        }
    }
    fn fetch(&self, index: usize, path: &str, extra: Value) -> Value {
        let mut arguments = json!({"url":format!("{}{path}", self.origin)});
        arguments
            .as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        call(index, "web_fetch", arguments)
    }
    async fn start(&self, calls: Vec<Value>, scope: AccessScope, project: Option<String>) {
        self.start_with(calls, scope, project, crate::tools::web_fetch::public_only)
            .await;
    }
    /// Starts the run with an explicit web_fetch address policy. Only the fetch
    /// tests pass loopback; every other run keeps the production policy.
    async fn start_with(
        &self,
        calls: Vec<Value>,
        scope: AccessScope,
        project: Option<String>,
        addresses: fn(IpAddr) -> bool,
    ) {
        *self.script.calls.lock().unwrap() = calls;
        self.prepare(scope, project).await;
        let mut context = accepted_fixture::context(&self.resources, &self.caller);
        context.web_fetch_addresses = addresses;
        super::ensure_run_started(&context, RUN).await.unwrap();
    }
    async fn prepare(
        &self,
        scope: AccessScope,
        project: Option<String>,
    ) -> crate::runs::context::AdmittedRunRequest {
        accepted_fixture::queue(
            &self.resources,
            &self.caller,
            AgentChatIntent {
                codemode: None,
                chat_id: 1,
                prompt: "Read the requested sources and edit the requested file.".into(),
                mode: AgentRunMode::Build,
                access_scope: scope,
                preferred_provider_id: Some("custom".into()),
                preferred_account_id: Some("loop-account".into()),
                preferred_model_id: Some("fixture".into()),
                project_directory_id: project,
                agent_id: None,
                bot_id: None,
                thinking_variant: None,
                speed_variant: None,
                attachment_ids: vec![],
                model_selection: None,
                worktree: None,
            },
            RUN,
        )
        .await
    }
    async fn fetch_direct(
        &self,
        request: &crate::runs::context::AdmittedRunRequest,
        call: Value,
    ) -> anyhow::Result<String> {
        let call = kanto_contracts::providers::wire::ToolCall {
            id: call["id"].as_str().unwrap().into(),
            name: "web_fetch".into(),
            arguments: serde_json::from_str(call["function"]["arguments"].as_str().unwrap())
                .unwrap(),
        };
        // Direct calls start no run, so there is no lifecycle to recheck here.
        // The fetch, its address filter and its transport are what these tests cover.
        let allow: crate::projects::effect::LiveAuthority =
            Arc::new(|| -> crate::projects::effect::AuthorityFuture {
                Box::pin(async { anyhow::Ok(()) })
            });
        crate::tools::dispatch::scope_effect(
            allow,
            crate::tools::web_fetch::execute(
                &self.fixture.database,
                &self.resources.credentials,
                request,
                &call.arguments,
                local_server_only,
            ),
        )
        .await
    }
    async fn terminal(&self) -> RunLifecycleState {
        tokio::time::timeout(Duration::from_secs(25), async {
            loop {
                let status = lifecycle::status(&self.fixture.database, RUN)
                    .await
                    .unwrap()
                    .unwrap();
                if lifecycle::is_terminal(status) {
                    return status;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap()
    }
    async fn arrived(&mut self) -> String {
        tokio::time::timeout(Duration::from_secs(30), async {
            loop {
                tokio::select! {
                    arrival = self.arrived.recv() => {
                        return arrival.expect("fixture provider closed before the worker arrived");
                    }
                    _ = tokio::time::sleep(Duration::from_millis(100)) => {
                        let status = lifecycle::status(&self.fixture.database, RUN).await.unwrap();
                        assert!(!status.is_some_and(lifecycle::is_terminal),
                            "run became {status:?} before the worker arrived");
                    }
                }
            }
        })
        .await
        .expect("fixture worker did not arrive")
    }
    fn results(&self) -> Vec<Value> {
        self.script.requests.lock().unwrap().last().unwrap()["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "tool")
            .cloned()
            .collect()
    }
    async fn close(self) {
        self.script.gate.send_replace(true);
        let report = self
            .resources
            .shutdown_owned_work(Duration::from_secs(3))
            .await;
        assert!(report.clean(), "{report:?}");
        self.server.abort();
        let _ = self.server.await;
        let _ = std::fs::remove_dir_all(&self.fixture.root);
    }
}
fn worker(index: usize) -> Value {
    call(
        index,
        "subagent_start",
        json!({"agent_id":"worker", "task":format!("/hold/{index}")}),
    )
}
fn call(index: usize, name: &str, arguments: Value) -> Value {
    json!({"index":index,"id":format!("call-{index}"),"type":"function",
        "function":{"name":name,"arguments":arguments.to_string()}})
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn required_quality_gate_prevents_success_settlement() {
    use kanto_contracts::hooks::*;

    let h = Harness::new().await;
    let db = &h.fixture.database;
    let owner = h.caller.principal();
    let path = h.fixture.root.join("quality-project");
    std::fs::create_dir(&path).unwrap();
    std::fs::write(path.join("file"), "ready").unwrap();
    let project = crate::projects::Projects::new(db.clone())
        .register(owner, path.to_str().unwrap())
        .await
        .unwrap();
    let mut draft = crate::hooks::tests::draft(HookEventKind::BeforeSuccess);
    draft.action = HookAction::Check {
        check: HookCheck::FileExists {
            directory_id: project.id.clone(),
            path: "missing-quality-evidence".into(),
        },
    };
    let hook = crate::hooks::save(
        &h.caller,
        HookSaveRequest {
            id: "quality".into(),
            expected_revision: 0,
            mutation_id: "save-quality".into(),
            draft,
        },
        &Default::default(),
    )
    .await
    .unwrap();
    crate::hooks::enable(
        &h.caller,
        HookEnableRequest {
            id: hook.id,
            expected_revision: hook.revision,
            mutation_id: "enable-quality".into(),
            enabled: true,
        },
        &crate::hooks_effects::command_installation(h.resources.clone()),
    )
    .await
    .unwrap();

    h.start(
        vec![call(0, "file_read", json!({"path":"file"}))],
        AccessScope::WorkspaceWrite,
        Some(project.id),
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Failed);
    assert!(h
        .results()
        .iter()
        .any(|tool| tool["tool_call_id"] == "call-0"));
    let events = events::events_after(db, RUN, 0).await.unwrap();
    assert!(!events
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)));
    let activity = crate::hooks::activity(
        db,
        owner,
        HookActivityRequest {
            hook_id: Some("quality".into()),
            before_sequence: None,
            limit: 10,
        },
    )
    .await
    .unwrap();
    assert_eq!(activity.invocations.len(), 1);
    assert_eq!(activity.invocations[0].state, HookInvocationState::Blocked);
    h.close().await;
}

#[tokio::test]
async fn review_overflow_after_compaction_dispatches_fresh_large_tool_results() {
    let h = Harness::new().await;
    super::persist_message(&h.fixture.database, 1, "user", &"x".repeat(330000), None)
        .await
        .unwrap();
    h.start_with(
        vec![
            h.fetch(0, "/large", json!({})),
            h.fetch(1, "/large", json!({})),
        ],
        AccessScope::FullAccess,
        None,
        local_server_only,
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    assert_eq!(h.script.requests.lock().unwrap().len(), 2);
    assert!(
        h.results()
            .iter()
            .map(|m| m["content"].as_str().unwrap().len())
            .sum::<usize>()
            >= 300000
    );
    let events = events::events_after(&h.fixture.database, RUN, 0)
        .await
        .unwrap();
    assert_eq!(
        events
            .iter()
            .filter(|(_, e)| matches!(e, AgentEvent::ContextCompaction { completed: true }))
            .count(),
        1
    );
    h.close().await;
}

#[tokio::test]
async fn harness_loop_three_reads_overlap_and_results_stay_ordered() {
    let mut h = Harness::new().await;
    h.start((0..3).map(worker).collect(), AccessScope::FullAccess, None)
        .await;
    let mut arrivals = vec![];
    for _ in 0..3 {
        arrivals.push(h.arrived().await);
    }
    arrivals.sort();
    assert_eq!(arrivals, ["/hold/0", "/hold/1", "/hold/2"]);
    h.script.gate.send_replace(true);
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    let results = h.results();
    assert_eq!(results.len(), 3);
    for (i, result) in results.iter().enumerate() {
        assert_eq!(result["tool_call_id"], format!("call-{i}"));
        let content = result["content"].as_str().unwrap();
        assert!(
            content.contains(&format!("/hold/{i}")),
            "call {i} returned: {content}"
        );
    }
    let recorded = events::events_after(&h.fixture.database, RUN, 0)
        .await
        .unwrap();
    let ids: Vec<_> = recorded
        .into_iter()
        .filter_map(|(_, event)| match event {
            AgentEvent::ToolResult { call_id, .. } => Some(call_id),
            _ => None,
        })
        .collect();
    assert_eq!(ids, ["call-0", "call-1", "call-2"]);
    let messages = crate::storage::db::queries::conversations::load_chat(&h.fixture.database, 1)
        .await
        .unwrap();
    let ids: Vec<_> = messages
        .iter()
        .filter(|m| m.role == "tool")
        .map(|m| {
            serde_json::from_str::<Value>(m.provider_payload_json.as_deref().unwrap()).unwrap()
                ["tool_call_id"]
                .clone()
        })
        .collect();
    assert_eq!(ids, vec![json!("call-0"), json!("call-1"), json!("call-2")]);
    h.close().await;
}

#[tokio::test]
async fn harness_loop_no_more_than_eight_reads_in_flight() {
    let mut h = Harness::new().await;
    h.start((0..10).map(worker).collect(), AccessScope::FullAccess, None)
        .await;
    for _ in 0..8 {
        h.arrived().await;
    }
    assert!(
        tokio::time::timeout(Duration::from_millis(150), h.arrived.recv())
            .await
            .is_err()
    );
    h.script.gate.send_replace(true);
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    assert_eq!(h.results().len(), 10);
    h.close().await;
}

#[tokio::test]
async fn harness_loop_write_is_a_barrier_between_reads() {
    let mut h = Harness::new().await;
    let directory = h.fixture.root.join("project");
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(directory.join("value.txt"), "before").unwrap();
    let selected = crate::projects::selection::select(
        &h.fixture.database,
        h.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(directory.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    h.start(
        vec![
            worker(0),
            call(1, "file_read", json!({"path":"value.txt"})),
            call(
                2,
                "file_patch",
                json!({"patch":"*** Begin Patch\n*** Update File: value.txt\n-before\n+after\n*** End Patch"}),
            ),
            call(3, "file_read", json!({"path":"value.txt"})),
        ],
        AccessScope::FullAccess,
        Some(selected.directory.unwrap().id),
    )
    .await;
    h.arrived().await;
    assert_eq!(
        std::fs::read_to_string(directory.join("value.txt")).unwrap(),
        "before"
    );
    h.script.gate.send_replace(true);
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    let results = h.results();
    assert_eq!(results.len(), 4);
    assert!(results[1]["content"].as_str().unwrap().contains("before"));
    assert!(results[3]["content"].as_str().unwrap().contains("after"));
    assert_eq!(
        std::fs::read_to_string(directory.join("value.txt")).unwrap(),
        "after"
    );
    h.close().await;
}

#[tokio::test]
async fn harness_loop_cancellation_closes_all_parallel_requests() {
    let mut h = Harness::new().await;
    h.start((0..3).map(worker).collect(), AccessScope::FullAccess, None)
        .await;
    for _ in 0..3 {
        h.arrived().await;
    }
    cancellation::request_cancellation(&h.fixture.database, RUN)
        .await
        .unwrap();
    for _ in 0..3 {
        tokio::time::timeout(Duration::from_secs(5), h.closed.recv())
            .await
            .unwrap()
            .unwrap();
    }
    assert_eq!(h.terminal().await, RunLifecycleState::Cancelled);
    assert_eq!(h.script.requests.lock().unwrap().len(), 1);
    h.close().await;
}

#[tokio::test]
async fn web_fetch_converts_pages_and_uses_saved_user_agent() {
    let h = Harness::new().await;
    let mut settings = crate::configuration::network::user_agent::UserAgentSettings::default();
    settings
        .providers
        .insert("custom".into(), "Kanto-provider".into());
    settings.accounts.insert(
        "loop-account".into(),
        crate::configuration::network::user_agent::AccountUserAgent {
            provider_id: "custom".into(),
            value: "Kanto-fetch-fixture".into(),
        },
    );
    crate::configuration::network::user_agent::save(&h.caller, 0, settings, 2)
        .await
        .unwrap();
    let request = h.prepare(AccessScope::FullAccess, None).await;
    let mut pages: Vec<Value> = Vec::new();
    for call in [
        h.fetch(0, "/html", json!({})),
        h.fetch(1, "/html", json!({"offset":4,"max_chars":13})),
        h.fetch(2, "/large", json!({})),
        h.fetch(3, "/large", json!({"offset":50_000})),
        h.fetch(4, "/redirect/4", json!({})),
    ] {
        pages.push(serde_json::from_str(&h.fetch_direct(&request, call).await.unwrap()).unwrap());
    }
    let text = pages[0]["text"].as_str().unwrap();
    assert!(text.starts_with("# Hello 世界\n"));
    assert!(text.contains(&format!("docs ({}/link)", h.origin)));
    assert!(text.contains("- One\n- Two"));
    assert!(text.contains("```\nlet x = 1;\n  x + 2\n```"));
    assert!(!text.contains("hidden"));
    assert_eq!(
        pages[1]["text"],
        text.chars().skip(4).take(13).collect::<String>()
    );
    assert_eq!(pages[0]["total_chars"], text.chars().count());
    assert_eq!(pages[1]["next_offset"], 17);
    assert_eq!(pages[2]["text"].as_str().unwrap().chars().count(), 50_000);
    assert_eq!(pages[2]["total_chars"], 60_000);
    assert_eq!(pages[3]["text"].as_str().unwrap().chars().count(), 10_000);
    assert!(pages[3]["next_offset"].is_null());
    assert_eq!(pages[4]["text"], text);
    assert!(h
        .script
        .page_requests
        .lock()
        .unwrap()
        .iter()
        .all(|head| head
            .to_lowercase()
            .contains("user-agent: kanto-fetch-fixture\r\n")));
    h.close().await;
}

#[tokio::test]
async fn web_fetch_denies_private_redirects_and_limits() {
    let h = Harness::new().await;
    let request = h.prepare(AccessScope::FullAccess, None).await;
    for (call, expected) in [
        (h.fetch(0, "/redirect-private", json!({})), "non-public"),
        (
            call(1, "web_fetch", json!({"url":"http://10.0.0.1/"})),
            "non-public",
        ),
        (h.fetch(2, "/redirect/5", json!({})), "five redirects"),
        (h.fetch(3, "/oversize", json!({})), "10 MiB"),
    ] {
        let error = h
            .fetch_direct(&request, call)
            .await
            .unwrap_err()
            .to_string();
        assert!(error.contains(expected), "{error}");
    }
    h.close().await;
}

#[tokio::test]
async fn harness_loop_web_fetch_production_filter_denies_loopback() {
    let h = Harness::new().await;
    h.start(
        vec![h.fetch(0, "/html", json!({}))],
        AccessScope::FullAccess,
        None,
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    assert!(h.results()[0]["content"]
        .as_str()
        .unwrap()
        .contains("non-public"));
    assert!(h.script.page_requests.lock().unwrap().is_empty());
    h.close().await;
}

#[tokio::test]
async fn harness_loop_web_fetch_requires_network_access() {
    for scope in [
        AccessScope::ReadOnly,
        AccessScope::WorkspaceWrite,
        AccessScope::FullAccess,
    ] {
        let h = Harness::new().await;
        h.start(vec![h.fetch(0, "/html", json!({}))], scope, None)
            .await;
        assert_eq!(h.terminal().await, RunLifecycleState::Completed);
        let expected = if scope == AccessScope::ReadOnly {
            "not declared"
        } else {
            "non-public"
        };
        assert!(h.results()[0]["content"]
            .as_str()
            .unwrap()
            .contains(expected));
        assert_eq!(
            h.script.requests.lock().unwrap()[0]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|tool| tool["function"]["name"] == "web_fetch"),
            scope != AccessScope::ReadOnly
        );
        assert!(h.script.page_requests.lock().unwrap().is_empty());
        h.close().await;
    }
}

#[test]
fn parallel_batches_hold_only_reads_and_foreground_delegation() {
    use crate::policy::access::parallel_safe;
    use kanto_contracts::providers::wire::ToolCall;
    for (name, arguments, expected) in [
        ("file_read", json!({}), true),
        ("read_attachment", json!({}), true),
        ("web_fetch", json!({}), true),
        ("command_output", json!({}), false),
        ("tool_search", json!({"query": ""}), false),
        ("subagent_start", json!({}), true),
        ("subagent_start", json!({"background":false}), true),
        ("subagent_start", json!({"background":true}), false),
        ("subagent_start", json!({"background":"false"}), false),
        ("memory", json!({"operation":"view"}), true),
        ("memory", json!({"operation":"search"}), true),
        ("memory", json!({"operation":"save"}), false),
        ("memory", json!({"operation":"remember"}), false),
        ("ask_memory", json!({"question":"x"}), true),
        ("tell_memory", json!({"note":"x"}), false),
        ("file_patch", json!({}), false),
        ("command_run", json!({}), false),
        ("lsp", json!({"operation":"definition"}), true),
        ("lsp", json!({"operation":"references"}), true),
        ("lsp", json!({"operation":"hover"}), true),
        ("lsp", json!({"operation":"rename"}), false),
        ("set_chat_project", json!({}), false),
        ("unknown_read", json!({}), false),
    ] {
        let call = ToolCall {
            id: "x".into(),
            name: name.into(),
            arguments,
        };
        assert_eq!(parallel_safe(&call), expected, "{name}");
    }
}

#[tokio::test]
async fn harness_loop_pages_a_fetch_into_the_next_request() {
    let h = Harness::new().await;
    h.start_with(
        vec![h.fetch(0, "/html", json!({"offset":4,"max_chars":13}))],
        AccessScope::FullAccess,
        None,
        local_server_only,
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    let page: Value = serde_json::from_str(h.results()[0]["content"].as_str().unwrap()).unwrap();
    assert_eq!(page["offset"], 4);
    assert_eq!(page["text"].as_str().unwrap().chars().count(), 13);
    assert_eq!(page["next_offset"], 17);
    assert_eq!(h.script.page_requests.lock().unwrap().len(), 1);
    let recorded = events::events_after(&h.fixture.database, RUN, 0)
        .await
        .unwrap();
    assert!(recorded.iter().any(|(_, event)| matches!(
        event,
        AgentEvent::ToolResult { call_id, .. } if call_id.as_str() == "call-0"
    )));
    h.close().await;
}

#[tokio::test]
async fn harness_loop_records_a_finished_call_while_a_later_call_is_held() {
    let mut h = Harness::new().await;
    h.start(
        vec![
            call(
                0,
                "subagent_start",
                json!({"agent_id":"worker","task":"quick"}),
            ),
            worker(1),
        ],
        AccessScope::FullAccess,
        None,
    )
    .await;
    assert_eq!(h.arrived().await, "/hold/1");
    let recorded = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let events = events::events_after(&h.fixture.database, RUN, 0)
                .await
                .unwrap();
            if events.iter().any(|(_, event)| {
                matches!(event, AgentEvent::ToolResult { call_id, .. } if call_id.as_str() == "call-0")
            }) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await;
    assert!(
        recorded.is_ok(),
        "call-0 was not recorded while call-1 was held"
    );
    h.script.gate.send_replace(true);
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    h.close().await;
}

/// Three file_read calls in one model turn run side by side. Each finished
/// result is written while the others are still running; this path once failed
/// with "database is locked" in a few runs out of ten.
#[tokio::test]
async fn harness_loop_three_read_file_calls_in_one_turn_all_complete() {
    for _ in 0..5 {
        three_read_file_calls_complete_once().await;
    }
}

async fn three_read_file_calls_complete_once() {
    let h = Harness::new().await;
    let directory = h.fixture.root.join("project");
    std::fs::create_dir(&directory).unwrap();
    for (name, text) in [("a.txt", "alpha"), ("b.txt", "beta"), ("c.txt", "gamma")] {
        std::fs::write(directory.join(name), text).unwrap();
    }
    let selected = crate::projects::selection::select(
        &h.fixture.database,
        h.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(directory.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    h.start(
        vec![
            call(0, "file_read", json!({"path":"a.txt"})),
            call(1, "file_read", json!({"path":"b.txt"})),
            call(2, "file_read", json!({"path":"c.txt"})),
        ],
        AccessScope::ReadOnly,
        Some(selected.directory.unwrap().id),
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    let results = h.results();
    assert_eq!(results.len(), 3);
    for (i, text) in ["alpha", "beta", "gamma"].iter().enumerate() {
        assert_eq!(results[i]["tool_call_id"], format!("call-{i}"));
        let content = results[i]["content"].as_str().unwrap();
        assert!(content.contains(text), "call {i} returned: {content}");
    }
    h.close().await;
}

#[tokio::test]
async fn harness_loop_code_tools_answer_and_report_errors_to_the_next_request() {
    let h = Harness::new().await;
    let mut configuration =
        crate::configuration::service::load(&h.fixture.database, h.caller.principal())
            .await
            .unwrap();
    configuration.preferences.editor.code_tools = true;
    crate::configuration::service::save_verified(&h.resources, &h.caller, configuration)
        .await
        .unwrap();
    let root = &h.fixture.root;
    crate::projects::language::fixture_server::register(root, &["--pull", "--definitions"]);
    let service = crate::projects::language::LanguageService::new(
        "loop-runtime".into(),
        h.fixture.database.clone(),
        root.clone(),
        h.resources.handles.lifecycle.clone(),
    );
    assert!(h.resources.handles.language.set(Arc::new(service)).is_ok());
    let directory = root.join("project");
    std::fs::create_dir(&directory).unwrap();
    std::fs::write(directory.join("a.rs"), "hello\n").unwrap();
    let selected = crate::projects::selection::select(
        &h.fixture.database,
        h.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(directory.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap();
    h.start(
        vec![
            call(
                0,
                "lsp",
                json!({"operation":"definition","path":"a.rs","line":1,"column":1}),
            ),
            call(
                1,
                "file_patch",
                json!({"patch":"*** Begin Patch\n*** Update File: a.rs\n-hello\n+broken\n*** End Patch"}),
            ),
        ],
        AccessScope::FullAccess,
        Some(selected.directory.unwrap().id),
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    assert!(h.script.requests.lock().unwrap()[0]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["function"]["name"] == "lsp"));
    let results = h.results();
    assert_eq!(results[0]["content"], "a.rs:1:1: hello");
    assert!(
        results[1]["content"]
            .as_str()
            .unwrap()
            .ends_with("Errors and warnings:\na.rs:1:1 warning: broken [fixture 42]"),
        "{}",
        results[1]["content"]
    );
    h.resources
        .handles
        .language
        .get()
        .unwrap()
        .shutdown()
        .await
        .unwrap();
    h.close().await;
}

fn skill_file(root: &std::path::Path, name: &str, description: &str) -> std::path::PathBuf {
    let folder = root.join(name);
    std::fs::create_dir_all(folder.join("refs")).unwrap();
    std::fs::write(
        folder.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {description}\n---\nFollow the {name} steps.\n"),
    )
    .unwrap();
    std::fs::write(folder.join("refs/more.md"), "more detail").unwrap();
    folder
}

async fn select_project(h: &Harness, directory: &std::path::Path) -> String {
    std::fs::create_dir_all(directory).unwrap();
    crate::projects::selection::select(
        &h.fixture.database,
        h.caller.principal(),
        kanto_contracts::projects::ProjectTarget::Directory(directory.to_str().unwrap().into()),
        None,
    )
    .await
    .unwrap()
    .directory
    .unwrap()
    .id
}

impl Harness {
    fn system_prompt(&self) -> String {
        self.script.requests.lock().unwrap()[0]["messages"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|m| m["role"] == "system")
            .filter_map(|m| m["content"].as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[tokio::test]
async fn a_saved_rule_that_disables_read_file_also_stops_skill_reads() {
    use kanto_contracts::tools::policy::{SaveToolPolicy, ToolApproval, ToolPolicy, ToolRule};
    let h = Harness::new().await;
    let skill = skill_file(&h.fixture.root.join("skills"), "own-notes", "Keep notes.");
    crate::policy::settings::ToolPolicies::new(h.fixture.database.clone())
        .save(
            &h.caller,
            SaveToolPolicy {
                expected_revision: 0,
                policy: ToolPolicy {
                    internet: true,
                    rules: vec![ToolRule {
                        tool: "file_read".into(),
                        approval: ToolApproval::Off,
                        previous_approval: None,
                        projects: None,
                        paths: None,
                        programs: None,
                        hosts: None,
                    }],
                },
            },
        )
        .await
        .unwrap();
    h.start(
        vec![call(
            0,
            "file_read",
            json!({"path": skill.join("SKILL.md").display().to_string()}),
        )],
        AccessScope::ReadOnly,
        None,
    )
    .await;
    h.terminal().await;
    let results = h.results();
    let text = results[0]["content"].as_str().unwrap().to_owned();
    assert!(!text.contains("Follow the own-notes steps."), "{text}");
    h.close().await;
}

#[tokio::test]
async fn saved_tool_rule_allows_a_read_or_records_a_typed_refusal() {
    use kanto_contracts::{
        runs::ToolOutcome,
        tools::{
            policy::{SaveToolPolicy, ToolApproval, ToolPolicy, ToolRule},
            project::ProjectToolDetails,
            ToolPresentation,
        },
    };
    for (choice, expected) in [
        (ToolApproval::Default, ToolOutcome::Success),
        (ToolApproval::Off, ToolOutcome::BlockedByRule),
    ] {
        let h = Harness::new().await;
        let skill = skill_file(&h.fixture.root.join("skills"), "own-notes", "Keep notes.");
        crate::policy::settings::ToolPolicies::new(h.fixture.database.clone())
            .save(
                &h.caller,
                SaveToolPolicy {
                    expected_revision: 0,
                    policy: ToolPolicy {
                        internet: true,
                        rules: vec![ToolRule {
                            tool: "file_read".into(),
                            approval: choice,
                            previous_approval: None,
                            projects: None,
                            paths: None,
                            programs: None,
                            hosts: None,
                        }],
                    },
                },
            )
            .await
            .unwrap();
        h.start(
            vec![call(0, "file_read", json!({"path":skill.join("SKILL.md")}))],
            AccessScope::ReadOnly,
            None,
        )
        .await;
        assert_eq!(h.terminal().await, RunLifecycleState::Completed);
        let recorded = events::events_after(&h.fixture.database, RUN, 0)
            .await
            .unwrap();
        let (output, outcome, presentation) = recorded
            .iter()
            .find_map(|(_, event)| match event {
                AgentEvent::ToolResult {
                    name,
                    output,
                    outcome,
                    presentation_json,
                    ..
                } if name == "file_read" => {
                    Some((output, *outcome, presentation_json.as_deref().unwrap()))
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(outcome, Some(expected));
        assert_eq!(
            output.contains("Follow the own-notes steps."),
            choice == ToolApproval::Default
        );
        if choice == ToolApproval::Off {
            let presentation: ToolPresentation = serde_json::from_str(presentation).unwrap();
            assert_eq!(
                presentation.project_details,
                Some(ProjectToolDetails::BlockedByRule)
            );
        }
        h.close().await;
    }
}

#[tokio::test]
async fn a_personal_skill_file_reads_in_a_chat_without_a_project() {
    let h = Harness::new().await;
    let skill = skill_file(&h.fixture.root.join("skills"), "own-notes", "Keep notes.");
    h.start(
        vec![call(
            0,
            "file_read",
            json!({"path": skill.join("SKILL.md").display().to_string()}),
        )],
        AccessScope::ReadOnly,
        None,
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    let text = h.results()[0]["content"].as_str().unwrap().to_owned();
    assert!(text.contains("Follow the own-notes steps."), "{text}");
    h.close().await;
}

#[tokio::test]
async fn instructions_and_skills_reach_the_prompt_and_skill_files_read_in_a_read_only_chat() {
    let h = Harness::new().await;
    let directory = h.fixture.root.join("repo");
    let project = select_project(&h, &directory).await;
    std::fs::write(directory.join("CLAUDE.md"), "Always answer like a pirate.").unwrap();
    let project_skill = skill_file(
        &directory.join(".claude/skills"),
        "pirate-talk",
        "Speak pirate.",
    );
    skill_file(&h.fixture.root.join("skills"), "own-notes", "Keep notes.");
    let path = |p: &std::path::Path| p.display().to_string();
    h.start(
        vec![
            call(
                0,
                "file_read",
                json!({"path":path(&project_skill.join("SKILL.md"))}),
            ),
            call(
                1,
                "file_read",
                json!({"path":path(&project_skill.join("refs/more.md"))}),
            ),
        ],
        AccessScope::ReadOnly,
        Some(project),
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);

    let prompt = h.system_prompt();
    assert!(prompt.contains("Always answer like a pirate."), "{prompt}");
    assert!(prompt.contains("- pirate-talk: Speak pirate."), "{prompt}");
    assert!(prompt.contains("- own-notes: Keep notes."), "{prompt}");

    let results = h.results();
    let text = |i: usize| results[i]["content"].as_str().unwrap().to_owned();
    assert!(
        text(0).contains("Follow the pirate-talk steps."),
        "{}",
        text(0)
    );
    assert!(text(1).contains("more detail"), "{}", text(1));

    let messages = crate::storage::db::queries::conversations::load_chat(&h.fixture.database, 1)
        .await
        .unwrap();
    let rows: Vec<_> = messages
        .iter()
        .filter(|m| m.tool_name.as_deref() == Some(crate::instructions::TOOL_NAME))
        .collect();
    assert_eq!(rows.len(), 1, "the loaded files are shown once");
    assert!(rows[0].provider_payload_json.is_none());
    let requests = h.script.requests.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert!(
        !requests[1]
            .to_string()
            .contains("Previous backend tool result"),
        "the list of files is for the person, not the model"
    );
    h.close().await;
}

#[tokio::test]
async fn skill_instruction_and_supporting_reads_pass_saved_target_restrictions() {
    use kanto_contracts::tools::policy::*;
    for deny_paths in [true, false] {
        let h = Harness::new().await;
        let skill = skill_file(
            &h.fixture.root.join("skills"),
            "private-skill",
            "Listed skill.",
        );
        crate::policy::settings::ToolPolicies::new(h.fixture.database.clone())
            .save(
                &h.caller,
                SaveToolPolicy {
                    expected_revision: 0,
                    policy: ToolPolicy {
                        internet: true,
                        rules: vec![ToolRule {
                            tool: "file_read".into(),
                            approval: ToolApproval::Default,
                            previous_approval: None,
                            projects: (!deny_paths).then(Vec::new),
                            paths: deny_paths.then(Vec::new),
                            programs: None,
                            hosts: None,
                        }],
                    },
                },
            )
            .await
            .unwrap();
        h.start(
            vec![
                call(
                    0,
                    "file_read",
                    json!({"path":skill.join("SKILL.md").display().to_string()}),
                ),
                call(
                    1,
                    "file_read",
                    json!({"path":skill.join("refs/more.md").display().to_string()}),
                ),
            ],
            AccessScope::ReadOnly,
            None,
        )
        .await;
        assert_eq!(h.terminal().await, RunLifecycleState::Completed);
        let results = h.results();
        assert_eq!(results.len(), 2);
        let text = |i: usize| results[i]["content"].as_str().unwrap().to_owned();
        assert!(
            text(0).contains("Follow the private-skill steps."),
            "{}",
            text(0)
        );
        assert!(text(1).contains("more detail"), "{}", text(1));
        h.close().await;
    }
}

#[tokio::test]
async fn skills_work_without_a_project_and_a_disabled_skill_is_not_listed() {
    let h = Harness::new().await;
    let kept = skill_file(&h.fixture.root.join("skills"), "kept", "Stays listed.");
    skill_file(&h.fixture.root.join("skills"), "muted", "Switched off.");
    let mut tx = h.fixture.database.write_transaction().await.unwrap();
    crate::storage::db::queries::skills::set_skill_enabled(&mut tx, "muted", false)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    h.start(
        vec![call(
            0,
            "file_read",
            json!({"path":kept.join("SKILL.md").display().to_string()}),
        )],
        AccessScope::ReadOnly,
        None,
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    let prompt = h.system_prompt();
    assert!(prompt.contains("- kept: Stays listed."), "{prompt}");
    assert!(!prompt.contains("muted"), "{prompt}");
    assert!(h.results()[0]["content"]
        .as_str()
        .unwrap()
        .contains("Follow the kept steps."));
    h.close().await;
}

#[tokio::test]
async fn a_claude_code_agent_file_can_be_delegated_to_with_the_chat_model() {
    let mut h = Harness::new().await;
    let agents = h.fixture.root.join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("file-reviewer.md"),
        "---\nname: file-reviewer\ndescription: Reviews diffs\ntools: Read, Grep\nmodel: inherit\n---\nReview carefully.\n",
    )
    .unwrap();
    h.start(
        vec![call(
            0,
            "subagent_start",
            json!({"agent_id":"file-reviewer","task":"/hold/0"}),
        )],
        AccessScope::ReadOnly,
        None,
    )
    .await;
    assert_eq!(h.arrived().await, "/hold/0");
    h.script.gate.send_replace(true);
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    assert!(h.results()[0]["content"]
        .as_str()
        .unwrap()
        .contains("/hold/0"));
    h.close().await;
}

#[tokio::test]
async fn an_unavailable_file_agent_model_is_rejected_before_worker_dispatch() {
    let mut h = Harness::new().await;
    let agents = h.fixture.root.join("agents");
    std::fs::create_dir_all(&agents).unwrap();
    std::fs::write(
        agents.join("file-reviewer.md"),
        "---\nname: file-reviewer\ndescription: Reviews diffs\nmodel: no-such-model\n---\nReview carefully.\n",
    )
    .unwrap();
    h.start(
        vec![call(
            0,
            "subagent_start",
            json!({"agent_id":"file-reviewer","task":"/hold/0"}),
        )],
        AccessScope::ReadOnly,
        None,
    )
    .await;
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    assert!(h.script.held.lock().unwrap().is_empty());
    assert!(h.results()[0]["content"]
        .as_str()
        .unwrap()
        .contains("available"));
    h.close().await;
}

#[tokio::test]
async fn a_delegated_worker_gets_project_instructions_and_can_read_a_personal_skill() {
    let mut h = Harness::new().await;
    let directory = h.fixture.root.join("repo");
    let project = select_project(&h, &directory).await;
    std::fs::write(directory.join("AGENTS.md"), "Use tabs, never spaces.").unwrap();
    let skill = skill_file(&h.fixture.root.join("skills"), "own-notes", "Keep notes.");
    let task = format!("/hold/read-skill {}", skill.join("SKILL.md").display());
    h.start(
        vec![call(
            0,
            "subagent_start",
            json!({"agent_id":"worker","task":task}),
        )],
        AccessScope::ReadOnly,
        Some(project),
    )
    .await;
    assert_eq!(h.arrived().await, task);
    h.script.gate.send_replace(true);
    assert_eq!(h.terminal().await, RunLifecycleState::Completed);
    let worker = h.script.held.lock().unwrap()[0].to_string();
    assert!(worker.contains("Use tabs, never spaces."), "{worker}");
    let result = h.results()[0]["content"].as_str().unwrap().to_owned();
    assert!(result.contains("Follow the own-notes steps."), "{result}");
    h.close().await;
}
