//! Original-admission regressions. No SQL/driver, provider request, alternate executor
//! or artificial effect-success callback.
//! Acceptance fixtures enter the real SAME writer with privately prepared intent;
//! duplicate/status calls exercise the actual new public runtime boundary.
use super::super::submissions::{self, SubmissionCapture};
use super::*;
use crate::storage::db::queries::{conversations::drafts, runs::submissions::tests as statements};
use kanto_contracts::conversations::drafts::ComposerDraft;
use kanto_contracts::runs::submissions::{
    ComposerDraftDisposition, ComposerStartup, ComposerSubmissionConflict,
    ComposerSubmissionReference, ComposerSubmissionStatus, ComposerSubmissionUnconfirmed,
    SubmitComposerRun,
};
use std::sync::atomic::{AtomicUsize, Ordering};
const RUNTIME: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_RUNTIME: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

struct Owned(crate::storage::db::test_support::Fixture);
impl Drop for Owned {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}
struct AuthenticatedResources {
    resources: crate::resources::RuntimeResources,
    caller: crate::identity::caller::AuthenticatedCaller,
}
impl std::ops::Deref for AuthenticatedResources {
    type Target = crate::resources::RuntimeResources;
    fn deref(&self) -> &Self::Target {
        &self.resources
    }
}
impl AuthenticatedResources {
    fn run_context(&self) -> RunContext<'_> {
        original_fixture::context(&self.resources, &self.caller)
    }
}
async fn fixture() -> (Owned, AuthenticatedResources) {
    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    crate::storage::db::test_support::seed_user(&fixture.database, "owner").await;
    statements::install(&fixture.database).await;
    let resources = crate::resources::RuntimeResources::from_store(
        crate::storage::installed::DurableStore::from_test_database(
            fixture.database.clone(),
            fixture.root.clone(),
        ),
        &fixture.root,
    )
    .unwrap();
    let caller = original_fixture::caller(&resources, "owner").await;
    (Owned(fixture), AuthenticatedResources { resources, caller })
}
fn submitted(text: &str, draft: Option<ComposerDraft>) -> SubmitComposerRun {
    let mut request = intent(Some("fixture"), Some("fixture"), Some("fixture"));
    request.prompt = text.into();
    SubmitComposerRun {
        reference: ComposerSubmissionReference {
            runtime_id: RUNTIME.into(),
            nonce: "original-submission-106".into(),
        },
        intent: request,
        composer_draft: draft,
    }
}
fn prepared(submitted: &SubmitComposerRun, principal: &str) -> PreparedChat {
    let mut request = AdmittedRunRequest::from_intent(submitted.intent.clone());
    request.execution_principal = Some(principal.into());
    // A bot run records its bot's engine at preparation, as the real preparer does.
    if submitted.intent.bot_id.is_some() {
        request.engine = Some(kanto_contracts::bots::EngineConfig::Host);
    }
    request.instructions = Some("Captured original rules\r\n雪\n".into());
    request.configuration = Some(Box::new(Default::default()));
    request.catalog_revision = Some(1);
    PreparedChat {
        request,
        project_record: None,
        bot_members: None,
        unbound_scratch: None,
    }
}
fn policy(calls: Arc<AtomicUsize>) -> ChatBudgetPolicy {
    Arc::new(move |tx, scope| {
        let calls = calls.clone();
        Box::pin(async move {
            assert!(chat_admission::principal_enabled(tx, &scope.principal_id).await?);
            calls.fetch_add(1, Ordering::SeqCst);
            // Explicit disposable consented policy only, NOT a production default.
            Ok(ChatBudgetLimits {
                model_attempts: 3,
                tool_calls: 2,
                elapsed_seconds: 60,
            })
        })
    })
}
async fn save_draft(database: &Database, text: &str) -> ComposerDraft {
    let mut tx = database.write_transaction().await.unwrap();
    let current = drafts::authorized_snapshot(&mut tx, "owner", 0)
        .await
        .unwrap()
        .unwrap();
    drafts::replace(&mut tx, "owner", &current, text)
        .await
        .unwrap();
    let saved = drafts::authorized_snapshot(&mut tx, "owner", 0)
        .await
        .unwrap()
        .unwrap();
    tx.commit().await.unwrap();
    saved
}
async fn read_draft(database: &Database) -> ComposerDraft {
    let mut tx = database.transaction().await.unwrap();
    let saved = drafts::authorized_snapshot(&mut tx, "owner", 0)
        .await
        .unwrap()
        .unwrap();
    tx.rollback().await.unwrap();
    saved
}

