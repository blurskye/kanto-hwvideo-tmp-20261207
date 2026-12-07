//! AgentFox HTTP daemon.
//!
//! Routes:
//!   GET    /health                  (no auth)
//!   GET    /sessions
//!   DELETE /sessions
//!   DELETE /sessions/{id}
//!   POST   /command                 {session, command, payload}
//!   POST   /sessions/{id}/commands/{cmd}

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::io::Read as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use axum::body::Bytes;
use axum::extract::{ConnectInfo, OriginalUri, RawQuery, State};
use axum::http::{uri::Authority, HeaderMap, HeaderValue, Method, StatusCode};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::Router;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use tokio::net::TcpListener;
use tokio::sync::{watch, OwnedSemaphorePermit, Semaphore};

use crate::browser::BrowserSessionRegistry;
#[cfg(test)]
use crate::browser::ScriptedBidi;
use crate::config::DaemonConfig;
use crate::errors::{bad_request, not_found, unauthorized, DaemonError};
use crate::events::EventFilter;

const MAX_BODY_BYTES: usize = crate::mcp::MAX_REQUEST_BYTES;
const MAX_ACTIVE_MCP_AUTHORIZATIONS: usize = 64;
const MAX_ACTIVE_MCP_REQUESTS: usize = 256;
const MAX_ACTIVE_MCP_REQUESTS_PER_OWNER: usize = 32;
const MAX_EVENT_FOLLOWERS: usize = 64;
const MAX_EVENT_FOLLOWERS_PER_OWNER: usize = 16;
const MAX_EVENT_FOLLOWERS_PER_SESSION: usize = 8;
#[cfg(test)]
const COMMAND_ROUTES: &[&str] = &["POST /command", "POST /sessions/:id/commands/:command"];

pub type Registry = BrowserSessionRegistry;

pub struct ServerState {
    pub config: DaemonConfig,
    pub registry: Arc<Registry>,
    pub last_request_at: Arc<StdMutex<Instant>>,
    event_follower_limit: Arc<Semaphore>,
    event_followers: Arc<StdMutex<HashMap<String, usize>>>,
    mcp_authorizations: Arc<Semaphore>,
    mcp_requests: Arc<StdMutex<McpRequests>>,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct McpRequestKey {
    owner: String,
    client: McpClient,
    id: String,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
struct McpClient {
    credential: [u8; 32],
    namespace: ClientNamespace,
}

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum ClientNamespace {
    Connection(SocketAddr),
    Explicit(String),
}

impl McpClient {
    fn from_headers(headers: &HeaderMap, peer: SocketAddr) -> Result<Self, &'static str> {
        let names = headers.get_all("agentfox-mcp-client");
        let mut names = names.iter();
        let namespace = if let Some(name) = names.next() {
            let name = name.to_str().map_err(|_| "invalid AgentFox-MCP-Client")?;
            if names.next().is_some()
                || name.is_empty()
                || name.len() > 128
                || !name
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || b"-_".contains(&byte))
            {
                return Err("AgentFox-MCP-Client must be a single 1..128 byte ASCII identifier");
            }
            ClientNamespace::Explicit(name.to_owned())
        } else {
            ClientNamespace::Connection(peer)
        };
        let auth = headers
            .get("authorization")
            .map_or(&[][..], HeaderValue::as_bytes);
        Ok(Self {
            credential: Sha256::digest(auth).into(),
            namespace,
        })
    }
}

struct RequestSignal {
    cancel: watch::Sender<bool>,
    generation: Arc<()>,
}

#[derive(Default)]
struct McpRequests {
    ids: HashMap<McpRequestKey, RequestSignal>,
    owners: HashMap<String, usize>,
    count: usize,
}

#[derive(Debug)]
enum McpAdmission {
    Duplicate,
    Limit,
}

struct ActiveMcpRequest {
    requests: Arc<StdMutex<McpRequests>>,
    key: McpRequestKey,
    generation: Arc<()>,
}

impl ActiveMcpRequest {
    fn admit(
        requests: &Arc<StdMutex<McpRequests>>,
        key: McpRequestKey,
    ) -> Result<(Self, watch::Receiver<bool>), McpAdmission> {
        let mut entries = requests.lock().unwrap();
        if entries.ids.contains_key(&key) {
            return Err(McpAdmission::Duplicate);
        }
        if entries.count >= MAX_ACTIVE_MCP_REQUESTS
            || entries.owners.get(&key.owner).copied().unwrap_or(0)
                >= MAX_ACTIVE_MCP_REQUESTS_PER_OWNER
        {
            return Err(McpAdmission::Limit);
        }
        let (cancel, receiver) = watch::channel(false);
        let generation = Arc::new(());
        entries.ids.insert(
            key.clone(),
            RequestSignal {
                cancel,
                generation: generation.clone(),
            },
        );
        *entries.owners.entry(key.owner.clone()).or_default() += 1;
        entries.count += 1;
        Ok((
            Self {
                requests: requests.clone(),
                key,
                generation,
            },
            receiver,
        ))
    }

    fn cancel(requests: &StdMutex<McpRequests>, key: &McpRequestKey) {
        if let Some(signal) = requests.lock().unwrap().ids.remove(key) {
            let _ = signal.cancel.send(true);
        }
    }
}

impl Drop for ActiveMcpRequest {
    fn drop(&mut self) {
        let mut entries = self.requests.lock().unwrap();
        if entries
            .ids
            .get(&self.key)
            .is_some_and(|signal| Arc::ptr_eq(&signal.generation, &self.generation))
        {
            entries.ids.remove(&self.key);
        }
        entries.count -= 1;
        if let Some(count) = entries.owners.get_mut(&self.key.owner) {
            *count -= 1;
            if *count == 0 {
                entries.owners.remove(&self.key.owner);
            }
        }
    }
}

struct ActiveEventFollower {
    _permit: OwnedSemaphorePermit,
    followers: Arc<StdMutex<HashMap<String, usize>>>,
    keys: [String; 2],
}

impl Drop for ActiveEventFollower {
    fn drop(&mut self) {
        let mut followers = self
            .followers
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        for key in &self.keys {
            if let Some(count) = followers.get_mut(key) {
                *count = count.saturating_sub(1);
                if *count == 0 {
                    followers.remove(key);
                }
            }
        }
    }
}

struct AbortMcpTask(tokio::task::AbortHandle);

impl Drop for AbortMcpTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl ServerState {
    fn touch(&self) {
        *self.last_request_at.lock().unwrap() = Instant::now();
    }
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    let mut difference = left.len() ^ right.len();
    for index in 0..left.len().max(right.len()) {
        difference |= usize::from(
            left.get(index).copied().unwrap_or(0) ^ right.get(index).copied().unwrap_or(0),
        );
    }
    difference == 0
}

fn authorized(headers: &HeaderMap, config: &DaemonConfig, path: &str) -> Result<(), DaemonError> {
    if path.trim_end_matches('/') == "/health" {
        return Ok(());
    }
    let Some(token) = &config.api_token else {
        return Ok(());
    };
    let header = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("");
    if !constant_time_eq(header.as_bytes(), format!("Bearer {token}").as_bytes()) {
        return Err(unauthorized(None));
    }
    Ok(())
}

async fn read_body(headers: &HeaderMap, body: Bytes) -> Result<Option<Value>, DaemonError> {
    if body.is_empty() {
        return Ok(Some(json!({})));
    }
    let length = headers
        .get("content-length")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(body.len());
    if length > MAX_BODY_BYTES {
        return Err(bad_request("JSON body is too large"));
    }
    if body.is_empty() {
        return Ok(None);
    }
    match serde_json::from_slice::<Value>(&body) {
        Ok(value) => Ok(Some(value)),
        Err(e) => Err(bad_request(format!("Invalid JSON body: {e}"))),
    }
}

pub(crate) fn operation_timeout(body: Option<&Value>, default: f64) -> f64 {
    if let Some(body) = body {
        if body["command"] == "events" && body["payload"]["action"] == "wait" {
            let ms = crate::capabilities::json_u64(&body["payload"]["wait_ms"]).unwrap_or(10_000);
            return default.max(ms.min(30_000) as f64 / 1000.0 + 2.0);
        }
        if body.get("command").and_then(|v| v.as_str()) == Some("website-scroll-snapshot") {
            if let Some(payload) = body.get("payload") {
                if let Some(value) = payload
                    .get("operation_timeout_seconds")
                    .and_then(|v| v.as_f64())
                {
                    return value
                        .max(default)
                        .min(crate::capabilities::MAX_OPERATION_TIMEOUT_SECONDS);
                }
                let field_default = |field: &str| {
                    crate::capabilities::native_default_number("website-scroll-snapshot", field)
                        .expect("canonical packed-capture numeric default")
                };
                let integer = |field: &str| {
                    payload
                        .get(field)
                        .and_then(crate::capabilities::json_u64)
                        .unwrap_or(field_default(field) as u64)
                };
                let steps = integer("steps").min(8192);
                let tail = integer("tail_frames").min(64);
                let delay = integer("delay_ms").min(30_000) as f64 / 1000.0;
                let assets = integer("asset_wait_ms").min(60_000) as f64 / 1000.0;
                let initial = integer("initial_wait_ms").min(120_000) as f64 / 1000.0;
                return (180.0 + initial + (steps + tail) as f64 * (delay + assets + 20.0))
                    .max(default)
                    .min(crate::capabilities::MAX_OPERATION_TIMEOUT_SECONDS);
            }
        }
    }
    default
}

