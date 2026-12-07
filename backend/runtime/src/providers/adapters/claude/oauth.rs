//! The Anthropic sign-in every Claude connection method shares: the browser
//! authorization, the code exchange, the stored token and its refresh. Each
//! method keeps its own catalog and transport; none keeps a copy of this.
use crate::providers::{
    adapter::{HeaderPair, OAuthConnection, OAuthDeviceAuthorization, ProviderRemoteState},
    data::AdapterClient,
    discovery::read_bounded_json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::Rng;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::{net::TcpListener, sync::oneshot};

const AUTH_URL: &str = "https://claude.ai/oauth/authorize";
const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";
const REDIRECT_URI: &str = "http://localhost:54545/callback";
const SCOPE: &str =
    "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";
/// Requests refresh a token that expires within this many seconds.
pub(super) const REQUEST_MARGIN_SECONDS: i64 = 120;
/// A Claude Code or SDK process starts only with a token that lasts this long,
/// because those processes cannot refresh the token they were given.
pub(crate) const LAUNCH_MARGIN_SECONDS: i64 = 600;

/// The stored sign-in, serialized as JSON in the account's credential.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Credential {
    pub(super) access_token: String,
    pub(super) refresh_token: String,
    pub(super) expires_at: i64,
    pub(super) email: Option<String>,
    pub(super) account_uuid: Option<String>,
    pub(super) organization_uuid: Option<String>,
    pub(super) organization_name: Option<String>,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Credential([PROTECTED])")
    }
}

#[derive(Serialize, Deserialize)]
pub(super) struct LoginState {
    pub(super) state: String,
    pub(super) verifier: String,
}

type Callback = oneshot::Receiver<Result<String, String>>;
fn callbacks() -> &'static Mutex<HashMap<String, Callback>> {
    static CALLBACKS: OnceLock<Mutex<HashMap<String, Callback>>> = OnceLock::new();
    CALLBACKS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Frees the callback listener of a sign-in that will never be finished.
pub(super) fn abandon(authorization: &OAuthDeviceAuthorization) {
    if let Ok(state) = serde_json::from_str::<LoginState>(&authorization.state) {
        callbacks()
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(&state.state);
    }
}

pub(super) async fn start_browser_login() -> anyhow::Result<OAuthDeviceAuthorization> {
    let listener = TcpListener::bind("127.0.0.1:54545")
        .await
        .map_err(|error| {
            anyhow::anyhow!("Claude OAuth callback port 54545 is unavailable: {error}")
        })?;
    let state = random_token(32);
    let verifier = random_token(48);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let mut url = url::Url::parse(AUTH_URL)?;
    url.query_pairs_mut()
        .append_pair("code", "true")
        .append_pair("client_id", CLIENT_ID)
        .append_pair("response_type", "code")
        .append_pair("redirect_uri", REDIRECT_URI)
        .append_pair("scope", SCOPE)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256")
        .append_pair("state", &state);
    let (sender, receiver) = oneshot::channel();
    callbacks()
        .lock()
        .map_err(|_| anyhow::anyhow!("Claude callback state is unavailable"))?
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
                    Err("Claude authorization timed out".into())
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
    crate::providers::oauth_callback::receive(listener, expected, "/callback").await
}

/// Waits for the browser's callback, then exchanges its code for the sign-in.
pub(super) async fn complete(
    client: &AdapterClient,
    authorization: &OAuthDeviceAuthorization,
) -> anyhow::Result<Credential> {
    let state: LoginState = serde_json::from_str(&authorization.state)?;
    let receiver = callbacks()
        .lock()
        .map_err(|_| anyhow::anyhow!("Claude callback state is unavailable"))?
        .remove(&state.state)
        .ok_or_else(|| anyhow::anyhow!("Claude callback is no longer pending"))?;
    let code = tokio::time::timeout(
        std::time::Duration::from_secs(authorization.expires_in_seconds),
        receiver,
    )
    .await
    .map_err(|_| anyhow::anyhow!("Claude authorization timed out"))??
    .map_err(anyhow::Error::msg)?;
    exchange_code(client, &state, &code).await
}

