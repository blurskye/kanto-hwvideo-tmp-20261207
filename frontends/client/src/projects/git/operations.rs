//! Validate scoped journal replies; calling never mints or retries an apply ID.
use super::*;

pub(super) fn valid_id(id: &str) -> bool {
    (16..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub(super) fn valid_record(scope: &GitScope, record: &GitOperationRecord) -> bool {
    record.scope == *scope
        && valid_id(&record.request_id)
        && !record.principal_id.is_empty()
        && record.sequence > 0
        && !record.preview_fingerprint.is_empty()
        && record.updated_at >= record.admitted_at
}
pub(super) fn valid_query(query: &GitOperationsQuery) -> bool {
    match query {
        GitOperationsQuery::Get { request_id } => valid_id(request_id),
        GitOperationsQuery::List { before, limit } => {
            (1..=100).contains(limit) && before.is_none_or(|n| n > 0)
        }
    }
}
pub(super) fn valid_reply(
    scope: &GitScope,
    query: &GitOperationsQuery,
    result: &GitOperationsResult,
) -> bool {
    match (query, result) {
        (
            GitOperationsQuery::Get { request_id },
            GitOperationsResult::Record {
                scope: observed,
                request_id: id,
                record,
            },
        ) => {
            observed == scope
                && id == request_id
                && record
                    .as_ref()
                    .is_none_or(|r| r.request_id == *id && valid_record(scope, r))
        }
        (
            GitOperationsQuery::List { before, limit },
            GitOperationsResult::Page {
                scope: observed,
                records,
                next_before,
            },
        ) => {
            let mut previous = *before;
            let mut ids = std::collections::BTreeSet::new();
            observed == scope
                && records.len() <= usize::from(*limit)
                && records.iter().all(|r| {
                    let valid = valid_record(scope, r)
                        && previous.is_none_or(|n| r.sequence < n)
                        && ids.insert(&r.request_id);
                    previous = Some(r.sequence);
                    valid
                })
                && next_before.is_none_or(|n| records.last().is_some_and(|r| n == r.sequence))
        }
        _ => false,
    }
}
pub(super) fn principal_matches(principal: &str, result: &GitOperationsResult) -> bool {
    match result {
        GitOperationsResult::Page { records, .. } => records
            .iter()
            .all(|record| record.principal_id == principal),
        GitOperationsResult::Record { record, .. } => record
            .as_ref()
            .is_none_or(|record| record.principal_id == principal),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn record() -> GitOperationRecord {
        GitOperationRecord {
            sequence: 9,
            request_id: "captured-request-0001".into(),
            scope: GitScope {
                runtime_id: "r".into(),
                project_directory_id: "p".into(),
                chat_id: Some(1),
            },
            principal_id: "owner".into(),
            operation: Some(GitOperation::SwitchBranch {
                branch: "topic".into(),
                object_id: "a".repeat(40),
            }),
            preview_fingerprint: "bound-evidence".into(),
            summary: "Switch to topic".into(),
            state: GitOperationState::Unknown,
            message: "No replay".into(),
            admitted_at: 1,
            updated_at: 2,
        }
    }
    #[test]
    fn wrong_scope_identity_order_and_cursor_do_not_reconcile() {
        let a = record();
        let scope = a.scope.clone();
        let query = GitOperationsQuery::Get {
            request_id: a.request_id.clone(),
        };
        let mut result = GitOperationsResult::Record {
            scope: scope.clone(),
            request_id: a.request_id.clone(),
            record: Some(a.clone()),
        };
        assert!(valid_reply(&scope, &query, &result));
        if let GitOperationsResult::Record {
            record: Some(r), ..
        } = &mut result
        {
            r.scope.chat_id = Some(2);
        }
        assert!(!valid_reply(&scope, &query, &result));
        let query = GitOperationsQuery::List {
            before: None,
            limit: 20,
        };
        assert!(!valid_reply(
            &scope,
            &query,
            &GitOperationsResult::Page {
                scope: scope.clone(),
                records: vec![a.clone(), a.clone()],
                next_before: None
            }
        ));
        assert!(!valid_reply(
            &scope,
            &query,
            &GitOperationsResult::Page {
                scope: scope.clone(),
                records: vec![a],
                next_before: Some(8)
            }
        ));
    }
}
