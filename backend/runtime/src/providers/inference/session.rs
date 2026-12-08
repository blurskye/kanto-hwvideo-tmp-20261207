//! Optional Responses session transport. The runtime store owns the bounded
//! pool; authentication is revalidated before every call by provider_client.
#[cfg(test)]
mod tests;

use super::*;
use futures_util::{FutureExt, SinkExt, StreamExt};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio_tungstenite::{
    tungstenite::{
        self,
        client::IntoClientRequest,
        protocol::{Message, WebSocketConfig},
    },
    MaybeTlsStream, WebSocketStream,
};

/// Prevent the outer run retry policy from replaying a generation whose
/// acceptance is uncertain, including TTFT errors shared with HTTP code.
pub struct SessionFailure(pub anyhow::Error);
impl std::fmt::Debug for SessionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SessionFailure { protected_cause: redacted }")
    }
}
impl std::fmt::Display for SessionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if let Some(timeout) = self.0.downcast_ref::<ProviderTimeout>() {
            return write!(f, "{timeout}; work was not automatically resubmitted.");
        }
        if let Some(missing) = self
            .0
            .downcast_ref::<crate::providers::operations::realtime::MissingRecording>()
        {
            // Typed local error, not upstream detail or a retryable failure.
            return write!(f, "{missing}");
        }
        f.write_str("Provider session did not complete; work was not automatically resubmitted.")
    }
}
impl std::error::Error for SessionFailure {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(self.0.as_ref())
    }
}

pub(crate) fn tls_connector() -> anyhow::Result<tokio_tungstenite::Connector> {
    // SQLx enables ring and reqwest enables aws-lc. Never let Rustls guess a
    // process-global provider when both exist; keep this choice connection-local.
    let config = rustls::ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::aws_lc_rs::default_provider(),
    ))
    .with_safe_default_protocol_versions()?
    .with_root_certificates(rustls::RootCertStore::from_iter(
        webpki_roots::TLS_SERVER_ROOTS.iter().cloned(),
    ))
    .with_no_client_auth();
    Ok(tokio_tungstenite::Connector::Rustls(Arc::new(config)))
}

const CAPACITY: usize = 8;
const IDLE: Duration = Duration::from_secs(300);
const MAX_CHECKPOINT: usize = 4 * 1024 * 1024;
pub(crate) type Socket = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

#[derive(Default)]
pub struct Pool(
    Mutex<HashMap<String, Arc<tokio::sync::Mutex<Session>>>>,
    pub(crate) crate::providers::operations::realtime::session::Sessions,
);
struct Session {
    connection: Option<Connection>,
    http_only: bool,
    used: Instant,
}
struct Connection {
    socket: Socket,
    opened: Instant,
    checkpoint: Option<Checkpoint>,
}
#[derive(Clone)]
struct Checkpoint {
    request: Value,
    output: Vec<Value>,
    id: String,
}

impl Pool {
    fn get(&self, key: String) -> anyhow::Result<Option<Arc<tokio::sync::Mutex<Session>>>> {
        let mut entries = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("Provider session pool unavailable."))?;
        entries.retain(|_, entry| {
            entry
                .try_lock()
                .map_or(true, |entry| entry.used.elapsed() < IDLE)
        });
        if let Some(entry) = entries.get(&key) {
            return Ok(Some(entry.clone()));
        }
        if entries.len() >= CAPACITY {
            return Ok(None);
        }
        let entry = Arc::new(tokio::sync::Mutex::new(Session {
            connection: None,
            http_only: false,
            used: Instant::now(),
        }));
        entries.insert(key, entry.clone());
        Ok(Some(entry))
    }
}

fn identity(scope: &str, request: &providers::AuthenticatedRequest) -> anyhow::Result<String> {
    let mut headers = request.headers.clone();
    headers.sort_by(|a, b| (&a.name, &a.value).cmp(&(&b.name, &b.value)));
    let bytes = serde_json::to_vec(&(
        scope,
        &request.endpoint,
        headers
            .iter()
            .map(|h| (&h.name, &h.value))
            .collect::<Vec<_>>(),
    ))?;
    Ok(data_encoding::HEXLOWER.encode(&Sha256::digest(bytes)))
}

fn wire_body(body: &Value) -> anyhow::Result<Value> {
    let mut body = body.clone();
    let object = body
        .as_object_mut()
        .ok_or_else(|| anyhow::anyhow!("Responses body must be an object."))?;
    object.remove("stream");
    object.remove("previous_response_id");
    object.insert("type".into(), "response.create".into());
    Ok(body)
}

