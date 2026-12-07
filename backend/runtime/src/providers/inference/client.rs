//! The provider inference client: prepare, authenticate, send, parse. The
//! caller owns the account/model selection, the principal and the installed
//! runtime's provider credential-operation guard.
use crate::credentials::{store::CredentialStore, CredentialCustody};
use crate::providers;
use crate::providers::inference::attempt::{AttemptCancelled, AttemptControl};
#[cfg(test)]
use crate::providers::inference::provider_error_retryable;
use crate::providers::inference::{
    headers_from_pairs, meaningful_stream_event, network, response_json_or_text, session,
    ProviderHttpError, ProviderTimeout, PROVIDER_STREAM_IDLE_TIMEOUT, PROVIDER_TTFT_TIMEOUT,
};
use crate::storage::db::Database;
use futures_util::StreamExt as _;
use kanto_contracts::providers::wire::{ChatRequest, ChatResponse, ChatStreamEvent};
use kanto_contracts::runs::AgentEvent;
use std::time::Duration;

/// Events a provider transport may queue ahead of its reader. Every stream
/// sender is bounded by this: a reader that falls behind makes the transport
/// wait, which stops it reading the provider body, instead of buffering the
/// rest of the response.
pub const STREAM_QUEUE: usize = 256;

/// Backend-only cancellation handle for one genuinely accepted direct provider
/// operation. It wraps the EXISTING attempt arbiter; it never grants dispatch.
pub struct OperationControl(std::sync::Arc<AttemptControl>);
impl OperationControl {
    pub fn new() -> std::sync::Arc<Self> {
        std::sync::Arc::new(Self(AttemptControl::new()))
    }
    pub fn cancel(&self) {
        self.0.cancel();
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

/// One provider credential operation at a time per installed runtime: a rotated
/// credential must be persisted before another request can start against the
/// same account. The guard lives on the runtime's handles, never in a static.
pub async fn send_chat(
    database: &Database,
    credentials: &CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    request: ChatRequest,
    principal: &str,
    dispatch_guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
) -> anyhow::Result<ChatResponse> {
    send_chat_controlled(
        database,
        credentials,
        operation,
        request,
        principal,
        &OperationControl::new(),
        dispatch_guard,
    )
    .await
}

/// Cancellation stops final delivery/body consumption, never a returned OAuth
/// rotation before it is persisted under the same custody owner.
pub async fn send_chat_controlled(
    database: &Database,
    credentials: &CredentialCustody,
    operation: &tokio::sync::Mutex<()>,
    request: ChatRequest,
    principal: &str,
    control: &OperationControl,
    effect_guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
) -> anyhow::Result<ChatResponse> {
    let control = &control.0;
    control.ensure_active()?;
    let dispatch_guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard> =
        std::sync::Arc::new(network::AttemptDispatch {
            control: control.clone(),
            effect: effect_guard,
        });
    let adapter = providers::adapters::account_adapter(
        database,
        &request.provider_id,
        request.account_id.as_deref(),
    )
    .await?;
    dispatch_guard
        .authorize_effect(crate::configuration::network::HttpDispatchEffect::Current)
        .await?;
    let model = selected_model(database, &request, principal, None).await?;
    crate::providers::session::require_http(adapter, &model)?;
    providers::require_model_operation(&model, providers::ProviderOperation::Conversation)?;
    crate::providers::validate_compaction_scope(&model, &request)?;
    let mut request = request;
    crate::credentials::scrub::Scrubber::load(database)
        .await?
        .outbound(&mut request)?;
    anyhow::ensure!(
        !(request.provider_id == "openai"
            && crate::providers::operations::realtime::supported(&request.model_id)),
        "Start an admitted voice call to use this realtime model."
    );
    let prepared = adapter.prepare_request(&model, &request, false)?;
    let network = network::capture(
        database,
        credentials,
        operation,
        principal,
        &request.provider_id,
        request.account_id.as_deref(),
    )
    .await?;
    dispatch_guard
        .authorize_effect(crate::configuration::network::HttpDispatchEffect::Current)
        .await?;
    let _refresh = match request.account_id.as_deref() {
        Some(account) => Some(tokio::select! {
            biased;
            _ = control.cancelled() => return Err(AttemptCancelled.into()),
            guard = credentials.lock_account(account) => guard,
        }),
        None => None,
    };
    let _operation = tokio::select! {
        biased;
        _ = control.cancelled() => return Err(AttemptCancelled.into()),
        guard = operation.lock() => guard,
    };
    control.ensure_active()?;
    let (mut authenticated, _pins) = HttpAuthentication {
        database,
        credentials,
        request: &request,
        adapter,
    }
    .prepare(&network, dispatch_guard.clone(), &model, prepared)
    .await?;
    authenticated
        .headers
        .extend(adapter.request_headers(&request));
    network.apply_user_agent_to(&mut authenticated.headers);
    // Release the account before waking the next credential operation.
    // Prepared endpoint/body/headers now own this exact account credential.
    drop(_refresh);
    drop(_operation);
    let scrub = crate::credentials::scrub::Scrubber::load(database).await?;
    anyhow::ensure!(
        !scrub.contains_json(&authenticated.body),
        "Provider request contains a saved secret."
    );
    let response = send_generation(&network, &authenticated, adapter, dispatch_guard, control, &scrub, None, |headers| {
        let request = &request;
        async move {
        if let Some(account) = request.account_id.as_deref() {
            if let Err(error) = providers::accounts::observation::response::record(
                database, principal, &request.provider_id, account, &headers,
            ).await {
                tracing::debug!(error = %error, "Response allowance observation unavailable");
            }
        }
        }
    }).await?;
    let raw = tokio::select! {
        biased;
        _ = control.cancelled() => return Err(AttemptCancelled.into()),
        result = response_json_or_text(response) => result?,
    };

    let mut response = adapter.parse_response(&model, &raw, &request.tools)?;
    let scrub = crate::credentials::scrub::Scrubber::load(database).await?;
    response.text = scrub.redact_output(&response.text);
    response.reasoning = scrub.redact_output(&response.reasoning);
    for call in &mut response.tool_calls {
        anyhow::ensure!(
            !scrub.contains(&call.id) && !scrub.contains(&call.name),
            "Provider tool call identity contains a saved secret."
        );
        scrub.redact_named_json(&mut call.arguments)?;
    }
    Ok(response)
}

/// Direct streaming ingress retains its genuine accepted operation's control,
/// lifecycle and mandatory effect guard. Native attempts use the same transport
/// through `stream_chat_attempt` and their durable cleanup pump.
pub async fn stream_chat_inner(
    database: &Database,
    credentials: &CredentialCustody,
    provider_sessions: &session::Pool,
    operation: &tokio::sync::Mutex<()>,
    request: ChatRequest,
    principal: &str,
    revision: Option<i64>,
    control: &OperationControl,
    tx: tokio::sync::mpsc::Sender<ChatStreamEvent>,
    dispatch_guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
) -> anyhow::Result<()> {
    scrubbed_stream(
        database,
        credentials,
        provider_sessions,
        operation,
        request,
        principal,
        revision,
        &control.0,
        tx,
        dispatch_guard,
        None,
        false,
    )
    .await
}

/// Attempt-owned provider streaming. `control` decides atomically whether a
/// local request may start and lets cancellation stop an in-flight request
/// without aborting credential-rotation custody.
pub(crate) async fn stream_chat_attempt(
    database: &Database,
    credentials: &CredentialCustody,
    provider_sessions: &session::Pool,
    operation: &tokio::sync::Mutex<()>,
    request: ChatRequest,
    principal: &str,
    revision: Option<i64>,
    control: &std::sync::Arc<AttemptControl>,
    tx: tokio::sync::mpsc::Sender<ChatStreamEvent>,
    effect_guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
    retry_recording: Option<RetryRecording<'_>>,
) -> anyhow::Result<()> {
    scrubbed_stream(
        database,
        credentials,
        provider_sessions,
        operation,
        request,
        principal,
        revision,
        control,
        tx,
        effect_guard,
        retry_recording,
        true,
    )
    .await
}

pub(super) const PRIVATE_STREAM_CAPACITY: usize = 8;

async fn scrubbed_stream(
    database: &Database,
    credentials: &CredentialCustody,
    provider_sessions: &session::Pool,
    operation: &tokio::sync::Mutex<()>,
    request: ChatRequest,
    principal: &str,
    revision: Option<i64>,
    control: &std::sync::Arc<AttemptControl>,
    tx: tokio::sync::mpsc::Sender<ChatStreamEvent>,
    effect_guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
    retry_recording: Option<RetryRecording<'_>>,
    native: bool,
) -> anyhow::Result<()> {
    let initial = crate::credentials::scrub::Scrubber::load(database).await?;
    let mut pins = Vec::new();
    let (private_tx, mut private_rx) = tokio::sync::mpsc::channel(PRIVATE_STREAM_CAPACITY);
    // The transport holds provider dispatch and receipt state; the output
    // gate must be polled alongside it without embedding that state in join!.
    let transport = Box::pin(stream_transport(
        database,
        credentials,
        provider_sessions,
        operation,
        request,
        principal,
        revision,
        control,
        private_tx,
        effect_guard,
        retry_recording,
        &mut pins,
    ));
    let forward = async {
        if let Some(event) = private_rx.recv().await {
            // Authentication may have committed a rotation before the first frame.
            let result = async {
                let mut gate = crate::credentials::output::OutputGate::new(
                    initial.combined(&crate::credentials::scrub::Scrubber::load(database).await?),
                );
                gate.forward(event, &tx, native).await?;
                while let Some(event) = private_rx.recv().await {
                    gate.forward(event, &tx, native).await?;
                }
                gate.flush(&tx).await;
                Ok::<_, anyhow::Error>(())
            }
            .await;
            if result.is_err() {
                private_rx.close();
                control.cancel();
            }
            result
        } else {
            Ok(())
        }
    };
    let (transport, public) = tokio::join!(transport, forward);
    public?;
    drop(pins);
    transport
}

async fn stream_transport(
    database: &Database,
    credentials: &CredentialCustody,
    provider_sessions: &session::Pool,
    operation: &tokio::sync::Mutex<()>,
    request: ChatRequest,
    principal: &str,
    revision: Option<i64>,
    control: &std::sync::Arc<AttemptControl>,
    tx: tokio::sync::mpsc::Sender<ChatStreamEvent>,
    effect_guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
    retry_recording: Option<RetryRecording<'_>>,
    pins: &mut Vec<std::sync::Arc<str>>,
) -> anyhow::Result<()> {
    let adapter = providers::adapters::account_adapter(
        database,
        &request.provider_id,
        request.account_id.as_deref(),
    )
    .await?;
    // A cancelled attempt must not start new provider work. This runs before
    // account/model resolution and credential access.
    control.ensure_active()?;
    effect_guard
        .authorize_effect(crate::configuration::network::HttpDispatchEffect::Current)
        .await?;
    let model = selected_model(database, &request, principal, revision).await?;
    crate::providers::session::require_http(adapter, &model)?;
    providers::require_model_operation(&model, providers::ProviderOperation::Conversation)?;
    crate::providers::validate_compaction_scope(&model, &request)?;
    let mut request = request;
    crate::credentials::scrub::Scrubber::load(database)
        .await?
        .outbound(&mut request)?;
    if request.provider_id == "openai"
        && crate::providers::operations::realtime::supported(&request.model_id)
    {
        let network = network::capture(
            database,
            credentials,
            operation,
            principal,
            &request.provider_id,
            request.account_id.as_deref(),
        )
        .await?;
        let guard = std::sync::Arc::new(network::AttemptDispatch {
            control: control.clone(),
            effect: effect_guard,
        });
        return match crate::providers::operations::realtime::session::stream(
            &provider_sessions.1,
            database,
            credentials,
            operation,
            &request,
            principal,
            network,
            guard,
            control.clone(),
            tx,
        )
        .await
        {
            Err(error) if error.is::<AttemptCancelled>() => Err(error),
            result => result.map_err(session::SessionFailure).map_err(Into::into),
        };
    }
    let prepared = adapter.prepare_request(&model, &request, true)?;
    let network = network::capture(
        database,
        credentials,
        operation,
        principal,
        &request.provider_id,
        request.account_id.as_deref(),
    )
    .await?;
    effect_guard
        .authorize_effect(crate::configuration::network::HttpDispatchEffect::Current)
        .await?;
    let _refresh = match request.account_id.as_deref() {
        Some(account) => Some(tokio::select! {
            biased;
            _ = control.cancelled() => return Err(AttemptCancelled.into()),
            guard = credentials.lock_account(account) => guard,
        }),
        None => None,
    };
    let _operation = tokio::select! {
        biased;
        _ = control.cancelled() => return Err(AttemptCancelled.into()),
        guard = operation.lock() => guard,
    };
    control.ensure_active()?;
    let dispatch_guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard> =
        std::sync::Arc::new(network::AttemptDispatch {
            control: control.clone(),
            effect: effect_guard,
        });
    let (mut authenticated, auth_pins) = HttpAuthentication {
        database,
        credentials,
        request: &request,
        adapter,
    }
    .prepare(&network, dispatch_guard.clone(), &model, prepared)
    .await?;
    authenticated
        .headers
        .extend(adapter.request_headers(&request));
    network.apply_user_agent_to(&mut authenticated.headers);
    // Release the account before waking the next credential operation.
    // Prepared endpoint/body/headers now own this exact account credential.
    drop(_refresh);
    drop(_operation);
    pins.extend(auth_pins);
    // Preparation/probing is not generation. The SAME AttemptDispatch arbitrates
    // cancellation at the actual frame/body boundary, after every network wait.
    control.ensure_active()?;
    network::dispatch(&network).await?;
    let scrub = crate::credentials::scrub::Scrubber::load(database).await?;
    anyhow::ensure!(
        !scrub.contains_json(&authenticated.body),
        "Provider request contains a saved secret."
    );
    // A proxy or other egress that a socket cannot honour falls back to the captured
    // HTTP path through the same egress, and no socket is opened.
    if adapter.session_websocket(&model) && network.websocket_support().is_ok() {
        if let Some(scope) = request.cache_key.as_deref() {
            dispatch_guard
                .authorize_effect(crate::configuration::network::HttpDispatchEffect::Current)
                .await?;
            // The session races cancellation against its socket reads and
            // waits, never against forwarding what it already received.
            let outcome = match session::stream(
                provider_sessions,
                scope,
                &authenticated,
                adapter,
                &model,
                &request.tools,
                &tx,
                &scrub,
                &network,
                dispatch_guard.clone(),
                control,
            )
            .await
            {
                // The attempt's own cancellation is not a failed session.
                Err(error) if error.is::<AttemptCancelled>() => return Err(error),
                outcome => outcome.map_err(session::SessionFailure)?,
            };
            match outcome {
                session::StreamOutcome::Generation { .. } => return Ok(()),
                session::StreamOutcome::HttpFallback(_proof) => {
                    // No create frame was attempted. Keep this exact accepted
                    // operation/guard/account/request/custody for ONE HTTP POST.
                    control.ensure_active()?;
                }
            }
        }
    }
    tracing::debug!(target: "kanto::provider_session", transport = "http", "Provider stream dispatch");
    let error_headers = authenticated.headers.clone();
    let response = send_generation(&network, &authenticated, adapter, dispatch_guard, control, &scrub, retry_recording, |headers| {
        let request = &request;
        async move {
        if let Some(account) = request.account_id.as_deref() {
            if let Err(error) = providers::accounts::observation::response::record(
                database, principal, &request.provider_id, account, &headers,
            ).await {
                tracing::debug!(error = %error, "Response allowance observation unavailable");
            }
        }
        }
    }).await?;
    let mut parser = adapter.stream_parser(&model, request.tools);
    let mut chunks = response.bytes_stream();
    let mut pending_utf8 = Vec::new();
    let mut produced_model_output = false;
    let mut idle_deadline = tokio::time::Instant::now() + PROVIDER_STREAM_IDLE_TIMEOUT;
    let mut framing = super::framing::StreamFraming::default();
    let body_result = loop {
        let next = loop {
            if tx.is_closed() || control.is_cancelled() {
                // The harness dropped this subscription, or the attempt was
                // cancelled. Dropping `chunks` aborts the HTTP body without
                // starting any further provider request.
                return Ok(());
            }
            tokio::select! {
                biased;
                _ = control.cancelled() => return Err(AttemptCancelled.into()),
                _ = tokio::time::sleep_until(idle_deadline) => {
                    let timeout = if produced_model_output {
                        ProviderTimeout::OutputIdle
                    } else {
                        ProviderTimeout::TransportIdle
                    };
                    break Err(anyhow::Error::from(timeout));
                }
                next = chunks.next() => break next.transpose().map_err(anyhow::Error::from),
                _ = tokio::time::sleep(Duration::from_millis(75)) => {}
            }
        };
        let chunk = match next {
            Ok(Some(chunk)) => chunk,
            Ok(None) => break Ok(()),
            Err(error) => break Err(error),
        };
        if !produced_model_output && !chunk.is_empty() {
            idle_deadline = tokio::time::Instant::now() + PROVIDER_STREAM_IDLE_TIMEOUT;
        }
        pending_utf8.extend_from_slice(&chunk);
        let decoded = std::str::from_utf8(&pending_utf8);
        let valid_len = decoded
            .as_ref()
            .map_or_else(|error| error.valid_up_to(), |text| text.len());
        let invalid_utf8 = decoded.err().filter(|error| error.error_len().is_some());
        if valid_len > 0 {
            let text = std::str::from_utf8(&pending_utf8[..valid_len])?.to_owned();
            pending_utf8.drain(..valid_len);
            let events = match parser.push(&text) {
                Ok(events) => events,
                Err(error) => break Err(error),
            };
            let mut failure = parser.failure();
            for event in events {
                let event =
                    super::public_stream_event(scrub.provider_error_event(event), &error_headers);
                if meaningful_stream_event(&event) {
                    produced_model_output = true;
                    idle_deadline = tokio::time::Instant::now() + PROVIDER_STREAM_IDLE_TIMEOUT;
                }
                if let Some(error) = &mut failure {
                    if let ChatStreamEvent::Error { message, .. } = &event {
                        error.message = message.clone();
                        continue;
                    }
                    if matches!(
                        event,
                        ChatStreamEvent::Finish {
                            reason: providers::FinishReason::Error
                        }
                    ) {
                        continue;
                    }
                }
                framing.observe(&event);
                if tx.send(event).await.is_err() {
                    return Ok(());
                }
            }
            if let Some(mut failure) = failure {
                failure.retryable = false;
                return Err(failure.into());
            }
        }
        if let Some(error) = invalid_utf8 {
            break Err(anyhow::anyhow!(error));
        }
        if parser.is_complete() {
            break Ok(());
        }
    };
    let body_result = body_result.and_then(|()| {
        anyhow::ensure!(
            pending_utf8.is_empty(),
            "provider stream ended with an incomplete UTF-8 sequence"
        );
        Ok(())
    });
    if let Err(error) = body_result {
        for event in parser.interrupted() {
            let event =
                super::public_stream_event(scrub.provider_error_event(event), &error_headers);
            if tx.send(event).await.is_err() {
                return Ok(());
            }
        }
        return Err(error);
    }
    let final_events = parser.finish()?;
    if !produced_model_output && !final_events.iter().any(meaningful_stream_event) {
        anyhow::bail!("provider stream ended without model output")
    }
    let mut failure = parser.failure();
    for event in final_events {
        let event = super::public_stream_event(scrub.provider_error_event(event), &error_headers);
        if let Some(error) = &mut failure {
            if let ChatStreamEvent::Error { message, .. } = &event {
                error.message = message.clone();
                continue;
            }
            if matches!(
                event,
                ChatStreamEvent::Finish {
                    reason: providers::FinishReason::Error
                }
            ) {
                continue;
            }
        }
        framing.observe(&event);
        if tx.send(event).await.is_err() {
            return Ok(());
        }
    }
    if let Some(mut failure) = failure {
        failure.retryable = false;
        return Err(failure.into());
    }
    // Close only an actually received upstream terminal, AFTER final tool and
    // protected replay items. EOF, cancellation or parser errors never suffice.
    if !control.is_cancelled() && !tx.is_closed() {
        if let Some(done) = framing.closing() {
            let _ = tx.send(done).await;
        }
    }
    Ok(())
}

pub(crate) struct RetryRecording<'a> {
    pub run_id: &'a str,
    pub turn: usize,
    pub database: &'a Database,
}

/// Retries belong to this exact admitted generation, not to routing/admission.
/// Only an explicit HTTP rejection is replayable here. Successful headers end
/// this owner permanently; body/idle failures and SSE errors never enter it.
async fn send_generation<F, Fut>(
    network: &crate::configuration::network::CapturedHttpClient,
    authenticated: &providers::adapter::AuthenticatedRequest,
    adapter: &dyn providers::ProviderAdapter,
    dispatch_guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
    control: &AttemptControl,
    scrub: &crate::credentials::scrub::Scrubber,
    retry_recording: Option<RetryRecording<'_>>,
    mut observe: F,
) -> anyhow::Result<reqwest::Response>
where
    F: FnMut(reqwest::header::HeaderMap) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    const MAX_RETRIES: u32 = 2;
    for attempt in 0..=MAX_RETRIES {
        control.ensure_active()?;
        let request = network
            .post(&authenticated.endpoint)
            .guarded(dispatch_guard.clone())
            .headers(headers_from_pairs(authenticated.headers.clone())?)
            .json(&authenticated.body);
        // Reserve generation exactly once. Retransmissions after proven
        // rejection check the SAME live authority without a new admission.
        let request = if attempt == 0 {
            request.generation()
        } else {
            request.current()
        };
        let response = tokio::select! {
            biased;
            _ = control.cancelled() => return Err(AttemptCancelled.into()),
            response = tokio::time::timeout(PROVIDER_TTFT_TIMEOUT, request.send()) => response,
        }
        .map_err(|_| ProviderTimeout::Headers)??;
        observe(response.headers().clone()).await;
        if response.status().is_success() {
            return Ok(response);
        }
        let status = response.status().as_u16();
        let response_headers = response.headers().clone();
        let raw = tokio::select! {
            biased;
            _ = control.cancelled() => return Err(AttemptCancelled.into()),
            raw = tokio::time::timeout(Duration::from_secs(15), response_json_or_text(response)) => raw,
        }.ok().and_then(Result::ok).unwrap_or(serde_json::Value::Null);
        // Rejection headers remain evidence even when its diagnostic body is
        // broken or stalls. Missing detail does not turn rejection into success.
        let mut error =
            provider_http_error_scrubbed(adapter, status, &raw, &authenticated.headers, scrub)
                .downcast::<ProviderHttpError>()
                .expect("typed provider HTTP failure");
        error.retry_after = super::errors::retry_after(
            &response_headers,
            &raw,
            std::time::SystemTime::now(),
            error.reason,
        );
        if attempt == MAX_RETRIES || !error.retryable {
            return Err(error.into());
        }
        let backoff = Duration::from_millis(500 * (1 << attempt));
        let delay = error
            .retry_after
            .unwrap_or_default()
            .max(backoff)
            .min(Duration::from_secs(30));
        control.ensure_active()?;
        if let Some(recording) = &retry_recording {
            let user_started = crate::storage::db::queries::runs::history::user_started(
                recording.database,
                recording.run_id,
            )
            .await
            .unwrap_or(false);
            let event = AgentEvent::RetryScheduled {
                turn: recording.turn,
                attempt: attempt + 1,
                max: MAX_RETRIES,
                delay_ms: delay.as_millis() as u64,
                reason: error.reason,
                user_started,
            };
            if let Err(error) =
                crate::runs::events::append_event(recording.database, recording.run_id, &event)
                    .await
            {
                tracing::debug!(%error, "Could not record provider retry");
            }
        }
        tokio::select! {
            biased;
            _ = control.cancelled() => return Err(AttemptCancelled.into()),
            _ = tokio::time::sleep(delay) => {}
        }
    }
    unreachable!("three sends always return a response or failure")
}

