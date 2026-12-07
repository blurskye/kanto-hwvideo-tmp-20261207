//! OpenAI Codex adapter using ChatGPT browser or device OAuth and the
//! account-specific Codex `/models` catalog used by CLIProxyAPI's catalog fetcher.
pub(super) use super::*;

mod account_http;
mod exported_tools;
mod fast;
mod media;
pub(crate) mod quota;
pub(crate) use account_http::reset_bridge;

use super::{
    protocols::{body_for_model, normalize_response, ProtocolStreamParser},
    ChatResponse, HeaderPair, Model, PreparedRequest, Provider, ProviderAdapter,
    ProviderCapability, ProviderStreamParser, ToolDefinition,
};

use super::{ModelProtocol, ThinkingVariant};
use crate::providers::adapter::{MediaCall, MediaFuture};
use crate::providers::operations::media::OutputFile;
use kanto_contracts::media_settings::{
    ImageOptions, MediaUsage, TranscriptionOptions, TranscriptionResult,
};
use serde_json::Value;

use super::{
    api_key::{enrich_model_metadata, ModelMetadataSource},
    discovery::{capabilities_from_metadata, read_bounded_json},
    quota as quota_contract, AuthenticatedRequest, ExportedToolContext, ExportedToolResult,
    OAuthConnection, OAuthDeviceAuthorization, OAuthFlow, ProviderFuture, ProviderRemoteState,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::Rng;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::net::TcpListener;

const RESPONSES_ENDPOINT: &str = "https://chatgpt.com/backend-api/codex/responses";
// Media catalog entries carry these as their endpoints. The backend chooses the model.
const IMAGE_MODEL_ID: &str = "gpt-image-2";
const TRANSCRIPTION_MODEL_ID: &str = "chatgpt-transcribe";
const IMAGES_ENDPOINT: &str = "https://chatgpt.com/backend-api/codex/images/generations";
const TRANSCRIBE_ENDPOINT: &str = "https://chatgpt.com/backend-api/transcribe";
const MODELS_ENDPOINT: &str = "https://chatgpt.com/backend-api/codex/models";
// Protocol identity aligned with official rust-v0.153.4. The remote catalog
// gates models by client_version (Astra requires >=0.153.0).
const CODEX_CLIENT_VERSION: &str = "0.153.4";
const CODEX_ORIGINATOR: &str = "codex_cli_rs";

fn codex_user_agent(version: &str) -> String {
    format!("{CODEX_ORIGINATOR}/{version}")
}
const USAGE_ENDPOINT: &str = "https://chatgpt.com/backend-api/wham/usage";
const CLIENT_ID: &str = "app_EMoamEEZ73f0CkXaXp7hrann";
const TOKEN_ENDPOINT: &str = "https://auth.openai.com/oauth/token";
const DEVICE_CODE_ENDPOINT: &str = "https://auth.openai.com/api/accounts/deviceauth/usercode";
const DEVICE_TOKEN_ENDPOINT: &str = "https://auth.openai.com/api/accounts/deviceauth/token";
const DEVICE_VERIFICATION_URI: &str = "https://auth.openai.com/codex/device";
const DEVICE_REDIRECT_URI: &str = "https://auth.openai.com/deviceauth/callback";
const BROWSER_AUTHORIZATION_ENDPOINT: &str = "https://auth.openai.com/oauth/authorize";
const BROWSER_CALLBACK_PATH: &str = "/auth/callback";
const DEVICE_AUTHORIZATION_SECONDS: u64 = 900;
const BROWSER_AUTHORIZATION_SECONDS: u64 = 300;
const BROWSER_SCOPE: &str =
    "openid profile email offline_access api.connectors.read api.connectors.invoke";

pub use kanto_contracts::providers::inventory::OPENAI as CONFIG;
pub static ADAPTER: OpenAICodexAdapter = OpenAICodexAdapter;

pub struct OpenAICodexAdapter;
impl ProviderAdapter for OpenAICodexAdapter {
    fn connection_method(&self) -> &'static str {
        "codex_signin"
    }

    fn session_websocket(&self, model: &Model) -> bool {
        model.protocol == super::ModelProtocol::OpenAiResponses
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

    fn model_selection_notice(&self, model: &Model) -> Option<&'static str> {
        let _ = model;
        None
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

    fn generate_image<'a>(
        &'a self,
        call: MediaCall<'a>,
        prompt: &'a str,
        options: &'a ImageOptions,
    ) -> MediaFuture<'a, OutputFile> {
        media::generate_image(self, call, prompt, options)
    }

    fn transcribe<'a>(
        &'a self,
        call: MediaCall<'a>,
        mime: &'a str,
        bytes: &'a [u8],
        options: &'a TranscriptionOptions,
    ) -> MediaFuture<'a, (TranscriptionResult, MediaUsage)> {
        media::transcribe(self, call, mime, bytes, options)
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &super::ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        let mut body = body_for_model(model, request, self.connection_method(), stream)?;
        fast::lower(model, request.speed_variant, &mut body)?;
        super::openai::cache_policy(request, &mut body);
        body["store"] = Value::Bool(false);
        // Unadvertised support keeps the Responses API default.
        body["parallel_tool_calls"] = Value::Bool(
            model
                .metadata
                .get("supports_parallel_tool_calls")
                .and_then(Value::as_bool)
                .unwrap_or(true),
        );
        body["include"] = serde_json::json!(["reasoning.encrypted_content"]);
        body["text"] = serde_json::json!({"verbosity":"low"});
        if let Some(reasoning) = body.get_mut("reasoning").and_then(Value::as_object_mut) {
            reasoning.insert("summary".to_owned(), Value::String("auto".to_owned()));
        }
        Ok(PreparedRequest {
            endpoint: model.endpoint.clone(),
            body,
        })
    }

    fn prepare_compaction(
        &self,
        model: &Model,
        request: &super::ChatRequest,
    ) -> anyhow::Result<Option<PreparedRequest>> {
        if !super::openai::compaction::supported(model) {
            return Ok(None);
        }
        super::openai::compaction::prepare(self.prepare_request(model, request, false)?, model)
            .map(Some)
    }

    fn parse_compaction(
        &self,
        model: &Model,
        request: &super::ChatRequest,
        raw: &Value,
    ) -> anyhow::Result<super::CompactionResponse> {
        super::openai::compaction::parse(model, request, raw)
    }

    fn auth_headers(&self, _model: &Model, token: &str) -> anyhow::Result<Vec<HeaderPair>> {
        Ok(codex_headers(token, None, CODEX_CLIENT_VERSION))
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        normalize_response(model.protocol, raw, tools).map_err(|error| {
            anyhow::anyhow!(
                "{error}: {}",
                "OpenAI Codex returned an unsupported response"
            )
        })
    }

    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        Box::new(ProtocolStreamParser::new(model.protocol, tools))
    }

    fn start_oauth<'a>(
        &'a self,
        client: &'a crate::providers::data::AdapterClient,
        enterprise_domain: Option<&'a str>,
    ) -> ProviderFuture<'a, OAuthDeviceAuthorization> {
        Box::pin(start_device_oauth(client, enterprise_domain))
    }

    fn start_oauth_flow<'a>(
        &'a self,
        client: &'a crate::providers::data::AdapterClient,
        enterprise_domain: Option<&'a str>,
        flow: OAuthFlow,
    ) -> ProviderFuture<'a, OAuthDeviceAuthorization> {
        match flow {
            OAuthFlow::Browser => Box::pin(start_browser_oauth(enterprise_domain)),
            OAuthFlow::DeviceCode => Box::pin(start_device_oauth(client, enterprise_domain)),
        }
    }

    fn abandon_oauth_flow(&self, authorization: &OAuthDeviceAuthorization) {
        if let Ok(LoginState::Browser(state)) = serde_json::from_str(&authorization.state) {
            browser_callbacks()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .remove(&state.state);
        }
    }

    fn finish_oauth<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        authorization: OAuthDeviceAuthorization,
    ) -> ProviderFuture<'a, OAuthConnection> {
        Box::pin(async move {
            let state: LoginState = serde_json::from_str(&authorization.state)?;
            let credential = match state {
                LoginState::Device(state) => {
                    finish_device_oauth(client, &authorization, state).await?
                }
                LoginState::Browser(state) => {
                    let (listener, deadline) = browser_callbacks()
                        .lock()
                        .map_err(|_| anyhow::anyhow!("OpenAI OAuth callback state is unavailable"))?
                        .remove(&state.state)
                        .ok_or_else(|| {
                            anyhow::anyhow!("OpenAI OAuth callback is no longer pending")
                        })?;
                    let code = tokio::time::timeout_at(
                        deadline,
                        crate::providers::oauth_callback::receive(
                            listener,
                            &state.state,
                            BROWSER_CALLBACK_PATH,
                        ),
                    )
                    .await
                    .map_err(|_| anyhow::anyhow!("OpenAI browser authorization timed out"))?
                    .map_err(anyhow::Error::msg)?;
                    exchange_browser_code(client, &state, &code).await?
                }
            };
            let remote = discover_remote(client, &credential).await?;
            Ok(OAuthConnection {
                credential: serde_json::to_string(&credential)?,
                account_label: credential
                    .email
                    .as_ref()
                    .map(|email| format!("OpenAI Codex ({email})"))
                    .unwrap_or_else(|| "OpenAI Codex".to_owned()),
                remote,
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
            let (credential, needs_persistence) =
                fresh_credential(client, stored_credential).await?;
            let mut remote = discover_remote(client, &credential).await?;
            if needs_persistence {
                remote.updated_credential = Some(serde_json::to_string(&credential)?);
            }
            Ok(remote)
        })
    }

    fn authenticate<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        _model: &'a Model,
        prepared: PreparedRequest,
        stored_credential: &'a str,
    ) -> ProviderFuture<'a, AuthenticatedRequest> {
        Box::pin(async move {
            let (credential, needs_persistence) =
                fresh_credential(client, stored_credential).await?;
            let mut headers = codex_headers(
                &credential.access_token,
                credential.account_id.as_deref(),
                CODEX_CLIENT_VERSION,
            );
            session_headers(&prepared.body, &mut headers);
            if prepared.endpoint.ends_with("/responses/compact") {
                headers.retain(|h| !h.name.eq_ignore_ascii_case("accept"));
                headers.push(header("accept", "application/json"));
            }
            if prepared.endpoint.ends_with("/responses/compact")
                || prepared.body["input"]
                    .as_array()
                    .is_some_and(|items| super::openai::compaction::is_window(items))
            {
                headers.push(header("x-codex-beta-features", "remote_compaction_v2"));
            }
            Ok(AuthenticatedRequest {
                endpoint: prepared.endpoint,
                body: prepared.body,
                headers,
                updated_credential: needs_persistence
                    .then(|| serde_json::to_string(&credential))
                    .transpose()?,
            })
        })
    }
}