fn continuation(body: &Value, checkpoint: Option<&Checkpoint>) -> Option<Value> {
    let checkpoint = checkpoint?;
    let input = body.get("input")?.as_array()?;
    let previous = checkpoint.request.get("input")?.as_array()?;
    let mut invariant = body.clone();
    invariant.as_object_mut()?.remove("input");
    let mut old = checkpoint.request.clone();
    old.as_object_mut()?.remove("input");
    if invariant != old {
        tracing::debug!(target: "kanto::provider_session", reason = "configuration_changed", "Continuation declined");
        return None;
    }
    let length = previous.len().checked_add(checkpoint.output.len())?;
    if input.len() <= length
        || !previous
            .iter()
            .chain(&checkpoint.output)
            .zip(&input[..length])
            .all(|(old, new)| providers::same_responses_item(old, new))
    {
        tracing::debug!(target: "kanto::provider_session", reason = "input_prefix_changed_or_no_suffix", "Continuation declined");
        return None;
    }
    let mut next = body.clone();
    next["input"] = json!(&input[length..]);
    next["previous_response_id"] = checkpoint.id.clone().into();
    Some(next)
}

fn reusable(connection: &mut Connection) -> bool {
    // Observe queued idle closes/errors before sending any generation. A stale
    // socket can then reconnect with full input without an ambiguous replay.
    for _ in 0..16 {
        match connection.socket.next().now_or_never() {
            None => return true,
            Some(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => continue,
            _ => return false,
        }
    }
    false
}

/// Issued only on paths that have not attempted a response.create frame. It is
/// local transport evidence, not permission to mint/refund an accepted operation.
pub(crate) struct NoGenerationSent(());
pub(crate) enum StreamOutcome {
    HttpFallback(NoGenerationSent),
    Generation { completed: bool },
}
fn http_fallback() -> StreamOutcome {
    StreamOutcome::HttpFallback(NoGenerationSent(()))
}

pub(crate) async fn websocket_dispatch(
    network: &crate::configuration::network::CapturedHttpClient,
    guard: &dyn crate::configuration::network::HttpDispatchGuard,
    effect: crate::configuration::network::HttpDispatchEffect,
) -> anyhow::Result<()> {
    network.websocket_support().map_err(|_| anyhow::anyhow!(
        "Captured provider WebSocket egress cannot be enforced; no socket or request frame was sent."))?;
    network::dispatch(network).await?;
    guard.authorize_effect(effect).await?;
    // The original guard may wait for its writer. Never send from the earlier
    // egress snapshot after that wait (including saved-policy ABA).
    network::dispatch(network).await?;
    guard.authorize_after_transport().await?;
    Ok(())
}

/// Socket-local evidence for the SAME already claimed operation: the peer
/// explicitly rejected its cached continuation BEFORE acknowledging/returning
/// any generation. This non-cloneable seal cannot authorize another operation,
/// reopen a journal, refund a debit, reconnect or fall back to HTTP.
struct RejectedContinuation<'a> {
    network: &'a crate::configuration::network::CapturedHttpClient,
    guard: &'a dyn crate::configuration::network::HttpDispatchGuard,
}
impl RejectedContinuation<'_> {
    async fn authorize_full_input(self) -> anyhow::Result<()> {
        // Retain the original once-only Generation claim, rather than claim it
        // again. Both live effect authority and captured egress are rechecked.
        websocket_dispatch(
            self.network,
            self.guard,
            crate::configuration::network::HttpDispatchEffect::Current,
        )
        .await
    }
}

async fn closed(tx: &tokio::sync::mpsc::Sender<ChatStreamEvent>) {
    while !tx.is_closed() {
        tokio::time::sleep(Duration::from_millis(75)).await;
    }
}

/// Queue parsed events in order. An event leaves `parsed` only once the queue
/// has room for it, so a wait that is dropped by cancellation loses nothing:
/// what is not queued yet stays in `parsed` for the caller. Returns `false`
/// once the reader is gone.
async fn forward(
    tx: &tokio::sync::mpsc::Sender<ChatStreamEvent>,
    parsed: &mut VecDeque<ChatStreamEvent>,
) -> bool {
    while !parsed.is_empty() {
        let Ok(permit) = tx.reserve().await else {
            return false;
        };
        if let Some(event) = parsed.pop_front() {
            permit.send(event);
        }
    }
    true
}

