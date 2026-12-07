//! generate_media through the real dispatcher: a run, the saved media settings, a
//! Codex image model whose endpoint is a server on this machine, and the
//! attachment the tool stores. No provider is contacted and no credential is real.
mod regression_tests;

use super::*;
use crate::configuration::network::{CapturedHttpClient, HttpDispatchEffect, HttpDispatchGuard};
use crate::identity::Principal;
use crate::providers::accounts::{observation::Observation, ProviderAccount};
use crate::providers::inference::attempt::AttemptControl;
use crate::providers::operations::media::{AdmittedMedia, Failure, MediaEffects};
use crate::providers::pools;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use kanto_contracts::{
    attachments::StoredAttachment,
    media_settings::{
        ImageOptions, MediaBody, MediaInput, MediaIntent, MediaKind, MediaOperationView,
        MediaState, SaveMediaSettings,
    },
    network_settings::{EgressBinding, NetworkConfiguration, SaveNetworkSettingsRequest},
    providers::{
        catalog::ModelProtocol,
        metadata::Model,
        operations::ProviderOperation,
        payg,
        pools::{CapabilityRequirements, ModelSelection},
        quota,
        usage::ProviderUsage,
    },
    tools::project::ProjectToolDetails,
};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::{future::Future, pin::Pin};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};

const ACCOUNT: &str = "codex-images";
const RUN: &str = "media-run";
const CREDENTIAL: &str = r#"{"kind":"openai_codex_oauth","access_token":"fixture-access","refresh_token":"fixture-refresh","expires_at":4102444800,"account_id":"acct-fixture","email":null}"#;
const UNLISTED: &str = "http://127.0.0.1:9/images";

fn png(width: u32, height: u32) -> Vec<u8> {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(width, height)
        .write_to(&mut png, image::ImageFormat::Png)
        .unwrap();
    png.into_inner()
}

/// An image endpoint on this machine. It records every request it reads and
/// answers each one with the same reply.
struct Peer {
    url: String,
    seen: Arc<Mutex<Vec<String>>>,
    task: tokio::task::JoinHandle<()>,
}
impl Peer {
    async fn start(status: &'static str, body: String) -> Self {
        Self::serve(status, body, None).await
    }
    /// Answers only after the returned signal is given, so a test can act while the
    /// request is in flight.
    async fn held(status: &'static str, body: String) -> (Self, Arc<tokio::sync::Notify>) {
        let release = Arc::new(tokio::sync::Notify::new());
        (
            Self::serve(status, body, Some(Arc::clone(&release))).await,
            release,
        )
    }
    async fn serve(
        status: &'static str,
        body: String,
        hold: Option<Arc<tokio::sync::Notify>>,
    ) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!(
            "http://{}/backend-api/codex/images/generations",
            listener.local_addr().unwrap()
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = Arc::clone(&seen);
        let task = tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let request = read_request(&mut socket).await;
                record.lock().unwrap().push(request);
                if let Some(hold) = &hold {
                    hold.notified().await;
                }
                let reply = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
                let _ = socket.shutdown().await;
            }
        });
        Self { url, seen, task }
    }
    fn requests(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        self.task.abort();
    }
}

use crate::providers::operations::media::service_tests::read_request;

fn image_selection() -> ModelSelection {
    ModelSelection::Direct {
        provider_id: "openai".into(),
        account_id: ACCOUNT.into(),
        model_id: "gpt-image-2".into(),
        protocol: ModelProtocol::OpenAiResponses,
    }
}

/// What the account discovered: a chat model and a transcription model, which
/// the tool must not list, and the image model at `endpoint`.
fn observation(endpoint: &str) -> Observation {
    let model = |id: &str, name: &str, endpoint: &str, operation| Model {
        name: name.into(),
        id: id.into(),
        endpoint: endpoint.into(),
        protocol: ModelProtocol::OpenAiResponses,
        thinking_variants: vec![],
        supports_forced_tool_choice: false,
        operations: vec![operation],
        capabilities: Default::default(),
        metadata: json!({}),
    };
    Observation {
        model_revision: 0,
        models: vec![
            model(
                "codex-chat",
                "Chat",
                "https://chat.invalid/responses",
                ProviderOperation::Conversation,
            ),
            model(
                "gpt-image-2",
                "GPT Image 2",
                endpoint,
                ProviderOperation::ImageGeneration,
            ),
            model(
                "chatgpt-transcribe",
                "ChatGPT Transcribe",
                "https://transcribe.invalid/transcribe",
                ProviderOperation::Transcription,
            ),
        ],
        usage: ProviderUsage {
            subscription_quota: quota::Status::Unavailable,
            payg: payg::Status::Unavailable,
        },
        cached_at: 1,
        account_label: None,
    }
}

async fn codex_account(project: &TestProject, credential: Option<&str>) {
    let account = ProviderAccount {
        region: String::new(),
        method: "codex_signin".into(),
        id: ACCOUNT.into(),
        provider_id: "openai".into(),
        label: "Studio".into(),
        enabled: true,
        credential_present: credential.is_some(),
    };
    crate::credentials::service::upsert_account(
        &project.fixture.database,
        &project.credentials,
        &account,
        credential,
        crate::storage::unix_timestamp().unwrap() as i64,
    )
    .await
    .unwrap();
}

async fn codex_models(project: &TestProject, endpoint: &str) {
    let database = &project.fixture.database;
    crate::storage::db::queries::providers::claim_account_scope(database, "owner", ACCOUNT)
        .await
        .unwrap();
    crate::storage::db::queries::providers::publish_account_observation(
        database,
        "owner",
        ACCOUNT,
        &serde_json::to_string(&observation(endpoint)).unwrap(),
        0,
        true,
    )
    .await
    .unwrap();
}

/// Without a cached Codex client version the adapter looks one up on the public
/// internet. A cached one keeps the test off the network.
async fn cached_codex_version(project: &TestProject) {
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    crate::providers::data::AdapterClient::for_provider(
        project.fixture.database.clone(),
        "openai",
    )
    .data
    .compare_exchange(
        "cli_release",
        None,
        &json!({"version":"1.2.3","fetched_at":now,"source":"fixture","next_check_at":now + 3000,"last_error":null}),
    )
    .await
    .unwrap();
}