#[cfg(test)]
fn provider_http_error(
    adapter: &dyn providers::ProviderAdapter,
    status: u16,
    raw: &serde_json::Value,
    headers: &[providers::HeaderPair],
) -> anyhow::Error {
    provider_http_error_scrubbed(adapter, status, raw, headers, &Default::default())
}

fn provider_http_error_scrubbed(
    adapter: &dyn providers::ProviderAdapter,
    status: u16,
    raw: &serde_json::Value,
    headers: &[providers::HeaderPair],
    scrub: &crate::credentials::scrub::Scrubber,
) -> anyhow::Error {
    tracing::warn!(
        provider_id = adapter.spec().id,
        status,
        "provider request failed"
    );
    // Provider error bodies can echo authorization headers or token bundles,
    // so only their trimmed, redacted message is shown, and never for a
    // rejected credential.
    let reason = super::errors::failure_reason(raw, Some(status));
    let public = if reason == super::ProviderFailureReason::QuotaExceeded {
        "Provider credit limit reached.".into()
    } else {
        adapter.public_error(status)
    };
    let message = match super::provider_error_detail_scrubbed(raw, headers, scrub) {
        Some(detail) if !matches!(status, 401 | 407) => format!("{public} Provider said: {detail}"),
        _ => public,
    };
    ProviderHttpError {
        message,
        context_too_long: context_rejected(status, raw),
        // A throttle rejects this request. A server or gateway failure
        // does not establish whether a generation was already processed.
        retryable: status == 429 && reason == super::ProviderFailureReason::RateLimit,
        reason,
        status: Some(status),
        retry_after: super::errors::retry_after(
            &Default::default(),
            raw,
            std::time::SystemTime::now(),
            reason,
        ),
        // Only an explicit authentication rejection before a successful response
        // proves nonacceptance. Timeouts, 5xx and partial streams stay uncertain.
        authentication_rejected: status == 401
            && [raw.pointer("/error/code"), raw.pointer("/error/type")]
                .into_iter()
                .flatten()
                .filter_map(serde_json::Value::as_str)
                .any(|code| {
                    matches!(
                        code,
                        "invalid_api_key" | "authentication_error" | "invalid_token"
                    )
                }),
    }
    .into()
}