/// Only sealed no-frame evidence permits HTTP on the SAME accepted operation.
/// A failed/ambiguous generation never falls back or retries automatically.
/// Cancellation ends the exchange, not what it already received: events parsed
/// from the socket reach `tx` before the cancellation is returned.
pub(crate) async fn stream(
    pool: &Pool,
    scope: &str,
    authenticated: &providers::AuthenticatedRequest,
    adapter: &dyn providers::ProviderAdapter,
    model: &providers::Model,
    tools: &[ToolDefinition],
    tx: &tokio::sync::mpsc::Sender<ChatStreamEvent>,
    scrub: &crate::credentials::scrub::Scrubber,
    network: &crate::configuration::network::CapturedHttpClient,
    guard: Arc<dyn crate::configuration::network::HttpDispatchGuard>,
    control: &super::attempt::AttemptControl,
) -> anyhow::Result<StreamOutcome> {
    // Applicability is immutable at capture. In particular a proxy/ambient
    // refusal cannot become a direct reconnect after policy/environment edits.
    websocket_dispatch(
        network,
        guard.as_ref(),
        crate::configuration::network::HttpDispatchEffect::Current,
    )
    .await?;
    let body = wire_body(&authenticated.body)?;
    if serde_json::to_vec(&body)?.len() > MAX_CHECKPOINT {
        return Ok(http_fallback());
    }
    let key = format!(
        "{}:egress-{}:identity-{:?}",
        identity(scope, authenticated)?,
        network.plan().revision,
        network.identity_revision()
    );
    let Some(entry) = pool.get(key)? else {
        return Ok(http_fallback());
    };
    // Events parsed from the socket but not yet queued outlive a dropped wait.
    let mut parsed = VecDeque::new();
    let result = tokio::select! {
        biased;
        _ = control.cancelled() => Err(super::attempt::AttemptCancelled.into()),
        _ = closed(tx) => Err(super::attempt::AttemptCancelled.into()),
        result = exchange(entry, authenticated, adapter, model, tools, tx, &mut parsed, body, scrub, network, guard) => result,
    };
    // Cancellation stops reading the socket, never the forwarding of events it
    // already delivered: queue what the dropped exchange had parsed.
    forward(tx, &mut parsed).await;
    result
}

