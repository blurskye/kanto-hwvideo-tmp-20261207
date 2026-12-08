//! Actual registered auth/router, issued sessions and protected HttpState root.
//! The fixture mounts the real routes and caller predicate over a canonically migrated store.
use super::*;
use dioxus::server::axum::{
    body::{to_bytes, Body},
    http::{Request, StatusCode},
    Router,
};
use kanto_runtime::{
    identity::caller::AuthenticatedCaller, resources::RuntimeResources,
    storage::installed::DurableStore,
};
use std::{path::PathBuf, time::Duration};
use tower::ServiceExt;
struct Fixture {
    root: PathBuf,
    resources: RuntimeResources,
    caller: AuthenticatedCaller,
    token: String,
    state: crate::auth::http::HttpState,
}
impl Fixture {
    async fn new() -> Self {
        use std::os::unix::fs::DirBuilderExt;
        let root =
            std::env::temp_dir().join(format!("kanto-memory-ingress-{}", uuid::Uuid::new_v4()));
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(&root)
            .unwrap();
        let store = DurableStore::connect_at(
            &format!("sqlite://{}", root.join("fixture.sqlite3").display()),
            &root,
        )
        .await
        .unwrap();
        let phc = store
            .identity()
            .hash_password("disposable original memory password")
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "Owner", &phc, now())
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
        let state =
            crate::auth::http::HttpState::new(&store, root.clone(), "https://kanto.test").unwrap();
        Self {
            root,
            resources,
            caller,
            token,
            state,
        }
    }
    fn app(&self) -> Router {
        crate::host::router(
            crate::host::headless_frontend(),
            self.resources.clone(),
            self.state.clone(),
        )
    }
    async fn request(&self) -> SubmitMemoryOperation {
        let s = kanto_runtime::memory::service::MemoryService::for_principal(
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
        .unwrap();
        let intent = MemoryOperationIntent::Settings(SaveMemorySettings {
            operation_id: format!("original:{}", uuid::Uuid::new_v4()),
            value: s,
        });
        let reference = kanto_runtime::memory::service::original::reference(
            self.state.runtime_id.clone(),
            &intent,
        )
        .unwrap();
        SubmitMemoryOperation { reference, intent }
    }
    fn wire(&self, path: &str, body: serde_json::Value, token: &str) -> Request<Body> {
        Request::builder()
            .method("POST")
            .uri(path)
            .header("host", "kanto.test")
            .header("content-type", "application/json")
            .header("authorization", format!("Bearer {token}"))
            .body(Body::from(body.to_string()))
            .unwrap()
    }
    async fn close(self) {
        assert!(self
            .resources
            .shutdown_owned_work(Duration::from_secs(3))
            .await
            .clean());
        drop(self.caller);
        drop(self.resources);
        std::fs::remove_dir_all(self.root).unwrap();
    }
}
fn now() -> i64 {
    kanto_runtime::storage::unix_timestamp().unwrap() as i64
}