// Only rejection statuses qualify. A 413 can be a byte/upload limit, and a
// throttle mentioning tokens must never authorize compaction and replay.
fn context_rejected(status: u16, raw: &serde_json::Value) -> bool {
    if !matches!(status, 400 | 413 | 422) {
        return false;
    }
    let codes = [
        raw.pointer("/error/code"),
        raw.pointer("/error/type"),
        raw.get("code"),
    ];
    if codes
        .into_iter()
        .flatten()
        .filter_map(serde_json::Value::as_str)
        .any(|code| {
            matches!(
                code,
                "context_length_exceeded"
                    | "model_context_window_exceeded"
                    | "context_window_exceeded"
            )
        })
    {
        return true;
    }
    let text = [
        raw.pointer("/error/message"),
        raw.get("message"),
        raw.get("error"),
    ]
    .into_iter()
    .flatten()
    .filter_map(serde_json::Value::as_str)
    .collect::<Vec<_>>()
    .join(" ")
    .to_ascii_lowercase();
    if ["rate limit", "too many requests", "throttl", "please wait"]
        .iter()
        .any(|p| text.contains(p))
    {
        return false;
    }
    // Anthropic, OpenAI/compatible, Gemini and local-server rejection phrases.
    [
        "prompt is too long",
        "prompt too long",
        "exceeds the context window",
        "maximum context length",
        "context window exceeded",
        "context length exceeded",
        "exceeds the available context size",
        "greater than the context length",
        "context window exceeds limit",
        "exceeded model token limit",
    ]
    .iter()
    .any(|phrase| text.contains(phrase))
        || (text.contains("input token count") && text.contains("exceeds the maximum"))
        || {
            // Together, xAI and Groq use these distinct rejection phrases,
            // including when their models are served through a compatible gateway.
            static PROVIDER_PHRASES: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
            PROVIDER_PHRASES.get_or_init(|| regex::Regex::new(concat!(
                r"input \([\d,]+ tokens\) is longer than the model'?s context length \([\d,]+ tokens\)",
                r"|maximum prompt length is \d+",
                r"|reduce the length of the messages",
            )).expect("valid provider overflow phrases")).is_match(&text)
        }
}