#[test]
fn exact_fingerprint_separates_unicode_crlf_lone_cr_cursor_and_every_original_intent_field() {
    let original = submitted(" \t雪 e\u{301} 👩‍💻│\r\n\n\r", None);
    let first = SubmissionCapture::capture(RUNTIME, &original)
        .unwrap()
        .fingerprint;
    assert_eq!(
        first,
        SubmissionCapture::capture(RUNTIME, &original.clone())
            .unwrap()
            .fingerprint
    );
    let mut variants = Vec::new();
    for text in [
        " \t雪 é 👩‍💻│\r\n\n\r",
        " \t雪 e\u{301} 👩‍💻│\n\n\r",
        " \t雪 e\u{301} 👩‍💻│\r\n\n\n",
        " \t雪 e\u{301} 👩‍💻\r\n\n\r",
        "雪 e\u{301} 👩‍💻│\r\n\n\r",
    ] {
        let mut changed = original.clone();
        changed.intent.prompt = text.into();
        variants.push(changed);
    }
    let mut changed = original.clone();
    changed.intent.chat_id = 1;
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.project_directory_id = Some("directory".into());
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.bot_id = Some("durable-bot".into());
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.agent_id = Some("distinct-agent".into());
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.access_scope = kanto_contracts::runs::access::AccessScope::ReadOnly;
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.mode = kanto_contracts::runs::AgentRunMode::Plan;
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.preferred_provider_id = Some("other-provider".into());
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.preferred_model_id = Some("other-model".into());
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.preferred_account_id = Some("other-account".into());
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.thinking_variant = Some(crate::providers::ThinkingVariant::Default);
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.speed_variant = Some(crate::providers::SpeedVariant::Default);
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.attachment_ids = vec!["one".into(), "two".into()];
    variants.push(changed.clone());
    changed.intent.attachment_ids.reverse();
    variants.push(changed);
    let mut changed = original.clone();
    changed.intent.preferred_provider_id = None;
    changed.intent.preferred_model_id = None;
    changed.intent.preferred_account_id = None;
    changed.intent.model_selection = Some(
        kanto_contracts::providers::pools::ModelSelection::PoolAlias {
            pool_id: "pool".into(),
            alias_id: "alias".into(),
            revision: 7,
        },
    );
    variants.push(changed.clone());
    changed.intent.model_selection = Some(
        kanto_contracts::providers::pools::ModelSelection::PoolAlias {
            pool_id: "pool".into(),
            alias_id: "alias".into(),
            revision: 8,
        },
    );
    variants.push(changed);
    for changed in variants {
        assert_ne!(
            first,
            SubmissionCapture::capture(RUNTIME, &changed)
                .unwrap()
                .fingerprint
        );
    }
}

#[test]
fn fingerprint_includes_original_plan_text_and_exact_submitted_revision_not_transformed_prompt() {
    let text = " \t/plan\r\n雪 e\u{301}│\r\n\n";
    let mut original = submitted(
        "雪 e\u{301}│\r\n\n",
        Some(ComposerDraft {
            chat_id: 0,
            revision: 7,
            text: text.into(),
        }),
    );
    original.intent.mode = kanto_contracts::runs::AgentRunMode::Plan;
    let fingerprint = SubmissionCapture::capture(RUNTIME, &original)
        .unwrap()
        .fingerprint;
    let mut changed = original.clone();
    changed.composer_draft.as_mut().unwrap().revision = 8;
    assert_ne!(
        fingerprint,
        SubmissionCapture::capture(RUNTIME, &changed)
            .unwrap()
            .fingerprint
    );
    let mut changed = original.clone();
    changed.composer_draft.as_mut().unwrap().text = "/plan\n雪 e\u{301}│\r\n\n".into();
    assert_eq!(original.intent.prompt, changed.intent.prompt);
    assert_ne!(
        fingerprint,
        SubmissionCapture::capture(RUNTIME, &changed)
            .unwrap()
            .fingerprint
    );
    let mut absent = original.clone();
    absent.composer_draft = None;
    assert_ne!(
        fingerprint,
        SubmissionCapture::capture(RUNTIME, &absent)
            .unwrap()
            .fingerprint
    );
    let mut mismatch = original.clone();
    mismatch.composer_draft.as_mut().unwrap().text.push('雪');
    assert!(SubmissionCapture::capture(RUNTIME, &mismatch).is_err());
}

