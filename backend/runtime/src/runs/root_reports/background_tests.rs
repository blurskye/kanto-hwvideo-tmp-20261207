//! Background delegation through the real native loop against a scripted
//! loopback provider: a root launches a worker without waiting, keeps working
//! or finishes, and the worker's report reaches the root exactly once.
use crate::identity::caller::AuthenticatedCaller;
use crate::resources::RuntimeResources;
use crate::runs::coordinator::ensure_run_started;
use crate::runs::{cancellation, lifecycle};
use crate::storage::db::test_support::{self, Fixture};
use crate::storage::db::Database;
use kanto_contracts::configuration::StoredAgent;
use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
use kanto_contracts::runs::{
    access::AccessScope, AgentChatIntent, AgentRunMode, RunLifecycleState,
};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::watch;

use crate::accepted_fixture;
#[path = "../admission/delegated_connectors/tests/positive_fixture.rs"]
mod original_fixture;

const MODEL: &str = "fixture-model";
const MEMORY_MODEL: &str = "fixture-memory-model";
const ACCOUNT: &str = "background-account";
const ROOT_TASK: &str = "ROOT-TASK";
const CHILD_TASK: &str = "CHILD-TASK";
const REPORT_MARK: &str = "Background subagent report";
const ROOT: &str = "root-run";