pub fn allows_thinking(model: &providers::Model, thinking: providers::ThinkingVariant) -> bool {
    thinking == providers::ThinkingVariant::Default
        || (thinking == providers::ThinkingVariant::None
            && model
                .thinking_variants
                .iter()
                .all(|v| *v == providers::ThinkingVariant::Default))
        || model.capabilities.reasoning.value().is_some_and(|r| {
            r.supported && r.wire_format.value().is_some() && r.variants.contains(&thinking)
        })
}

pub fn allows_speed(model: &providers::Model, speed: providers::SpeedVariant) -> bool {
    match speed {
        providers::SpeedVariant::Default | providers::SpeedVariant::Normal => true,
        providers::SpeedVariant::Fast => model.capabilities.speed.value().is_some_and(|speed| {
            speed.supported
                && speed.wire_format.value().is_some()
                && speed.variants.contains(&providers::SpeedVariant::Fast)
        }),
    }
}

#[derive(Debug)]
pub(crate) struct ModelUnavailable;

impl std::fmt::Display for ModelUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Selected model is unavailable for this account.")
    }
}

impl std::error::Error for ModelUnavailable {}

pub async fn selected_model(
    database: &Database,
    request: &ChatRequest,
    principal: &str,
    revision: Option<i64>,
) -> anyhow::Result<providers::Model> {
    anyhow::ensure!(
        request.api_key.is_empty(),
        "Connect a scoped provider account instead of submitting inline inference credentials."
    );
    let account = request
        .account_id
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Select an explicit provider account."))?;
    let (_, observation) = crate::providers::accounts::observation::account_observation(
        database,
        principal,
        &request.provider_id,
        account,
    )
    .await?;
    anyhow::ensure!(
        revision.is_none_or(|expected| expected == observation.model_revision),
        "Account catalog changed after submission; choose the current model explicitly."
    );
    let model = observation
        .models
        .into_iter()
        .find(|m| m.id == request.model_id && m.is_selectable())
        .ok_or(ModelUnavailable)?;
    anyhow::ensure!(
        request
            .thinking_variant
            .is_none_or(|t| allows_thinking(&model, t)),
        "Selected reasoning is unavailable for this account/model."
    );
    anyhow::ensure!(
        request
            .speed_variant
            .is_none_or(|speed| allows_speed(&model, speed)),
        "Selected speed is unavailable for this account/model."
    );
    Ok(model)
}