fn codex_headers(token: &str, account_id: Option<&str>, version: &str) -> Vec<HeaderPair> {
    let mut headers = vec![
        header("accept", "text/event-stream"),
        header("content-type", "application/json"),
        header("authorization", format!("Bearer {token}")),
        header("openai-beta", "responses=experimental"),
        header("originator", CODEX_ORIGINATOR),
        header("user-agent", codex_user_agent(version)),
    ];
    if let Some(account_id) = account_id {
        headers.push(header("chatgpt-account-id", account_id));
    }
    headers
}

// Keep routing hints stable across HTTP and WebSocket reconnects. The runtime's
// cache key already binds installation, principal, account and conversation;
// neither credentials nor provider response IDs belong in session headers.

fn session_headers(body: &Value, headers: &mut Vec<HeaderPair>) {
    if let Some(scope) = body
        .get("prompt_cache_key")
        .and_then(Value::as_str)
        .filter(|key| {
            !key.is_empty()
                && key.len() <= 128
                && key
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    {
        for name in ["session-id", "x-session-id", "x-session-affinity"] {
            headers.push(header(name, scope));
        }
    }
}

fn header(name: impl Into<String>, value: impl Into<String>) -> HeaderPair {
    HeaderPair {
        name: name.into(),
        value: value.into(),
    }
}

async fn start_device_oauth(
    client: &crate::providers::data::AdapterClient,
    enterprise_domain: Option<&str>,
) -> anyhow::Result<OAuthDeviceAuthorization> {
    reject_custom_domain(enterprise_domain)?;
    let response = client
        .post(DEVICE_CODE_ENDPOINT)
        .header("accept", "application/json")
        .json(&serde_json::json!({"client_id": CLIENT_ID}))
        .send()
        .await?;
    let expires_at = SystemTime::now() + Duration::from_secs(DEVICE_AUTHORIZATION_SECONDS);
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("OpenAI Codex device authorization returned HTTP {status}")
    }
    let state = DeviceState {
        device_auth_id: required_string(&raw, "device_auth_id")?,
        user_code: required_string(&raw, "user_code")?,
        expires_at,
    };
    Ok(OAuthDeviceAuthorization {
        verification_uri: DEVICE_VERIFICATION_URI.to_owned(),
        user_code: state.user_code.clone(),
        expires_in_seconds: DEVICE_AUTHORIZATION_SECONDS,
        poll_interval_seconds: raw
            .get("interval")
            .and_then(|value| value.as_u64().or_else(|| value.as_str()?.parse().ok()))
            .unwrap_or(5)
            .clamp(1, DEVICE_AUTHORIZATION_SECONDS),
        state: serde_json::to_string(&LoginState::Device(state))?,
        enterprise_domain: None,
    })
}

async fn start_browser_oauth(
    enterprise_domain: Option<&str>,
) -> anyhow::Result<OAuthDeviceAuthorization> {
    reject_custom_domain(enterprise_domain)?;
    let listener = match TcpListener::bind("127.0.0.1:1455").await {
        Ok(listener) => listener,
        Err(_) => TcpListener::bind("127.0.0.1:1457").await.map_err(|error| {
            anyhow::anyhow!("OpenAI OAuth callback ports are unavailable: {error}")
        })?,
    };
    let port = listener.local_addr()?.port();
    let redirect_uri = format!("http://localhost:{port}{BROWSER_CALLBACK_PATH}");
    let state = random_oauth_token(32);
    let verifier = random_oauth_token(48);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = url::Url::parse(BROWSER_AUTHORIZATION_ENDPOINT)?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", CLIENT_ID)
        .append_pair("redirect_uri", &redirect_uri)
        .append_pair("scope", BROWSER_SCOPE)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("id_token_add_organizations", "true")
        .append_pair("codex_cli_simplified_flow", "true")
        .append_pair("state", &state)
        .append_pair("originator", CODEX_ORIGINATOR);
    let authorization = OAuthDeviceAuthorization {
        verification_uri: url.into(),
        user_code: String::new(),
        expires_in_seconds: BROWSER_AUTHORIZATION_SECONDS,
        poll_interval_seconds: 1,
        state: serde_json::to_string(&LoginState::Browser(BrowserState {
            state: state.clone(),
            verifier,
            redirect_uri,
        }))?,
        enterprise_domain: None,
    };
    let deadline =
        tokio::time::Instant::now() + Duration::from_secs(BROWSER_AUTHORIZATION_SECONDS);
    browser_callbacks()
        .lock()
        .map_err(|_| anyhow::anyhow!("OpenAI OAuth callback state is unavailable"))?
        .insert(state, (listener, deadline));
    Ok(authorization)
}

async fn finish_device_oauth(
    client: &crate::providers::data::AdapterClient,
    authorization: &OAuthDeviceAuthorization,
    state: DeviceState,
) -> anyhow::Result<StoredCredential> {
    let deadline = tokio::time::Instant::now()
        + state
            .expires_at
            .duration_since(SystemTime::now())
            .unwrap_or_default();
    let interval = Duration::from_secs(authorization.poll_interval_seconds);
    let code = loop {
        tokio::time::sleep_until(deadline.min(tokio::time::Instant::now() + interval)).await;
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "OpenAI Codex device authorization expired"
        );
        let response = client
            .post(DEVICE_TOKEN_ENDPOINT)
            .header("accept", "application/json")
            .json(&serde_json::json!({
                "device_auth_id": state.device_auth_id,
                "user_code": state.user_code,
            }))
            .send_before(deadline, "OpenAI Codex device authorization expired")
            .await?;
        if matches!(response.status().as_u16(), 403 | 404) {
            continue;
        }
        let status = response.status();
        let raw = read_bounded_json(response).await?;
        if !status.is_success() {
            if raw.pointer("/error/code").and_then(Value::as_str)
                == Some("deviceauth_authorization_pending")
            {
                continue;
            }
            anyhow::bail!("OpenAI Codex device token polling returned HTTP {status}")
        }
        break DeviceCode {
            authorization_code: required_string(&raw, "authorization_code")?,
            code_verifier: required_string(&raw, "code_verifier")?,
        };
    };
    exchange_code(client, code).await
}