async fn exchange(
    entry: Arc<tokio::sync::Mutex<Session>>,
    authenticated: &providers::AuthenticatedRequest,
    adapter: &dyn providers::ProviderAdapter,
    model: &providers::Model,
    tools: &[ToolDefinition],
    tx: &tokio::sync::mpsc::Sender<ChatStreamEvent>,
    parsed: &mut VecDeque<ChatStreamEvent>,
    body: Value,
    scrub: &crate::credentials::scrub::Scrubber,
    network: &crate::configuration::network::CapturedHttpClient,
    guard: Arc<dyn crate::configuration::network::HttpDispatchGuard>,
) -> anyhow::Result<StreamOutcome> {
    let mut session = entry.lock().await;
    // Waiting on another generation is not current effect authority. Take the
    // old socket first so a revoked operation cannot leave its replay reusable.
    let previous = session.connection.take();
    websocket_dispatch(
        network,
        guard.as_ref(),
        crate::configuration::network::HttpDispatchEffect::Current,
    )
    .await?;
    session.used = Instant::now();
    if session.http_only {
        return Ok(http_fallback());
    }
    // Taking ownership ensures cancellation/errors drop the socket and its
    // continuation rather than publishing a potentially half-consumed stream.
    let mut saved = previous.filter(|c| c.opened.elapsed() < Duration::from_secs(55 * 60));
    if saved
        .as_mut()
        .is_some_and(|connection| !reusable(connection))
    {
        saved = None;
    }
    let connection_reused = saved.is_some();
    let mut connection = match saved {
        Some(connection) => connection,
        None => {
            let mut url = url::Url::parse(&authenticated.endpoint)?;
            let scheme = match url.scheme() {
                "https" => "wss",
                "http" => "ws",
                _ => return Ok(http_fallback()),
            };
            url.set_scheme(scheme)
                .map_err(|_| anyhow::anyhow!("Invalid provider WebSocket URL."))?;
            let mut request = url.as_str().into_client_request()?;
            *request.headers_mut() = {
                let mut headers = request.headers().clone();
                headers.extend(headers_from_pairs(authenticated.headers.clone())?);
                headers.insert("openai-beta", "responses_websockets=2026-02-06".parse()?);
                network.apply_user_agent_headers(&mut headers);
                headers
            };
            let config = WebSocketConfig::default()
                .max_message_size(Some(8 * 1024 * 1024))
                .max_frame_size(Some(8 * 1024 * 1024));
            let connector = tls_connector()?;
            websocket_dispatch(
                network,
                guard.as_ref(),
                crate::configuration::network::HttpDispatchEffect::TransportProbe,
            )
            .await?;
            let connected = tokio::time::timeout(
                Duration::from_secs(10),
                tokio_tungstenite::connect_async_tls_with_config(
                    request,
                    Some(config),
                    true,
                    Some(connector),
                ),
            )
            .await;
            let socket = match connected {
                Ok(Ok((socket, _))) => socket,
                // No response.create was sent; ordinary HTTP is safe here.
                Ok(Err(tungstenite::Error::Http(response)))
                    if matches!(response.status().as_u16(), 400 | 404 | 405 | 426 | 501) =>
                {
                    session.http_only = true;
                    return Ok(http_fallback());
                }
                Ok(Err(_)) => {
                    anyhow::bail!("Provider WebSocket connection failed; no generation was sent.")
                }
                Err(_) => {
                    session.http_only = true;
                    return Ok(http_fallback());
                }
            };
            Connection {
                socket,
                opened: Instant::now(),
                checkpoint: None,
            }
        }
    };
    let checkpoint = connection.checkpoint.as_ref().filter(|checkpoint| {
        if scrub.contains(&checkpoint.id) {
            return false;
        }
        let mut clean = checkpoint.output.clone();
        scrub.replay_items(&mut clean);
        clean == checkpoint.output
    });
    let mut outgoing = continuation(&body, checkpoint).unwrap_or_else(|| body.clone());
    let mut retried = false;
    let mut rejected_continuation = None;
    loop {
        let incremental = outgoing.get("previous_response_id").is_some();
        if tracing::enabled!(target: "kanto::provider_session", tracing::Level::DEBUG) {
            let fingerprint = |value: &Value| -> anyhow::Result<String> {
                Ok(data_encoding::HEXLOWER.encode(&Sha256::digest(serde_json::to_vec(value)?)))
            };
            let mut configuration = body.clone();
            configuration
                .as_object_mut()
                .expect("validated Responses object")
                .remove("input");
            tracing::debug!(target: "kanto::provider_session",
                mode = if incremental { "incremental" } else { "full" },
                connection_reused,
                retried,
                configuration_sha256 = %fingerprint(&configuration)?,
                instructions_sha256 = %fingerprint(&body["instructions"])?,
                tools_sha256 = %fingerprint(&body["tools"])?,
                logical_input_items = body["input"].as_array().map_or(0, Vec::len),
                sent_input_items = outgoing["input"].as_array().map_or(0, Vec::len),
                full_bytes = serde_json::to_vec(&body)?.len(),
                sent_bytes = serde_json::to_vec(&outgoing)?.len(),
                "Responses dispatch");
        }
        let frame = Message::Text(serde_json::to_string(&outgoing)?.into());
        if let Some(proof) = rejected_continuation.take() {
            RejectedContinuation::authorize_full_input(proof).await?;
        } else {
            // Claim Generation ONCE. Only the explicit socket-local rejection
            // seal below may use this retained claim for the exact full input.
            websocket_dispatch(
                network,
                guard.as_ref(),
                crate::configuration::network::HttpDispatchEffect::Generation,
            )
            .await?;
        }
        // From this point onward a send failure is ambiguous: do not replay.
        tokio::time::timeout(Duration::from_secs(15), connection.socket.send(frame))
            .await
            .map_err(|_| anyhow::anyhow!("Lost the connection to the provider before it replied."))?
            .map_err(|_| {
                anyhow::anyhow!("Lost the connection to the provider before it replied.")
            })?;
        let mut parser = adapter.stream_parser(model, tools.to_vec());
        let mut framing = super::framing::StreamFraming::default();
        let mut observed = false;
        let mut generation_acknowledged = false;
        let mut deadline = tokio::time::Instant::now() + PROVIDER_TTFT_TIMEOUT;
        loop {
            let timeout = || {
                if observed {
                    ProviderTimeout::OutputIdle
                } else {
                    ProviderTimeout::FirstOutput
                }
            };
            if tokio::time::Instant::now() >= deadline {
                return Err(timeout().into());
            }
            let frame = tokio::time::timeout_at(deadline, connection.socket.next())
                .await
                .map_err(|_| timeout())?
                .ok_or_else(|| {
                    anyhow::anyhow!("The provider closed the connection before finishing.")
                })?
                .map_err(|_| anyhow::anyhow!("The provider connection failed."))?;
            let text = match frame {
                Message::Text(text) => text,
                Message::Ping(_) | Message::Pong(_) => continue,
                Message::Close(_) => {
                    anyhow::bail!("The provider closed the connection before finishing.")
                }
                _ => anyhow::bail!("Unexpected provider WebSocket frame."),
            };
            let event: Value = serde_json::from_str(&text)?;
            let code = event
                .pointer("/error/code")
                .or_else(|| event.pointer("/response/error/code"))
                .or_else(|| event.get("code"))
                .and_then(Value::as_str);
            let kind = event
                .get("type")
                .and_then(Value::as_str)
                .unwrap_or_default();
            if incremental
                && !observed
                && !generation_acknowledged
                && !retried
                && kind == "error"
                && code == Some("previous_response_not_found")
                && event
                    .get("status")
                    .is_none_or(|status| status.as_u64() == Some(400))
                && event
                    .pointer("/error/param")
                    .is_none_or(|param| param.as_str() == Some("previous_response_id"))
            {
                retried = true;
                connection.checkpoint = None;
                outgoing = body.clone();
                rejected_continuation = Some(RejectedContinuation {
                    network,
                    guard: guard.as_ref(),
                });
                break;
            }
            // Any earlier application frame (including created/in-progress,
            // private items, usage or an unfamiliar future event) defeats the
            // no-generation proof, even if no public text was decoded.
            generation_acknowledged = true;
            let ended = matches!(kind, "response.completed" | "response.done");
            // `response.done` can carry any terminal status; only a completed
            // response is a clean end that may seed a continuation.
            let complete = ended
                && event
                    .pointer("/response/status")
                    .and_then(Value::as_str)
                    .map_or(kind == "response.completed", |status| status == "completed");
            let terminal =
                ended || matches!(kind, "response.incomplete" | "response.failed" | "error");
            let items = parser.push(&format!("data: {text}\n\n"))?;
            let mut failure = parser.failure();
            for item in items {
                let item = super::public_stream_event(
                    scrub.provider_error_event(item),
                    &authenticated.headers,
                );
                if let Some(error) = &mut failure {
                    if let ChatStreamEvent::Error { message, .. } = &item {
                        error.message = message.clone();
                        continue;
                    }
                    if matches!(
                        item,
                        ChatStreamEvent::Finish {
                            reason: providers::FinishReason::Error
                        }
                    ) {
                        continue;
                    }
                }
                if meaningful_stream_event(&item) {
                    observed = true;
                    deadline = tokio::time::Instant::now() + PROVIDER_STREAM_IDLE_TIMEOUT;
                }
                framing.observe(&item);
                parsed.push_back(item);
            }
            if !forward(tx, parsed).await {
                return Ok(StreamOutcome::Generation { completed: false });
            }
            if let Some(failure) = failure {
                return Err(failure.into());
            }
            if !terminal {
                continue;
            }
            let mut output = None;
            for item in parser.finish()? {
                let item = super::public_stream_event(
                    scrub.provider_error_event(item),
                    &authenticated.headers,
                );
                if let ChatStreamEvent::NativeReplay { items, .. } = &item {
                    output = Some(items.clone());
                }
                framing.observe(&item);
                parsed.push_back(item);
            }
            if !forward(tx, parsed).await {
                return Ok(StreamOutcome::Generation { completed: false });
            }
            if complete {
                connection.checkpoint = event
                    .pointer("/response/id")
                    .and_then(Value::as_str)
                    .filter(|id| {
                        !id.is_empty()
                            && id.len() <= 256
                            && !id.chars().any(char::is_control)
                            && !scrub.contains(id)
                    })
                    .zip(output.filter(|items| {
                        let mut clean = items.clone();
                        scrub.replay_items(&mut clean);
                        clean == *items
                    }))
                    .map(|(id, output)| Checkpoint {
                        request: body.clone(),
                        output,
                        id: id.to_owned(),
                    });
                session.connection = Some(connection);
                session.used = Instant::now();
            }
            // Same observed-terminal framing as HTTP/ingress. Private replay
            // and complete tool arguments have already been forwarded above.
            if let Some(done) = framing.closing() {
                let _ = tx.send(done).await;
            }
            return Ok(StreamOutcome::Generation {
                completed: complete,
            });
        }
    }
}
