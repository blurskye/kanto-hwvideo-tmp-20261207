//! Same-writer budget/composer regressions. Existing opaque query/test-support owners
//! supply fixtures; no SQL, driver or external effect.
use super::*;
use crate::storage::db::queries::{conversations::drafts, runs::children, tasks as budgets};
use kanto_contracts::conversations::drafts::ComposerDraft;

struct Owned(crate::storage::db::test_support::Fixture);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}
async fn fixture() -> (
    Owned,
    crate::resources::RuntimeResources,
    crate::identity::caller::AuthenticatedCaller,
) {
    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    let resources = crate::resources::RuntimeResources::from_store(
        crate::storage::installed::DurableStore::from_test_database(
            fixture.database.clone(),
            fixture.root.clone(),
        ),
        &fixture.root,
    )
    .unwrap();
    let caller = original_fixture::caller(&resources, "owner").await;
    (Owned(fixture), resources, caller)
}
fn prepared(text: &str) -> PreparedChat {
    let mut request =
        AdmittedRunRequest::from_intent(intent(Some("fixture"), Some("fixture"), Some("fixture")));
    request.execution_principal = Some("owner".into());
    request.prompt = text.into();
    request.instructions = Some("Exact disposable rules\r\n雪\n".into());
    request.configuration = Some(Box::new(Default::default()));
    request.catalog_revision = Some(1);
    PreparedChat {
        request,
        project_record: None,
        bot_members: None,
        unbound_scratch: None,
    }
}
async fn submitted(database: &Database, text: &str) -> ComposerDraft {
    let mut tx = database.write_transaction().await.unwrap();
    let empty = drafts::authorized_snapshot(&mut tx, "owner", 0)
        .await
        .unwrap()
        .unwrap();
    drafts::replace(&mut tx, "owner", &empty, text)
        .await
        .unwrap();
    let saved = drafts::authorized_snapshot(&mut tx, "owner", 0)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    saved
}
async fn counts(database: &Database) -> (i64, i64, i64, i64) {
    crate::storage::db::queries::runs::connector_admission::tests::canonical_counts(database).await
}

#[tokio::test]
async fn missing_or_invalid_actual_chat_policy_rolls_back_every_fact_and_preserves_composer_bytes()
{
    let (_owned, resources, caller) = fixture().await;
    let text = " \t\r\n日本 e\u{301} 👩‍💻\n\n";
    let draft = submitted(&resources.store.database, text).await;
    let owner = caller.principal();
    let before = counts(&resources.store.database).await;
    let installed = resources.run_context();
    // Exercise a genuinely uninstalled resolver using the same runtime owner;
    // the production resource factory now installs the saved-policy resolver.
    let context = RunContext::new(
        &resources.store.database,
        &resources.data_dir,
        &resources.credential_store,
        &resources.credentials,
        resources.handles.clone(),
    )
    .with_hook_dependencies(installed.hook_dependencies())
    .with_authenticated_admission(caller.clone());
    let error =
        persist_chat_admission_with_draft(&context, owner, prepared(text), Some(draft.clone()))
            .await
            .err()
            .unwrap();
    assert!(error
        .to_string()
        .contains("chat budget policy is not installed"));
    assert_eq!(counts(&resources.store.database).await, before);
    let invalid: ChatBudgetPolicy = Arc::new(|_, _| {
        Box::pin(async {
            Ok(ChatBudgetLimits {
                model_attempts: 0,
                tool_calls: 99,
                elapsed_seconds: 60,
            })
        })
    });
    let context = original_fixture::context(&resources, &caller).with_chat_budget_policy(invalid);
    assert!(persist_chat_admission_with_draft(
        &context,
        owner,
        prepared(text),
        Some(draft.clone())
    )
    .await
    .is_err());
    assert_eq!(counts(&resources.store.database).await, before);
    let mut tx = resources.store.database.transaction().await.unwrap();
    let retained = drafts::authorized_snapshot(&mut tx, "owner", 0)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retained, draft);
    assert_eq!(retained.text.as_bytes(), text.as_bytes());
    tx.rollback().await.unwrap();
}