async fn direct_network(project: &TestProject) {
    crate::configuration::network::NetworkSettings::new(
        project.fixture.database.clone(),
        project.credentials.clone(),
    )
    .save(
        &project.caller,
        SaveNetworkSettingsRequest {
            expected_revision: 0,
            configuration: NetworkConfiguration {
                default_egress: EgressBinding::Direct,
                proxies: vec![],
                overrides: vec![],
            },
        },
    )
    .await
    .unwrap();
}

async fn save_media(project: &TestProject, image: Option<ModelSelection>, upload: bool) {
    let database = &project.fixture.database;
    let principal = project.caller.principal();
    let saved = crate::configuration::media_settings::load(database, principal)
        .await
        .unwrap();
    let mut settings = saved.settings;
    settings.selections.set(MediaKind::Image, image);
    settings.privacy.allow_provider_upload = upload;
    crate::configuration::media_settings::save(
        &project.caller,
        SaveMediaSettings {
            expected_revision: saved.revision,
            settings,
        },
    )
    .await
    .unwrap();
}

/// A run with one Codex account that offers an image model at `endpoint`, saved
/// media settings that default to that model, and direct egress.
async fn ready(scope: AccessScope, endpoint: &str) -> TestProject {
    let mut project = TestProject::unaccepted().await;
    project.accept(RUN, scope).await;
    codex_account(&project, Some(CREDENTIAL)).await;
    codex_models(&project, endpoint).await;
    cached_codex_version(&project).await;
    direct_network(&project).await;
    save_media(&project, Some(image_selection()), true).await;
    project
}

async fn tool(project: &TestProject, arguments: Value) -> ProjectToolResult {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let call = ToolCall {
        id: format!(
            "media-call-{}",
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ),
        name: "generate_media".into(),
        arguments,
    };
    project.dispatch_call(false, call, None).await.unwrap()
}

fn generate(prompt: &str) -> Value {
    json!({"action": "generate", "kind": "image", "prompt": prompt})
}

/// A generation that leaves the size to the model, so the 1x1 image of
/// `image_reply` is the size that was asked for.
fn generate_auto(prompt: &str) -> Value {
    let mut arguments = generate(prompt);
    arguments["options"] = json!({"size": "auto"});
    arguments
}

fn succeeded(result: &ProjectToolResult) -> Value {
    assert!(result.ok, "{}", result.output);
    serde_json::from_str(&result.output).unwrap()
}

async fn declares(project: &TestProject) -> bool {
    crate::tools::registry::declared_tools(
        &project.fixture.database,
        &project.credentials,
        &project.handles.provider_operations,
        &project.request,
    )
    .await
    .unwrap()
    .all()
    .iter()
    .any(|tool| tool.name == "generate_media")
}

