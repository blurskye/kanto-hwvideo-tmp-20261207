//! Kimi Coding adapter using Kimi Code's RFC 8628 device OAuth flow.
//!
//! This is intentionally distinct from Moonshot's API-key platform. Inference
//! and model discovery use the authenticated `api.kimi.com/coding` service.
pub(super) use super::*;

mod exported_tools;
mod quota;

use super::ModelProtocol;
use super::{
    protocols::{body_for_model, normalize_response, ProtocolStreamParser},
    ChatResponse, HeaderPair, Model, PreparedRequest, Provider, ProviderAdapter,
    ProviderCapability, ProviderStreamParser, ToolDefinition,
};
use serde_json::Value;

use super::{
    api_key::{enrich_model_metadata, ModelMetadataSource},
    discovery::{parse_openai_catalog, read_bounded_json},
    quota as quota_contract, AuthenticatedRequest, ExportedToolContext, ExportedToolResult,
    OAuthConnection, OAuthDeviceAuthorization, ProviderFuture, ProviderRemoteState,
};
use serde::{Deserialize, Serialize};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const INFERENCE_ENDPOINT: &str = "https://api.kimi.com/coding/v1/messages";
const MODELS_ENDPOINT: &str = "https://api.kimi.com/coding/v1/models";
const USAGE_ENDPOINT: &str = "https://api.kimi.com/coding/v1/usages";
const CLIENT_ID: &str = "17e5f671-d194-4dfb-9706-5516cb48c098";
const DEVICE_AUTHORIZATION_ENDPOINT: &str = "https://auth.kimi.com/api/oauth/device_authorization";
const TOKEN_ENDPOINT: &str = "https://auth.kimi.com/api/oauth/token";
const DEVICE_AUTHORIZATION_SECONDS: u64 = 900;

pub static ADAPTER: KimiCodingAdapter = KimiCodingAdapter;
pub use kanto_contracts::providers::inventory::MOONSHOTAI as CONFIG;

pub struct KimiCodingAdapter;

impl ProviderAdapter for KimiCodingAdapter {
    fn connection_method(&self) -> &'static str {
        "kimi_coding"
    }

    fn spec(&self) -> &'static Provider {
        &CONFIG
    }

    fn capabilities(&self) -> &'static [ProviderCapability] {
        &[
            ProviderCapability::ModelCatalog,
            ProviderCapability::ToolCalling,
            ProviderCapability::Reasoning,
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

    fn output_limit_field(&self, model: &Model) -> Option<&'static str> {
        crate::providers::response_budget::protocol_output_field(self.spec().id, model.protocol)
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &super::ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        Ok(PreparedRequest {
            endpoint: model.endpoint.clone(),
            body: body_for_model(model, request, self.connection_method(), stream)?,
        })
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
                "Kimi Coding returned an unsupported response"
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
        Box::pin(async move {
            if enterprise_domain.is_some_and(|domain| !domain.trim().is_empty()) {
                anyhow::bail!("Kimi Coding does not support a custom OAuth domain")
            }
            start_device_flow(client).await
        })
    }

    fn finish_oauth<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        authorization: OAuthDeviceAuthorization,
    ) -> ProviderFuture<'a, OAuthConnection> {
        Box::pin(async move {
            let credential = complete_device_flow(client, authorization).await?;
            connect_credential(client, credential).await
        })
    }

    fn refresh_remote<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        stored_credential: &'a str,
        _region: &'a str,
    ) -> ProviderFuture<'a, ProviderRemoteState> {
        Box::pin(async move {
            let (credential, rotated) = fresh_credential(client, stored_credential).await?;
            let mut remote =
                discover_remote(client, &credential.access_token, &credential.device_id).await?;
            if rotated {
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
            let (credential, rotated) = fresh_credential(client, stored_credential).await?;
            anyhow::ensure!(
                !credential.access_token.trim().is_empty(),
                "Kimi Coding credential is empty"
            );
            let mut headers = kimi_headers(&credential.access_token, &credential.device_id);
            headers.push(HeaderPair {
                name: "anthropic-version".to_owned(),
                value: "2023-06-01".to_owned(),
            });
            Ok(AuthenticatedRequest {
                endpoint: prepared.endpoint,
                body: prepared.body,
                headers,
                updated_credential: rotated
                    .then(|| serde_json::to_string(&credential))
                    .transpose()?,
            })
        })
    }
}

