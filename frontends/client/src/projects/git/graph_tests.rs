use super::*;

fn scope() -> GitScope {
    GitScope {
        runtime_id: "runtime".into(),
        project_directory_id: "project".into(),
        chat_id: Some(7),
    }
}
fn page() -> GitHistoryPage {
    GitHistoryPage {
        scope: scope(),
        guard: GitHistoryGuard {
            state: "a".repeat(64),
        },
        head: None,
        head_ref: Some("refs/heads/main".into()),
        refs: vec![],
        shallow: vec![],
        commits: vec![],
        next_cursor: None,
    }
}
#[test]
fn graph_scope_guard_cursor_and_response_kind_are_not_mutation_snapshots() {
    let request = GitQuery::Graph {
        cursor: None,
        limit: 25,
    };
    let original = page();
    assert!(
        validate_query_reply(&scope(), &request, &GitQueryResult::Graph(original.clone())).is_ok()
    );
    let mut changed = original.clone();
    changed.scope.runtime_id = "other".into();
    assert!(validate_query_reply(&scope(), &request, &GitQueryResult::Graph(changed)).is_err());
    let mut changed = original.clone();
    changed.scope.chat_id = Some(8);
    assert!(validate_query_reply(&scope(), &request, &GitQueryResult::Graph(changed)).is_err());
    let mut changed = original.clone();
    changed.guard.state = "file-snapshot".into();
    assert!(validate_query_reply(&scope(), &request, &GitQueryResult::Graph(changed)).is_err());
    let mut changed = original.clone();
    changed.next_cursor = Some(GitHistoryCursor {
        guard: changed.guard.clone(),
        skip: 1,
    });
    assert!(validate_query_reply(&scope(), &request, &GitQueryResult::Graph(changed)).is_err());
    let wrong_guard = GitQuery::Graph {
        cursor: Some(GitHistoryCursor {
            guard: GitHistoryGuard {
                state: "b".repeat(64),
            },
            skip: 1,
        }),
        limit: 25,
    };
    assert!(validate_query_reply(
        &scope(),
        &wrong_guard,
        &GitQueryResult::Graph(original.clone())
    )
    .is_err());
    assert!(validate_query_reply(
        &scope(),
        &GitQuery::Snapshot,
        &GitQueryResult::Graph(original)
    )
    .is_err());
    assert!(validate_query_reply(
        &scope(),
        &request,
        &GitQueryResult::Worktrees {
            scope: scope(),
            worktrees: Vec::new(),
        }
    )
    .is_err());
}
#[test]
fn graph_continuation_binds_both_guard_and_exact_page_extent() {
    let mut value = page();
    value.commits.push(GitCommit {
        object_id: "1".repeat(40),
        parents: vec![],
        tree: "2".repeat(40),
        author: "A <a@invalid>".into(),
        timestamp: 1,
        subject: "exact".into(),
        message: "exact\r\nlast".into(),
    });
    let request = GitQuery::Graph {
        cursor: Some(GitHistoryCursor {
            guard: value.guard.clone(),
            skip: 25,
        }),
        limit: 1,
    };
    value.next_cursor = Some(GitHistoryCursor {
        guard: value.guard.clone(),
        skip: 26,
    });
    assert!(
        validate_query_reply(&scope(), &request, &GitQueryResult::Graph(value.clone())).is_ok()
    );
    value.next_cursor.as_mut().unwrap().skip = 27;
    assert!(
        validate_query_reply(&scope(), &request, &GitQueryResult::Graph(value.clone())).is_err()
    );
    value.next_cursor.as_mut().unwrap().skip = 26;
    value.next_cursor.as_mut().unwrap().guard.state = "f".repeat(64);
    assert!(
        validate_query_reply(&scope(), &request, &GitQueryResult::Graph(value.clone())).is_err()
    );
    value.next_cursor = None;
    value.commits.push(value.commits[0].clone());
    let request = GitQuery::Graph {
        cursor: Some(GitHistoryCursor {
            guard: value.guard.clone(),
            skip: 25,
        }),
        limit: 2,
    };
    assert!(validate_query_reply(&scope(), &request, &GitQueryResult::Graph(value)).is_err());
}
