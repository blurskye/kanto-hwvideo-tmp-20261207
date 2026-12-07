//! Native Gemini CLI / Gemini Code Assist subscription adapter.
//!
//! This speaks directly to Google's OAuth and `cloudcode-pa.googleapis.com`
//! APIs. It does not invoke the Gemini CLI binary and it does not consume a
//! Gemini API key. The authenticated quota buckets are also used as the
//! account-specific model catalog because Code Assist does not expose a
//! standalone `models.list` method.
pub(super) use super::*;

mod exported_tools;
mod quota;

use super::{
    code_assist, google, ChatRequest, ChatResponse, HeaderPair, Model, PreparedRequest, Provider,
    ProviderAdapter, ProviderCapability, ProviderStreamParser, ToolDefinition,
};
use serde_json::Value;

use {
    super::{
        api_key::{enrich_model_metadata, ModelMetadataSource},
        discovery::read_bounded_json,
        quota as quota_contract, AuthenticatedRequest, ExportedToolContext, ExportedToolResult,
        ModelProtocol, OAuthConnection, OAuthDeviceAuthorization, ProviderFuture,
        ProviderRemoteState, ThinkingVariant,
    },
    base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _},
    rand::Rng,
    serde::{Deserialize, Serialize},
    serde_json::json,
    sha2::{Digest, Sha256},
    std::{
        collections::HashMap,
        sync::{Mutex, OnceLock},
        time::{Duration, SystemTime, UNIX_EPOCH},
    },
    tokio::{net::TcpListener, sync::oneshot},
};

const CODE_ASSIST_BASE: &str = "https://cloudcode-pa.googleapis.com/v1internal";
const OAUTH_CLIENT_ID: &str =
    "ci-placeholder.apps.googleusercontent.com";
const OAUTH_CLIENT_SECRET: &str = "GOCSPX-ci-placeholder";
const OAUTH_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const OAUTH_SCOPES: &str = "https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/userinfo.profile";

pub use kanto_contracts::providers::inventory::GOOGLE as CONFIG;

pub static ADAPTER: GeminiCliAdapter = GeminiCliAdapter;

pub struct GeminiCliAdapter;

