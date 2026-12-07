//! Native Grok CLI / xAI subscription OAuth adapter.
pub(super) use super::*;

mod exported_tools;

use super::{
    protocols::{body_for_model, normalize_response, ProtocolStreamParser},
    ChatRequest, ChatResponse, HeaderPair, Model, PreparedRequest, Provider, ProviderAdapter,
    ProviderCapability, ProviderStreamParser, ToolDefinition,
};

use super::{
    api_key::{enrich_model_metadata, ModelMetadataSource},
    discovery::{parse_openai_catalog, read_bounded_json},
    quota, AuthenticatedRequest, ExportedToolContext, ExportedToolResult, ModelProtocol,
    OAuthConnection, OAuthDeviceAuthorization, ProviderFuture, ProviderRemoteState,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::time::{SystemTime, UNIX_EPOCH};

const DISCOVERY_URL: &str = "https://auth.x.ai/.well-known/openid-configuration";
const CLIENT_ID: &str = "b1a00492-073a-47ea-816f-4c329264a828";
const SCOPE: &str = "openid profile email offline_access grok-cli:access api:access";
const API_BASE: &str = "https://cli-chat-proxy.grok.com/v1";
const CLIENT_VERSION: &str = "0.2.120";

pub use kanto_contracts::providers::inventory::XAI as CONFIG;

pub static ADAPTER: XaiSubscriptionAdapter = XaiSubscriptionAdapter;

pub struct XaiSubscriptionAdapter;

impl ProviderAdapter for XaiSubscriptionAdapter {
    fn connection_method(&self) -> &'static str {
        "subscription"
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
        arguments: &'a serde_json::Value,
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
        client: &'a crate::providers::data::AdapterClient,
        _: Option<&'a str>,
    ) -> ProviderFuture<'a, OAuthDeviceAuthorization> {
        Box::pin(async move {
            let discovery = oidc_discovery(client).await?;
            let response = client
                .post(&discovery.device_authorization_endpoint)
                .form(&[("client_id", CLIENT_ID), ("scope", SCOPE)])
                .send()
                .await?;
            let status = response.status();
            let raw = read_bounded_json(response).await?;
            if !status.is_success() {
                anyhow::bail!("xAI device authorization returned HTTP {status}")
            }
            let verification_uri = raw
                .get("verification_uri_complete")
                .or_else(|| raw.get("verification_uri"))
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("xAI device authorization has no verification URI"))?
                .to_owned();
            Ok(OAuthDeviceAuthorization {
                verification_uri,
                user_code: required(&raw, "user_code")?,
                expires_in_seconds: raw
                    .get("expires_in")
                    .and_then(Value::as_u64)
                    .unwrap_or(1800),
                poll_interval_seconds: raw
                    .get("interval")
                    .and_then(Value::as_u64)
                    .unwrap_or(5)
                    .max(5),
                state: serde_json::to_string(&PendingDevice {
                    device_code: required(&raw, "device_code")?,
                    token_endpoint: discovery.token_endpoint,
                })?,
                enterprise_domain: None,
            })
        })
    }

    fn finish_oauth<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        authorization: OAuthDeviceAuthorization,
    ) -> ProviderFuture<'a, OAuthConnection> {
        Box::pin(async move {
            let pending: PendingDevice = serde_json::from_str(&authorization.state)?;
            let mut interval = authorization.poll_interval_seconds;
            let deadline = now().saturating_add(authorization.expires_in_seconds as i64);
            let raw = loop {
                if now() >= deadline {
                    anyhow::bail!("xAI device authorization expired")
                }
                let response = client
                    .post(&pending.token_endpoint)
                    .form(&[
                        ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                        ("device_code", pending.device_code.as_str()),
                        ("client_id", CLIENT_ID),
                    ])
                    .send()
                    .await?;
                let status = response.status();
                let raw = read_bounded_json(response).await?;
                match raw.get("error").and_then(Value::as_str) {
                    Some("authorization_pending") => {}
                    Some("slow_down") => interval = interval.saturating_add(5),
                    Some("access_denied") => anyhow::bail!("xAI device authorization was denied"),
                    Some("expired_token") => anyhow::bail!("xAI device authorization expired"),
                    Some(_) => anyhow::bail!("xAI device authorization failed"),
                    None if status.is_success() => break raw,
                    None => anyhow::bail!("xAI token endpoint returned HTTP {status}"),
                }
                tokio::time::sleep(std::time::Duration::from_secs(interval)).await;
            };
            let credential = credential_from_token(&raw, pending.token_endpoint, None)?;
            let serialized = serde_json::to_string(&credential)?;
            let remote = discover_remote(client, &credential).await?;
            Ok(OAuthConnection {
                account_label: credential
                    .email
                    .clone()
                    .filter(|email| !email.is_empty())
                    .unwrap_or_else(|| "Grok account".into()),
                credential: serialized.clone(),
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
            let mut remote = discover_remote(client, &credential).await?;
            if changed {
                remote.updated_credential = Some(serde_json::to_string(&credential)?);
            }
            Ok(remote)
        })
    }

    fn authenticate<'a>(
        &'a self,
        client: &'a super::data::AdapterClient,
        _: &'a Model,
        prepared: PreparedRequest,
        stored: &'a str,
    ) -> ProviderFuture<'a, AuthenticatedRequest> {
        Box::pin(async move {
            let mut credential: Credential = serde_json::from_str(stored)?;
            let changed = refresh(client, &mut credential).await?;
            Ok(AuthenticatedRequest {
                endpoint: prepared.endpoint,
                body: prepared.body,
                headers: headers(&credential.access_token),
                updated_credential: changed
                    .then(|| serde_json::to_string(&credential))
                    .transpose()?,
            })
        })
    }

    fn output_limit_field(&self, model: &Model) -> Option<&'static str> {
        crate::providers::response_budget::protocol_output_field(self.spec().id, model.protocol)
    }

    fn prepare_request(
        &self,
        model: &Model,
        request: &ChatRequest,
        stream: bool,
    ) -> anyhow::Result<PreparedRequest> {
        Ok(PreparedRequest {
            endpoint: model.endpoint.clone(),
            body: body_for_model(model, request, self.connection_method(), stream)?,
        })
    }

    fn auth_headers(&self, _: &Model, stored: &str) -> anyhow::Result<Vec<HeaderPair>> {
        {
            let credential: Credential = serde_json::from_str(stored)?;
            return Ok(headers(&credential.access_token));
        }
    }

    fn parse_response(
        &self,
        model: &Model,
        raw: &serde_json::Value,
        tools: &[ToolDefinition],
    ) -> anyhow::Result<ChatResponse> {
        normalize_response(model.protocol, raw, tools)
    }

    fn stream_parser(
        &self,
        model: &Model,
        tools: Vec<ToolDefinition>,
    ) -> Box<dyn ProviderStreamParser> {
        Box::new(ProtocolStreamParser::new(model.protocol, tools))
    }
}

