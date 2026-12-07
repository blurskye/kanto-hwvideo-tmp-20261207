//! Typed call ingress. Original authenticated caller proof is required for every
//! media action; runtime owners perform admission, fencing and persistence.
use dioxus::fullstack::JsonStream;
use dioxus::prelude::*;
use kanto_contracts::conversations::calls::*;

#[post("/api/calls/start", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn start_call(request: StartCall) -> Result<CallStart, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Call runtime is unavailable."))?;
        kanto_runtime::conversations::calls::start(&resources, caller.0, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/calls/view", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn call_view(request: CallRef) -> Result<CallStart, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Call runtime is unavailable."))?;
        kanto_runtime::conversations::calls::view(&resources, &caller, &request.call_id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/calls/turn", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn upload_voice_turn(
    request: VoiceTurnUpload,
) -> Result<VoiceTurnReceipt, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Call runtime is unavailable."))?;
        kanto_runtime::conversations::calls::turn(&resources, caller.0, request)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/calls/interrupt", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn interrupt_call(request: CallPress) -> Result<CallView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Call runtime is unavailable."))?;
        kanto_runtime::conversations::calls::interrupt(
            &resources,
            &caller,
            &request.call_id,
            request.turn,
        )
        .await
        .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/calls/release", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn release_call(request: CallPress) -> Result<CallView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Call runtime is unavailable."))?;
        kanto_runtime::conversations::calls::release(
            &resources,
            &caller,
            &request.call_id,
            request.turn,
        )
        .await
        .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/calls/end", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn end_call(request: CallRef) -> Result<CallView, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Call runtime is unavailable."))?;
        kanto_runtime::conversations::calls::end(&resources, &caller, &request.call_id)
            .await
            .map_err(error)
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[post("/api/calls/stream", caller: dioxus::server::axum::Extension<kanto_runtime::identity::caller::AuthenticatedCaller>)]
pub async fn stream_call(request: CallRef) -> Result<JsonStream<CallStreamEvent>, ServerFnError> {
    #[cfg(feature = "server")]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Call runtime is unavailable."))?;
        let subscription =
            kanto_runtime::conversations::calls::subscribe(&resources, &caller, &request.call_id)
                .await
                .map_err(error)?;
        Ok(JsonStream::new(futures_util::stream::unfold(
            subscription,
            |mut subscription| async move {
                subscription.next().await.map(|event| (event, subscription))
            },
        )))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("generated authenticated transport")
}
#[cfg(feature = "server")]
fn error(error: anyhow::Error) -> ServerFnError {
    if kanto_runtime::runs::admission::is_refusal(&error) {
        ServerFnError::new(error.to_string())
    } else {
        ServerFnError::new("Couldn't confirm the call. Reload before trying again.")
    }
}
