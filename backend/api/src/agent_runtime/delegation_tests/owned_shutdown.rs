//! Combined owned-shutdown acceptance: one real admitted plain chat runs
//! through the runtime coordinator against an owned loopback provider under
//! `RuntimeResources` A while an isolated `RuntimeResources` B shares the same
//! Tokio executor. A is stopped through the owned lifecycle path the daemon
//! uses; the held provider/run futures are observed to end, the durable attempt
//! settles interrupted rather than completed and the run-owner claim is
//! released, while B still completes normal loopback work.
//!
//! The command probe exercises the same path through a real admitted run and a
//! valid project grant, so the physical systemd scope cleanup is proven by the
//! owned effect and never by a global process kill. It requires
//! `KANTO_TEST_USER_SCOPE=1`; without that environment it reports the native
//! cleanup gate as unverified instead of silently passing.
use super::super::AdmittedRunRequest;
use dioxus::server::axum::{
    self,
    extract::State,
    routing::{get, post},
    Json, Router,
};
use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
use kanto_contracts::runs::{AgentEvent, RunLifecycleState, RunPhase};
use kanto_runtime::configuration::service as configuration;
use kanto_runtime::providers::accounts::service::connect_account;
use kanto_runtime::resources::{OwnedWork, RuntimeResources};
use kanto_runtime::runs::{coordinator, events, lifecycle, service};
use kanto_runtime::storage::db::queries::runs as repository;
use kanto_runtime::storage::installed::DurableStore;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Owned loopback provider. `hold_next` makes exactly one inference request
/// block until the test releases it, so shutdown happens while the attempt's
/// provider future is genuinely in flight. `tool_call_next` returns one
/// `command_run` call for the command probe; `command` carries its shell text.
#[derive(Default)]
struct Loopback {
    calls: Mutex<Vec<Value>>,
    hold_next: AtomicBool,
    tool_call_next: AtomicBool,
    command: Mutex<Option<String>>,
    arrived: tokio::sync::Notify,
    release: tokio::sync::Notify,
    released_or_disconnected: tokio::sync::Notify,
}

/// Provider turns that reached a loopback, not counting chat-title requests.
fn turns(server: &Loopback) -> usize {
    server
        .calls
        .lock()
        .unwrap()
        .iter()
        .filter(|body| !super::is_title_request(body))
        .count()
}

async fn models() -> Json<Value> {
    Json(json!({"data":[{
        "id":"fixture-model",
        "limit":{"context":100000,"output":1000},
        "modalities":{"input":["text"],"output":["text"]},
        "tool_call":true,
        "reasoning":false
    }]}))
}

