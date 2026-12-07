use super::*;

fn request(id: &str) -> GitApplyRequest {
    GitApplyRequest {
        request_id: id.into(),
        scope: GitScope {
            runtime_id: "runtime".into(),
            project_directory_id: "project".into(),
            chat_id: Some(7),
        },
        operation: GitOperation::SwitchBranch {
            branch: "topic".into(),
            object_id: "a".repeat(40),
        },
        expected_state: "exact-preview".into(),
    }
}
async fn database() -> Database {
    let db = Database::connect("sqlite::memory:").await.unwrap();
    // Only the journal's migration registration table is needed in this fixture.
    sqlx::query("create table canonical_schema_migrations(version integer primary key,name text not null,applied_at integer not null)")
        .execute(db.pool()).await.unwrap();
    super::super::migrations::git_operations::migrate(&db)
        .await
        .unwrap();
    db
}
#[tokio::test]
async fn duplicate_identity_binds_every_intent_field() {
    let db = database().await;
    let a = request("captured-request-0001");
    let Admission::Inserted(stored) = admit(&db, "owner", &a, "Switch branch").await.unwrap()
    else {
        panic!("expected a new Git operation");
    };
    identical(&stored, &a).unwrap();
    for n in 0..6 {
        let mut b = a.clone();
        match n {
            0 => b.scope.runtime_id.push('x'),
            1 => b.scope.project_directory_id.push('x'),
            2 => b.scope.chat_id = None,
            3 => b.expected_state.push('x'),
            4 => {
                b.operation = GitOperation::AddWorktree {
                    branch: "other".into(),
                    commit: "b".repeat(40),
                }
            }
            _ => b.request_id.push('x'),
        }
        assert!(identical(&stored, &b).is_err());
    }
}
#[tokio::test]
async fn admission_is_once_under_concurrent_same_and_mismatched_ids() {
    let db = database().await;
    let request = request("captured-request-0001");
    let (a, b) = tokio::join!(
        admit(&db, "owner", &request, "Switch to topic"),
        admit(&db, "owner", &request, "Switch to topic")
    );
    let a = a.unwrap();
    let b = b.unwrap();
    assert!(matches!(
        (&a, &b),
        (Admission::Inserted(_), Admission::Existing(_))
            | (Admission::Existing(_), Admission::Inserted(_))
    ));
    let (a, b) = match (a, b) {
        (Admission::Inserted(a), Admission::Existing(b))
        | (Admission::Existing(a), Admission::Inserted(b)) => (a, b),
        _ => unreachable!(),
    };
    assert_eq!(a, b);
    assert_eq!(a.state, GitOperationState::EffectInFlight);
    let mut changed = request.clone();
    changed.expected_state = "new-preview".into();
    assert!(admit(&db, "owner", &changed, "Changed").await.is_err());
    assert_eq!(
        get(&db, "owner", &request.scope, &request.request_id)
            .await
            .unwrap(),
        Some(a)
    );

    let first = self::request("captured-request-0002");
    let mut second = first.clone();
    second.operation = GitOperation::AddWorktree {
        branch: "other".into(),
        commit: "b".repeat(40),
    };
    let (a, b) = tokio::join!(
        admit(&db, "owner", &first, "first"),
        admit(&db, "owner", &second, "second")
    );
    assert_ne!(
        a.is_ok(),
        b.is_ok(),
        "only one mismatched intent can win admission"
    );
    assert_eq!(
        list(&db, "owner", &request.scope, None, 100)
            .await
            .unwrap()
            .0
            .len(),
        2
    );
}
#[tokio::test]
async fn reads_and_identity_reuse_are_principal_project_chat_and_runtime_scoped() {
    let db = database().await;
    let a = request("captured-request-0001");
    admit(&db, "owner", &a, "exact").await.unwrap();
    assert!(get(&db, "other", &a.scope, &a.request_id)
        .await
        .unwrap()
        .is_none());
    for n in 0..3 {
        let mut scope = a.scope.clone();
        match n {
            0 => scope.runtime_id.push('x'),
            1 => scope.project_directory_id.push('x'),
            _ => scope.chat_id = None,
        }
        assert!(get(&db, "owner", &scope, &a.request_id)
            .await
            .unwrap()
            .is_none());
        assert!(list(&db, "owner", &scope, None, 20)
            .await
            .unwrap()
            .0
            .is_empty());
    }
    let mut changed = a.clone();
    changed.scope.project_directory_id = "other".into();
    assert!(
        reconcile(&db, "owner", &changed).await.is_err(),
        "moving ID to another project never executes"
    );
    changed = a.clone();
    changed.scope.chat_id = None;
    assert!(admit(&db, "owner", &changed, "other chat").await.is_err());
    assert!(matches!(
        admit(&db, "other", &a, "independent principal")
            .await
            .unwrap(),
        Admission::Inserted(_)
    ));
    changed = a;
    changed.scope.runtime_id = "other-runtime".into();
    assert!(matches!(
        admit(&db, "owner", &changed, "independent runtime")
            .await
            .unwrap(),
        Admission::Inserted(_)
    ));
}
#[tokio::test]
async fn settlement_is_retained_immutable_and_complete_across_owner_restart() {
    let db = database().await;
    for (n, outcome) in [
        GitOperationState::Succeeded,
        GitOperationState::Unknown,
        GitOperationState::Failed,
        GitOperationState::Cancelled,
    ]
    .into_iter()
    .enumerate()
    {
        let request = request(&format!("captured-request-{n:04}"));
        admit(&db, "owner", &request, "retained summary 界\r\n")
            .await
            .unwrap();
        let saved = settle(
            &db,
            "owner",
            &request,
            &outcome,
            "exact\r\nno final newline",
        )
        .await
        .unwrap();
        assert_eq!(saved.state, outcome);
        assert_eq!(
            settle(
                &db,
                "owner",
                &request,
                &GitOperationState::Unknown,
                "late error"
            )
            .await
            .unwrap(),
            saved
        );
    }
    let unfinished = request("captured-request-pending");
    admit(&db, "owner", &unfinished, "admitted before effect")
        .await
        .unwrap();
    let clone = db.clone();
    recover_interrupted(&clone).await.unwrap();
    assert_eq!(
        get(&clone, "owner", &unfinished.scope, &unfinished.request_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        GitOperationState::EffectInFlight
    );
    // A fresh owner around the SAME persisted pool models process-generation loss,
    // not merely a frontend reconnect. Real file reopen is tested below too.
    let restarted = Database::from_sqlite_pool(db.pool().clone());
    recover_interrupted(&restarted).await.unwrap();
    let unknown = get(
        &restarted,
        "owner",
        &unfinished.scope,
        &unfinished.request_id,
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(unknown.state, GitOperationState::Unknown);
    assert!(matches!(
        admit(&restarted, "owner", &unfinished, "do not replay")
            .await
            .unwrap(),
        Admission::Existing(_)
    ));
    let records = list(&restarted, "owner", &unfinished.scope, None, 100)
        .await
        .unwrap()
        .0;
    assert_eq!(records.len(), 5);
    assert_eq!(
        records
            .iter()
            .filter(|r| r.message == "exact\r\nno final newline")
            .count(),
        4
    );
}
#[tokio::test]
async fn file_reopen_reconciles_unfinished_without_overwriting_success() {
    let path =
        std::env::temp_dir().join(format!("kanto-git-journal-{}.sqlite", uuid::Uuid::new_v4()));
    let url = format!("sqlite://{}", path.display());
    let db = Database::connect(&url).await.unwrap();
    super::super::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    let success = request("captured-request-success");
    let unfinished = request("captured-request-unfinished");
    admit(&db, "owner", &success, "success").await.unwrap();
    settle(
        &db,
        "owner",
        &success,
        &GitOperationState::Succeeded,
        "effect completed before snapshot failed",
    )
    .await
    .unwrap();
    admit(&db, "owner", &unfinished, "unfinished")
        .await
        .unwrap();
    db.pool().close().await;
    drop(db);
    let db = Database::connect(&url).await.unwrap();
    super::super::migrations::canonical::migrate(&db)
        .await
        .unwrap();
    assert_eq!(
        get(&db, "owner", &success.scope, &success.request_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        GitOperationState::Succeeded
    );
    assert_eq!(
        get(&db, "owner", &unfinished.scope, &unfinished.request_id)
            .await
            .unwrap()
            .unwrap()
            .state,
        GitOperationState::Unknown
    );
    assert!(matches!(
        admit(&db, "owner", &unfinished, "never replay")
            .await
            .unwrap(),
        Admission::Existing(_)
    ));
    db.pool().close().await;
    drop(db);
    std::fs::remove_file(path).unwrap();
}
#[tokio::test]
async fn pagination_uses_stable_full_identity_and_never_omits_the_boundary_row() {
    let db = database().await;
    let scope = request("captured-request-0000").scope;
    for n in 0..5 {
        admit(
            &db,
            "owner",
            &request(&format!("captured-request-{n:04}")),
            "same display label",
        )
        .await
        .unwrap();
    }
    let (a, cursor) = list(&db, "owner", &scope, None, 2).await.unwrap();
    admit(
        &db,
        "owner",
        &request("captured-request-newest"),
        "same display label",
    )
    .await
    .unwrap();
    let (b, cursor) = list(&db, "owner", &scope, cursor, 2).await.unwrap();
    let (c, cursor) = list(&db, "owner", &scope, cursor, 2).await.unwrap();
    assert_eq!((a.len(), b.len(), c.len(), cursor), (2, 2, 1, None));
    let ids =
        |page: Vec<GitOperationRecord>| page.into_iter().map(|r| r.request_id).collect::<Vec<_>>();
    assert_eq!(ids(a), ["captured-request-0004", "captured-request-0003"]);
    assert_eq!(ids(b), ["captured-request-0002", "captured-request-0001"]);
    assert_eq!(ids(c), ["captured-request-0000"]);
    assert!(list(&db, "owner", &scope, Some(0), 20).await.is_err());
}
#[tokio::test]
async fn migration_collision_and_failed_insert_never_manufacture_admission() {
    let db = database().await;
    let request = request("captured-request-0001");
    sqlx::query("update canonical_schema_migrations set name='another_owner' where version=26")
        .execute(db.pool())
        .await
        .unwrap();
    assert!(super::super::migrations::git_operations::migrate(&db)
        .await
        .is_err());
    sqlx::query("create trigger refuse_git_admission before insert on git_operation_journal begin select raise(abort,'fixture admission failure'); end").execute(db.pool()).await.unwrap();
    assert!(admit(&db, "owner", &request, "must not start effect")
        .await
        .is_err());
    assert!(get(&db, "owner", &request.scope, &request.request_id)
        .await
        .unwrap()
        .is_none());
}