pub(super) struct HttpAuthentication<'a> {
    pub database: &'a Database,
    pub credentials: &'a CredentialCustody,
    pub request: &'a ChatRequest,
    pub adapter: &'static dyn providers::ProviderAdapter,
}

impl HttpAuthentication<'_> {
    /// The caller holds the account and operation locks until rotation commits.
    pub(super) async fn prepare(
        &self,
        network: &crate::configuration::network::CapturedHttpClient,
        guard: std::sync::Arc<dyn crate::configuration::network::HttpDispatchGuard>,
        model: &providers::Model,
        prepared: providers::adapter::PreparedRequest,
    ) -> anyhow::Result<(
        providers::adapter::AuthenticatedRequest,
        Vec<std::sync::Arc<str>>,
    )> {
        let credential =
            load_account_credential(self.database, self.credentials, self.request, self.adapter)
                .await?;
        let mut pins = self.database.pinned_secrets.pin_provider(&credential);
        let client = providers::data::AdapterClient::from_captured(
            network.clone(),
            self.database.clone(),
            self.adapter,
        )
        .with_dispatch_guard(guard)
        .with_token_received(crate::credentials::service::rotation_callback(
            self.database,
            self.credentials,
            self.request.account_id.as_deref(),
        ));
        // A refresh in flight must persist a returned rotation before stopping.
        let authenticated = self
            .adapter
            .authenticate(&client, model, prepared, &credential)
            .await?;
        persist_rotated_credential(
            self.database,
            self.credentials,
            self.request,
            authenticated.updated_credential.as_deref(),
        )
        .await?;
        if let Some(rotated) = &authenticated.updated_credential {
            pins.extend(self.database.pinned_secrets.pin_provider(rotated));
        }
        Ok((authenticated, pins))
    }
}