impl ProviderAdapter for GeminiCliAdapter {
    fn connection_method(&self) -> &'static str {
        "gemini_signin"
    }

    fn spec(&self) -> &'static Provider {
        &CONFIG
    }

    fn capabilities(&self) -> &'static [ProviderCapability] {
        &[
            ProviderCapability::ModelCatalog,
            ProviderCapability::ToolCalling,
            ProviderCapability::Reasoning,
            ProviderCapability::Vision,
        ]
    }

    fn exported_tools(&self) -> Vec<super::ProviderExportedTool> {
        exported_tools::definitions()
    }

    fn execute_exported_tool<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        tool_name: &'a str,
        arguments: &'a Value,
        context: ExportedToolContext,
        stored_credential: &'a str,
    ) -> ProviderFuture<'a, ExportedToolResult> {
        Box::pin(exported_tools::execute(
            client,
            tool_name,
            arguments,
            context,
            stored_credential,
        ))
    }

    fn start_oauth<'a>(
        &'a self,
        _client: &'a crate::providers::data::AdapterClient,
        _enterprise_domain: Option<&'a str>,
    ) -> ProviderFuture<'a, OAuthDeviceAuthorization> {
        Box::pin(async move { start_loopback_oauth().await })
    }

    fn abandon_oauth_flow(&self, authorization: &OAuthDeviceAuthorization) {
        abandon_loopback_oauth(authorization);
    }
    fn finish_oauth<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        authorization: OAuthDeviceAuthorization,
    ) -> ProviderFuture<'a, OAuthConnection> {
        Box::pin(async move {
            let state: OAuthState = serde_json::from_str(&authorization.state)?;
            let receiver = pending_callbacks()
                .lock()
                .map_err(|_| anyhow::anyhow!("Gemini OAuth callback state is unavailable"))?
                .remove(&state.state)
                .ok_or_else(|| anyhow::anyhow!("Gemini OAuth callback is no longer pending"))?;
            let code = tokio::time::timeout(
                std::time::Duration::from_secs(authorization.expires_in_seconds),
                receiver,
            )
            .await
            .map_err(|_| anyhow::anyhow!("Gemini OAuth callback timed out"))??
            .map_err(anyhow::Error::msg)?;
            let mut credential = exchange_code(client, &code, &state).await?;
            let (remote, label, _) = discover_remote(client, &mut credential).await?;
            let serialized = serde_json::to_string(&credential)?;
            Ok(OAuthConnection {
                credential: serialized.clone(),
                account_label: label,
                remote: ProviderRemoteState {
                    updated_credential: Some(serialized),
                    ..remote
                },
            })
        })
    }

    fn refresh_remote<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        stored_credential: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            let mut credential: StoredCredential = serde_json::from_str(stored_credential)?;
            let before = credential.clone();
            let (mut remote, _, saved) = discover_remote(client, &mut credential).await?;
            // Persist only what the token callback has not already saved, such as the
            // project or email that discovery filled in after the refresh.
            let current = serde_json::to_string(&credential)?;
            if credential != before && saved.as_deref() != Some(current.as_str()) {
                remote.updated_credential = Some(current);
            }
            Ok(remote)
        })
    }

    fn authenticate<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        model: &'a Model,
        prepared: PreparedRequest,
        stored_credential: &'a str,
    ) -> ProviderFuture<'a, AuthenticatedRequest> {
        Box::pin(async move {
            let mut credential: StoredCredential = serde_json::from_str(stored_credential)?;
            let before = credential.clone();
            let saved = refresh_access_token(client, &mut credential).await?;
            if credential.project_id.trim().is_empty() {
                anyhow::bail!("Gemini Code Assist account has no project")
            }
            let streaming = prepared.endpoint.contains(":streamGenerateContent");
            let endpoint = format!(
                "{CODE_ASSIST_BASE}:{}",
                if streaming {
                    "streamGenerateContent?alt=sse"
                } else {
                    "generateContent"
                }
            );
            let body = json!({
                "model": model.id,
                "project": credential.project_id,
                "user_prompt_id": random_token(16),
                "request": prepared.body,
            });
            Ok(AuthenticatedRequest {
                endpoint,
                body,
                headers: bearer_headers(&credential.access_token),
                updated_credential: (credential != before && saved.is_none())
                    .then(|| serde_json::to_string(&credential))
                    .transpose()?,
            })
        })
    }

    fn output_limit_field(&self, model: &Model) -> Option<&'static str> {
        google::ADAPTER.output_limit_field(model)
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        // Reuse the native Gemini request lowering, then replace its public API
        // endpoint during authenticated Code Assist dispatch.
        google::ADAPTER.prepare_request(model, request, stream)
    }

    fn auth_headers(&self, _: &Model, stored_credential: &str) -> anyhow::Result<Vec<HeaderPair>> {
        {
            let credential: StoredCredential = serde_json::from_str(stored_credential)?;
            return Ok(bearer_headers(&credential.access_token));
        }
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        google::ADAPTER.parse_response(model, raw.get("response").unwrap_or(raw), tools)
    }

    fn stream_parser(&self, _: &Model, _: Vec<ToolDefinition>) -> Box<dyn ProviderStreamParser> {
        Box::new(google::stream::GeminiStreamParser::code_assist(
            "gemini-cli-call",
        ))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct StoredCredential {
    access_token: String,
    refresh_token: String,
    expires_at: i64,
    #[serde(default)]
    project_id: String,
    #[serde(default)]
    email: String,
}

impl std::fmt::Debug for StoredCredential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("StoredCredential([PROTECTED])")
    }
}

#[derive(Serialize, Deserialize)]
struct OAuthState {
    state: String,
    verifier: String,
    redirect_uri: String,
}

type CallbackReceiver = oneshot::Receiver<Result<String, String>>;

fn pending_callbacks() -> &'static Mutex<HashMap<String, CallbackReceiver>> {
    static CALLBACKS: OnceLock<Mutex<HashMap<String, CallbackReceiver>>> = OnceLock::new();
    CALLBACKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Drops the receiver of a sign-in that will never be finished. The listener
/// sees its sender close, stops, and frees the callback port.
fn abandon_loopback_oauth(authorization: &OAuthDeviceAuthorization) {
    let Ok(state) = serde_json::from_str::<OAuthState>(&authorization.state) else {
        return;
    };
    let receiver = pending_callbacks()
        .lock()
        .ok()
        .and_then(|mut pending| pending.remove(&state.state));
    drop(receiver);
}

