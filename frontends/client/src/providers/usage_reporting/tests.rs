use super::*;
use crate::connection::ResourceContext;
fn context(runtime: &str) -> ResourceContext {
    ResourceContext {
        runtime_id: runtime.into(),
        principal_id: "principal".into(),
        project_directory_id: None,
    }
}
#[test]
fn captured_session_rejects_a_b_a_success_and_error() {
    let a = ClientSession::new((), context("a"));
    let capture = a.clone();
    let b = ClientSession::new((), context("b"));
    let again = ClientSession::new((), context("a"));
    assert_eq!(capture.reply(Ok(7)).into_current(&a), Ok(7));
    assert_eq!(
        capture.reply(Ok(7)).into_current(&b),
        Err(ClientError::StaleContext)
    );
    assert_eq!(
        capture.reply(Ok(7)).into_current(&again),
        Err(ClientError::StaleContext)
    );
    assert_eq!(
        capture
            .reply::<()>(Err(ClientError::Offline))
            .into_current(&again),
        Err(ClientError::StaleContext)
    );
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
mod transport {
    use super::*;
    use crate::service::{Body, ServiceConnection, Transport};
    use std::sync::{Arc, Mutex};
    struct Response(Option<Vec<u8>>);
    impl Body for Response {
        async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
            Ok(self.0.take())
        }
    }
    #[derive(Clone)]
    struct Mock(Arc<Mutex<Vec<(String, serde_json::Value)>>>);
    impl Transport for Mock {
        type Body = Response;
        async fn post(
            &self,
            path: &str,
            body: serde_json::Value,
            _deadline: crate::service::Deadline,
        ) -> Result<Response, ClientError> {
            self.0.lock().unwrap().push((path.to_owned(), body));
            Ok(Response(Some(b"[]".to_vec())))
        }
    }
    #[tokio::test]
    async fn metadata_read_uses_fixed_authenticated_route_not_a_reset_or_inference() {
        let trace = Arc::new(Mutex::new(vec![]));
        let connection = ServiceConnection(Mock(trace.clone()));
        assert!(connection.usage_accounts().await.unwrap().is_empty());
        let calls = trace.lock().unwrap();
        assert_eq!(
            calls.as_slice(),
            [(
                "/api/provider/usage/accounts".to_owned(),
                serde_json::json!({})
            )]
        );
    }
}
