use super::*;
use crate::connection::{ClientSession, ResourceContext};
use crate::service::Body;
use std::cell::RefCell;
struct Fixture {
    response: serde_json::Value,
    requests: RefCell<Vec<(String, serde_json::Value)>>,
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
        body: serde_json::Value,
        deadline: crate::service::Deadline,
    ) -> Result<Bytes, ClientError> {
        assert!(matches!(deadline, crate::service::Deadline::Unary(_)));
        self.requests.borrow_mut().push((path.to_owned(), body));
        Ok(Bytes(Some(serde_json::to_vec(&self.response).unwrap())))
    }
}
fn fixture(response: serde_json::Value) -> ServiceConnection<Fixture> {
    ServiceConnection(Fixture {
        response,
        requests: RefCell::new(vec![]),
    })
}
fn input() -> SubmitTask {
    serde_json::from_value(json!({"operation_id":"stable-id","request":{"chat_id":7,"prompt":"Exact independent task","access_scope":"workspace_write","preferred_provider_id":"provider","preferred_model_id":"model","preferred_account_id":"account"},"acceptance_criteria":["Observed evidence"],"limits":{"model_attempts":8,"tool_calls":4,"parallel_workers":1,"elapsed_seconds":60}})).unwrap()
}
#[tokio::test]
async fn task_submission_preserves_operation_identity_and_captured_session() {
    let connection = fixture(json!({"task_id":1,"chat_id":8,"run_id":"run-task"}));
    let context = ResourceContext {
        runtime_id: "runtime-a".into(),
        principal_id: "owner".into(),
        project_directory_id: None,
    };
    let session = ClientSession::new(connection, context.clone());
    let reply = session.submit_task(input()).await;
    assert_eq!(
        session.connection().0.requests.borrow()[0],
        (
            kanto_contracts::daemon::admission::SUBMIT_TASK.to_owned(),
            json!({"input":input()})
        )
    );
    let changed = ClientSession::new((), context);
    assert_eq!(reply.into_current(&changed), Err(ClientError::StaleContext));
    // A caller-chosen reconciliation retry keeps the same payload and operation;
    // no automatic model retry is introduced by this transport.
    let reply = session.submit_task(input()).await;
    assert_eq!(reply.into_current(&session).unwrap().task_id, 1);
    assert_eq!(
        session.connection().0.requests.borrow()[0],
        session.connection().0.requests.borrow()[1]
    );
}
#[tokio::test]
async fn task_handle_cannot_reuse_the_caller_conversation() {
    let client = fixture(json!({"task_id":1,"chat_id":7,"run_id":"run-task"}));
    assert_eq!(
        client.submit_task(input()).await,
        Err(ClientError::InvalidResponse)
    );
}
#[tokio::test]
async fn task_pages_enforce_cursor_and_preview_bounds() {
    let summary = |id, chars| json!({"handle":{"task_id":id,"chat_id":id,"run_id":"run"},"objective_preview":"界".repeat(chars),"objective_truncated":true,"execution_status":"running"});
    for response in [
        json!({"tasks":[summary(3,1),summary(4,1)],"next_before":null}),
        json!({"tasks":[summary(3,513)],"next_before":null}),
        json!({"tasks":[summary(3,1)],"next_before":2}),
    ] {
        assert_eq!(
            fixture(response).tasks(Some(5)).await,
            Err(ClientError::InvalidResponse)
        );
    }
    let client = fixture(json!({"tasks":[summary(3,512)],"next_before":3}));
    assert_eq!(client.tasks(Some(5)).await.unwrap().next_before, Some(3));
    assert_eq!(
        client.0.requests.borrow()[0],
        ("/api/tasks/list".to_owned(), json!({"before_task_id":5}))
    );
}
