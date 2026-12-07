//! Fake transport only. These fixtures never execute Git or touch a checkout.
use super::*;
mod operations;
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

    fn expected_principal(&self) -> Option<&str> {
        Some("principal")
    }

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
fn scope() -> GitScope {
    GitScope {
        runtime_id: "runtime".into(),
        project_directory_id: "project".into(),
        chat_id: Some(7),
    }
}
fn connection(response: Result<Value, ClientError>) -> ServiceConnection<Fixture> {
    ServiceConnection(Fixture {
        response,
        calls: RefCell::new(Vec::new()),
    })
}
fn apply(preview: GitPreview, _confirmed: bool) -> GitApplyRequest {
    GitApplyRequest {
        request_id: preview.request_id,
        scope: scope(),
        operation: preview.operation,
        expected_state: preview.expected_state,
    }
}
fn snapshot() -> GitSnapshot {
    GitSnapshot {
        scope: scope(),
        state: "e".repeat(64),
        head: None,
        head_ref: None,
        head_tree: Vec::new(),
        index: Vec::new(),
        working: Vec::new(),
        status: String::new(),
        refs: Vec::new(),
        active_operations: Vec::new(),
    }
}
fn preview() -> GitPreview {
    GitPreview {
        request_id: "captured-preview-0001".into(),
        scope: scope(),
        operation: GitOperation::SwitchBranch {
            branch: "topic".into(),
            object_id: "a".repeat(40),
        },
        expected_state: "full-preview-binding".into(),
        summary: "Switch to topic".into(),
        notices: Vec::new(),
    }
}
fn applied() -> GitApplyResult {
    GitApplyResult::Applied {
        request_id: preview().request_id,
        previous_state: preview().expected_state,
        snapshot: snapshot(),
    }
}

#[tokio::test]
async fn apply_preserves_full_preview_binding_and_deliberate_confirmation() {
    for confirmed in [false, true] {
        let client = connection(Ok(serde_json::to_value(applied()).unwrap()));
        assert_eq!(
            client.git_apply(apply(preview(), confirmed)).await.unwrap(),
            applied()
        );
        let expected = GitApplyRequest {
            request_id: preview().request_id,
            scope: scope(),
            operation: preview().operation,
            expected_state: preview().expected_state,
        };
        assert_eq!(
            *client.0.calls.borrow(),
            vec![(
                "/api/projects/git/apply".to_owned(),
                json!({"request": expected})
            ),]
        );
    }
}

#[tokio::test]
async fn apply_refuses_wrong_preview_acknowledgement_or_checkout_snapshot() {
    for field in ["request", "binding", "runtime", "project", "chat"] {
        let mut result = applied();
        let GitApplyResult::Applied {
            request_id,
            previous_state,
            snapshot,
        } = &mut result
        else {
            unreachable!()
        };
        match field {
            "request" => *request_id = "captured-preview-0002".into(),
            "binding" => *previous_state = snapshot.state.clone(),
            "runtime" => snapshot.scope.runtime_id = "another-runtime".into(),
            "project" => snapshot.scope.project_directory_id = "another-project".into(),
            _ => snapshot.scope.chat_id = Some(8),
        }
        let client = connection(Ok(serde_json::to_value(result).unwrap()));
        assert_eq!(
            client.git_apply(apply(preview(), true)).await,
            Err(ClientError::InvalidResponse)
        );
        assert_eq!(client.0.calls.borrow().len(), 1);
    }
}

#[tokio::test]
async fn uncertain_outcomes_and_transport_failures_are_not_retried() {
    let uncertain = GitApplyResult::Uncertain {
        message: "Effect acknowledgement lost; refresh before retrying".into(),
    };
    let client = connection(Ok(serde_json::to_value(&uncertain).unwrap()));
    assert_eq!(
        client.git_apply(apply(preview(), true)).await.unwrap(),
        uncertain
    );
    assert_eq!(client.0.calls.borrow().len(), 1);
    for error in [
        ClientError::Forbidden,
        ClientError::Conflict,
        ClientError::Offline,
    ] {
        let client = self::connection(Err(error.clone()));
        assert_eq!(client.git_apply(apply(preview(), true)).await, Err(error));
        assert_eq!(client.0.calls.borrow().len(), 1);
    }
}

#[test]
fn no_repository_is_only_a_context_reply_for_the_requested_folder() {
    let original = scope();
    let result = GitQueryResult::NoRepository {
        scope: original.clone(),
    };
    let wire = serde_json::to_string(&result).unwrap();
    let decoded = serde_json::from_str(&wire).unwrap();
    assert!(super::validate_query_reply(&original, &GitQuery::Context, &decoded).is_ok());
    assert!(super::validate_query_reply(&original, &GitQuery::Snapshot, &decoded).is_err());
    let mut other = original.clone();
    other.project_directory_id.push('x');
    assert!(super::validate_query_reply(&other, &GitQuery::Context, &decoded).is_err());
}

#[tokio::test]
async fn query_and_preview_use_exact_routes_and_observed_state() {
    let result = GitQueryResult::Snapshot(snapshot());
    let client = connection(Ok(serde_json::to_value(&result).unwrap()));
    assert_eq!(
        client
            .git_query(GitQueryRequest {
                scope: scope(),
                query: GitQuery::Snapshot,
                expected_state: Some(snapshot().state),
            })
            .await
            .unwrap(),
        result
    );
    assert_eq!(
        *client.0.calls.borrow(),
        vec![(
            "/api/projects/git/query".to_owned(),
            json!({"request": GitQueryRequest {
                scope: scope(), query: GitQuery::Snapshot, expected_state: Some(snapshot().state),
            }})
        ),]
    );
    let client = self::connection(Ok(serde_json::to_value(preview()).unwrap()));
    assert_eq!(
        client
            .git_preview(GitPreviewRequest {
                scope: scope(),
                operation: preview().operation,
            })
            .await
            .unwrap(),
        preview()
    );
    assert_eq!(
        *client.0.calls.borrow(),
        vec![(
            "/api/projects/git/preview".to_owned(),
            json!({"request": GitPreviewRequest { scope: scope(), operation: preview().operation }})
        ),]
    );
}