#[tokio::test]
async fn original_live_session_proof_is_rechecked_in_the_acceptance_writer_and_status_snapshot() {
    let (_owned, resources) = fixture().await;
    let identity = resources.store.identity();
    let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
    let session = identity.issue_session("owner", now).await.unwrap();
    let principal = identity
        .authenticate(&session.token, now)
        .await
        .unwrap()
        .unwrap();
    let caller = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.resources.clone(),
        session.token.clone(),
    )
    .await
    .unwrap();
    let budgets = Arc::new(AtomicUsize::new(0));
    let context = resources
        .run_context()
        .with_chat_budget_policy(policy(budgets.clone()))
        .with_authenticated_admission(caller);
    let draft = save_draft(context.database, "Original 雪\r\n▎\n").await;
    let original = submitted(&draft.text, Some(draft.clone()));
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let persisted = submissions::persist_original(
        &context,
        &principal,
        prepared(&original, principal.user_id()),
        Some(draft),
        &capture,
    )
    .await
    .unwrap();
    let receipt = persisted.receipt.unwrap();
    assert_eq!(budgets.load(Ordering::SeqCst), 1);
    let before = statements::counts(context.database).await;
    identity.revoke_session(&session.token).await.unwrap();
    let newer = identity.issue_session("owner", now).await.unwrap();
    let current = identity
        .authenticate(&newer.token, now)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(current, principal);
    assert!(
        submissions::original_composer_submission_status(
            &context,
            &principal,
            RUNTIME,
            &original.reference
        )
        .await
        .is_err(),
        "a new equal-principal login cannot revive the original revoked session"
    );
    let mut another = original.clone();
    another.reference.nonce = "another-original-0001".into();
    let capture = SubmissionCapture::capture(RUNTIME, &another).unwrap();
    assert!(submissions::persist_original(
        &context,
        &principal,
        prepared(&another, principal.user_id()),
        None,
        &capture
    )
    .await
    .is_err());
    assert_eq!(statements::counts(context.database).await, before);
    assert_eq!(budgets.load(Ordering::SeqCst), 1);
    let fresh = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.resources.clone(),
        newer.token,
    )
    .await
    .unwrap();
    let read = resources.run_context().with_authenticated_admission(fresh);
    assert_eq!(
        submissions::original_composer_submission_status(
            &read,
            &current,
            RUNTIME,
            &original.reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::Accepted(receipt)
    );
    assert_eq!(statements::counts(context.database).await, before);
    assert_eq!(budgets.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn absent_status_is_read_only_not_observed_and_does_not_invent_historical_identity() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let draft = save_draft(database, "Unsent 雪\r\n\n").await;
    let original = submitted(&draft.text, Some(draft.clone()));
    let before = statements::counts(database).await;
    let status = submissions::original_composer_submission_status(
        &resources.run_context(),
        &owner(),
        RUNTIME,
        &original.reference,
    )
    .await
    .unwrap();
    assert_eq!(status, ComposerSubmissionStatus::NotObserved);
    assert_eq!(statements::counts(database).await, before);
    assert_eq!(read_draft(database).await, draft);
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
}

#[tokio::test]
async fn lost_original_ack_reconciles_exact_original_user_turn_and_consumption_in_one_acceptance() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let text = " \t日本 e\u{301} 👩‍💻│\r\n\n\r";
    let draft = save_draft(database, text).await;
    let original = submitted(text, Some(draft.clone()));
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let context = resources
        .run_context()
        .with_chat_budget_policy(policy(calls.clone()));
    let persisted = submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        original.composer_draft.clone(),
        &capture,
    )
    .await
    .unwrap();
    assert!(persisted.first_acceptance);
    let receipt = persisted.receipt.unwrap();
    // Lose the transport ACK: no retransmission or startup is performed here.
    let after_acceptance = statements::counts(database).await;
    let status = submissions::original_composer_submission_status(
        &context,
        &owner(),
        RUNTIME,
        &original.reference,
    )
    .await
    .unwrap();
    assert_eq!(status, ComposerSubmissionStatus::Accepted(receipt.clone()));
    assert_eq!(
        receipt.draft,
        ComposerDraftDisposition::Consumed {
            chat_id: 0,
            submitted_revision: draft.revision,
            resulting_revision: draft.revision + 1
        }
    );
    assert_eq!(
        statements::original_user_text(database, &receipt)
            .await
            .as_bytes(),
        text.as_bytes()
    );
    let consumed = read_draft(database).await;
    assert!(consumed.text.is_empty());
    assert_eq!(consumed.revision, draft.revision + 1);
    let (_, stored, _, _, _) = crate::runs::service::load_execution(database, &receipt.run.run_id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.prompt.as_bytes(), text.as_bytes());
    assert_eq!(
        stored.instructions.as_deref(),
        Some("Captured original rules\r\n雪\n\n\nSaved secrets are used by name. Never print, write or send their values.")
    );
    assert_eq!(stored.execution_principal(), Some("owner"));
    assert!(stored
        .memory_settings
        .as_ref()
        .is_none_or(|s| !s.settings.layers.agent));
    assert_eq!(after_acceptance.receipts, 1);
    assert_eq!(after_acceptance.runs, 1);
    assert_eq!(after_acceptance.users, 1);
    assert_eq!(after_acceptance.assistants, 0);
    assert_eq!(after_acceptance.budgets, 1);
    assert_eq!(statements::counts(database).await, after_acceptance);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn duplicate_public_submission_skips_unavailable_catalog_budget_and_start_and_keeps_new_draft(
) {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let draft = save_draft(database, "Original 雪\r\n").await;
    let original = submitted(&draft.text, Some(draft.clone()));
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let context = resources
        .run_context()
        .with_chat_budget_policy(policy(calls.clone()));
    let persisted = submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        original.composer_draft.clone(),
        &capture,
    )
    .await
    .unwrap();
    let receipt = persisted.receipt.unwrap();
    let newer = save_draft(database, "New IME e\u{301}│\r\n\n").await;
    let before = statements::counts(database).await;
    let facts = statements::execution_facts(database, &receipt.run.run_id).await;
    let uninstalled = RunContext::new(
        database,
        &resources.data_dir,
        &resources.credential_store,
        &resources.credentials,
        resources.handles.clone(),
    )
    .with_authenticated_admission(resources.caller.clone());
    // The original fixture pins have no catalog, and this context has no budget
    // resolver. Only reconciliation is allowed; preparation/start would fail.
    let duplicate =
        submissions::admit_original_composer_submission(&uninstalled, &owner(), RUNTIME, original)
            .await
            .unwrap();
    assert_eq!(duplicate.receipt, receipt);
    assert_eq!(
        duplicate.startup,
        ComposerStartup::NotAttemptedForObservedAcceptance
    );
    assert_eq!(read_draft(database).await, newer);
    assert_eq!(statements::counts(database).await, before);
    assert_eq!(
        statements::execution_facts(database, &receipt.run.run_id).await,
        facts
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
}