pub async fn api_key_for_request(
    database: &Database,
    credential_store: &CredentialStore,
    request: &ChatRequest,
) -> anyhow::Result<String> {
    let adapter = providers::adapters::account_adapter(
        database,
        &request.provider_id,
        request.account_id.as_deref(),
    )
    .await?;
    load_account_credential(database, credential_store, request, adapter).await
}

async fn load_account_credential(
    database: &Database,
    credential_store: &CredentialStore,
    request: &ChatRequest,
    adapter: &dyn providers::ProviderAdapter,
) -> anyhow::Result<String> {
    let account_id = request
        .account_id
        .as_deref()
        .filter(|id| !id.trim().is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!("{} authentication is not configured.", request.provider_id)
        })?;
    let account =
        crate::storage::db::queries::providers::account(database, &request.provider_id, account_id)
            .await?
            .filter(|account| {
                account.enabled && (account.credential_present || !adapter.requires_credential())
            })
            .ok_or_else(|| anyhow::anyhow!("Provider account is not ready."))?;
    if adapter.requires_credential() {
        crate::credentials::service::credential(database, credential_store, &account.id)
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!("Provider credential is missing. Reconnect the account.")
            })
    } else {
        Ok(String::new())
    }
}

async fn persist_rotated_credential(
    database: &Database,
    credential_store: &CredentialStore,
    request: &ChatRequest,
    updated_credential: Option<&str>,
) -> anyhow::Result<()> {
    let Some(credential) = updated_credential else {
        return Ok(());
    };
    let account_id = request.account_id.as_deref().ok_or_else(|| {
        anyhow::anyhow!("cannot persist rotated OAuth credential without an account")
    })?;
    // The rotated credential becomes durable when the account row commits.
    crate::credentials::service::rotate_credential(
        database,
        credential_store,
        account_id,
        credential,
    )
    .await
}