async fn start_loopback_oauth() -> anyhow::Result<OAuthDeviceAuthorization> {
    let listener = TcpListener::bind("127.0.0.1:0").await?;
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://127.0.0.1:{port}/oauth2callback");
    let state = random_token(32);
    let verifier = random_token(48);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = url::Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
    url.query_pairs_mut()
        .append_pair("client_id", OAUTH_CLIENT_ID)
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("response_type", "code")
        .append_pair("scope", OAUTH_SCOPES)
        .append_pair("access_type", "offline")
        .append_pair("prompt", "consent")
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state);

    let (sender, receiver) = oneshot::channel();
    pending_callbacks()
        .lock()
        .map_err(|_| anyhow::anyhow!("Gemini OAuth callback state is unavailable"))?
        .insert(state.clone(), receiver);
    let expected_state = state.clone();
    tokio::spawn(async move {
        let mut sender = sender;
        let result = tokio::select! {
            // The sign-in stopped waiting (replaced or ended): free the callback port.
            _ = sender.closed() => return,
            result = tokio::time::timeout(
                std::time::Duration::from_secs(300),
                receive_callback(listener, &expected_state),
            ) => result.unwrap_or_else(|_| Err("Gemini OAuth callback timed out".to_owned())),
        };
        let _ = sender.send(result);
    });

    Ok(OAuthDeviceAuthorization {
        verification_uri: url.into(),
        user_code: String::new(),
        expires_in_seconds: 300,
        poll_interval_seconds: 1,
        state: serde_json::to_string(&OAuthState {
            state,
            verifier,
            redirect_uri,
        })?,
        enterprise_domain: None,
    })
}

async fn receive_callback(listener: TcpListener, expected_state: &str) -> Result<String, String> {
    crate::providers::oauth_callback::receive(listener, expected_state, "/oauth2callback").await
}

async fn exchange_code(
    client: &crate::providers::data::AdapterClient,
    code: &str,
    state: &OAuthState,
) -> anyhow::Result<StoredCredential> {
    let response = client
        .post(OAUTH_TOKEN_URL)
        .form(&[
            ("client_id", OAUTH_CLIENT_ID),
            ("client_secret", OAUTH_CLIENT_SECRET),
            ("code", code),
            ("code_verifier", state.verifier.as_str()),
            ("grant_type", "authorization_code"),
            ("redirect_uri", state.redirect_uri.as_str()),
        ])
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Gemini OAuth token exchange returned HTTP {status}")
    }
    let access_token = required_string(&raw, "access_token")?;
    let refresh_token = required_string(&raw, "refresh_token")?;
    let expires_in = raw
        .get("expires_in")
        .and_then(Value::as_i64)
        .unwrap_or(3600);
    Ok(StoredCredential {
        access_token,
        refresh_token,
        expires_at: now().saturating_add(expires_in),
        project_id: String::new(),
        email: String::new(),
    })
}