macro_rules! until {
    ($harness:expr, $what:expr, $condition:expr) => {{
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        while !$condition {
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for {}\n{}",
                $what,
                $harness.explain().await
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }};
}

mod goal_tests;
#[cfg(target_os = "linux")]
mod hooks_tests;
#[cfg(target_os = "linux")]
mod jobs_tests;
#[path = "questions_tests.rs"]
mod questions_tests;
#[path = "show_tests.rs"]
mod show_tests;
mod tool_surface_tests;
mod worker_control_tests;

/// The model: answers by the content of the request, so concurrent root and
/// worker requests need no ordering. The worker is held until its gate opens;
/// in busy mode the root's second answer is held until the root gate opens.
struct Script {
    #[cfg(target_os = "linux")]
    job_script: Mutex<Option<jobs_tests::Scenario>>,
    busy: bool,
    worker_gate: watch::Sender<bool>,
    root_gate: watch::Sender<bool>,
    requests: Mutex<Vec<Value>>,
    requests_changed: watch::Sender<()>,
    allow_disconnect: AtomicBool,
    controls: Mutex<Option<worker_control_tests::Scenario>>,
    /// A free-form model for tests of the tool surface.
    surface: Mutex<Option<tool_surface_tests::Model>>,
    goal: Mutex<Option<goal_tests::Scenario>>,
}

impl Script {
    async fn answer(&self, input: &Value) -> String {
        #[cfg(target_os = "linux")]
        {
            let scenario = self.job_script.lock().unwrap().clone();
            if let Some(scenario) = scenario {
                // The app's own chat-title request repeats the prompt as plain text, so
                // the job scenario must not read it as a command.
                if crate::storage::db::test_support::is_title_request(input) {
                    let answer = json!({"choices":[{"index":0,"delta":{"content":"Jobs fixture."},"finish_reason":null}]});
                    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
                    return format!("data: {answer}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
                }
                return jobs_tests::answer(self, input, scenario).await;
            }
        }
        let surface = self.surface.lock().unwrap().clone();
        if let Some(model) = surface {
            return tool_surface_tests::answer(&model, input);
        }
        let goal = *self.goal.lock().unwrap();
        if let Some(goal) = goal {
            return goal.answer(input);
        }
        let controls = *self.controls.lock().unwrap();
        if let Some(controls) = controls {
            return controls.answer(self, input).await;
        }
        let messages = input["messages"].as_array().unwrap();
        let users: Vec<&str> = messages
            .iter()
            .filter(|message| message["role"] == "user")
            .filter_map(|message| message["content"].as_str())
            .collect();
        let results: Vec<&str> = messages
            .iter()
            .filter(|message| message["role"] == "tool")
            .filter_map(|message| message["tool_call_id"].as_str())
            .collect();
        if users.contains(&show_tests::PROMPT) {
            return show_tests::answer(&results);
        }
        if users.contains(&"ASK-USER-COMMA-TEST") {
            if results.contains(&"question-call") {
                return text("ANSWER-RECEIVED");
            }
            return call(
                "question-call",
                "ask_user",
                json!({"questions":[{"question":"Question","multi_select":true,"options":[{"label":"A"},{"label":"B"},{"label":"A, B"}]}]}),
            );
        }
        for (prompt, handoff) in [
            ("HANDOFF-BROWSER", "browser"),
            ("HANDOFF-DESKTOP", "desktop"),
        ] {
            if users.contains(&prompt) {
                if results.contains(&"handoff-call") {
                    return text("HANDOFF-DONE");
                }
                return call(
                    "handoff-call",
                    "ask_user",
                    json!({"handoff":handoff,"questions":[{"question":"Done?","options":[{"label":"Done"},{"label":"Can't continue"}]}]}),
                );
            }
        }
        let secret_answer = users.contains(&"ASK-USER-SECRET-TEST");
        if secret_answer || users.contains(&"ASK-USER-TEST") {
            assert!(input["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["function"]["name"] == "ask_user"));
            if results.contains(&"question-call") {
                let expected = if secret_answer {
                    "\"Which color?\" = [\"[secret ANSWER_SECRET]\"]"
                } else {
                    "\"Which color?\" = [\"Green\"]"
                };
                assert!(messages
                    .iter()
                    .any(|m| m["role"] == "tool" && m["content"] == expected));
                return text("ANSWER-RECEIVED");
            }
            return call(
                "question-call",
                "ask_user",
                json!({"questions":[{"question":"Which color?","header":"Color","options":[{"label":"Red"},{"label":"Blue"}]}]}),
            );
        }
        if users.iter().any(|content| content.contains(REPORT_MARK)) {
            return text("ROOT-SAW-REPORT");
        }
        if users.iter().any(|content| *content == CHILD_TASK) {
            assert!(!input["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["function"]["name"] == "ask_user"));
            open(&self.worker_gate).await;
            return text("CHILD-ANSWER");
        }
        if results.contains(&"root-list") {
            return text("ROOT-NO-REPORT");
        }
        if results.contains(&"root-delegate") {
            if self.busy {
                open(&self.root_gate).await;
                return call("root-list", "list_projects", json!({}));
            }
            return text("ROOT-WAITS");
        }
        call(
            "root-delegate",
            "subagent_start",
            json!({"agent_id":"worker","task":CHILD_TASK,"background":true}),
        )
    }

    fn requests_containing(&self, needle: &str) -> usize {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|input| input["messages"].to_string().contains(needle))
            .count()
    }
}

async fn open(gate: &watch::Sender<bool>) {
    let mut receiver = gate.subscribe();
    let _ = receiver.wait_for(|open| *open).await;
}

fn text(answer: &str) -> String {
    let delta = json!({"choices":[{"index":0,"delta":{"content":answer},"finish_reason":null}]});
    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
}

fn call(id: &str, name: &str, arguments: Value) -> String {
    let call = json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":id,"type":"function",
        "function":{"name":name,"arguments":arguments.to_string()}}]},"finish_reason":null}]});
    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
    format!("data: {call}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
}

async fn serve(
    listener: tokio::net::TcpListener,
    script: Arc<Script>,
    mut stop: watch::Receiver<bool>,
) {
    let mut connections = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            biased;
            Some(result) = connections.join_next() => result.expect("provider connection task"),
            _ = stop.wait_for(|stop| *stop) => break,
            accepted = listener.accept() => {
                let (socket, _) = accepted.expect("accept fixture provider connection");
                connections.spawn(connection(socket, Arc::clone(&script)));
            }
        }
    }
    drop(listener);
    while let Some(result) = connections.join_next().await {
        result.expect("provider connection task");
    }
}

async fn connection(socket: TcpStream, script: Arc<Script>) {
    if let Err(error) = respond(socket, &script).await {
        assert!(
            script.allow_disconnect.load(Ordering::Relaxed)
                && matches!(
                    error.kind(),
                    std::io::ErrorKind::UnexpectedEof
                        | std::io::ErrorKind::ConnectionAborted
                        | std::io::ErrorKind::ConnectionReset
                        | std::io::ErrorKind::BrokenPipe
                ),
            "fixture provider connection: {error}"
        );
    }
}

