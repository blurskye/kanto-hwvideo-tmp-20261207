//! Effect-time revocation acceptance for a running non-task chat.
//!
//! A real provider loopback holds the first inference request. While it is
//! held, the stored principal or one of its task/project/bot grants is revoked.
//! Releasing the held response must not execute the tool call it returned: no
//! tool result or second provider request may follow, the attempt settles
//! failed through lifecycle, and the frozen snapshot stays byte-identical.
//!
//! `AgentEvent::ToolStarted` is the durable announcement of a proposed call:
//! the streaming parser emits it before the coordinator's dispatch gate, so a
//! denied run may still record the announcement it received. Physical
//! execution is therefore asserted at the effect boundary instead: the
//! authorized control really writes the marker file and commits one successful
//! `ToolResult`, while every revoked run leaves the file absent and commits no
//! `ToolResult` at all.
use super::super::AdmittedRunRequest;
use dioxus::server::axum::{
    self,
    extract::State,
    routing::{get, post},
    Json, Router,
};
use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
use kanto_contracts::runs::{AgentEvent, RunLifecycleState};
use kanto_runtime::runs::{coordinator, coordinator::RunContext, events, lifecycle};
use kanto_runtime::storage::db::queries::runs as repository;
use kanto_runtime::storage::installed::DurableStore;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// The authorized control and every revoked case propose the same physical
/// write; only an actually dispatched call may create the marker file.
const MARKER_FILE: &str = "effect-proof.txt";
const MARKER_CONTENT: &str = "authorized effect marker\n";

/// Owned loopback provider. `hold_next` makes exactly one inference request
/// block until the test releases it, so revocation can happen mid-flight.
#[derive(Default)]
struct Loopback {
    calls: std::sync::Mutex<Vec<Value>>,
    hold_next: AtomicBool,
    arrived: tokio::sync::Notify,
    release: tokio::sync::Notify,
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
    if super::is_title_request(&body) {
        return (
            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
            super::title_stream(),
        );
    }
    server.calls.lock().unwrap().push(body.clone());
    if server.hold_next.swap(false, Ordering::SeqCst) {
        server.arrived.notify_one();
        server.release.notified().await;
    }
    // A durable tool result in this request proves the previous proposal was
    // actually executed; answer it instead of proposing the same write again.
    if body["messages"]
        .as_array()
        .is_some_and(|messages| messages.iter().any(|message| message["role"] == "tool"))
    {
        let answer = json!({"choices":[{"index":0,"delta":{"content":"Effect written and verified."},"finish_reason":null}]});
        let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}]});
        return (
            [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
            format!("data: {answer}\n\ndata: {finish}\n\ndata: [DONE]\n\n"),
        );
    }
    // A write into the run's authorized project, so a denied run must neither
    // create the marker file nor reach a second provider turn.
    let arguments = json!({"patch": format!("*** Begin Patch\n*** Add File: {MARKER_FILE}\n+{}*** End Patch", MARKER_CONTENT)}).to_string();
    let first = json!({"choices":[{"index":0,"delta":{"content":"","tool_calls":[{"index":0,"id":"call-1","type":"function","function":{"name":"file_patch","arguments":arguments}}]},"finish_reason":null}]});
    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
    (
        [(axum::http::header::CONTENT_TYPE, "text/event-stream")],
        format!("data: {first}\n\ndata: {finish}\n\ndata: [DONE]\n\n"),
    )
}

/// Execute a fixture-owned literal statement. SQLx 0.9 only accepts `&'static str`
/// here; every varying value is bound instead of interpolated.
async fn mutate(database: &kanto_runtime::storage::db::Database, sql: &'static str) {
    let pool = database
        .sqlite_pool()
        .expect("fixture database uses SQLite");
    sqlx::query(sql).execute(pool).await.unwrap();
}