/// Returns the rotated credential exactly as the operation's token callback saved it,
/// or `None` when nothing was saved. The caller saves only what changed after that.
async fn refresh_access_token(
    client: &crate::providers::data::AdapterClient,
    credential: &mut StoredCredential,
) -> anyhow::Result<Option<String>> {
    if credential.expires_at > now().saturating_add(120) {
        return Ok(None);
    }
    let response = client
        .post(OAUTH_TOKEN_URL)
        .form(&[
            ("client_id", OAUTH_CLIENT_ID),
            ("client_secret", OAUTH_CLIENT_SECRET),
            ("refresh_token", credential.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Gemini OAuth refresh returned HTTP {status}")
    }
    credential.access_token = required_string(&raw, "access_token")?;
    if let Some(refresh_token) = raw
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|token| !token.trim().is_empty())
    {
        credential.refresh_token = refresh_token.to_owned();
    }
    credential.expires_at = now().saturating_add(
        raw.get("expires_in")
            .and_then(Value::as_i64)
            .unwrap_or(3600),
    );
    // The rotated refresh token is saved before discovery, which can still fail.
    let json = serde_json::to_string(credential)?;
    let saved = client.token_received(json.clone()).await?;
    Ok(saved.then_some(json))
}

async fn discover_remote(
    client: &crate::providers::data::AdapterClient,
    credential: &mut StoredCredential,
) -> anyhow::Result<(ProviderRemoteState, String, Option<String>)> {
    let saved = refresh_access_token(client, credential).await?;
    let load = post_code_assist(
        client,
        &credential.access_token,
        "loadCodeAssist",
        json!({"cloudaicompanionProject": nonempty(&credential.project_id), "metadata": metadata(nonempty(&credential.project_id))}),
    )
    .await?;
    if credential.project_id.is_empty() {
        credential.project_id = load["cloudaicompanionProject"]
            .as_str()
            .filter(|project| !project.trim().is_empty())
            .unwrap_or_default()
            .to_owned();
    }
    let current_tier = &load["currentTier"];
    if credential.project_id.is_empty() && current_tier.is_null() {
        credential.project_id = onboard_user(client, &credential.access_token, &load).await?;
    }
    if credential.project_id.is_empty() {
        anyhow::bail!("Gemini Code Assist account requires a Google Cloud project")
    }

    let quota_raw = post_code_assist(
        client,
        &credential.access_token,
        "retrieveUserQuota",
        json!({"project": credential.project_id, "userAgent": "gemini-cli"}),
    )
    .await?;
    let buckets = quota::parse(&quota_raw)?;
    let ids = quota::model_ids(&buckets);
    if ids.is_empty() {
        anyhow::bail!("Gemini Code Assist quota returned no account model identifiers")
    }
    let mut models = ids
        .into_iter()
        .map(|id| Model {
            name: id.clone(),
            id,
            endpoint: format!("{CODE_ASSIST_BASE}:generateContent"),
            protocol: ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![ThinkingVariant::Default],
            supports_forced_tool_choice: false,
            operations: vec![
                kanto_contracts::providers::operations::ProviderOperation::Conversation,
            ],
            capabilities: Default::default(),
            metadata: json!({"source": "retrieveUserQuota"}),
        })
        .collect::<Vec<_>>();
    enrich_model_metadata(
        client,
        &mut models,
        ModelMetadataSource::new("https://models.dev/api.json", "google"),
    )
    .await;
    for model in &mut models {
        google::configure_model(model);
    }

    if credential.email.is_empty() {
        credential.email = fetch_email(client, &credential.access_token)
            .await
            .unwrap_or_default();
    }
    let label = if credential.email.is_empty() {
        "Gemini CLI account".to_owned()
    } else {
        credential.email.clone()
    };
    Ok((
        ProviderRemoteState {
            models,
            subscription_quota: quota::snapshot(buckets, code_assist_plan(current_tier))
                .map(quota_contract::Status::Available)
                .unwrap_or(quota_contract::Status::Unavailable),
            payg: super::payg::Status::Unavailable,
            account_label: (!credential.email.is_empty()).then(|| credential.email.clone()),
            updated_credential: None,
            codex_usage: None,
        },
        label,
        saved,
    ))
}

fn code_assist_plan(tier: &Value) -> Option<String> {
    [tier.as_str(), tier["name"].as_str(), tier["id"].as_str()]
        .into_iter()
        .flatten()
        .map(str::trim)
        .find(|label| !label.is_empty())
        .map(str::to_owned)
}

async fn onboard_user(
    client: &crate::providers::data::AdapterClient,
    token: &str,
    load: &Value,
) -> anyhow::Result<String> {
    let tier = code_assist::offered_tier(load)?;
    let operation = post_code_assist(
        client,
        token,
        "onboardUser",
        json!({"tierId": tier, "metadata": metadata(None)}),
    )
    .await?;
    code_assist::wait_for_project(
        client,
        CODE_ASSIST_BASE,
        bearer_headers(token),
        operation,
        Duration::from_secs(1),
        Duration::from_secs(60),
    )
    .await
}

async fn post_code_assist(
    client: &crate::providers::data::AdapterClient,
    token: &str,
    method: &str,
    body: Value,
) -> anyhow::Result<Value> {
    let response = client
        .post(format!("{CODE_ASSIST_BASE}:{method}"))
        .headers(crate::providers::inference::headers_from_pairs(
            bearer_headers(token),
        )?)
        .json(&body)
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Gemini Code Assist {method} returned HTTP {status}")
    }
    Ok(raw)
}