async fn settings_post(f: &Fixture, path: &str, value: serde_json::Value) -> serde_json::Value {
    let response = f
        .app()
        .oneshot(f.wire(path, value, &f.token))
        .await
        .unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 262144).await.unwrap();
    assert_eq!(
        status,
        StatusCode::OK,
        "{path}: {}",
        String::from_utf8_lossy(&bytes)
    );
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn bot_context_and_prompt_preview_do_not_create_a_bot_or_a_chat() {
    use kanto_contracts::bots::{BotScope, NewBot};
    use serde_json::json;
    let f = Fixture::new().await;
    let bot = kanto_runtime::bots::create(
        &f.resources.store.database,
        f.caller.principal(),
        &NewBot {
            name: "Scout".into(),
            browser: true,
            ask_first: vec![BotScope::Commands],
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let context = settings_post(&f, "/api/bots/context", json!({"id":bot.id})).await;
    assert_eq!(
        context,
        json!({
            "id":bot.id, "name":"Scout", "browser":true, "askRisky":true,
            "secrets":[], "projects":[], "channels":[]
        })
    );
    let request = json!({"draft": {
        "agent_id":null, "instructions":"Own notes", "reminder":"Review",
        "remind_every":3, "memory":{"file":true,"agent":false}
    }});
    assert_eq!(
        settings_post(&f, "/api/app/prompts/stack/preview-draft", request).await,
        json!({
            "system":"Own notes", "reminder":"Review", "remind_every":3,
            "reminder_prompt_names":["Reminder"], "memory":{"file":true,"agent":false}
        })
    );
    let configuration = kanto_runtime::configuration::service::load(
        &f.resources.store.database,
        f.caller.principal(),
    )
    .await
    .unwrap();
    let id = configuration.primary_prompt_agent();
    let saved_agent = settings_post(
        &f,
        "/api/app/prompts/stack/preview",
        json!({"owner": kanto_contracts::prompts::StackOwner::Agent(id.into())}),
    )
    .await;
    let selected_agent = settings_post(
        &f,
        "/api/app/prompts/stack/preview-draft",
        json!({"draft":{"agent_id":id,"instructions":"Not used with an agent","reminder":"",
            "remind_every":0,"memory":{"file":false,"agent":true}}}),
    )
    .await;
    assert_eq!(selected_agent["system"], saved_agent["system"]);
    assert_eq!(selected_agent["reminder"], saved_agent["reminder"]);
    assert_eq!(selected_agent["memory"], json!({"file":false,"agent":true}));

    let db = f.resources.store.database.sqlite_pool().unwrap();
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from bots")
            .fetch_one(db)
            .await
            .unwrap(),
        1
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from chats")
            .fetch_one(db)
            .await
            .unwrap(),
        0
    );
    f.close().await;
}

#[tokio::test]
async fn scoped_settings_uses_the_current_fact_and_returns_only_scrubbed_memory_file_text() {
    use kanto_contracts::secrets::{SaveSecretRequest, SecretDefinition, SecretInput, SecretOwner};
    use kanto_runtime::credentials::named::NamedSecrets;
    use serde_json::json;

    let f = Fixture::new().await;
    let db = f.resources.store.database.sqlite_pool().unwrap();
    sqlx::query(
        "insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,kind,content,lifecycle,provenance_json,sources_json)
         values('fact',1,'user',0,'owner','Title','fact','Old text','active','\"fixture\"','[]'),
               ('fact',2,'user',0,'owner','Title','fact','Current text','active','\"fixture\"','[]')",
    ).execute(db).await.unwrap();
    let forget = "/api/settings/context/memory/forget";
    assert_eq!(
        settings_post(&f, forget, json!({"id":"fact","scope":"project:1"})).await,
        json!({"forgotten":false})
    );
    assert_eq!(
        settings_post(&f, forget, json!({"id":"fact","scope":"you"})).await,
        json!({"forgotten":true})
    );
    assert_eq!(
        settings_post(&f, forget, json!({"id":"fact","scope":"you"})).await,
        json!({"forgotten":false})
    );
    assert_eq!(
        sqlx::query_as::<_, (i64, String, String)>(
            "select version,lifecycle,content from memory_versions where id='fact' order by version desc limit 1"
        ).fetch_one(db).await.unwrap(),
        (3, "deleted".into(), String::new())
    );

    let secret = "private-memory-fixture-token";
    NamedSecrets::new(
        f.resources.store.database.clone(),
        f.resources.credentials.clone(),
    )
    .save(
        f.caller.principal(),
        SaveSecretRequest {
            id: "fixture-secret".into(),
            expected_revision: None,
            definition: SecretDefinition {
                name: "TEST_TOKEN".into(),
                owner: SecretOwner::You,
                metadata: None,
                consumers: Vec::new(),
                expires_at: None,
            },
            replacement: Some(SecretInput::new(secret.into())),
        },
        now(),
    )
    .await
    .unwrap();
    let directory = f.root.join("memory").join("owner");
    std::fs::create_dir_all(&directory).unwrap();
    let file = directory.join("MEMORY.md");
    let exact = format!("a note\r\n{secret}\n");
    std::fs::write(&file, &exact).unwrap();
    let path = "/api/settings/context/memory/file/read";
    assert_eq!(
        settings_post(&f, path, json!({"scope":"you"})).await,
        json!({"content":"a note\r\n[REDACTED]\n"})
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), exact);
    let outside = f.root.join("other-scope");
    std::fs::write(&outside, "not part of this scope").unwrap();
    std::fs::remove_file(&file).unwrap();
    std::os::unix::fs::symlink(outside, file).unwrap();
    let outside_scope = f
        .app()
        .oneshot(f.wire(path, json!({"scope":"you"}), &f.token))
        .await
        .unwrap();
    assert!(!outside_scope.status().is_success());
    let denied = f
        .app()
        .oneshot(f.wire(path, json!({"scope":"you"}), "bad-session"))
        .await
        .unwrap();
    assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
    f.close().await;
}

