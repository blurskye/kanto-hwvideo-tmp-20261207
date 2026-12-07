//! Genuine configuration ingress and original-caller custody.
//! No inference, synthetic role, unchecked publication or alternative store.
use crate::{
    configuration::{save_configuration, Configuration},
    test_directory::TestDirectory,
};
use dioxus::server::axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    middleware::{self, Next},
    response::Response,
    Router,
};
use kanto_runtime::{
    identity::caller::AuthenticatedCaller, resources::RuntimeResources,
    storage::installed::DurableStore,
};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    time::Duration,
};
use tower::ServiceExt;

struct Fixture {
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    token: String,
    security: crate::auth::http::HttpState,
    _root: TestDirectory,
}
impl Fixture {
    async fn new() -> Self {
        let root = TestDirectory::new("kanto-settings-ingress");
        let store = DurableStore::connect_at(
            &format!("sqlite://{}", root.join("fixture.sqlite3").display()),
            &root,
        )
        .await
        .unwrap();
        let hash = store
            .identity()
            .hash_password("disposable configuration ingress password")
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "Owner", &hash, now())
            .await
            .unwrap();
        let resources = RuntimeResources::from_store(store.clone(), &root).unwrap();
        let token = store
            .identity()
            .issue_session("owner", now())
            .await
            .unwrap()
            .token;
        let caller = AuthenticatedCaller::from_session(resources.clone(), token.clone())
            .await
            .unwrap();
        let security =
            crate::auth::http::HttpState::new(&store, root.to_path_buf(), "https://kanto.test")
                .unwrap();
        Self {
            resources,
            caller,
            token,
            security,
            _root: root,
        }
    }
    fn app(&self) -> Router {
        crate::host::router(
            crate::host::headless_frontend(),
            self.resources.clone(),
            self.security.clone(),
        )
    }
    async fn value(&self) -> Configuration {
        kanto_runtime::configuration::service::current(&self.resources.store.database)
            .await
            .unwrap()
    }
    async fn row(&self) -> (i64, String) {
        kanto_runtime::storage::db::queries::configuration::load(&self.resources.store.database)
            .await
            .unwrap()
    }
    async fn memory(&self) -> kanto_contracts::memory::MemorySettingsSnapshot {
        kanto_runtime::memory::service::MemoryService::for_principal(
            &self.resources.store.database,
            &self.resources.data_dir,
            &self.resources.credential_store,
            self.caller.principal(),
            None,
        )
        .await
        .unwrap()
        .settings_snapshot()
        .await
        .unwrap()
    }
    fn request(&self, value: &Configuration, cookie: bool, token: &str) -> Request<Body> {
        let mut request = Request::builder()
            .method("POST")
            .uri("/api/app/configuration/save")
            .header("host", "kanto.test")
            .header("content-type", "application/json");
        if cookie {
            request = request
                .header("origin", "https://kanto.test")
                .header(
                    "cookie",
                    format!("{}={token}", crate::auth::http::SESSION_COOKIE),
                )
                .header("x-kanto-runtime", &self.security.runtime_id)
                .header("x-kanto-principal", self.caller.principal().user_id())
                .header(
                    "x-kanto-session",
                    kanto_runtime::identity::session_binding(token),
                );
        } else {
            request = request.header("authorization", format!("Bearer {token}"));
        }
        request
            .body(Body::from(json!({"configuration":value}).to_string()))
            .unwrap()
    }
    async fn close(self) {
        let report = self
            .resources
            .shutdown_owned_work(Duration::from_secs(3))
            .await;
        assert!(report.clean());
    }
}
#[tokio::test]
async fn agent_tools_round_trip_through_configuration_http() {
    let f = Fixture::new().await;
    let app = f.app();
    let mut value = f.value().await;
    for tools in [
        Some(vec!["file_read".to_owned(), "subagent_list".to_owned()]),
        Some(Vec::new()),
        None,
    ] {
        value.agents[0].tools = tools.clone();
        value = decoded(
            app.clone()
                .oneshot(f.request(&value, false, &f.token))
                .await
                .unwrap(),
        )
        .await;
        let request = Request::builder()
            .method("POST")
            .uri("/api/app/configuration/load")
            .header("host", "kanto.test")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {}", f.token))
            .body(Body::from("{}"))
            .unwrap();
        let loaded = decoded(app.clone().oneshot(request).await.unwrap()).await;
        assert_eq!(loaded.agents[0].tools, tools);
        assert_eq!(loaded, value);
    }
    f.close().await;
}

