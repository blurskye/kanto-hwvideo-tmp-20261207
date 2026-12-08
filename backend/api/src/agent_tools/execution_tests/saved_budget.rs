//! Real queued admission for tool-only disposable fixtures. The metadata peer
//! advertises one exact local model; any inference dispatch fails the fixture.
use dioxus::server::axum::{
    self,
    routing::{get, post},
    Json, Router,
};
use kanto_runtime::{identity::caller::AuthenticatedCaller, resources::RuntimeResources};
use serde_json::json;

pub(in crate::agent_tools) struct Metadata(tokio::task::JoinHandle<()>);
impl Drop for Metadata {
    fn drop(&mut self) {
        self.0.abort();
    }
}

pub(in crate::agent_tools) async fn consent(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
) -> Metadata {
    assert!(caller.runtime_matches(resources));
    caller.verify().await.unwrap();
    let owner = caller.principal();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let app = Router::new().route("/models", get(|| async { Json(json!({"data":[{
        "id":"fixture-model", "limit":{"context":100000,"output":1000},
        "modalities":{"input":["text"],"output":["text"]},"tool_call":true,"reasoning":false
    }]})) })).route("/chat/completions", post(|| async { panic!("queued tool fixture must never infer"); #[allow(unreachable_code)] "" }));
    let provider = Metadata(tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    }));
    kanto_runtime::providers::accounts::service::connect_account(
        &resources.store.database,
        &resources.credentials,
        owner.user_id(),
        &kanto_contracts::providers::accounts::ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "tool-fixture-connect".into(),
            expected_revision: None,
            id: "fixture-account".into(),
            provider_id: "custom".into(),
            label: "Disposable tool fixture".into(),
            credential: json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),
                "inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"})
            .to_string(),
        },
        caller,
    )
    .await
    .unwrap();
    let mut value = kanto_runtime::configuration::service::load(&resources.store.database, owner)
        .await
        .unwrap();
    let before = value.clone();
    value.preferences.chat_budget = Some(kanto_contracts::configuration::OrdinaryChatBudget {
        model_attempts: 1,
        tool_calls: 32,
        elapsed_seconds: 120,
    });
    let saved = kanto_runtime::configuration::service::save_verified(resources, caller, value)
        .await
        .unwrap();
    let mut preserved = saved;
    preserved.revision = before.revision;
    preserved.preferences.chat_budget = before.preferences.chat_budget;
    assert_eq!(preserved, before);
    provider
}

pub(super) async fn admit(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    chat: i64,
    run: &str,
    prompt: &str,
) -> crate::agent_runtime::AdmittedRunRequest {
    admit_with(resources, caller, chat, None, run, prompt, None).await
}

/// A new chat of a bot. Unlike an ordinary chat, which starts in a scratch
/// folder, it has no project until it picks one.
pub(in crate::agent_tools) async fn admit_bot(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    run: &str,
    prompt: &str,
) -> crate::agent_runtime::AdmittedRunRequest {
    let bot = create_bot(resources, caller).await;
    admit_with(resources, caller, 0, Some(bot.id), run, prompt, None).await
}

#[cfg(unix)]
pub(in crate::agent_tools) async fn admit_bot_for_project(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    run: &str,
    prompt: &str,
    project_directory_id: &str,
) -> (
    crate::agent_runtime::AdmittedRunRequest,
    kanto_runtime::projects::Directory,
) {
    let bot = create_bot(resources, caller).await;
    let request = admit_with(
        resources,
        caller,
        0,
        Some(bot.id.clone()),
        run,
        prompt,
        Some(project_directory_id.to_owned()),
    )
    .await;
    // The real run loop provisions the bot's checkout before opening its
    // effect scope. These direct-dispatch fixtures don't run that loop.
    let directory = kanto_runtime::bots::grants::start_directory(
        &resources.store.database,
        &resources.data_dir,
        caller.principal().user_id(),
        &bot,
        project_directory_id,
    )
    .await
    .unwrap();
    (request, directory)
}

async fn create_bot(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
) -> kanto_contracts::bots::Bot {
    kanto_runtime::bots::create(
        &resources.store.database,
        caller.principal(),
        &kanto_contracts::bots::NewBot {
            id: None,
            memory: None,
            secrets: Vec::new(),

            name: "Fixture bot".into(),
            icon: "agent".into(),
            avatar_seed: String::new(),
            instructions: String::new(),
            agent_id: kanto_contracts::configuration::SISYPHUS_AGENT_ID.into(),
            model_selection: None,
            provider: "custom".into(),
            model: "fixture-model".into(),
            thinking_variant: "Default".into(),
            engine: Default::default(),
            projects: kanto_contracts::bots::BotProjects {
                any_project: true,
                ..Default::default()
            },
            ask_first: vec![],
            tag: None,
            browser: false,
        },
    )
    .await
    .unwrap()
}

async fn admit_with(
    resources: &RuntimeResources,
    caller: &AuthenticatedCaller,
    chat: i64,
    bot_id: Option<String>,
    run: &str,
    prompt: &str,
    project_directory_id: Option<String>,
) -> crate::agent_runtime::AdmittedRunRequest {
    assert!(caller.runtime_matches(resources));
    caller.verify().await.unwrap();
    let owner = caller.principal();
    let context = resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    kanto_runtime::configuration::queue_saved_chat_fixture(
        &context,
        kanto_contracts::runs::AgentChatIntent {
            codemode: None,
            chat_id: chat,
            prompt: prompt.into(),
            project_directory_id,
            access_scope: kanto_contracts::runs::access::AccessScope::FullAccess,
            mode: kanto_contracts::runs::AgentRunMode::Build,
            preferred_provider_id: Some("custom".into()),
            preferred_model_id: Some("fixture-model".into()),
            preferred_account_id: Some("fixture-account".into()),
            agent_id: None,
            bot_id,
            model_selection: None,
            thinking_variant: None,
            speed_variant: None,
            attachment_ids: vec![],
            worktree: None,
        },
        run,
    )
    .await
    .unwrap();
    assert!(
        kanto_runtime::runs::lifecycle::mark_running(&resources.store.database, run)
            .await
            .unwrap()
    );
    let limits: (i64,i64) = sqlx::query_as("select model_limit,tool_limit from accepted_settings_chat_effect_budgets where run_id=$1 and principal_id=$2")
        .bind(run).bind(owner.user_id()).fetch_one(resources.store.database.sqlite_pool().unwrap()).await.unwrap();
    assert_eq!(limits, (1, 32));
    kanto_runtime::runs::service::load_execution_fixture(&resources.store.database, run)
        .await
        .unwrap()
        .unwrap()
        .1
}
