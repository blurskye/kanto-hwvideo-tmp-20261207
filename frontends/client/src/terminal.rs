//! Terminal transport uses the selected authenticated runtime. No PTY, parser,
//! process implementation or frontend-asserted authorization enters this crate.
use crate::connection::ClientError;
use kanto_contracts::projects::terminal::*;
use kanto_frontend_shared::terminal::{
    check_snapshot, Call, TerminalFailure, TerminalReply, TerminalRequest,
};
use std::future::Future;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalCallError {
    Transport(ClientError),
    Runtime(TerminalError),
    Unconfirmed(ClientError),
}
impl std::fmt::Display for TerminalCallError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transport(e) | Self::Unconfirmed(e) => std::fmt::Display::fmt(e, f),
            Self::Runtime(e) => std::fmt::Display::fmt(e, f),
        }
    }
}
impl TerminalCallError {
    /// Whether the runtime or the transport says this attempt did not run. An earlier attempt
    /// of the same request may still be uncertain.
    pub fn definitely_not_run(&self) -> bool {
        match self {
            Self::Transport(error) => error.definitely_rejected(),
            Self::Unconfirmed(_) => false,
            Self::Runtime(error) => matches!(
                error,
                TerminalError::Unauthorized
                    | TerminalError::StaleScope
                    | TerminalError::AcknowledgementRequired
                    | TerminalError::InvalidRequest
                    | TerminalError::Busy
                    | TerminalError::NotRunning
            ),
        }
    }
}
/// Successful replies have been checked for shape and request scope.
pub trait TerminalConnection {
    fn start_terminal(
        &self,
        request: StartTerminal,
    ) -> impl Future<Output = Result<TerminalSnapshot, TerminalCallError>>;
    fn read_terminal(
        &self,
        request: ReadTerminal,
    ) -> impl Future<Output = Result<TerminalSnapshot, TerminalCallError>>;
    fn command_terminal(
        &self,
        request: TerminalCommand,
    ) -> impl Future<Output = Result<TerminalSnapshot, TerminalCallError>>;
}

/// Sends one request from a terminal session. Give the reply to `TerminalSession::apply`.
pub async fn execute<C: TerminalConnection>(client: &C, request: TerminalRequest) -> TerminalReply {
    let result = match &request.call {
        Call::Start(call) => client.start_terminal(call.clone()).await,
        Call::Command(call) => client.command_terminal(call.clone()).await,
        Call::Read(call) => client.read_terminal(call.clone()).await,
    };
    let result = result.map_err(|error| TerminalFailure {
        message: error.to_string(),
        definite: error.definitely_not_run(),
        missing: matches!(error, TerminalCallError::Runtime(TerminalError::NotFound)),
        not_running: matches!(error, TerminalCallError::Runtime(TerminalError::NotRunning)),
    });
    TerminalReply { request, result }
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
use crate::service::{ServiceConnection, Transport};
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: Transport> TerminalConnection for ServiceConnection<T> {
    async fn start_terminal(
        &self,
        request: StartTerminal,
    ) -> Result<TerminalSnapshot, TerminalCallError> {
        if !request.size.valid() || request.operation_id.is_empty() {
            return Err(TerminalCallError::Transport(ClientError::InvalidRequest));
        }
        let reply: TerminalResult<TerminalSnapshot> = self
            .json(
                "/api/projects/terminal/start",
                serde_json::json!({"request":request}),
            )
            .await
            .map_err(TerminalCallError::Transport)?;
        checked(
            reply.map_err(TerminalCallError::Runtime)?,
            &Call::Start(request),
        )
    }
    async fn read_terminal(
        &self,
        request: ReadTerminal,
    ) -> Result<TerminalSnapshot, TerminalCallError> {
        if request.scrollback > SCROLLBACK_ROWS {
            return Err(TerminalCallError::Transport(ClientError::InvalidRequest));
        }
        let reply: TerminalResult<TerminalSnapshot> = self
            .json(
                "/api/projects/terminal/read",
                serde_json::json!({"request":request}),
            )
            .await
            .map_err(TerminalCallError::Transport)?;
        checked(
            reply.map_err(TerminalCallError::Runtime)?,
            &Call::Read(request),
        )
    }
    async fn command_terminal(
        &self,
        request: TerminalCommand,
    ) -> Result<TerminalSnapshot, TerminalCallError> {
        let reply: TerminalResult<TerminalSnapshot> = self
            .json(
                "/api/projects/terminal/command",
                serde_json::json!({"request":request}),
            )
            .await
            .map_err(TerminalCallError::Transport)?;
        checked(
            reply.map_err(TerminalCallError::Runtime)?,
            &Call::Command(request),
        )
    }
}
/// The runtime's reply must answer the call that asked for it, in that call's scope and session.
fn checked(reply: TerminalSnapshot, call: &Call) -> Result<TerminalSnapshot, TerminalCallError> {
    let scope = match call {
        Call::Start(request) => &request.scope,
        Call::Command(request) => &request.scope,
        Call::Read(request) => &request.scope,
    };
    if check_snapshot(scope, call, &reply) {
        Ok(reply)
    } else {
        Err(TerminalCallError::Transport(ClientError::InvalidResponse))
    }
}
#[cfg(all(
    test,
    any(
        feature = "native-client",
        feature = "browser-client",
        feature = "iroh-client",
        feature = "in-process-client"
    )
))]
mod contract_tests;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn replies_cannot_cross_runtime_project_chat_or_session() {
        let scope = TerminalScope {
            runtime_id: "a".into(),
            project_directory_id: "p".into(),
            chat_id: 1,
        };
        let read = |session: &str| {
            Call::Read(ReadTerminal {
                scope: scope.clone(),
                session_id: session.into(),
                after_revision: None,
                scrollback: 0,
            })
        };
        let mut reply = TerminalSnapshot {
            scope: scope.clone(),
            session_id: "t".into(),
            revision: 1,
            next_sequence: 1,
            status: TerminalStatus {
                phase: TerminalPhase::Starting,
                exit_code: None,
                signal: None,
                cleanup_confirmed: false,
                output_bytes: 0,
                detail: None,
            },
            screen: None,
        };
        assert!(checked(reply.clone(), &read("t")).is_ok());
        assert!(checked(reply.clone(), &read("other")).is_err());
        reply.scope.chat_id = 2;
        assert!(checked(reply, &read("t")).is_err());
    }
}