#[tokio::test]
async fn settings_recall_uses_the_saved_model_without_a_chat() {
    use dioxus::server::axum::{
        routing::{get, post},
        Json,
    };
    use kanto_contracts::{
        memory::MemoryLayers,
        providers::{
            accounts::ConnectProviderAccountRequest, catalog::ModelProtocol, pools::ModelSelection,
        },
    };
    use kanto_runtime::memory::service::MemoryService;
    use serde_json::{json, Value};

    let f = Fixture::new().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let routes = Router::new()
            .route("/models", get(|| async {
                Json(json!({"data":[{"id":"fixture-model","limit":{"context":100000,"input":100000,"output":2048},
                    "modalities":{"input":["text"],"output":["text"]},"reasoning":false}]}))
            }))
            .route("/chat/completions", post(|Json(body): Json<Value>| async move {
                let last = body["messages"].as_array().unwrap().last().unwrap();
                let note: Value = serde_json::from_str(last["content"].as_str().unwrap()).unwrap();
                assert_eq!(note, json!({"question":"Where?", "notes":[{"id":"fact","text":"It is in the drawer."}]}));
                let content = json!({"answer":"In the drawer.", "matched_ids":["fact"]}).to_string();
                Json(json!({"choices":[{"message":{"role":"assistant","content":content},"finish_reason":"stop"}]}))
            }));
        dioxus::server::axum::serve(listener, routes).await.unwrap();
    });
    let resources = &f.resources;
    let database = &resources.store.database;
    kanto_runtime::providers::accounts::service::connect_account(
        database, &resources.credentials, "owner",
        &ConnectProviderAccountRequest {
            operation_id: "memory-connect".into(), expected_revision: None,
            id: "memory-account".into(), provider_id: "custom".into(), label: "Fixture".into(),
            region: String::new(), method: String::new(),
            credential: json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),
                "inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"}).to_string(),
        },
        &f.caller,
    ).await.unwrap();
    let service = MemoryService::for_principal(
        database,
        &resources.data_dir,
        &resources.credential_store,
        f.caller.principal(),
        None,
    )
    .await
    .unwrap();
    let mut settings = service.settings_snapshot().await.unwrap();
    settings.settings.layers = MemoryLayers::LEARNER;
    settings.settings.agent_model = Some(ModelSelection::Direct {
        provider_id: "custom".into(),
        account_id: "memory-account".into(),
        model_id: "fixture-model".into(),
        protocol: ModelProtocol::OpenAiCompatible,
    });
    service.save_settings_snapshot(settings).await.unwrap();
    let db = database.sqlite_pool().unwrap();
    sqlx::query(
        "insert into memory_versions(id,version,scope_kind,scope_id,owner_id,title,kind,content,lifecycle,provenance_json,sources_json)
         values('fact',4,'user',0,'owner','Title','fact','It is in the drawer.','active','\"fixture\"','[]')",
    ).execute(db).await.unwrap();
    let search = "/api/settings/context/memory/search-meaning";
    let unavailable = f
        .app()
        .oneshot(f.wire(
            search,
            json!({"scope":"you","query":"drawer","after":null}),
            &f.token,
        ))
        .await
        .unwrap();
    assert!(!unavailable.status().is_success());
    let body = to_bytes(unavailable.into_body(), 262144).await.unwrap();
    assert!(String::from_utf8_lossy(&body).contains("local embedding model"));
    assert_eq!(
        settings_post(
            &f,
            "/api/settings/context/memory/ask-scoped",
            json!({"scope":"you","question":"Where?"})
        )
        .await,
        json!({"answer":"In the drawer.","matches":[{"id":"fact","scope":"you","text":"It is in the drawer."}]})
    );
    assert_eq!(
        sqlx::query_scalar::<_, i64>("select count(*) from chats")
            .fetch_one(db)
            .await
            .unwrap(),
        0
    );
    peer.abort();
    let _ = peer.await;
    f.close().await;
}

