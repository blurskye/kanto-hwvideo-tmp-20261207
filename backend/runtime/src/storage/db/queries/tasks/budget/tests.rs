use super::*;
use crate::storage::db::{
    queries::runs,
    test_support::{self, Fixture},
};
async fn chat_fixture() -> Fixture {
    let fixture = Fixture::sqlite().await;
    test_support::seed_user(&fixture.database, "owner").await;
    runs::submissions::fixture::insert_agent_run(
        &fixture.database,
        "chat-root",
        1,
        r#"{"execution_principal":"owner"}"#,
    )
    .await
    .unwrap();
    let mut tx = fixture.database.write_transaction().await.unwrap();
    accept_chat_budget(
        &mut tx,
        "owner",
        "chat-root",
        &AcceptedChatBudget {
            model_attempts: 1,
            tool_calls: 1,
            deadline: crate::storage::unix_timestamp().unwrap() as i64 + 90,
        },
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    fixture
}
#[tokio::test]
async fn session_admission_checks_the_shared_ledger_inside_the_writer() {
    let fixture = chat_fixture().await;
    runs::submissions::fixture::insert_agent_run(
        &fixture.database,
        "unlimited",
        1,
        r#"{"execution_principal":"owner"}"#,
    )
    .await
    .unwrap();
    let mut tx = fixture.database.write_transaction().await.unwrap();
    assert!(require_session_budget_in(&mut tx, "chat-root")
        .await
        .is_err());
    accept_chat_budget(
        &mut tx,
        "owner",
        "unlimited",
        &AcceptedChatBudget {
            model_attempts: u32::MAX,
            tool_calls: 1,
            deadline: i64::MAX,
        },
    )
    .await
    .unwrap();
    require_session_budget_in(&mut tx, "unlimited")
        .await
        .unwrap();
    tx.rollback().await.unwrap();
    assert!(require_session_budget(&fixture.database, "chat-root")
        .await
        .is_err());
}

#[tokio::test]
async fn runtime_store_identity_requires_the_same_opaque_database_owner() {
    let first = Fixture::sqlite().await;
    let second = Fixture::sqlite().await;
    assert!(same_database(&first.database, &first.database.clone()));
    assert!(!same_database(&first.database, &second.database));
    let reopened = Database::from_sqlite_pool(first.database.sqlite_pool().unwrap().clone());
    assert!(
        !same_database(&first.database, &reopened),
        "same physical pool/schema is not captured runtime identity"
    );
    drop(reopened);
}
#[tokio::test]
async fn chat_limits_are_immutable_and_rollback_has_no_accepted_budget() {
    let fixture = chat_fixture().await;
    let mut tx = fixture.database.write_transaction().await.unwrap();
    assert!(accept_chat_budget(
        &mut tx,
        "owner",
        "chat-root",
        &AcceptedChatBudget {
            model_attempts: 999,
            tool_calls: 999,
            deadline: i64::MAX
        }
    )
    .await
    .is_err());
    tx.rollback().await.unwrap();
    let limits:(i64,i64)=sqlx::query_as("select model_limit,tool_limit from accepted_settings_chat_effect_budgets where run_id='chat-root'").fetch_one(fixture.database.pool()).await.unwrap();
    assert_eq!(limits, (1, 1));
    runs::submissions::fixture::insert_agent_run(
        &fixture.database,
        "rolled-back",
        1,
        r#"{"execution_principal":"owner"}"#,
    )
    .await
    .unwrap();
    let mut tx = fixture.database.write_transaction().await.unwrap();
    accept_chat_budget(
        &mut tx,
        "owner",
        "rolled-back",
        &AcceptedChatBudget {
            model_attempts: 2,
            tool_calls: 2,
            deadline: 9999999999,
        },
    )
    .await
    .unwrap();
    tx.rollback().await.unwrap();
    let count: i64 = sqlx::query_scalar(
        "select count(*) from accepted_settings_chat_effect_budgets where run_id='rolled-back'",
    )
    .fetch_one(fixture.database.pool())
    .await
    .unwrap();
    assert_eq!(count, 0);
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_chat_children_model_tools_and_hooks_share_one_counter_owner() {
    let fixture = chat_fixture().await;
    runs::submissions::fixture::insert_agent_run_with_parent(
        &fixture.database,
        "chat-child",
        1,
        "{}",
        Some("chat-root"),
        "chat-root",
        1,
    )
    .await
    .unwrap();
    for run in ["chat-root", "chat-child"] {
        crate::runs::lifecycle::mark_running(&fixture.database, run)
            .await
            .unwrap();
    }
    let (ordinary, hook) = tokio::join!(
        reserve_shared_effect(&fixture.database, "chat-root", false, false),
        reserve(
            &fixture.database,
            "chat-child",
            1,
            false,
            crate::storage::unix_timestamp().unwrap() as i64
        )
    );
    assert_ne!(ordinary.unwrap().unwrap(), hook.unwrap());
    assert_eq!(
        reserve_shared_effect(&fixture.database, "chat-child", true, false)
            .await
            .unwrap(),
        Some(true)
    );
    assert_eq!(
        reserve_shared_effect(&fixture.database, "chat-root", true, false)
            .await
            .unwrap(),
        Some(false)
    );
    let used:(i64,i64)=sqlx::query_as("select model_used,tool_used from accepted_settings_chat_effect_budgets where run_id='chat-root'").fetch_one(fixture.database.pool()).await.unwrap();
    assert_eq!(used, (1, 1));
    crate::runs::cancellation::request_cancellation(&fixture.database, "chat-root")
        .await
        .unwrap();
    assert!(!still_eligible(&fixture.database, "chat-child", true, 1)
        .await
        .unwrap());
}
#[tokio::test]
async fn connector_hook_and_native_reservations_debit_original_connector_counter_without_minting_principal(
) {
    use crate::storage::db::queries::{
        connectors::delegation::tests as delegated,
        runs::{chat_admission as chats, connector_admission as accepted},
    };
    let database = delegated::fixture().await;
    crate::storage::db::migrations::runs::migrate_agent_runs(&database)
        .await
        .unwrap();
    delegated::grant(&database).await;
    let event = delegated::event(&database, "budget-event").await;
    let mut tx = database.write_transaction().await.unwrap();
    let (authority, _, _) = crate::policy::connector_delegation::capture(&mut tx, &event)
        .await
        .unwrap();
    let chat = chats::insert_chat(&mut tx, "external", Some(1))
        .await
        .unwrap();
    assert!(chats::bind_chat_bot(&mut tx, chat, "bot", "owner")
        .await
        .unwrap());
    chats::insert_run(&mut tx, "connector-run", chat, "{}")
        .await
        .unwrap();
    accepted::record_acceptance(
        &mut tx,
        &authority,
        "hash",
        "connector-run",
        chat,
        crate::storage::unix_timestamp().unwrap() as i64 + 90,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    sqlx::query("update agent_runs set lifecycle_status='running' where id='connector-run'")
        .execute(database.pool())
        .await
        .unwrap();
    assert_eq!(
        reserve_shared_effect(&database, "connector-run", false, false)
            .await
            .unwrap(),
        Some(true)
    );
    assert!(reserve(
        &database,
        "connector-run",
        1,
        false,
        crate::storage::unix_timestamp().unwrap() as i64
    )
    .await
    .unwrap());
    assert_eq!(
        reserve_shared_effect(&database, "connector-run", false, false)
            .await
            .unwrap(),
        Some(false)
    );
    let used: i64 = sqlx::query_scalar(
        "select tool_used from connector_work_admissions where run_id='connector-run'",
    )
    .fetch_one(database.pool())
    .await
    .unwrap();
    assert_eq!(used, 2);
    // Counter success is not delegated hook support or sender authority.
    accepted::tests::cancel(&database, "connector-run").await;
    assert!(!still_eligible(&database, "connector-run", true, 1)
        .await
        .unwrap());
}

#[tokio::test]
async fn root_and_worker_hooks_share_atomic_accepted_tool_budget_under_contention() {
    let fixture = Fixture::sqlite().await;
    test_support::seed_user(&fixture.database, "owner").await;
    runs::submissions::fixture::insert_agent_run(&fixture.database, "root", 1, "{}")
        .await
        .unwrap();
    runs::submissions::fixture::insert_agent_run_with_parent(
        &fixture.database,
        "child",
        1,
        "{}",
        Some("root"),
        "root",
        1,
    )
    .await
    .unwrap();
    crate::runs::lifecycle::mark_running(&fixture.database, "root")
        .await
        .unwrap();
    crate::runs::lifecycle::mark_running(&fixture.database, "child")
        .await
        .unwrap();
    crate::storage::db::queries::hooks::tests::attach_work_budget(&fixture.database, "root", 1)
        .await;
    let (root, child) = tokio::join!(
        reserve(&fixture.database, "root", 30, false, 1),
        reserve(&fixture.database, "child", 30, false, 1)
    );
    assert_ne!(root.unwrap(), child.unwrap());
    assert_eq!(
        crate::storage::db::queries::hooks::tests::used_budget(&fixture.database).await,
        1
    );
    assert!(!reserve(&fixture.database, "root", 1, false, 1)
        .await
        .unwrap());
}
#[tokio::test]
async fn no_task_expired_deadline_cancelled_root_and_revoked_principal_never_mint_budget() {
    let fixture = Fixture::sqlite().await;
    test_support::seed_user(&fixture.database, "owner").await;
    runs::submissions::fixture::insert_agent_run(&fixture.database, "root", 1, "{}")
        .await
        .unwrap();
    crate::runs::lifecycle::mark_running(&fixture.database, "root")
        .await
        .unwrap();
    assert!(!reserve(&fixture.database, "root", 30, false, 1)
        .await
        .unwrap());
    crate::storage::db::queries::hooks::tests::attach_work_budget(&fixture.database, "root", 10)
        .await;
    assert!(!reserve(&fixture.database, "root", 30, false, 4102444790)
        .await
        .unwrap());
    assert_eq!(
        crate::storage::db::queries::hooks::tests::used_budget(&fixture.database).await,
        0
    );
    test_support::execute(
        &fixture.database,
        "update users set enabled=false where id='owner'",
    )
    .await
    .unwrap();
    assert!(!reserve(&fixture.database, "root", 1, false, 1)
        .await
        .unwrap());
    test_support::execute(
        &fixture.database,
        "update users set enabled=true where id='owner'",
    )
    .await
    .unwrap();
    crate::runs::cancellation::request_cancellation(&fixture.database, "root")
        .await
        .unwrap();
    assert!(!reserve(&fixture.database, "root", 1, true, 1)
        .await
        .unwrap());
    assert!(!still_eligible(&fixture.database, "root", true, 1)
        .await
        .unwrap());
    assert_eq!(
        crate::storage::db::queries::hooks::tests::used_budget(&fixture.database).await,
        0
    );
}
