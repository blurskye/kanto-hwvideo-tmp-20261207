//! Owns direct provider-chat endpoints, stream forwarding and their runtime-owned background tasks.
//! `send_provider_chat` and `stream_provider_chat` expose requests; `send_chat`
//! and `stream_chat` track accepted operations, received output and cancellation.
//! It does not implement upstream authentication, request formats or response parsing;
//! `kanto_runtime::providers::inference` and provider adapters own those behaviors.
#[cfg(feature = "server")]
pub use kanto_runtime::providers::inference::client::{allows_speed, allows_thinking};
#[cfg(feature = "server")]
pub(crate) use kanto_runtime::providers::inference::session;

use dioxus::fullstack::JsonStream;
#[cfg(feature = "server")]
use dioxus::prelude::dioxus_server;
use dioxus::prelude::{dioxus_fullstack, post, ServerFnError};
#[cfg(feature = "server")]
use kanto_runtime::providers::inference::admission::IntentBounds;

#[cfg(all(test, feature = "server"))]
mod compaction_tests;
#[cfg(all(test, feature = "server"))]
mod stream_tests;

/// Native compaction is runtime behaviour; the API keeps the call path.
#[cfg(feature = "server")]
pub(crate) mod compaction {
    pub use kanto_runtime::providers::inference::compaction::*;
}

pub use kanto_contracts::providers::wire::{
    ChatContentPart, ChatMessage, ChatRequest, ChatResponse, ChatRole, ChatStreamEvent,
    FinishReason, ToolCall, ToolChoice, ToolDefinition,
};

#[post("/api/provider/chat", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn send_provider_chat(
    request: ChatRequest,
    operation_id: String,
    elapsed_seconds: u32,
) -> Result<ChatResponse, ServerFnError> {
    let resources =
        crate::resources::current().map_err(|error| ServerFnError::new(error.to_string()))?;
    let bounds = IntentBounds::new(&operation_id, elapsed_seconds)
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    send_chat(&resources, &caller, bounds, request)
        .await
        .map_err(|error| {
            if error.downcast_ref::<ProviderStopped>().is_some() {
                ServerFnError::new(error.to_string())
            } else {
                ServerFnError::new("Couldn't finish.")
            }
        })
}

#[post("/api/provider/chat/stream", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn stream_provider_chat(
    request: ChatRequest,
    operation_id: String,
    elapsed_seconds: u32,
) -> Result<JsonStream<ChatStreamEvent>, ServerFnError> {
    let resources =
        crate::resources::current().map_err(|error| ServerFnError::new(error.to_string()))?;
    let bounds = IntentBounds::new(&operation_id, elapsed_seconds)
        .map_err(|error| ServerFnError::new(error.to_string()))?;
    stream_chat(resources, caller.0, bounds, request)
        .await
        .map_err(|error| ServerFnError::new(error.to_string()))
}

#[cfg(feature = "server")]
pub use kanto_runtime::providers::inference::direct::{send_chat, ProviderStopped};

#[cfg(feature = "server")]
pub async fn stream_chat(
    resources: crate::resources::RuntimeResources,
    caller: kanto_runtime::identity::caller::AuthenticatedCaller,
    bounds: IntentBounds,
    request: ChatRequest,
) -> anyhow::Result<JsonStream<ChatStreamEvent>> {
    Ok(JsonStream::new(
        kanto_runtime::providers::inference::direct::stream_chat(
            resources, caller, bounds, request,
        )
        .await?,
    ))
}

#[cfg(all(test, feature = "server"))]
use kanto_runtime::providers::inference::framing::StreamFraming;

#[cfg(all(test, feature = "server"))]
async fn forward_provider_events(
    lifecycle: &std::sync::Arc<kanto_runtime::resources::RuntimeLifecycle>,
    tx: futures_channel::mpsc::Sender<ChatStreamEvent>,
    provider_rx: tokio::sync::mpsc::Receiver<ChatStreamEvent>,
) -> StreamFraming {
    kanto_runtime::providers::inference::direct::forward_provider_events(
        lifecycle,
        None,
        tx,
        provider_rx,
    )
    .await
}