async fn decode(response: dioxus::server::axum::response::Response) -> MemoryOperationStatus {
    assert_eq!(response.status(), StatusCode::OK);
    serde_json::from_slice(&to_bytes(response.into_body(), 131072).await.unwrap()).unwrap()
}
async fn injected<T>(f: &Fixture, caller: bool, future: impl std::future::Future<Output = T>) -> T {
    let (mut parts, ()) = dioxus::fullstack::http::Request::builder()
        .body(())
        .unwrap()
        .into_parts();
    parts.extensions.insert(f.resources.clone());
    parts.extensions.insert(f.caller.principal().clone());
    parts.extensions.insert(f.state.clone());
    if caller {
        parts.extensions.insert(f.caller.clone());
    }
    dioxus::fullstack::FullstackContext::new(parts)
        .scope(future)
        .await
}
#[tokio::test]
async fn actual_authenticated_submit_lost_ack_and_fresh_session_status_have_same_original_receipt()
{
    let f = Fixture::new().await;
    let request = f.request().await;
    let response = f
        .app()
        .oneshot(f.wire(SUBMIT, serde_json::json!({"submitted":request}), &f.token))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    // Lose the actual HTTP acknowledgement without decoding its body. Recovery
    // uses a fresh authenticated status read, never a mutating resubmission.
    drop(response);
    f.resources
        .store
        .identity()
        .revoke_session(&f.token)
        .await
        .unwrap();
    let fresh = f
        .resources
        .store
        .identity()
        .issue_session("owner", now())
        .await
        .unwrap();
    let observed = decode(
        f.app()
            .oneshot(f.wire(
                STATUS,
                serde_json::json!({"reference":request.reference}),
                &fresh.token,
            ))
            .await
            .unwrap(),
    )
    .await;
    assert!(observed.matches(&request));
    let MemoryOperationOutcome::ConfirmedSettings(saved) = &observed.outcome else {
        panic!("the lost response must still have a committed result")
    };
    let MemoryOperationIntent::Settings(original) = &request.intent else {
        unreachable!()
    };
    assert_eq!(saved.settings, original.value.settings);
    assert_eq!(saved.revision, original.value.revision + 1);
    let again = decode(
        f.app()
            .oneshot(f.wire(
                STATUS,
                serde_json::json!({"reference":request.reference}),
                &fresh.token,
            ))
            .await
            .unwrap(),
    )
    .await;
    assert!(again == observed);
    assert_eq!(
        f.app()
            .oneshot(f.wire(
                STATUS,
                serde_json::json!({"reference":request.reference}),
                &f.token
            ))
            .await
            .unwrap()
            .status(),
        StatusCode::UNAUTHORIZED
    );
    f.close().await;
}
#[tokio::test]
async fn bare_principal_and_foreign_runtime_or_inherited_caller_cannot_mutate() {
    let f = Fixture::new().await;
    let submitted = f.request().await;
    assert!(
        injected(&f, false, submit_memory_operation(submitted.clone()))
            .await
            .is_err()
    );
    let mut foreign = submitted.clone();
    foreign.reference.runtime_id = "0".repeat(32);
    assert!(injected(&f, true, submit_memory_operation(foreign))
        .await
        .is_err());
    let mut forged = f.wire(
        SUBMIT,
        serde_json::json!({"submitted":submitted}),
        "invalid-session",
    );
    forged.extensions_mut().insert(f.caller.clone());
    forged.extensions_mut().insert(f.caller.principal().clone());
    assert_eq!(
        f.app().oneshot(forged).await.unwrap().status(),
        StatusCode::UNAUTHORIZED
    );
    let positive = injected(&f, true, submit_memory_operation(submitted.clone()))
        .await
        .unwrap();
    assert!(positive.matches(&submitted));
    f.close().await;
}
#[tokio::test]
async fn retired_memory_mutation_routes_are_not_registered() {
    let f = Fixture::new().await;
    for path in [
        "/api/settings/context/memory/save",
        "/api/settings/context/memory/correct",
        "/api/settings/context/memory/delete",
    ] {
        let response = f
            .app()
            .oneshot(f.wire(path, serde_json::json!({}), &f.token))
            .await
            .unwrap();
        assert!(
            matches!(
                response.status(),
                StatusCode::NOT_FOUND | StatusCode::METHOD_NOT_ALLOWED
            ),
            "{path}: {}",
            response.status()
        );
    }
    f.close().await;
}