#[derive(Serialize, Deserialize)]
struct PendingDevice {
    device_code: String,
    token_endpoint: String,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Credential {
    access_token: String,
    refresh_token: String,
    token_endpoint: String,
    expires_at: i64,
    email: Option<String>,
    subject: Option<String>,
}

#[derive(Deserialize)]
struct Discovery {
    device_authorization_endpoint: String,
    token_endpoint: String,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential([PROTECTED])")
    }
}

async fn oidc_discovery(
    client: &crate::providers::data::AdapterClient,
) -> anyhow::Result<Discovery> {
    let response = client.get(DISCOVERY_URL).send().await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("xAI OAuth discovery returned HTTP {status}")
    }
    let discovery: Discovery = serde_json::from_value(raw)?;
    for endpoint in [
        &discovery.device_authorization_endpoint,
        &discovery.token_endpoint,
    ] {
        let url = url::Url::parse(endpoint)?;
        let host = url.host_str().unwrap_or_default();
        if url.scheme() != "https" || (host != "x.ai" && !host.ends_with(".x.ai")) {
            anyhow::bail!("xAI OAuth discovery returned an unsafe endpoint")
        }
    }
    Ok(discovery)
}

async fn refresh(
    client: &crate::providers::data::AdapterClient,
    credential: &mut Credential,
) -> anyhow::Result<bool> {
    if credential.expires_at > now().saturating_add(300) {
        return Ok(false);
    }
    let response = client
        .post(&credential.token_endpoint)
        .form(&[
            ("grant_type", "refresh_token"),
            ("client_id", CLIENT_ID),
            ("refresh_token", credential.refresh_token.as_str()),
        ])
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("xAI OAuth refresh returned HTTP {status}")
    }
    *credential = credential_from_token(&raw, credential.token_endpoint.clone(), Some(credential))?;
    // The rotated refresh token is saved before discovery, which can still fail. The
    // result says whether the caller must still persist it.
    let saved = client
        .token_received(serde_json::to_string(credential)?)
        .await?;
    Ok(!saved)
}