#[tokio::test]
async fn newer_draft_before_original_acceptance_is_retained_and_receipt_never_consumes_it_later() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let draft = save_draft(database, "Original\r\n雪").await;
    let original = submitted(&draft.text, Some(draft.clone()));
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let newer = save_draft(database, "Newer\r\n雪 e\u{301}│\r\n\n").await;
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let persisted = submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        original.composer_draft.clone(),
        &capture,
    )
    .await
    .unwrap();
    let receipt = persisted.receipt.unwrap();
    assert_eq!(
        receipt.draft,
        ComposerDraftDisposition::Retained {
            chat_id: 0,
            submitted_revision: draft.revision
        }
    );
    assert_eq!(read_draft(database).await, newer);
    let duplicate =
        submissions::admit_original_composer_submission(&context, &owner(), RUNTIME, original)
            .await
            .unwrap();
    assert_eq!(duplicate.receipt, receipt);
    assert_eq!(read_draft(database).await, newer);
}

#[tokio::test]
async fn same_nonce_different_exact_intent_is_typed_conflict_without_any_new_fact() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let original = submitted("e\u{301}│\r\n\n", None);
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        None,
        &capture,
    )
    .await
    .unwrap();
    let before = statements::counts(database).await;
    for text in ["é│\r\n\n", "e\u{301}│\n\n", "e\u{301}\r\n\n"] {
        let mut changed = original.clone();
        changed.intent.prompt = text.into();
        let error =
            submissions::admit_original_composer_submission(&context, &owner(), RUNTIME, changed)
                .await
                .err()
                .unwrap();
        assert!(error.downcast_ref::<ComposerSubmissionConflict>().is_some());
        assert!(!error.to_string().contains('│'));
        assert_eq!(statements::counts(database).await, before);
    }
    let mut changed = original;
    changed.intent.access_scope = kanto_contracts::runs::access::AccessScope::FullAccess;
    assert!(
        submissions::admit_original_composer_submission(&context, &owner(), RUNTIME, changed)
            .await
            .err()
            .unwrap()
            .downcast_ref::<ComposerSubmissionConflict>()
            .is_some()
    );
    assert_eq!(statements::counts(database).await, before);
}

#[tokio::test]
async fn receipt_failure_after_consumption_rolls_back_every_acceptance_and_keeps_original_bytes() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let draft = save_draft(database, "Rollback\r\n雪 e\u{301}│\r\n\n").await;
    let original = submitted(&draft.text, Some(draft.clone()));
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let context = resources
        .run_context()
        .with_chat_budget_policy(policy(calls.clone()));
    let before = statements::counts(database).await;
    statements::reject_receipts(database).await;
    let error = submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        original.composer_draft,
        &capture,
    )
    .await
    .err()
    .unwrap();
    assert!(error.to_string().contains("could not be persisted"));
    assert!(
        error
            .chain()
            .any(|cause| cause.downcast_ref::<sqlx::Error>().is_some()),
        "SQLx cause must survive safe operation context"
    );
    assert!(!error.to_string().contains("Private fixture failure"));
    assert!(!error.to_string().contains('雪'));
    assert_eq!(
        calls.load(Ordering::SeqCst),
        1,
        "receipt failure happens after actual policy/capture/draft CAS"
    );
    assert_eq!(statements::counts(database).await, before);
    assert_eq!(read_draft(database).await, draft);
    assert_eq!(
        submissions::original_composer_submission_status(
            &context,
            &owner(),
            RUNTIME,
            &capture.reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::NotObserved
    );
}