async fn infer(
    State(server): State<Arc<Loopback>>,
    Json(body): Json<Value>,
) -> impl axum::response::IntoResponse {
    let title = super::is_title_request(&body);
    server.calls.lock().unwrap().push(body);
    let header = [(axum::http::header::CONTENT_TYPE, "text/event-stream")];
    if title {
        // Counted like any request, but a title is not one of the scripted turns.
        return (header, super::title_stream());
    }
    if server.tool_call_next.swap(false, Ordering::SeqCst) {
        let command = server
            .command
            .lock()
            .unwrap()
            .clone()
            .expect("command probe sets the command_run text");
        let call = json!({"choices":[{"index":0,"delta":{"content":"","tool_calls":[{"index":0,"id":"command-1","type":"function","function":{"name":"command_run","arguments":json!({"command":command,"cwd":".","timeout_seconds":120}).to_string()}}]},"finish_reason":null}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
        return (
            header,
            format!("data: {call}\n\ndata: {finish}\n\ndata: [DONE]\n\n"),
        );
    }
    if server.hold_next.swap(false, Ordering::SeqCst) {
        struct SignalOnDrop<'a>(&'a tokio::sync::Notify);
        impl Drop for SignalOnDrop<'_> {
            fn drop(&mut self) {
                self.0.notify_one();
            }
        }
        let _finished = SignalOnDrop(&server.released_or_disconnected);
        server.arrived.notify_one();
        server.release.notified().await;
    }
    let first =
        json!({"choices":[{"index":0,"delta":{"content":"loopback answer"},"finish_reason":null}]});
    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
    (
        header,
        format!("data: {first}\n\ndata: {finish}\n\ndata: [DONE]\n\n"),
    )
}

/// One isolated runtime fixture: its own installation root, database, credential
/// store, project grant, provider account and owned loopback provider.
struct Fixture {
    root: PathBuf,
    resources: RuntimeResources,
    server: Arc<Loopback>,
    provider: tokio::task::JoinHandle<()>,
    project_path: PathBuf,
    grant: String,
    account_id: String,
    configuration: kanto_contracts::configuration::Configuration,
    revision: i64,
    caller: kanto_runtime::identity::caller::AuthenticatedCaller,
}

impl Fixture {
    fn context(&self) -> coordinator::RunContext<'_> {
        self.resources
            .run_context()
            .with_authenticated_admission(self.caller.clone())
    }

    fn run_owner(&self, run_id: &str) -> PathBuf {
        self.resources
            .data_dir
            .join("run-owners")
            .join(format!("{run_id}.lock"))
    }

    async fn close(self) {
        self.provider.abort();
        let _ = self.provider.await;
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

async fn fixture(tag: &str) -> Fixture {
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::temp_dir().join(format!(
        "kanto-owned-shutdown-{tag}-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&root)
        .unwrap();
    let project_path = root.join("project");
    std::fs::create_dir(&project_path).unwrap();
    std::fs::write(project_path.join("input.txt"), "fixture marker\n").unwrap();

    let server = Arc::new(Loopback::default());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let router = Router::new()
        .route("/models", get(models))
        .route("/chat/completions", post(infer))
        .with_state(server.clone());
    let provider = tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });

    // The explicit installation root is the same one the daemon supplies, so
    // `RuntimeResources` and the store agree on owner locks and credentials.
    let store = DurableStore::connect_at(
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

    let resources = RuntimeResources::from_store(store, &root).unwrap();
    let account_id = format!("{tag}-account");
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    let operation = format!("owned-shutdown-{tag}");
    connect_account(
        &resources.store.database,
        &resources.credentials,
        "owner",
        &ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: operation.clone(),
            expected_revision: None,
            id: account_id.clone(),
            provider_id: "custom".into(),
            label: format!("Owned shutdown {tag}"),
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
        &resources.run_context(),
        "owner",
        Some("custom"),
        Some("fixture-model"),
        Some(&account_id),
    )
    .await
    .unwrap()[0]
        .catalog_revision;
    kanto_runtime::storage::db::migrations::bots::migrate(&resources.store.database)
        .await
        .unwrap();

    Fixture {
        root,
        resources,
        server,
        provider,
        project_path,
        grant,
        account_id,
        configuration,
        revision,
        caller,
    }
}

/// Insert the durable admitted attempt without starting it. A closed runtime
/// must then refuse to register it, leaving it queued for the next owner.
async fn insert_run(fixture: &Fixture, run_id: &str, prompt: &str) -> i64 {
    let chat = fixture.resources.store.create_chat(prompt).await.unwrap();
    let request: AdmittedRunRequest = serde_json::from_value(json!({
        "chat_id": chat,
        "prompt": prompt,
        "instructions": "Frozen owned-shutdown fixture rules.",
        "execution_principal": "owner",
        "access_scope": "full_access",
        "preferred_provider_id": "custom",
        "preferred_model_id": "fixture-model",
        "preferred_account_id": &fixture.account_id,
        "catalog_revision": fixture.revision,
        "workspace_id": &fixture.grant,
        "configuration": &fixture.configuration,
    }))
    .unwrap();
    super::saved_budget::queue(&fixture.context(), run_id, chat, &request).await;
    chat
}

async fn start_run(fixture: &Fixture, run_id: &str, prompt: &str) -> i64 {
    let chat = insert_run(fixture, run_id, prompt).await;
    coordinator::ensure_run_started(&fixture.context(), run_id)
        .await
        .unwrap();
    chat
}

async fn wait_terminal(database: &kanto_runtime::storage::db::Database, run_id: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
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

async fn wait_outstanding_zero(fixture: &Fixture) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while fixture.resources.handles.lifecycle.outstanding() != 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "owned tasks remained after settlement: {}",
            fixture.resources.handles.lifecycle.outstanding()
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn systemd_run() -> Option<PathBuf> {
    ["/run/current-system/sw/bin", "/usr/bin", "/bin"]
        .into_iter()
        .map(|directory| PathBuf::from(directory).join("systemd-run"))
        .find(|path| path.is_file())
}

async fn user_scope_available() -> bool {
    if rustix::process::getuid().as_raw() == 0
        || rustix::process::getuid() != rustix::process::geteuid()
    {
        return false;
    }
    let Some(systemd_run) = systemd_run() else {
        return false;
    };
    let uid = rustix::process::getuid().as_raw();
    tokio::process::Command::new(systemd_run)
        .args(["--user", "--scope", "--quiet", "--collect", "--", "true"])
        .env("XDG_RUNTIME_DIR", format!("/run/user/{uid}"))
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path=/run/user/{uid}/bus"),
        )
        .status()
        .await
        .is_ok_and(|status| status.success())
}

async fn check() {
    for key in ["NO_PROXY", "no_proxy"] {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, "localhost,127.0.0.1,::1");
        }
    }
    let a = fixture("a").await;
    let b = fixture("b").await;
    assert!(
        !Arc::ptr_eq(
            &a.resources.handles.lifecycle,
            &b.resources.handles.lifecycle
        ),
        "isolated runtimes must not share a lifecycle"
    );

    // A real admitted plain chat whose provider response is held mid-flight.
    a.server.hold_next.store(true, Ordering::SeqCst);
    let run_a = "owned-shutdown-a-run";
    let chat_a = start_run(&a, run_a, "OWNED_SHUTDOWN hold the provider response").await;
    tokio::time::timeout(Duration::from_secs(20), a.server.arrived.notified())
        .await
        .expect("A's provider response was not held");
    // A chat title is a separate request; only the held turn is counted here.
    assert_eq!(
        turns(&a.server),
        1,
        "exactly the held request reached A's loopback"
    );
    assert_eq!(
        lifecycle::status(&a.resources.store.database, run_a)
            .await
            .unwrap(),
        Some(RunLifecycleState::Running)
    );
    assert!(
        a.resources
            .handles
            .running_runs
            .lock()
            .unwrap()
            .contains(run_a),
        "A's in-process run registry owns the admitted attempt"
    );
    assert!(
        a.run_owner(run_a).exists(),
        "the run-owner lock exists while A executes"
    );

    // Accept queued work while the ORIGINAL runtime/caller is still enabled.
    // After stop only its registration may be attempted; no late grant/save.
    let late = "owned-shutdown-a-late";
    let _late_chat = insert_run(&a, late, "queued before close").await;

    // The daemon-owned stop path: quiesce admission, join cooperative work and
    // observe the held provider task. The execution now owns its provider
    // stream and cancels/joins it during its own settlement, so shutdown sees
    // no orphaned provider task to abort.
    let report = a
        .resources
        .shutdown_owned_work(Duration::from_secs(3))
        .await;
    assert!(report.admission_quiesced, "A's admission gate must quiesce");
    assert_eq!(
        report.executions_aborted, 0,
        "the admitted execution observed the gate and settled itself"
    );
    assert_eq!(
        report.provider_tasks_aborted, 0,
        "the execution joined its owned provider stream before shutdown had to abort it"
    );
    assert_eq!(report.effects_aborted, 0);
    assert!(
        !report.forced_stop,
        "every owned task, including the held provider stream, stopped cooperatively: {report:?}"
    );
    assert_eq!(
        report.unjoined, 0,
        "every owned future was observed to end: {report:?}"
    );
    assert!(!report.lock_poisoned);
    assert_eq!(
        report.completed, 2,
        "the execution and its owned provider stream both joined cooperatively: {report:?}"
    );
    assert!(
        report.clean(),
        "provider interruption is expected; aborting a run is not: {report:?}"
    );
    assert_eq!(a.resources.handles.lifecycle.outstanding(), 0);

    // No new admission or effect may register once the gate closed.
    assert!(
        a.resources.handles.lifecycle.try_admit().is_none(),
        "A stays closed"
    );
    let ran = Arc::new(AtomicBool::new(false));
    let refused = {
        let ran = Arc::clone(&ran);
        a.resources
            .handles
            .lifecycle
            .spawn(OwnedWork::Effect, None, async move {
                ran.store(true, Ordering::SeqCst);
            })
    };
    assert!(
        refused.is_none(),
        "A refuses a new owned effect after close"
    );
    assert!(!ran.load(Ordering::SeqCst), "the refused effect never ran");

    // The durable attempt is honestly interrupted, never completed, and carries
    // no answer from the held provider response.
    let inspection = service::inspect(&a.resources.store.database, run_a)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(inspection.chat_id, chat_a);
    assert_eq!(inspection.status, RunLifecycleState::Interrupted);
    assert_eq!(inspection.phase, RunPhase::Terminal);
    let recorded = events::events_after(&a.resources.store.database, run_a, 0)
        .await
        .unwrap();
    assert!(
        recorded
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::RunInterrupted { .. })),
        "the durable attempt records interruption: {recorded:?}"
    );
    assert!(
        !recorded
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)),
        "runtime shutdown must not fabricate completion"
    );
    assert!(
        !recorded
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::ToolStarted { .. })),
        "the held response was never consumed"
    );
    assert_eq!(
        recorded
            .iter()
            .filter(|(_, event)| matches!(event, AgentEvent::Done))
            .count(),
        1
    );
    let history = kanto_runtime::storage::db::queries::conversations::load_chat(
        &a.resources.store.database,
        chat_a,
    )
    .await
    .unwrap();
    assert!(
        history
            .iter()
            .all(|message| !message.content.contains("loopback answer")),
        "the held provider answer must never be persisted as a completed answer"
    );

    // The run-owner lock and in-process registry are released with the attempt.
    assert!(
        a.resources.handles.running_runs.lock().unwrap().is_empty(),
        "the run registry released the interrupted attempt"
    );
    assert!(
        !a.run_owner(run_a).exists(),
        "the run-owner lock file is released"
    );

    // Releasing the held server response cannot revive the attempt or trigger a
    // retry: the aborted provider future is gone.
    a.server.release.notify_one();
    tokio::time::timeout(
        Duration::from_secs(10),
        a.server.released_or_disconnected.notified(),
    )
    .await
    .expect("the held provider request must be released or disconnected");
    assert_eq!(
        turns(&a.server),
        1,
        "an interrupted attempt never retried the provider"
    );
    assert_eq!(
        lifecycle::status(&a.resources.store.database, run_a)
            .await
            .unwrap(),
        Some(RunLifecycleState::Interrupted),
        "a late response cannot rewrite the durable interruption"
    );

    // Previously accepted queued work stays queued for the next owner; no
    // provider request, owner lock or run registration can be created.
    let calls_before_late = turns(&a.server);
    coordinator::ensure_run_started(&a.context(), late)
        .await
        .unwrap();
    assert_eq!(
        lifecycle::status(&a.resources.store.database, late)
            .await
            .unwrap(),
        Some(RunLifecycleState::Queued),
        "a closed runtime refuses late registration instead of starting work"
    );
    assert!(!a
        .resources
        .handles
        .running_runs
        .lock()
        .unwrap()
        .contains(late));
    assert!(!a.run_owner(late).exists());
    assert_eq!(turns(&a.server), calls_before_late);

    // Repeating shutdown is a no-op, not a second cleanup or panic.
    let repeated = a
        .resources
        .shutdown_owned_work(Duration::from_millis(200))
        .await;
    assert!(repeated.admission_quiesced);
    assert_eq!(repeated.completed, 0);
    assert_eq!(repeated.executions_aborted, 0);
    assert_eq!(repeated.provider_tasks_aborted, 0);
    assert_eq!(repeated.effects_aborted, 0);
    assert_eq!(repeated.unjoined, 0);
    assert!(!repeated.forced_stop);
    assert!(!repeated.lock_poisoned);
    assert!(
        repeated.clean(),
        "repeated shutdown must stay clean: {repeated:?}"
    );

    // B, isolated on the same executor, still admits and completes normal work.
    let run_b = "owned-shutdown-b-run";
    let chat_b = start_run(&b, run_b, "OWNED_SHUTDOWN_B normal loopback work").await;
    wait_terminal(&b.resources.store.database, run_b).await;
    assert_eq!(
        lifecycle::status(&b.resources.store.database, run_b)
            .await
            .unwrap(),
        Some(RunLifecycleState::Completed),
        "B must complete its own admitted run after A stopped"
    );
    wait_outstanding_zero(&b).await;
    assert_eq!(
        b.server.calls.lock().unwrap().len(),
        1,
        "B sends only the answer request, with no auxiliary title inference"
    );
    let b_history = kanto_runtime::storage::db::queries::conversations::load_chat(
        &b.resources.store.database,
        chat_b,
    )
    .await
    .unwrap();
    assert!(
        b_history
            .iter()
            .any(|message| message.content.contains("loopback answer")),
        "B's answer is persisted from its own loopback"
    );
    assert!(
        b.resources.handles.lifecycle.try_admit().is_some(),
        "B never closed its gate"
    );
    let b_report = b
        .resources
        .shutdown_owned_work(Duration::from_secs(2))
        .await;
    assert!(b_report.admission_quiesced);
    assert_eq!(b_report.unjoined, 0);
    assert!(b_report.clean(), "B's own shutdown is clean: {b_report:?}");

    a.close().await;
    b.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owned_shutdown_joins_an_admitted_run_and_spares_an_isolated_runtime() {
    check().await;
}