async fn connect_credential(
    client: &crate::providers::data::AdapterClient,
    credential: StoredCredential,
) -> anyhow::Result<OAuthConnection> {
    let credential_json = serde_json::to_string(&credential)?;
    client.token_received(credential_json.clone()).await?;
    let remote = discover_remote(client, &credential.access_token, &credential.device_id).await?;
    Ok(OAuthConnection {
        credential: credential_json,
        account_label: "Kimi Coding".to_owned(),
        remote,
    })
}

fn kimi_headers(token: &str, device_id: &str) -> Vec<HeaderPair> {
    let mut headers = [
        ("accept", "application/json".to_owned()),
        ("content-type", "application/json".to_owned()),
        ("user-agent", "KimiCLI/1.20.0 KantoBot/0.1".to_owned()),
        ("x-msh-platform", "kimi_cli".to_owned()),
        ("x-msh-version", "0.1".to_owned()),
        ("x-msh-device-name", "Kanto Bot".to_owned()),
        ("x-msh-device-model", std::env::consts::OS.to_owned()),
        ("x-msh-device-id", device_id.to_owned()),
    ]
    .into_iter()
    .map(|(name, value)| HeaderPair {
        name: name.to_owned(),
        value,
    })
    .collect::<Vec<_>>();
    if !token.trim().is_empty() {
        headers.push(HeaderPair {
            name: "authorization".to_owned(),
            value: format!("Bearer {token}"),
        });
    }
    headers
}

#[derive(Serialize, Deserialize)]
struct DeviceState {
    device_code: String,
    device_id: String,
    expires_at: SystemTime,
}

#[derive(Clone, Serialize, Deserialize)]
struct StoredCredential {
    kind: String,
    access_token: String,
    refresh_token: String,
    token_type: String,
    scope: String,
    expires_at: i64,
    device_id: String,
}

async fn start_device_flow(
    client: &crate::providers::data::AdapterClient,
) -> anyhow::Result<OAuthDeviceAuthorization> {
    let device_id = new_device_id();
    let response = client
        .post(DEVICE_AUTHORIZATION_ENDPOINT)
        .headers(reqwest_headers("", &device_id)?)
        .json(&serde_json::json!({"client_id": CLIENT_ID}))
        .send()
        .await?;
    let issued_at = SystemTime::now();
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Kimi device authorization returned HTTP {status}; upstream body withheld")
    }
    let device_code = required_string(&raw, "device_code")?;
    let verification_uri = raw
        .get("verification_uri_complete")
        .or_else(|| raw.get("verification_uri"))
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| anyhow::anyhow!("Kimi device response omitted verification URI"))?;
    let verification_uri = url::Url::parse(verification_uri)
        .map_err(|_| anyhow::anyhow!("Kimi device verification URI is invalid"))?;
    anyhow::ensure!(
        verification_uri.scheme() == "https"
            && verification_uri.host_str() == Some("auth.kimi.com")
            && verification_uri.port_or_known_default() == Some(443)
            && verification_uri.username().is_empty()
            && verification_uri.password().is_none(),
        "Kimi device verification URI must use the official sign-in origin"
    );
    let expires_in_seconds = raw
        .get("expires_in")
        .and_then(Value::as_u64)
        .unwrap_or(DEVICE_AUTHORIZATION_SECONDS)
        .min(DEVICE_AUTHORIZATION_SECONDS);
    Ok(OAuthDeviceAuthorization {
        verification_uri: verification_uri.to_string(),
        user_code: required_string(&raw, "user_code")?,
        expires_in_seconds,
        poll_interval_seconds: raw
            .get("interval")
            .and_then(Value::as_u64)
            .unwrap_or(5)
            .clamp(5, DEVICE_AUTHORIZATION_SECONDS),
        state: serde_json::to_string(&DeviceState {
            device_code,
            device_id,
            expires_at: issued_at + Duration::from_secs(expires_in_seconds),
        })?,
        enterprise_domain: None,
    })
}