#[tokio::test]
async fn actual_commit_failure_is_unconfirmed_not_a_refusal_and_absence_does_not_replay() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let draft = save_draft(database, "Unconfirmed commit\r\n雪│\n").await;
    let original = submitted(&draft.text, Some(draft.clone()));
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let before = statements::counts(database).await;
    statements::refuse_commit(database).await;
    let error = submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        original.composer_draft,
        &capture,
    )
    .await
    .err()
    .unwrap();
    assert!(error
        .downcast_ref::<ComposerSubmissionUnconfirmed>()
        .is_some());
    assert!(error.to_string().contains("without resubmission"));
    // This fixture eventually proves rollback; the generic error/transport gap
    // cannot prove that, and status itself still says only NotObserved.
    assert_eq!(
        submissions::original_composer_submission_status(
            &context,
            &owner(),
            RUNTIME,
            &capture.reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::NotObserved
    );
    assert_eq!(statements::counts(database).await, before);
    assert_eq!(read_draft(database).await, draft);
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
}

#[tokio::test]
async fn duplicate_race_has_one_writer_receipt_user_turn_budget_and_first_start_permission() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let draft = save_draft(database, "Concurrent original\r\n雪").await;
    let original = submitted(&draft.text, Some(draft.clone()));
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let calls = Arc::new(AtomicUsize::new(0));
    let context = resources
        .run_context()
        .with_chat_budget_policy(policy(calls.clone()));
    let principal = owner();
    let (one, two) = tokio::join!(
        submissions::persist_original(
            &context,
            &principal,
            prepared(&original, "owner"),
            original.composer_draft.clone(),
            &capture
        ),
        submissions::persist_original(
            &context,
            &principal,
            prepared(&original, "owner"),
            original.composer_draft.clone(),
            &capture
        ),
    );
    let one = one.unwrap();
    let two = two.unwrap();
    assert_ne!(one.first_acceptance, two.first_acceptance);
    assert_eq!(one.receipt, two.receipt);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    let counts = statements::counts(database).await;
    assert_eq!(
        (
            counts.runs,
            counts.users,
            counts.assistants,
            counts.budgets,
            counts.receipts
        ),
        (1, 1, 0, 1, 1)
    );
    let observed = if one.first_acceptance { two } else { one };
    let receipt = submissions::finish_original(&context, observed)
        .await
        .unwrap();
    assert_eq!(
        receipt.startup,
        ComposerStartup::NotAttemptedForObservedAcceptance
    );
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
    assert_eq!(read_draft(database).await.revision, draft.revision + 1);
}

#[tokio::test]
async fn current_principal_role_and_enable_revocation_deny_both_read_and_duplicate_before_any_fact()
{
    for (role, enabled) in [("user", true), ("admin", false)] {
        // Each case begins with its own genuinely current original proof;
        // enable revocation must not pass merely because a prior role case
        // already invalidated this caller's captured epoch.
        let (_owned, resources) = fixture().await;
        let database = &resources.store.database;
        let owner = || resources.caller.principal().clone();
        let original = submitted("Private original\r\n雪", None);
        let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
        let context = resources
            .run_context()
            .with_chat_budget_policy(fixture_chat_budget_policy());
        submissions::persist_original(
            &context,
            &owner(),
            prepared(&original, "owner"),
            None,
            &capture,
        )
        .await
        .unwrap();
        let before = statements::counts(database).await;
        statements::change_principal(database, "owner", role, enabled).await;
        assert!(submissions::original_composer_submission_status(
            &context,
            &owner(),
            RUNTIME,
            &original.reference
        )
        .await
        .is_err());
        assert!(submissions::admit_original_composer_submission(
            &context,
            &owner(),
            RUNTIME,
            original.clone()
        )
        .await
        .is_err());
        assert_eq!(statements::counts(database).await, before);
    }
}

