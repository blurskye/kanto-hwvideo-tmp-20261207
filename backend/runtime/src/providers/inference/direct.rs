//! Owned direct inference tasks, recording, cancellation and subscriber delivery.
use super::{
    admission::{self, IntentBounds},
    provider_error_retryable, session,
};
use crate::credentials::service::RotationPersistenceFailure;
use futures_util::Sink;
use kanto_contracts::providers::wire::{ChatRequest, ChatResponse, ChatStreamEvent};
use std::{
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// The runtime's admission gate refused a direct provider request or owned
/// shutdown dropped its in-flight future. A concrete type keeps that stop
/// reason distinguishable at the ingress boundary instead of flattening it
/// into a generic upstream failure.
#[derive(Debug)]
pub struct ProviderStopped(&'static str);

impl std::fmt::Display for ProviderStopped {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(self.0)
    }
}

impl std::error::Error for ProviderStopped {}

/// One direct provider request as actual runtime-owned work. The admission
/// slot and the real upstream future travel together: a stopped runtime
/// refuses before registration, and an accepted request stays registered
/// until its future settles or owned shutdown physically drops it. The caller
/// awaits the owned operation itself, so a still-racing stop either aborts
/// that same future or rejects the call, never leaving an unowned effect.
pub async fn send_chat(
    resources: &crate::resources::RuntimeResources,
    caller: &crate::identity::caller::AuthenticatedCaller,
    bounds: IntentBounds,
    request: ChatRequest,
) -> anyhow::Result<ChatResponse> {
    send_chat_for(
        resources,
        admission::InferenceCaller::Interactive(caller.clone()),
        bounds,
        request,
    )
    .await
}

pub(crate) async fn send_served_chat(
    resources: &crate::resources::RuntimeResources,
    grant: crate::model_serving::ServingGrant,
    bounds: IntentBounds,
    request: ChatRequest,
) -> anyhow::Result<ChatResponse> {
    send_chat_for(
        resources,
        admission::InferenceCaller::Serving(grant),
        bounds,
        request,
    )
    .await
}

async fn send_chat_for(
    resources: &crate::resources::RuntimeResources,
    caller: admission::InferenceCaller,
    bounds: IntentBounds,
    request: ChatRequest,
) -> anyhow::Result<ChatResponse> {
    let lifecycle = &resources.handles.lifecycle;
    if lifecycle.is_stopping() {
        return Err(ProviderStopped("Runtime is stopping; no provider request was sent.").into());
    }
    let owned = resources.clone();
    let (admitted, admission_result) = tokio::sync::oneshot::channel();
    let Some(joined) = lifecycle.spawn(
        crate::resources::OwnedWork::ProviderStream,
        None,
        async move {
            let (accepted, _admission) =
                admission::accept_for(&owned, &caller, bounds, &request).await?;
            if admitted.send(accepted.clone()).is_err() {
                accepted.settle(false).await?;
                return Err(anyhow::anyhow!("The provider caller disconnected."));
            }
            let principal = caller.principal_id();
            let control = crate::providers::inference::client::OperationControl::new();
            let (done, observed) = tokio::sync::oneshot::channel();
            let sending = async {
                let result = crate::providers::inference::client::send_chat_controlled(
                    &owned.store.database,
                    &owned.credentials,
                    &owned.store.provider_operations,
                    request,
                    principal,
                    &control,
                    Arc::new(accepted.clone()),
                )
                .await;
                let _ = done.send(());
                result
            };
            let (mut result, ()) = futures_util::future::join(
                sending,
                watch_provider_stop(&owned.handles.lifecycle, &accepted, &control, observed),
            )
            .await;
            let recorded = match &mut result {
                Ok(response) => accepted.record_response(response).await,
                Err(_) => Ok(()),
            };
            // Recording failure must not strand the durable dispatch/capacity slot.
            accepted
                .settle(
                    result.as_ref().is_ok_and(ChatResponse::completed)
                        && recorded.is_ok()
                        && !control.is_cancelled(),
                )
                .await?;
            recorded?;
            if owned.handles.lifecycle.is_stopping() {
                return Err(
                    ProviderStopped("The server stopped during the provider request.").into(),
                );
            }
            let response = result?;
            anyhow::ensure!(!control.is_cancelled(), "The provider request was stopped.");
            accepted.verify_caller().await?;
            Ok(response)
        },
    ) else {
        return Err(ProviderStopped(
            "Runtime stopped before the provider request could be registered.",
        )
        .into());
    };
    let accepted = admission_result.await.ok();
    match joined.await {
        Ok(result) => {
            let response = result?;
            if let Some(accepted) = accepted {
                accepted.verify_caller().await?;
            }
            Ok(response)
        }
        Err(error) => {
            if let Some(accepted) = accepted {
                accepted.settle(false).await?;
            }
            if error.is_cancelled() {
                Err(ProviderStopped("The server stopped during the provider request.").into())
            } else {
                Err(anyhow::anyhow!("Couldn't finish."))
            }
        }
    }
}

/// Stop the SAME control without dropping credential rotation. The owning
/// future still joins that client and records the received/unknown outcome.
async fn watch_provider_stop(
    lifecycle: &Arc<crate::resources::RuntimeLifecycle>,
    accepted: &crate::providers::inference::admission::AcceptedOperation,
    control: &Arc<crate::providers::inference::client::OperationControl>,
    mut done: tokio::sync::oneshot::Receiver<()>,
) {
    let remaining = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .zip(u64::try_from(accepted.deadline()).ok())
        .map_or(Duration::ZERO, |(now, deadline)| {
            Duration::from_secs(deadline).saturating_sub(now)
        });
    let caller_revoked = async {
        while accepted.verify_caller().await.is_ok() {
            tokio::time::sleep(INGRESS_CANCEL_POLL).await;
        }
    };
    // A queued database read must not delay either shutdown or the deadline.
    tokio::select! {
        biased;
        _ = &mut done => return,
        _ = lifecycle.wait_for_stop() => {},
        _ = tokio::time::sleep(remaining) => {},
        _ = caller_revoked => {},
    }
    control.cancel();
    let _ = accepted.cancel().await;
}

/// The SAME runtime framing used by native HTTP/WebSocket, not a separate
/// ingress completion interpretation. EOF/errors never fabricate Done.
use super::framing::StreamFraming;

/// The subscriber-facing error frame for one failed provider stream. Adapter
/// classification is preserved; the message never includes a retry hint
/// because none was sent.
fn provider_failure_event(error: &anyhow::Error) -> ChatStreamEvent {
    let retryable = provider_error_retryable(error);
    let message = if let Some(failure) = error.downcast_ref::<RotationPersistenceFailure>() {
        failure.to_string()
    } else if error.downcast_ref::<session::SessionFailure>().is_some()
        || error.downcast_ref::<super::ProviderHttpError>().is_some()
        || error.downcast_ref::<super::ProviderTimeout>().is_some()
        || error
            .downcast_ref::<crate::providers::protocols::IncompatibleWindow>()
            .is_some()
    {
        error.to_string()
    } else {
        "The provider request failed; the account or model may have changed.".into()
    };
    ChatStreamEvent::Error { message, retryable }
}

/// How long the ingress relay may wait for another provider frame before
/// re-checking whether its subscriber is still connected or the runtime has
/// stopped. `futures-channel` exposes no awaitable receiver-close
/// notification, so this mirrors the provider client's own 75 ms cancellation
/// poll. Dropping `provider_rx` on the next check lets the provider client
/// observe the closed channel and release its upstream body even when no
/// further frame ever arrives.
const INGRESS_CANCEL_POLL: Duration = Duration::from_millis(75);

fn deadline_elapsed(deadline: i64) -> bool {
    crate::storage::unix_timestamp()
        .ok()
        .and_then(|now| i64::try_from(now).ok())
        .is_none_or(|now| now >= deadline)
}

async fn subscriber_stopped(
    lifecycle: &crate::resources::RuntimeLifecycle,
    accepted: Option<&super::admission::AcceptedOperation>,
    deadline: Option<i64>,
) -> bool {
    if lifecycle.is_stopping() || deadline.is_some_and(deadline_elapsed) {
        return true;
    }
    if let Some(scope) = accepted {
        return scope.verify_caller().await.is_err();
    }
    false
}

async fn deliver(
    lifecycle: &crate::resources::RuntimeLifecycle,
    accepted: Option<&super::admission::AcceptedOperation>,
    tx: &mut futures_channel::mpsc::Sender<ChatStreamEvent>,
    event: ChatStreamEvent,
    deadline: Option<i64>,
) -> bool {
    let mut event = Some(event);
    loop {
        if tx.is_closed() || subscriber_stopped(lifecycle, accepted, deadline).await {
            return false;
        }
        // poll_ready is cancellation-safe: keep the received event until there
        // is capacity, while still checking stop, deadline and original caller.
        let ready = tokio::select! {
            ready = futures_util::future::poll_fn(|cx| std::pin::Pin::new(&mut *tx).poll_ready(cx)) => ready,
            _ = tokio::time::sleep(INGRESS_CANCEL_POLL) => continue,
        };
        if ready.is_err() || subscriber_stopped(lifecycle, accepted, deadline).await {
            return false;
        }
        return std::pin::Pin::new(&mut *tx)
            .start_send(event.take().unwrap())
            .is_ok();
    }
}

async fn forward_accepted_provider_events(
    lifecycle: &Arc<crate::resources::RuntimeLifecycle>,
    accepted: &crate::providers::inference::admission::AcceptedOperation,
    control: &Arc<crate::providers::inference::client::OperationControl>,
    tx: futures_channel::mpsc::Sender<ChatStreamEvent>,
    provider_rx: tokio::sync::mpsc::Receiver<ChatStreamEvent>,
) -> StreamFraming {
    forward_provider_events(lifecycle, Some((accepted, control)), tx, provider_rx).await
}

pub async fn forward_provider_events(
    lifecycle: &Arc<crate::resources::RuntimeLifecycle>,
    accepted: Option<(
        &crate::providers::inference::admission::AcceptedOperation,
        &Arc<crate::providers::inference::client::OperationControl>,
    )>,
    mut tx: futures_channel::mpsc::Sender<ChatStreamEvent>,
    mut provider_rx: tokio::sync::mpsc::Receiver<ChatStreamEvent>,
) -> StreamFraming {
    let mut framing = StreamFraming::default();
    let mut cancelled = false;
    let scope = accepted.map(|(scope, _)| scope);
    let deadline = scope.map(|scope| scope.deadline());
    loop {
        // Local cancellation only: a closed subscriber means the HTTP body is
        // gone, and a stopping runtime means this owned provider task must
        // release its body now. The upstream body drop is cleanup, never a
        // fabricated remote cancel or a retry.
        if !cancelled && (tx.is_closed() || subscriber_stopped(lifecycle, scope, deadline).await) {
            let Some((scope, control)) = accepted else {
                break;
            };
            control.cancel();
            cancelled = true;
            if scope.cancel().await.is_err() {
                framing.fail();
            }
            // Keep draining received facts after cancellation. The same control
            // stops physical transport while credential rotation still persists.
        }
        let next = tokio::select! {
            next = provider_rx.recv() => next,
            _ = tokio::time::sleep(INGRESS_CANCEL_POLL) => continue,
        };
        let Some(event) = next else { break };
        if matches!(event, ChatStreamEvent::NativeReplay { .. }) {
            continue;
        }
        let mut event = match event {
            ChatStreamEvent::Error { retryable, .. } => ChatStreamEvent::Error {
                message: "Couldn't finish.".into(),
                retryable,
            },
            event => event,
        };
        if let Some((scope, control)) = accepted {
            if scope.record(&mut event).await.is_err() {
                control.cancel();
                framing.fail();
                let _ = deliver(
                    lifecycle,
                    Some(scope),
                    &mut tx,
                    ChatStreamEvent::Error {
                        message: "Couldn't save the provider's reply.".into(),
                        retryable: false,
                    },
                    deadline,
                )
                .await;
                break;
            }
        }
        framing.observe(&event);
        let hold_done = accepted.is_some() && matches!(event, ChatStreamEvent::Done);
        if !cancelled {
            let can_continue = if hold_done {
                !tx.is_closed() && !subscriber_stopped(lifecycle, scope, deadline).await
            } else {
                deliver(
                    lifecycle,
                    scope,
                    &mut tx,
                    super::bounded_stream_usage(event),
                    deadline,
                )
                .await
            };
            if !can_continue {
                if let Some((scope, control)) = accepted {
                    control.cancel();
                    cancelled = true;
                    if scope.cancel().await.is_err() {
                        framing.fail();
                    }
                } else {
                    break;
                }
            }
        }
        if hold_done {
            // The provider sends Done last. Don't cancel a finished generation
            // while waiting for its owner to settle it.
            break;
        }
    }
    framing
}

/// Streaming ingress: takes the caller's admission slot, registers the
/// provider task with the same runtime lifecycle before returning the
/// subscriber side, and fails closed when the runtime is already stopping.
/// The registered future observes both the subscriber channel and the stop
/// request, so the lifecycle that admitted it also joins it.
pub async fn stream_chat(
    resources: crate::resources::RuntimeResources,
    caller: crate::identity::caller::AuthenticatedCaller,
    bounds: IntentBounds,
    request: ChatRequest,
) -> anyhow::Result<futures_channel::mpsc::Receiver<ChatStreamEvent>> {
    let lifecycle = resources.handles.lifecycle.clone();
    if lifecycle.is_stopping() {
        anyhow::bail!("Runtime is stopping; no provider stream was started.");
    }
    let (admitted, admission_result) = tokio::sync::oneshot::channel();
    let (mut tx, rx) = futures_channel::mpsc::channel(super::client::STREAM_QUEUE);
    let producer = lifecycle.clone();
    let Some(_owned) = lifecycle.spawn(
        crate::resources::OwnedWork::ProviderStream,
        None,
        async move {
            // Keep the admission slot while the provider task lives so owned
            // shutdown observes this effect until its upstream body is gone.
            let (accepted, _admission) =
                match admission::accept(&resources, &caller, bounds, &request).await {
                    Ok(scope) => scope,
                    Err(error) => {
                        let _ = admitted.send(Err(error));
                        return;
                    }
                };
            if admitted.send(Ok(())).is_err() {
                if let Err(error) = accepted.settle(false).await {
                    tracing::warn!(%error, "Could not settle disconnected provider request");
                }
                return;
            }
            let (provider_tx, provider_rx) =
                tokio::sync::mpsc::channel(crate::providers::inference::client::STREAM_QUEUE);
            let control = crate::providers::inference::client::OperationControl::new();
            let (result, framing) = futures_util::future::join(
                crate::providers::inference::client::stream_chat_inner(
                    &resources.store.database,
                    &resources.credentials,
                    &resources.store.provider_sessions,
                    &resources.store.provider_operations,
                    request,
                    caller.principal().user_id(),
                    Some(accepted.catalog_revision()),
                    &control,
                    provider_tx,
                    Arc::new(accepted.clone()),
                ),
                forward_accepted_provider_events(
                    &producer,
                    &accepted,
                    &control,
                    tx.clone(),
                    provider_rx,
                ),
            )
            .await;
            let cancelled = control.is_cancelled();
            // A terminal received in time remains deliverable even if saving it
            // waits past the provider deadline.
            let deadline = accepted.deadline();
            let closing = framing.deferred_closing().filter(|_| {
                result.is_ok()
                    && !cancelled
                    && (framing.received_done() || !deadline_elapsed(deadline))
            });
            if accepted
                .settle(result.is_ok() && framing.successful() && !cancelled)
                .await
                .is_err()
            {
                let event = match result.as_ref() {
                    Err(error) if error.is::<RotationPersistenceFailure>() => {
                        provider_failure_event(error)
                    }
                    _ => ChatStreamEvent::Error {
                        message: "Couldn't save the provider's reply.".into(),
                        retryable: false,
                    },
                };
                let _ = deliver(
                    &producer,
                    Some(&accepted),
                    &mut tx,
                    event,
                    closing.is_none().then_some(deadline),
                )
                .await;
                return;
            }
            match result {
                // Only an observed upstream terminal frame is framed as a closed
                // turn; EOF after partial output ends the stream without `Done`.
                Ok(()) => {
                    if let Some(closing) = closing {
                        let _ = deliver(&producer, Some(&accepted), &mut tx, closing, None).await;
                    }
                }
                Err(error) => {
                    let _ = deliver(
                        &producer,
                        Some(&accepted),
                        &mut tx,
                        provider_failure_event(&error),
                        Some(deadline),
                    )
                    .await;
                }
            }
        },
    ) else {
        anyhow::bail!("Runtime stopped before the provider stream could be registered.");
    };
    admission_result
        .await
        .map_err(|_| ProviderStopped("The server stopped during provider admission."))??;
    Ok(rx)
}