async fn complete_device_flow(
    client: &crate::providers::data::AdapterClient,
    authorization: OAuthDeviceAuthorization,
) -> anyhow::Result<StoredCredential> {
    let state: DeviceState = serde_json::from_str(&authorization.state)?;
    let deadline = tokio::time::Instant::now()
        + state
            .expires_at
            .duration_since(SystemTime::now())
            .unwrap_or_default();
    let mut interval = authorization.poll_interval_seconds;
    loop {
        let next = tokio::time::Instant::now() + Duration::from_secs(interval);
        tokio::time::sleep_until(deadline.min(next)).await;
        anyhow::ensure!(
            tokio::time::Instant::now() < deadline,
            "Kimi device authorization expired"
        );
        let response = client
            .post(TOKEN_ENDPOINT)
            .headers(reqwest_headers("", &state.device_id)?)
            .json(&serde_json::json!({
                "client_id": CLIENT_ID,
                "device_code": state.device_code.as_str(),
                "grant_type": "urn:ietf:params:oauth:grant-type:device_code",
            }))
            .send_before(deadline, "Kimi device authorization expired")
            .await?;
        let status = response.status();
        let raw = read_bounded_json(response).await?;
        if let Some(error) = raw.get("error").and_then(Value::as_str) {
            match error {
                "authorization_pending" => continue,
                "slow_down" => {
                    interval = raw
                        .get("interval")
                        .and_then(Value::as_u64)
                        .unwrap_or(interval.saturating_add(5))
                        .max(interval.saturating_add(1))
                        .min(DEVICE_AUTHORIZATION_SECONDS);
                    continue;
                }
                "expired_token" => anyhow::bail!("Kimi device authorization expired"),
                "access_denied" => anyhow::bail!("Kimi device authorization was denied"),
                _ => {
                    anyhow::bail!("Kimi device authorization failed; upstream description withheld")
                }
            }
        }
        if !status.is_success() {
            anyhow::bail!("Kimi token endpoint returned HTTP {status}; upstream body withheld")
        }
        return credential_from_token_response(&raw, state.device_id, None);
    }
}

async fn fresh_credential(
    client: &crate::providers::data::AdapterClient,
    stored: &str,
) -> anyhow::Result<(StoredCredential, bool)> {
    let credential: StoredCredential = serde_json::from_str(stored)
        .map_err(|_| anyhow::anyhow!("Kimi Coding credential is not a valid OAuth bundle"))?;
    if credential.kind != "kimi_coding_oauth" {
        anyhow::bail!("Kimi Coding credential has the wrong type")
    }
    if credential.expires_at > unix_time() + 300 {
        return Ok((credential, false));
    }
    if credential.refresh_token.trim().is_empty() {
        anyhow::bail!("Kimi Coding OAuth token expired and has no refresh token")
    }
    let response = client
        .post(TOKEN_ENDPOINT)
        .current()
        .headers(oauth_headers(&credential.device_id)?)
        .form(&[
            ("client_id", CLIENT_ID),
            ("refresh_token", credential.refresh_token.as_str()),
            ("grant_type", "refresh_token"),
        ])
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() || raw.get("error").is_some() {
        anyhow::bail!("Kimi token refresh returned HTTP {status}")
    }
    let refreshed =
        credential_from_token_response(&raw, credential.device_id, Some(credential.refresh_token))?;
    // The rotated refresh token is saved before discovery, which can still fail. The
    // flag says whether the caller must still persist it.
    let saved = client
        .token_received(serde_json::to_string(&refreshed)?)
        .await?;
    Ok((refreshed, !saved))
}

fn credential_from_token_response(
    raw: &Value,
    device_id: String,
    previous_refresh_token: Option<String>,
) -> anyhow::Result<StoredCredential> {
    let expires_in = raw
        .get("expires_in")
        .and_then(Value::as_f64)
        .unwrap_or(3600.0) as i64;
    Ok(StoredCredential {
        kind: "kimi_coding_oauth".to_owned(),
        access_token: required_string(raw, "access_token")?,
        refresh_token: raw
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|token| !token.trim().is_empty())
            .map(str::to_owned)
            .or(previous_refresh_token)
            .unwrap_or_default(),
        token_type: raw
            .get("token_type")
            .and_then(Value::as_str)
            .unwrap_or("Bearer")
            .to_owned(),
        scope: raw
            .get("scope")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        expires_at: unix_time().saturating_add(expires_in.max(1)),
        device_id,
    })
}