fn browser_callbacks() -> &'static Mutex<HashMap<String, BrowserCallback>> {
    static CALLBACKS: OnceLock<Mutex<HashMap<String, BrowserCallback>>> = OnceLock::new();
    CALLBACKS.get_or_init(|| Mutex::new(HashMap::new()))
}

fn random_oauth_token(length: usize) -> String {
    let mut bytes = vec![0_u8; length];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

fn reject_custom_domain(domain: Option<&str>) -> anyhow::Result<()> {
    if domain.is_some_and(|domain| !domain.trim().is_empty()) {
        anyhow::bail!("OpenAI Codex does not support a custom OAuth domain")
    }
    Ok(())
}

type BrowserCallback = (TcpListener, tokio::time::Instant);

#[derive(Serialize, Deserialize)]
enum LoginState {
    Device(DeviceState),
    Browser(BrowserState),
}

#[derive(Serialize, Deserialize)]
struct DeviceState {
    device_auth_id: String,
    user_code: String,
    expires_at: SystemTime,
}

#[derive(Serialize, Deserialize)]
struct BrowserState {
    state: String,
    verifier: String,
    redirect_uri: String,
}

struct DeviceCode {
    authorization_code: String,
    code_verifier: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredCredential {
    kind: String,
    access_token: String,
    refresh_token: String,
    expires_at: i64,
    account_id: Option<String>,
    email: Option<String>,
}

async fn exchange_code(
    client: &crate::providers::data::AdapterClient,
    code: DeviceCode,
) -> anyhow::Result<StoredCredential> {
    exchange_authorization_code(
        client,
        &code.authorization_code,
        &code.code_verifier,
        DEVICE_REDIRECT_URI,
    )
    .await
}

async fn exchange_browser_code(
    client: &crate::providers::data::AdapterClient,
    state: &BrowserState,
    code: &str,
) -> anyhow::Result<StoredCredential> {
    exchange_authorization_code(client, code, &state.verifier, &state.redirect_uri).await
}

async fn exchange_authorization_code(
    client: &crate::providers::data::AdapterClient,
    code: &str,
    verifier: &str,
    redirect_uri: &str,
) -> anyhow::Result<StoredCredential> {
    let response = client
        .post(TOKEN_ENDPOINT)
        .header("accept", "application/json")
        .form(&[
            ("grant_type", "authorization_code"),
            ("client_id", CLIENT_ID),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect_uri),
        ])
        .send()
        .await?;
    token_response(client, response, None)
        .await
        .map(|(credential, _)| credential)
}

/// Returns whether an exchanged token still needs caller-side persistence.
async fn fresh_credential(
    client: &crate::providers::data::AdapterClient,
    stored: &str,
) -> anyhow::Result<(StoredCredential, bool)> {
    let credential: StoredCredential = serde_json::from_str(stored)
        .map_err(|_| anyhow::anyhow!("OpenAI Codex credential is not a valid OAuth bundle"))?;
    if credential.kind != "openai_codex_oauth" {
        anyhow::bail!("OpenAI Codex credential has the wrong type")
    }
    if credential.expires_at > unix_time() + 300 {
        return Ok((credential, false));
    }
    let response = client
        .post(TOKEN_ENDPOINT)
        .current()
        .header("accept", "application/json")
        .form(&[
            ("grant_type", "refresh_token"),
            ("refresh_token", credential.refresh_token.as_str()),
            ("client_id", CLIENT_ID),
        ])
        .send()
        .await?;
    token_response(client, response, Some(&credential)).await
}

async fn token_response(
    client: &crate::providers::data::AdapterClient,
    response: reqwest::Response,
    previous: Option<&StoredCredential>,
) -> anyhow::Result<(StoredCredential, bool)> {
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("OpenAI Codex token exchange returned HTTP {status}")
    }
    let access_token = required_string(&raw, "access_token")?;
    let claims = jwt_claims(&access_token);
    let credential = StoredCredential {
        kind: "openai_codex_oauth".to_owned(),
        refresh_token: raw
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|token| !token.trim().is_empty())
            .map(str::to_owned)
            .or_else(|| previous.map(|credential| credential.refresh_token.clone()))
            .ok_or_else(|| anyhow::anyhow!("OpenAI Codex token response omitted refresh_token"))?,
        expires_at: unix_time().saturating_add(
            raw.get("expires_in")
                .and_then(Value::as_i64)
                .unwrap_or(3600),
        ),
        account_id: claims
            .as_ref()
            .and_then(|claims| claims.pointer("/https:~1~1api.openai.com~1auth/chatgpt_account_id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .or_else(|| previous.and_then(|credential| credential.account_id.clone())),
        email: token_email(&raw, claims.as_ref())
            .or_else(|| previous.and_then(|credential| credential.email.clone())),
        access_token,
    };
    let saved = client
        .token_received(serde_json::to_string(&credential)?)
        .await?;
    // Only return a rotation for later persistence when no callback saved it.
    Ok((credential, !saved))
}

/// The signed-in email. The access token keeps it under its profile claim;
/// only the id_token has it at the top level.
fn token_email(raw: &Value, access: Option<&Value>) -> Option<String> {
    let id = raw
        .get("id_token")
        .and_then(Value::as_str)
        .and_then(jwt_claims);
    id.as_ref()
        .and_then(|id| id.get("email"))
        .or_else(|| {
            access.and_then(|claims| {
                claims
                    .pointer("/https:~1~1api.openai.com~1profile/email")
                    .or_else(|| claims.get("email"))
            })
        })
        .and_then(Value::as_str)
        .filter(|email| !email.is_empty())
        .map(str::to_owned)
}

fn jwt_claims(token: &str) -> Option<Value> {
    let payload = token.split('.').nth(1)?;
    let bytes = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload)
        .ok()?;
    serde_json::from_slice(&bytes).ok()
}

