use super::*;
fn record() -> GitOperationRecord {
    GitOperationRecord {
        sequence: 3,
        request_id: preview().request_id,
        scope: scope(),
        principal_id: "principal".into(),
        operation: Some(preview().operation),
        preview_fingerprint: preview().expected_state,
        summary: preview().summary,
        state: GitOperationState::Succeeded,
        message: "effect settled; snapshot unavailable".into(),
        admitted_at: 1,
        updated_at: 2,
    }
}
#[tokio::test]
async fn explicit_resubmission_reuses_the_captured_identity_without_an_automatic_retry() {
    let client = connection(Err(ClientError::Offline));
    let retained = preview();
    for _ in 0..2 {
        assert_eq!(
            client.git_apply(apply(retained.clone(), true)).await,
            Err(ClientError::Offline)
        );
    }
    let calls = client.0.calls.borrow();
    assert_eq!(
        calls.len(),
        2,
        "one transport call per explicit submission, no hidden retry"
    );
    assert_eq!(calls[0], calls[1]);
    assert_eq!(calls[0].1["request"]["request_id"], retained.request_id);
}
#[tokio::test]
async fn missing_identity_is_not_replaced_with_a_random_retry() {
    let client = connection(Ok(Value::Null));
    let mut retained = preview();
    retained.request_id.clear();
    assert_eq!(
        client.git_apply(apply(retained, true)).await,
        Err(ClientError::InvalidRequest)
    );
    assert!(client.0.calls.borrow().is_empty());
}
#[tokio::test]
async fn durable_apply_fact_must_match_scope_request_preview_and_intent() {
    let record = record();
    let client = connection(Ok(serde_json::to_value(GitApplyResult::Recorded {
        operation: record.clone(),
    })
    .unwrap()));
    assert!(matches!(
        client.git_apply(apply(preview(), true)).await.unwrap(),
        GitApplyResult::Recorded { .. }
    ));
    for n in 0..5 {
        let mut changed = record.clone();
        match n {
            0 => changed.request_id.push('x'),
            1 => changed.principal_id = "other-principal".into(),
            2 => changed.preview_fingerprint.push('x'),
            3 => {
                changed.operation = Some(GitOperation::AddWorktree {
                    branch: "other".into(),
                    commit: "b".repeat(40),
                });
            }
            _ => changed.scope.chat_id = None,
        }
        let client = super::connection(Ok(serde_json::to_value(GitApplyResult::Recorded {
            operation: changed,
        })
        .unwrap()));
        assert_eq!(
            client.git_apply(apply(preview(), true)).await,
            Err(ClientError::InvalidResponse)
        );
    }
}
#[tokio::test]
async fn lookup_is_scoped_and_read_only() {
    let record = record();
    let query = GitQuery::Operations(GitOperationsQuery::Get {
        request_id: record.request_id.clone(),
    });
    let result = GitQueryResult::Operations(GitOperationsResult::Record {
        scope: scope(),
        request_id: record.request_id.clone(),
        record: Some(record),
    });
    let mut wrong = result.clone();
    if let GitQueryResult::Operations(GitOperationsResult::Record {
        record: Some(record),
        ..
    }) = &mut wrong
    {
        record.principal_id = "other-principal".into();
    }
    let wrong_client = connection(Ok(serde_json::to_value(&wrong).unwrap()));
    assert_eq!(
        wrong_client
            .git_query(GitQueryRequest {
                scope: scope(),
                query: query.clone(),
                expected_state: None,
            })
            .await,
        Err(ClientError::InvalidResponse)
    );
    let client = connection(Ok(serde_json::to_value(&result).unwrap()));
    assert_eq!(
        client
            .git_query(GitQueryRequest {
                scope: scope(),
                query: query.clone(),
                expected_state: None,
            })
            .await
            .unwrap(),
        result
    );
    assert_eq!(
        client
            .git_query(GitQueryRequest {
                scope: scope(),
                query: query.clone(),
                expected_state: Some("not-a-journal-guard".into()),
            })
            .await,
        Err(ClientError::InvalidRequest)
    );
    assert_eq!(client.0.calls.borrow().len(), 1);
    assert_eq!(
        client.0.calls.borrow()[0],
        (
            "/api/projects/git/query".to_owned(),
            json!({"request":GitQueryRequest { scope: scope(), query, expected_state: None }})
        )
    );
}