async fn respond(mut socket: TcpStream, script: &Script) -> std::io::Result<()> {
    let mut bytes = Vec::new();
    let mut chunk = [0_u8; 4096];
    let end = loop {
        let read = socket.read(&mut chunk).await?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "provider client disconnected before sending headers",
            ));
        }
        bytes.extend_from_slice(&chunk[..read]);
        if let Some(end) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
            break end + 4;
        }
    };
    let head = String::from_utf8(bytes[..end].to_vec()).unwrap();
    let length = head
        .lines()
        .find_map(|line| {
            line.split_once(':')
                .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                .map(|(_, value)| value.trim().parse::<usize>().unwrap())
        })
        .unwrap_or(0);
    while bytes.len() < end + length {
        let read = socket.read(&mut chunk).await?;
        if read == 0 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "provider client disconnected before sending body",
            ));
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    let (kind, body) = if head.starts_with("GET /models ") {
        (
            "application/json",
            json!({"data":[
                original_fixture::descriptor(MODEL),
                original_fixture::descriptor(MEMORY_MODEL),
            ]})
            .to_string(),
        )
    } else {
        let input: Value = serde_json::from_slice(&bytes[end..end + length]).unwrap();
        script.requests.lock().unwrap().push(input.clone());
        script.requests_changed.send_replace(());
        ("text/event-stream", script.answer(&input).await)
    };
    let response = format!(
        "HTTP/1.1 200 OK\r\ncontent-type: {kind}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    socket.write_all(response.as_bytes()).await?;
    socket.shutdown().await
}