fn now() -> i64 {
    kanto_runtime::storage::unix_timestamp().unwrap() as i64
}
async fn decoded(response: Response) -> Configuration {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap()
}
async fn injected<T>(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    include_caller: bool,
    future: impl std::future::Future<Output = T>,
) -> T {
    let (mut parts, ()) = dioxus::fullstack::http::Request::builder()
        .body(())
        .unwrap()
        .into_parts();
    parts.extensions.insert(resources.clone());
    parts.extensions.insert(caller.principal().clone());
    if include_caller {
        parts.extensions.insert(caller.clone());
    }
    dioxus::fullstack::FullstackContext::new(parts)
        .scope(future)
        .await
}

#[tokio::test]
async fn registered_cookie_and_bearer_save_preserve_exact_text_disabled_roles_pins_memory_and_none_budget(
) {
    let f = Fixture::new().await;
    let memory = f.memory().await;
    assert!(!memory.settings.layers.agent);
    let initial = f.value().await;
    assert!(initial.preferences.chat_budget.is_none());
    let mut proposal = initial.clone();
    proposal.set_primary_agent_prompt_text("  日本 e\u{301}\r\n\r\nlast\n".into());
    proposal.preferences.subagents_enabled = false;
    let agent = &mut proposal.agents[0];
    agent.is_main_agent = false;
    agent.is_subagent = false;
    agent.description = "  Description for this disabled role  ".into();
    agent.prompt = " disabled role 雪\r\n\n".into();
    agent.provider = "unavailable-direct-provider".into();
    agent.model = "exact/model-雪".into();
    proposal.default_runtime = Some(
        kanto_contracts::conversations::sessions::DefaultRuntimeSelection {
            agent_id: agent.id.clone(),
            provider_id: agent.provider.clone(),
            model_id: agent.model.clone(),
            thinking_variant: kanto_contracts::providers::ThinkingVariant::Default,
            model_selection: None,
        },
    );
    let retained = proposal.clone();
    let app = f.app();
    // The ordinary wire document is unchanged; caller proof is not a JSON field.
    let saved = decoded(
        app.clone()
            .oneshot(f.request(&proposal, true, &f.token))
            .await
            .unwrap(),
    )
    .await;
    proposal.revision += 1;
    assert_eq!(saved, proposal);
    assert_eq!(
        saved.primary_agent_prompt_text().as_bytes(),
        retained.primary_agent_prompt_text().as_bytes()
    );
    assert_eq!(
        saved.agents[0].prompt.as_bytes(),
        retained.agents[0].prompt.as_bytes()
    );
    let row = f.row().await;
    assert_eq!(
        app.clone()
            .oneshot(f.request(&initial, false, &f.token))
            .await
            .unwrap()
            .status(),
        StatusCode::CONFLICT
    );
    assert_eq!(f.row().await, row);
    let mut invalid = saved.clone();
    invalid.preferences.chat_budget = Some(kanto_contracts::configuration::OrdinaryChatBudget {
        model_attempts: 0,
        tool_calls: 1,
        elapsed_seconds: 60,
    });
    assert_eq!(
        app.clone()
            .oneshot(f.request(&invalid, false, &f.token))
            .await
            .unwrap()
            .status(),
        StatusCode::BAD_REQUEST
    );
    assert_eq!(f.row().await, row);
    // An unrelated edit submits the full snapshot, including its current label.
    let mut unrelated = saved.clone();
    unrelated.preferences.display_name = "Other profile label".into();
    let updated = decoded(
        app.oneshot(f.request(&unrelated, false, &f.token))
            .await
            .unwrap(),
    )
    .await;
    unrelated.revision += 1;
    assert_eq!(updated, unrelated);
    assert!(updated.preferences.chat_budget.is_none());
    assert_eq!(f.memory().await, memory);
    f.close().await;
}

