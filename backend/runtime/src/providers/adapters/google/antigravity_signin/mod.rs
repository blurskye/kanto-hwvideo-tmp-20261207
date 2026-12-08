//! Native Google Antigravity subscription adapter.
pub(super) use super::*;

mod quota;

use super::{
    code_assist, google, ChatRequest, ChatResponse, HeaderPair, Model, PreparedRequest, Provider,
    ProviderAdapter, ProviderCapability, ProviderStreamParser, ToolDefinition,
};
use serde_json::Value;

use {
    super::{
        discovery::{capabilities_from_metadata, read_bounded_json},
        quota as quota_contract, AuthenticatedRequest, ModelProtocol, OAuthConnection,
        OAuthDeviceAuthorization, ProviderFuture, ProviderRemoteState, ThinkingVariant,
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

const CLIENT_ID: &str = "ci-placeholder.apps.googleusercontent.com";
const CLIENT_SECRET: &str = "GOCSPX-ci-placeholder";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REDIRECT_URI: &str = "http://localhost:51121/oauth-callback";
const SCOPES: &str = "https://www.googleapis.com/auth/cloud-platform https://www.googleapis.com/auth/userinfo.email https://www.googleapis.com/auth/userinfo.profile https://www.googleapis.com/auth/cclog https://www.googleapis.com/auth/experimentsandconfigs";
const PROD: &str = "https://cloudcode-pa.googleapis.com";
const DAILY: &str = "https://daily-cloudcode-pa.googleapis.com";

pub use kanto_contracts::providers::inventory::GOOGLE as CONFIG;
pub static ADAPTER: AntigravitySubscriptionAdapter = AntigravitySubscriptionAdapter;

pub struct AntigravitySubscriptionAdapter;
impl ProviderAdapter for AntigravitySubscriptionAdapter {
    fn connection_method(&self) -> &'static str {
        "antigravity_signin"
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

    fn start_oauth<'a>(
        &'a self,
        _: &'a crate::providers::data::AdapterClient,
        _: Option<&'a str>,
    ) -> ProviderFuture<'a, OAuthDeviceAuthorization> {
        Box::pin(async move { start_login().await })
    }

    fn abandon_oauth_flow(&self, authorization: &OAuthDeviceAuthorization) {
        if let Ok(state) = serde_json::from_str::<LoginState>(&authorization.state) {
            callbacks()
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
            let receiver = callbacks()
                .lock()
                .map_err(|_| anyhow::anyhow!("Antigravity callback state unavailable"))?
                .remove(&state.state)
                .ok_or_else(|| anyhow::anyhow!("Antigravity callback no longer pending"))?;
            let code = tokio::time::timeout(
                std::time::Duration::from_secs(authorization.expires_in_seconds),
                receiver,
            )
            .await
            .map_err(|_| anyhow::anyhow!("Antigravity authorization timed out"))??
            .map_err(anyhow::Error::msg)?;
            let mut credential = exchange(client, &code, &state.verifier).await?;
            initialize_account(client, &mut credential).await?;
            let serialized = serde_json::to_string(&credential)?;
            let remote = discover(client, &credential).await?;
            Ok(OAuthConnection {
                credential: serialized.clone(),
                account_label: credential
                    .email
                    .clone()
                    .unwrap_or_else(|| "Antigravity account".into()),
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
        stored: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            let mut credential: Credential = serde_json::from_str(stored)?;
            let changed = refresh(client, &mut credential).await?;
            let mut remote = discover(client, &credential).await?;
            if changed {
                remote.updated_credential = Some(serde_json::to_string(&credential)?);
            }
            Ok(remote)
        })
    }

    fn authenticate<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        model: &'a Model,
        prepared: PreparedRequest,
        stored: &'a str,
    ) -> ProviderFuture<'a, AuthenticatedRequest> {
        Box::pin(async move {
            let mut credential: Credential = serde_json::from_str(stored)?;
            let changed = refresh(client, &mut credential).await?;
            let stream = prepared.endpoint.contains(":streamGenerateContent");
            let mut request = prepared.body;
            request["sessionId"] = json!(random_id());
            let body = json!({"model": model.id, "userAgent": "antigravity", "requestType": "agent", "project": credential.project_id, "requestId": format!("agent-{}", random_id()), "request": request});
            Ok(AuthenticatedRequest {
                endpoint: format!(
                    "{DAILY}/v1internal:{}",
                    if stream {
                        "streamGenerateContent?alt=sse"
                    } else {
                        "generateContent"
                    }
                ),
                body,
                headers: auth_headers(&credential.access_token),
                updated_credential: changed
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
        google::ADAPTER.prepare_request(model, request, stream)
    }
    fn auth_headers(&self, _: &Model, stored: &str) -> anyhow::Result<Vec<HeaderPair>> {
        {
            let credential: Credential = serde_json::from_str(stored)?;
            return Ok(auth_headers(&credential.access_token));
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
            "antigravity-call",
        ))
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Credential {
    access_token: String,
    refresh_token: String,
    expires_at: i64,
    project_id: String,
    email: Option<String>,
}
impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential([PROTECTED])")
    }
}
#[derive(Serialize, Deserialize)]
struct LoginState {
    state: String,
    verifier: String,
}
type Callback = oneshot::Receiver<Result<String, String>>;
fn callbacks() -> &'static Mutex<HashMap<String, Callback>> {
    static C: OnceLock<Mutex<HashMap<String, Callback>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

async fn start_login() -> anyhow::Result<OAuthDeviceAuthorization> {
    let listener = TcpListener::bind("127.0.0.1:51121")
        .await
        .map_err(|e| anyhow::anyhow!("Antigravity callback port 51121 unavailable: {e}"))?;
    let state = random_id();
    let mut verifier_bytes = [0u8; 48];
    rand::rng().fill_bytes(&mut verifier_bytes);
    let verifier = URL_SAFE_NO_PAD.encode(verifier_bytes);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = url::Url::parse("https://accounts.google.com/o/oauth2/v2/auth")?;
    url.query_pairs_mut()
        .append_pair("access_type", "offline")
        .append_pair("client_id", CLIENT_ID)
        .append_pair("prompt", "consent")
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("response_type", "code")
        .append_pair("scope", SCOPES)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state);
    let (sender, receiver) = oneshot::channel();
    callbacks()
        .lock()
        .map_err(|_| anyhow::anyhow!("Antigravity callback state unavailable"))?
        .insert(state.clone(), receiver);
    let expected = state.clone();
    tokio::spawn(async move {
        let mut sender = sender;
        let result = tokio::select! {
            // The sign-in stopped waiting (replaced or ended): free the callback port.
            _ = sender.closed() => return,
            result = tokio::time::timeout(
                std::time::Duration::from_secs(300),
                receive_callback(listener, &expected),
            ) => match result {
                Ok(result) => result,
                Err(_) => {
                    callbacks().lock().unwrap_or_else(std::sync::PoisonError::into_inner)
                        .remove(&expected);
                    Err("Antigravity authorization timed out".into())
                }
            },
        };
        let _ = sender.send(result);
    });
    Ok(OAuthDeviceAuthorization {
        verification_uri: url.into(),
        user_code: String::new(),
        expires_in_seconds: 300,
        poll_interval_seconds: 1,
        state: serde_json::to_string(&LoginState { state, verifier })?,
        enterprise_domain: None,
    })
}

async fn receive_callback(listener: TcpListener, expected: &str) -> Result<String, String> {
    crate::providers::oauth_callback::receive(listener, expected, "/oauth-callback").await
}

async fn exchange(
    client: &crate::providers::data::AdapterClient,
    code: &str,
    verifier: &str,
) -> anyhow::Result<Credential> {
    let response = client
        .post(TOKEN_URL)
        .form(&[
            ("code", code),
            ("code_verifier", verifier),
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("redirect_uri", REDIRECT_URI),
            ("grant_type", "authorization_code"),
        ])
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Antigravity token exchange returned HTTP {status}")
    }
    Ok(Credential {
        access_token: required(&raw, "access_token")?,
        refresh_token: required(&raw, "refresh_token")?,
        expires_at: token_expiry(&raw)?,
        project_id: String::new(),
        email: None,
    })
}

