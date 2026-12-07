use super::*;

#[tokio::test]
async fn request_and_background_owners_are_the_supplied_resources() {
    let data_dir = std::env::temp_dir().join(format!(
        "kanto-host-resources-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir_all(&data_dir).unwrap();
    let store =
        kanto_runtime::storage::installed::DurableStore::connect_at("sqlite::memory:", &data_dir)
            .await
            .unwrap();
    let resources = RuntimeResources::from_store(store, &data_dir).unwrap();
    assert_eq!(resources.store.data_dir(), data_dir.as_path());
    assert_eq!(
        resources.credential_store.path(),
        data_dir.join("kanto.sqlite3")
    );
    // The dispatcher is started from the same context and holds no global.
    let dispatcher = task_dispatcher(&resources).unwrap();
    let report = stop_owned_work(&resources, dispatcher, Duration::from_secs(2))
        .await
        .unwrap();
    assert!(report.clean());
    drop(resources);
    std::fs::remove_dir_all(data_dir).unwrap();
}

fn disposable_root(tag: &str) -> std::path::PathBuf {
    use std::os::unix::fs::DirBuilderExt;
    let root = std::env::temp_dir().join(format!("kanto-{tag}-{:032x}", rand::random::<u128>()));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&root)
        .unwrap();
    root
}

#[test]
fn startup_ignores_an_existing_bootstrap_file() {
    use std::os::unix::fs::MetadataExt;
    let root = disposable_root("ignored-bootstrap");
    let path = root.join("bootstrap.json");
    // Invalid JSON proves startup never tries to parse the old file.
    std::fs::write(&path, b"not json; must remain untouched\n").unwrap();
    let before = std::fs::metadata(&path).unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let authority = InstallationAuthority::acquire(&root).unwrap();
    let resources = runtime.block_on(open_resources(&authority)).unwrap();
    let after = std::fs::metadata(&path).unwrap();
    assert_eq!(
        (
            before.ino(),
            before.len(),
            before.mtime(),
            before.mtime_nsec(),
            before.atime(),
            before.atime_nsec()
        ),
        (
            after.ino(),
            after.len(),
            after.mtime(),
            after.mtime_nsec(),
            after.atime(),
            after.atime_nsec()
        )
    );
    assert!(!root.join("bootstrap.json.tmp").exists());
    assert!(!root.join("bootstrap.json.bak").exists());
    assert!(!root.join(".bootstrap.json.kanto.lock").exists());
    assert_eq!(
        std::fs::read(&path).unwrap(),
        b"not json; must remain untouched\n"
    );
    drop((resources, authority));
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn open_resources_uses_the_explicit_root() {
    let root = disposable_root("open-resources");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let authority = InstallationAuthority::acquire(&root).unwrap();
    let resources = runtime.block_on(open_resources(&authority)).unwrap();
    assert_eq!(resources.store.data_dir(), root.as_path());
    assert!(resources.credential_store.path().starts_with(&root));
    assert!(resources.handles.installation.is_some());
    drop(resources);
    drop(authority);
    let _ = std::fs::remove_dir_all(&root);
}

// Owned work cloned from the runtime context keeps the installation lease
// after composition drops its own authority and resource handles; a
// second start stays refused until that work actually stops.
#[tokio::test]
async fn owned_work_holds_the_installation_lease_until_it_stops() {
    let root = disposable_root("authority-lifetime");
    let authority = InstallationAuthority::acquire(&root).unwrap();
    let resources = open_resources(&authority).await.unwrap();
    let release = Arc::new(tokio::sync::Notify::new());
    let release_task = Arc::clone(&release);
    // The spawned future deliberately retains only the lifecycle, never the
    // full handles or the installation Arc: the owned-task boundary itself
    // must keep the shared lease locked until this future drops.
    let future_lifecycle = Arc::clone(&resources.handles.lifecycle);
    let joined = resources
        .handles
        .lifecycle
        .spawn(
            kanto_runtime::resources::OwnedWork::Effect,
            None,
            async move {
                let _lifecycle = future_lifecycle;
                release_task.notified().await;
            },
        )
        .expect("the authoritative runtime admits owned work");
    drop(authority);
    drop(resources);
    assert!(
        InstallationAuthority::acquire(&root).is_err(),
        "unjoined owned work must keep the installation lease locked"
    );
    release.notify_one();
    joined.await.unwrap();
    let restarted = InstallationAuthority::acquire(&root).unwrap();
    assert_eq!(restarted.directory().path, root);
    drop(restarted);
    let _ = std::fs::remove_dir_all(&root);
}

// The standalone composition path itself refuses a second host on a held
// root even when its own bind port is free, before it serves or bootstraps.
#[tokio::test]
async fn standalone_run_refuses_a_second_host_on_a_held_root() {
    let root = disposable_root("standalone-exclusivity");
    let authority = InstallationAuthority::acquire(&root).unwrap();
    let resources = open_resources(&authority).await.unwrap();
    let bind = "127.0.0.1:0".parse::<SocketAddr>().unwrap();
    let error = run(bind, &root, kanto_api::host::headless_frontend(), None)
        .await
        .unwrap_err();
    assert!(
        format!("{error:#}").contains("Another daemon owns this installation"),
        "standalone run must refuse at the shared authority, got: {error:#}"
    );
    drop(resources);
    drop(authority);
    let _ = std::fs::remove_dir_all(&root);
}

// Startup/shutdown repeats on one installation: each round composes owned
// execution work, stops it through the daemon boundary, and proves the
// store and a fresh dispatcher remain usable afterwards.
#[tokio::test]
async fn startup_shutdown_repeats_release_owned_work_and_keep_the_store_usable() {
    let root = disposable_root("host-restart");
    for round in 0..2 {
        let authority = InstallationAuthority::acquire(&root).unwrap();
        let resources = open_resources(&authority).await.unwrap();
        assert_eq!(resources.handles.lifecycle.outstanding(), 0);
        let dispatcher = task_dispatcher(&resources).unwrap();
        // The task and occurrence dispatchers and the attention watcher
        // register owned effects during startup. This helper has no connectors.
        assert!(dispatcher.connectors.is_none());
        assert_eq!(
            resources.handles.lifecycle.outstanding(),
            3,
            "round {round} owns the task and occurrence dispatchers and attention watcher"
        );
        let (finished, mut settled) = tokio::sync::oneshot::channel();
        let (observed_stop, stopping) = tokio::sync::oneshot::channel();
        let (release, released) = tokio::sync::oneshot::channel();
        let lifecycle = resources.handles.lifecycle.clone();
        let execution = resources
            .handles
            .lifecycle
            .spawn(
                kanto_runtime::resources::OwnedWork::Execution,
                Some(format!("host-round-{round}")),
                async move {
                    lifecycle.wait_for_stop().await;
                    observed_stop.send(()).unwrap();
                    released.await.unwrap();
                    let _ = finished.send("interrupted");
                },
            )
            .expect("runtime admits before shutdown");
        resources
            .handles
            .lifecycle
            .spawn(
                kanto_runtime::resources::OwnedWork::ProviderStream,
                None,
                std::future::pending::<()>(),
            )
            .expect("runtime admits before shutdown");
        let releasing = async {
            stopping.await.expect("execution observed stop");
            release.send(()).unwrap();
        };
        let (stopped, ()) = tokio::join!(
            stop_owned_work(&resources, dispatcher, Duration::from_secs(5)),
            releasing,
        );
        let error = stopped.expect_err("a forced provider stop is not a clean daemon shutdown");
        let report = &error
            .downcast_ref::<UncleanOwnedShutdown>()
            .expect("the refused stop retains its shutdown report")
            .report;
        assert!(report.admission_quiesced);
        // The fixture execution and the three startup effects return normally
        // after stop; only the held provider is aborted.
        assert_eq!(
            report.completed, 4,
            "round {round} joins the execution, task and occurrence dispatchers and attention watcher"
        );
        execution
            .await
            .expect("the original owned execution is joined, not replaced");
        assert_eq!(report.executions_aborted, 0);
        assert_eq!(report.provider_tasks_aborted, 1);
        assert_eq!(settled.try_recv(), Ok("interrupted"));
        assert_eq!(resources.handles.lifecycle.outstanding(), 0);
        assert!(resources.handles.lifecycle.is_stopping());
        // The canonical store stays usable after shutdown and reopen, and
        // the composition releases the installation gate after owned work.
        assert!(!resources.store.identity().owner_configured().await.unwrap());
        drop(resources);
        drop(authority);
    }
    let authority = InstallationAuthority::acquire(&root).unwrap();
    let reopened = open_resources(&authority).await.unwrap();
    assert!(!reopened.handles.lifecycle.is_stopping());
    drop(reopened);
    drop(authority);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installed_connector_and_schedule_owners_join_without_a_second_execution_or_isolated_stop()
{
    let root_a = disposable_root("dispatchers-a");
    let root_b = disposable_root("dispatchers-b");
    let authority_a = InstallationAuthority::acquire(&root_a).unwrap();
    let authority_b = InstallationAuthority::acquire(&root_b).unwrap();
    let resources_a = open_resources(&authority_a).await.unwrap();
    let resources_b = open_resources(&authority_b).await.unwrap();
    // Ordinary workspace growth must not prevent installation startup. This
    // exceeds the delegated file inspection bound without granting file access.
    let mut deep = root_a.join("scratch-growth");
    for _ in 0..65 {
        deep.push("nested");
    }
    std::fs::create_dir_all(deep).unwrap();
    let (resources_a, installed) = crate::installation::connectors::install(resources_a)
        .await
        .unwrap();
    let original = resources_a.handles.lifecycle.clone();
    let dispatchers = start_dispatchers(&resources_a, installed.clone())
        .await
        .unwrap();
    assert!(
        dispatchers.connectors.is_some(),
        "the actual connector owner is retained by daemon assembly"
    );
    assert!(Arc::ptr_eq(&original, &resources_a.handles.lifecycle));
    assert!(
        resources_a.handles.running_runs.lock().unwrap().is_empty(),
        "background owners are not admitted agent executions"
    );
    // Occurrence and connector owners are registered Effects; bounded
    // recovery batches may also be present and are joined by their owner.
    assert!(original.outstanding() >= 2);
    let report = stop_owned_work(&resources_a, dispatchers, Duration::from_secs(3))
        .await
        .unwrap();
    assert!(
        report.clean(),
        "the installed original owners must join: {report:?}"
    );
    assert_eq!(original.outstanding(), 0);
    assert!(original.is_stopping());
    assert!(!resources_b.handles.lifecycle.is_stopping());
    assert!(
        resources_b.handles.lifecycle.try_admit().is_some(),
        "isolated installation B is spared"
    );
    assert!(resources_b
        .shutdown_owned_work(Duration::from_secs(3))
        .await
        .clean());
    drop(installed);
    drop(resources_a);
    drop(resources_b);
    drop(authority_a);
    drop(authority_b);
    std::fs::remove_dir_all(root_a).unwrap();
    std::fs::remove_dir_all(root_b).unwrap();
}

// ---------------------------------------------------------------------
// Standalone signal ordering: the real host router plus an admitted
// loopback run with an open client subscription must not deadlock the
// shutdown boundary. All state here is disposable: its own installation
// root, SQLite file, loopback provider and fixture credential.
// ---------------------------------------------------------------------

use dioxus::server::axum;
use dioxus::server::axum::{extract::State, response::IntoResponse as _};
use kanto_client::connection::{RunEvents as _, RuntimeConnection as _};
use kanto_client::http::HttpConnection;
use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
use kanto_contracts::runs::{AgentEvent, RunLifecycleState};
use kanto_runtime::providers::accounts::service::connect_account;
use kanto_runtime::runs::{events, lifecycle, service};
use kanto_runtime::storage::installed::DurableStore;
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

// Loopback provider. `hold_next` makes the next inference response emit one
// post-header delta and then hold the body open; `held_dropped` observes
// that the runtime abandoned the held body.
#[derive(Default)]
struct LoopbackProvider {
    calls: Mutex<Vec<Value>>,
    hold_next: AtomicBool,
    arrived: tokio::sync::Notify,
    held_dropped: Arc<AtomicUsize>,
}

struct HeldResponse(Arc<AtomicUsize>);

impl Drop for HeldResponse {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

async fn provider_models() -> axum::Json<Value> {
    axum::Json(json!({"data":[{
        "id":"fixture-model",
        "limit":{"context":100000,"output":1000},
        "tool_call":true,
        "modalities":{"input":["text"],"output":["text"]},
        "reasoning":false
    }]}))
}

// The app's chat-title request. It starts with the run's first answer, so it can
// reach the provider before the run's own turn. It is neither counted nor held.
fn is_title_request(body: &Value) -> bool {
    body["messages"]
        .as_array()
        .and_then(|messages| messages.iter().rev().find(|m| m["role"] == "user"))
        .and_then(|m| m["content"].as_str())
        .is_some_and(|content| content.starts_with("Write a title"))
}

async fn provider_infer(
    State(server): State<Arc<LoopbackProvider>>,
    axum::Json(body): axum::Json<Value>,
) -> axum::response::Response {
    let title = is_title_request(&body);
    if !title {
        server.calls.lock().unwrap().push(body);
    }
    let header = [(axum::http::header::CONTENT_TYPE, "text/event-stream")];
    if title || !server.hold_next.swap(false, Ordering::SeqCst) {
        let first = json!({"choices":[{"index":0,"delta":{"content":"loopback answer"},"finish_reason":null}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        let body = format!("data: {first}\n\ndata: {finish}\n\ndata: [DONE]\n\n");
        return (header, body).into_response();
    }
    // Post-header hold: one real delta is written, then the body stays open
    // until the owning provider task is stopped.
    server.arrived.notify_one();
    let held = Arc::clone(&server.held_dropped);
    let first = json!({"choices":[{"index":0,"delta":{"content":"partial held answer"},"finish_reason":null}]});
    let chunk = format!("data: {first}\n\n");
    let stream = futures_util::stream::unfold(Some(chunk), move |state| {
        let held = Arc::clone(&held);
        async move {
            match state {
                Some(chunk) => Some((Ok::<Vec<u8>, std::io::Error>(chunk.into_bytes()), None)),
                None => {
                    let _held = HeldResponse(held);
                    std::future::pending::<()>().await;
                    None
                }
            }
        }
    });
    (header, axum::body::Body::from_stream(stream)).into_response()
}

struct StandaloneFixture {
    root: PathBuf,
    resources: RuntimeResources,
    server: Arc<LoopbackProvider>,
    provider: tokio::task::JoinHandle<()>,
    grant: String,
    account_id: String,
    token: String,
    caller: kanto_runtime::identity::caller::AuthenticatedCaller,
}

impl StandaloneFixture {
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

async fn standalone_fixture(tag: &str) -> StandaloneFixture {
    use std::os::unix::fs::DirBuilderExt;
    for key in ["NO_PROXY", "no_proxy"] {
        if std::env::var_os(key).is_none() {
            std::env::set_var(key, "localhost,127.0.0.1,::1");
        }
    }
    let root = std::env::temp_dir().join(format!(
        "kanto-standalone-shutdown-{tag}-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .recursive(true)
        .create(&root)
        .unwrap();
    let project_path = root.join("project");
    std::fs::create_dir(&project_path).unwrap();
    std::fs::write(project_path.join("input.txt"), "fixture marker\n").unwrap();

    let server = Arc::new(LoopbackProvider::default());
    let provider_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_origin = format!("http://{}", provider_listener.local_addr().unwrap());
    let provider_router = axum::Router::new()
        .route("/models", axum::routing::get(provider_models))
        .route("/chat/completions", axum::routing::post(provider_infer))
        .with_state(Arc::clone(&server));
    let provider = tokio::spawn(async move {
        axum::serve(provider_listener, provider_router)
            .await
            .unwrap()
    });

    let database_url = format!("sqlite://{}", root.join("fixture.sqlite3").display());
    let store = DurableStore::connect_at(&database_url, &root)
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
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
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
        session.token.clone(),
    )
    .await
    .unwrap();
    let operation = format!("standalone-shutdown-{tag}");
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
            label: format!("Standalone shutdown {tag}"),
            credential: json!({
                "api_key": "fixture-only",
                "models_url": format!("{provider_origin}/models"),
                "inference_url": format!("{provider_origin}/chat/completions"),
                "protocol": "openai_compatible"
            })
            .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    kanto_runtime::storage::db::migrations::bots::migrate(&resources.store.database)
        .await
        .unwrap();
    let mut saved = kanto_runtime::configuration::service::load(&resources.store.database, &owner)
        .await
        .unwrap();
    let before_saved = saved.clone();
    saved.preferences.chat_budget = Some(kanto_contracts::configuration::OrdinaryChatBudget {
        model_attempts: 2,
        tool_calls: 0,
        elapsed_seconds: 120,
    });
    let saved = kanto_runtime::configuration::service::save_verified(&resources, &caller, saved)
        .await
        .unwrap();
    let mut preserved = saved;
    preserved.revision = before_saved.revision;
    preserved.preferences.chat_budget = before_saved.preferences.chat_budget;
    assert_eq!(preserved, before_saved);

    StandaloneFixture {
        root,
        resources,
        server,
        provider,
        grant,
        account_id,
        token: session.token,
        caller,
    }
}

async fn start_run(
    fixture: &StandaloneFixture,
    prompt: &str,
) -> kanto_runtime::runs::admission::AdmittedChatRun {
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let principal = fixture
        .resources
        .store
        .identity()
        .authenticate(&fixture.token, now)
        .await
        .unwrap()
        .unwrap();
    // Use the real preparer/catalog/settings freeze and atomic admission,
    // not a hand-built snapshot with today's guessed authority/defaults.
    fixture.caller.verify().await.unwrap();
    assert_eq!(fixture.caller.principal(), &principal);
    let context = fixture
        .resources
        .run_context()
        .with_authenticated_admission(fixture.caller.clone());
    let admitted = kanto_runtime::runs::admission::admit_agent_chat(
        &context,
        &principal,
        kanto_contracts::runs::AgentChatIntent {
            codemode: None,
            chat_id: 0,
            prompt: prompt.into(),
            model_selection: None,
            project_directory_id: Some(fixture.grant.clone()),
            access_scope: kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
            mode: kanto_contracts::runs::AgentRunMode::Build,
            preferred_provider_id: Some("custom".into()),
            preferred_model_id: Some("fixture-model".into()),
            preferred_account_id: Some(fixture.account_id.clone()),
            bot_id: None,
            agent_id: None,
            thinking_variant: None,
            speed_variant: None,
            attachment_ids: Vec::new(),
            worktree: None,
        },
        kanto_runtime::runs::admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    let (_, captured, _, _, _) =
        service::load_execution_fixture(&fixture.resources.store.database, &admitted.run_id)
            .await
            .unwrap()
            .unwrap();
    let snapshot = serde_json::to_value(&captured).unwrap();
    assert_eq!(captured.execution_principal(), Some("owner"));
    assert_eq!(
        captured.access_scope(),
        Some(kanto_contracts::runs::access::AccessScope::WorkspaceWrite)
    );
    assert_eq!(
        captured.preferred_account_id(),
        Some(fixture.account_id.as_str())
    );
    assert!(snapshot["catalog_revision"].is_i64());
    let ledger: (i64, i64) = sqlx::query_as(
        "select model_limit,tool_limit from accepted_settings_chat_effect_budgets where run_id=$1",
    )
    .bind(&admitted.run_id)
    .fetch_one(fixture.resources.store.database.sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(ledger, (2, 0));
    admitted
}

async fn wait_terminal(
    database: &kanto_runtime::storage::db::Database,
    run_id: &str,
) -> RunLifecycleState {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let status = lifecycle::status(database, run_id).await.unwrap();
        if let Some(status) = status {
            if lifecycle::is_terminal(status) {
                return status;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "attempt {run_id} did not settle: {status:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// A browser tab keeps a composer draft stream open. Shutdown must close it so
// ingress drains inside its bound and the host returns without an error.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standalone_shutdown_closes_open_draft_streams() {
    use kanto_client::conversations::drafts::{ComposerDraftConnection as _, ComposerDrafts as _};
    let a = standalone_fixture("drafts").await;
    let chat = a.resources.store.create_chat("Open tab").await.unwrap();
    let host_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host_addr = host_listener.local_addr().unwrap();
    let (security, origin) =
        kanto_api::host::http_security(&a.resources.store, &a.root, host_addr, None, None).unwrap();
    let languages = kanto_api::host::LanguageRuntime::new(&a.resources, &security).unwrap();
    let app = languages.attach(kanto_api::host::router(
        kanto_api::host::headless_frontend(),
        a.resources.clone(),
        security,
    ));
    languages.start().unwrap();
    let tasks = task_dispatcher(&a.resources).unwrap();
    let serve_resources = a.resources.clone();
    let serve_languages = languages.clone();
    let (stop, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let served = tokio::spawn(async move {
        serve_installed_until(
            host_listener,
            app,
            &serve_resources,
            tasks,
            async move {
                let _ = stop_rx.await;
            },
            Duration::from_secs(3),
            Duration::from_secs(5),
            Some(&serve_languages),
        )
        .await
    });

    let connection = HttpConnection::new(&origin, &a.token).unwrap();
    let mut drafts = connection.subscribe_composer_draft(chat, 0).await.unwrap();
    let first = tokio::time::timeout(Duration::from_secs(5), drafts.next())
        .await
        .expect("no initial draft snapshot")
        .unwrap();
    assert!(first.is_some());

    stop.send(()).unwrap();
    tokio::time::timeout(Duration::from_secs(10), served)
        .await
        .expect("shutdown did not return while the draft stream was open")
        .expect("serve task panicked")
        .expect("host shutdown failed with the draft stream open");
    let ended = tokio::time::timeout(Duration::from_secs(5), drafts.next())
        .await
        .expect("the draft stream stayed open after shutdown");
    assert!(matches!(ended, Ok(None)), "the stream ends cleanly");
    languages.shutdown(Duration::from_secs(2)).await.unwrap();
    a.close().await;
}

// The actual standalone host boundary: with an open client subscription to
// the real router and a held post-header provider stream, the injected
// signal must stop the owned runtime before ingress drains, settle the run
// interrupted (never completed) and spare an isolated runtime B.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standalone_signal_stops_owned_run_before_bounded_ingress_drain() {
    let a = standalone_fixture("a").await;
    let b = standalone_fixture("b").await;
    assert!(
        !Arc::ptr_eq(
            &a.resources.handles.lifecycle,
            &b.resources.handles.lifecycle
        ),
        "isolated runtimes must not share a lifecycle"
    );

    // A real admitted run whose loopback provider emits one delta and then
    // holds the response body open.
    a.server.hold_next.store(true, Ordering::SeqCst);
    let admitted_a = start_run(&a, "STANDALONE_SHUTDOWN hold the provider stream").await;
    let run_a = admitted_a.run_id.as_str();
    let chat_a = admitted_a.chat_id;
    tokio::time::timeout(Duration::from_secs(20), a.server.arrived.notified())
        .await
        .expect("A's provider response was not held");
    let model_used: i64 = sqlx::query_scalar(
        "select model_used from accepted_settings_chat_effect_budgets where run_id=$1",
    )
    .bind(run_a)
    .fetch_one(a.resources.store.database.sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(
        model_used, 1,
        "the original run owns the first provider debit"
    );
    assert_eq!(
        lifecycle::status(&a.resources.store.database, run_a)
            .await
            .unwrap(),
        Some(RunLifecycleState::Running)
    );
    assert!(
        a.run_owner(run_a).exists(),
        "the run-owner lock exists while A executes"
    );

    // The actual host router on a real TCP listener, with an injected
    // shutdown trigger instead of a process signal.
    let host_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let host_addr = host_listener.local_addr().unwrap();
    let (security, origin) =
        kanto_api::host::http_security(&a.resources.store, &a.root, host_addr, None, None).unwrap();
    let languages = kanto_api::host::LanguageRuntime::new(&a.resources, &security).unwrap();
    let app = languages.attach(kanto_api::host::router(
        kanto_api::host::headless_frontend(),
        a.resources.clone(),
        security,
    ));
    languages.start().unwrap();
    let tasks = task_dispatcher(&a.resources).unwrap();
    let serve_resources = a.resources.clone();
    let serve_languages = languages.clone();
    let (stop, stop_rx) = tokio::sync::oneshot::channel::<()>();
    let served = tokio::spawn(async move {
        serve_installed_until(
            host_listener,
            app,
            &serve_resources,
            tasks,
            async move {
                let _ = stop_rx.await;
            },
            Duration::from_secs(3),
            Duration::from_secs(5),
            Some(&serve_languages),
        )
        .await
    });

    // An actual client subscription to the actual route stays open until
    // the run settles; it must observe the durable partial delta first.
    let connection = HttpConnection::new(&origin, &a.token).unwrap();
    let mut subscription = connection.subscribe_run(run_a, 0).await.unwrap();
    let mut replayed = Vec::new();
    let delta_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut saw_delta = false;
    while !saw_delta {
        assert!(
            tokio::time::Instant::now() < delta_deadline,
            "the open subscription never observed the held delta: {replayed:?}"
        );
        match tokio::time::timeout(Duration::from_secs(2), subscription.next()).await {
            Ok(Ok(Some(envelope))) => {
                saw_delta = matches!(
                    &envelope.event,
                    AgentEvent::AssistantDelta { text } if text.contains("partial held answer")
                );
                replayed.push(envelope.event);
            }
            Ok(Ok(None)) => {
                panic!("the subscription ended before the held delta: {replayed:?}")
            }
            Ok(Err(error)) => panic!("subscription failed: {error:?}"),
            Err(_) => {}
        }
    }

    // Injected shutdown boundary: close owned admission, stop/join the held
    // run, and only then let ingress drain.
    stop.send(()).unwrap();
    let report = tokio::time::timeout(Duration::from_secs(15), served)
        .await
        .expect("the injected shutdown did not return within its bound")
        .expect("serve task panicked")
        .expect("host serve/shutdown failed");
    assert!(report.admission_quiesced, "A's admission gate must quiesce");
    assert_eq!(
        report.executions_aborted, 0,
        "the admitted execution observed the gate and settled itself"
    );
    // The held body sits after the response headers, so the runtime
    // inference client observes its dropped receiver on its bounded close
    // poll and the provider task retires cooperatively; it must not need a
    // forced abort. The separate pre-header fixture keeps the forced-abort
    // proof. `completed` is deliberately not asserted: it is a delta
    // sampled after the stop request and can race the executor.
    assert_eq!(
        report.provider_tasks_aborted, 0,
        "the held provider observed the dropped receiver and retired cooperatively: {report:?}"
    );
    assert_eq!(report.effects_aborted, 0);
    assert!(
        !report.forced_stop,
        "cooperative retirement needs no forced abort: {report:?}"
    );
    assert_eq!(
        report.unjoined, 0,
        "every owned future was observed to end: {report:?}"
    );
    assert!(!report.lock_poisoned);
    assert!(
        report.clean(),
        "the cooperative owned stop is clean: {report:?}"
    );
    assert_eq!(a.resources.handles.lifecycle.outstanding(), 0);
    languages.shutdown(Duration::from_secs(2)).await.unwrap();

    // The subscription ends through the real route after terminal framing.
    let mut terminal = Vec::new();
    loop {
        match tokio::time::timeout(Duration::from_secs(10), subscription.next()).await {
            Ok(Ok(Some(envelope))) => terminal.push(envelope.event),
            Ok(Ok(None)) => break,
            Ok(Err(error)) => panic!("subscription failed after shutdown: {error:?}"),
            Err(_) => panic!("the subscription did not end after owned shutdown"),
        }
    }
    let terminal_markers = terminal
        .iter()
        .filter(|event| {
            matches!(
                event,
                AgentEvent::RunInterrupted { .. }
                    | AgentEvent::RunCancelled { .. }
                    | AgentEvent::RunFailed { .. }
            )
        })
        .count();
    assert_eq!(
        terminal_markers, 1,
        "exactly one terminal run event: {terminal:?}"
    );
    assert!(
        !terminal
            .iter()
            .any(|event| matches!(event, AgentEvent::RunCompleted)),
        "runtime shutdown must not fabricate completion"
    );
    assert_eq!(
        terminal
            .iter()
            .filter(|event| matches!(event, AgentEvent::Done))
            .count(),
        1,
        "exactly one terminal framing: {terminal:?}"
    );

    // The durable attempt is honestly interrupted and the held answer is
    // never persisted as a completed answer.
    assert_eq!(
        lifecycle::status(&a.resources.store.database, run_a)
            .await
            .unwrap(),
        Some(RunLifecycleState::Interrupted)
    );
    let inspection = service::inspect(&a.resources.store.database, run_a)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(inspection.chat_id, chat_a);
    let recorded = events::events_after(&a.resources.store.database, run_a, 0)
        .await
        .unwrap();
    assert!(recorded
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::RunInterrupted { .. })));
    assert!(!recorded
        .iter()
        .any(|(_, event)| matches!(event, AgentEvent::RunCompleted)));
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
    // The received partial answer stays inspectable, while the run itself is
    // recorded as interrupted (asserted above), never completed.
    assert_eq!(
        history
            .iter()
            .filter(|message| message.role == "assistant"
                && message.content.contains("partial held answer"))
            .count(),
        1,
        "the durable partial answer is kept once under the interrupted run"
    );

    // Provider and subscription cleanup are observed, not inferred; the
    // interrupted attempt never retries its provider.
    assert_eq!(
        a.server.calls.lock().unwrap().len(),
        1,
        "an interrupted attempt never retried the provider"
    );
    let held_deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while a.server.held_dropped.load(Ordering::SeqCst) == 0 {
        assert!(
            tokio::time::Instant::now() < held_deadline,
            "the held provider body was not released"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        a.resources.handles.running_runs.lock().unwrap().is_empty(),
        "the run registry released the interrupted attempt"
    );
    assert!(
        !a.run_owner(run_a).exists(),
        "the run-owner lock file is released"
    );
    assert!(
        a.resources.handles.lifecycle.try_admit().is_none(),
        "A stays closed"
    );

    // B, isolated on the same executor, is untouched and still completes a
    // normal admitted loopback run.
    assert!(
        !b.resources.handles.lifecycle.is_stopping(),
        "B was never signalled"
    );
    let admitted_b = start_run(&b, "STANDALONE_SHUTDOWN_B normal loopback work").await;
    let run_b = admitted_b.run_id.as_str();
    assert_eq!(
        wait_terminal(&b.resources.store.database, run_b).await,
        RunLifecycleState::Completed,
        "B completes its own admitted run after A stopped"
    );
    assert_eq!(b.server.calls.lock().unwrap().len(), 1);
    let b_owned = b
        .resources
        .shutdown_owned_work(Duration::from_secs(3))
        .await;
    assert!(b_owned.clean(), "B's own shutdown is clean: {b_owned:?}");

    a.close().await;
    b.close().await;
}