struct Peer {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Peer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

struct Harness {
    server: Peer,
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    script: Arc<Script>,
    fixture: Fixture,
}

impl Harness {
    /// `capacity` is how many operations the account admits at once (the
    /// product default is one); `hold_worker` keeps the worker's model answer
    /// at the provider until its gate opens.
    async fn start(busy: bool, capacity: u16, hold_worker: bool) -> Self {
        let fixture = Fixture::sqlite().await;
        test_support::seed_user(&fixture.database, "owner").await;
        let (resources, caller) = accepted_fixture::resources(&fixture).await;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        // These fixtures drive direct tool calls; the default codemode is Only, so pin Off.
        let mut configuration =
            crate::configuration::service::load(&fixture.database, caller.principal())
                .await
                .unwrap();
        configuration.preferences.model_rules.all.codemode =
            Some(kanto_contracts::configuration::Codemode::Off);
        crate::configuration::service::save_verified(&resources, &caller, configuration)
            .await
            .unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        let script = Arc::new(Script {
            #[cfg(target_os = "linux")]
            job_script: Mutex::new(None),
            busy,
            worker_gate: watch::channel(!hold_worker).0,
            root_gate: watch::channel(false).0,
            requests: Mutex::new(Vec::new()),
            requests_changed: watch::channel(()).0,
            allow_disconnect: AtomicBool::new(false),
            controls: Mutex::new(None),
            surface: Mutex::new(None),
            goal: Mutex::new(None),
        });
        let (stop, receiver) = watch::channel(false);
        let server = Peer {
            stop,
            task: tokio::spawn(serve(listener, Arc::clone(&script), receiver)),
        };
        crate::providers::accounts::service::connect_account(
            &fixture.database,
            &resources.credentials,
            "owner",
            &ConnectProviderAccountRequest {
                region: String::new(),
                method: String::new(),
                operation_id: "background-connect".into(),
                expected_revision: None,
                id: ACCOUNT.into(),
                provider_id: "custom".into(),
                label: "Background fixture".into(),
                credential:
                    json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),
                    "inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"})
                    .to_string(),
            },
            &caller,
        )
        .await
        .unwrap();
        if capacity > 1 {
            let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
            crate::providers::pools::seed_capacity(
                &fixture.database,
                ACCOUNT,
                crate::providers::pools::CapacityFacts {
                    key: String::new(),
                    revision: 0,
                    max_concurrent: capacity,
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
        }
        accepted_fixture::consent(&resources, &caller, 10, 8, 120).await;
        let mut configuration =
            crate::configuration::service::load(&fixture.database, caller.principal())
                .await
                .unwrap();
        configuration.preferences.subagents_enabled = true;
        for (id, main) in [("lead", true), ("worker", false)] {
            configuration.agents.push(StoredAgent {
                tools: None,
                id: id.into(),
                name: id.into(),
                is_main_agent: main,
                is_subagent: !main,
                description: "Does focused work".into(),
                icon: String::new(),
                provider: "custom".into(),
                model: MODEL.into(),
                default_thinking_variant: "Default".into(),
                prompt: format!("{id} role"),
                tail: None,
                model_selection: None,
            });
        }
        crate::configuration::service::save_verified(&resources, &caller, configuration)
            .await
            .unwrap();
        Self {
            fixture,
            resources,
            caller,
            script,
            server,
        }
    }

    fn database(&self) -> &Database {
        &self.fixture.database
    }

    /// Accept the root and start its real loop.
    async fn start_root(&self) {
        self.start_root_in(None, AccessScope::WorkspaceWrite).await;
    }

    async fn start_root_in(&self, project: Option<String>, scope: AccessScope) {
        accepted_fixture::queue(
            &self.resources,
            &self.caller,
            Self::root_intent(project, scope),
            ROOT,
        )
        .await;
        let context = accepted_fixture::context(&self.resources, &self.caller);
        ensure_run_started(&context, ROOT).await.unwrap();
    }

    fn root_intent(project: Option<String>, scope: AccessScope) -> AgentChatIntent {
        AgentChatIntent {
            codemode: None,
            chat_id: 1,
            prompt: ROOT_TASK.into(),
            mode: AgentRunMode::Build,
            access_scope: scope,
            preferred_provider_id: Some("custom".into()),
            preferred_account_id: Some(ACCOUNT.into()),
            preferred_model_id: Some(MODEL.into()),
            project_directory_id: project,
            agent_id: Some("lead".into()),
            bot_id: None,
            thinking_variant: None,
            speed_variant: None,
            attachment_ids: vec![],
            model_selection: None,
            worktree: None,
        }
    }

    /// Two dispatchers racing over the same durable rows.
    async fn dispatch_twice(&self) {
        let (first, second) = (self.resources.run_context(), self.resources.run_context());
        let (mut first_after, mut second_after) = (0, 0);
        let (mut first_cursor, mut second_cursor) = (0, 0);
        let (a, b) = tokio::join!(
            crate::tasks::dispatch::tick(&first, 0, 0, &mut first_after, &mut first_cursor),
            crate::tasks::dispatch::tick(&second, 0, 0, &mut second_after, &mut second_cursor)
        );
        a.unwrap();
        b.unwrap();
    }

    async fn count(&self, sql: &'static str) -> i64 {
        sqlx::query_scalar(sql)
            .fetch_one(self.database().sqlite_pool().unwrap())
            .await
            .unwrap()
    }

    async fn worker(&self) -> String {
        sqlx::query_scalar("select child_run_id from root_reports")
            .fetch_one(self.database().sqlite_pool().unwrap())
            .await
            .unwrap()
    }

    async fn status(&self, run: &str) -> Option<RunLifecycleState> {
        lifecycle::status(self.database(), run).await.unwrap()
    }

    /// The worker's own request is at the provider (held by its gate). The
    /// root's second request also names the task, so two requests mean both.
    async fn worker_reached_the_provider(&self) {
        until!(
            self,
            "the worker to reach the provider",
            self.script.requests_containing(CHILD_TASK) >= 2
        );
    }

    /// Everything needed to read a failed expectation without a debugger.
    async fn explain(&self) -> String {
        let pool = self.database().sqlite_pool().unwrap();
        let runs: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
            "select id,lifecycle_status,parent_run_id,error from agent_runs order by rowid",
        )
        .fetch_all(pool)
        .await
        .unwrap();
        let reports: Vec<(String, i64, Option<String>, Option<i64>)> = sqlx::query_as(
            "select coalesce(child_run_id,job_id),chat_id,outcome,consumed_message_id from root_reports",
        )
        .fetch_all(pool)
        .await
        .unwrap();
        let requests: Vec<Vec<String>> = self
            .script
            .requests
            .lock()
            .unwrap()
            .iter()
            .map(|input| {
                input["messages"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|message| {
                        let content = message["content"].as_str().unwrap_or("").replace('\n', " ");
                        let role = message["role"].as_str().unwrap_or("?");
                        let content = content.chars().take(48).collect::<String>();
                        match message["tool_call_id"].as_str() {
                            Some(call) => format!("{role}[{call}]:{content}"),
                            None => format!("{role}:{content}"),
                        }
                    })
                    .collect()
            })
            .collect();
        format!("runs={runs:#?}\nreports={reports:#?}\nrequests={requests:#?}")
    }

    async fn close(mut self) {
        self.script.worker_gate.send_replace(true);
        self.script.root_gate.send_replace(true);
        let shutdown = self
            .resources
            .shutdown_owned_work(Duration::from_secs(3))
            .await;
        if !shutdown.clean() {
            self.fixture.directory().preserve();
        }
        self.server.stop.send_replace(true);
        tokio::time::timeout(Duration::from_secs(5), &mut self.server.task)
            .await
            .expect("fixture provider did not drain")
            .expect("fixture provider failed");
        assert!(
            shutdown.clean(),
            "fixture shutdown was not clean: {shutdown:?}"
        );
        self.database().sqlite_pool().unwrap().close().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_background_launch_returns_a_handle_and_an_idle_root_is_continued_once() {
    let harness = Harness::start(false, 2, true).await;
    harness.start_root().await;
    // The root finishes while its worker is still held by the provider: the
    // launch did not wait.
    original_fixture::terminal(harness.database(), ROOT).await;
    assert_eq!(
        harness.status(ROOT).await,
        Some(RunLifecycleState::Completed),
        "{}",
        harness.explain().await
    );
    let worker = harness.worker().await;
    harness.worker_reached_the_provider().await;
    assert_eq!(
        harness.status(&worker).await,
        Some(RunLifecycleState::Running),
        "{}",
        harness.explain().await
    );
    let handle: String = sqlx::query_scalar(
        "select content from messages where chat_id=1 and tool_name='subagent_start'",
    )
    .fetch_one(harness.database().sqlite_pool().unwrap())
    .await
    .unwrap();
    let handle: Value = serde_json::from_str(&handle).unwrap();
    assert_eq!(handle["run_id"], worker.as_str());
    assert_eq!(handle["agent_id"], "worker");
    assert_eq!(handle["status"], "running");

    // Nothing is delivered or continued while the worker runs.
    harness.dispatch_twice().await;
    assert_eq!(
        harness
            .count("select count(*) from agent_runs where previous_run_id is not null")
            .await,
        0
    );

    harness.script.worker_gate.send_replace(true);
    until!(
        harness,
        "the worker to settle",
        harness.status(&worker).await == Some(RunLifecycleState::Completed)
    );
    harness.dispatch_twice().await;
    let continuations: Vec<String> =
        sqlx::query_scalar("select id from agent_runs where previous_run_id='root-run'")
            .fetch_all(harness.database().sqlite_pool().unwrap())
            .await
            .unwrap();
    assert_eq!(
        continuations.len(),
        1,
        "two dispatchers admit one continuation"
    );
    let continuation = &continuations[0];
    original_fixture::terminal(harness.database(), continuation).await;
    assert_eq!(
        harness.status(continuation).await,
        Some(RunLifecycleState::Completed)
    );

    // Exactly one delivery, anchored in the root's own conversation.
    assert_eq!(
        harness
            .count("select count(*) from messages where chat_id=1 and tool_name='subagent_report'")
            .await,
        1
    );
    assert_eq!(
        harness
            .count("select count(*) from root_reports where consumed_message_id is not null")
            .await,
        1
    );
    assert_eq!(harness.script.requests_containing(REPORT_MARK), 1);
    assert!(harness.script.requests_containing("CHILD-ANSWER") >= 1);
    let last: String = sqlx::query_scalar(
        "select content from messages where chat_id=1 and role='assistant' order by id desc limit 1",
    )
    .fetch_one(harness.database().sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(last, "ROOT-SAW-REPORT");

    // The continuation spent what the root left, under the same deadline and
    // original accepted authority; it minted no new grant.
    let pool = harness.database().sqlite_pool().unwrap();
    let ledger = "select model_limit,model_used,deadline from accepted_settings_chat_effect_budgets where run_id=$1";
    let root: (i64, i64, i64) = sqlx::query_as(ledger)
        .bind(ROOT)
        .fetch_one(pool)
        .await
        .unwrap();
    assert_eq!(root.1, 4, "root, worker and continuation share one ledger");
    assert_eq!(
        harness
            .count("select count(*) from accepted_settings_chat_effect_budgets")
            .await,
        1
    );
    assert!(crate::storage::db::queries::tasks::model_budget_current(
        harness.database(),
        continuation,
        1
    )
    .await
    .unwrap());
    let origins: Vec<(String, Option<String>)> = sqlx::query_as(
        "select run_id,session_hash from run_original_authority_roots order by run_id",
    )
    .fetch_all(pool)
    .await
    .unwrap();
    assert_eq!(origins.len(), 2);
    assert_eq!(origins[0].1, origins[1].1);

    // Everything is delivered: more dispatching admits and sends nothing.
    harness.dispatch_twice().await;
    assert_eq!(
        harness
            .count("select count(*) from agent_runs where chat_id=1 and parent_run_id is null")
            .await,
        2
    );
    assert_eq!(harness.script.requests.lock().unwrap().len(), 4);
    harness.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_root_waits_for_credential_preparation_without_failing() {
    let harness = Harness::start(false, 2, false).await;
    let held = harness.resources.credentials.operations().lock().await;
    harness.start_root().await;
    assert!(
        tokio::time::timeout(
            Duration::from_millis(250),
            original_fixture::terminal(harness.database(), ROOT),
        )
        .await
        .is_err(),
        "credential contention must wait, not fail\n{}",
        harness.explain().await
    );
    assert!(harness.script.requests.lock().unwrap().is_empty());
    drop(held);
    original_fixture::terminal(harness.database(), ROOT).await;
    assert_eq!(
        harness.status(ROOT).await,
        Some(RunLifecycleState::Completed),
        "{}",
        harness.explain().await
    );
    harness.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_root_reads_the_report_at_its_next_boundary_exactly_once() {
    let harness = Harness::start(true, 3, true).await;
    harness.start_root().await;
    // The root is mid-turn (its second answer is held) while the worker runs.
    harness.worker_reached_the_provider().await;
    let worker = harness.worker().await;
    harness.script.worker_gate.send_replace(true);
    until!(
        harness,
        "the worker's report",
        harness
            .count("select count(*) from root_reports where ready_at is not null")
            .await
            == 1
    );
    assert_eq!(harness.status(ROOT).await, Some(RunLifecycleState::Running));
    assert_eq!(
        harness
            .count("select count(*) from root_reports where consumed_message_id is not null")
            .await,
        0,
        "nothing is applied mid-turn"
    );

    harness.script.root_gate.send_replace(true);
    original_fixture::terminal(harness.database(), ROOT).await;
    assert_eq!(
        harness.status(ROOT).await,
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(
        harness.status(&worker).await,
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(harness.script.requests_containing(REPORT_MARK), 1);
    let last: String = sqlx::query_scalar(
        "select content from messages where chat_id=1 and role='assistant' order by id desc limit 1",
    )
    .fetch_one(harness.database().sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(last, "ROOT-SAW-REPORT");
    assert_eq!(
        harness
            .count("select count(*) from messages where chat_id=1 and tool_name='subagent_report'")
            .await,
        1
    );

    // Delivered in the same run: no continuation is ever needed.
    harness.dispatch_twice().await;
    assert_eq!(
        harness
            .count("select count(*) from agent_runs where previous_run_id is not null")
            .await,
        0
    );
    harness.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_aborted_background_worker_reports_once_while_its_parent_is_running() {
    let harness = Harness::start(true, 2, true).await;
    harness
        .script
        .allow_disconnect
        .store(true, Ordering::Relaxed);
    harness.start_root().await;
    harness.worker_reached_the_provider().await;
    let worker = harness.worker().await;
    assert!(harness
        .resources
        .handles
        .lifecycle
        .abort_execution_for_run(&worker));
    until!(harness, "the aborted worker to report", {
        harness.dispatch_twice().await;
        harness.status(&worker).await == Some(RunLifecycleState::Interrupted)
    });
    assert_eq!(harness.status(ROOT).await, Some(RunLifecycleState::Running));
    harness.script.root_gate.send_replace(true);
    original_fixture::terminal(harness.database(), ROOT).await;
    harness.dispatch_twice().await;
    assert_eq!(
        harness
            .count("select count(*) from root_reports where consumed_message_id is not null")
            .await,
        1
    );
    assert_eq!(
        harness
            .count("select count(*) from messages where chat_id=1 and tool_name='subagent_report'")
            .await,
        1
    );
    assert_eq!(harness.count("select count(*) from agent_run_events where run_id='root-run' and json_extract(event_json,'$.type')='child_run_completed'").await, 1);
    assert_eq!(harness.count("select count(*) from agent_runs where lifecycle_status in ('queued','running','cancelling')").await, 0);
    harness.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn stopping_the_finished_root_stops_its_background_worker_without_waking_it() {
    let harness = Harness::start(false, 2, true).await;
    harness
        .script
        .allow_disconnect
        .store(true, Ordering::Relaxed);
    harness.start_root().await;
    original_fixture::terminal(harness.database(), ROOT).await;
    harness.worker_reached_the_provider().await;
    let worker = harness.worker().await;
    assert_eq!(
        harness.status(&worker).await,
        Some(RunLifecycleState::Running),
        "{}",
        harness.explain().await
    );

    assert!(cancellation::request_cancellation(harness.database(), ROOT)
        .await
        .unwrap());
    until!(
        harness,
        "the worker to stop",
        harness.status(&worker).await == Some(RunLifecycleState::Cancelled)
    );
    harness.dispatch_twice().await;
    let (outcome, consumed): (String, Option<i64>) = sqlx::query_as(
        "select outcome,consumed_message_id from root_reports where child_run_id=$1",
    )
    .bind(&worker)
    .fetch_one(harness.database().sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!((outcome.as_str(), consumed), ("cancelled", None));
    assert_eq!(
        harness
            .count("select count(*) from agent_runs where previous_run_id is not null")
            .await,
        0,
        "an explicit stop is never resurrected"
    );
    harness.close().await;
}

/// The product default admits one operation per account. A root and its
/// background worker then take turns on it: neither fails for the other's
/// in-flight call, and the report is still delivered exactly once.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_root_and_its_background_worker_take_turns_on_a_single_account_slot() {
    let harness = Harness::start(false, 1, false).await;
    harness.start_root().await;
    original_fixture::terminal(harness.database(), ROOT).await;
    let worker = harness.worker().await;
    until!(
        harness,
        "the worker to settle",
        harness.status(&worker).await == Some(RunLifecycleState::Completed)
    );
    // Whether the root read the report itself or was continued for it, the
    // single report reaches the conversation once and nothing failed.
    until!(harness, "the report to be delivered", {
        harness.dispatch_twice().await;
        harness
                .count("select count(*) from root_reports where consumed_message_id is not null")
                .await
                == 1
                && harness
                    .count("select count(*) from agent_runs where lifecycle_status in ('queued','running','cancelling')")
                    .await
                    == 0
    });
    assert_eq!(
        harness
            .count("select count(*) from agent_runs where lifecycle_status<>'completed'")
            .await,
        0,
        "{}",
        harness.explain().await
    );
    assert_eq!(
        harness
            .count("select count(*) from messages where chat_id=1 and tool_name='subagent_report'")
            .await,
        1
    );
    assert_eq!(harness.script.requests_containing(REPORT_MARK), 1);
    harness.close().await;
}

#[test]
fn the_delegate_tool_declares_a_boolean_background_mode() {
    let agent = StoredAgent {
        tools: None,
        id: "worker".into(),
        name: "Worker".into(),
        is_main_agent: false,
        is_subagent: true,
        description: "Does focused work".into(),
        icon: String::new(),
        provider: "custom".into(),
        model: MODEL.into(),
        default_thinking_variant: "Default".into(),
        prompt: String::new(),
        tail: None,
        model_selection: None,
    };
    let tool = crate::runs::workers::delegation_tool(&[agent]).unwrap();
    assert_eq!(
        tool.parameters["properties"]["background"]["type"],
        "boolean"
    );
    assert_eq!(tool.parameters["required"], json!(["agent_id", "task"]));
}