async fn discover_remote(
    client: &super::data::AdapterClient,
    credential: &StoredCredential,
) -> anyhow::Result<ProviderRemoteState> {
    let mut request = client
        .get(MODELS_ENDPOINT)
        .query(&[("client_version", CODEX_CLIENT_VERSION)])
        .header("accept", "application/json")
        .header(
            "authorization",
            format!("Bearer {}", credential.access_token),
        )
        .header("originator", CODEX_ORIGINATOR)
        .header("user-agent", codex_user_agent(CODEX_CLIENT_VERSION));
    if let Some(account_id) = &credential.account_id {
        request = request.header("chatgpt-account-id", account_id);
    }
    let response = request.send().await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("OpenAI Codex model discovery returned HTTP {status}")
    }
    let mut usage_request = client
        .get(USAGE_ENDPOINT)
        .header("accept", "application/json")
        .header(
            "authorization",
            format!("Bearer {}", credential.access_token),
        )
        .header("origin", "https://chatgpt.com")
        .header("referer", "https://chatgpt.com/")
        .header("originator", CODEX_ORIGINATOR)
        .header("user-agent", codex_user_agent(CODEX_CLIENT_VERSION));
    if let Some(account_id) = &credential.account_id {
        usage_request = usage_request.header("chatgpt-account-id", account_id);
    }
    let usage = match usage_request.send().await {
        Ok(response) if response.status().is_success() => read_bounded_json(response).await.ok(),
        _ => None,
    };
    let codex_usage = usage.as_ref().map(|raw| crate::providers::adapter::CodexUsage {
        observed_at_millis: crate::providers::usage_reporting::now_millis(),
        verified: quota::verified_allowance(raw, credential.account_id.as_deref()),
    });
    let parsed_usage = usage.as_ref().and_then(|raw| quota::parse(raw).ok());
    let mut models = parse_models(&raw)?;
    enrich_model_metadata(
        client,
        &mut models,
        ModelMetadataSource::new("https://models.dev/api.json", "openai"),
    )
    .await;
    Ok(ProviderRemoteState {
        models,
        subscription_quota: parsed_usage
            .as_ref()
            .and_then(|usage| usage.subscription.clone())
            .map(quota_contract::Status::Available)
            .unwrap_or(quota_contract::Status::Unavailable),
        payg: parsed_usage
            .and_then(|usage| usage.payg)
            .map(super::payg::Status::Available)
            .unwrap_or(super::payg::Status::Unavailable),
        account_label: credential.email.clone().filter(|value| !value.is_empty()),
        updated_credential: None,
        codex_usage,
    })
}

