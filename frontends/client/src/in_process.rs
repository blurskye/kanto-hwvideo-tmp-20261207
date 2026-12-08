//! Type-erased in-process dispatch for authenticated server rendering.
//!
//! The daemon composition root supplies one dispatch function that re-enters the
//! authenticated router with the request's verified principal; every typed
//! operation then runs through the same [`ServiceConnection`] used by HTTP,
//! browser and Iroh transports. This module contains no backend, SQL or
//! transport-session imports: it exists so the shared graphical UI can keep
//! calling typed frontend operations when no network hop is appropriate.

use crate::connection::ClientError;
use crate::service::{Body, Deadline, ServiceConnection, Transport};
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use std::collections::VecDeque;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// Connection whose calls are dispatched by the daemon presentation owner.
pub type InProcessConnection = ServiceConnection<InProcessTransport>;

type DispatchFuture = InProcessDispatchFuture;
type Dispatch = dyn Fn(&str, &str, Value, Deadline) -> DispatchFuture + 'static;

/// Boxed dispatch result produced by the daemon's authenticated adapter.
pub type InProcessDispatchFuture =
    Pin<Box<dyn Future<Output = Result<InProcessBody, ClientError>> + 'static>>;

#[derive(Clone)]
pub struct InProcessTransport {
    dispatch: Arc<Dispatch>,
    principal_id: Option<String>,
}
impl InProcessConnection {
    /// Construct from the daemon's authenticated dispatcher. The dispatcher is
    /// called with the same method/path/JSON/streaming shape as HTTP transports
    /// and must already bind the verified caller context.
    pub fn from_dispatch(
        dispatch: impl Fn(&str, Value, bool) -> InProcessDispatchFuture + 'static,
    ) -> Self {
        Self::from_http_dispatch(None, move |method, path, body, deadline| {
            if method == "POST" {
                dispatch(path, body, matches!(deadline, Deadline::Stream))
            } else {
                Box::pin(async { Err(ClientError::Incompatible) })
            }
        })
    }

    pub fn from_http_dispatch(
        principal_id: Option<String>,
        dispatch: impl Fn(&str, &str, Value, Deadline) -> InProcessDispatchFuture + 'static,
    ) -> Self {
        ServiceConnection(InProcessTransport {
            dispatch: Arc::new(dispatch),
            principal_id,
        })
    }
}
impl Transport for InProcessTransport {
    type Body = InProcessBody;

    fn expected_principal(&self) -> Option<&str> {
        self.principal_id.as_deref()
    }

    fn post(
        &self,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> impl Future<Output = Result<Self::Body, ClientError>> {
        self.request("POST", path, body, deadline)
    }

    fn request(
        &self,
        method: &str,
        path: &str,
        body: Value,
        deadline: Deadline,
    ) -> impl Future<Output = Result<Self::Body, ClientError>> {
        (self.dispatch)(method, path, body, deadline)
    }
}

/// Response body for in-process dispatch, read only as the caller needs it.
pub struct InProcessBody {
    chunks: VecDeque<Vec<u8>>,
    stream: Option<Pin<Box<dyn Stream<Item = Result<Vec<u8>, ClientError>> + Send>>>,
}
impl InProcessBody {
    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Self {
            chunks: VecDeque::from([bytes]),
            stream: None,
        }
    }

    pub fn from_stream(
        stream: impl Stream<Item = Result<Vec<u8>, ClientError>> + Send + 'static,
    ) -> Self {
        Self {
            chunks: VecDeque::new(),
            stream: Some(Box::pin(stream)),
        }
    }

    /// Stream chunks in order; the sender reports transport failures instead of
    /// silently ending the stream.
    pub fn channel(
        capacity: usize,
    ) -> (
        futures_channel::mpsc::Sender<Result<Vec<u8>, ClientError>>,
        Self,
    ) {
        let (sender, receiver) = futures_channel::mpsc::channel(capacity.max(1));
        (sender, Self::from_stream(receiver))
    }
}
impl Body for InProcessBody {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        if let Some(bytes) = self.chunks.pop_front() {
            return Ok(Some(bytes));
        }
        let Some(stream) = &mut self.stream else {
            return Ok(None);
        };
        let chunk = stream.next().await;
        if chunk.is_none() {
            self.stream = None;
        }
        chunk.transpose()
    }
}

