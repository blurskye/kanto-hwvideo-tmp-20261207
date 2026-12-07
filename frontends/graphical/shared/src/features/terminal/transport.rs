//! The authority gate for terminal calls. The engine decides which call comes next and `execute`
//! sends it through `Calls`; `dispatch` sends it only while the captured source still holds, and
//! checks the source again after the reply.
use super::state::TerminalScope;
use crate::features::run_view::Source;
use dioxus::prelude::ReadableExt;
use kanto_client::{
    connection::ClientError,
    terminal::{TerminalCallError, TerminalConnection},
};
use kanto_contracts::projects::terminal::*;

/// What one call asks the runtime to do.
pub(super) enum Work {
    Start(StartTerminal),
    Command(TerminalCommand),
    Read(ReadTerminal),
}

/// One terminal's calls to the runtime. Each goes through `dispatch`.
pub(super) struct Calls<'a> {
    pub source: &'a Source,
    pub scope: &'a TerminalScope,
}

impl TerminalConnection for Calls<'_> {
    async fn start_terminal(
        &self,
        request: StartTerminal,
    ) -> Result<TerminalSnapshot, TerminalCallError> {
        dispatch(self.source, self.scope, Work::Start(request)).await
    }
    async fn read_terminal(
        &self,
        request: ReadTerminal,
    ) -> Result<TerminalSnapshot, TerminalCallError> {
        dispatch(self.source, self.scope, Work::Read(request)).await
    }
    async fn command_terminal(
        &self,
        request: TerminalCommand,
    ) -> Result<TerminalSnapshot, TerminalCallError> {
        dispatch(self.source, self.scope, Work::Command(request)).await
    }
}

/// SAME driver/transport owns dispatch. Retirement permits only exact retained session reads and
/// Close; it never authorizes input, resize or a new Start.
pub(super) async fn dispatch(
    source: &Source,
    scope: &TerminalScope,
    work: Work,
) -> Result<TerminalSnapshot, TerminalCallError> {
    if source.identity() != Some(&scope.binding) || !scope.matches_app(&source.app.peek()) {
        return Err(TerminalCallError::Transport(ClientError::StaleContext));
    }
    let retained = matches!(
        &work,
        Work::Read(_)
            | Work::Command(TerminalCommand {
                action: TerminalAction::Close,
                ..
            })
    );
    if source.root_current() {
        source
            .revalidate()
            .await
            .map_err(TerminalCallError::Transport)?;
    } else if retained {
        source
            .revalidate_retained()
            .await
            .map_err(TerminalCallError::Transport)?;
    } else {
        return Err(TerminalCallError::Transport(ClientError::StaleContext));
    }
    if !scope.matches_app(&source.app.peek()) || !source.retained_view_current() {
        return Err(TerminalCallError::Transport(ClientError::StaleContext));
    }
    let endpoint = if source.root_current() {
        source.endpoint()
    } else if retained {
        source.retained_endpoint()
    } else {
        return Err(TerminalCallError::Transport(ClientError::StaleContext));
    }
    .map_err(TerminalCallError::Transport)?;
    let settles_session = matches!(
        &work,
        Work::Start(_)
            | Work::Command(TerminalCommand {
                action: TerminalAction::Close,
                ..
            })
    );
    let mut reply = match work {
        Work::Start(request) => endpoint.start_terminal(request).await?,
        Work::Command(request) => endpoint.command_terminal(request).await?,
        Work::Read(request) => endpoint.read_terminal(request).await?,
    };
    // A read/stop receipt never renews ordinary private projection authority.
    let projection = if source.root_current() {
        source.revalidate().await
    } else if retained {
        source.revalidate_retained().await
    } else {
        Err(ClientError::StaleContext)
    };
    if let Err(error) = projection {
        if !settles_session {
            return Err(TerminalCallError::Unconfirmed(error));
        }
        // An accepted Start or Close still settles the exact session, but
        // output obtained across a failed projection check stays hidden.
        reply.screen = None;
        reply.status.detail = None;
        reply.status.signal = None;
    }
    Ok(reply)
}