/// The sign-in result a method hands back, with the method's own live catalog.
pub(super) fn connection(
    credential: &Credential,
    remote: ProviderRemoteState,
) -> anyhow::Result<OAuthConnection> {
    let serialized = serde_json::to_string(credential)?;
    Ok(OAuthConnection {
        credential: serialized.clone(),
        account_label: credential
            .email
            .clone()
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| "Claude account".into()),
        remote: ProviderRemoteState {
            updated_credential: Some(serialized),
            ..remote
        },
    })
}

impl Credential {
    pub(super) fn parse(stored: &str) -> anyhow::Result<Self> {
        serde_json::from_str(stored).map_err(|_| {
            anyhow::anyhow!("Sign in to use this connection method.")
        })
    }
}

/// An access token a process can use, and the time it stops working.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct AccessToken {
    pub(crate) token: String,
}

/// The access token for a launch or a catalog request. A token that expires
/// within `margin` seconds rotates first, and the rotated sign-in is stored
/// before any other network I/O, so the caller's client must persist it.
pub(crate) async fn access_token(
    client: &AdapterClient,
    stored: &str,
    margin: i64,
) -> anyhow::Result<AccessToken> {
    let mut credential = Credential::parse(stored)?;
    refresh(client, &mut credential, margin).await?;
    Ok(AccessToken {
        token: credential.access_token,
    })
}

/// Whether a token stops working within `margin` seconds of `now`.
pub(crate) fn expires_within(expires_at: i64, now: i64, margin: i64) -> bool {
    expires_at <= now.saturating_add(margin)
}

async fn exchange_code(
    client: &AdapterClient,
    state: &LoginState,
    raw_code: &str,
) -> anyhow::Result<Credential> {
    let mut split = raw_code.splitn(2, '#');
    let code = split.next().unwrap_or_default();
    let returned_state = split.next().unwrap_or(&state.state);
    let response = client
        .post(TOKEN_URL)
        .header("accept", "application/json, text/plain, */*")
        .header("user-agent", "axios/1.15.2")
        .json(&json!({
            "grant_type": "authorization_code",
            "code": code,
            "redirect_uri": REDIRECT_URI,
            "client_id": CLIENT_ID,
            "code_verifier": state.verifier,
            "state": returned_state,
        }))
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Claude OAuth exchange returned HTTP {status}")
    }
    credential_from_token(&raw, None)
}

/// Rotates the access token when it expires within `margin` seconds. The rotated
/// refresh token is saved before anything else runs; the result says whether the
/// caller must still persist it.
pub(super) async fn refresh(
    client: &AdapterClient,
    credential: &mut Credential,
    margin: i64,
) -> anyhow::Result<bool> {
    if !expires_within(credential.expires_at, now(), margin) {
        return Ok(false);
    }
    let response = client
        .post(TOKEN_URL)
        .header("accept", "application/json, text/plain, */*")
        .header("user-agent", "axios/1.15.2")
        .json(&json!({
            "client_id": CLIENT_ID,
            "grant_type": "refresh_token",
            "refresh_token": credential.refresh_token,
            "scope": SCOPE,
        }))
        .send()
        .await?;
    let status = response.status();
    let raw = read_bounded_json(response).await?;
    if !status.is_success() {
        anyhow::bail!("Claude OAuth refresh returned HTTP {status}")
    }
    *credential = credential_from_token(&raw, Some(credential))?;
    // The rotated refresh token is saved before discovery, which can still fail. The
    // result says whether the caller must still persist it.
    let saved = client
        .token_received(serde_json::to_string(credential)?)
        .await?;
    Ok(!saved)
}

fn credential_from_token(raw: &Value, old: Option<&Credential>) -> anyhow::Result<Credential> {
    let account = raw.get("account").unwrap_or(&Value::Null);
    let organization = raw.get("organization").unwrap_or(&Value::Null);
    Ok(Credential {
        access_token: required(raw, "access_token")?,
        refresh_token: match raw.get("refresh_token") {
            None => old
                .filter(|value| !value.refresh_token.trim().is_empty())
                .map(|value| value.refresh_token.clone())
                .ok_or_else(|| anyhow::anyhow!("Claude token response has no refresh token"))?,
            Some(value) => value
                .as_str()
                .filter(|token| !token.trim().is_empty())
                .map(str::to_owned)
                .ok_or_else(|| anyhow::anyhow!("Claude token response has an invalid refresh token"))?,
        },
        expires_at: now().saturating_add(
            raw.get("expires_in")
                .and_then(Value::as_i64)
                .unwrap_or(3600),
        ),
        email: string(account, "email_address")
            .or_else(|| old.and_then(|value| value.email.clone())),
        account_uuid: string(account, "uuid")
            .or_else(|| old.and_then(|value| value.account_uuid.clone())),
        organization_uuid: string(organization, "uuid")
            .or_else(|| old.and_then(|value| value.organization_uuid.clone())),
        organization_name: string(organization, "name")
            .or_else(|| old.and_then(|value| value.organization_name.clone())),
    })
}