fn credential_from_token(
    raw: &Value,
    token_endpoint: String,
    old: Option<&Credential>,
) -> anyhow::Result<Credential> {
    let access_token = required(raw, "access_token")?;
    let refresh_token = raw
        .get("refresh_token")
        .and_then(Value::as_str)
        .filter(|token| !token.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| old.map(|value| value.refresh_token.clone()))
        .ok_or_else(|| anyhow::anyhow!("xAI token response has no refresh token"))?;
    let (email, subject) = raw
        .get("id_token")
        .and_then(Value::as_str)
        .map(jwt_identity)
        .unwrap_or_default();
    Ok(Credential {
        access_token,
        refresh_token,
        token_endpoint,
        expires_at: now().saturating_add(
            raw.get("expires_in")
                .and_then(Value::as_i64)
                .unwrap_or(3600),
        ),
        email: email.or_else(|| old.and_then(|value| value.email.clone())),
        subject: subject.or_else(|| old.and_then(|value| value.subject.clone())),
    })
}

async fn discover_remote(
    client: &crate::providers::data::AdapterClient,
    credential: &Credential,
) -> anyhow::Result<ProviderRemoteState> {
    let response = client
        .get(format!("{API_BASE}/models?client_version={CLIENT_VERSION}"))
        .headers(crate::providers::inference::headers_from_pairs(headers(
            &credential.access_token,
        ))?)
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Grok subscription model discovery returned HTTP {status}")
    }
    let mut models = parse_openai_catalog(
        &raw,
        &format!("{API_BASE}/responses"),
        ModelProtocol::OpenAiResponses,
    )?;
    enrich_model_metadata(
        client,
        &mut models,
        ModelMetadataSource::new("https://models.dev/api.json", "xai"),
    )
    .await;
    Ok(ProviderRemoteState {
        models,
        subscription_quota: quota::Status::Unavailable,
        payg: crate::providers::payg::Status::Unavailable,
        account_label: credential.email.clone().filter(|value| !value.is_empty()),
        updated_credential: None,
        codex_usage: None,
    })
}

fn headers(token: &str) -> Vec<HeaderPair> {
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
            name: "x-xai-token-auth".into(),
            value: "xai-grok-cli".into(),
        },
        HeaderPair {
            name: "x-grok-client-version".into(),
            value: CLIENT_VERSION.into(),
        },
        HeaderPair {
            name: "x-grok-client-identifier".into(),
            value: "grok-shell".into(),
        },
    ]
}

fn required(raw: &Value, key: &str) -> anyhow::Result<String> {
    raw.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("xAI response has no {key}"))
}

fn jwt_identity(token: &str) -> (Option<String>, Option<String>) {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    let payload = token
        .split('.')
        .nth(1)
        .and_then(|part| URL_SAFE_NO_PAD.decode(part).ok())
        .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok());
    let get = |key| {
        payload
            .as_ref()
            .and_then(|value| value.get(key))
            .and_then(Value::as_str)
            .map(str::to_owned)
    };
    (get("email"), get("sub"))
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
    use kanto_contracts::providers::metadata::{AuthType, ModelCatalog};
    #[test]
    fn is_native_oauth_not_api_key_or_process() {
        assert!(matches!(
            CONFIG.method("subscription").unwrap().auth,
            AuthType::OAuth { .. }
        ));
        assert!(matches!(
            CONFIG.method("subscription").unwrap().catalog,
            ModelCatalog::Adapter
        ));
    }
}