fn parse_models(raw: &Value) -> anyhow::Result<Vec<Model>> {
    let entries = raw
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("OpenAI Codex catalog has no models array"))?;
    let mut models = Vec::new();
    // Codex ChatGPT OAuth includes subscription-only models. The API-key
    // eligibility flag must not exclude them from this adapter.
    for entry in entries
        .iter()
        .filter(|entry| entry.get("visibility").and_then(Value::as_str) != Some("hide"))
    {
        let id = entry
            .get("slug")
            .or_else(|| entry.get("id"))
            .and_then(Value::as_str)
            .filter(|id| !id.trim().is_empty() && *id == id.trim())
            .ok_or_else(|| anyhow::anyhow!("OpenAI Codex catalog contains an invalid model ID"))?;
        if matches!(id, IMAGE_MODEL_ID | TRANSCRIPTION_MODEL_ID) {
            continue;
        }
        let name = entry
            .get("display_name")
            .and_then(Value::as_str)
            .unwrap_or(id);
        let mut capabilities = capabilities_from_metadata(entry, ModelProtocol::OpenAiResponses);
        fast::capabilities(entry, &mut capabilities);
        let variants = capabilities
            .reasoning
            .value()
            .map(|reasoning| {
                let mut variants = vec![ThinkingVariant::Default];
                variants.extend(reasoning.variants.iter().copied());
                variants
            })
            .unwrap_or_else(|| vec![ThinkingVariant::Default]);
        models.push(Model {
            name: name.to_owned(),
            id: id.to_owned(),
            endpoint: RESPONSES_ENDPOINT.to_owned(),
            protocol: ModelProtocol::OpenAiResponses,
            thinking_variants: variants,
            // The Codex Responses route accepts "required" without a catalog flag.
            supports_forced_tool_choice: entry
                .get("supports_forced_tool_choice")
                .and_then(Value::as_bool)
                .unwrap_or(true),
            operations: vec![super::ProviderOperation::Conversation],
            capabilities,
            metadata: entry.clone(),
        });
    }
    if models.is_empty() {
        anyhow::bail!("OpenAI Codex catalog returned no visible Codex models")
    }
    // Media operations are catalog entries too. Appended last so the first chat
    // model stays the provider default.
    models.push(media_model(
        IMAGE_MODEL_ID,
        "GPT Image 2",
        IMAGES_ENDPOINT,
        super::ProviderOperation::ImageGeneration,
    ));
    models.push(media_model(
        TRANSCRIPTION_MODEL_ID,
        "ChatGPT Transcribe",
        TRANSCRIBE_ENDPOINT,
        super::ProviderOperation::Transcription,
    ));
    Ok(models)
}