#[tokio::test]
async fn principals_cannot_infer_or_adopt_each_others_original_nonce_receipt() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    crate::storage::db::test_support::seed_user(database, "other").await;
    let other_caller = original_fixture::caller(&resources, "other").await;
    let other = other_caller.principal();
    let other_context = original_fixture::context(&resources, &other_caller)
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let original = submitted("First owner\r\n雪", None);
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let first = submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        None,
        &capture,
    )
    .await
    .unwrap()
    .receipt
    .unwrap();
    assert_eq!(
        submissions::original_composer_submission_status(
            &other_context,
            other,
            RUNTIME,
            &original.reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::NotObserved
    );
    let second = submissions::persist_original(
        &other_context,
        other,
        prepared(&original, "other"),
        None,
        &capture,
    )
    .await
    .unwrap()
    .receipt
    .unwrap();
    assert_ne!(first.run.run_id, second.run.run_id);
    assert_ne!(first.run.chat_id, second.run.chat_id);
    assert_eq!(
        submissions::original_composer_submission_status(
            &other_context,
            other,
            RUNTIME,
            &original.reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::Accepted(second)
    );
    assert_eq!(
        submissions::original_composer_submission_status(
            &context,
            &owner(),
            RUNTIME,
            &original.reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::Accepted(first)
    );
}

#[tokio::test]
async fn other_runtime_store_cannot_adopt_receipt_or_retarget_original_reference() {
    let (_owned, resources) = fixture().await;
    let (_other_owned, other_resources) = fixture().await;
    let owner = || resources.caller.principal().clone();
    let other_owner = other_resources.caller.principal();
    let original = submitted("Runtime A original\r\n雪", None);
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        None,
        &capture,
    )
    .await
    .unwrap();
    let other_context = other_resources.run_context();
    assert!(submissions::original_composer_submission_status(
        &other_context,
        other_owner,
        OTHER_RUNTIME,
        &original.reference
    )
    .await
    .is_err());
    assert!(submissions::admit_original_composer_submission(
        &other_context,
        other_owner,
        OTHER_RUNTIME,
        original.clone()
    )
    .await
    .is_err());
    let other_reference = ComposerSubmissionReference {
        runtime_id: OTHER_RUNTIME.into(),
        ..original.reference
    };
    assert_eq!(
        submissions::original_composer_submission_status(
            &other_context,
            other_owner,
            OTHER_RUNTIME,
            &other_reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::NotObserved
    );
    assert_eq!(
        statements::counts(&other_resources.store.database)
            .await
            .receipts,
        0
    );
    assert_eq!(other_resources.handles.lifecycle.outstanding(), 0);
}

#[tokio::test]
async fn accepted_receipt_does_not_readmit_restart_uncertain_running_work_or_debit_again() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let original = submitted("Accepted uncertain original\r\n雪", None);
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let receipt = submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        None,
        &capture,
    )
    .await
    .unwrap()
    .receipt
    .unwrap();
    assert!(
        crate::runs::lifecycle::mark_running(database, &receipt.run.run_id)
            .await
            .unwrap()
    );
    crate::tasks::limits::reserve_model(database, &receipt.run.run_id)
        .await
        .unwrap();
    let facts = statements::execution_facts(database, &receipt.run.run_id).await;
    let before = statements::counts(database).await;
    let duplicate = submissions::admit_original_composer_submission(
        &context,
        &owner(),
        RUNTIME,
        original.clone(),
    )
    .await
    .unwrap();
    assert_eq!(duplicate.receipt, receipt);
    assert_eq!(
        duplicate.startup,
        ComposerStartup::NotAttemptedForObservedAcceptance
    );
    assert_eq!(
        submissions::original_composer_submission_status(
            &context,
            &owner(),
            RUNTIME,
            &original.reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::Accepted(receipt.clone())
    );
    assert_eq!(
        statements::execution_facts(database, &receipt.run.run_id).await,
        facts
    );
    assert_eq!(facts.lifecycle, "running");
    assert_eq!(facts.model_used, 1);
    assert_eq!(statements::counts(database).await, before);
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
}

#[tokio::test]
async fn genuine_postcommit_start_failure_returns_accepted_metadata_and_duplicate_never_restarts() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let original = submitted("Accepted before failed start\r\n雪", None);
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let persisted = submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        None,
        &capture,
    )
    .await
    .unwrap();
    let receipt = persisted.receipt.clone().unwrap();
    // Real existing owner acquisition fails on this disposable non-directory;
    // no injected Ok/error guard, provider dispatch or alternative start owner.
    std::fs::write(
        resources.data_dir.join("run-owners"),
        b"Disposable protected obstruction",
    )
    .unwrap();
    let result = submissions::finish_original(&context, persisted)
        .await
        .unwrap();
    assert_eq!(result.receipt, receipt);
    assert_eq!(result.startup, ComposerStartup::BoundaryFailed);
    assert_eq!(
        submissions::original_composer_submission_status(
            &context,
            &owner(),
            RUNTIME,
            &original.reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::Accepted(receipt.clone())
    );
    let facts = statements::execution_facts(database, &receipt.run.run_id).await;
    let duplicate =
        submissions::admit_original_composer_submission(&context, &owner(), RUNTIME, original)
            .await
            .unwrap();
    assert_eq!(
        duplicate.startup,
        ComposerStartup::NotAttemptedForObservedAcceptance
    );
    assert_eq!(
        statements::execution_facts(database, &receipt.run.run_id).await,
        facts
    );
    assert_eq!(resources.handles.lifecycle.outstanding(), 0);
}

