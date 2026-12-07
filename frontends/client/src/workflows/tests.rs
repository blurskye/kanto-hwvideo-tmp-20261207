use super::*;
use crate::service::{Body, Deadline, ServiceConnection, Transport};
use serde_json::json;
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
        deadline: Deadline,
    ) -> Result<Bytes, ClientError> {
        let expected = if path == "/api/workflows/runs/stop" {
            45
        } else {
            15
        };
        assert!(matches!(deadline, Deadline::Unary(limit) if limit.as_secs() == expected));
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

fn run(id: &str, created_at: i64) -> serde_json::Value {
    json!({
        "run_id": id,
        "chat_id": 3,
        "reference": {"id": "review", "revision": 1},
        "title": "Review",
        "status": "completed",
        "paused": false,
        "created_at": created_at
    })
}

#[tokio::test]
async fn save_sends_the_expected_revision_and_definition() {
    let request = SaveWorkflow {
        id: "review".into(),
        expected_revision: 0,
        definition: Definition {
            title: "Review".into(),
            description: String::new(),
            code: "1".into(),
        },
    };
    let accepted = WorkflowView {
        reference: Reference {
            id: request.id.clone(),
            revision: 1,
        },
        definition: request.definition.clone(),
        retired: false,
    };
    let connection = fixture(serde_json::to_value(&accepted).unwrap());
    assert_eq!(
        connection
            .save_workflow_definition(request.clone())
            .await
            .unwrap(),
        accepted
    );
    assert_eq!(
        *connection.0.requests.borrow(),
        vec![(
            "/api/workflows/definitions/save".to_owned(),
            json!({"request": request}),
        )]
    );

    let retired = WorkflowView {
        retired: true,
        ..accepted
    };
    assert_eq!(
        fixture(json!(retired))
            .save_workflow_definition(request)
            .await,
        Err(ClientError::InvalidResponse)
    );
}

#[tokio::test]
async fn pause_reports_completion_if_the_run_finished_before_the_reply() {
    let mut view = run("run-a", 20);
    view["definition"] = json!({"title":"Review", "description":"", "code":"1"});
    view["args"] = json!({});
    view["error"] = serde_json::Value::Null;
    view["result"] = serde_json::Value::Null;
    let connection = fixture(view.clone());
    let completed = connection
        .pause_workflow_run("run-a".into(), true)
        .await
        .unwrap();
    assert_eq!(
        completed.status,
        kanto_contracts::runs::RunLifecycleState::Completed
    );
    assert!(!completed.paused);
    assert_eq!(
        *connection.0.requests.borrow(),
        vec![(
            "/api/workflows/runs/pause".to_owned(),
            json!({"run_id": "run-a", "paused": true}),
        )]
    );
    assert_eq!(
        fixture(view).pause_workflow_run("run-b".into(), true).await,
        Err(ClientError::InvalidResponse)
    );
}

#[tokio::test]
async fn run_list_sends_the_cursor_and_accepts_an_ordered_page() {
    let connection = fixture(json!({
        "runs": [run("run-b", 20), run("run-a", 19)],
        "next_before": null
    }));
    let cursor = WorkflowRunCursor {
        created_at: 30,
        run_id: "run-z".into(),
    };
    let page = connection.list_workflow_runs(Some(cursor)).await.unwrap();
    assert_eq!(page.runs.len(), 2);
    let requests = connection.0.requests.borrow();
    assert_eq!(requests[0].0, "/api/workflows/runs/list");
    assert_eq!(
        requests[0].1,
        json!({"before": {"created_at": 30, "run_id": "run-z"}})
    );
}

#[tokio::test]
async fn stop_allows_the_backend_cleanup_window_and_returns_its_result() {
    let mut view = run("run-a", 20);
    view["definition"] = json!({"title":"Review", "description":"", "code":"1"});
    view["args"] = json!({});
    view["error"] = serde_json::Value::Null;
    view["result"] = serde_json::Value::Null;
    let connection = fixture(view.clone());
    let stopped = connection.stop_workflow_run("run-a".into()).await.unwrap();
    assert_eq!(stopped.run_id, "run-a");
    assert_eq!(
        stopped.status,
        kanto_contracts::runs::RunLifecycleState::Completed
    );
    assert_eq!(
        *connection.0.requests.borrow(),
        vec![(
            "/api/workflows/runs/stop".to_owned(),
            json!({"run_id": "run-a"}),
        )]
    );
    assert_eq!(
        fixture(view).stop_workflow_run("run-b".into()).await,
        Err(ClientError::InvalidResponse)
    );
}