async fn fetch_email(
    client: &crate::providers::data::AdapterClient,
    token: &str,
) -> anyhow::Result<String> {
    let response = client
        .get("https://www.googleapis.com/oauth2/v2/userinfo")
        .bearer_auth(token)
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Google profile returned HTTP {status}")
    }
    Ok(raw
        .get("email")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned())
}

fn metadata(project: Option<&str>) -> Value {
    json!({
        "ideType": "GEMINI_CLI",
        "platform": platform(),
        "pluginType": "GEMINI",
        "duetProject": project,
    })
}

fn platform() -> &'static str {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("macos", "aarch64") => "DARWIN_ARM64",
        ("macos", _) => "DARWIN_AMD64",
        ("windows", _) => "WINDOWS_AMD64",
        ("linux", "aarch64") => "LINUX_ARM64",
        ("linux", _) => "LINUX_AMD64",
        _ => "PLATFORM_UNSPECIFIED",
    }
}

fn nonempty(value: &str) -> Option<&str> {
    (!value.trim().is_empty()).then_some(value)
}

fn bearer_headers(token: &str) -> Vec<HeaderPair> {
    vec![
        HeaderPair {
            name: "authorization".into(),
            value: format!("Bearer {token}"),
        },
        HeaderPair {
            name: "content-type".into(),
            value: "application/json".into(),
        },
        HeaderPair {
            name: "user-agent".into(),
            value: "GeminiCLI".into(),
        },
    ]
}

fn required_string(raw: &Value, key: &str) -> anyhow::Result<String> {
    raw.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("Gemini OAuth response has no {key}"))
}