#[tokio::test]
async fn admission_cannot_restore_a_worktree_after_a_project_move() {
    use crate::storage::db::queries::{conversations, projects};

    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = resources.caller.principal();
    statements::seed_project_and_bot(database).await;
    let destination = projects::create_project(database, "Destination", None)
        .await
        .unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    let chat = chat_admission::insert_chat(&mut tx, "Chat", Some(106))
        .await
        .unwrap();
    chat_admission::save_runtime_selection(
        &mut tx, chat, "", "fixture", "fixture", "Default", None,
    )
    .await
    .unwrap();
    let worktree = ".kanto/worktrees/coding";
    chat_admission::save_worktree(&mut tx, chat, Some(worktree))
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let mut original = submitted("Continue in the saved worktree", None);
    original.intent.chat_id = chat;
    original.intent.project_directory_id = Some("original-directory".into());
    original.intent.worktree = Some(worktree.into());
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let mut prepared = prepared(&original, owner.user_id());
    prepared.project_record = Some(106);

    let mut tx = database.write_transaction().await.unwrap();
    assert_eq!(
        conversations::move_chat(&mut tx, chat, Some(destination), Some(106), owner.user_id(),)
            .await
            .unwrap(),
        conversations::MoveChat::Moved
    );
    tx.commit().await.unwrap();
    let before = statements::counts(database).await;
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let error = submissions::persist_original(&context, owner, prepared, None, &capture)
        .await
        .err()
        .expect("the stale worktree must be refused");
    assert!(error.to_string().contains("This chat's project changed"));
    assert_eq!(statements::counts(database).await, before);
    assert!(conversations::load_chat_runtime(database, chat)
        .await
        .unwrap()
        .unwrap()
        .worktree
        .is_none());
}

#[tokio::test]
async fn receipt_rechecks_actual_project_directory_and_durable_bot_owner_not_agent_profile() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    statements::seed_project_and_bot(database).await;
    let mut original = submitted("Scoped original\r\n雪", None);
    original.intent.project_directory_id = Some("original-directory".into());
    original.intent.bot_id = Some("original-bot".into());
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let mut prepared = prepared(&original, "owner");
    prepared.project_record = Some(106);
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let receipt = submissions::persist_original(&context, &owner(), prepared, None, &capture)
        .await
        .unwrap()
        .receipt
        .unwrap();
    assert_eq!(
        submissions::original_composer_submission_status(
            &context,
            &owner(),
            RUNTIME,
            &original.reference
        )
        .await
        .unwrap(),
        ComposerSubmissionStatus::Accepted(receipt)
    );
    statements::change_project_owner(database, "other").await;
    assert!(submissions::original_composer_submission_status(
        &context,
        &owner(),
        RUNTIME,
        &original.reference
    )
    .await
    .is_err());
    statements::change_project_owner(database, "owner").await;
    statements::change_directory_owner(database, "other").await;
    assert!(submissions::original_composer_submission_status(
        &context,
        &owner(),
        RUNTIME,
        &original.reference
    )
    .await
    .is_err());
    statements::change_directory_owner(database, "owner").await;
    statements::change_bot_owner(database, "other").await;
    assert!(submissions::original_composer_submission_status(
        &context,
        &owner(),
        RUNTIME,
        &original.reference
    )
    .await
    .is_err());
    assert!(
        submissions::admit_original_composer_submission(&context, &owner(), RUNTIME, original)
            .await
            .is_err()
    );
}

#[tokio::test]
async fn receipt_identity_is_immutable_and_missing_original_resources_cannot_make_it_reusable() {
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let original = submitted("Retained tombstone\r\n雪", None);
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let receipt = submissions::persist_original(
        &context,
        &owner(),
        prepared(&original, "owner"),
        None,
        &capture,
    )
    .await
    .unwrap()
    .receipt
    .unwrap();
    assert!(statements::try_rewrite_receipt(database, &receipt)
        .await
        .is_err());
    statements::remove_original_turn(database, &receipt).await;
    let before = statements::counts(database).await;
    assert!(submissions::original_composer_submission_status(
        &context,
        &owner(),
        RUNTIME,
        &original.reference
    )
    .await
    .is_err());
    assert!(
        submissions::admit_original_composer_submission(&context, &owner(), RUNTIME, original)
            .await
            .is_err()
    );
    assert_eq!(statements::counts(database).await, before);
    assert_eq!(before.receipts, 1);
}