#[tokio::test]
async fn chat_budget_and_exact_composer_consumption_commit_together_without_recovery_policy_grants()
{
    let (_owned, resources, caller) = fixture().await;
    let database = &resources.store.database;
    let text = "保持\r\n👩‍💻 e\u{301}\n\n";
    let draft = submitted(database, text).await;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let policy: ChatBudgetPolicy = Arc::new(move |tx, scope| {
        let observed = observed.clone();
        Box::pin(async move {
            assert_eq!(scope.principal_id, "owner");
            assert!(scope.chat_id > 0);
            assert!(chat_admission::principal_enabled(tx, &scope.principal_id).await?);
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(ChatBudgetLimits {
                model_attempts: 3,
                tool_calls: 2,
                elapsed_seconds: 60,
            })
        })
    });
    let context = original_fixture::context(&resources, &caller).with_chat_budget_policy(policy);
    let accepted = persist_chat_admission_with_draft(
        &context,
        caller.principal(),
        prepared(text),
        Some(draft),
    )
    .await
    .unwrap();
    let (_, stored, _, _, _) = crate::runs::service::load_execution(database, &accepted.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.prompt.as_bytes(), text.as_bytes());
    assert!(stored
        .memory_settings
        .as_ref()
        .is_none_or(|s| !s.settings.layers.agent));
    let mut tx = database.write_transaction().await.unwrap();
    let error = budgets::accept_chat_budget(
        &mut tx,
        "owner",
        &accepted.run_id,
        &budgets::AcceptedChatBudget {
            model_attempts: 999,
            tool_calls: 999,
            deadline: i64::MAX,
        },
    )
    .await
    .unwrap_err();
    assert!(error.to_string().contains("never raise limits on retry"));
    tx.rollback().await.unwrap();
    let mut tx = database.transaction().await.unwrap();
    let consumed = drafts::authorized_snapshot(&mut tx, "owner", 0)
        .await
        .unwrap()
        .unwrap();
    assert!(consumed.text.is_empty());
    tx.rollback().await.unwrap();
    assert!(
        crate::runs::lifecycle::mark_running(database, &accepted.run_id)
            .await
            .unwrap()
    );
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    assert!(
        budgets::budget_eligible(database, &accepted.run_id, false, now)
            .await
            .unwrap()
    );
    assert!(
        !budgets::budget_eligible(database, &accepted.run_id, false, now + 61)
            .await
            .unwrap()
    );
    // Both owners see the original model budget; no paid model is dispatched.
    for _ in 0..3 {
        crate::tasks::limits::reserve_model(database, &accepted.run_id)
            .await
            .unwrap();
    }
    assert!(
        crate::tasks::limits::reserve_model(database, &accepted.run_id)
            .await
            .is_err()
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    // Recovery of the SAME accepted cancellation cannot ask today's policy for
    // new limits, even with the current saved-policy resolver installed.
    coordinator::ensure_run_started(&context, &accepted.run_id)
        .await
        .unwrap();
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(
        !budgets::budget_eligible(database, &accepted.run_id, false, now)
            .await
            .unwrap()
    );
}

#[tokio::test]
async fn accepted_root_child_and_hook_share_the_same_atomic_tool_counters_before_effects() {
    let (_owned, resources, caller) = fixture().await;
    let database = &resources.store.database;
    let context =
        original_fixture::context(&resources, &caller).with_chat_budget_policy(Arc::new(|_, _| {
            Box::pin(async {
                Ok(ChatBudgetLimits {
                    model_attempts: 1,
                    tool_calls: 1,
                    elapsed_seconds: 60,
                })
            })
        }));
    let accepted = persist_chat_admission_with_draft(
        &context,
        caller.principal(),
        prepared("bounded root"),
        None,
    )
    .await
    .unwrap();
    assert!(
        crate::runs::lifecycle::mark_running(database, &accepted.run_id)
            .await
            .unwrap()
    );
    let (_, root, _, _, _) = crate::runs::service::load_execution(database, &accepted.run_id)
        .await
        .unwrap()
        .unwrap();
    // Query-owned lineage fixture only: no worker persona/provider/effect is
    // fabricated. Real child admission/role tests remain separately intact.
    let mut child = root.clone();
    child.agent_id = Some("independent-worker".into());
    child.instructions = Some("Worker-only instructions".into());
    let mut tx = database.write_transaction().await.unwrap();
    let chat = chat_admission::insert_chat(&mut tx, "worker", None)
        .await
        .unwrap();
    child.chat_id = chat;
    children::insert_child_run(
        &mut tx,
        "budget-child",
        chat,
        &child.encode_snapshot().unwrap(),
        &accepted.run_id,
        &accepted.run_id,
        1,
    )
    .await
    .unwrap();
    // The budget-only lineage probe inherits the ACTUALLY accepted root proof;
    // a public root ID or equal Principal is not a child effect grant.
    crate::storage::db::queries::runs::original_authority::inherit_child_if_present_in(
        &mut tx,
        "budget-child",
        &child,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    assert!(
        crate::runs::lifecycle::mark_running(database, "budget-child")
            .await
            .unwrap()
    );
    let now = crate::storage::unix_timestamp().unwrap() as i64;
    let (tool, hook) = tokio::join!(
        crate::tasks::limits::reserve_tool(database, "budget-child"),
        budgets::reserve_budget(database, &accepted.run_id, 1, false, now)
    );
    assert_eq!(usize::from(tool.is_ok()) + usize::from(hook.unwrap()), 1);
    assert!(
        crate::tasks::limits::reserve_tool(database, &accepted.run_id)
            .await
            .is_err()
    );
    assert!(
        !budgets::reserve_budget(database, "budget-child", 1, false, now)
            .await
            .unwrap(),
        "exhaustion/cancellation cannot refund or raise root counters"
    );
}

#[tokio::test]
async fn post_budget_composer_scope_failure_rolls_back_and_preserves_the_submitted_draft() {
    let (_owned, resources, caller) = fixture().await;
    let database = &resources.store.database;
    let draft = submitted(database, "雪\r\n\n").await;
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let observed = calls.clone();
    let context = original_fixture::context(&resources, &caller).with_chat_budget_policy(Arc::new(
        move |_, _| {
            observed.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Box::pin(async {
                Ok(ChatBudgetLimits {
                    model_attempts: 3,
                    tool_calls: 2,
                    elapsed_seconds: 60,
                })
            })
        },
    ));
    let before = counts(database).await;
    let mut unauthorized = draft.clone();
    unauthorized.chat_id = i64::MAX;
    let error = persist_chat_admission_with_draft(
        &context,
        caller.principal(),
        prepared(&draft.text),
        Some(unauthorized),
    )
    .await
    .err()
    .unwrap();
    assert!(error
        .to_string()
        .contains("Submitted composer scope is unavailable"));
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        1,
        "failure occurs after actual budget capture"
    );
    assert_eq!(counts(database).await, before);
    let mut tx = database.transaction().await.unwrap();
    assert_eq!(
        drafts::authorized_snapshot(&mut tx, "owner", 0)
            .await
            .unwrap()
            .unwrap(),
        draft
    );
    tx.rollback().await.unwrap();
}
