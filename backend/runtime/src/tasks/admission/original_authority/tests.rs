//! Actual task preparation/admission under the original sealed caller; fixture SQL
//! is revocation/fault injection only, not accepted authority.
use crate::runs::admission::original_authority::tests::{fixture, task};
use crate::{
    runs::{admission, service},
    storage::db::queries,
};
use std::sync::atomic::Ordering;

#[tokio::test]
async fn task_new_work_rejects_original_owner_aba_and_none_without_partial_acceptance() {
    let f = fixture().await;
    f.positive().await;
    let input = task("task-before-aba");
    let context = f.context();
    let accepted = admission::admit_task(&context, f.caller.principal(), &input)
        .await
        .unwrap();
    let original = crate::tasks::inspect(
        &f.resources.store.database,
        f.caller.principal(),
        accepted.task_id,
    )
    .await
    .unwrap();
    let hash = crate::tasks::intent_hash(&input).unwrap();
    let mut new = input.clone();
    new.operation_id = "task-after-aba".into();
    let new_hash = crate::tasks::intent_hash(&new).unwrap();
    let prepared = admission::prepare_agent_chat(
        context.database,
        &context.data_dir,
        &context.credential_store,
        &context.credentials,
        &context.handles,
        f.caller.principal(),
        new.request.clone(),
        admission::AdmissionScope::Independent,
    )
    .await
    .unwrap();
    queries::credentials::named::http_identity::fixture_admin_enabled(
        context.database,
        "owner",
        false,
    )
    .await;
    queries::credentials::named::http_identity::fixture_admin_enabled(
        context.database,
        "owner",
        true,
    )
    .await;
    assert!(crate::tasks::admit(
        &context,
        f.caller.principal(),
        &new,
        &new_hash,
        prepared.request.clone()
    )
    .await
    .is_err());
    assert!(
        crate::tasks::admit(
            &f.resources.run_context(),
            f.caller.principal(),
            &new,
            &new_hash,
            prepared.request
        )
        .await
        .is_err(),
        "None is not trusted internal authority"
    );
    assert!(
        queries::tasks::find_submission(context.database, "owner", &new.operation_id)
            .await
            .unwrap()
            .is_none()
    );
    let fresh = f.fresh().await;
    let observer = f
        .resources
        .run_context()
        .with_authenticated_admission(fresh.clone());
    assert_eq!(
        admission::admit_task(&observer, fresh.principal(), &input)
            .await
            .unwrap(),
        accepted
    );
    assert_eq!(
        queries::tasks::find_submission(
            context.database,
            fresh.principal().user_id(),
            &input.operation_id,
        )
        .await
        .unwrap(),
        Some((accepted.task_id, hash))
    );
    let observed = crate::tasks::inspect(context.database, fresh.principal(), accepted.task_id)
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(observed).unwrap(),
        serde_json::to_value(original).unwrap(),
        "observation cannot regrant/debit/rearm"
    );
    assert!(
        service::require_current_authority(context.database, &accepted.run_id)
            .await
            .is_err()
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}

#[tokio::test]
async fn original_task_caller_revoked_while_writer_waits_cannot_borrow_new_login_or_commit_rows() {
    let f = fixture().await;
    f.positive().await;
    let database = f.resources.store.database.clone();
    let input = task("task-writer-original");
    let prepared = {
        let context = f.context();
        admission::prepare_agent_chat(
            &database,
            &context.data_dir,
            &context.credential_store,
            &context.credentials,
            &context.handles,
            f.caller.principal(),
            input.request.clone(),
            admission::AdmissionScope::Independent,
        )
        .await
        .unwrap()
        .request
    };
    let path = f.resources.store.sqlite_file().unwrap();
    let url = format!("sqlite://{}", path.display());
    let bound = std::time::Duration::from_secs(10);
    let (waiting_db, waiting) = crate::storage::db::test_support::writer_waiter(
        &url,
        sqlx::sqlite::SqliteJournalMode::Wal,
        bound,
    )
    .await;
    let mut resources = f.resources.clone();
    resources.store.database = waiting_db;
    let original = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        f.token.clone(),
    )
    .await
    .unwrap();
    let before = f.resources.store.list_chats().await.unwrap();
    let mut writer = database.write_transaction().await.unwrap();
    let requested = input.clone();
    let blocked = tokio::spawn(async move {
        let context = resources
            .run_context()
            .with_authenticated_admission(original.clone());
        let hash = crate::tasks::intent_hash(&requested).unwrap();
        crate::tasks::admit(&context, original.principal(), &requested, &hash, prepared).await
    });
    tokio::time::timeout(bound, waiting)
        .await
        .expect("task admission did not reach SQLite's writer wait")
        .unwrap();
    queries::runs::original_authority::fixture_revoke_session_in(&mut writer, &f.token).await;
    writer.commit().await.unwrap();
    f.fresh().await.verify().await.unwrap();
    let error = tokio::time::timeout(bound, blocked)
        .await
        .unwrap()
        .unwrap()
        .unwrap_err();
    assert_eq!(
        error.to_string(),
        "Task caller changed while waiting to save."
    );
    assert!(
        matches!(
            error.downcast_ref::<crate::identity::caller::CallerRevoked>(),
            Some(_)
        ),
        "expected the in-transaction session lookup to refuse: {error:#}"
    );
    assert_eq!(
        f.resources.store.list_chats().await.unwrap(),
        before,
        "all task/chat/message/run/budget/capture writes roll back"
    );
    assert!(
        queries::tasks::find_submission(&database, "owner", &input.operation_id)
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}