async fn discover_remote(
    client: &crate::providers::data::AdapterClient,
    access_token: &str,
    device_id: &str,
) -> anyhow::Result<ProviderRemoteState> {
    let response = client
        .get(MODELS_ENDPOINT)
        .headers(reqwest_headers(access_token, device_id)?)
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Kimi Coding model discovery returned HTTP {status}")
    }
    let subscription_quota = match client
        .get(USAGE_ENDPOINT)
        .headers(reqwest_headers(access_token, device_id)?)
        .send()
        .await
    {
        Ok(response) if response.status().is_success() => read_bounded_json(response)
            .await
            .and_then(|raw| quota::parse(&raw))
            .map(quota_contract::Status::Available)
            .unwrap_or(quota_contract::Status::Unavailable),
        _ => quota_contract::Status::Unavailable,
    };
    let mut models =
        parse_openai_catalog(&raw, INFERENCE_ENDPOINT, ModelProtocol::AnthropicMessages)?;
    enrich_model_metadata(
        client,
        &mut models,
        ModelMetadataSource::new("https://models.dev/api.json", "kimi-for-coding"),
    )
    .await;
    Ok(ProviderRemoteState {
        models,
        subscription_quota,
        payg: crate::providers::payg::Status::Unavailable,
        account_label: None,
        updated_credential: None,
        codex_usage: None,
    })
}

fn oauth_headers(device_id: &str) -> anyhow::Result<reqwest::header::HeaderMap> {
    let mut headers = reqwest_headers("", device_id)?;
    headers.insert(
        reqwest::header::CONTENT_TYPE,
        reqwest::header::HeaderValue::from_static("application/x-www-form-urlencoded"),
    );
    Ok(headers)
}

fn reqwest_headers(token: &str, device_id: &str) -> anyhow::Result<reqwest::header::HeaderMap> {
    crate::providers::inference::headers_from_pairs(
        kimi_headers(token, device_id)
            .into_iter()
            .filter(|header| header.name != "authorization" || !token.is_empty())
            .collect(),
    )
}

fn required_string(raw: &Value, key: &str) -> anyhow::Result<String> {
    raw.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("Kimi response omitted {key}"))
}

fn unix_time() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs() as i64)
        .unwrap_or(0)
}

fn new_device_id() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or_default();
    format!("kanto-{}-{nanos:x}", std::process::id())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn initial_tokens_survive_discovery_failure() {
        let db = crate::storage::db::Database::connect("sqlite::memory:")
            .await
            .unwrap();
        let saved = std::sync::Arc::new(std::sync::Mutex::new(None));
        let received = saved.clone();
        let client = crate::providers::data::AdapterClient::new(db, &ADAPTER).with_token_received(
            move |token| {
                *received.lock().unwrap() = Some(token);
                Box::pin(async { Ok(()) })
            },
        );
        let credential = credential_from_token_response(
            &serde_json::json!({"access_token":"new-access", "refresh_token":"new-refresh", "expires_in":3600}),
            "device".into(), None,
        ).unwrap();
        assert!(connect_credential(&client, credential).await.is_err());
        let credential: StoredCredential =
            serde_json::from_str(saved.lock().unwrap().as_ref().unwrap()).unwrap();
        assert_eq!(credential.access_token, "new-access");
        assert_eq!(credential.refresh_token, "new-refresh");
    }
    use serde_json::json;

    #[test]
    fn discovers_unlisted_kimi_models_from_remote_payload() {
        let models = parse_openai_catalog(
            &json!({"data":[{"id":"future-kimi-code","name":"Future Kimi Code"}]}),
            INFERENCE_ENDPOINT,
            ModelProtocol::AnthropicMessages,
        )
        .unwrap();
        assert_eq!(models[0].id, "future-kimi-code");
        assert_eq!(models[0].name, "Future Kimi Code");
        assert_eq!(models[0].endpoint, INFERENCE_ENDPOINT);
    }

    #[test]
    fn device_authorization_headers_do_not_send_an_empty_bearer_token() {
        let headers = kimi_headers("", "device");
        assert!(!headers.iter().any(|header| header.name == "authorization"));
        assert!(headers
            .iter()
            .any(|header| header.name == "x-msh-device-id" && header.value == "device"));
    }

    #[test]
    fn serializes_refreshable_oauth_bundle() {
        let raw = json!({"access_token":"access","refresh_token":"refresh","expires_in":3600});
        let credential = credential_from_token_response(&raw, "device".into(), None).unwrap();
        let encoded = serde_json::to_string(&credential).unwrap();
        assert_eq!(
            serde_json::from_str::<StoredCredential>(&encoded)
                .unwrap()
                .refresh_token,
            "refresh"
        );
    }
}