#[tokio::test]
async fn registered_cookie_configuration_rejects_runtime_and_session_a_b_a_before_cas() {
    let f = Fixture::new().await;
    let mut value = f.value().await;
    value.set_primary_agent_prompt_text(" original cookie publication 雪\r\n".into());
    let saved = decoded(
        f.app()
            .oneshot(f.request(&value, true, &f.token))
            .await
            .unwrap(),
    )
    .await;
    value.revision += 1;
    assert_eq!(saved, value);
    let row = f.row().await;
    let b = f
        .resources
        .store
        .identity()
        .issue_session("owner", now())
        .await
        .unwrap();
    let returned_a = f
        .resources
        .store
        .identity()
        .issue_session("owner", now())
        .await
        .unwrap();
    let original_binding = kanto_runtime::identity::session_binding(&f.token);
    for token in [&b.token, &returned_a.token] {
        let mut request = f.request(&saved, true, token);
        request
            .headers_mut()
            .insert("x-kanto-session", original_binding.parse().unwrap());
        assert_eq!(
            f.app().oneshot(request).await.unwrap().status(),
            StatusCode::PRECONDITION_FAILED
        );
        assert_eq!(
            f.row().await,
            row,
            "equal principal/revision after A-B-A cannot publish a stale captured save"
        );
    }
    let mut request = f.request(&saved, true, &f.token);
    request
        .headers_mut()
        .insert("x-kanto-runtime", "0".repeat(32).parse().unwrap());
    assert_eq!(
        f.app().oneshot(request).await.unwrap().status(),
        StatusCode::PRECONDITION_FAILED
    );
    assert_eq!(f.row().await, row);
    f.close().await;
}