async fn check_command() {
    for key in ["NO_PROXY", "no_proxy"] {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, "localhost,127.0.0.1,::1");
        }
    }
    let a = fixture("command").await;
    const MARKER: &str = "owned-shutdown-command-started";
    let marker = a.project_path.join(MARKER);
    let run_a = "owned-shutdown-command-run";
    *a.server.command.lock().unwrap() = Some(format!("touch {MARKER}; sleep 30"));
    a.server.tool_call_next.store(true, Ordering::SeqCst);
    start_run(
        &a,
        run_a,
        "OWNED_SHUTDOWN_COMMAND run an owned scoped command",
    )
    .await;

    // Wait until the physical command actually started inside its scope.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while !marker.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the fixture command never started; scope cleanup cannot be proven"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    // The daemon-owned stop path must cancel the command through its own effect
    // cleanup and confirm the scope is gone, without a global process kill.
    let report = a
        .resources
        .shutdown_owned_work(Duration::from_secs(10))
        .await;
    assert!(report.admission_quiesced, "A's admission gate must quiesce");
    assert_eq!(
        report.effects_aborted, 0,
        "the scoped command joined its own cleanup instead of being aborted: {report:?}"
    );
    assert_eq!(report.executions_aborted, 0);
    assert_eq!(
        report.unjoined, 0,
        "every owned future was observed to end: {report:?}"
    );
    assert!(
        !report.forced_stop,
        "a cooperative command shutdown needs no forced abort"
    );
    assert!(
        report.clean(),
        "unexpected owned shutdown report: {report:?}"
    );
    assert_eq!(a.resources.handles.lifecycle.outstanding(), 0);
    assert_eq!(
        lifecycle::status(&a.resources.store.database, run_a)
            .await
            .unwrap(),
        Some(RunLifecycleState::Interrupted),
        "the run that owned the stopped command settles interrupted"
    );
    assert!(a.resources.handles.running_runs.lock().unwrap().is_empty());
    assert!(
        !a.run_owner(run_a).exists(),
        "the run-owner lock file is released"
    );

    let recorded = events::events_after(&a.resources.store.database, run_a, 0)
        .await
        .unwrap();
    let (output, ok) = recorded
        .iter()
        .find_map(|(_, event)| match event {
            AgentEvent::ToolResult {
                name, output, ok, ..
            } if name == "command_run" => Some((output.clone(), *ok)),
            _ => None,
        })
        .expect("the real command tool result must be durably recorded");
    assert!(
        !ok,
        "a command stopped by shutdown is not a successful result"
    );
    assert!(
        output.contains("\"status\":\"cancelled\""),
        "the command result records its cancellation: {output}"
    );
    assert!(
        output.contains("\"cleanup_confirmed\":true"),
        "the command effect confirms the physical scope cleanup: {output}"
    );
    assert!(
        !recorded
            .iter()
            .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)),
        "shutdown must not fabricate completion"
    );
    assert_eq!(
        turns(&a.server),
        1,
        "no second provider turn may start after the command was cancelled"
    );

    a.close().await;
}

/// Needs a non-root Linux host with working user systemd scopes. It is ignored
/// by default so a host without them never reports a pass it did not check.
#[ignore = "needs KANTO_TEST_USER_SCOPE=1 and working user systemd scopes; run with --ignored"]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn owned_shutdown_confirms_scoped_command_cleanup_through_a_real_admitted_run() {
    assert!(
        std::env::var_os("KANTO_TEST_USER_SCOPE").is_some(),
        "set KANTO_TEST_USER_SCOPE=1 on a non-root host with working user systemd scopes"
    );
    assert!(
        user_scope_available().await,
        "KANTO_TEST_USER_SCOPE=1 requires working user systemd scopes; native command cleanup remains unverified on this host"
    );
    check_command().await;
}