async fn execute_request_for(
    state: &ServerState,
    owner: &str,
    session: &str,
    command: &str,
    payload: &Value,
) -> Result<Value, DaemonError> {
    crate::capabilities::validate_session_id(session).map_err(bad_request)?;
    let invocation =
        crate::capabilities::prepare_native_invocation(command, payload).map_err(bad_request)?;
    let mut result = if invocation.route == crate::capabilities::NativeRoute::Events {
        read_events(state, owner, session, &invocation.payload).await?
    } else {
        state
            .registry
            .execute_admitted_for(owner, session, command, invocation)
            .await?
    };
    if let Some(object) = result.as_object_mut() {
        object.entry("session").or_insert_with(|| json!(session));
    }
    Ok(result)
}

async fn execute_request(
    state: &ServerState,
    session: &str,
    command: &str,
    payload: &Value,
) -> Result<Value, DaemonError> {
    execute_request_for(
        state,
        crate::browser::LOCAL_SESSION_OWNER,
        session,
        command,
        payload,
    )
    .await
}

async fn dispatch(
    state: &ServerState,
    method: &Method,
    path: &str,
    body: Option<Value>,
) -> Result<(u16, Value), DaemonError> {
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    let method = method.as_str().to_uppercase();

    if method == "GET" && path.trim_end_matches('/') == "/health" {
        let mut health = json!({
            "success": true,
            "ok": true,
            "build_id": state.config.build_id,
        });
        health["backend"] = json!("native-bidi-v2");
        health["nativeSurfaceAvailable"] = json!(true);
        health["surfaceGeneration"] = json!("native-contract-v3");
        health["nativeCommandCount"] = json!(crate::capabilities::NATIVE_COMMAND_COUNT);
        health["mcpToolCount"] = json!(6);
        health["toolCount"] = json!(6);
        return Ok((200, health));
    }
    if method == "GET" && segments == ["capabilities"] {
        return Ok((200, crate::capabilities::manifest()));
    }
    if method == "GET" && segments == ["sessions"] {
        return Ok((200, state.registry.list_sessions().await?));
    }
    if method == "DELETE" && segments == ["sessions"] {
        return Ok((200, state.registry.close_all().await?));
    }
    if method == "DELETE" && segments.len() == 2 && segments[0] == "sessions" {
        return Ok((200, state.registry.close_session(segments[1]).await?));
    }
    if method == "POST" && segments == ["command"] {
        let data = body.ok_or_else(|| bad_request("JSON body must be an object"))?;
        if !data.is_object() {
            return Err(bad_request("JSON body must be an object"));
        }
        let session = data
            .get("session")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let Some(session) = session else {
            return Err(bad_request("session must be a non-empty string"));
        };
        let command = data
            .get("command")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty());
        let Some(command) = command else {
            return Err(bad_request("command must be a non-empty string"));
        };
        let payload = data.get("payload").cloned().unwrap_or_else(|| json!({}));
        if !payload.is_object() {
            return Err(bad_request("payload must be an object"));
        }
        return Ok((
            200,
            execute_request(state, session, command, &payload).await?,
        ));
    }
    if method == "POST"
        && segments.len() == 4
        && segments[0] == "sessions"
        && segments[2] == "commands"
    {
        let body = body.ok_or_else(|| bad_request("JSON body must be an object"))?;
        if !body.is_object() {
            return Err(bad_request("JSON body must be an object"));
        }
        return Ok((
            200,
            execute_request(state, segments[1], segments[3], &body).await?,
        ));
    }
    Err(not_found(format!("No route for {method} {path}")))
}

fn error_response(e: &DaemonError) -> Response {
    let status = StatusCode::from_u16(e.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    (status, axum::Json(e.to_response())).into_response()
}

fn mcp_json(status: StatusCode, value: Value) -> Response {
    (
        status,
        [
            ("content-type", "application/json"),
            ("cache-control", "no-store"),
        ],
        crate::mcp::capped_response(&value),
    )
        .into_response()
}

fn mcp_error(status: StatusCode, id: Option<Value>, code: i64, message: &str) -> Response {
    mcp_json(status, crate::mcp::error_response(id, code, message))
}

async fn execute_mcp_one(
    state: &ServerState,
    owner: &str,
    call: &crate::capabilities::NormalizedMcpCall,
) -> Value {
    if let Some(result) = crate::mcp::local_tool(call) {
        return result;
    }
    let result = if call.terminal == Some(crate::capabilities::McpTerminal::CloseAll) {
        state.registry.close_all_for(owner).await
    } else if let Some(command) = call.command {
        execute_request_for(state, owner, &call.session, command, &call.payload).await
    } else {
        Err(DaemonError::new(
            500,
            "internal_error",
            "AgentFox could not dispatch the normalized command",
        ))
    };
    crate::mcp::tool_result(call, result)
}

async fn execute_mcp_normalized(
    state: &ServerState,
    owner: &str,
    call: &crate::capabilities::NormalizedMcpCall,
    progress: impl Fn(usize, usize),
) -> Value {
    if call.run.is_empty() {
        return execute_mcp_one(state, owner, call).await;
    }
    let mut results = crate::mcp::RunResults::default();
    for (index, step) in call.run.iter().enumerate() {
        if results.push(execute_mcp_one(state, owner, step).await) {
            break;
        }
        progress(index + 1, call.run.len());
    }
    results.finish()
}

fn mcp_operation_timeout(call: &crate::capabilities::NormalizedMcpCall, default: f64) -> f64 {
    if !call.run.is_empty() {
        return call
            .run
            .iter()
            .map(|step| mcp_operation_timeout(step, default))
            .sum::<f64>()
            .min(crate::capabilities::MAX_OPERATION_TIMEOUT_SECONDS);
    }
    let body = call
        .command
        .map(|command| json!({"command":command,"payload":call.payload}));
    operation_timeout(body.as_ref(), default)
}

async fn process_http_mcp_message(
    state: &ServerState,
    owner: &str,
    message: &Value,
    progress: impl Fn(usize, usize),
) -> Option<Value> {
    if message["method"] != "tools/call" {
        return crate::mcp::process_message(true, message, crate::mcp::HTTP_VERSIONS);
    }
    let call = match crate::mcp::normalize_tool(message) {
        Ok(call) => call,
        Err(result) => return Some(result),
    };
    let timeout = Duration::from_secs_f64(
        mcp_operation_timeout(&call, state.config.request_timeout_seconds)
            .min(crate::capabilities::MAX_OPERATION_TIMEOUT_SECONDS),
    );
    let result = tokio::time::timeout(timeout, execute_mcp_normalized(state, owner, &call, progress))
        .await.unwrap_or_else(|_| crate::mcp::structured_content(
            json!({"success":false,"error":{"message":"AgentFox operation timed out","code":"timeout"}}), true));
    Some(crate::mcp::tool_response(message, result))
}

fn mcp_resource(config: &DaemonConfig) -> String {
    std::env::var("AGENTFOX_MCP_RESOURCE")
        .unwrap_or_else(|_| format!("http://{}:{}/mcp", config.host, config.port))
}

fn valid_mcp_host(headers: &HeaderMap, config: &DaemonConfig) -> bool {
    if headers.get_all("host").iter().count() != 1 {
        return false;
    }
    let Some(raw) = headers.get("host").and_then(|value| value.to_str().ok()) else {
        return false;
    };
    let Ok(authority) = raw.parse::<Authority>() else {
        return false;
    };
    let port_matches =
        authority.port_u16().or((config.port == 80).then_some(80)) == Some(config.port);
    let host = authority.host().trim_matches(['[', ']']);
    port_matches
        && (host.eq_ignore_ascii_case(&config.host)
            || (crate::config::is_loopback_host(&config.host)
                && host.eq_ignore_ascii_case("localhost")))
}

fn valid_mcp_origin(headers: &HeaderMap, config: &DaemonConfig) -> bool {
    let origins = headers.get_all("origin");
    let mut values = origins.iter();
    let Some(origin) = values.next() else {
        return true;
    };
    let Ok(origin) = origin.to_str() else {
        return false;
    };
    if values.next().is_some() {
        return false;
    }
    if std::env::var("AGENTFOX_MCP_ORIGINS")
        .ok()
        .is_some_and(|allowed| allowed.split(',').any(|value| value.trim() == origin))
    {
        return true;
    }
    let Ok(parsed) = url::Url::parse(origin) else {
        return false;
    };
    let Some(host) = parsed.host_str() else {
        return false;
    };
    if parsed.scheme() != "http"
        || parsed.username() != ""
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
        || parsed.port_or_known_default() != Some(config.port)
    {
        return false;
    }
    host.eq_ignore_ascii_case(&config.host)
        || (crate::config::is_loopback_host(&config.host) && host.eq_ignore_ascii_case("localhost"))
}

fn decoded_mcp_header(value: &str) -> Option<String> {
    use base64::Engine;
    let encoded = value
        .strip_prefix("=?base64?")
        .and_then(|value| value.strip_suffix("?="));
    match encoded {
        Some(value) => base64::engine::general_purpose::STANDARD
            .decode(value)
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok()),
        None if value.is_ascii() && !value.chars().any(char::is_control) => Some(value.into()),
        None => None,
    }
}

fn has_media_type(headers: &HeaderMap, name: &str, wanted: &str) -> bool {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|value| {
            value.split(',').any(|item| {
                item.split(';')
                    .next()
                    .is_some_and(|media_type| media_type.trim().eq_ignore_ascii_case(wanted))
            })
        })
}