async fn count(project: &TestProject, sql: &'static str) -> i64 {
    sqlx::query_scalar(sql)
        .fetch_one(project.fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap()
}

/// Account reservations that still hold a slot of the shared provider capacity.
async fn slots_held(project: &TestProject) -> u64 {
    let mut tx = project.fixture.database.transaction().await.unwrap();
    crate::storage::db::queries::providers::pools::pressure(&mut tx, Some(ACCOUNT), None, None)
        .await
        .unwrap()
        .active
}

async fn reservations(project: &TestProject, state: &str) -> i64 {
    sqlx::query_scalar("select count(*) from provider_route_reservations where state=$1")
        .bind(state)
        .fetch_one(project.fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap()
}

/// Model attempts and tool calls the run has used.
async fn used(project: &TestProject) -> (i64, i64) {
    sqlx::query_as(
        "select model_used, tool_used from accepted_settings_chat_effect_budgets where run_id='media-run'",
    )
    .fetch_one(project.fixture.database.sqlite_pool().unwrap())
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_tool_needs_a_usable_image_or_speech_model_and_no_upload_consent() {
    let mut project = TestProject::unaccepted().await;
    project.accept(RUN, AccessScope::FullAccess).await;
    assert!(!declares(&project).await, "no media model yet");

    codex_account(&project, None).await;
    codex_models(&project, UNLISTED).await;
    save_media(&project, None, true).await;
    assert!(!declares(&project).await, "the account has no credential");

    codex_account(&project, Some(CREDENTIAL)).await;
    assert!(declares(&project).await);

    save_media(&project, None, false).await;
    assert!(
        declares(&project).await,
        "a typed prompt is not user media, so upload consent does not gate the tool"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn write_access_runs_are_offered_the_tool() {
    for scope in [
        AccessScope::ReadOnly,
        AccessScope::WorkspaceWrite,
        AccessScope::FullAccess,
    ] {
        let project = ready(scope, UNLISTED).await;
        assert_eq!(
            declares(&project).await,
            scope != AccessScope::ReadOnly,
            "{}",
            scope.as_str()
        );
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_shows_only_the_declared_models_and_nothing_about_the_account() {
    let project = ready(AccessScope::FullAccess, UNLISTED).await;
    let listed = succeeded(&tool(&project, json!({"action": "list"})).await);

    let mut keys = listed
        .as_object()
        .unwrap()
        .keys()
        .cloned()
        .collect::<Vec<_>>();
    keys.sort();
    assert_eq!(keys, ["default", "models"]);
    let models = listed["models"].as_array().unwrap();
    assert_eq!(
        models.len(),
        1,
        "the chat and transcription models are not listed"
    );
    let model = models[0].as_object().unwrap();
    let mut fields = model.keys().cloned().collect::<Vec<_>>();
    fields.sort();
    assert_eq!(fields, ["kind", "model", "name"]);
    assert_eq!(model["kind"], "image");
    assert_eq!(model["name"], "GPT Image 2");
    assert_eq!(listed["default"], json!({"image": models[0]}));

    let text = listed.to_string();
    for private in [
        ACCOUNT,
        "openai",
        "gpt-image-2",
        "credential",
        "access_token",
        "fixture-access",
        "acct-fixture",
        "endpoint",
        "127.0.0.1",
        "price",
        "cost",
        "available",
        "reason",
        "usage",
        "Studio",
    ] {
        assert!(!text.contains(private), "{private}: {text}");
    }

    for kind in ["speech", "video"] {
        let none = succeeded(&tool(&project, json!({"action": "list", "kind": kind})).await);
        assert_eq!(none, json!({"models": [], "default": {}}), "{kind}");
    }
    let image = succeeded(&tool(&project, json!({"action": "list", "kind": "image"})).await);
    assert_eq!(image, listed);

    save_media(&project, None, true).await;
    let unset = succeeded(&tool(&project, json!({"action": "list"})).await);
    assert_eq!(unset["default"], json!({}));
    assert_eq!(unset["models"], listed["models"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn list_then_generate_stores_an_image_attachment_and_returns_its_id() {
    let png = png(1536, 1024);
    let peer = Peer::start(
        "200 OK",
        json!({"created": 1, "data": [{"b64_json": STANDARD.encode(&png)}]}).to_string(),
    )
    .await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let before = used(&project).await;

    let listed = succeeded(&tool(&project, json!({"action": "list"})).await);
    let model = listed["models"][0]["model"].as_str().unwrap().to_owned();
    assert!(peer.requests().is_empty(), "listing sends nothing");

    let result = tool(
        &project,
        json!({
            "action": "generate", "kind": "image", "prompt": "a crab", "model": model,
            "options": {"size": "1536x1024"}
        }),
    )
    .await;
    let made = succeeded(&result);
    assert_eq!(made.as_object().unwrap().len(), 3);
    assert_eq!(made["kind"], "image");
    assert_eq!(made["model"], model);
    let attachment = made["attachment_id"].as_str().unwrap();
    let stored = crate::storage::db::queries::attachments::scoped_attachment(
        &project.fixture.database,
        "owner",
        &project.id,
        attachment,
    )
    .await
    .unwrap();
    assert_eq!(stored.file.content_type, "image/png");
    assert_eq!(stored.file.name, "generated-image.png");
    assert_eq!(stored.file.size, png.len() as u64);
    assert_eq!(
        stored.sha256,
        data_encoding::HEXLOWER.encode(&Sha256::digest(&png))
    );
    assert_eq!(stored.chat_id, Some(project.request.chat_id));
    assert!(!stored.retired);
    let readback = project
        .dispatch_call(
            false,
            ToolCall {
                id: "read-generated".into(),
                name: "read_attachment".into(),
                arguments: json!({"attachment_id": attachment, "encoding":"base64"}),
            },
            None,
        )
        .await
        .unwrap();
    assert!(readback.ok, "{}", readback.output);
    let page: Value = serde_json::from_str(&readback.output).unwrap();
    assert_eq!(
        STANDARD.decode(page["data"].as_str().unwrap()).unwrap(),
        png[..png.len().min(16 * 1024)]
    );
    assert!(crate::attachments::service::run_base64(
        &project.fixture.database,
        &project.fixture.root,
        &project.handles.blobs,
        &project.request,
        Some("unrelated-run"),
        attachment,
        0,
    )
    .await
    .is_err());
    let mut other_project = project.request.clone();
    other_project.project_directory_id = Some("unrelated-project".into());
    assert!(crate::attachments::service::run_base64(
        &project.fixture.database,
        &project.fixture.root,
        &project.handles.blobs,
        &other_project,
        Some(&project.run),
        attachment,
        0,
    )
    .await
    .is_err());
    // The transcript gets the file's details, which the model result leaves out.
    assert_eq!(
        result.project_details,
        Some(ProjectToolDetails::Attachments {
            files: vec![StoredAttachment {
                id: attachment.into(),
                name: "generated-image.png".into(),
                content_type: "image/png".into(),
                size: png.len() as u64,
            }]
        })
    );

    let requests = peer.requests();
    assert_eq!(requests.len(), 1);
    let request = requests[0].to_ascii_lowercase();
    assert!(requests[0].starts_with("POST /backend-api/codex/images/generations HTTP/1.1"));
    assert!(request.contains("authorization: bearer fixture-access"));
    assert!(request.contains("chatgpt-account-id: acct-fixture"));
    for sent in [
        r#""model":"gpt-image-2""#,
        r#""prompt":"a crab""#,
        r#""size":"1536x1024""#,
    ] {
        assert!(requests[0].contains(sent), "{sent}");
    }
    assert!(
        !requests[0].contains(r#""quality""#),
        "settings left at auto are not sent"
    );

    // Without a model id the saved default is used.
    let mut second = generate("a second crab");
    second["options"] = json!({"size": "1536x1024"});
    let again = succeeded(&tool(&project, second).await);
    assert_eq!(again["model"], model);
    assert_ne!(again["attachment_id"], made["attachment_id"]);
    assert_eq!(peer.requests().len(), 2);
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        2
    );
    assert_eq!(
        count(&project, "select count(*) from attachment_scopes").await,
        2
    );

    let after = used(&project).await;
    assert_eq!(after.0 - before.0, 2, "one model attempt per generation");
    assert_eq!(after.1 - before.1, 4, "one tool call per call");
    assert_eq!(reservations(&project, "completed").await, 2);
    assert_eq!(
        slots_held(&project).await,
        0,
        "a finished generation gives its account slot back"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn with_no_default_the_first_listed_model_is_used() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    save_media(&project, None, true).await;
    let listed = succeeded(&tool(&project, json!({"action": "list"})).await);
    assert_eq!(listed["default"], json!({}));

    let made = succeeded(&tool(&project, generate_auto("a crab")).await);
    assert_eq!(made["model"], listed["models"][0]["model"]);
    assert_eq!(peer.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_unlisted_model_sends_nothing_and_spends_no_model_attempt() {
    let peer = Peer::start("200 OK", "{}".into()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let before = used(&project).await;

    for wrong in [
        "gpt-image-2",
        ACCOUNT,
        "00000000000000000000000000000000",
        "",
    ] {
        let mut arguments = generate("a crab");
        arguments["model"] = json!(wrong);
        let refused = tool(&project, arguments).await;
        assert!(!refused.ok, "{wrong}");
        assert!(
            refused.output.starts_with("That model id is not available"),
            "{wrong}: {}",
            refused.output
        );
    }

    assert!(peer.requests().is_empty());
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        0
    );
    assert_eq!(used(&project).await.0, before.0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bad_options_are_refused_before_anything_is_spent_or_sent() {
    let peer = Peer::start("200 OK", "{}".into()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let before = used(&project).await;
    for options in [
        json!({"seed": 4}),
        json!({"voice": "nova"}),
        json!({"size": "huge"}),
    ] {
        let mut arguments = generate("a crab");
        arguments["options"] = options.clone();
        assert!(!tool(&project, arguments).await.ok, "{options}");
    }
    let mut unknown = generate("a crab");
    unknown["size"] = json!("1024x1024");
    assert!(
        !tool(&project, unknown).await.ok,
        "options belong in options"
    );
    assert!(!tool(&project, generate("")).await.ok, "an empty prompt");
    assert!(peer.requests().is_empty());
    assert_eq!(used(&project).await.0, before.0);
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        0
    );

    // The Codex image request has no output format, so a jpeg is refused by the
    // adapter after admission. It is reported as failed and nothing is sent.
    let mut jpeg = generate("a crab");
    jpeg["options"] = json!({"format": "jpeg"});
    let failed = tool(&project, jpeg).await;
    assert!(!failed.ok);
    assert!(
        failed.output.starts_with("Media generation failed."),
        "{}",
        failed.output
    );
    assert!(
        failed.output.ends_with("It was not retried."),
        "{}",
        failed.output
    );
    assert!(peer.requests().is_empty());
    assert_eq!(used(&project).await.0 - before.0, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generate_from_a_typed_prompt_needs_no_upload_consent() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::WorkspaceWrite, &peer.url).await;
    save_media(&project, Some(image_selection()), false).await;
    let made = succeeded(&tool(&project, generate_auto("a crab")).await);
    assert!(made["attachment_id"].is_string());
    assert_eq!(peer.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn generate_is_refused_in_read_only_but_list_still_works() {
    let peer = Peer::start("200 OK", "{}".into()).await;
    for scope in [AccessScope::ReadOnly] {
        let project = ready(scope, &peer.url).await;
        let listed = succeeded(&tool(&project, json!({"action": "list"})).await);
        assert_eq!(
            listed["models"].as_array().unwrap().len(),
            1,
            "{}",
            scope.as_str()
        );

        let refused = tool(&project, generate("a crab")).await;
        assert!(!refused.ok, "{}", scope.as_str());
        assert!(
            refused.output == "Read only can't use the internet. Choose another access level.",
            "{}: {}",
            scope.as_str(),
            refused.output
        );
        assert_eq!(
            count(&project, "select count(*) from media_operations").await,
            0
        );
    }
    assert!(peer.requests().is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_run_without_model_attempts_left_sends_nothing() {
    let peer = Peer::start("200 OK", "{}".into()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    test_support::execute(
        &project.fixture.database,
        "update accepted_settings_chat_effect_budgets set model_used=model_limit where run_id='media-run'",
    )
    .await
    .unwrap();
    let refused = tool(&project, generate("a crab")).await;
    assert!(!refused.ok);
    assert!(
        refused.output.contains("no new operation was started"),
        "{}",
        refused.output
    );
    assert!(peer.requests().is_empty());
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        0
    );
    assert_eq!(
        count(&project, "select count(*) from attachment_scopes").await,
        0
    );
    assert_eq!(
        slots_held(&project).await,
        0,
        "the refused call gave its account slot back"
    );
    assert_eq!(reservations(&project, "not_sent").await, 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_provider_failure_is_reported_once_and_never_retried() {
    let peer = Peer::start(
        "500 Internal Server Error",
        json!({"error": "boom"}).to_string(),
    )
    .await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let before = used(&project).await;
    let failed = tool(&project, generate("a crab")).await;
    assert!(!failed.ok);
    assert_eq!(
        crate::tools::invocation::outcome(
            &project.request,
            &ToolCall {
                id: "failed-media".into(),
                name: "generate_media".into(),
                arguments: generate("a crab"),
            },
            &failed
        ),
        kanto_contracts::runs::ToolOutcome::Unknown,
    );
    assert!(failed.output.contains("not confirmed"), "{}", failed.output);
    assert!(
        failed.output.ends_with("It was not retried."),
        "{}",
        failed.output
    );
    for private in ["fixture-access", "acct-fixture", ACCOUNT, "boom"] {
        assert!(
            !failed.output.contains(private),
            "{private}: {}",
            failed.output
        );
    }
    assert_eq!(peer.requests().len(), 1, "the request was sent once");
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        1
    );
    assert_eq!(
        count(&project, "select count(*) from attachment_scopes").await,
        0
    );
    assert_eq!(
        used(&project).await.0 - before.0,
        1,
        "one model attempt was spent"
    );
    assert_eq!(
        reservations(&project, "unknown").await,
        1,
        "the uncertain outcome remains recorded"
    );
    assert_eq!(
        slots_held(&project).await,
        0,
        "uncertainty is not live concurrency"
    );

    let second = tool(&project, generate("a different crab")).await;
    assert!(
        !second.ok && second.output.contains("not confirmed"),
        "{}",
        second.output
    );
    assert_eq!(
        peer.requests().len(),
        2,
        "a distinct operation can send after uncertainty"
    );
    assert_eq!(
        reservations(&project, "unknown").await,
        2,
        "both uncertain outcomes remain recorded"
    );
    assert_eq!(
        used(&project).await.0 - before.0,
        2,
        "each send still spends a model attempt"
    );
    assert_eq!(slots_held(&project).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refusal_from_the_provider_gives_the_account_slot_back() {
    let peer = Peer::start("400 Bad Request", json!({"error": "refused"}).to_string()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    for sent in 1..=2 {
        let refused = tool(&project, generate_auto("a crab")).await;
        assert!(!refused.ok);
        assert!(
            !refused.output.contains("cannot be used now"),
            "the first refusal left the account busy: {}",
            refused.output
        );
        assert_eq!(peer.requests().len(), sent);
    }
    assert_eq!(slots_held(&project).await, 0);
    assert_eq!(reservations(&project, "completed").await, 2);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_image_of_another_size_than_requested_is_stored_as_returned() {
    // The Codex backend can return another size than the one asked for, so the
    // returned image is kept as it is.
    let returned = png(1, 1);
    let peer = Peer::start(
        "200 OK",
        json!({"created": 1, "data": [{"b64_json": STANDARD.encode(&returned)}]}).to_string(),
    )
    .await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let mut other = generate("a crab");
    other["options"] = json!({"size": "1536x1024"});
    let made = succeeded(&tool(&project, other).await);
    let stored = crate::storage::db::queries::attachments::scoped_attachment(
        &project.fixture.database,
        "owner",
        &project.id,
        made["attachment_id"].as_str().unwrap(),
    )
    .await
    .unwrap();
    assert_eq!(stored.file.size, returned.len() as u64);
    assert_eq!(peer.requests().len(), 1);
}

/// A dispatch guard that counts the sends asking it and answers as the test says.
#[derive(Default)]
struct Sends {
    asked: AtomicUsize,
    refuse: bool,
    cancel: Option<Arc<AttemptControl>>,
    watch: Option<crate::credentials::CredentialCustody>,
    locks_free: Mutex<Vec<bool>>,
}
impl Sends {
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}
impl HttpDispatchGuard for Sends {
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.asked.fetch_add(1, Ordering::SeqCst);
            if let Some(custody) = &self.watch {
                let free = custody.try_lock_account(ACCOUNT).is_ok()
                    && custody.operations().try_lock().is_ok();
                self.locks_free.lock().unwrap().push(free);
            }
            if let Some(control) = &self.cancel {
                control.cancel();
            }
            anyhow::ensure!(!self.refuse, "The run's authority is gone.");
            Ok(())
        })
    }
    fn authorize_effect(
        &self,
        _effect: HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        self.authorize()
    }
}

/// One admitted image generation, run the way the tool runs it but with a guard of
/// the test's choosing.
struct Attempt {
    media: MediaEffects,
    principal: Principal,
    transport: CapturedHttpClient,
    admitted: AdmittedMedia,
    control: Arc<AttemptControl>,
}
fn prompt_only() -> MediaBody {
    MediaBody::Image {
        prompt: "a crab".into(),
        options: ImageOptions {
            size: "auto".into(),
            ..Default::default()
        },
    }
}
impl Attempt {
    async fn admit(project: &TestProject) -> Self {
        Self::try_admit(project, prompt_only())
            .await
            .unwrap_or_else(|_| panic!("admit failed"))
    }
    async fn try_admit(project: &TestProject, body: MediaBody) -> Result<Self, Failure> {
        Self::try_admit_into(
            project,
            body,
            format!("media-{}", uuid::Uuid::new_v4().simple()),
            Some(project.id.clone()),
            Some(project.request.chat_id),
        )
        .await
    }
    /// Admits into a named target, as a client names it: a project, or None for the chat's
    /// scratch folder; a chat id, or 0 for a new chat.
    async fn try_admit_into(
        project: &TestProject,
        body: MediaBody,
        operation_id: String,
        project_id: Option<String>,
        chat_id: Option<i64>,
    ) -> Result<Self, Failure> {
        let database = &project.fixture.database;
        let principal = Principal::verified("owner".into(), "admin".into());
        let media = MediaEffects::new(
            database.clone(),
            project.credentials.clone(),
            project.handles.blobs.clone(),
            project.fixture.root.clone(),
        );
        let saved = crate::configuration::media_settings::load(database, &principal)
            .await
            .unwrap();
        let intent = MediaIntent {
            operation_id,
            project_id,
            chat_id,
            settings_revision: saved.revision,
            selection: Some(image_selection()),
            body,
        };
        let admitted = media
            .admit_foreground(&project.caller, intent, image_selection())
            .await?;
        let transport = crate::providers::inference::network::capture(
            database,
            &project.credentials,
            &project.handles.provider_operations,
            "owner",
            "openai",
            Some(ACCOUNT),
        )
        .await
        .unwrap();
        Ok(Self {
            media,
            principal,
            transport,
            admitted,
            control: AttemptControl::new(),
        })
    }
    async fn run(self, guard: Arc<dyn HttpDispatchGuard>) -> Result<MediaOperationView, Failure> {
        self.media
            .execute(
                &self.principal,
                self.admitted,
                &self.transport,
                self.control,
                guard,
                None,
            )
            .await
    }
}

fn image_reply() -> String {
    json!({"created": 1, "data": [{"b64_json": STANDARD.encode(png(1, 1))}]}).to_string()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn every_provider_send_asks_the_callers_authority_and_a_refusal_sends_nothing() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;

    let allowed = Arc::new(Sends::default());
    let attempt = Attempt::admit(&project).await;
    let control = attempt.control.clone();
    let view = attempt.run(allowed.clone()).await.unwrap();
    assert_eq!(view.state, MediaState::Completed);
    assert!(allowed.asked() >= 1, "the send was not checked");
    assert!(control.send_started());
    assert_eq!(peer.requests().len(), 1);

    let refused = Arc::new(Sends {
        refuse: true,
        ..Default::default()
    });
    let attempt = Attempt::admit(&project).await;
    let control = attempt.control.clone();
    let view = attempt.run(refused.clone()).await.unwrap();
    assert!(refused.asked() >= 1);
    assert_eq!(view.state, MediaState::CancelledBeforeDispatch);
    assert!(view.attachments.is_empty());
    assert!(!control.send_started(), "a refused send never started");
    assert_eq!(
        peer.requests().len(),
        1,
        "the refused send reached the peer"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_that_lands_at_the_send_stops_it_and_leaves_nothing_unconfirmed() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let attempt = Attempt::admit(&project).await;
    let guard = Arc::new(Sends {
        cancel: Some(attempt.control.clone()),
        ..Default::default()
    });
    let view = attempt.run(guard).await.unwrap();
    assert_eq!(view.state, MediaState::CancelledBeforeDispatch);
    assert!(view.explanation.is_none());
    assert!(peer.requests().is_empty());
    assert_eq!(
        count(&project, "select count(*) from attachment_scopes").await,
        0
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_during_the_request_still_stores_what_came_back() {
    let (peer, release) = Peer::held("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let attempt = Attempt::admit(&project).await;
    let control = attempt.control.clone();
    let task = tokio::spawn(attempt.run(Arc::new(Sends::default())));
    for _ in 0..500 {
        if !peer.requests().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(peer.requests().len(), 1, "the request never arrived");
    sqlx::query(
        "update agent_runs set lifecycle_status='cancelling',cancel_requested_at=1 where id=$1",
    )
    .bind(&project.run)
    .execute(project.fixture.database.sqlite_pool().unwrap())
    .await
    .unwrap();
    control.cancel();
    release.notify_one();
    let view = task.await.unwrap().unwrap();
    assert_eq!(view.state, MediaState::Completed);
    assert_eq!(view.attachments.len(), 1);
    assert_eq!(
        count(&project, "select count(*) from attachment_scopes").await,
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_account_refresh_lock_is_taken_before_the_credential_and_freed_before_the_send() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;

    // Another operation on the account is running: nothing may read or refresh its
    // credential, and nothing is sent.
    let attempt = Attempt::admit(&project).await;
    let control = attempt.control.clone();
    let busy = project.credentials.try_lock_account(ACCOUNT).unwrap();
    let guard = Arc::new(Sends::default());
    let view = attempt.run(guard.clone()).await.unwrap();
    assert_eq!(view.state, MediaState::FailedBeforeDispatch);
    assert!(
        view.explanation
            .as_deref()
            .is_some_and(|text| text.contains("in progress")),
        "{:?}",
        view.explanation
    );
    assert_eq!(guard.asked(), 0);
    assert!(!control.send_started());
    assert!(peer.requests().is_empty());
    drop(busy);

    // The send itself runs without either lock, so other credential work goes on.
    let watch = Arc::new(Sends {
        watch: Some(project.credentials.clone()),
        ..Default::default()
    });
    let attempt = Attempt::admit(&project).await;
    let view = attempt.run(watch.clone()).await.unwrap();
    assert_eq!(view.state, MediaState::Completed);
    let free = watch.locks_free.lock().unwrap().clone();
    assert!(
        !free.is_empty() && free.iter().all(|free| *free),
        "{free:?}"
    );
    assert!(project.credentials.try_lock_account(ACCOUNT).is_ok());
    assert!(project.credentials.operations().try_lock().is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn upload_consent_covers_the_users_media_but_not_a_typed_prompt() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    // A real stored image to use as the user's input.
    let made = succeeded(&tool(&project, generate_auto("a crab")).await);
    let stored = crate::storage::db::queries::attachments::scoped_attachment(
        &project.fixture.database,
        "owner",
        &project.id,
        made["attachment_id"].as_str().unwrap(),
    )
    .await
    .unwrap();
    let edit = || MediaBody::ImageEdit {
        prompt: "a crab".into(),
        input: MediaInput {
            attachment_id: made["attachment_id"].as_str().unwrap().into(),
            sha256: stored.sha256.clone(),
        },
        mask: None,
        options: ImageOptions::default(),
    };
    let allowed = Attempt::try_admit(&project, edit()).await.err();
    assert!(
        !matches!(allowed, Some(Failure::Forbidden)),
        "with consent the edit is not refused for consent"
    );

    save_media(&project, Some(image_selection()), false).await;
    let refused = Attempt::try_admit(&project, edit()).await.err();
    assert!(
        matches!(refused, Some(Failure::Forbidden)),
        "user media needs the consent"
    );
    let view = Attempt::admit(&project)
        .await
        .run(Arc::new(Sends::default()))
        .await
        .unwrap();
    assert_eq!(view.state, MediaState::Completed, "a typed prompt does not");
    assert_eq!(peer.requests().len(), 2);
}

/// A reservation by another operation on the image account, which has one slot.
async fn busy_account(
    project: &TestProject,
) -> (pools::AcceptedSelection, pools::ReservedOperation) {
    let database = &project.fixture.database;
    let accepted = pools::accept_selection(
        database,
        "owner",
        image_selection(),
        pools::EngineRouting::ExactOnly,
    )
    .await
    .unwrap();
    let reserved = pools::reserve_operation(
        database,
        &accepted,
        RUN,
        "other-operation",
        &CapabilityRequirements {
            operation: ProviderOperation::ImageGeneration,
            input_modalities: vec![],
            output_modalities: vec![],
            ..Default::default()
        },
        &pools::Continuity::Portable { preferred: None },
        crate::providers::usage_reporting::now(),
    )
    .await
    .unwrap();
    (accepted, reserved)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_account_is_refused_before_a_model_attempt_is_spent_or_anything_is_sent() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let (accepted, other) = busy_account(&project).await;
    let before = used(&project).await;

    let refused = tool(&project, generate_auto("a crab")).await;
    assert!(!refused.ok);
    assert!(
        refused.output.contains("cannot be used now") && refused.output.contains("busy"),
        "{}",
        refused.output
    );
    assert!(peer.requests().is_empty());
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        0
    );
    assert_eq!(
        used(&project).await.0,
        before.0,
        "no model attempt was spent"
    );
    assert_eq!(
        slots_held(&project).await,
        1,
        "only the other operation holds the slot"
    );

    // The slot frees when that operation ends, and the generation then holds it
    // only while it runs.
    pools::settle_operation(
        &project.fixture.database,
        &accepted,
        &other,
        pools::AttemptOutcome::NotSent,
        crate::providers::usage_reporting::now(),
    )
    .await
    .unwrap();
    succeeded(&tool(&project, generate_auto("a crab")).await);
    assert_eq!(peer.requests().len(), 1);
    assert_eq!(slots_held(&project).await, 0);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_account_out_of_quota_or_cooling_down_is_refused_and_nothing_is_sent() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let now = crate::providers::usage_reporting::now();
    let publish = |revision, quota_blocked, cooldown_until| {
        pools::seed_capacity(
            &project.fixture.database,
            ACCOUNT,
            pools::CapacityFacts {
                key: String::new(),
                revision: 0,
                max_concurrent: 1,
                quota_blocked,
                quota_observed_at: None,
                comparison_group: None,
                remaining_ppm: None,
                next_reset_at: None,
                recovery_at: None,
                quota_account: None,
                quota_revision: None,
                cooldown_until,
                observed_at: now as f64,
                valid_until: now,
            },
            None,
            revision,
        )
    };
    for (revision, quota_blocked, cooldown_until, reason) in [
        (0, Some(true), None, "Usage limit"),
        (1, None, Some(now + 600), "rate limited"),
    ] {
        publish(revision, quota_blocked, cooldown_until)
            .await
            .unwrap();
        let refused = tool(&project, generate_auto("a crab")).await;
        assert!(!refused.ok, "{reason}");
        assert!(
            refused.output.contains("cannot be used now") && refused.output.contains(reason),
            "{reason}: {}",
            refused.output
        );
    }
    assert!(peer.requests().is_empty());
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        0
    );
    assert_eq!(slots_held(&project).await, 0);

    publish(2, Some(false), None).await.unwrap();
    succeeded(&tool(&project, generate_auto("a crab")).await);
    assert_eq!(peer.requests().len(), 1);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_cancel_that_arrives_before_admission_stops_that_operation_before_any_send() {
    use crate::providers::operations::media::dispatch::Reservation;
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let database = &project.fixture.database;
    let principal = Principal::verified("owner".into(), "admin".into());
    let media = MediaEffects::new(
        database.clone(),
        project.credentials.clone(),
        project.handles.blobs.clone(),
        project.fixture.root.clone(),
    );
    let saved = crate::configuration::media_settings::load(database, &principal)
        .await
        .unwrap();
    let intent_for = |operation: &str| MediaIntent {
        operation_id: operation.into(),
        project_id: Some(project.id.clone()),
        chat_id: None,
        settings_revision: saved.revision,
        selection: Some(image_selection()),
        body: prompt_only(),
    };
    let owner_for = |operation: &str| {
        pools::Owner::Media(pools::MediaOwner {
            operation_id: operation.into(),
            project_id: project.id.clone(),
            chat_id: None,
        })
    };
    // An operation with no cancel reserves as usual, so the refusal below is not a
    // general failure of reservation.
    media
        .admit_foreground(
            &project.caller,
            intent_for("media-control"),
            image_selection(),
        )
        .await
        .unwrap();
    let control = Reservation::take(
        database,
        &principal,
        owner_for("media-control"),
        "media-control",
        &image_selection(),
        MediaKind::Image,
    )
    .await
    .unwrap();
    control.settle(None, None).await;
    // The cancel reaches the runtime before the operation is journaled, so it is kept.
    assert!(matches!(
        media.cancel(&project.caller, "media-early").await,
        Err(Failure::NotAccepted)
    ));
    // Admission applies the kept cancel, so the admitted operation reserves nothing and
    // no provider request is made for it.
    media
        .admit_foreground(
            &project.caller,
            intent_for("media-early"),
            image_selection(),
        )
        .await
        .unwrap();
    assert!(Reservation::take(
        database,
        &principal,
        owner_for("media-early"),
        "media-early",
        &image_selection(),
        MediaKind::Image,
    )
    .await
    .is_err());
    assert_eq!(peer.requests().len(), 0);
}

/// No project and a new chat: one chat is made, its own scratch folder is tied to it, and
/// the output is saved there. The selected project is never used for it.
#[tokio::test]
async fn a_new_chat_without_a_project_gets_one_chat_and_its_own_scratch_folder() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let database = project.fixture.database.clone();
    let chats = count(&project, "select count(*) from chats").await;
    let attempt = Attempt::try_admit_into(
        &project,
        prompt_only(),
        "media-new-chat".into(),
        None,
        Some(0),
    )
    .await
    .unwrap_or_else(|_| panic!("admit failed"));
    let accepted = attempt
        .media
        .inspect(&attempt.principal, "media-new-chat")
        .await
        .unwrap();
    let chat = accepted.chat_id.expect("the operation names its new chat");
    assert_eq!(
        count(&project, "select count(*) from chats").await,
        chats + 1
    );
    assert_ne!(
        accepted.project_id, project.id,
        "the selected project is not the chat's folder"
    );
    assert_eq!(
        crate::storage::db::queries::conversations::chat_tools::scratch_workspace(&database, chat)
            .await
            .unwrap()
            .as_deref(),
        Some(accepted.project_id.as_str())
    );
    let settled = attempt.run(Arc::new(Sends::default())).await.unwrap();
    assert_eq!(settled.state, MediaState::Completed);
    crate::storage::db::queries::attachments::scoped_attachment(
        &database,
        "owner",
        &accepted.project_id,
        &settled.attachments[0].id,
    )
    .await
    .unwrap();
    assert_eq!(peer.requests().len(), 1);
}

/// Later media in the same chat reuses that chat's folder and makes no new chat.
#[tokio::test]
async fn later_media_in_a_chat_reuses_its_folder_and_makes_no_chat() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let first =
        Attempt::try_admit_into(&project, prompt_only(), "media-first".into(), None, Some(0))
            .await
            .unwrap_or_else(|_| panic!("admit failed"));
    let first_view = first
        .media
        .inspect(&first.principal, "media-first")
        .await
        .unwrap();
    let chat = first_view
        .chat_id
        .expect("the operation names its new chat");
    let chats = count(&project, "select count(*) from chats").await;
    let second = Attempt::try_admit_into(
        &project,
        prompt_only(),
        "media-second".into(),
        None,
        Some(chat),
    )
    .await
    .unwrap_or_else(|_| panic!("admit failed"));
    let second_view = second
        .media
        .inspect(&second.principal, "media-second")
        .await
        .unwrap();
    assert_eq!(second_view.project_id, first_view.project_id);
    assert_eq!(second_view.chat_id, Some(chat));
    assert_eq!(count(&project, "select count(*) from chats").await, chats);
}

/// Foreground media shares an active ordinary chat's scratch folder without taking
/// its run slot or spending its model/tool budget.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn foreground_media_in_an_active_plain_chat_keeps_its_run_and_folder() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let database = &project.fixture.database;
    let mut intent = project.intent.clone();
    intent.chat_id = 0;
    intent.project_directory_id = None;
    let typed = accepted_fixture::queue(
        &project.resources,
        &project.caller,
        intent,
        "active-plain-chat",
    )
    .await;
    assert!(
        crate::runs::lifecycle::mark_running(database, "active-plain-chat")
            .await
            .unwrap()
    );
    let folder = typed.project_directory_id.as_ref().unwrap();
    let before = count(&project, "select count(*) from agent_runs").await;
    let budget_before: (i64, i64) = sqlx::query_as(
        "select model_used,tool_used from accepted_settings_chat_effect_budgets where run_id='active-plain-chat'",
    )
    .fetch_one(database.sqlite_pool().unwrap())
    .await
    .unwrap();
    let attempt = Attempt::try_admit_into(
        &project,
        prompt_only(),
        "media-during-typed-run".into(),
        None,
        Some(typed.chat_id),
    )
    .await
    .unwrap_or_else(|_| panic!("foreground media was blocked by the ordinary run"));
    let settled = attempt.run(Arc::new(Sends::default())).await.unwrap();
    assert_eq!(settled.state, MediaState::Completed);
    assert_eq!(&settled.project_id, folder);
    assert_eq!(settled.chat_id, Some(typed.chat_id));
    assert_eq!(peer.requests().len(), 1);
    assert_eq!(
        count(&project, "select count(*) from agent_runs").await,
        before
    );
    assert_eq!(
        crate::runs::lifecycle::status(database, "active-plain-chat")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Running),
    );
    let budget_after: (i64, i64) = sqlx::query_as(
        "select model_used,tool_used from accepted_settings_chat_effect_budgets where run_id='active-plain-chat'",
    )
    .fetch_one(database.sqlite_pool().unwrap())
    .await
    .unwrap();
    assert_eq!(budget_after, budget_before);
}

/// A repeated operation id is refused before anything is made, so no second chat or
/// folder tie appears.
#[tokio::test]
async fn a_repeated_operation_id_makes_no_second_chat_or_folder_tie() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    Attempt::try_admit_into(
        &project,
        prompt_only(),
        "media-repeat".into(),
        None,
        Some(0),
    )
    .await
    .unwrap_or_else(|_| panic!("admit failed"));
    let chats = count(&project, "select count(*) from chats").await;
    let ties = count(
        &project,
        "select count(*) from scratch_folders where chat_id is not null",
    )
    .await;
    let again = Attempt::try_admit_into(
        &project,
        prompt_only(),
        "media-repeat".into(),
        None,
        Some(0),
    )
    .await;
    assert!(matches!(again, Err(Failure::Conflict)));
    assert_eq!(count(&project, "select count(*) from chats").await, chats);
    assert_eq!(
        count(
            &project,
            "select count(*) from scratch_folders where chat_id is not null"
        )
        .await,
        ties
    );
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        1
    );
    assert_eq!(peer.requests().len(), 0);
}

/// Without a project, a chat that has one is refused, and no operation is written.
#[tokio::test]
async fn a_request_without_a_project_on_a_chat_with_one_is_refused_and_not_written() {
    let project = ready(AccessScope::FullAccess, UNLISTED).await;
    let database = project.fixture.database.clone();
    let bound = crate::storage::db::queries::projects::create_project(&database, "Bound", None)
        .await
        .unwrap();
    crate::conversations::service::set_chat_project_id(
        &database,
        project.request.chat_id,
        Some(bound),
    )
    .await
    .unwrap();
    let refused = Attempt::try_admit_into(
        &project,
        prompt_only(),
        "media-bound".into(),
        None,
        Some(project.request.chat_id),
    )
    .await;
    assert!(matches!(refused, Err(Failure::Forbidden)));
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        0
    );
}

/// Two preparations that chose different folders for one chat: the first tie stays, and
/// the second is told which folder won instead of failing on the chat's unique tie.
#[tokio::test]
async fn the_first_scratch_folder_tied_to_a_chat_is_the_one_it_keeps() {
    use crate::storage::db::queries::conversations::chat_tools;
    let project = TestProject::unaccepted().await;
    let database = project.fixture.database.clone();
    let chat = project.request.chat_id;
    let mut tx = database.write_transaction().await.unwrap();
    chat_tools::register_scratch(&mut tx, "scratch-first")
        .await
        .unwrap();
    chat_tools::register_scratch(&mut tx, "scratch-second")
        .await
        .unwrap();
    let first = chat_tools::attach_scratch(&mut tx, "scratch-first", chat)
        .await
        .unwrap();
    let second = chat_tools::attach_scratch(&mut tx, "scratch-second", chat)
        .await
        .unwrap();
    let directory = chat_tools::attach_scratch(&mut tx, &project.id, chat)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(first, "scratch-first");
    assert_eq!(second, "scratch-first");
    assert_eq!(
        directory, project.id,
        "a directory that is not a scratch folder is returned as given"
    );
    assert_eq!(
        chat_tools::scratch_workspace(&database, chat)
            .await
            .unwrap()
            .as_deref(),
        Some("scratch-first")
    );
}
