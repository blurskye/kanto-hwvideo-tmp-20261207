use super::{service, ProviderAccount};
use crate::storage::db::{queries::providers::*, Database};

async fn database() -> Database {
    let database = Database::connect("sqlite::memory:").await.unwrap();
    create_provider_tables(&database).await.unwrap();
    crate::storage::db::migrations::provider_usage::migrate(&database)
        .await
        .unwrap();
    migrate_adapter_data(&database).await.unwrap();
    database
}

fn fixture_account(id: &str, provider: &str) -> ProviderAccount {
    ProviderAccount {
        region: String::new(),
        method: match provider {
            "claude" => "api_key".into(),
            "openai" => "codex_signin".into(),
            _ => String::new(),
        },
        id: id.into(),
        provider_id: provider.into(),
        label: "Fixture".into(),
        enabled: true,
        credential_present: false,
    }
}

async fn sqlite(database: &Database) -> &sqlx::SqlitePool {
    database.sqlite_pool().expect("sqlite fixture")
}

#[tokio::test]
async fn account_metadata_and_scope_publish_together() {
    let database = database().await;
    reserve_account(&database, "owner", &fixture_account("acct_1", "openai"), 10)
        .await
        .unwrap();
    upsert_account(
        &database,
        &fixture_account("acct_1", "openai"),
        Some("protected-blob"),
        10,
    )
    .await
    .unwrap();
    assert_eq!(
        account_owner(&database, "acct_1").await.unwrap().as_deref(),
        Some("owner")
    );
    let stored = account(&database, "openai", "acct_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.label, "Fixture");
    assert!(stored.credential_present);
    assert!(
        account(&database, "other_provider", "acct_1")
            .await
            .unwrap()
            .is_none(),
        "provider scoping"
    );
    // The credential blob is only reachable through the explicit accessor.
    assert_eq!(
        credential_blob(&database, "acct_1")
            .await
            .unwrap()
            .as_deref(),
        Some("protected-blob")
    );
    assert!(
        !replace_credential_blob(&database, "acct_1", "stale", "ignored")
            .await
            .unwrap(),
        "a row that no longer holds the expected blob is left alone"
    );
    assert!(
        replace_credential_blob(&database, "acct_1", "protected-blob", "rotated")
            .await
            .unwrap()
    );
    assert_eq!(
        credential_blob(&database, "acct_1")
            .await
            .unwrap()
            .as_deref(),
        Some("rotated")
    );
}

#[tokio::test]
async fn retired_account_ids_cannot_be_reused() {
    let database = database().await;
    upsert_account(&database, &fixture_account("acct_1", "openai"), None, 10)
        .await
        .unwrap();
    ensure_account_id_available(&database, "acct_1")
        .await
        .unwrap();
    assert!(delete_account(&database, "openai", "acct_1").await.unwrap());
    assert!(account_by_id(&database, "acct_1").await.unwrap().is_none());
    assert!(ensure_account_id_available(&database, "acct_1")
        .await
        .is_err());
    assert!(!delete_account(&database, "openai", "acct_1").await.unwrap());
    // A retired identity is refused by the writer that would recreate it.
    assert!(
        reserve_account(&database, "owner", &fixture_account("acct_1", "openai"), 11)
            .await
            .is_err()
    );
    assert!(account_by_id(&database, "acct_1").await.unwrap().is_none());
}

// Deleting an account is one transaction: the rows and the invalidation of the
// account's observation go together, so a deletion that fails leaves the account
// exactly as it was, still valid. Another provider's account is not touched.
#[tokio::test]
async fn deleting_an_account_and_invalidating_its_observation_is_one_transaction() {
    let database = database().await;
    let pool = sqlite(&database).await;
    for (id, provider) in [("acct_1", "openai"), ("acct_2", "claude")] {
        reserve_account(&database, "owner", &fixture_account(id, provider), 10)
            .await
            .unwrap();
        upsert_account(
            &database,
            &fixture_account(id, provider),
            Some(&format!("serialized:provider.current-{id}")),
            10,
        )
        .await
        .unwrap();
        publish_account_observation(&database, "owner", id, "{}", 0, true)
            .await
            .unwrap();
    }
    let before = publication_payload(&database, "owner", "acct_1")
        .await
        .unwrap();
    assert!(
        !delete_account(&database, "claude", "acct_1").await.unwrap(),
        "a provider mismatch deletes nothing"
    );
    sqlx::query("create trigger reject_deletion before delete on provider_accounts begin select raise(abort,'deletion fixture'); end")
        .execute(pool)
        .await
        .unwrap();
    assert!(delete_account(&database, "openai", "acct_1").await.is_err());
    assert_eq!(
        publication_payload(&database, "owner", "acct_1")
            .await
            .unwrap(),
        before,
        "a failed deletion must not leave the observation invalidated"
    );
    assert!(account_by_id(&database, "acct_1").await.unwrap().is_some());
    assert!(credential_blob(&database, "acct_1")
        .await
        .unwrap()
        .is_some());
    sqlx::query("drop trigger reject_deletion")
        .execute(pool)
        .await
        .unwrap();

    assert!(delete_account(&database, "openai", "acct_1").await.unwrap());
    assert!(account_by_id(&database, "acct_1").await.unwrap().is_none());
    assert!(credential_blob(&database, "acct_1")
        .await
        .unwrap()
        .is_none());
    assert!(publication_payload(&database, "owner", "acct_1")
        .await
        .unwrap()
        .is_none());
    assert_eq!(
        credential_blob(&database, "acct_2")
            .await
            .unwrap()
            .as_deref(),
        Some("serialized:provider.current-acct_2")
    );
    assert!(publication_payload(&database, "owner", "acct_2")
        .await
        .unwrap()
        .is_some());
}

// A credential swap returns the reference it replaced, lives or dies with its
// transaction, and never recreates an account that was deleted.
#[tokio::test]
async fn a_credential_swap_returns_the_replaced_reference_and_never_recreates_an_account() {
    let database = database().await;
    upsert_account(
        &database,
        &fixture_account("acct_1", "openai"),
        Some("serialized:provider.first"),
        10,
    )
    .await
    .unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    assert_eq!(
        set_credential_in(&mut tx, "acct_1", "serialized:provider.rolled-back", 11)
            .await
            .unwrap()
            .as_deref(),
        Some("serialized:provider.first")
    );
    tx.rollback().await.unwrap();
    assert_eq!(
        credential_blob(&database, "acct_1")
            .await
            .unwrap()
            .as_deref(),
        Some("serialized:provider.first"),
        "a swap that never committed changed nothing"
    );

    let mut tx = database.write_transaction().await.unwrap();
    set_credential_in(&mut tx, "acct_1", "serialized:provider.second", 12)
        .await
        .unwrap();
    tx.commit().await.unwrap();
    assert_eq!(
        credential_blob(&database, "acct_1")
            .await
            .unwrap()
            .as_deref(),
        Some("serialized:provider.second")
    );
    assert!(
        credential_referenced(&database, "serialized:provider.second")
            .await
            .unwrap()
    );
    assert!(
        !credential_referenced(&database, "serialized:provider.first")
            .await
            .unwrap()
    );
    assert_eq!(
        credential_references(&database).await.unwrap(),
        ["serialized:provider.second"]
    );

    assert!(delete_account(&database, "openai", "acct_1").await.unwrap());
    let mut tx = database.write_transaction().await.unwrap();
    assert!(
        set_credential_in(&mut tx, "acct_1", "serialized:provider.late", 13)
            .await
            .is_err(),
        "a deleted account is not recreated by a late swap"
    );
    tx.rollback().await.unwrap();
    assert!(credential_blob(&database, "acct_1")
        .await
        .unwrap()
        .is_none());
    assert!(account_by_id(&database, "acct_1").await.unwrap().is_none());
}

#[tokio::test]
async fn tool_bindings_pin_the_model_revision_of_a_valid_observation() {
    let database = database().await;
    reserve_account(&database, "owner", &fixture_account("acct_1", "openai"), 10)
        .await
        .unwrap();
    // No valid observation yet: the binding is not usable.
    upsert_tool_binding(
        &database,
        &super::ProviderToolBinding {
            tool_name: "openai__search".into(),
            provider_id: "openai".into(),
            account_id: "acct_1".into(),
            enabled: true,
            authorization_policy: "account_enabled".into(),
        },
        10,
    )
    .await
    .unwrap();
    assert!(frozen_tool_accounts(&database, "owner")
        .await
        .unwrap()
        .is_empty());
    publish_account_observation(&database, "owner", "acct_1", "{\"models\":[]}", 0, true)
        .await
        .unwrap();
    let frozen = frozen_tool_accounts(&database, "owner").await.unwrap();
    assert_eq!(
        frozen.get("openai__search"),
        Some(&("openai".to_owned(), "acct_1".to_owned(), 1))
    );
    // A stale publication is rejected by the revision CAS.
    assert!(
        publish_account_observation(&database, "owner", "acct_1", "{}", 0, false)
            .await
            .is_err()
    );
    let binding = tool_binding(&database, "openai__search")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(binding.account_id, "acct_1");
    assert!(binding.enabled);
}

#[tokio::test]
async fn tool_binding_changes_do_not_invalidate_the_model_catalog() {
    let (_root, resources, caller, _) = service::late_authorization_tests::fixture().await;
    let database = &resources.store.database;
    reserve_account(database, "owner", &fixture_account("acct_1", "openai"), 10)
        .await
        .unwrap();
    let binding = super::ProviderToolBinding {
        tool_name: "openai__search".into(),
        provider_id: "openai".into(),
        account_id: "acct_1".into(),
        enabled: true,
        authorization_policy: "account_enabled".into(),
    };
    let before = publication_payload(database, "owner", "acct_1")
        .await
        .unwrap()
        .unwrap();
    // A failing binding write leaves the catalog and binding untouched.
    let pool = sqlite(database).await;
    sqlx::query("create trigger reject_binding before insert on provider_tool_bindings begin select raise(abort,'fixture failure'); end")
        .execute(pool)
        .await
        .unwrap();
    assert!(
        crate::providers::accounts::scoped::set_tool_binding(&caller, &binding, None, 11)
            .await
            .is_err()
    );
    assert_eq!(
        publication_payload(database, "owner", "acct_1")
            .await
            .unwrap()
            .unwrap(),
        before,
        "a failed binding write must not change the catalog"
    );
    assert!(tool_binding(database, "openai__search")
        .await
        .unwrap()
        .is_none());
    sqlx::query("drop trigger reject_binding")
        .execute(pool)
        .await
        .unwrap();
    crate::providers::accounts::scoped::set_tool_binding(&caller, &binding, None, 12)
        .await
        .unwrap();
    let after = publication_payload(database, "owner", "acct_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(after, before);
    // Saving the same binding is also unrelated to model selection.
    crate::providers::accounts::scoped::set_tool_binding(&caller, &binding, None, 13)
        .await
        .unwrap();
    assert_eq!(
        publication_payload(database, "owner", "acct_1")
            .await
            .unwrap()
            .unwrap(),
        before
    );
    assert_eq!(
        tool_binding(database, "openai__search")
            .await
            .unwrap()
            .unwrap(),
        binding
    );
}

#[tokio::test]
async fn connection_attempts_round_trip() {
    let fixture = crate::storage::db::test_support::Fixture::canonical().await;
    let database = fixture.database.clone();
    crate::storage::db::migrations::canonical::migrate(&database)
        .await
        .unwrap();
    crate::identity::IdentityService::new(database.clone())
        .create_initial_admin("owner", "owner", "test-hash", 1)
        .await
        .unwrap();
    let account = fixture_account("acct_1", "openai");
    reserve_account(&database, "owner", &account, 10)
        .await
        .unwrap();
    let mut tx = database.write_transaction().await.unwrap();
    account_effects::accept_oauth_in(
        &mut tx,
        "owner",
        &super::ConnectionAttempt {
            method: account.method,
            id: "attempt_1".into(),
            provider_id: "openai".into(),
            account_id: Some("acct_1".into()),
            auth_kind: "oauth".into(),
            status: "authorizing".into(),
            verification_uri: None,
            user_code: None,
            expires_at: Some(999),
            error: None,
        },
        Some(0),
        10,
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let attempt = connection_attempt(&database, "attempt_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(attempt.status, "authorizing");
    assert_eq!(attempt.method, "codex_signin");
    let mut challenge = attempt;
    challenge.status = "device_code_required".into();
    challenge.verification_uri = Some("https://example.test/device".into());
    challenge.user_code = Some("ABCD".into());
    account_effects::settle(&database, "owner", &challenge, 11)
        .await
        .unwrap();
    let saved = connection_attempt(&database, "attempt_1")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(saved.status, "device_code_required");
    assert_eq!(saved.user_code.as_deref(), Some("ABCD"));
}

#[tokio::test]
async fn adapter_data_is_scoped_and_revision_checked() {
    let database = database().await;
    assert!(load_adapter_data(&database, "openai", "cli_release")
        .await
        .unwrap()
        .is_none());
    assert!(compare_exchange_adapter_data(
        &database,
        "openai",
        "cli_release",
        None,
        "{\"version\":\"1\"}"
    )
    .await
    .unwrap());
    let (revision, payload) = load_adapter_data(&database, "openai", "cli_release")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(revision, 1);
    assert_eq!(payload, "{\"version\":\"1\"}");
    // Scoped per provider.
    assert!(load_adapter_data(&database, "google", "cli_release")
        .await
        .unwrap()
        .is_none());
    assert!(compare_exchange_adapter_data(
        &database,
        "openai",
        "cli_release",
        Some(1),
        "{\"version\":\"2\"}"
    )
    .await
    .unwrap());
    assert!(!compare_exchange_adapter_data(
        &database,
        "openai",
        "cli_release",
        Some(1),
        "{\"version\":\"3\"}"
    )
    .await
    .unwrap());
    let (revision, payload) = load_adapter_data(&database, "openai", "cli_release")
        .await
        .unwrap()
        .unwrap();
    assert_eq!((revision, payload.as_str()), (2, "{\"version\":\"2\"}"));
}

// The actual inference boundary rechecks the actor's current enabled role
// itself; a run context is not required to reject a disabled/demoted principal.
// No provider account or observation exists here: the principal gate must run
// before any account read or network preparation.
#[tokio::test]
async fn inference_boundary_rejects_disabled_or_demoted_actor_before_account_read() {
    let database = database().await;
    crate::identity::IdentityService::new(database.clone())
        .migrate()
        .await
        .unwrap();
    let hash = crate::identity::IdentityService::new(database.clone())
        .hash_password("fixture-password")
        .await
        .unwrap();
    crate::identity::IdentityService::new(database.clone())
        .create_initial_admin("owner", "owner", &hash, 1)
        .await
        .unwrap();
    let request = kanto_contracts::providers::wire::ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "custom".into(),
        model_id: "fixture-model".into(),
        account_id: Some("fixture-account".into()),
        api_key: String::new(),
        messages: Vec::new(),
        thinking_variant: None,
        speed_variant: None,
        tools: Vec::new(),
        tool_choice: Default::default(),
    };
    crate::storage::db::test_support::execute(
        &database,
        "update users set enabled=false where id='owner'",
    )
    .await
    .unwrap();
    let error =
        crate::providers::inference::client::selected_model(&database, &request, "owner", None)
            .await
            .unwrap_err();
    assert!(
        error.to_string().contains("not authorized"),
        "a disabled actor must be denied before selection: {error}"
    );
    crate::storage::db::test_support::execute(
        &database,
        "update users set enabled=true, role='user' where id='owner'",
    )
    .await
    .unwrap();
    let error =
        crate::providers::inference::client::selected_model(&database, &request, "owner", None)
            .await
            .unwrap_err();
    assert!(
        error.to_string().contains("not authorized"),
        "a demoted actor must be denied before selection: {error}"
    );
    // Enabled admin passes the principal gate and reaches the missing-account
    // error, proving this test observes the actor check rather than any failure.
    crate::storage::db::test_support::execute(
        &database,
        "update users set role='admin' where id='owner'",
    )
    .await
    .unwrap();
    let error =
        crate::providers::inference::client::selected_model(&database, &request, "owner", None)
            .await
            .unwrap_err();
    assert!(
        error.to_string().contains("not found"),
        "an enabled admin must pass the principal gate: {error}"
    );
}

#[tokio::test]
async fn publishing_an_observation_binds_only_unbound_tools() {
    let (_root, resources, caller, _) = service::late_authorization_tests::fixture().await;
    let database = &resources.store.database;
    reserve_account(database, "owner", &fixture_account("acct_1", "openai"), 10)
        .await
        .unwrap();
    let off = super::ProviderToolBinding {
        tool_name: "openai__web_research".into(),
        provider_id: "openai".into(),
        account_id: "acct_1".into(),
        enabled: false,
        authorization_policy: "account_enabled".into(),
    };
    crate::providers::accounts::scoped::set_tool_binding(&caller, &off, None, 11)
        .await
        .unwrap();
    assert!(tool_binding(database, "openai__web_search")
        .await
        .unwrap()
        .is_none());
    let observation = super::observation::Observation {
        model_revision: 0,
        models: vec![],
        usage: kanto_contracts::providers::usage::ProviderUsage {
            subscription_quota: kanto_contracts::providers::quota::Status::Unavailable,
            payg: kanto_contracts::providers::payg::Status::Unavailable,
        },
        cached_at: 12,
        account_label: None,
    };
    super::scoped::publish_account_observation(database, "owner", "openai", "acct_1", &observation)
        .await
        .unwrap();
    let search = tool_binding(database, "openai__web_search")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(search.account_id, "acct_1");
    assert!(search.enabled);
    assert!(
        !tool_binding(database, "openai__web_research")
            .await
            .unwrap()
            .unwrap()
            .enabled
    );
}