fn validate_mcp_headers(headers: &HeaderMap, body: &Value) -> Result<(), &'static str> {
    if !has_media_type(headers, "content-type", "application/json") {
        return Err("Content-Type must be application/json");
    }
    if !has_media_type(headers, "accept", "application/json")
        || !has_media_type(headers, "accept", "text/event-stream")
    {
        return Err("Accept must include application/json and text/event-stream");
    }
    for key in [
        "content-type",
        "mcp-protocol-version",
        "mcp-method",
        "mcp-name",
    ] {
        if headers.get_all(key).iter().count() > 1 {
            return Err("duplicate MCP routing header");
        }
    }
    let version = headers
        .get("mcp-protocol-version")
        .and_then(|value| value.to_str().ok())
        .ok_or("MCP-Protocol-Version is required")?;
    if version != crate::mcp::PROTOCOL_VERSION {
        return Err("unsupported MCP protocol version");
    }
    let body_version = body
        .get("params")
        .and_then(|value| value.get("_meta"))
        .and_then(|value| value.get("io.modelcontextprotocol/protocolVersion"))
        .and_then(Value::as_str)
        .ok_or("request _meta protocol version is required")?;
    if body_version != version {
        return Err("MCP-Protocol-Version does not match request _meta");
    }
    let method = body
        .get("method")
        .and_then(Value::as_str)
        .ok_or("JSON-RPC method is required")?;
    if headers
        .get("mcp-method")
        .and_then(|value| value.to_str().ok())
        != Some(method)
    {
        return Err("Mcp-Method does not match the request body");
    }
    let expected_name = match method {
        "tools/call" | "prompts/get" => body
            .get("params")
            .and_then(|value| value.get("name"))
            .and_then(Value::as_str),
        "resources/read" => body
            .get("params")
            .and_then(|value| value.get("uri"))
            .and_then(Value::as_str),
        _ => None,
    };
    if let Some(expected) = expected_name {
        let actual = headers
            .get("mcp-name")
            .and_then(|value| value.to_str().ok())
            .and_then(decoded_mcp_header);
        if actual.as_deref() != Some(expected) {
            return Err("Mcp-Name does not match the request body");
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum McpAuthFailure {
    Unauthorized,
    InsufficientScope,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct McpPrincipal {
    owner: String,
}

fn principal_from_subject(subject: &str) -> Result<McpPrincipal, McpAuthFailure> {
    use base64::Engine as _;
    use sha2::{Digest as _, Sha256};
    if subject.is_empty() || subject.len() > 256 || subject.chars().any(char::is_control) {
        return Err(McpAuthFailure::Unauthorized);
    }
    Ok(McpPrincipal {
        owner: format!(
            "oauth-{}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD
                .encode(Sha256::digest(subject.as_bytes()))
        ),
    })
}

fn validate_introspection(claims: &Value, resource: &str) -> Result<McpPrincipal, McpAuthFailure> {
    if claims.get("active").and_then(Value::as_bool) != Some(true) {
        return Err(McpAuthFailure::Unauthorized);
    }
    let audience_matches = claims.get("resource").and_then(Value::as_str) == Some(resource)
        || claims
            .get("aud")
            .and_then(Value::as_str)
            .is_some_and(|value| value == resource)
        || claims
            .get("aud")
            .and_then(Value::as_array)
            .is_some_and(|values| values.iter().any(|value| value.as_str() == Some(resource)));
    if !audience_matches {
        return Err(McpAuthFailure::Unauthorized);
    }
    let scope_matches = claims
        .get("scope")
        .and_then(Value::as_str)
        .is_some_and(|scopes| {
            scopes
                .split_ascii_whitespace()
                .any(|scope| scope == "agentfox:control")
        })
        || claims
            .get("scp")
            .and_then(Value::as_array)
            .is_some_and(|scopes| {
                scopes
                    .iter()
                    .any(|scope| scope.as_str() == Some("agentfox:control"))
            });
    if !scope_matches {
        return Err(McpAuthFailure::InsufficientScope);
    }
    claims
        .get("sub")
        .and_then(Value::as_str)
        .ok_or(McpAuthFailure::Unauthorized)
        .and_then(principal_from_subject)
}

async fn mcp_authorized(
    headers: &HeaderMap,
    config: &DaemonConfig,
) -> Result<McpPrincipal, McpAuthFailure> {
    let Some(introspection) = std::env::var("AGENTFOX_MCP_OAUTH_INTROSPECTION_URL")
        .ok()
        .filter(|value| !value.is_empty())
    else {
        authorized(headers, config, "/mcp").map_err(|_| McpAuthFailure::Unauthorized)?;
        return Ok(McpPrincipal {
            owner: crate::browser::LOCAL_SESSION_OWNER.into(),
        });
    };
    let token = headers
        .get("authorization")
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .filter(|value| !value.is_empty())
        .ok_or(McpAuthFailure::Unauthorized)?
        .to_string();
    let resource = mcp_resource(config);
    let client_id = std::env::var("AGENTFOX_MCP_OAUTH_CLIENT_ID").ok();
    let client_secret = std::env::var("AGENTFOX_MCP_OAUTH_CLIENT_SECRET").ok();
    let ca_file = std::env::var("AGENTFOX_MCP_OAUTH_CA_FILE").ok();
    tokio::task::spawn_blocking(move || {
        let url = url::Url::parse(&introspection).map_err(|_| McpAuthFailure::Unauthorized)?;
        if url.scheme() != "https" {
            return Err(McpAuthFailure::Unauthorized);
        }
        let mut builder = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none());
        if let Some(path) = ca_file {
            let bytes = std::fs::read(path).map_err(|_| McpAuthFailure::Unauthorized)?;
            if bytes.len() > 1024 * 1024 {
                return Err(McpAuthFailure::Unauthorized);
            }
            let certificate =
                reqwest::Certificate::from_pem(&bytes).map_err(|_| McpAuthFailure::Unauthorized)?;
            builder = builder.add_root_certificate(certificate);
        }
        let client = builder.build().map_err(|_| McpAuthFailure::Unauthorized)?;
        let mut request = client.post(url).form(&[
            ("token", token.as_str()),
            ("token_type_hint", "access_token"),
        ]);
        if let (Some(client_id), Some(client_secret)) = (client_id, client_secret) {
            request = request.basic_auth(client_id, Some(client_secret));
        }
        let response = request.send().map_err(|_| McpAuthFailure::Unauthorized)?;
        if !response.status().is_success()
            || response
                .content_length()
                .is_some_and(|size| size > 64 * 1024)
        {
            return Err(McpAuthFailure::Unauthorized);
        }
        let mut bytes = Vec::new();
        response
            .take(64 * 1024 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| McpAuthFailure::Unauthorized)?;
        if bytes.len() > 64 * 1024 {
            return Err(McpAuthFailure::Unauthorized);
        }
        let claims: Value =
            serde_json::from_slice(&bytes).map_err(|_| McpAuthFailure::Unauthorized)?;
        validate_introspection(&claims, &resource)
    })
    .await
    .map_err(|_| McpAuthFailure::Unauthorized)?
}

struct EventQuery {
    session: String,
    filter: EventFilter,
}

fn parse_event_origin(value: &str) -> Result<String, DaemonError> {
    let parsed = url::Url::parse(value)
        .map_err(|_| bad_request(format!("invalid event origin {value:?}")))?;
    if !matches!(parsed.scheme(), "http" | "https")
        || !parsed.username().is_empty()
        || parsed.password().is_some()
        || parsed.path() != "/"
        || parsed.query().is_some()
        || parsed.fragment().is_some()
    {
        return Err(bad_request(format!("invalid event origin {value:?}")));
    }
    Ok(parsed.origin().ascii_serialization())
}

async fn read_events(
    state: &ServerState,
    owner: &str,
    session: &str,
    payload: &Value,
) -> Result<Value, DaemonError> {
    let strings = |key: &str| {
        payload[key]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    };
    let kinds = strings("kinds").map(str::to_owned).collect();
    let origins = strings("origins")
        .map(parse_event_origin)
        .collect::<Result<Vec<_>, _>>()?;
    let filter = EventFilter::new(kinds, origins);
    if payload["after"].as_str().is_some_and(|id| id != "0") && payload["stream_id"].is_null() {
        return Err(bad_request(
            "events after requires stream_id unless after is 0",
        ));
    }
    let ledger = state.registry.event_ledger_for(owner, session).await?;
    if payload["stream_id"]
        .as_str()
        .is_some_and(|id| id != ledger.stream_id)
    {
        return Err(DaemonError::new(
            409,
            "event_stream_reset",
            "Event stream changed; restart reading without stream_id",
        )
        .with_details(json!({"streamId":ledger.stream_id})));
    }
    let newest = ledger.after(u64::MAX, false).newest_id;
    let after = payload["after"]
        .as_str()
        .map(|id| {
            if !id.bytes().all(|b| b.is_ascii_digit()) {
                return Err(bad_request("events after must be a decimal event ID"));
            }
            id.parse::<u64>()
                .map_err(|_| bad_request("events after is out of range"))
        })
        .transpose()?;
    let cursor = after.unwrap_or(newest);
    if cursor > newest {
        return Err(bad_request(
            "events after exceeds the latest event ID; verify the session and stream_id",
        ));
    }
    let replay_through = if after.is_some() { newest } else { 0 };
    let limit = crate::capabilities::json_u64(&payload["limit"]).unwrap_or(16) as usize;
    let (page, timed_out) = if payload["action"] == "wait" {
        let _follower = acquire_event_follower(state, owner, session)?;
        let wait_ms = crate::capabilities::json_u64(&payload["wait_ms"]).unwrap_or(10_000);
        ledger
            .wait_page(
                cursor,
                replay_through,
                &filter,
                limit,
                Duration::from_millis(wait_ms),
            )
            .await
    } else {
        (ledger.page(cursor, replay_through, &filter, limit), false)
    };
    Ok(json!({
        "success":true, "events":page.events, "streamId":ledger.stream_id,
        "nextCursor":page.next_cursor.to_string(), "latestId":page.newest_id.to_string(),
        "replayGap":page.replay_gap, "hasMore":page.has_more, "timedOut":timed_out,
        "disconnected":ledger.is_disconnected(),
    }))
}

fn parse_event_query(raw: Option<&str>) -> Result<EventQuery, DaemonError> {
    let mut session = None;
    let mut kinds = Vec::new();
    let mut origins = Vec::new();
    for (key, value) in url::form_urlencoded::parse(raw.unwrap_or_default().as_bytes()) {
        match key.as_ref() {
            "session" if session.is_none() => session = Some(value.into_owned()),
            "session" => return Err(bad_request("events accepts one session query value")),
            "kind" => {
                if !crate::capabilities::EVENT_KINDS.contains(&value.as_ref()) {
                    return Err(bad_request(format!("unsupported event kind {value:?}")));
                }
                if !kinds.iter().any(|kind| kind == value.as_ref()) {
                    kinds.push(value.into_owned());
                }
            }
            "origin" => {
                let origin = parse_event_origin(&value)?;
                if !origins.contains(&origin) {
                    origins.push(origin);
                }
            }
            _ => return Err(bad_request(format!("unknown events query field {key:?}"))),
        }
        if kinds.len() > 8 || origins.len() > 8 {
            return Err(bad_request(
                "events accepts at most 8 kind and origin filters",
            ));
        }
    }
    let session = session.ok_or_else(|| bad_request("events requires session"))?;
    crate::capabilities::validate_session_id(&session).map_err(bad_request)?;
    Ok(EventQuery {
        session,
        filter: EventFilter::new(kinds, origins),
    })
}

struct EventStreamState {
    _follower: ActiveEventFollower,
    cursor: u64,
    filter: EventFilter,
    ledger: Arc<crate::events::EventLedger>,
    pending: VecDeque<Value>,
    stop: bool,
}

fn event_stream_cursor(headers: &HeaderMap, newest_id: u64) -> Result<(u64, bool), DaemonError> {
    let Some(value) = headers.get("last-event-id") else {
        return Ok((newest_id, false));
    };
    let cursor = value
        .to_str()
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .ok_or_else(|| bad_request("Last-Event-ID must be an unsigned integer event ID"))?;
    Ok((cursor, true))
}

fn acquire_event_follower(
    state: &ServerState,
    owner: &str,
    session: &str,
) -> Result<ActiveEventFollower, DaemonError> {
    let permit = state
        .event_follower_limit
        .clone()
        .try_acquire_owned()
        .map_err(|_| {
            DaemonError::new(429, "too_many_event_followers", "too many event followers")
        })?;
    let keys = [
        format!("owner:{owner}"),
        format!("session:{owner}\0{session}"),
    ];
    let mut followers = state
        .event_followers
        .lock()
        .unwrap_or_else(|poison| poison.into_inner());
    if followers.get(&keys[0]).copied().unwrap_or(0) >= MAX_EVENT_FOLLOWERS_PER_OWNER
        || followers.get(&keys[1]).copied().unwrap_or(0) >= MAX_EVENT_FOLLOWERS_PER_SESSION
    {
        return Err(DaemonError::new(
            429,
            "too_many_event_followers",
            "too many event followers for this user or session",
        ));
    }
    for key in &keys {
        *followers.entry(key.clone()).or_default() += 1;
    }
    drop(followers);
    Ok(ActiveEventFollower {
        _permit: permit,
        followers: state.event_followers.clone(),
        keys,
    })
}

async fn events_handler(
    State(state): State<Arc<ServerState>>,
    RawQuery(raw_query): RawQuery,
    headers: HeaderMap,
) -> Response {
    state.touch();
    if !valid_mcp_host(&headers, &state.config) || !valid_mcp_origin(&headers, &state.config) {
        return error_response(&DaemonError::new(
            403,
            "forbidden",
            "invalid Host or Origin",
        ));
    }
    let authorization_permit = match state.mcp_authorizations.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            return error_response(&DaemonError::new(
                429,
                "too_many_authorizations",
                "too many concurrent authorizations",
            ))
        }
    };
    let principal = match mcp_authorized(&headers, &state.config).await {
        Ok(principal) => principal,
        Err(failure) => return mcp_auth_challenge(&state.config, failure),
    };
    drop(authorization_permit);
    let query = match parse_event_query(raw_query.as_deref()) {
        Ok(query) => query,
        Err(error) => return error_response(&error),
    };
    let ledger = match state
        .registry
        .event_ledger_for(&principal.owner, &query.session)
        .await
    {
        Ok(ledger) => ledger,
        Err(error) => return error_response(&error),
    };
    let newest_id = ledger.after(u64::MAX, false).newest_id;
    let (cursor, explicit_cursor) = match event_stream_cursor(&headers, newest_id) {
        Ok(cursor) => cursor,
        Err(error) => return error_response(&error),
    };
    if cursor > newest_id {
        return error_response(&bad_request(format!(
            "Last-Event-ID {cursor} exceeds latest event ID {newest_id}"
        )));
    }
    let follower = match acquire_event_follower(&state, &principal.owner, &query.session) {
        Ok(follower) => follower,
        Err(error) => return error_response(&error),
    };
    let replay = ledger.after_filtered(cursor, explicit_cursor, &query.filter);
    let mut pending: VecDeque<_> = replay.events.into();
    if let Some(gap) = replay.replay_gap {
        pending.push_front(gap);
    }
    let cursor = if pending.is_empty() {
        cursor.max(replay.newest_id)
    } else {
        cursor
    };
    let stream_state = EventStreamState {
        _follower: follower,
        cursor,
        filter: query.filter,
        ledger,
        pending,
        stop: false,
    };
    let stream = futures_util::stream::unfold(stream_state, |mut state| async move {
        loop {
            if state.stop {
                return None;
            }
            if let Some(value) = state.pending.pop_front() {
                let id = value
                    .get("id")
                    .and_then(Value::as_str)
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(state.cursor);
                state.cursor = state.cursor.max(id);
                state.stop = value.get("kind").and_then(Value::as_str)
                    == Some("browser.session-disconnected");
                let kind = value
                    .get("kind")
                    .and_then(Value::as_str)
                    .unwrap_or("browser.event");
                let data = serde_json::to_string(&value).unwrap_or_else(|_| "{}".into());
                let event = SseEvent::default()
                    .id(id.to_string())
                    .event(kind)
                    .data(data);
                return Some((Ok::<_, Infallible>(event), state));
            }
            let batch = state
                .ledger
                .wait_after(state.cursor, false, &state.filter)
                .await;
            state.pending = batch.events.into();
            if let Some(gap) = batch.replay_gap {
                state.pending.push_front(gap);
            }
            if state.pending.is_empty() {
                state.cursor = state.cursor.max(batch.newest_id);
            }
        }
    });
    let mut response = Sse::new(stream)
        .keep_alive(
            KeepAlive::new()
                .interval(Duration::from_secs(15))
                .text("keepalive"),
        )
        .into_response();
    response.headers_mut().insert(
        "cache-control",
        HeaderValue::from_static("no-cache, no-transform"),
    );
    response
        .headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    response
}