fn random_token(bytes: usize) -> String {
    let mut random = vec![0_u8; bytes];
    rand::rng().fill_bytes(&mut random);
    URL_SAFE_NO_PAD.encode(random)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::providers::ChatStreamEvent;

    #[test]
    fn discovers_models_only_from_account_quota_buckets() {
        let raw = serde_json::json!({"buckets": [
            {"modelId": "gemini-account-pro", "remainingFraction": 0.5},
            {"modelId": "gemini-account-flash", "remainingFraction": 1.0},
            {"modelId": "gemini-account-pro", "remainingFraction": 0.4}
        ]});
        let buckets = quota::parse(&raw).unwrap();
        let ids = quota::model_ids(&buckets);
        assert_eq!(
            ids,
            vec!["gemini-account-pro".to_owned(), "gemini-account-flash".to_owned()]
        );
    }

    #[tokio::test]
    async fn starts_official_loopback_pkce_flow() {
        let authorization = start_loopback_oauth().await.unwrap();
        let url = url::Url::parse(&authorization.verification_uri).unwrap();
        let query = url.query_pairs().collect::<HashMap<_, _>>();
        assert_eq!(url.host_str(), Some("accounts.google.com"));
        assert_eq!(
            query.get("code_challenge_method").map(|v| v.as_ref()),
            Some("S256")
        );
        assert_eq!(
            query.get("access_type").map(|v| v.as_ref()),
            Some("offline")
        );
        let state: OAuthState = serde_json::from_str(&authorization.state).unwrap();
        pending_callbacks().lock().unwrap().remove(&state.state);
    }

    /// A connection the listener accepted and is reading must close, and the port
    /// must stop accepting connections.
    async fn assert_listener_stopped(silent: &mut tokio::net::TcpStream, port: u16) {
        let mut byte = [0u8; 1];
        let _ = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            tokio::io::AsyncReadExt::read(silent, &mut byte),
        )
        .await
        .expect("the listener kept its accepted connection open");
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
            {
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("the listener still accepts connections");
    }

    #[tokio::test]
    async fn a_replaced_sign_in_frees_its_callback_port() {
        let authorization = start_loopback_oauth().await.unwrap();
        let state: OAuthState = serde_json::from_str(&authorization.state).unwrap();
        let port = url::Url::parse(&state.redirect_uri)
            .unwrap()
            .port()
            .unwrap();
        // A browser connection that sends nothing, so the listener is reading it.
        let mut silent = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        // A replacement drops the receiver the listener waits on; the listener must stop.
        drop(pending_callbacks().lock().unwrap().remove(&state.state));
        assert_listener_stopped(&mut silent, port).await;
    }

    #[tokio::test]
    async fn an_abandoned_sign_in_frees_its_callback_port() {
        let authorization = start_loopback_oauth().await.unwrap();
        let state: OAuthState = serde_json::from_str(&authorization.state).unwrap();
        let port = url::Url::parse(&state.redirect_uri)
            .unwrap()
            .port()
            .unwrap();
        let mut silent = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        // A sign-in that never reaches finish is abandoned through the adapter.
        ADAPTER.abandon_oauth_flow(&authorization);
        assert_listener_stopped(&mut silent, port).await;
    }

    #[tokio::test]
    async fn dispatches_directly_to_code_assist_http() {
        let credential = StoredCredential {
            access_token: "access".into(),
            refresh_token: "refresh".into(),
            expires_at: now() + 3600,
            project_id: "managed-project".into(),
            email: String::new(),
        };
        let model = Model {
            name: "Remote model".into(),
            id: "remote-model".into(),
            endpoint: format!("{CODE_ASSIST_BASE}:generateContent"),
            protocol: ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![],
            supports_forced_tool_choice: false,
            operations: vec![
                kanto_contracts::providers::operations::ProviderOperation::Conversation,
            ],
            capabilities: Default::default(),
            metadata: Value::Null,
        };
        let store = crate::storage::db::Database::connect("sqlite::memory:")
            .await
            .unwrap();
        let client = crate::providers::data::AdapterClient::new(store.clone(), &ADAPTER);
        let authenticated = ADAPTER
            .authenticate(
                &client,
                &model,
                PreparedRequest {
                    endpoint: model.endpoint.clone(),
                    body: serde_json::json!({"contents": []}),
                },
                &serde_json::to_string(&credential).unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(
            authenticated.endpoint,
            format!("{CODE_ASSIST_BASE}:generateContent")
        );
        assert_eq!(authenticated.body["project"], "managed-project");
        assert_eq!(authenticated.body["model"], "remote-model");
    }

    #[test]
    fn parses_nested_code_assist_stream() {
        let mut parser = google::stream::GeminiStreamParser::code_assist("gemini-cli-call");
        let events = parser
            .push("data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"hello\"}]}}]}}\n\n")
            .unwrap();
        assert_eq!(
            events,
            vec![ChatStreamEvent::Delta {
                text: "hello".into()
            }]
        );
    }

    #[test]
    fn truncated_text_without_a_finish_reason_is_not_completion() {
        let mut parser = google::stream::GeminiStreamParser::code_assist("gemini-cli-call");
        let events = parser
            .push("data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"partial answer\"}]}}]}}\n\n")
            .unwrap();
        assert_eq!(
            events,
            vec![ChatStreamEvent::Delta {
                text: "partial answer".into()
            }]
        );
        let final_events = parser.finish().unwrap();
        assert!(
            final_events.is_empty(),
            "EOF must not synthesize a terminal event: {final_events:?}"
        );
    }

    #[test]
    fn function_call_without_a_finish_reason_does_not_complete() {
        let mut parser = google::stream::GeminiStreamParser::code_assist("gemini-cli-call");
        let input = "data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"write_file\",\"args\":{\"path\":\"proof\"}}}]}}]}}";
        assert!(parser.push(input).unwrap().is_empty());
        let mut events = parser.push("\n\n").unwrap();
        assert!(
            matches!(&events[0], ChatStreamEvent::ToolCall { call } if call.name == "write_file" && call.id.starts_with("gemini-cli-call-")),
            "the observed call is surfaced: {events:?}"
        );
        events.extend(parser.finish().unwrap());
        assert!(
            events.iter().all(|event| !matches!(
                event,
                ChatStreamEvent::Done | ChatStreamEvent::Finish { .. }
            )),
            "EOF must not accept a truncated tool turn: {events:?}"
        );
    }

    #[test]
    fn finish_reason_requires_a_complete_sse_event() {
        let mut parser = google::stream::GeminiStreamParser::code_assist("gemini-cli-call");
        let input = "data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"answer\"}]},\"finishReason\":\"STOP\"}]}}";
        assert!(parser.push(input).unwrap().is_empty());
        assert!(parser.push("\n").unwrap().is_empty());
        assert!(parser.finish().unwrap().is_empty());
    }
}
