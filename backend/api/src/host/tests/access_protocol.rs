//! Real generated admission routes, disposable storage/loopback provider only.
//! Isolated HOME prevents provider discovery from inspecting user state.
use super::*;
use kanto_contracts::{
    daemon::admission,
    runs::{access::AccessScope, AgentChatIntent, AgentRunMode, StartedAgentRun},
    tasks::{SubmitTask, TaskHandle},
};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

#[test]
fn access_protocol_registered_admission_in_owned_process() {
    crate::test_directory::run_in_child(
        "KANTO_ACCESS_PROTOCOL_FIXTURE",
        "host::tests::access_protocol::access_protocol_registered_admission_in_owned_process",
        &[],
        |root| {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(check(root))
        },
    );
}

fn intent(scope: AccessScope, mode: AgentRunMode) -> AgentChatIntent {
    serde_json::from_value(json!({"prompt":"Captured access is not inferred from this text","access_scope":scope,"mode":mode,
        "preferred_provider_id":"custom","preferred_model_id":"access-fixture","preferred_account_id":"access-account"})).unwrap()
}
fn task(request: AgentChatIntent, id: &str) -> SubmitTask {
    serde_json::from_value(json!({"operation_id":id,"request":request,"acceptance_criteria":["Preserve captured access"],
        "limits":{"model_attempts":1,"tool_calls":0,"parallel_workers":0,"elapsed_seconds":60}})).unwrap()
}
fn body(path: &str, intent: Value) -> Value {
    if path == admission::START_RUN {
        json!({"request":intent})
    } else {
        json!({"input":{"operation_id":"rejected-fixture","request":intent,"acceptance_criteria":["Exact captured evidence"],
        "limits":{"model_attempts":1,"tool_calls":0,"parallel_workers":0,"elapsed_seconds":60}}})
    }
}
async fn counts(store: &DurableStore) -> (i64, i64, i64) {
    let pool = store.database.sqlite_pool().unwrap();
    (
        sqlx::query_scalar("select count(*) from agent_runs")
            .fetch_one(pool)
            .await
            .unwrap(),
        sqlx::query_scalar("select count(*) from tasks")
            .fetch_one(pool)
            .await
            .unwrap(),
        sqlx::query_scalar("select count(*) from chats")
            .fetch_one(pool)
            .await
            .unwrap(),
    )
}