impl crate::identity::CookieIdentityConnection for InProcessConnection {
    async fn login(
        &self,
        username: String,
        password: String,
    ) -> Result<kanto_contracts::identity::SessionBinding, ClientError> {
        let binding: kanto_contracts::identity::SessionBinding = self
            .json(
                "/api/auth/login",
                serde_json::json!({"username": username, "password": password}),
            )
            .await?;
        validate_binding(binding)
    }
    async fn initialize(
        &self,
        request: kanto_contracts::identity::InitializeRuntimeRequest,
    ) -> Result<kanto_contracts::identity::SessionBinding, ClientError> {
        let binding: kanto_contracts::identity::SessionBinding = self
            .json(
                "/api/provider/setup/complete",
                serde_json::json!({"request": request}),
            )
            .await?;
        validate_binding(binding)
    }
}
fn validate_binding(
    binding: kanto_contracts::identity::SessionBinding,
) -> Result<kanto_contracts::identity::SessionBinding, ClientError> {
    if binding.is_valid() {
        Ok(binding)
    } else {
        Err(ClientError::InvalidResponse)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connection::GoalConnection;

    fn dispatch(path: &str, body: Value, _streaming: bool) -> DispatchFuture {
        let goal = serde_json::json!({
            "chat_id": body.get("chat_id").and_then(Value::as_i64).unwrap_or(0),
            "revision": 1,
            "value": body.get("value").cloned().unwrap_or(Value::Null),
        });
        let response = match path {
            "/api/conversations/goal" => Ok(serde_json::to_vec(&goal).unwrap()),
            "/api/conversations/goal/create" => Ok(serde_json::to_vec(
                &serde_json::json!({"chat_id": 1, "revision": 1, "value": null}),
            )
            .unwrap()),
            _ => Err(ClientError::Forbidden),
        };
        Box::pin(async move { response.map(InProcessBody::from_bytes) })
    }

    #[tokio::test]
    async fn typed_operations_use_the_injected_dispatcher() {
        let connection = InProcessConnection::from_dispatch(dispatch);
        let goal = connection.goal(7).await.unwrap();
        assert_eq!(goal.chat_id, 7);
        assert_eq!(connection.goal(0).await, Err(ClientError::InvalidRequest));
        assert_eq!(
            connection
                .create_goal("keep".into())
                .await
                .unwrap()
                .revision,
            1
        );
    }

    #[tokio::test]
    async fn ssr_attachment_machine_and_task_calls_need_no_network_feature() {
        use crate::{
            attachments::AttachmentConnection, machines::MachinesConnection, tasks::TaskConnection,
        };
        use std::{cell::RefCell, rc::Rc};
        let paths = Rc::new(RefCell::new(Vec::new()));
        let captured = paths.clone();
        let connection = InProcessConnection::from_dispatch(move |path, _, _| {
            captured.borrow_mut().push(path.to_owned());
            Box::pin(async { Err(ClientError::Forbidden) })
        });
        assert!(matches!(
            connection
                .attachment_preview("project".into(), "file".into(), false)
                .await,
            Err(ClientError::Forbidden)
        ));
        assert!(matches!(
            connection.paired_devices().await,
            Err(ClientError::Forbidden)
        ));
        assert!(matches!(
            connection.tasks(None).await,
            Err(ClientError::Forbidden)
        ));
        assert_eq!(
            *paths.borrow(),
            vec![
                "/api/attachments/preview",
                "/api/machines/devices",
                "/api/tasks/list"
            ]
        );
    }

    #[tokio::test]
    async fn access_protocol_in_process_paths_and_replies_keep_captured_source() {
        use crate::connection::{ClientSession, ResourceContext};
        use kanto_contracts::{daemon::admission, runs::AgentChatIntent, tasks::SubmitTask};
        use std::{cell::RefCell, rc::Rc};
        for reject in [false, true] {
            let paths = Rc::new(RefCell::new(Vec::new()));
            let captured = paths.clone();
            let connection = InProcessConnection::from_dispatch(move |path, body, streaming| {
                assert!(!streaming);
                captured.borrow_mut().push((path.to_owned(), body));
                let response = if reject {
                    Err(ClientError::Incompatible)
                } else {
                    match path {
                        admission::START_RUN => {
                            Ok(serde_json::json!({"run_id":"run","chat_id":7,"title":"Captured"}))
                        }
                        admission::SUBMIT_TASK => {
                            Ok(serde_json::json!({"task_id":1,"run_id":"task","chat_id":8}))
                        }
                        _ => panic!("unexpected admission path: {path}"),
                    }
                };
                Box::pin(async move {
                    response
                        .map(|value| InProcessBody::from_bytes(serde_json::to_vec(&value).unwrap()))
                })
            });
            let context = ResourceContext {
                runtime_id: "runtime-a".into(),
                principal_id: "owner".into(),
                project_directory_id: None,
            };
            let session = ClientSession::new(connection, context.clone());
            let input: AgentChatIntent = serde_json::from_value(serde_json::json!({"chat_id":7,"prompt":"inspect","access_scope":"read_only","mode":"plan"})).unwrap();
            let mut task_input = input.clone();
            task_input.mode = kanto_contracts::runs::AgentRunMode::Build;
            let task: SubmitTask = serde_json::from_value(serde_json::json!({"operation_id":"captured-operation","request":task_input,"acceptance_criteria":["Exact evidence"],"limits":{"model_attempts":1,"tool_calls":0,"parallel_workers":0,"elapsed_seconds":60}})).unwrap();
            let run_reply = session.start_run(input.clone()).await;
            let task_reply = session.submit_task(task.clone()).await;
            let returned = ClientSession::new((), context);
            assert_eq!(
                run_reply.into_current(&returned),
                Err(ClientError::StaleContext)
            );
            assert_eq!(
                task_reply.into_current(&returned),
                Err(ClientError::StaleContext)
            );
            let recorded = paths.borrow();
            assert_eq!(recorded.len(), 2, "no probe or legacy retry");
            assert_eq!(
                recorded[0],
                (
                    admission::START_RUN.to_owned(),
                    serde_json::json!({"request":input})
                )
            );
            assert_eq!(
                recorded[1],
                (
                    admission::SUBMIT_TASK.to_owned(),
                    serde_json::json!({"input":task})
                )
            );
        }
    }

    #[tokio::test]
    async fn streamed_bodies_preserve_chunks_and_failures() {
        let (mut sender, mut body) = InProcessBody::channel(2);
        sender.try_send(Ok(b"first".to_vec())).expect("first chunk");
        sender
            .try_send(Ok(b"second".to_vec()))
            .expect("second chunk");
        drop(sender);
        assert_eq!(body.chunk().await.unwrap().as_deref(), Some(&b"first"[..]));
        assert_eq!(body.chunk().await.unwrap().as_deref(), Some(&b"second"[..]));
        assert_eq!(body.chunk().await.unwrap(), None);

        let (mut sender, mut body) = InProcessBody::channel(1);
        sender
            .try_send(Err(ClientError::Offline))
            .expect("failure chunk");
        assert_eq!(body.chunk().await, Err(ClientError::Offline));
    }
}