fn media_model(id: &str, name: &str, endpoint: &str, operation: super::ProviderOperation) -> Model {
    Model {
        name: name.to_owned(),
        id: id.to_owned(),
        endpoint: endpoint.to_owned(),
        protocol: ModelProtocol::OpenAiResponses,
        thinking_variants: vec![ThinkingVariant::Default],
        supports_forced_tool_choice: false,
        operations: vec![operation],
        capabilities: Default::default(),
        metadata: serde_json::json!({}),
    }
}

fn required_string(raw: &Value, key: &str) -> anyhow::Result<String> {
    raw.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("OpenAI response omitted {key}"))
}

fn unix_time() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_email_comes_from_the_id_token_or_the_access_token_profile() {
        use serde_json::json;
        let jwt = |claims: Value| format!("h.{}.s", URL_SAFE_NO_PAD.encode(claims.to_string()));
        let access = json!({"https://api.openai.com/profile": {"email": "a@example.com"}});
        let raw = json!({"access_token": jwt(access.clone())});
        assert_eq!(
            token_email(&raw, Some(&access)).as_deref(),
            Some("a@example.com")
        );
        let raw = json!({"id_token": jwt(json!({"email": "id@example.com"}))});
        assert_eq!(
            token_email(&raw, Some(&access)).as_deref(),
            Some("id@example.com")
        );
        assert_eq!(token_email(&json!({}), Some(&json!({}))), None);
    }
    use crate::providers::{ChatMessage, ChatRequest, ChatRole, ToolChoice};
    use serde_json::json;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn raw_request(port: u16, request: &str) -> String {
        let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        stream.write_all(request.as_bytes()).await.unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        response
    }

    #[tokio::test]
    async fn abandoned_browser_login_releases_pending_entry_and_port() {
        for _ in 0..2 {
            let authorization = start_browser_oauth(None).await.unwrap();
            let LoginState::Browser(state) = serde_json::from_str(&authorization.state).unwrap()
            else {
                panic!("browser state")
            };
            let port = url::Url::parse(&state.redirect_uri)
                .unwrap()
                .port()
                .unwrap();
            ADAPTER.abandon_oauth_flow(&authorization);
            assert!(!browser_callbacks()
                .lock()
                .unwrap()
                .contains_key(&state.state));
            let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .unwrap();
            drop(listener);
        }
    }

    #[tokio::test]
    async fn the_callback_port_ignores_stray_requests_until_the_matching_state_arrives() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut serving = tokio::spawn(crate::providers::oauth_callback::receive(
            listener,
            "right",
            BROWSER_CALLBACK_PATH,
        ));
        // A pre-connect that sends nothing must not block or end the sign-in.
        let _idle = tokio::net::TcpStream::connect(("127.0.0.1", port))
            .await
            .unwrap();
        for (request, status) in [
            ("GET /favicon.ico HTTP/1.1\r\n\r\n", "400"),
            ("GET /auth/callback HTTP/1.1\r\n\r\n", "400"),
            (
                "GET /auth/callback?code=x&state=wrong HTTP/1.1\r\n\r\n",
                "400",
            ),
            ("GET /auth/callback?state=right HTTP/1.1\r\n\r\n", "400"),
        ] {
            let response = raw_request(port, request).await;
            assert!(
                response.starts_with(&format!("HTTP/1.1 {status}")),
                "{request}: {response}"
            );
            assert!(!serving.is_finished(), "{request} ended the sign-in");
        }
        let response = raw_request(
            port,
            "GET /auth/callback?code=the-code&state=right HTTP/1.1\r\n\r\n",
        )
        .await;
        assert!(response.starts_with("HTTP/1.1 200"));
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(5), &mut serving)
                .await
                .unwrap()
                .unwrap(),
            Ok("the-code".to_owned())
        );
    }

    #[tokio::test]
    async fn the_callback_port_reports_an_oauth_error_for_the_matching_state() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let serving = tokio::spawn(crate::providers::oauth_callback::receive(
            listener,
            "right",
            BROWSER_CALLBACK_PATH,
        ));
        raw_request(
            port,
            "GET /auth/callback?error=access_denied&state=right HTTP/1.1\r\n\r\n",
        )
        .await;
        let result = tokio::time::timeout(Duration::from_secs(5), serving)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            result,
            Err("Provider authorization was rejected.".to_owned())
        );
    }

    #[tokio::test]
    async fn exchanged_tokens_reach_the_operation_before_fallible_discovery() {
        let database = crate::storage::db::Database::connect("sqlite::memory:")
            .await
            .unwrap();
        crate::providers::data::AdapterData::migrate(&database)
            .await
            .unwrap();
        let previous = StoredCredential {
            kind: "openai_codex_oauth".into(),
            access_token: "retired-access".into(),
            refresh_token: "retired-refresh".into(),
            expires_at: 0,
            account_id: Some("same-account".into()),
            email: None,
        };
        // Both the one-time authorization exchange and a same-account refresh
        // use token_response. Discovery has no transport and must fail locally.
        for previous in [None, Some(&previous)] {
            let received = std::sync::Arc::new(Mutex::new(None));
            let saved = received.clone();
            let client = crate::providers::data::AdapterClient::new(database.clone(), &ADAPTER)
                .with_token_received(move |token| {
                    *saved.lock().unwrap() = Some(token);
                    Box::pin(async { Ok(()) })
                });
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", listener.local_addr().unwrap());
            let server = tokio::spawn(async move {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = [0; 4096];
                assert!(socket.read(&mut request).await.unwrap() > 0);
                let body = r#"{"access_token":"new-access","refresh_token":"new-refresh","expires_in":3600}"#;
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            });
            let response = reqwest::get(url).await.unwrap();
            let (credential, needs_persistence) =
                token_response(&client, response, previous).await.unwrap();
            server.await.unwrap();
            assert!(!needs_persistence, "the callback already saved this token");
            let saved: StoredCredential =
                serde_json::from_str(received.lock().unwrap().as_ref().unwrap()).unwrap();
            assert_eq!(saved.access_token, "new-access");
            assert_eq!(saved.refresh_token, "new-refresh");
            assert_eq!(
                saved.account_id,
                previous.and_then(|value| value.account_id.clone())
            );
            assert!(discover_remote(&client, &credential).await.is_err());
            assert!(
                received.lock().unwrap().is_some(),
                "discovery failure cannot lose the exchanged token"
            );
        }
    }

    #[test]
    fn codex_requests_disable_response_storage() {
        let model = parse_models(&json!({"models":[{
            "slug":"gpt-test", "display_name":"GPT Test",
            "supported_in_api":true, "visibility":"list"
        }]}))
        .unwrap()
        .remove(0);
        let mut request = ChatRequest {
            operation_output_budget: None,
            cache_key: Some("scoped-test-cache".into()),
            realtime_call: None,
            realtime_text_only: false,
            provider_id: "openai".to_owned(),
            model_id: model.id.clone(),
            account_id: None,
            api_key: String::new(),
            messages: vec![ChatMessage::text(ChatRole::User, "hello")],
            thinking_variant: None,
            speed_variant: None,
            tools: vec![],
            tool_choice: ToolChoice::Auto,
        };

        let prepared = OpenAICodexAdapter
            .prepare_request(&model, &request, true)
            .unwrap();

        assert_eq!(prepared.body["prompt_cache_key"], "scoped-test-cache");
        let wire = serde_json::to_value(&request).unwrap();
        assert!(wire.get("cache_key").is_none());
        let mut hostile = wire;
        hostile["cache_key"] = json!("caller-supplied-key");
        assert!(serde_json::from_value::<ChatRequest>(hostile)
            .unwrap()
            .cache_key
            .is_none());
        assert_eq!(prepared.body["store"], Value::Bool(false));
        assert_eq!(prepared.body["parallel_tool_calls"], Value::Bool(true));
        assert_eq!(
            prepared.body["include"],
            json!(["reasoning.encrypted_content"])
        );
        assert_eq!(prepared.body["text"], json!({"verbosity":"low"}));
        assert!(prepared.body.get("max_output_tokens").is_none());

        let headers = codex_headers("token", Some("account"), CODEX_CLIENT_VERSION);
        assert!(headers.iter().any(|header| {
            header.name == "openai-beta" && header.value == "responses=experimental"
        }));
        assert!(headers
            .iter()
            .any(|header| { header.name == "chatgpt-account-id" && header.value == "account" }));

        request.tools.push(ToolDefinition {
            name: "inspect".into(),
            description: "Read a file".into(),
            parameters: json!({"type":"object","properties":{}}),
        });
        request.tool_choice = ToolChoice::Required;
        for (parallel, forced) in [
            (true, None),
            (false, None),
            (true, Some(false)),
            (false, Some(true)),
        ] {
            let mut entry = json!({
                "slug": request.model_id,
                "supports_parallel_tool_calls": parallel,
            });
            if let Some(forced) = forced {
                entry["supports_forced_tool_choice"] = Value::Bool(forced);
            }
            let model = parse_models(&json!({"models": [entry]})).unwrap().remove(0);
            let prepared = OpenAICodexAdapter.prepare_request(&model, &request, true);
            if forced == Some(false) {
                assert!(prepared.is_err());
            } else {
                let body = prepared.unwrap().body;
                assert_eq!(body["tool_choice"], "required");
                assert_eq!(body["parallel_tool_calls"], parallel);
            }
        }
    }

    #[test]
    fn session_affinity_is_stable_scoped_and_never_uses_auth_or_response_ids() {
        let collect = |body: Value, token: &str| {
            let mut headers = codex_headers(token, Some("account"), CODEX_CLIENT_VERSION);
            session_headers(&body, &mut headers);
            headers
                .into_iter()
                .filter(|h| {
                    ["session-id", "x-session-id", "x-session-affinity"].contains(&h.name.as_str())
                })
                .map(|h| (h.name, h.value))
                .collect::<Vec<_>>()
        };
        let body = json!({"prompt_cache_key":"opaque-account-chat-a", "input":[]});
        let first = collect(body.clone(), "first-private-token");
        assert_eq!(first.len(), 3);
        assert!(first
            .iter()
            .all(|(_, value)| value == "opaque-account-chat-a"));
        let mut next = body;
        next["input"] = json!([{"role":"user","content":"follow-up"}]);
        next["previous_response_id"] = json!("private-response");
        assert_eq!(first, collect(next, "rotated-private-token"));
        assert_ne!(
            first,
            collect(
                json!({"prompt_cache_key":"opaque-account-chat-b"}),
                "first-private-token"
            )
        );
        for key in [
            Value::Null,
            json!(""),
            json!("x\r\nAuthorization: secret"),
            json!("x".repeat(129)),
            json!("🔑"),
        ] {
            assert!(collect(
                json!({"prompt_cache_key":key, "previous_response_id":"not-a-session"}),
                "secret"
            )
            .is_empty());
        }
    }

    #[test]
    fn subscription_catalog_keeps_non_api_models_and_honors_visibility() {
        let raw = json!({"models":[
            {"slug":"subscription-only", "visibility":"list", "supported_in_api":false},
            {"slug":"future-model", "visibility":"list", "supported_in_api":true},
            {"slug":"hidden-model", "visibility":"hide", "supported_in_api":true}
        ]});
        let models = parse_models(&raw).unwrap();
        assert_eq!(
            models
                .iter()
                .map(|model| model.id.as_str())
                .collect::<Vec<_>>(),
            vec![
                "subscription-only",
                "future-model",
                "gpt-image-2",
                "chatgpt-transcribe"
            ]
        );
        assert_eq!(models[0].metadata["supported_in_api"], false);
        assert!(parse_models(&json!({"models":[]})).is_err());
        assert!(parse_models(&json!({"error":"not a catalog"})).is_err());
        assert!(parse_models(&json!({"models":[{"slug":"valid"}, {"slug":42}]})).is_err());
    }

    #[test]
    fn catalog_declares_media_operations_on_their_own_entries() {
        use crate::providers::ProviderOperation::{Conversation, ImageGeneration, Transcription};
        let models = parse_models(&json!({"models": [
            {"slug": "gpt-test"},
            {"slug": "gpt-image-2"},
            {"id": "chatgpt-transcribe"},
        ]}))
        .unwrap();
        let declared: Vec<_> = models
            .iter()
            .map(|model| (model.id.as_str(), model.operations.clone()))
            .collect();
        assert_eq!(
            declared,
            vec![
                ("gpt-test", vec![Conversation]),
                ("gpt-image-2", vec![ImageGeneration]),
                ("chatgpt-transcribe", vec![Transcription]),
            ]
        );
        assert_eq!(models[1].endpoint, IMAGES_ENDPOINT);
        assert_eq!(models[2].endpoint, TRANSCRIBE_ENDPOINT);
    }

    #[tokio::test]
    async fn cold_authentication_needs_no_release_cache_or_public_requests() {
        let database = crate::storage::db::Database::connect("sqlite::memory:")
            .await
            .unwrap();
        let client = crate::providers::data::AdapterClient::new(database, &ADAPTER);
        let credential = StoredCredential {
            kind: "openai_codex_oauth".into(),
            access_token: "fixture-token".into(),
            refresh_token: "refresh".into(),
            expires_at: i64::MAX,
            account_id: Some("account".into()),
            email: None,
        };
        let model = parse_models(&json!({"models":[{"slug":"gpt-5","visibility":"list"}]}))
            .unwrap()
            .remove(0);
        let authenticated = ADAPTER
            .authenticate(
                &client,
                &model,
                PreparedRequest {
                    endpoint: RESPONSES_ENDPOINT.into(),
                    body: json!({}),
                },
                &serde_json::to_string(&credential).unwrap(),
            )
            .await
            .unwrap();
        assert!(
            authenticated
                .headers
                .iter()
                .any(|header| header.name == "authorization"
                    && header.value == "Bearer fixture-token")
        );
        assert!(authenticated
            .headers
            .iter()
            .any(|header| header.name == "user-agent"
                && header.value == codex_user_agent(CODEX_CLIENT_VERSION)));
    }

    #[test]
    fn responses_use_the_same_codex_identity_as_discovery() {
        let headers = codex_headers("fixture-token", None, CODEX_CLIENT_VERSION);
        assert!(headers
            .iter()
            .any(|header| header.name == "originator" && header.value == CODEX_ORIGINATOR));
        assert!(headers.iter().any(|header| header.name == "user-agent"
            && header.value == codex_user_agent(CODEX_CLIENT_VERSION)));
        assert_eq!(
            codex_user_agent(CODEX_CLIENT_VERSION),
            "codex_cli_rs/0.153.4"
        );
    }

    #[test]
    fn parses_account_catalog_without_an_allowlist() {
        let models = parse_models(&json!({"models":[{
            "slug":"future-codex", "display_name":"Future Codex",
            "supported_in_api":true, "visibility":"list",
            "supported_reasoning_levels":[{"effort":"low"},{"effort":"high"}]
        }]}))
        .unwrap();
        assert_eq!(models[0].id, "future-codex");
        assert_eq!(models[0].protocol, ModelProtocol::OpenAiResponses);
        assert!(models[0].thinking_variants.contains(&ThinkingVariant::High));
    }
}