fn mcp_auth_challenge(config: &DaemonConfig, failure: McpAuthFailure) -> Response {
    let has_oauth = std::env::var("AGENTFOX_MCP_AUTHORIZATION_SERVER").is_ok();
    let resource = mcp_resource(config);
    let metadata = format!(
        "{}/.well-known/oauth-protected-resource/mcp",
        resource.trim_end_matches("/mcp")
    );
    let (status, message) = if failure == McpAuthFailure::InsufficientScope {
        (StatusCode::FORBIDDEN, "insufficient scope")
    } else {
        (StatusCode::UNAUTHORIZED, "authentication required")
    };
    let mut response = mcp_error(status, None, -32000, message);
    let mut challenge = String::from("Bearer");
    if failure == McpAuthFailure::InsufficientScope {
        challenge.push_str(" error=\"insufficient_scope\"");
    }
    challenge.push_str(", scope=\"agentfox:control\"");
    if has_oauth {
        challenge.push_str(&format!(", resource_metadata=\"{metadata}\""));
    }
    if let Ok(value) = HeaderValue::from_str(&challenge) {
        response.headers_mut().insert("www-authenticate", value);
    }
    response
}

fn mcp_cancelled(message: &Value) -> Value {
    crate::mcp::error_response(
        message.get("id").cloned(),
        -32800,
        "AgentFox request cancelled",
    )
}

