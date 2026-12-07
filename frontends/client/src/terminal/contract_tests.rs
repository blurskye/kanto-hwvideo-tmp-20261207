//! Selected-transport fixtures only: no host process or terminal is started.
use super::*;
use crate::service::{Body, ServiceConnection, Transport};
use serde_json::{json, Value};
use std::cell::RefCell;

struct Fixture {
    response: Result<Value, ClientError>,
    calls: RefCell<Vec<(String, Value)>>,
}
struct Bytes(Option<Vec<u8>>);
impl Body for Bytes {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.0.take())
    }
}
impl Transport for Fixture {
    type Body = Bytes;
    async fn post(
        &self,
        path: &str,
        body: Value,
        deadline: crate::service::Deadline,
    ) -> Result<Bytes, ClientError> {
        assert!(matches!(deadline, crate::service::Deadline::Unary(_)));
        self.calls.borrow_mut().push((path.to_owned(), body));
        self.response
            .clone()
            .map(|value| Bytes(Some(serde_json::to_vec(&value).unwrap())))
    }
}
fn fixture(response: Result<TerminalSnapshot, TerminalError>) -> ServiceConnection<Fixture> {
    ServiceConnection(Fixture {
        response: Ok(serde_json::to_value(response).unwrap()),
        calls: RefCell::new(Vec::new()),
    })
}
fn scope() -> TerminalScope {
    TerminalScope {
        runtime_id: "runtime-a".into(),
        project_directory_id: "project".into(),
        chat_id: 7,
    }
}
fn snapshot() -> TerminalSnapshot {
    TerminalSnapshot {
        scope: scope(),
        session_id: "terminal".into(),
        revision: 3,
        next_sequence: 2,
        status: TerminalStatus {
            phase: TerminalPhase::Running,
            exit_code: None,
            signal: None,
            cleanup_confirmed: false,
            output_bytes: 12,
            detail: None,
        },
        screen: None,
    }
}
fn start() -> StartTerminal {
    StartTerminal {
        scope: scope(),
        operation_id: "stable-start".into(),
        acknowledgement: Some(HostAccessAcknowledgement::FullHostAccess),
        size: TerminalSize::default(),
    }
}
fn read() -> ReadTerminal {
    ReadTerminal {
        scope: scope(),
        session_id: "terminal".into(),
        after_revision: Some(2),
        scrollback: 0,
    }
}
fn command() -> TerminalCommand {
    TerminalCommand {
        scope: scope(),
        session_id: "terminal".into(),
        sequence: 1,
        action: TerminalAction::Input {
            text: "é🙂\n".into(),
            paste: true,
        },
    }
}

#[tokio::test]
async fn selected_transport_preserves_scope_consent_sequences_and_viewport() {
    let client = fixture(Ok(snapshot()));
    assert_eq!(client.start_terminal(start()).await.unwrap(), snapshot());
    assert_eq!(client.read_terminal(read()).await.unwrap(), snapshot());
    assert_eq!(
        client.command_terminal(command()).await.unwrap(),
        snapshot()
    );
    assert_eq!(
        *client.0.calls.borrow(),
        vec![
            (
                "/api/projects/terminal/start".to_owned(),
                json!({"request": start()})
            ),
            (
                "/api/projects/terminal/read".to_owned(),
                json!({"request": read()})
            ),
            (
                "/api/projects/terminal/command".to_owned(),
                json!({"request": command()})
            ),
        ]
    );
    assert_eq!(
        client.0.calls.borrow()[0].1["request"]["acknowledgement"],
        json!("full_host_access")
    );
}

#[tokio::test]
async fn runtime_rejections_are_not_success_or_transport_errors() {
    for error in [
        TerminalError::Unauthorized,
        TerminalError::StaleScope,
        TerminalError::AcknowledgementRequired,
        TerminalError::SequenceConflict,
        TerminalError::NotFound,
        TerminalError::Unavailable,
    ] {
        let client = fixture(Err(error));
        assert_eq!(
            client.start_terminal(start()).await,
            Err(TerminalCallError::Runtime(error))
        );
        assert_eq!(
            client.read_terminal(read()).await,
            Err(TerminalCallError::Runtime(error))
        );
        assert_eq!(
            client.command_terminal(command()).await,
            Err(TerminalCallError::Runtime(error))
        );
        assert_eq!(
            client.0.calls.borrow().len(),
            3,
            "each explicit call dispatches once"
        );
    }
}

#[tokio::test]
async fn uncertain_input_is_never_replayed_or_acknowledged_locally() {
    let client = ServiceConnection(Fixture {
        response: Err(ClientError::Offline),
        calls: RefCell::new(Vec::new()),
    });
    assert_eq!(
        client.command_terminal(command()).await,
        Err(TerminalCallError::Transport(ClientError::Offline))
    );
    assert_eq!(
        *client.0.calls.borrow(),
        vec![(
            "/api/projects/terminal/command".to_owned(),
            json!({"request": command()})
        ),]
    );
}

#[tokio::test]
async fn snapshots_for_another_machine_project_chat_or_terminal_are_rejected() {
    for field in [
        "runtime_id",
        "project_directory_id",
        "chat_id",
        "session_id",
    ] {
        let mut reply = snapshot();
        match field {
            "runtime_id" => reply.scope.runtime_id = "runtime-b".into(),
            "project_directory_id" => reply.scope.project_directory_id = "other-project".into(),
            "chat_id" => reply.scope.chat_id = 8,
            _ => reply.session_id = "other-terminal".into(),
        }
        let client = fixture(Ok(reply));
        assert_eq!(
            client.read_terminal(read()).await,
            Err(TerminalCallError::Transport(ClientError::InvalidResponse))
        );
        assert_eq!(
            client.command_terminal(command()).await,
            Err(TerminalCallError::Transport(ClientError::InvalidResponse))
        );
    }
}

#[tokio::test]
async fn invalid_start_geometry_and_history_never_reach_transport() {
    let client = fixture(Ok(snapshot()));
    let mut request = start();
    request.size.rows = 1;
    assert_eq!(
        client.start_terminal(request).await,
        Err(TerminalCallError::Transport(ClientError::InvalidRequest))
    );
    let mut request = start();
    request.operation_id.clear();
    assert_eq!(
        client.start_terminal(request).await,
        Err(TerminalCallError::Transport(ClientError::InvalidRequest))
    );
    let mut request = read();
    request.scrollback = SCROLLBACK_ROWS + 1;
    assert_eq!(
        client.read_terminal(request).await,
        Err(TerminalCallError::Transport(ClientError::InvalidRequest))
    );
    assert!(client.0.calls.borrow().is_empty());
}