#[tokio::test]
async fn a_signed_out_send_keeps_its_message_out_of_history_until_retry_moves_it() {
    use super::super::unsent;
    use crate::storage::db::queries::conversations::{messages, unsent as kept_rows};
    use kanto_contracts::runs::submissions::ProviderSignInRequired;
    let (_owned, resources) = fixture().await;
    let database = &resources.store.database;
    let owner = || resources.caller.principal().clone();
    let context = resources
        .run_context()
        .with_chat_budget_policy(fixture_chat_budget_policy());
    let draft = save_draft(database, "Kept\r\n雪").await;
    let original = submitted(&draft.text, Some(draft.clone()));
    let capture = SubmissionCapture::capture(RUNTIME, &original).unwrap();
    let signed_out = ProviderSignInRequired {
        provider_id: "openai".into(),
        account_id: "a".into(),
        provider_label: "OpenAI".into(),
        saved: None,
    };
    let refused = |error: anyhow::Error| error.downcast::<ProviderSignInRequired>().unwrap();
    let keep = |error: anyhow::Error| {
        unsent::keep(
            &context,
            resources.caller.principal(),
            &capture,
            &original.intent,
            original.composer_draft.as_ref(),
            error,
        )
    };
    let chats = statements::counts(database).await.chats;
    let first = refused(keep(signed_out.clone().into()).await);
    let kept = first.saved.expect("the message is kept in a new chat");
    assert_eq!(
        ProviderSignInRequired {
            saved: None,
            ..first
        },
        signed_out
    );
    // The same submission seen again finds the same kept message, not another chat.
    assert_eq!(
        refused(keep(signed_out.clone().into()).await).saved,
        Some(kept)
    );
    assert_eq!(statements::counts(database).await.chats, chats + 1);
    assert_eq!(
        read_draft(database).await.text,
        "",
        "the composer no longer holds it"
    );
    // Other refusals pass through unchanged and keep nothing.
    assert_eq!(
        keep(anyhow::anyhow!("No model is chosen for this chat."))
            .await
            .to_string(),
        "No model is chosen for this chat."
    );
    let markers = kept_rows::markers(database, "owner", kept.chat_id)
        .await
        .unwrap();
    assert_eq!(
        markers
            .get(&kept.message_id)
            .map(|m| m.provider_label.as_str()),
        Some("OpenAI")
    );
    let (history, _, _) = messages::load_context(database, kept.chat_id, None, false)
        .await
        .unwrap();
    assert!(
        history.iter().all(|message| message.id != kept.message_id),
        "a kept message is not provider history"
    );

    // Retry is a fresh submission whose run takes the kept message as its own.
    let mut retry = submitted("Kept\r\n雪", None);
    retry.reference.nonce = "unsent-retry-000001".into();
    retry.intent.chat_id = kept.chat_id;
    let mut retry_capture = SubmissionCapture::capture(RUNTIME, &retry).unwrap();
    retry_capture.kept = Some(kept);
    let receipt = submissions::persist_original(
        &context,
        &owner(),
        prepared(&retry, "owner"),
        None,
        &retry_capture,
    )
    .await
    .unwrap()
    .receipt
    .unwrap();
    assert_ne!(receipt.user_message_id, kept.message_id);
    assert!(kept_rows::markers(database, "owner", kept.chat_id)
        .await
        .unwrap()
        .is_empty());
    let (history, _, _) = messages::load_context(database, kept.chat_id, None, false)
        .await
        .unwrap();
    let users: Vec<_> = history
        .iter()
        .filter(|message| message.role == "user")
        .map(|message| (message.id, message.content.as_str()))
        .collect();
    assert_eq!(
        users,
        [(receipt.user_message_id, "Kept\r\n雪")],
        "one row, at the end"
    );
    assert_eq!(
        unsent::discard(database, &owner(), kept)
            .await
            .unwrap_err()
            .to_string(),
        unsent::GONE,
        "a sent message can't be removed as unsent"
    );

    // A second signed-out send in the same chat is kept and can be removed.
    let mut again = submitted("Later", None);
    again.reference.nonce = "unsent-second-00001".into();
    again.intent.chat_id = kept.chat_id;
    let again_capture = SubmissionCapture::capture(RUNTIME, &again).unwrap();
    let second = refused(
        unsent::keep(
            &context,
            &owner(),
            &again_capture,
            &again.intent,
            None,
            signed_out.clone().into(),
        )
        .await,
    )
    .saved
    .expect("kept in the existing chat");
    assert_eq!(second.chat_id, kept.chat_id);
    unsent::discard(database, &owner(), second).await.unwrap();
    assert!(kept_rows::markers(database, "owner", kept.chat_id)
        .await
        .unwrap()
        .is_empty());
    assert_eq!(statements::counts(database).await.users, 1);
}
