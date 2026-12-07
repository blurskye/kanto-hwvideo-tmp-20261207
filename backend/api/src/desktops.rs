use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::desktops::*;
#[cfg(feature = "server")]
use kanto_runtime::identity::caller::AuthenticatedCaller;

#[post("/api/conversations/desktop", caller: Extension<AuthenticatedCaller>)]
pub async fn desktop(request: DesktopRequest) -> Result<DesktopReply, ServerFnError> {
    #[cfg(all(feature = "server", target_os = "linux"))]
    return kanto_runtime::desktops::request(&caller, request)
        .await
        .map_err(|_| ServerFnError::ServerError {
            code: 409,
            message: "Desktop is unavailable, busy, or has changed.".into(),
            details: None,
        });
    #[cfg(all(feature = "server", not(target_os = "linux")))]
    {
        let _ = (caller, request);
        Ok(DesktopReply {
            view: DesktopView {
                state: DesktopState::Unavailable,
                session_id: None,
                human_holding: false,
                lease: None,
                agent_busy: false,
                warning: None,
            },
            jpeg: None,
        })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated desktop route")
}

#[post("/api/conversations/desktop/stream", caller: Extension<AuthenticatedCaller>)]
pub async fn desktop_stream(
    request: DesktopStreamRequest,
) -> Result<
    dioxus::fullstack::JsonStream<kanto_contracts::browser::BrowserStreamEvent>,
    ServerFnError,
> {
    #[cfg(all(feature = "server", target_os = "linux"))]
    {
        let reader = kanto_runtime::desktops::subscribe(&caller, request)
            .await
            .map_err(|_| ServerFnError::ServerError {
                code: 409,
                message: "Desktop viewing is unavailable.".into(),
                details: None,
            })?;
        Ok(dioxus::fullstack::JsonStream::new(
            futures_util::stream::unfold(reader, |mut reader| async {
                reader.recv().await.map(|event| (event, reader))
            }),
        ))
    }
    #[cfg(all(feature = "server", not(target_os = "linux")))]
    {
        let _ = (caller, request);
        Err(ServerFnError::ServerError {
            code: 409,
            message: "Desktop viewing is unavailable.".into(),
            details: None,
        })
    }
    #[cfg(not(feature = "server"))]
    unreachable!("authenticated desktop stream")
}
