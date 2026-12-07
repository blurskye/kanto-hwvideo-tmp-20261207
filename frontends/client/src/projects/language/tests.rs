use super::*;
use crate::{connection::ResourceContext, service::Body};
use serde_json::Value;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    Arc,
};
#[derive(Clone)]
struct FixtureTransport {
    calls: Arc<AtomicUsize>,
    wrong_revision: bool,
}
struct FixtureBody(Option<Vec<u8>>);
impl Body for FixtureBody {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.0.take())
    }
}
impl Transport for FixtureTransport {
    type Body = FixtureBody;
    async fn post(
        &self,
        path: &str,
        body: Value,
        deadline: crate::service::Deadline,
    ) -> Result<FixtureBody, ClientError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        assert_eq!(path, "/api/projects/language/open");
        assert!(matches!(deadline, crate::service::Deadline::Unary(_)));
        let request: OpenDocument = serde_json::from_value(body["request"].clone()).unwrap();
        let reply = DocumentOpened {
            document: DocumentVersion {
                scope: request.scope,
                document_id: "fixture-document".into(),
                revision: if self.wrong_revision {
                    request.revision + 1
                } else {
                    request.revision
                },
            },
            syntax: SyntaxSupport::PlainText,
        };
        Ok(FixtureBody(Some(serde_json::to_vec(&reply).unwrap())))
    }
}
fn scope() -> LanguageScope {
    LanguageScope {
        runtime_id: "runtime".into(),
        project_directory_id: "project".into(),
        client_epoch: "epoch".into(),
        chat_id: None,
    }
}
fn context() -> ResourceContext {
    ResourceContext {
        runtime_id: "runtime".into(),
        principal_id: "principal".into(),
        project_directory_id: Some("project".into()),
    }
}
fn open(scope: LanguageScope) -> OpenDocument {
    OpenDocument {
        scope,
        path: "main.rs".into(),
        language: "rust".into(),
        revision: 7,
        content: "é🙂".into(),
    }
}
#[tokio::test]
async fn captures_epoch_and_rejects_wrong_runtime_without_transport() {
    let transport = FixtureTransport {
        calls: Arc::new(AtomicUsize::new(0)),
        wrong_revision: false,
    };
    let session = ClientSession::new(ServiceConnection(transport.clone()), context());
    let mut wrong = scope();
    wrong.runtime_id = "other".into();
    assert_eq!(
        session
            .open_language_document(open(wrong))
            .await
            .into_current(&session)
            .unwrap_err(),
        ClientError::StaleContext
    );
    assert_eq!(transport.calls.load(Ordering::SeqCst), 0);
    let reply = session.open_language_document(open(scope())).await;
    let returned_to_a = ClientSession::new(ServiceConnection(transport), context());
    assert_eq!(
        reply.into_current(&returned_to_a).unwrap_err(),
        ClientError::StaleContext
    );
}
#[tokio::test]
async fn rejects_backend_response_for_another_unsaved_revision() {
    let transport = FixtureTransport {
        calls: Arc::new(AtomicUsize::new(0)),
        wrong_revision: true,
    };
    let session = ClientSession::new(ServiceConnection(transport), context());
    assert_eq!(
        session
            .open_language_document(open(scope()))
            .await
            .into_current(&session)
            .unwrap_err(),
        ClientError::InvalidResponse
    );
}
