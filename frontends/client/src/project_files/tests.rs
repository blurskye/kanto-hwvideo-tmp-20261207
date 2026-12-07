use super::*;
use crate::service::Body;
use serde_json::Value;
use std::sync::{Arc, Mutex};
fn request() -> ListDirectory {
    ListDirectory {
        target: DirectoryTarget {
            project_directory_id: "grant".into(),
            path: "".into(),
        },
        cursor: None,
        limit: 2,
    }
}
fn page() -> DirectoryPage {
    DirectoryPage {
        target: request().target,
        revision: DirectoryRevision("ab".repeat(32)),
        entries: vec![
            DirectoryEntry {
                name: "a".into(),
                kind: EntryKind::Directory,
            },
            DirectoryEntry {
                name: "b".into(),
                kind: EntryKind::File,
            },
        ],
        next_cursor: None,
        scan_truncated: false,
        skipped_non_utf8: 0,
        skipped_unsafe_names: 0,
    }
}
#[test]
fn mismatched_scope_traversal_order_revision_and_cursors_are_invalid_responses() {
    let req = request();
    assert_eq!(
        validate_listing(&DirectoryListing::Page(page()), &req),
        Ok(())
    );
    let mut bad = page();
    bad.target.path = "other".into();
    assert_eq!(
        validate_listing(&DirectoryListing::Page(bad), &req),
        Err(ClientError::InvalidResponse)
    );
    let mut bad = page();
    bad.entries[0].name = "../escape".into();
    assert_eq!(
        validate_listing(&DirectoryListing::Page(bad), &req),
        Err(ClientError::InvalidResponse)
    );
    let mut bad = page();
    bad.entries.reverse();
    assert_eq!(
        validate_listing(&DirectoryListing::Page(bad), &req),
        Err(ClientError::InvalidResponse)
    );
    let mut bad = page();
    bad.revision.0 = "unknown".into();
    assert_eq!(
        validate_listing(&DirectoryListing::Page(bad), &req),
        Err(ClientError::InvalidResponse)
    );
    let mut bad = page();
    bad.next_cursor = Some(DirectoryCursor {
        target: bad.target.clone(),
        revision: bad.revision.clone(),
        after: "a".into(),
    });
    assert_eq!(
        validate_listing(&DirectoryListing::Page(bad), &req),
        Err(ClientError::InvalidResponse)
    );
    let mut more = req.clone();
    more.cursor = Some(DirectoryCursor {
        target: req.target.clone(),
        revision: DirectoryRevision("cd".repeat(32)),
        after: "0".into(),
    });
    assert_eq!(
        validate_listing(&DirectoryListing::Page(page()), &more),
        Err(ClientError::InvalidResponse)
    );
    assert_eq!(
        validate_listing(&DirectoryListing::StaleCursor, &more),
        Ok(())
    );
}
struct Bytes(Option<Vec<u8>>);
impl Body for Bytes {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        Ok(self.0.take())
    }
}
#[derive(Clone)]
struct Script {
    calls: Arc<Mutex<Vec<(String, Value)>>>,
    result: Result<DirectoryListing, ClientError>,
}
impl Transport for Script {
    type Body = Bytes;
    async fn post(
        &self,
        path: &str,
        body: Value,
        deadline: crate::service::Deadline,
    ) -> Result<Bytes, ClientError> {
        assert!(matches!(deadline, crate::service::Deadline::Unary(_)));
        self.calls.lock().unwrap().push((path.to_owned(), body));
        self.result
            .clone()
            .map(|result| Bytes(Some(serde_json::to_vec(&result).unwrap())))
    }
}
#[tokio::test]
async fn typed_service_validates_before_effect_and_transmits_exact_directory() {
    let calls = Arc::new(Mutex::new(vec![]));
    let connection = ServiceConnection(Script {
        calls: Arc::clone(&calls),
        result: Ok(DirectoryListing::Page(page())),
    });
    let req = request();
    assert!(matches!(
        connection.list_directory(req.clone()).await.unwrap(),
        DirectoryListing::Page(_)
    ));
    assert_eq!(
        calls.lock().unwrap()[0],
        (
            "/api/projects/files/list".to_owned(),
            serde_json::json!({"request":req})
        )
    );
    assert_eq!(
        connection
            .list_directory(ListDirectory {
                limit: 0,
                ..req.clone()
            })
            .await,
        Err(ClientError::InvalidRequest)
    );
    assert_eq!(calls.lock().unwrap().len(), 1);
    let denied = ServiceConnection(Script {
        calls,
        result: Err(ClientError::Forbidden),
    });
    assert_eq!(
        denied.list_directory(req).await,
        Err(ClientError::Forbidden)
    );
}
#[cfg(feature = "in-process-client")]
#[tokio::test]
async fn typed_in_process_bridge_uses_the_same_request_and_response_contract() {
    let connection =
        crate::in_process::InProcessConnection::from_dispatch(|path, body, streaming| {
            assert_eq!(path, "/api/projects/files/list");
            assert_eq!(body, serde_json::json!({"request":request()}));
            assert!(!streaming);
            Box::pin(async {
                Ok(crate::in_process::InProcessBody::from_bytes(
                    serde_json::to_vec(&DirectoryListing::Page(page())).unwrap(),
                ))
            })
        });
    assert_eq!(
        connection.list_directory(request()).await.unwrap(),
        DirectoryListing::Page(page())
    );
}
#[cfg(feature = "native-client")]
#[tokio::test]
async fn native_http_listing_rejects_wrong_target_and_preserves_typed_denial() {
    use axum::{extract::Json, http::StatusCode, routing::post, Router};
    let app = Router::new().route(
        "/api/projects/files/list",
        post(|Json(body): Json<Value>| async move {
            if body["request"]["target"]["project_directory_id"] == "denied" {
                return (StatusCode::FORBIDDEN, Json(Value::Null));
            }
            let mut bad = page();
            bad.target.path = "foreign".into();
            (
                StatusCode::OK,
                Json(serde_json::to_value(DirectoryListing::Page(bad)).unwrap()),
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let connection = crate::http::HttpConnection::new(
        &format!("http://{}", listener.local_addr().unwrap()),
        "fixture-token",
    )
    .unwrap();
    let task = tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    assert_eq!(
        connection.list_directory(request()).await,
        Err(ClientError::InvalidResponse)
    );
    let mut denied = request();
    denied.target.project_directory_id = "denied".into();
    assert_eq!(
        connection.list_directory(denied).await,
        Err(ClientError::Forbidden)
    );
    task.abort();
    let _ = task.await;
}