async fn check(root: &std::path::Path) {
    use axum::routing::post;
    use kanto_contracts::providers::accounts::ConnectProviderAccountRequest;
    let calls = Arc::new(Mutex::new(Vec::<Value>::new()));
    let recorded = calls.clone();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let provider = Router::new()
        .route("/models", get(|| async { axum::Json(json!({"data":[{"id":"access-fixture","limit":{"context":100000,"output":1000},"modalities":{"input":["text"],"output":["text"]},"reasoning":false}]})) }))
        .route("/chat/completions", post(move |axum::Json(value): axum::Json<Value>| {
            recorded.lock().unwrap().push(value);
            async { ([ ("content-type", "text/event-stream") ], "data: {\"choices\":[{\"delta\":{\"content\":\"fixture answer\"},\"finish_reason\":null}]}\n\ndata: {\"choices\":[{\"delta\":{},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n") }
        }));
    let peer = tokio::spawn(async move {
        axum::serve(listener, provider).await.unwrap();
    });
    // The isolated config root can hold the fallback vault, outside installation data.
    let data_dir = root.join("data");
    std::fs::create_dir(&data_dir).unwrap();
    let store = DurableStore::connect_at(
        &format!("sqlite://{}", data_dir.join("protocol.sqlite3").display()),
        &data_dir,
    )
    .await
    .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "Owner", "unused-fixture-hash", 1)
        .await
        .unwrap();
    let now = crate::auth::http::now().unwrap();
    let token = store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap()
        .token;
    let principal = store
        .identity()
        .authenticate(&token, now)
        .await
        .unwrap()
        .unwrap();
    let resources = RuntimeResources::from_store(store.clone(), &data_dir).unwrap();
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        token.clone(),
    )
    .await
    .unwrap();
    let mut saved = kanto_runtime::configuration::service::load(&store.database, &principal)
        .await
        .unwrap();
    saved.preferences.chat_budget = Some(kanto_contracts::configuration::OrdinaryChatBudget {
        model_attempts: 2,
        tool_calls: 0,
        elapsed_seconds: 120,
    });
    let before_saved = kanto_runtime::configuration::service::load(&store.database, &principal)
        .await
        .unwrap();
    let saved = kanto_runtime::configuration::service::save_verified(&resources, &caller, saved)
        .await
        .unwrap();
    let mut preserved = saved.clone();
    preserved.revision = before_saved.revision;
    preserved.preferences.chat_budget = before_saved.preferences.chat_budget;
    assert_eq!(preserved, before_saved);
    kanto_runtime::providers::accounts::service::connect_account(&store.database, &resources.credentials, "owner", &ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
        operation_id:"access-account-connect".into(), expected_revision:None,
        id:"access-account".into(), provider_id:"custom".into(), label:"Disposable access fixture".into(),
        credential:json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),"inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"}).to_string(),
    }, &caller).await.unwrap();
    let endpoint = "a".repeat(64);
    let invite = "invite_ACCESSAAAAAAAAAAAA";
    let device = "dev_ACCESSAAAAAAAAAAAAAA";
    store
        .machines()
        .create_pairing_invitation(
            &caller,
            invite,
            &kanto_runtime::machines::secret_hash(&[1; 32]),
            now + 60,
            now,
        )
        .await
        .unwrap();
    store
        .machines()
        .pair_device(
            invite,
            &[1; 32],
            &endpoint,
            device,
            "Access fixture device",
            &[2; 32],
            now,
        )
        .await
        .unwrap();
    let authority = store
        .machines()
        .authenticate_device_authority(&endpoint, device, &[2; 32], now)
        .await
        .unwrap();
    let app = router(
        headless_frontend(),
        resources.clone(),
        HttpState::new(&store, resources.data_dir.clone(), "https://kanto.test").unwrap(),
    );
    let before = counts(&store).await;
    for path in [admission::START_RUN, admission::SUBMIT_TASK] {
        let valid = body(
            path,
            serde_json::to_value(intent(AccessScope::ReadOnly, AgentRunMode::Build)).unwrap(),
        )
        .to_string();
        assert_eq!(
            app.clone()
                .oneshot(request(path, "POST", None, &valid))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
        // Wire decode rejects legacy omission, unknown spelling and explicit null
        // before ANY chat/run/task admission, even for an authenticated admin.
        for scope in [
            None,
            Some(Value::Null),
            Some(json!("auto")),
            Some(json!("unknown")),
        ] {
            let mut input =
                serde_json::to_value(intent(AccessScope::ReadOnly, AgentRunMode::Build)).unwrap();
            input.as_object_mut().unwrap().remove("access_scope");
            if let Some(scope) = scope {
                input["access_scope"] = scope;
            }
            let response = app
                .clone()
                .oneshot(request(
                    path,
                    "POST",
                    Some(&token),
                    &body(path, input).to_string(),
                ))
                .await
                .unwrap();
            assert!(
                response.status().is_client_error(),
                "explicit valid scope is required at {path}: {}",
                response.status()
            );
        }
        for malformed in ["{".to_owned(), "{}".to_owned(), "null".to_owned()] {
            let response = app
                .clone()
                .oneshot(request(path, "POST", Some(&token), &malformed))
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                StatusCode::BAD_REQUEST,
                "malformed admission JSON is caller error, not generated-handler 500"
            );
        }
        let mut forged = body(
            path,
            serde_json::to_value(intent(AccessScope::ReadOnly, AgentRunMode::Build)).unwrap(),
        );
        forged["principal"] = json!("owner");
        assert_eq!(
            app.clone()
                .oneshot(request(path, "POST", Some(&token), &forged.to_string()))
                .await
                .unwrap()
                .status(),
            StatusCode::BAD_REQUEST
        );
    }
    for path in [
        "/api/agent/run/start",
        "/api/tasks/submit",
        "/api/agent/run/start?legacy=1",
        "/api/tasks/submit?legacy=1",
        "/api/v2/not-registered",
        "/api/app/message/save",
    ] {
        assert_eq!(
            app.clone()
                .oneshot(request(
                    path,
                    "POST",
                    Some(&token),
                    &body(admission::START_RUN, json!({"prompt":"legacy"})).to_string()
                ))
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            app.clone()
                .oneshot(request(path, "POST", None, "{}"))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED,
            "unknown API must still pass the real authentication gate"
        );
    }
    assert_eq!(counts(&store).await, before);
    assert!(
        calls.lock().unwrap().is_empty(),
        "decode/auth/compatibility failures cannot infer"
    );

    // Every explicit scope works with either mode, without conflating ReadOnly
    // with Plan. The immutable backend snapshot is the authority under test.
    for mode in [AgentRunMode::Build, AgentRunMode::Plan] {
        for scope in [
            AccessScope::ReadOnly,
            AccessScope::WorkspaceWrite,
            AccessScope::FullAccess,
        ] {
            let input = intent(scope, mode);
            let mut call = request(
                admission::START_RUN,
                "POST",
                (mode == AgentRunMode::Build).then_some(token.as_str()),
                &json!({"request":input}).to_string(),
            );
            // HTTP bearer and trusted in-process composition both re-enter the
            // same generated admission route, with current principal checks.
            if mode == AgentRunMode::Plan {
                call.extensions_mut()
                    .insert(crate::auth::http::VerifiedDevice::from_device(
                        authority.clone(),
                    ));
            }
            let response = app.clone().oneshot(call).await.unwrap();
            let status = response.status();
            let bytes = to_bytes(response.into_body(), 4096).await.unwrap();
            assert_eq!(
                status,
                StatusCode::OK,
                "registered {mode:?}/{scope:?} admission: {}",
                String::from_utf8_lossy(&bytes)
            );
            let started: StartedAgentRun = serde_json::from_slice(&bytes).unwrap();
            let run = kanto_runtime::runs::service::load_authorized_execution(
                &store.database,
                &principal,
                &started.run_id,
            )
            .await
            .unwrap()
            .unwrap()
            .1;
            assert_eq!(run.access_scope(), Some(scope));
            assert_eq!(run.mode(), mode);
            assert_eq!(run.preferred_account_id(), Some("access-account"));
            assert_eq!(
                serde_json::to_value(&run).unwrap()["configuration"]["revision"],
                saved.revision
            );
            let limits: (i64, i64) = sqlx::query_as(
                "select model_limit,tool_limit from accepted_settings_chat_effect_budgets where run_id=$1 and principal_id='owner'"
            ).bind(&started.run_id).fetch_one(store.database.sqlite_pool().unwrap()).await.unwrap();
            assert_eq!(
                limits,
                (2, 0),
                "registered admission commits saved limits before effects"
            );
            let operation = format!("{}-{:?}", scope.as_str(), mode);
            let submitted = task(input.clone(), &operation);
            let before_task = counts(&store).await;
            let response = app
                .clone()
                .oneshot(request(
                    admission::SUBMIT_TASK,
                    "POST",
                    Some(&token),
                    &json!({"input":submitted}).to_string(),
                ))
                .await
                .unwrap();
            if mode == AgentRunMode::Plan {
                assert!(
                    !response.status().is_success(),
                    "tasks retain their explicit Build-only contract"
                );
                assert_eq!(counts(&store).await, before_task);
                continue;
            }
            assert_eq!(response.status(), StatusCode::OK);
            let handle: TaskHandle =
                serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap())
                    .unwrap();
            let run = kanto_runtime::runs::service::load_authorized_execution(
                &store.database,
                &principal,
                &handle.run_id,
            )
            .await
            .unwrap()
            .unwrap()
            .1;
            assert_eq!(run.access_scope(), Some(scope));
            assert_eq!(run.mode(), mode);
            assert_eq!(run.preferred_account_id(), Some("access-account"));
            let replay = app
                .clone()
                .oneshot(request(
                    admission::SUBMIT_TASK,
                    "POST",
                    Some(&token),
                    &json!({"input":submitted}).to_string(),
                ))
                .await
                .unwrap();
            assert_eq!(replay.status(), StatusCode::OK);
            let repeated: TaskHandle =
                serde_json::from_slice(&to_bytes(replay.into_body(), 4096).await.unwrap()).unwrap();
            assert_eq!(repeated, handle, "operation identity is preserved");
        }
    }
    assert_eq!(counts(&store).await.0 - before.0, 9);
    assert_eq!(counts(&store).await.1 - before.1, 3);
    #[cfg(feature = "iroh")]
    check_device_rpc(&store, app.clone(), &principal).await;

    // Stop/join any fixture run before changing live authorization or closing
    // the loopback peer. The peer never emits a tool call or physical effect.
    let report = resources
        .shutdown_owned_work(std::time::Duration::from_secs(5))
        .await;
    assert_eq!(report.unjoined, 0);

    let frozen = counts(&store).await;
    sqlx::query("update users set role='member' where id='owner'")
        .execute(store.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    for path in [admission::START_RUN, admission::SUBMIT_TASK] {
        assert_eq!(
            app.clone()
                .oneshot(request(path, "POST", Some(&token), "{}"))
                .await
                .unwrap()
                .status(),
            StatusCode::FORBIDDEN
        );
    }
    sqlx::query("update users set enabled=false where id='owner'")
        .execute(store.database.sqlite_pool().unwrap())
        .await
        .unwrap();
    for path in [admission::START_RUN, admission::SUBMIT_TASK] {
        assert_eq!(
            app.clone()
                .oneshot(request(path, "POST", Some(&token), "{}"))
                .await
                .unwrap()
                .status(),
            StatusCode::UNAUTHORIZED
        );
    }
    assert_eq!(counts(&store).await, frozen);
    peer.abort();
    let _ = peer.await;
}