pub(super) fn oauth_headers(token: &str) -> Vec<HeaderPair> {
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
            name: "anthropic-version".into(),
            value: "2023-06-01".into(),
        },
        HeaderPair {
            name: "anthropic-beta".into(),
            value: "claude-code-20250219,oauth-2025-04-20".into(),
        },
        HeaderPair {
            name: "user-agent".into(),
            value: "claude-cli/2.1.220".into(),
        },
        HeaderPair {
            name: "x-app".into(),
            value: "cli".into(),
        },
    ]
}

fn required(raw: &Value, key: &str) -> anyhow::Result<String> {
    raw.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| anyhow::anyhow!("Claude response has no {key}"))
}

fn string(raw: &Value, key: &str) -> Option<String> {
    raw.get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn random_token(size: usize) -> String {
    let mut bytes = vec![0_u8; size];
    rand::rng().fill_bytes(&mut bytes);
    URL_SAFE_NO_PAD.encode(bytes)
}

pub(super) fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn abandoned_login_releases_listener_and_pending_entry() {
        for _ in 0..2 {
            let authorization = tokio::time::timeout(std::time::Duration::from_secs(2), async {
                loop {
                    match start_browser_login().await {
                        Ok(authorization) => break authorization,
                        Err(_) => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                    }
                }
            }).await.unwrap();
            let state: LoginState = serde_json::from_str(&authorization.state).unwrap();
            abandon(&authorization);
            assert!(!callbacks().lock().unwrap().contains_key(&state.state));
        }
        let listener = tokio::time::timeout(std::time::Duration::from_secs(2), async {
            loop {
                match TcpListener::bind("127.0.0.1:54545").await {
                    Ok(listener) => break listener,
                    Err(_) => tokio::time::sleep(std::time::Duration::from_millis(10)).await,
                }
            }
        }).await.unwrap();
        drop(listener);
    }

    #[test]
    fn a_token_is_refreshed_only_inside_its_margin() {
        let now = 1_000_000;
        assert!(!expires_within(now + 3600, now, LAUNCH_MARGIN_SECONDS), "an hour left needs no refresh");
        assert!(expires_within(now + 599, now, LAUNCH_MARGIN_SECONDS), "under ten minutes refreshes before launch");
        assert!(expires_within(now - 1, now, LAUNCH_MARGIN_SECONDS), "an expired token refreshes");
        assert!(!expires_within(now + 601, now, LAUNCH_MARGIN_SECONDS));
        assert!(expires_within(now + 119, now, REQUEST_MARGIN_SECONDS));
        assert!(!expires_within(now + 121, now, REQUEST_MARGIN_SECONDS));
    }

    #[tokio::test]
    async fn launch_uses_a_fresh_token_without_network_and_refuses_an_expiring_one_without_transport() {
        // Storage-only client: any request that needs the network fails before it is sent.
        let database = crate::storage::db::Database::connect("sqlite::memory:").await.unwrap();
        let client = AdapterClient::for_provider(database, "claude");
        let fresh = Credential {
            access_token: "fresh-access".into(),
            refresh_token: "refresh".into(),
            expires_at: now() + 3600,
            email: None,
            account_uuid: None,
            organization_uuid: None,
            organization_name: None,
        };
        let stored = serde_json::to_string(&fresh).unwrap();
        let token = access_token(&client, &stored, LAUNCH_MARGIN_SECONDS).await.unwrap();
        assert_eq!(token.token, "fresh-access");
        let expiring = Credential { expires_at: now() + 60, ..fresh };
        let stored = serde_json::to_string(&expiring).unwrap();
        assert!(
            access_token(&client, &stored, LAUNCH_MARGIN_SECONDS).await.is_err(),
            "a token inside the launch margin must refresh first, and no transport exists here"
        );
    }
}