#[tokio::test]
async fn injected_original_caller_is_required_and_bare_principal_or_inherited_router_proof_cannot_write(
) {
    let f = Fixture::new().await;
    let initial = f.value().await;
    let row = f.row().await;
    assert!(injected(
        &f.resources,
        &f.caller,
        false,
        save_configuration(initial.clone())
    )
    .await
    .is_err());
    assert_eq!(f.row().await, row);
    let saved = injected(
        &f.resources,
        &f.caller,
        true,
        save_configuration(initial.clone()),
    )
    .await
    .unwrap();
    assert_eq!(saved.revision, initial.revision + 1);
    let mut request = f.request(&saved, false, "invalid-session");
    request
        .extensions_mut()
        .insert(f.caller.principal().clone());
    request.extensions_mut().insert(f.caller.clone());
    assert_eq!(
        f.app().oneshot(request).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    assert_eq!(f.value().await, saved);
    // Equal principal IDs do not transplant a caller to another installed owner.
    let other = Fixture::new().await;
    let other_row = other.row().await;
    assert!(injected(
        &other.resources,
        &f.caller,
        true,
        save_configuration(saved.clone())
    )
    .await
    .is_err());
    assert_eq!(other.row().await, other_row);
    assert_eq!(f.value().await, saved);
    other.close().await;
    f.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn captured_cookie_save_rechecks_original_session_under_writer_contention_and_new_login_cannot_revive_it(
) {
    let f = Fixture::new().await;
    let original = f.row().await;
    let mut retained = f.value().await;
    retained.set_primary_agent_prompt_text(" retained draft 日本\r\n\n".into());
    let payload = retained.clone();
    let (captured, reached) = tokio::sync::oneshot::channel::<AuthenticatedCaller>();
    let captured = Arc::new(Mutex::new(Some(captured)));
    // Observation only, inside the real auth gate. No proof is manufactured,
    // replaced or granted. The actual registered save still performs the write.
    let mut frontend = crate::host::headless_frontend();
    frontend.application = frontend.application.layer(middleware::from_fn(
        move |request: dioxus::server::axum::extract::Request, next: Next| {
            let captured = captured.clone();
            async move {
                let caller = request.extensions().get::<AuthenticatedCaller>().unwrap();
                if let Some(sender) = captured.lock().unwrap().take() {
                    let _ = sender.send(caller.clone());
                }
                next.run(request).await
            }
        },
    ));
    let app = crate::host::router(frontend, f.resources.clone(), f.security.clone());
    // Low-level identity fixture uses the canonical schema's original SQLite
    // writer, not a second runtime, hook or policy callback.
    let mut writer = f
        .resources
        .store
        .database
        .sqlite_pool()
        .unwrap()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .unwrap();
    let request = f.request(&payload, true, &f.token);
    let pending = tokio::spawn(async move { app.oneshot(request).await.unwrap() });
    let original_caller = tokio::time::timeout(Duration::from_secs(10), reached)
        .await
        .unwrap()
        .unwrap();
    assert!(original_caller.runtime_matches(&f.resources));
    assert_eq!(original_caller.principal(), f.caller.principal());
    assert!(!pending.is_finished());
    sqlx::query("delete from auth_sessions where token_hash=$1")
        .bind(kanto_runtime::identity::token_hash(&f.token))
        .execute(&mut *writer)
        .await
        .unwrap();
    writer.commit().await.unwrap();
    let fresh_session = f
        .resources
        .store
        .identity()
        .issue_session("owner", now())
        .await
        .unwrap();
    let fresh = AuthenticatedCaller::from_session(f.resources.clone(), fresh_session.token.clone())
        .await
        .unwrap();
    assert_eq!(fresh.principal(), original_caller.principal());
    let response = tokio::time::timeout(Duration::from_secs(10), pending)
        .await
        .unwrap()
        .unwrap();
    assert!(!response.status().is_success());
    assert_eq!(f.row().await, original);
    assert!(original_caller.verify().await.is_err());
    assert!(injected(
        &f.resources,
        &original_caller,
        true,
        save_configuration(retained.clone())
    )
    .await
    .is_err());
    assert_eq!(
        f.app()
            .oneshot(f.request(&retained, true, &f.token))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    let saved = decoded(
        f.app()
            .oneshot(f.request(&retained, true, &fresh_session.token))
            .await
            .unwrap(),
    )
    .await;
    retained.revision += 1;
    assert_eq!(saved, retained);
    assert!(original_caller.verify().await.is_err());
    f.close().await;
}

#[cfg(feature = "iroh")]
#[tokio::test]
async fn paired_configuration_route_uses_actual_device_authority_and_original_epoch_never_survives_aba(
) {
    use futures_util::StreamExt;
    use kanto_iroh_transport::{
        application::{ApplicationRequest, ApplicationService},
        ControlRequest, SecretKey, PROTOCOL_VERSION,
    };
    let f = Fixture::new().await;
    let endpoint = SecretKey::from_bytes(&[4; 32]).public();
    let invite = "invite_CONFIGAAAAAAAAAAAA";
    let device = "dev_CONFIGAAAAAAAAAAAAAA";
    let machines = f.resources.store.machines();
    machines
        .create_pairing_invitation(
            &f.caller,
            invite,
            &kanto_runtime::machines::secret_hash(&[1; 32]),
            now() + 60,
            now(),
        )
        .await
        .unwrap();
    machines
        .pair_device(
            invite,
            &[1; 32],
            &endpoint.to_string(),
            device,
            "Config fixture",
            &[2; 32],
            now(),
        )
        .await
        .unwrap();
    let authority = machines
        .authenticate_device_authority(&endpoint.to_string(), device, &[2; 32], now())
        .await
        .unwrap();
    let paired_caller = AuthenticatedCaller::from_device(f.resources.clone(), authority)
        .await
        .unwrap();
    let rpc = crate::application_rpc::ApplicationRpc::new(
        f.app(),
        crate::machines::MachineIngress {
            service: machines.clone(),
            endpoint: Arc::new(std::sync::OnceLock::new()),
        },
        "https://kanto.test",
    )
    .unwrap();
    let call = |value: &Configuration| ApplicationRequest {
        auth: ControlRequest {
            protocol_version: PROTOCOL_VERSION,
            device_id: device.into(),
            device_secret: [2; 32],
        },
        method: "POST".into(),
        path: "/api/app/configuration/save".into(),
        content_type: "application/json".into(),
        body: json!({"configuration":value}).to_string().into_bytes(),
    };
    let mut proposal = f.value().await;
    proposal.agents[0].description = "Helper description saved by a paired device".into();
    proposal.set_primary_agent_prompt_text(" paired 日本\r\n\n".into());
    let mut response = rpc.handle(endpoint, call(&proposal)).await;
    assert_eq!(response.head.status, 200);
    let mut bytes = Vec::new();
    while let Some(chunk) = response.body.next().await {
        bytes.extend(chunk.unwrap());
    }
    let saved: Configuration = serde_json::from_slice(&bytes).unwrap();
    proposal.revision += 1;
    assert_eq!(saved, proposal);
    let mut writer = f
        .resources
        .store
        .database
        .sqlite_pool()
        .unwrap()
        .begin_with("BEGIN IMMEDIATE")
        .await
        .unwrap();
    for enabled in [false, true] {
        sqlx::query("update iroh_devices set enabled=$1 where id=$2")
            .bind(enabled)
            .bind(device)
            .execute(&mut *writer)
            .await
            .unwrap();
    }
    writer.commit().await.unwrap();
    assert!(
        paired_caller.verify().await.is_err(),
        "equal device rows cannot revive the original captured epoch"
    );
    let row = f.row().await;
    assert!(injected(
        &f.resources,
        &paired_caller,
        true,
        save_configuration(saved.clone())
    )
    .await
    .is_err());
    assert_eq!(f.row().await, row);
    // Actual RPC authentication creates a new proof for independent current work.
    let mut response = rpc.handle(endpoint, call(&saved)).await;
    assert_eq!(response.head.status, 200);
    let mut bytes = Vec::new();
    while let Some(chunk) = response.body.next().await {
        bytes.extend(chunk.unwrap());
    }
    let independent: Configuration = serde_json::from_slice(&bytes).unwrap();
    let mut expected = saved;
    expected.revision += 1;
    assert_eq!(independent, expected);
    assert_eq!(f.value().await, independent);
    assert!(paired_caller.verify().await.is_err());
    assert!(machines.revoke_device(&f.caller, device).await.unwrap());
    let row = f.row().await;
    assert_eq!(
        rpc.handle(endpoint, call(&f.value().await))
            .await
            .head
            .status,
        401
    );
    assert_eq!(f.row().await, row);
    f.close().await;
}

#[tokio::test]
async fn prompt_routes_use_one_revision_and_keep_owner_text_out_of_the_library() {
    use kanto_contracts::prompts::{LibraryView, PromptKind, StackOwner, StackView};
    let f = Fixture::new().await;
    let owner = StackOwner::Agent(f.value().await.agents[0].id.clone());
    let call = |endpoint: &str, body: serde_json::Value, authenticated: bool| {
        let mut req = Request::builder()
            .method("POST")
            .uri(format!("/api/app/prompts/{endpoint}"))
            .header("host", "kanto.test")
            .header("content-type", "application/json");
        if authenticated {
            req = req.header("authorization", format!("Bearer {}", f.token));
        }
        f.app()
            .oneshot(req.body(Body::from(body.to_string())).unwrap())
    };
    let list = call("list", json!({}), true).await.unwrap();
    assert_eq!(list.status(), StatusCode::OK);
    let library: LibraryView =
        serde_json::from_slice(&to_bytes(list.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert!(library
        .prompts
        .iter()
        .any(|prompt| prompt.id == "kanto-compaction"));
    assert!(!library
        .prompts
        .iter()
        .any(|prompt| matches!(prompt.id.as_str(), "kanto-system" | "kanto-reminder")));
    assert_eq!(
        call("list", json!({}), false).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );

    let response = call("stack/read", json!({ "owner":owner }), true)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let original: StackView =
        serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap())
            .unwrap();
    assert_eq!(original.revision, library.revision);
    assert_eq!(original.stack.remind_every, 0);
    let mut stack = original.stack.clone();
    stack.remind_every = 5;
    stack.blocks.push(kanto_contracts::prompts::PromptBlock {
        id: "private".into(),
        on: true,
        part: PromptKind::Reminder,
        content: kanto_contracts::prompts::BlockContent::Text {
            name: "Private".into(),
            body: "owner-local-only".into(),
            from: None,
        },
    });
    let save = json!({ "request":{ "expected_revision":original.revision, "owner":owner, "stack":stack } });
    let saved = call("stack/save", save.clone(), true).await.unwrap();
    assert_eq!(saved.status(), StatusCode::OK);
    let saved: StackView =
        serde_json::from_slice(&to_bytes(saved.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(saved.revision, original.revision + 1);
    assert_eq!(saved.stack, stack);
    let preview = call("stack/preview", json!({ "owner":owner }), true)
        .await
        .unwrap();
    assert_eq!(preview.status(), StatusCode::OK);
    let preview: kanto_contracts::prompts::AssembledPromptStack =
        serde_json::from_slice(&to_bytes(preview.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(preview.remind_every, 5);
    assert!(preview.reminder.contains("owner-local-only"));
    assert!(!preview.system.contains("owner-local-only"));
    let conflict = call("stack/save", save, true).await.unwrap();
    let body = to_bytes(conflict.into_body(), 1024 * 1024).await.unwrap();
    assert!(String::from_utf8_lossy(&body).contains("conflict with newer settings"));
    let list = call("list", json!({}), true).await.unwrap();
    let library: LibraryView =
        serde_json::from_slice(&to_bytes(list.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(library.revision, saved.revision);
    assert_eq!(library.prompts, f.value().await.preferences.prompts.library);
    assert!(!library
        .prompts
        .iter()
        .any(|prompt| prompt.body == "owner-local-only"));
    f.close().await;
}
