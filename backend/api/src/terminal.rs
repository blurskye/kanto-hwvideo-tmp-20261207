//! Exposes authenticated project terminal creation, output reads and terminal commands.
//! `start_terminal`, `read_terminal` and `command_terminal` pass the verified user,
//! runtime ID and request to the installed terminal owner.
//! It does not own pseudoterminals or supervise shell processes;
//! `kanto_runtime::execution::terminal` implements those Linux operations.
#[cfg(feature = "server")]
use crate::auth::http::{ContinuationAuthority, HttpState};
use dioxus::prelude::*;
#[cfg(feature = "server")]
use dioxus::server::axum::Extension;
use kanto_contracts::projects::terminal::*;
#[cfg(feature = "server")]
use kanto_runtime::identity::Principal;

#[cfg(all(feature = "server", target_os = "linux"))]
fn authority(captured: ContinuationAuthority) -> kanto_runtime::execution::terminal::Authority {
    std::sync::Arc::new(move || {
        let captured = captured.clone();
        Box::pin(async move { captured.revalidate().await })
    })
}

#[post("/api/projects/terminal/start", principal: Extension<Principal>, state: Extension<HttpState>, continuation: Extension<ContinuationAuthority>)]
pub async fn start_terminal(
    request: StartTerminal,
) -> Result<TerminalResult<TerminalSnapshot>, ServerFnError> {
    #[cfg(all(feature = "server", target_os = "linux"))]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Runtime resources unavailable."))?;
        Ok(resources
            .handles
            .terminals
            .start(
                resources.store.database.clone(),
                principal.0,
                authority(continuation.0),
                &state.runtime_id,
                resources.handles.lifecycle.clone(),
                request,
            )
            .await)
    }
    #[cfg(all(feature = "server", not(target_os = "linux")))]
    {
        let _ = (principal, state, continuation, request);
        Ok(Err(TerminalError::Unavailable))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified terminal ingress")
}
#[post("/api/projects/terminal/read", principal: Extension<Principal>, state: Extension<HttpState>, continuation: Extension<ContinuationAuthority>)]
pub async fn read_terminal(
    request: ReadTerminal,
) -> Result<TerminalResult<TerminalSnapshot>, ServerFnError> {
    #[cfg(all(feature = "server", target_os = "linux"))]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Runtime resources unavailable."))?;
        Ok(resources
            .handles
            .terminals
            .read(
                &resources.store.database,
                &principal,
                &state.runtime_id,
                request,
                authority(continuation.0),
            )
            .await)
    }
    #[cfg(all(feature = "server", not(target_os = "linux")))]
    {
        let _ = (principal, state, continuation, request);
        Ok(Err(TerminalError::Unavailable))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified terminal ingress")
}
#[post("/api/projects/terminal/command", principal: Extension<Principal>, state: Extension<HttpState>, continuation: Extension<ContinuationAuthority>)]
pub async fn command_terminal(
    request: TerminalCommand,
) -> Result<TerminalResult<TerminalSnapshot>, ServerFnError> {
    #[cfg(all(feature = "server", target_os = "linux"))]
    {
        let resources = crate::resources::current()
            .map_err(|_| ServerFnError::new("Runtime resources unavailable."))?;
        Ok(resources
            .handles
            .terminals
            .command(
                &resources.store.database,
                &principal,
                &state.runtime_id,
                request,
                authority(continuation.0),
            )
            .await)
    }
    #[cfg(all(feature = "server", not(target_os = "linux")))]
    {
        let _ = (principal, state, continuation, request);
        Ok(Err(TerminalError::Unavailable))
    }
    #[cfg(not(feature = "server"))]
    unreachable!("client calls verified terminal ingress")
}