/// Execute a fixture-owned statement with one bound text value.
async fn mutate_text(
    database: &kanto_runtime::storage::db::Database,
    sql: &'static str,
    value: &str,
) {
    let pool = database
        .sqlite_pool()
        .expect("fixture database uses SQLite");
    sqlx::query(sql).bind(value).execute(pool).await.unwrap();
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

async fn check(root: &std::path::Path) {
    let data_dir = root.join("data");
    std::fs::create_dir(&data_dir).unwrap();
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

    let store = DurableStore::connect_at(
        &format!("sqlite://{}", data_dir.join("fixture.sqlite3").display()),
        &data_dir,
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
    // A second enabled principal owns nothing by default; moving a grant to it
    // must deny the stored principal without disabling any actor.
    mutate(&store.database, "insert into users (id,username,role,enabled,created_at,updated_at) values ('intruder','intruder','admin',true,1,1)").await;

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

    // Keep all attempts on the same store and provider-operation guard.
    let resources =
        kanto_runtime::resources::RuntimeResources::from_store(store.clone(), &data_dir).unwrap();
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
            operation_id: "effect-authority-connect".into(),
            expected_revision: None,
            id: "fixture-account".into(),
            provider_id: "custom".into(),
            label: "Effect authority fixture".into(),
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
        Some("fixture-model"),
        Some("fixture-account"),
    )
    .await
    .unwrap()[0]
        .catalog_revision;
    kanto_runtime::storage::db::migrations::bots::migrate(&store.database)
        .await
        .unwrap();

    let request_value = |chat: i64, project: Option<&str>, bot: Option<&str>| -> Value {
        json!({
            "chat_id": chat,
            "prompt": "EFFECT_AUTHORITY_FIXTURE write and verify the effect marker",
            "instructions": "Frozen effect-authority fixture rules.",
            "execution_principal": "owner",
            "access_scope": "full_access",
            "preferred_provider_id": "custom",
            "preferred_model_id": "fixture-model",
            "preferred_account_id": "fixture-account",
            "catalog_revision": revision,
            "workspace_id": project,
            "bot_id": bot,
            "configuration": configuration,
        })
    };

    // Authorized positive control: the exact proposal every revoked case uses,
    // with no revocation. It must really write the marker and commit one
    // successful ToolResult; otherwise "no file" below would be no evidence.
    {
        let run_id = "effect-authority-authorized";
        let chat = store.create_chat("Effect authority control").await.unwrap();
        let request: AdmittedRunRequest =
            serde_json::from_value(request_value(chat, Some(grant.as_str()), None)).unwrap();
        let request = super::saved_budget::queue(&context, run_id, chat, &request).await;
        let snapshot = serde_json::to_string(&request).unwrap();
        assert_eq!(
            repository::agent_run_execution(&store.database, run_id)
                .await
                .unwrap()
                .unwrap()
                .1,
            snapshot
        );
        let baseline = server.calls.lock().unwrap().len();
        server.hold_next.store(true, Ordering::SeqCst);
        coordinator::ensure_run_started(&context, &run_id)
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(20), server.arrived.notified())
            .await
            .expect("the authorized control proposal was not held at the effect boundary");
        assert_eq!(
            server.calls.lock().unwrap().len(),
            baseline + 1,
            "only the held control request reaches the provider before release"
        );
        server.release.notify_one();
        wait_terminal(&store.database, &run_id).await;

        assert_eq!(
            lifecycle::status(&store.database, &run_id).await.unwrap(),
            Some(RunLifecycleState::Completed),
            "the authorized control must settle completed"
        );
        let recorded = events::events_after(&store.database, &run_id, 0)
            .await
            .unwrap();
        assert!(
            recorded.iter().any(|(_, event)| matches!(event, AgentEvent::ToolStarted { call_id, .. } if call_id == "call-1")),
            "the streamed proposal is announced before dispatch"
        );
        let outcomes: Vec<bool> = recorded
            .iter()
            .filter_map(|(_, event)| match event {
                AgentEvent::ToolResult {
                    call_id, name, ok, ..
                } if call_id == "call-1" && name == "file_patch" => Some(*ok),
                _ => None,
            })
            .collect();
        assert_eq!(
            outcomes,
            [true],
            "the authorized control must commit exactly one successful write result"
        );
        assert_eq!(
            std::fs::read_to_string(project_path.join(MARKER_FILE)).unwrap(),
            MARKER_CONTENT,
            "the authorized control must physically write the marker file"
        );
        assert_eq!(
            server.calls.lock().unwrap().len(),
            baseline + 2,
            "the executed tool requires a follow-up provider turn"
        );
        std::fs::remove_file(project_path.join(MARKER_FILE)).unwrap();
    }

    // Each case: queued run admitted for an enabled owner, first provider call
    // held, one grant revoked, response released. The denied effect must settle
    // failed with zero further requests, zero tool results and no marker file.
    #[derive(Clone, Copy)]
    enum Case {
        TaskGrant,
        ProjectGrant,
        BotGrant,
        RoleDemotion,
        PrincipalDisabled,
    }
    let cases = [
        (Case::TaskGrant, "task authority"),
        (Case::ProjectGrant, "project authority"),
        (Case::BotGrant, "bot authority"),
        (Case::RoleDemotion, "revoked before execution"),
        (Case::PrincipalDisabled, "revoked before execution"),
    ];
    for (index, (case, expected)) in cases.into_iter().enumerate() {
        // This is independent work after a preceding scenario's actual grant
        // revocation. Issue a new session explicitly on the SAME resources;
        // never replace a caller or admitted context within a scenario.
        let session = store
            .identity()
            .issue_session(
                "owner",
                kanto_runtime::storage::unix_timestamp().unwrap() as i64,
            )
            .await
            .unwrap();
        let current_caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            session.token,
        )
        .await
        .unwrap();
        let context = resources
            .run_context()
            .with_authenticated_admission(current_caller.clone());
        let label = format!("effect-authority-{index}");
        let chat = store.create_chat("Effect authority fixture").await.unwrap();
        let bot = match case {
            Case::BotGrant => Some(
                kanto_runtime::bots::create(
                    &store.database,
                    &owner,
                    &kanto_contracts::bots::NewBot {
                        id: None,
                        memory: None,
                        secrets: Vec::new(),

                        name: "effect fixture bot".into(),
                        icon: String::new(),
                        avatar_seed: String::new(),
                        instructions: String::new(),
                        agent_id: kanto_contracts::configuration::SISYPHUS_AGENT_ID.into(),
                        model_selection: None,
                        provider: String::new(),
                        model: String::new(),
                        thinking_variant: String::new(),
                        engine: Default::default(),
                        projects: kanto_contracts::bots::BotProjects {
                            any_project: true,
                            ..Default::default()
                        },
                        ask_first: vec![kanto_contracts::bots::BotScope::Commands],
                        tag: None,
                        browser: false,
                    },
                )
                .await
                .unwrap()
                .id,
            ),
            _ => None,
        };
        if let Some(bot) = &bot {
            // This newly created disposable conversation is the Bot's own
            // thread BEFORE admission. Starting a run never rebinds a thread.
            kanto_runtime::bots::set_chat_bot(&store.database, &owner, chat, bot)
                .await
                .unwrap();
        }
        // Every case owns the real authorized project, so the same proposal
        // would physically write if the dispatch gate failed to deny it.
        let request_value = request_value(chat, Some(grant.as_str()), bot.as_deref());
        let request: AdmittedRunRequest = serde_json::from_value(request_value).unwrap();
        let run_id = if matches!(case, Case::TaskGrant) {
            // Real task acceptance owns this ledger; never attach a second
            // task budget to an ordinary-chat root after acceptance.
            let input = kanto_contracts::tasks::SubmitTask {
                operation_id: label.clone(),
                acceptance_criteria: vec!["Verify the admitted effect marker.".into()],
                limits: kanto_contracts::tasks::TaskLimits {
                    model_attempts: 3,
                    tool_calls: 2,
                    parallel_workers: 1,
                    elapsed_seconds: 120,
                },
                request: kanto_contracts::runs::AgentChatIntent {
                    codemode: None,
                    chat_id: 0,
                    prompt: request.prompt().into(),
                    project_directory_id: Some(grant.clone()),
                    access_scope: kanto_contracts::runs::access::AccessScope::FullAccess,
                    preferred_provider_id: Some("custom".into()),
                    preferred_model_id: Some("fixture-model".into()),
                    preferred_account_id: Some("fixture-account".into()),
                    model_selection: None,
                    mode: kanto_contracts::runs::AgentRunMode::Build,
                    agent_id: None,
                    bot_id: None,
                    thinking_variant: None,
                    speed_variant: None,
                    attachment_ids: vec![],
                    worktree: None,
                },
            };
            kanto_runtime::runs::admission::admit_task(&context, &owner, &input)
                .await
                .unwrap()
                .run_id
        } else {
            super::saved_budget::queue(&context, &label, chat, &request).await;
            label
        };
        let snapshot = repository::agent_run_execution(&store.database, &run_id)
            .await
            .unwrap()
            .unwrap()
            .1;

        let baseline = server.calls.lock().unwrap().len();
        server.hold_next.store(true, Ordering::SeqCst);
        coordinator::ensure_run_started(&context, &run_id)
            .await
            .unwrap();
        if tokio::time::timeout(Duration::from_secs(20), server.arrived.notified())
            .await
            .is_err()
        {
            let recorded = events::events_after(&store.database, &run_id, 0)
                .await
                .unwrap();
            panic!("{run_id}: the first provider request was not held at the effect boundary: {recorded:?}");
        }
        assert_eq!(
            server.calls.lock().unwrap().len(),
            baseline + 1,
            "exactly the held request reaches the provider before revocation"
        );

        match case {
            Case::TaskGrant => {
                mutate_text(
                    &store.database,
                    "update task_executions set principal_id='intruder' where run_id=$1",
                    &run_id,
                )
                .await;
            }
            Case::ProjectGrant => {
                mutate_text(
                    &store.database,
                    "update workspaces set principal_id='intruder' where id=$1",
                    &grant,
                )
                .await;
            }
            Case::BotGrant => {
                mutate_text(
                    &store.database,
                    "update bots set principal_id='intruder' where id=$1",
                    bot.as_deref().unwrap(),
                )
                .await;
            }
            Case::RoleDemotion => {
                mutate(
                    &store.database,
                    "update users set role='user' where id='owner'",
                )
                .await;
            }
            Case::PrincipalDisabled => {
                mutate(
                    &store.database,
                    "update users set enabled=false where id='owner'",
                )
                .await;
            }
        }

        server.release.notify_one();
        wait_terminal(&store.database, &run_id).await;

        assert_eq!(
            server.calls.lock().unwrap().len(),
            baseline + 1,
            "a revoked run must not send another provider request"
        );
        let recorded = events::events_after(&store.database, &run_id, 0)
            .await
            .unwrap();
        // The streaming parser records this announcement before the dispatch
        // gate; it is proposal intent, not proof of execution.
        let announced = recorded
            .iter()
            .filter(|(_, event)| matches!(event, AgentEvent::ToolStarted { call_id, .. } if call_id == "call-1"))
            .count();
        assert_eq!(
            announced, 1,
            "the streamed proposal is announced once; the denied dispatch adds none"
        );
        let results = recorded
            .iter()
            .filter(|(_, event)| matches!(event, AgentEvent::ToolResult { call_id, outcome, .. }
                if call_id == "call-1" && *outcome != Some(kanto_contracts::runs::ToolOutcome::Unknown)))
            .count();
        assert_eq!(
            results, 0,
            "a denied run must not commit any executed tool result"
        );
        assert!(
            !project_path.join(MARKER_FILE).exists(),
            "a denied run must not physically write the marker file"
        );
        if let Some(bot) = &bot {
            let copy = kanto_runtime::bots::grants::verified_copy(&store.database, bot, &grant)
                .await
                .unwrap()
                .expect("bot startup must have provisioned its project before the first request");
            assert!(
                !copy.join(MARKER_FILE).exists(),
                "a denied bot must not write to its copy"
            );
        }
        assert_eq!(
            lifecycle::status(&store.database, &run_id).await.unwrap(),
            Some(RunLifecycleState::Failed),
            "denied work settles failed through lifecycle"
        );
        let message = recorded.iter().find_map(|(_, event)| match event {
            AgentEvent::RunFailed { message, .. } => Some(message.clone()),
            _ => None,
        });
        assert!(
            message
                .as_deref()
                .is_some_and(|message| message.contains(expected)),
            "denial must name the revoked grant: {message:?}"
        );
        let stored = repository::agent_run_execution(&store.database, &run_id)
            .await
            .unwrap()
            .unwrap()
            .1;
        assert_eq!(
            stored, snapshot,
            "the frozen snapshot must never be rewritten"
        );

        match case {
            Case::ProjectGrant => {
                mutate_text(
                    &store.database,
                    "update workspaces set principal_id='owner' where id=$1",
                    &grant,
                )
                .await;
            }
            Case::RoleDemotion => {
                mutate(
                    &store.database,
                    "update users set role='admin' where id='owner'",
                )
                .await;
            }
            Case::PrincipalDisabled => {
                mutate(
                    &store.database,
                    "update users set enabled=true where id='owner'",
                )
                .await;
            }
            _ => {}
        }
    }

    provider.abort();
    let _ = provider.await;
}

#[test]
fn effect_time_revocation_denies_next_provider_and_tool_effect() {
    crate::test_directory::run_in_child(
        "KANTO_EFFECT_AUTHORITY_FIXTURE",
        "agent_runtime::delegation_tests::effect_authority::effect_time_revocation_denies_next_provider_and_tool_effect",
        &[],
        |root| {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(check(root));
        },
    );
}