async fn mcp_handler(
    State(state): State<Arc<ServerState>>,
    ConnectInfo(peer): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    state.touch();
    if !valid_mcp_host(&headers, &state.config) || !valid_mcp_origin(&headers, &state.config) {
        return mcp_error(
            StatusCode::FORBIDDEN,
            None,
            -32000,
            "invalid Host or Origin",
        );
    }
    let authorization_permit = match state.mcp_authorizations.clone().try_acquire_owned() {
        Ok(permit) => permit,
        Err(_) => {
            return mcp_error(
                StatusCode::TOO_MANY_REQUESTS,
                None,
                -32000,
                "too many concurrent MCP authorizations",
            )
        }
    };
    let principal = match mcp_authorized(&headers, &state.config).await {
        Ok(principal) => principal,
        Err(failure) => return mcp_auth_challenge(&state.config, failure),
    };
    drop(authorization_permit);
    if body.len() > MAX_BODY_BYTES {
        return mcp_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            None,
            -32600,
            "request is too large",
        );
    }
    let message: Value = match serde_json::from_slice(&body) {
        Ok(value) => value,
        Err(_) => return mcp_error(StatusCode::BAD_REQUEST, None, -32700, "parse error"),
    };
    let id = message.get("id").cloned();
    let notification = match crate::mcp::validate_message(&message) {
        Ok(notification) => notification,
        Err(error) => return mcp_json(StatusCode::BAD_REQUEST, error),
    };
    if let Err(message) = validate_mcp_headers(&headers, &message) {
        let code = if message == "unsupported MCP protocol version" {
            -32022
        } else {
            -32020
        };
        let mut error = crate::mcp::error_response(id, code, message);
        if code == -32022 {
            error["error"]["data"] = json!({
                "requested":headers.get("mcp-protocol-version").and_then(|value| value.to_str().ok()),
                "supported":crate::mcp::HTTP_VERSIONS,
            });
        }
        return mcp_json(StatusCode::BAD_REQUEST, error);
    }
    let client = match McpClient::from_headers(&headers, peer) {
        Ok(client) => client,
        Err(error) => return mcp_error(StatusCode::BAD_REQUEST, id, -32020, error),
    };
    if notification {
        // Modern HTTP cancels by disconnect. Explicit cancellation is an
        // extension confined to the credential and client namespace.
        if message["method"] == "notifications/cancelled" {
            if let Some(id) = crate::mcp::request_key(&message["params"]["requestId"]) {
                let key = McpRequestKey {
                    owner: principal.owner,
                    client,
                    id,
                };
                ActiveMcpRequest::cancel(&state.mcp_requests, &key);
            }
        }
        return StatusCode::ACCEPTED.into_response();
    }
    let Some(request_id) = crate::mcp::request_key(&message["id"]) else {
        return mcp_error(StatusCode::BAD_REQUEST, None, -32600, "invalid JSON-RPC id");
    };
    let key = McpRequestKey {
        owner: principal.owner.clone(),
        client,
        id: request_id,
    };
    let (active, mut cancelled) = match ActiveMcpRequest::admit(&state.mcp_requests, key) {
        Ok(entry) => entry,
        Err(McpAdmission::Duplicate) => {
            return mcp_error(
                StatusCode::BAD_REQUEST,
                None,
                -32600,
                "duplicate active JSON-RPC id",
            )
        }
        Err(McpAdmission::Limit) => {
            return mcp_error(
                StatusCode::TOO_MANY_REQUESTS,
                id,
                -32000,
                "too many active MCP requests",
            )
        }
    };
    let token = crate::mcp::progress_token(&message)
        .filter(|_| message["method"] == "tools/call" && message["params"]["name"] == "browser.run")
        .cloned();
    if let Some(token) = token {
        // At most 64 progress messages and one final response per stream.
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let task = tokio::spawn(async move {
            let _active = active;
            let output = tokio::select! {
                biased;
                _ = cancelled.changed() => Some(mcp_cancelled(&message)),
                output = process_http_mcp_message(&state, &principal.owner, &message, |done, total| {
                    let _ = tx.send(crate::mcp::progress_message(&token, done, total));
                }) => output,
            };
            if let Some(output) = output {
                let _ = tx.send(output);
            }
        });
        let stream = futures_util::stream::unfold(
            (rx, AbortMcpTask(task.abort_handle())),
            |(mut rx, task)| async move {
                let value = rx.recv().await?;
                let bytes = crate::mcp::capped_response(&value);
                let event =
                    SseEvent::default().data(String::from_utf8(bytes).expect("JSON is UTF-8"));
                Some((Ok::<_, Infallible>(event), (rx, task)))
            },
        );
        let mut response = Sse::new(stream).into_response();
        response.headers_mut().insert(
            "cache-control",
            HeaderValue::from_static("no-store, no-transform"),
        );
        response
            .headers_mut()
            .insert("x-accel-buffering", HeaderValue::from_static("no"));
        return response;
    }
    let task = tokio::spawn(async move {
        let _active = active;
        tokio::select! {
            biased;
            _ = cancelled.changed() => Some(mcp_cancelled(&message)),
            output = process_http_mcp_message(&state, &principal.owner, &message, |_, _| {}) => output,
        }
    });
    let _abort_task = AbortMcpTask(task.abort_handle());
    match task.await {
        Ok(Some(output)) => {
            let status = if output["error"]["code"] == -32601 {
                StatusCode::NOT_FOUND
            } else {
                StatusCode::OK
            };
            mcp_json(status, output)
        }
        Ok(None) | Err(_) => mcp_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            id,
            -32603,
            "AgentFox request failed",
        ),
    }
}

async fn protected_resource_metadata(
    State(state): State<Arc<ServerState>>,
    headers: HeaderMap,
) -> Response {
    if !valid_mcp_host(&headers, &state.config) || !valid_mcp_origin(&headers, &state.config) {
        return mcp_error(
            StatusCode::FORBIDDEN,
            None,
            -32000,
            "invalid Host or Origin",
        );
    }
    let Ok(authorization_server) = std::env::var("AGENTFOX_MCP_AUTHORIZATION_SERVER") else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let Ok(url) = url::Url::parse(&authorization_server) else {
        return mcp_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            None,
            -32603,
            "invalid authorization server URI",
        );
    };
    if url.scheme() != "https" {
        return mcp_error(
            StatusCode::INTERNAL_SERVER_ERROR,
            None,
            -32603,
            "authorization server must use HTTPS",
        );
    }
    mcp_json(
        StatusCode::OK,
        json!({
            "resource": mcp_resource(&state.config),
            "authorization_servers": [authorization_server],
            "scopes_supported": ["agentfox:control"],
            "bearer_methods_supported": ["header"],
        }),
    )
}

async fn handler(
    State(state): State<Arc<ServerState>>,
    method: Method,
    uri: OriginalUri,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    let path = uri.path().to_string();
    state.touch();
    if let Err(e) = authorized(&headers, &state.config, &path) {
        return error_response(&e);
    }
    let parsed_body = match read_body(&headers, body).await {
        Ok(b) => b,
        Err(e) => return error_response(&e),
    };
    let timeout_seconds =
        operation_timeout(parsed_body.as_ref(), state.config.request_timeout_seconds);
    match tokio::time::timeout(
        Duration::from_secs_f64(timeout_seconds),
        dispatch(&state, &method, &path, parsed_body),
    )
    .await
    {
        Ok(Ok((status, payload))) => {
            let status_code = StatusCode::from_u16(status).unwrap_or(StatusCode::OK);
            (status_code, axum::Json(payload)).into_response()
        }
        Ok(Err(e)) => error_response(&e),
        Err(_) => error_response(&DaemonError::new(
            504,
            "timeout",
            "Browser operation timed out",
        )),
    }
}

async fn idle_reaper(state: Arc<ServerState>, idle_seconds: f64, shutdown_tx: watch::Sender<bool>) {
    let mut tick = tokio::time::interval(Duration::from_secs(5));
    loop {
        tick.tick().await;
        let last = *state.last_request_at.lock().unwrap();
        let has_event_followers = !state
            .event_followers
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .is_empty();
        if !has_event_followers && last.elapsed() >= Duration::from_secs_f64(idle_seconds) {
            let _ = shutdown_tx.send(true);
            return;
        }
    }
}