#[cfg(test)]
mod stream_completion;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn pv3c_17_exhausted_credit_is_not_a_temporary_throttle() {
        let adapter = providers::adapters::find_adapter("openai", "").unwrap();
        let error = provider_http_error(
            adapter,
            429,
            &json!({"error":{"code":"insufficient_quota","headers":{"retry-after":"180"}}}),
            &[],
        );
        assert!(!provider_error_retryable(&error));
        assert_eq!(
            error.downcast_ref::<ProviderHttpError>().unwrap().reason,
            super::super::ProviderFailureReason::QuotaExceeded
        );
        assert_eq!(
            error
                .downcast_ref::<ProviderHttpError>()
                .unwrap()
                .retry_after,
            Some(Duration::from_secs(180))
        );
        assert!(!error.to_string().contains("Wait"));
        assert!(provider_error_retryable(&provider_http_error(
            adapter,
            429,
            &json!({"error":{"code":"rate_limit_exceeded"}}),
            &[]
        )));
    }

    #[test]
    fn pv3c_19_error_layouts_skip_blank_messages() {
        for raw in [
            json!({"Message":"Try another model"}),
            json!({"errors":[{"message":"Try another model"}]}),
            json!({"error":{"message":"  "},"message":"Try another model"}),
        ] {
            assert_eq!(
                super::super::provider_error_detail(&raw).as_deref(),
                Some("Try another model")
            );
        }
    }

    #[test]
    fn keepalives_and_usage_do_not_count_as_model_output() {
        assert!(!meaningful_stream_event(&ChatStreamEvent::Usage {
            input_tokens: Some(1),
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
        }));
        assert!(!meaningful_stream_event(&ChatStreamEvent::Done));
        assert!(!meaningful_stream_event(&ChatStreamEvent::Delta {
            text: String::new(),
        }));
    }

    #[test]
    fn only_explicit_authentication_nonacceptance_can_authorize_an_alternate() {
        let adapter = providers::adapters::find_adapter("openai", "").unwrap();
        for (status, body, rejected) in [
            (
                401,
                serde_json::json!({"error":{"code":"invalid_api_key"}}),
                true,
            ),
            (
                401,
                serde_json::json!({"error":{"type":"authentication_error"}}),
                true,
            ),
            (
                401,
                serde_json::json!({"message":"ambiguous gateway failure"}),
                false,
            ),
            (
                500,
                serde_json::json!({"error":{"code":"invalid_api_key"}}),
                false,
            ),
            (
                429,
                serde_json::json!({"error":{"code":"rate_limit_exceeded"}}),
                false,
            ),
        ] {
            let error = provider_http_error(adapter, status, &body, &[]);
            assert_eq!(
                error
                    .downcast_ref::<ProviderHttpError>()
                    .unwrap()
                    .authentication_rejected,
                rejected
            );
        }
    }

    #[test]
    fn context_rejections_are_typed_without_confusing_uploads_or_throttles() {
        let adapter = crate::providers::adapters::find_adapter("opencode-go", "").unwrap();
        for (status, body, expected) in [
            (
                400,
                serde_json::json!({"error":{"code":"context_length_exceeded"}}),
                true,
            ),
            (
                413,
                serde_json::json!({"error":{"message":"prompt is too long: 200 tokens"}}),
                true,
            ),
            (
                400,
                serde_json::json!({"error":{"message":"The input token count exceeds the maximum allowed"}}),
                true,
            ),
            (
                413,
                serde_json::json!({"error":{"type":"request_too_large","message":"Payload too large"}}),
                false,
            ),
            (
                429,
                serde_json::json!({"error":{"code":"context_length_exceeded"}}),
                false,
            ),
            (
                400,
                serde_json::json!({"error":{"message":"rate limit: maximum context length"}}),
                false,
            ),
            (503, serde_json::json!({"message":"prompt too long"}), false),
        ] {
            let error = provider_http_error(adapter, status, &body, &[]);
            assert_eq!(
                error
                    .downcast_ref::<ProviderHttpError>()
                    .unwrap()
                    .context_too_long,
                expected
            );
        }
    }

    #[test]
    fn review_overflow_provider_phrases_preserve_rejection_exclusions() {
        for (provider, message) in [
            ("together", "The input (9000 tokens) is longer than the model\'s context length (8192 tokens)."),
            ("xai", "This model\'s maximum prompt length is 131072 but the request contains 537812 tokens"),
            ("groq", "Please reduce the length of the messages or completion"),
        ] {
            let adapter = crate::providers::adapters::find_adapter(provider, "").unwrap();
            for (status, text, expected) in [
                (400, message.to_owned(), true),
                (429, message.to_owned(), false),
                (400, format!("Rate limit: {message}"), false),
                (400, format!("Throttling: {message}, please wait"), false),
                (413, "Payload too large".into(), false),
            ] {
                let error = provider_http_error(adapter, status, &serde_json::json!({"error":{"message":text}}), &[]);
                assert_eq!(error.downcast_ref::<ProviderHttpError>().unwrap().context_too_long, expected, "{provider}: {status} {text}");
            }
        }
    }

    #[test]
    fn provider_http_retryability_is_typed_before_public_error_redaction() {
        let adapter = crate::providers::adapters::find_adapter("opencode-go", "").unwrap();
        for status in [500, 502, 503, 504, 529] {
            let error = provider_http_error(
                adapter,
                status,
                &json!({"error":{"code":"overloaded_error"}}),
                &[],
            );
            assert!(
                !provider_error_retryable(&error),
                "HTTP {status} does not prove rejection"
            );
            assert_eq!(
                error.downcast_ref::<ProviderHttpError>().unwrap().reason,
                super::super::ProviderFailureReason::Overloaded,
            );
        }
        assert!(!provider_error_retryable(&provider_http_error(
            adapter,
            401,
            &serde_json::Value::Null,
            &[],
        )));
    }

    #[test]
    fn provider_error_message_is_shown_trimmed_and_without_credentials() {
        let adapter = crate::providers::adapters::find_adapter("opencode-go", "").unwrap();
        let body = serde_json::json!({"error": {"message":
            "Incorrect API key provided: sk-proj-abcdefghijkl1234. Authorization: Bearer abcDEF123456 api_key=short\nsecond line\nthird line"}});
        let message = provider_http_error(adapter, 400, &body, &[]).to_string();
        assert!(
            message.contains("Provider said: Incorrect API key provided: [redacted]"),
            "{message}"
        );
        assert!(
            message.contains("Bearer [redacted] api_key=[redacted] second line"),
            "{message}"
        );
        for secret in ["sk-proj", "abcDEF123456", "short", "third line"] {
            assert!(!message.contains(secret), "{message}");
        }
        let rejected = provider_http_error(
            adapter,
            401,
            &serde_json::json!({"message": "bad key abc"}),
            &[],
        );
        assert!(!rejected.to_string().contains("bad key"));
        let html = provider_http_error(
            adapter,
            502,
            &serde_json::json!({"message": "<html><body>x"}),
            &[],
        );
        assert!(!html.to_string().contains("Provider said"));
        let long = crate::providers::inference::provider_error_detail(
            &serde_json::json!({"detail": "word ".repeat(200)}),
        )
        .unwrap();
        assert!(long.chars().count() <= 301 && long.ends_with('…'));
        assert_eq!(
            crate::providers::inference::provider_error_detail(&serde_json::json!({"error": {
                "message": "Model claude-3-5-sonnet-20241022 does not support tools (hash 0a1b2c3d4e5f6a7b8c9d0e1f)."
            }})).as_deref(),
            Some("Model claude-3-5-sonnet-20241022 does not support tools (hash [redacted]")
        );
    }

    #[test]
    fn opaque_request_credentials_are_removed_before_public_error_truncation() {
        let adapter = crate::providers::adapters::find_adapter("custom", "").unwrap();
        let secret = "local-shared-password";
        let headers = vec![providers::HeaderPair {
            name: "authorization".into(),
            value: format!("Bearer {secret}"),
        }];
        for message in [
            format!("Invalid api_key = {secret}"),
            format!("{} {secret}", "é".repeat(299)),
        ] {
            let error = provider_http_error(
                adapter,
                400,
                &serde_json::json!({"message":message}),
                &headers,
            )
            .to_string();
            assert!(!error.contains(secret), "{error}");
        }
    }

    #[test]
    fn oversized_stream_usage_counters_are_unknown() {
        use crate::providers::usage_reporting::observe_token_count;
        let usage = super::super::public_stream_event(
            ChatStreamEvent::Usage {
                input_tokens: Some(u64::MAX),
                output_tokens: Some(17),
                cache_read_tokens: Some(u64::MAX),
                cache_write_tokens: None,
            },
            &[],
        );
        let ChatStreamEvent::Usage {
            input_tokens,
            cache_write_tokens,
            ..
        } = &usage
        else {
            panic!("expected usage");
        };
        let mut input = Some(14);
        let mut cache_write = Some(2);
        observe_token_count(&mut input, *input_tokens);
        observe_token_count(&mut cache_write, *cache_write_tokens);
        assert_eq!(input, None);
        assert_eq!(cache_write, Some(2));
        assert_eq!(
            super::super::bounded_stream_usage(usage),
            ChatStreamEvent::Usage {
                input_tokens: None,
                output_tokens: Some(17),
                cache_read_tokens: None,
                cache_write_tokens: None,
            }
        );
    }

    #[test]
    fn streamed_errors_redact_actual_credentials_before_delivery() {
        let secret = "opaque-fixture-password";
        let headers = vec![providers::HeaderPair {
            name: "authorization".into(),
            value: format!("Bearer {secret}"),
        }];
        for message in [
            format!("Authorization: Bearer {secret}"),
            format!("{} {secret}", "思考".repeat(400)),
            "<html>upstream failure".into(),
        ] {
            let event = super::super::public_stream_event(
                ChatStreamEvent::Error {
                    message,
                    retryable: true,
                },
                &headers,
            );
            let ChatStreamEvent::Error { message, retryable } = event else {
                panic!()
            };
            assert!(!retryable);
            assert!(!message.contains(secret));
            assert!(!message.contains("<html>"));
            assert!(message.chars().count() <= 301);
        }
    }

    #[test]
    fn content_thinking_and_errors_count_as_model_output() {
        assert!(meaningful_stream_event(&ChatStreamEvent::Delta {
            text: "hello".into(),
        }));
        assert!(meaningful_stream_event(&ChatStreamEvent::ThinkingDelta {
            text: "working".into(),
        }));
        assert!(meaningful_stream_event(&ChatStreamEvent::Error {
            message: "failed".into(),
            retryable: false,
        }));
    }
}