async fn refresh(
    client: &crate::providers::data::AdapterClient,
    c: &mut Credential,
) -> anyhow::Result<bool> {
    if c.expires_at > now().saturating_add(120) {
        return Ok(false);
    }
    let response = client
        .post(TOKEN_URL)
        .form(&[
            ("client_id", CLIENT_ID),
            ("client_secret", CLIENT_SECRET),
            ("refresh_token", c.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Antigravity token refresh returned HTTP {status}")
    };
    let expires_at = token_expiry(&raw)?;
    c.access_token = required(&raw, "access_token")?;
    if let Some(v) = raw.get("refresh_token").and_then(Value::as_str) {
        c.refresh_token = v.into()
    };
    c.expires_at = expires_at;
    // The rotated refresh token is saved before discovery, which can still fail. The
    // result says whether the caller must still persist it.
    let saved = client.token_received(serde_json::to_string(c)?).await?;
    Ok(!saved)
}

fn token_expiry(raw: &Value) -> anyhow::Result<i64> {
    const MAX_TOKEN_LIFETIME_SECONDS: i64 = 24 * 60 * 60;
    let seconds = match raw.get("expires_in") {
        Some(value) => value
            .as_i64()
            .filter(|seconds| (1..=MAX_TOKEN_LIFETIME_SECONDS).contains(seconds))
            .ok_or_else(|| anyhow::anyhow!("Antigravity token response has an invalid lifetime"))?,
        None => 3600,
    };
    now()
        .checked_add(seconds)
        .ok_or_else(|| anyhow::anyhow!("Antigravity token expiry is out of range"))
}

async fn initialize_account(
    client: &crate::providers::data::AdapterClient,
    c: &mut Credential,
) -> anyhow::Result<()> {
    let info = client
        .get("https://www.googleapis.com/oauth2/v2/userinfo?alt=json")
        .bearer_auth(&c.access_token)
        .send()
        .await?;
    if info.status().is_success() {
        let raw = read_bounded_json(info).await?;
        c.email = raw.get("email").and_then(Value::as_str).map(str::to_owned)
    }
    let load = post(
        client,
        PROD,
        "loadCodeAssist",
        &c.access_token,
        json!({"metadata":{"ideType":"ANTIGRAVITY"}}),
    )
    .await?;
    c.project_id = code_assist::project_id(&load).unwrap_or_default();
    if c.project_id.is_empty() {
        let tier = code_assist::offered_tier(&load)?;
        let operation = post(
            client,
            DAILY,
            "onboardUser",
            &c.access_token,
            json!({
                "tier_id": tier,
                "metadata": {"ide_type":"ANTIGRAVITY", "ide_name":"antigravity"}
            }),
        )
        .await?;
        c.project_id = code_assist::wait_for_project(
            client,
            &format!("{DAILY}/v1internal"),
            auth_headers(&c.access_token),
            operation,
            Duration::from_secs(2),
            Duration::from_secs(10),
        )
        .await?;
    }
    Ok(())
}

async fn discover(
    client: &crate::providers::data::AdapterClient,
    c: &Credential,
) -> anyhow::Result<ProviderRemoteState> {
    let raw = post(
        client,
        PROD,
        "fetchAvailableModels",
        &c.access_token,
        json!({"project":c.project_id}),
    )
    .await?;
    let subscription_quota = quota::parse(&raw)
        .map(quota_contract::Status::Available)
        .unwrap_or(quota_contract::Status::Unavailable);
    let entries = raw
        .get("models")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("Antigravity catalog has no models"))?;
    let models = entries
        .iter()
        .map(|(id, data)| Model {
            name: data
                .get("displayName")
                .and_then(Value::as_str)
                .unwrap_or(id)
                .into(),
            id: id.clone(),
            endpoint: format!("{DAILY}/v1internal:generateContent"),
            protocol: ModelProtocol::OpenAiCompatible,
            thinking_variants: vec![ThinkingVariant::Default],
            supports_forced_tool_choice: false,
            operations: vec![
                kanto_contracts::providers::operations::ProviderOperation::Conversation,
            ],
            capabilities: capabilities_from_metadata(data, ModelProtocol::OpenAiCompatible),
            metadata: data.clone(),
        })
        .collect::<Vec<_>>();
    if models.is_empty() {
        anyhow::bail!("Antigravity returned no models")
    };
    Ok(ProviderRemoteState {
        models,
        subscription_quota,
        payg: super::payg::Status::Unavailable,
        account_label: c.email.clone().filter(|value| !value.is_empty()),
        updated_credential: None,
        codex_usage: None,
    })
}

async fn post(
    client: &crate::providers::data::AdapterClient,
    base: &str,
    method: &str,
    token: &str,
    body: Value,
) -> anyhow::Result<Value> {
    let response = client
        .post(format!("{base}/v1internal:{method}"))
        .headers(crate::providers::inference::headers_from_pairs(
            auth_headers(token),
        )?)
        .json(&body)
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Antigravity {method} returned HTTP {status}")
    };
    Ok(raw)
}
fn auth_headers(token: &str) -> Vec<HeaderPair> {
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
            value: "antigravity".into(),
        },
    ]
}
fn required(v: &Value, k: &str) -> anyhow::Result<String> {
    v.get(k)
        .and_then(Value::as_str)
        .filter(|x| !x.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("Antigravity response has no {k}"))
}
fn random_id() -> String {
    let mut b = [0u8; 16];
    rand::rng().fill_bytes(&mut b);
    URL_SAFE_NO_PAD.encode(b)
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

    #[tokio::test]
    async fn abandoned_login_releases_listener_and_pending_entry() {
        for _ in 0..2 {
            let authorization = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    match start_login().await {
                        Ok(authorization) => break authorization,
                        Err(_) => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                    }
                }
            })
            .await
            .unwrap();
            let state: LoginState = serde_json::from_str(&authorization.state).unwrap();
            ADAPTER.abandon_oauth_flow(&authorization);
            assert!(!callbacks().lock().unwrap().contains_key(&state.state));
        }
        let listener = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match TcpListener::bind("127.0.0.1:51121").await {
                    Ok(listener) => break listener,
                    Err(_) => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                }
            }
        })
        .await
        .unwrap();
        drop(listener);
    }

    use kanto_contracts::providers::metadata::AuthType;
    #[test]
    fn subscription_named() {
        assert_eq!(CONFIG.id, "google");
        assert!(matches!(
            CONFIG.method("antigravity_signin").unwrap().auth,
            AuthType::OAuth { .. }
        ));
    }

    fn parser() -> google::stream::GeminiStreamParser {
        google::stream::GeminiStreamParser::code_assist("antigravity-call")
    }

    #[test]
    fn truncated_text_without_a_finish_reason_is_not_completion() {
        let mut parser = parser();
        let events = parser
            .push("data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"partial answer\"}]}}]}}\n\n")
            .unwrap();
        assert_eq!(
            events,
            vec![ChatStreamEvent::Delta {
                text: "partial answer".into()
            }]
        );
        assert!(
            parser.finish().unwrap().is_empty(),
            "EOF must not synthesize a terminal event"
        );
    }

    #[test]
    fn function_call_without_a_finish_reason_does_not_complete() {
        let mut parser = parser();
        let input = "data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"functionCall\":{\"name\":\"write_file\",\"args\":{\"path\":\"proof\"}}}]}}]}}";
        assert!(parser.push(input).unwrap().is_empty());
        let mut events = parser.push("\n\n").unwrap();
        assert!(
            matches!(&events[0], ChatStreamEvent::ToolCall { call } if call.name == "write_file" && call.id.starts_with("antigravity-call-")),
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
        let mut parser = parser();
        let input = "data: {\"response\":{\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"answer\"}]},\"finishReason\":\"STOP\"}]}}";
        assert!(parser.push(input).unwrap().is_empty());
        assert!(parser.push("\n").unwrap().is_empty());
        assert!(parser.finish().unwrap().is_empty());
    }
}