pub async fn serve_forever(config: DaemonConfig) -> Result<(), String> {
    config.validate().map_err(|e| e.0)?;
    let backend = std::env::var("AGENTFOX_BACKEND").unwrap_or_else(|_| "native-bidi-v2".into());
    if backend != "native-bidi-v2" {
        return Err("AGENTFOX_BACKEND must be native-bidi-v2".into());
    }
    crate::browser::prepare_private_directory(&config.state_dir)?;
    let registry = Arc::new(BrowserSessionRegistry::from_env(config.profile_root())?);
    let last_request_at = Arc::new(StdMutex::new(Instant::now()));
    let state = Arc::new(ServerState {
        config: config.clone(),
        registry,
        last_request_at,
        event_follower_limit: Arc::new(Semaphore::new(MAX_EVENT_FOLLOWERS)),
        event_followers: Arc::new(StdMutex::new(HashMap::new())),
        mcp_authorizations: Arc::new(Semaphore::new(MAX_ACTIVE_MCP_AUTHORIZATIONS)),
        mcp_requests: Arc::new(StdMutex::new(McpRequests::default())),
    });

    let app = Router::new()
        .route("/health", get(handler))
        .route(
            "/mcp",
            post(mcp_handler).layer(axum::extract::DefaultBodyLimit::max(MAX_BODY_BYTES)),
        )
        .route("/v1/events", get(events_handler))
        .route(
            "/.well-known/oauth-protected-resource",
            get(protected_resource_metadata),
        )
        .route(
            "/.well-known/oauth-protected-resource/mcp",
            get(protected_resource_metadata),
        )
        .route("/capabilities", get(handler))
        .route("/sessions", get(handler).delete(handler))
        .route("/sessions/{id}", delete(handler))
        .route("/command", post(handler))
        .route("/sessions/{id}/commands/{cmd}", post(handler))
        .fallback(handler)
        .with_state(state.clone());

    let listener = TcpListener::bind((config.host.as_str(), config.port))
        .await
        .map_err(|e| format!("bind {}:{}: {e}", config.host, config.port))?;

    std::fs::write(config.pid_file(), std::process::id().to_string()).map_err(|e| e.to_string())?;
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    if let Some(idle) = config.idle_timeout_seconds {
        tokio::spawn(idle_reaper(state.clone(), idle, shutdown_tx.clone()));
    }
    println!(
        "agentfox-daemon (native-bidi-v2) listening on http://{}:{}",
        config.host, config.port
    );

    // Graceful shutdown on SIGTERM/SIGINT closes every Firefox session before exit.
    {
        let shutdown_tx2 = shutdown_tx.clone();
        let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
            .map_err(|e| format!("signal handler: {e}"))?;
        let mut sigint = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::interrupt())
            .map_err(|e| format!("signal handler: {e}"))?;
        tokio::spawn(async move {
            tokio::select! {
                _ = sigterm.recv() => {}
                _ = sigint.recv() => {}
            }
            let _ = shutdown_tx2.send(true);
        });
        let _ = shutdown_rx.clone();
    }
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .with_graceful_shutdown(async move {
        let mut rx = shutdown_rx;
        while !*rx.borrow() {
            if rx.changed().await.is_err() {
                break;
            }
        }
    })
    .await
    .map_err(|e| format!("server error: {e}"))?;

    // Cleanup.
    state.registry.close_all().await.ok();
    let _ = std::fs::remove_file(config.pid_file());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn http_command_routes_match_canonical_registry() {
        assert_eq!(COMMAND_ROUTES, crate::capabilities::HTTP_COMMAND_ROUTES);
    }

    #[test]
    fn event_query_accepts_repeated_filters_and_rejects_ambiguous_inputs() {
        let query = parse_event_query(Some(
            "session=trader-x&kind=browser.notification&kind=browser.session-disconnected&origin=https%3A%2F%2Fx.com",
        ))
        .unwrap();
        assert_eq!(query.session, "trader-x");
        assert!(query.filter.matches(&json!({
            "kind": "browser.notification",
            "origin": "https://x.com"
        })));
        assert!(query
            .filter
            .matches(&json!({"kind": "browser.session-disconnected"})));
        assert!(!query.filter.matches(&json!({
            "kind": "browser.notification",
            "origin": "https://example.com"
        })));
        for raw in [
            "session=trader-x&session=other",
            "session=trader-x&kind=unknown",
            "session=trader-x&origin=file%3A%2F%2F%2Ftmp",
            "session=trader-x&origin=https%3A%2F%2Fx.com%2Fpath",
            "session=trader-x&unknown=value",
        ] {
            assert!(parse_event_query(Some(raw)).is_err(), "raw={raw}");
        }
    }

    #[test]
    fn event_cursor_defaults_to_now_and_explicit_zero_replays_history() {
        let headers = HeaderMap::new();
        assert_eq!(event_stream_cursor(&headers, 42).unwrap(), (42, false));

        let mut headers = HeaderMap::new();
        headers.insert("last-event-id", "0".parse().unwrap());
        assert_eq!(event_stream_cursor(&headers, 42).unwrap(), (0, true));
        headers.insert("last-event-id", "invalid".parse().unwrap());
        assert!(event_stream_cursor(&headers, 42).is_err());
    }

    fn event_test_state(registry: BrowserSessionRegistry) -> ServerState {
        ServerState {
            config: DaemonConfig {
                host: "127.0.0.1".into(),
                port: 18_764,
                api_token: None,
                state_dir: std::env::temp_dir().join("agentfox-event-follower-test"),
                request_timeout_seconds: 60.0,
                idle_timeout_seconds: None,
                allow_unsafe_network: false,
                build_id: "test".into(),
            },
            registry: Arc::new(registry),
            last_request_at: Arc::new(StdMutex::new(Instant::now())),
            event_follower_limit: Arc::new(Semaphore::new(MAX_EVENT_FOLLOWERS)),
            event_followers: Arc::new(StdMutex::new(HashMap::new())),
            mcp_authorizations: Arc::new(Semaphore::new(MAX_ACTIVE_MCP_AUTHORIZATIONS)),
            mcp_requests: Arc::new(StdMutex::new(McpRequests::default())),
        }
    }

    #[test]
    fn event_follower_limits_are_owner_and_session_scoped() {
        let state = event_test_state(BrowserSessionRegistry::unstarted_for_test(
            std::env::temp_dir().join("agentfox-event-follower-profiles"),
        ));
        let mut followers = (0..MAX_EVENT_FOLLOWERS_PER_SESSION)
            .map(|_| acquire_event_follower(&state, "owner-a", "session-a").unwrap())
            .collect::<Vec<_>>();
        assert_eq!(
            acquire_event_follower(&state, "owner-a", "session-a")
                .err()
                .unwrap()
                .status,
            429
        );
        assert!(acquire_event_follower(&state, "owner-b", "session-a").is_ok());
        followers.pop();
        assert!(acquire_event_follower(&state, "owner-a", "session-a").is_ok());
    }

    #[tokio::test]
    async fn native_http_admission_uses_the_canonical_contract_before_dispatch() {
        let state = event_test_state(BrowserSessionRegistry::unstarted_for_test(
            std::env::temp_dir().join("agentfox-unreached-http-admission"),
        ));
        let error = execute_request(&state, &"a".repeat(129), "open", &json!({}))
            .await
            .unwrap_err();
        assert_eq!(error.status, 400);
        assert!(error.message.contains("1..128"));
        let error = execute_request(&state, "missing", "inspect", &json!({"depth":0}))
            .await
            .unwrap_err();
        assert_eq!(error.status, 400);
        assert!(error.message.contains("canonical schema"));
        let error = execute_request(&state, "missing", "inspect", &json!({"unknown":true}))
            .await
            .unwrap_err();
        assert_eq!(error.status, 400);
        assert!(error.message.contains("Unknown payload field"));
    }

    async fn scripted_native_registry(
        name: &str,
        steps: impl IntoIterator<Item = (&'static str, Result<Value, &'static str>)>,
    ) -> (BrowserSessionRegistry, Arc<ScriptedBidi>) {
        let script = ScriptedBidi::new(steps);
        let registry = BrowserSessionRegistry::with_scripted_session_for_test(
            std::env::temp_dir().join(format!("agentfox-scripted-{name}")),
            name,
            script.clone(),
        )
        .await;
        (registry, script)
    }

    fn clean_test_directory(name: &str) -> std::path::PathBuf {
        let path = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&path);
        path
    }

    #[tokio::test]
    async fn lifecycle_start_compensation_is_transactional_and_fail_closed() {
        let tree = || {
            (
                "browsingContext.getTree",
                Ok(json!({"contexts":[{"context":"top","url":"about:blank"}]})),
            )
        };

        let (registry, script) = scripted_native_registry(
            "download-compensated",
            [
                tree(),
                ("browser.setDownloadBehavior", Ok(json!({}))),
                ("session.subscribe", Err("subscribe failed")),
                ("browser.setDownloadBehavior", Ok(json!({}))),
            ],
        )
        .await;
        let error = registry
            .execute(
                "download-compensated",
                "download",
                &json!({"action":"start","path":clean_test_directory("agentfox-download-compensated")}),
            )
            .await
            .unwrap_err();
        assert!(
            error.message.contains("subscribe failed"),
            "{}",
            error.message
        );
        assert!(registry
            .pipe_failure_for_test("download-compensated")
            .await
            .is_none());
        assert!(registry
            .lifecycle_state_for_test("download-compensated")
            .await["download"]
            .is_null());
        script.assert_finished();

        let (registry, script) = scripted_native_registry(
            "download-rollback-failed",
            [
                tree(),
                ("browser.setDownloadBehavior", Ok(json!({}))),
                ("session.subscribe", Err("subscribe failed")),
                (
                    "browser.setDownloadBehavior",
                    Err("behavior rollback failed"),
                ),
            ],
        )
        .await;
        let error = registry
            .execute(
                "download-rollback-failed",
                "download",
                &json!({"action":"start","path":clean_test_directory("agentfox-download-rollback-failed")}),
            )
            .await
            .unwrap_err();
        assert!(error.message.contains("behavior rollback failed"));
        assert!(registry
            .pipe_failure_for_test("download-rollback-failed")
            .await
            .is_some());
        let state = registry
            .lifecycle_state_for_test("download-rollback-failed")
            .await;
        assert_eq!(state["download"]["behavior"], true);
        assert!(state["download"]["poisoned"].is_string());
        script.assert_finished();

        let (registry, script) = scripted_native_registry(
            "download-missing-id",
            [
                tree(),
                ("browser.setDownloadBehavior", Ok(json!({}))),
                ("session.subscribe", Ok(json!({}))),
            ],
        )
        .await;
        let error = registry
            .execute(
                "download-missing-id",
                "download",
                &json!({"action":"start","path":clean_test_directory("agentfox-download-missing-id")}),
            )
            .await
            .unwrap_err();
        assert!(error.message.contains("returned no id"));
        assert!(registry
            .pipe_failure_for_test("download-missing-id")
            .await
            .is_some());
        assert_eq!(
            registry
                .lifecycle_state_for_test("download-missing-id")
                .await["download"]["unknownSubscription"],
            true
        );
        script.assert_finished();

        for unsubscribe in [Ok(json!({})), Err("unsubscribe rollback failed")] {
            let name = if unsubscribe.is_ok() {
                "network-collector-compensated"
            } else {
                "network-collector-rollback-failed"
            };
            let (registry, script) = scripted_native_registry(
                name,
                [
                    tree(),
                    ("session.subscribe", Ok(json!({"subscription":"sub"}))),
                    ("network.addDataCollector", Err("collector failed")),
                    ("session.unsubscribe", unsubscribe),
                ],
            )
            .await;
            let error = registry
                .execute(
                    name,
                    "network",
                    &json!({"action":"start","capture_bodies":true,"capture_streams":false}),
                )
                .await
                .unwrap_err();
            assert!(error.message.contains("collector failed"));
            assert_eq!(
                registry.pipe_failure_for_test(name).await.is_some(),
                name.ends_with("failed")
            );
            let state = registry.lifecycle_state_for_test(name).await;
            if name.ends_with("failed") {
                assert_eq!(state["network"]["subscription"], "sub");
            } else {
                assert!(state["network"].is_null());
            }
            script.assert_finished();
        }

        for compensation_fails in [false, true] {
            let name = if compensation_fails {
                "network-stream-rollback-failed"
            } else {
                "network-stream-compensated"
            };
            let remove = if compensation_fails {
                Err("collector rollback failed")
            } else {
                Ok(json!({}))
            };
            let unsubscribe = if compensation_fails {
                Err("unsubscribe rollback failed")
            } else {
                Ok(json!({}))
            };
            let (registry, script) = scripted_native_registry(
                name,
                [
                    tree(),
                    ("session.subscribe", Ok(json!({"subscription":"sub"}))),
                    (
                        "network.addDataCollector",
                        Ok(json!({"collector":"collector"})),
                    ),
                    (
                        "agentfox:browser.webSocketHistoryStart",
                        Err("stream start failed"),
                    ),
                    ("network.removeDataCollector", remove),
                    ("session.unsubscribe", unsubscribe),
                ],
            )
            .await;
            let error = registry
                .execute(
                    name,
                    "network",
                    &json!({"action":"start","capture_bodies":true,"capture_streams":true}),
                )
                .await
                .unwrap_err();
            assert!(error.message.contains("stream start failed"));
            assert_eq!(
                registry.pipe_failure_for_test(name).await.is_some(),
                compensation_fails
            );
            script.assert_finished();
        }

        for (name, steps, field) in [
            (
                "network-missing-subscription",
                vec![tree(), ("session.subscribe", Ok(json!({})))],
                "unknownSubscription",
            ),
            (
                "network-missing-collector",
                vec![
                    tree(),
                    ("session.subscribe", Ok(json!({"subscription":"sub"}))),
                    ("network.addDataCollector", Ok(json!({}))),
                ],
                "unknownCollector",
            ),
        ] {
            let (registry, script) = scripted_native_registry(name, steps).await;
            let error = registry.execute(name, "network", &json!({"action":"start","capture_bodies":name.ends_with("collector"),"capture_streams":false})).await.unwrap_err();
            assert!(error.message.contains("returned no id"));
            assert!(registry.pipe_failure_for_test(name).await.is_some());
            assert_eq!(
                registry.lifecycle_state_for_test(name).await["network"][field],
                true
            );
            script.assert_finished();
        }

        let (registry, script) = scripted_native_registry(
            "network-clear-missing-collector",
            [
                tree(),
                ("session.subscribe", Ok(json!({"subscription":"sub"}))),
                ("network.addDataCollector", Ok(json!({"collector":"old"}))),
                ("agentfox:browser.webSocketHistoryStart", Ok(json!({}))),
                tree(),
                ("agentfox:browser.webSocketHistoryClear", Ok(json!({}))),
                ("network.addDataCollector", Ok(json!({}))),
            ],
        )
        .await;
        registry
            .execute(
                "network-clear-missing-collector",
                "network",
                &json!({"action":"start","capture_bodies":true}),
            )
            .await
            .unwrap();
        let error = registry
            .execute(
                "network-clear-missing-collector",
                "network",
                &json!({"action":"clear"}),
            )
            .await
            .unwrap_err();
        assert!(error
            .message
            .contains("replacement network collector returned no id"));
        assert!(registry
            .pipe_failure_for_test("network-clear-missing-collector")
            .await
            .is_some());
        assert_eq!(
            registry
                .lifecycle_state_for_test("network-clear-missing-collector")
                .await["network"]["unknownCollector"],
            true
        );
        script.assert_finished();

        for unsubscribe in [Ok(json!({})), Err("unsubscribe rollback failed")] {
            let name = if unsubscribe.is_ok() {
                "console-worker-compensated"
            } else {
                "console-worker-rollback-failed"
            };
            let (registry, script) = scripted_native_registry(
                name,
                [
                    tree(),
                    ("session.subscribe", Ok(json!({"subscription":"sub"}))),
                    (
                        "agentfox:browser.workerConsoleStart",
                        Err("worker start failed"),
                    ),
                    ("session.unsubscribe", unsubscribe),
                ],
            )
            .await;
            let error = registry
                .execute(name, "console", &json!({"action":"start"}))
                .await
                .unwrap_err();
            assert!(error.message.contains("worker start failed"));
            assert_eq!(
                registry.pipe_failure_for_test(name).await.is_some(),
                name.ends_with("failed")
            );
            script.assert_finished();
        }

        let (registry, script) = scripted_native_registry(
            "console-missing-id",
            [tree(), ("session.subscribe", Ok(json!({})))],
        )
        .await;
        let error = registry
            .execute("console-missing-id", "console", &json!({"action":"start"}))
            .await
            .unwrap_err();
        assert!(error.message.contains("returned no id"));
        assert!(registry
            .pipe_failure_for_test("console-missing-id")
            .await
            .is_some());
        assert_eq!(
            registry
                .lifecycle_state_for_test("console-missing-id")
                .await["console"]["unknownSubscription"],
            true
        );
        script.assert_finished();
        for name in [
            "agentfox-download-compensated",
            "agentfox-download-rollback-failed",
            "agentfox-download-missing-id",
        ] {
            std::fs::remove_dir_all(std::env::temp_dir().join(name)).unwrap();
        }
    }

    #[tokio::test]
    async fn cancelled_http_request_does_not_cancel_an_admitted_lifecycle_task() {
        let (script, started, release) = ScriptedBidi::blocking(
            [
                (
                    "browsingContext.getTree",
                    Ok(json!({"contexts":[{"context":"top","url":"about:blank"}]})),
                ),
                ("session.subscribe", Ok(json!({"subscription":"sub"}))),
                ("agentfox:browser.webSocketHistoryStart", Ok(json!({}))),
            ],
            "agentfox:browser.webSocketHistoryStart",
        );
        let registry = BrowserSessionRegistry::with_scripted_session_for_test(
            std::env::temp_dir().join("agentfox-mcp-cancel-lifecycle"),
            "cancel-lifecycle",
            script.clone(),
        )
        .await;
        let child = registry
            .test_child_id("cancel-lifecycle")
            .await
            .expect("test browser sentinel is running");
        let child_path = std::path::PathBuf::from(format!("/proc/{child}"));
        let registry = Arc::new(registry);
        let config = crate::config::load_config_from_env().unwrap();
        let state = Arc::new(ServerState {
            config,
            registry: registry.clone(),
            last_request_at: Arc::new(StdMutex::new(Instant::now())),
            event_follower_limit: Arc::new(Semaphore::new(MAX_EVENT_FOLLOWERS)),
            event_followers: Arc::new(StdMutex::new(HashMap::new())),
            mcp_authorizations: Arc::new(Semaphore::new(MAX_ACTIVE_MCP_AUTHORIZATIONS)),
            mcp_requests: Arc::new(StdMutex::new(McpRequests::default())),
        });
        let input = json!({
            "jsonrpc":"2.0",
            "id":92,
            "method":"tools/call",
            "params":{
                "name":"browser.command",
                "arguments":{
                    "session":"cancel-lifecycle",
                    "command":"network",
                    "payload":{"action":"start","capture_bodies":false,"capture_streams":true}
                }
            }
        });
        let execution_state = state.clone();
        let task = tokio::spawn(async move {
            process_http_mcp_message(
                &execution_state,
                crate::browser::LOCAL_SESSION_OWNER,
                &input,
                |_, _| {},
            )
            .await
        });
        tokio::time::timeout(Duration::from_secs(1), started.notified())
            .await
            .expect("lifecycle command was not admitted");
        assert!(
            child_path.exists(),
            "test browser sentinel exited during admitted lifecycle work"
        );
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        assert_eq!(
            registry
                .lifecycle_task_count_for_test("cancel-lifecycle")
                .await,
            1
        );
        release.notify_one();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while !registry
            .network_recording_for_test("cancel-lifecycle")
            .await
            || registry
                .lifecycle_task_count_for_test("cancel-lifecycle")
                .await
                != 0
        {
            assert!(
                tokio::time::Instant::now() < deadline,
                "lifecycle task did not finish after cancellation"
            );
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        script.assert_finished();
        drop(state);
        drop(registry);
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while child_path.exists() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            !child_path.exists(),
            "test browser sentinel survived registry drop"
        );
    }

    #[tokio::test]
    async fn command_event_wait_shares_sse_slots_and_requires_stream_generation() {
        use crate::browser::LOCAL_SESSION_OWNER;
        let (registry, _) = scripted_native_registry("event-quota", []).await;
        let state = event_test_state(registry);
        let request =
            |payload| Some(json!({"session":"event-quota","command":"events","payload":payload}));
        let (_, initial) = dispatch(&state, &Method::POST, "/command", request(json!({})))
            .await
            .unwrap();
        let error = dispatch(
            &state,
            &Method::POST,
            "/command",
            request(json!({"after":"1"})),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "bad_request");
        assert!(error.message.contains("stream_id"));
        let error = dispatch(
            &state,
            &Method::POST,
            "/command",
            request(json!({"after":"0","stream_id":"stale"})),
        )
        .await
        .unwrap_err();
        assert_eq!(error.code, "event_stream_reset");
        let page = dispatch(
            &state,
            &Method::POST,
            "/command",
            request(json!({"after":initial["nextCursor"],"stream_id":initial["streamId"]})),
        )
        .await
        .unwrap()
        .1;
        assert_eq!(page["streamId"], initial["streamId"]);

        let permits = (0..MAX_EVENT_FOLLOWERS_PER_SESSION)
            .map(|_| acquire_event_follower(&state, LOCAL_SESSION_OWNER, "event-quota").unwrap())
            .collect::<Vec<_>>();
        let wait = || request(json!({"action":"wait","wait_ms":1}));
        let error = dispatch(&state, &Method::POST, "/command", wait())
            .await
            .unwrap_err();
        assert_eq!(error.code, "too_many_event_followers");
        drop(permits);
        assert_eq!(
            dispatch(&state, &Method::POST, "/command", wait())
                .await
                .unwrap()
                .1["timedOut"],
            true
        );
    }

    #[test]
    fn mcp_cancel_is_scoped_and_old_generation_cannot_remove_reused_id() {
        let peer = "127.0.0.1:10001".parse().unwrap();
        let other_peer = "127.0.0.1:10002".parse().unwrap();
        let mut headers = HeaderMap::new();
        headers.insert("authorization", HeaderValue::from_static("Bearer one"));
        let client = McpClient::from_headers(&headers, peer).unwrap();
        let other_connection = McpClient::from_headers(&headers, other_peer).unwrap();
        headers.insert("authorization", HeaderValue::from_static("Bearer two"));
        let other_credential = McpClient::from_headers(&headers, peer).unwrap();
        let key = McpRequestKey {
            owner: "owner-a".into(),
            client,
            id: "7".into(),
        };
        let requests = Arc::new(StdMutex::new(McpRequests::default()));
        let (first, mut cancelled) = ActiveMcpRequest::admit(&requests, key.clone()).unwrap();
        assert!(matches!(
            ActiveMcpRequest::admit(&requests, key.clone()),
            Err(McpAdmission::Duplicate)
        ));

        for other in [
            McpRequestKey {
                owner: "owner-b".into(),
                ..key.clone()
            },
            McpRequestKey {
                client: other_connection,
                ..key.clone()
            },
            McpRequestKey {
                client: other_credential,
                ..key.clone()
            },
        ] {
            let (_other, mut other_cancelled) =
                ActiveMcpRequest::admit(&requests, other.clone()).unwrap();
            ActiveMcpRequest::cancel(&requests, &other);
            assert!(*other_cancelled.borrow_and_update());
            assert!(!cancelled.has_changed().unwrap());
        }

        ActiveMcpRequest::cancel(&requests, &key);
        assert!(*cancelled.borrow_and_update());
        let (_replacement, replacement_cancelled) =
            ActiveMcpRequest::admit(&requests, key.clone()).unwrap();
        drop(first);
        assert!(matches!(
            ActiveMcpRequest::admit(&requests, key.clone()),
            Err(McpAdmission::Duplicate)
        ));
        assert!(!replacement_cancelled.has_changed().unwrap());
        assert_eq!(
            mcp_cancelled(&json!({"id":7})),
            json!({
                "jsonrpc":"2.0","id":7,"error":{"code":-32800,"message":"AgentFox request cancelled"},
            })
        );
    }

    #[test]
    fn latest_mcp_headers_and_token_checks_are_strict() {
        assert!(constant_time_eq(b"Bearer same", b"Bearer same"));
        assert!(!constant_time_eq(b"Bearer same", b"Bearer other"));
        assert!(!constant_time_eq(b"short", b"longer"));
        assert_eq!(MAX_ACTIVE_MCP_AUTHORIZATIONS, 64);
        assert_eq!(MAX_ACTIVE_MCP_REQUESTS, 256);
        assert_eq!(MAX_ACTIVE_MCP_REQUESTS_PER_OWNER, 32);

        let body = json!({
            "jsonrpc":"2.0",
            "id":1,
            "method":"tools/call",
            "params":{
                "name":"browser.command",
                "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}
            }
        });
        let mut headers = HeaderMap::new();
        headers.insert(
            "accept",
            HeaderValue::from_static("application/json, text/event-stream"),
        );
        headers.insert("content-type", HeaderValue::from_static("application/json"));
        headers.insert(
            "mcp-protocol-version",
            HeaderValue::from_static("2026-07-28"),
        );
        headers.insert("mcp-method", HeaderValue::from_static("tools/call"));
        headers.insert("mcp-name", HeaderValue::from_static("browser.command"));
        assert!(validate_mcp_headers(&headers, &body).is_ok());
        headers.insert("mcp-name", HeaderValue::from_static("browser.act"));
        assert_eq!(
            validate_mcp_headers(&headers, &body),
            Err("Mcp-Name does not match the request body")
        );
    }

    #[test]
    fn oauth_introspection_requires_active_audience_and_scope() {
        let resource = "https://resource.example/mcp";
        let principal = validate_introspection(
            &json!({"active":true,"aud":[resource],"scope":"openid agentfox:control","sub":"user/42"}),
            resource,
        )
        .unwrap();
        assert_eq!(principal_from_subject("user/42").unwrap(), principal);
        assert_eq!(
            validate_introspection(
                &json!({"active":true,"aud":["https://other.example"],"scope":"agentfox:control","sub":"user"}),
                resource
            ),
            Err(McpAuthFailure::Unauthorized)
        );
        assert_eq!(
            validate_introspection(
                &json!({"active":true,"resource":resource,"scope":"openid","sub":"user"}),
                resource
            ),
            Err(McpAuthFailure::InsufficientScope)
        );
        assert_eq!(
            validate_introspection(
                &json!({"active":false,"resource":resource,"scope":"agentfox:control","sub":"user"}),
                resource
            ),
            Err(McpAuthFailure::Unauthorized)
        );
        assert_eq!(
            validate_introspection(
                &json!({"active":true,"resource":resource,"scope":"agentfox:control"}),
                resource
            ),
            Err(McpAuthFailure::Unauthorized)
        );
    }

    #[test]
    fn mcp_timeout_matches_direct_commands_and_bounds_runs() {
        let capture = crate::capabilities::normalize_mcp_call(
            "browser.command",
            &json!({
                "command":"website-scroll-snapshot",
                "payload":{"path":"/tmp/x.png","steps":8.0,"tail_frames":1.0,"delay_ms":0.0,"asset_wait_ms":0.0}
            }),
        )
        .unwrap();
        assert_eq!(mcp_operation_timeout(&capture, 120.0), 360.0);
        let run = crate::capabilities::normalize_mcp_call(
            "browser.run",
            &json!({"steps":[{"action":"reload"},{"action":"reload"}]}),
        )
        .unwrap();
        assert_eq!(mcp_operation_timeout(&run, 120.0), 240.0);

        let derived_capture = crate::capabilities::normalize_mcp_call(
            "browser.run",
            &json!({"steps":[{"action":"capture","path":"/tmp/x.png","steps":8,"tail_frames":1,"delay_ms":0,"asset_wait_ms":0}]}),
        )
        .unwrap();
        assert_eq!(mcp_operation_timeout(&derived_capture, 120.0), 360.0);
        let explicit_capture = crate::capabilities::normalize_mcp_call(
            "browser.run",
            &json!({"steps":[{"action":"capture","path":"/tmp/x.png","operation_timeout_seconds":500}]}),
        )
        .unwrap();
        assert_eq!(mcp_operation_timeout(&explicit_capture, 120.0), 500.0);
        let mixed = crate::capabilities::normalize_mcp_call(
            "browser.run",
            &json!({"steps":[{"action":"reload"},{"action":"capture","path":"/tmp/x.png","operation_timeout_seconds":500}]}),
        )
        .unwrap();
        assert_eq!(mcp_operation_timeout(&mixed, 120.0), 620.0);
    }

    #[test]
    fn packed_capture_timeout_is_derived_and_bounded() {
        let request = json!({
            "command": "website-scroll-snapshot",
            "payload": {"steps": 8.0, "tail_frames": 1.0, "delay_ms": 0.0, "asset_wait_ms": 0.0}
        });
        assert_eq!(operation_timeout(Some(&request), 120.0), 360.0);

        let with_initial_wait = json!({
            "command": "website-scroll-snapshot",
            "payload": {"steps": 1, "tail_frames": 0, "delay_ms": 0, "asset_wait_ms": 0, "initial_wait_ms":120000}
        });
        assert_eq!(operation_timeout(Some(&with_initial_wait), 120.0), 320.0);

        let oversized = json!({
            "command": "website-scroll-snapshot",
            "payload": {"steps": u64::MAX, "tail_frames": u64::MAX, "delay_ms": u64::MAX, "asset_wait_ms": u64::MAX, "initial_wait_ms":u64::MAX}
        });
        assert_eq!(operation_timeout(Some(&oversized), 120.0), 21600.0);
    }
}