#[cfg(feature = "iroh")]
async fn check_device_rpc(store: &DurableStore, app: Router, owner: &Principal) {
    use crate::{application_rpc::ApplicationRpc, machines::MachineIngress};
    use futures_util::StreamExt;
    use kanto_iroh_transport::{
        application::{ApplicationRequest, ApplicationService},
        ControlRequest, SecretKey, PROTOCOL_VERSION,
    };
    use std::sync::OnceLock;
    let now = crate::auth::http::now().unwrap();
    let (_pairing_root, pairing_caller) = crate::test_directory::pairing_caller(store).await;
    let endpoint = SecretKey::from_bytes(&[4; 32]).public();
    let id = "dev_AAAAAAAAAAAAAAAAAAAA";
    let invite = "invite_AAAAAAAAAAAAAAAAAAAA";
    store
        .machines()
        .create_pairing_invitation(
            &pairing_caller,
            invite,
            &kanto_runtime::machines::secret_hash(&[1; 32]),
            now + 60,
            now,
        )
        .await
        .unwrap();
    store
        .machines()
        .pair_device(
            invite,
            &[1; 32],
            &endpoint.to_string(),
            id,
            "Fixture",
            &[2; 32],
            now,
        )
        .await
        .unwrap();
    let start_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let app = app.layer(axum::middleware::from_fn({
        let start_requests = start_requests.clone();
        move |request: axum::extract::Request, next: axum::middleware::Next| {
            let start_requests = start_requests.clone();
            async move {
                if request.uri().path() == admission::START_RUN {
                    start_requests.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                next.run(request).await
            }
        }
    }));
    let rpc = ApplicationRpc::new(
        app,
        MachineIngress {
            service: store.machines().clone(),
            endpoint: Arc::new(OnceLock::new()),
        },
        "https://kanto.test",
    )
    .unwrap();
    let call = |path: &str, value: Value| ApplicationRequest {
        auth: ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: id.into(),
            device_secret: [2; 32],
        },
        method: "POST".into(),
        path: path.into(),
        content_type: "application/json".into(),
        body: value.to_string().into_bytes(),
    };
    let before = counts(store).await;
    for path in [admission::START_RUN, admission::SUBMIT_TASK] {
        // An invalid model pin reaches the registered v2 handler, but cannot
        // admit or start provider inference.
        let mut input =
            serde_json::to_value(intent(AccessScope::ReadOnly, AgentRunMode::Plan)).unwrap();
        input["preferred_model_id"] = json!(" ");
        assert_eq!(
            rpc.handle(endpoint, call(path, body(path, input)))
                .await
                .head
                .status,
            400
        );
        for scope in [None, Some(Value::Null), Some(json!("auto"))] {
            let mut input = json!({"prompt":"inspect"});
            if let Some(scope) = scope {
                input["access_scope"] = scope;
            }
            let status = rpc
                .handle(endpoint, call(path, body(path, input)))
                .await
                .head
                .status;
            assert!(
                (400..500).contains(&status),
                "device wire decode must reject {status}"
            );
        }
    }
    for path in [
        "/api/agent/run/start",
        "/api/tasks/submit",
        "/api/agent/run/start?legacy=1",
        "/api/tasks/submit?legacy=1",
        "/api/v2/not-registered",
    ] {
        assert_eq!(
            rpc.handle(endpoint, call(path, json!({})))
                .await
                .head
                .status,
            404
        );
    }
    let mut input =
        serde_json::to_value(intent(AccessScope::ReadOnly, AgentRunMode::Plan)).unwrap();
    input["preferred_model_id"] = json!(" ");
    let limit = kanto_contracts::daemon::MAX_APPLICATION_BODY;
    for (size, routed) in [(limit, 1), (limit + 1, 0)] {
        let start_count = start_requests.load(std::sync::atomic::Ordering::Relaxed);
        let mut padded = call(
            admission::START_RUN,
            body(admission::START_RUN, input.clone()),
        );
        padded.body.resize(size, b' ');
        assert_eq!(
            rpc.handle(endpoint, padded).await.head.status,
            if routed == 1 { 400 } else { 413 },
        );
        assert_eq!(
            start_requests.load(std::sync::atomic::Ordering::Relaxed),
            start_count + routed,
            "{size} bytes: {routed} request(s) should reach the router"
        );
    }
    assert_eq!(counts(store).await, before);
    for path in [admission::START_RUN, admission::SUBMIT_TASK] {
        let mode = if path == admission::START_RUN {
            AgentRunMode::Plan
        } else {
            AgentRunMode::Build
        };
        let input = intent(AccessScope::ReadOnly, mode);
        let body = if path == admission::START_RUN {
            json!({"request":input})
        } else {
            json!({"input":task(input, "device-fixture")})
        };
        let mut response = rpc.handle(endpoint, call(path, body)).await;
        assert_eq!(response.head.status, 200);
        let mut bytes = Vec::new();
        while let Some(chunk) = response.body.next().await {
            bytes.extend(chunk.unwrap());
        }
        let handle: Value = serde_json::from_slice(&bytes).unwrap();
        let run = kanto_runtime::runs::service::load_authorized_execution(
            &store.database,
            owner,
            handle["run_id"].as_str().unwrap(),
        )
        .await
        .unwrap()
        .unwrap()
        .1;
        assert_eq!(run.access_scope(), Some(AccessScope::ReadOnly));
        assert_eq!(run.mode(), mode);
    }
    let after_valid = counts(store).await;
    assert_eq!(after_valid.0 - before.0, 2);
    assert_eq!(after_valid.1 - before.1, 1);
    let wrong_endpoint = SecretKey::from_bytes(&[5; 32]).public();
    assert_eq!(
        rpc.handle(wrong_endpoint, call(admission::START_RUN, json!({})))
            .await
            .head
            .status,
        401
    );
    let mut forged = call(admission::SUBMIT_TASK, json!({}));
    forged.auth.device_id = format!("{id} ");
    assert_eq!(
        rpc.handle(endpoint, forged).await.head.status,
        401,
        "device principal parsing remains exact"
    );
    store
        .machines()
        .revoke_device(&pairing_caller, id)
        .await
        .unwrap();
    assert_eq!(
        rpc.handle(endpoint, call(admission::START_RUN, json!({})))
            .await
            .head
            .status,
        401
    );
    assert_eq!(counts(store).await, after_valid);
}

#[test]
fn access_protocol_route_literals_match_shared_client_constants() {
    for (source, path, legacy) in [
        (
            include_str!("../../agent_runtime.rs"),
            admission::START_RUN,
            "/api/agent/run/start",
        ),
        (
            include_str!("../../tasks.rs"),
            admission::SUBMIT_TASK,
            "/api/tasks/submit",
        ),
    ] {
        assert!(source.contains(&format!("#[post(\"{path}\", principal:")));
        assert!(!source.contains(&format!("#[post(\"{legacy}\"")));
    }
    assert_eq!(kanto_contracts::daemon::API_VERSION, 3);
}
