use super::{observation::Observation, scoped, ProviderAccount};
use crate::providers::{Model, ModelProtocol, ProviderRemoteState};
use crate::storage::db::{queries::providers, test_support};
use kanto_contracts::providers::{payg, quota, wire::ChatRequest};

#[tokio::test]
async fn account_snapshots_keep_order_usage_and_last_good_models() {
    let fixture = test_support::Fixture::sqlite().await;
    let database = &fixture.database;
    test_support::seed_user(database, "owner").await;
    test_support::seed_user(database, "other").await;
    for id in ["first", "second"] {
        providers::reserve_account(
            database,
            "owner",
            &ProviderAccount {
                region: String::new(),
                method: String::new(),
                id: id.into(),
                provider_id: "openrouter".into(),
                label: id.into(),
                enabled: true,
                credential_present: false,
            },
            1,
        )
        .await
        .unwrap();
    }
    let model = Model {
        name: "Future Remote Model".into(),
        id: "future-remote".into(),
        endpoint: "https://provider.test/v1/chat/completions".into(),
        protocol: ModelProtocol::OpenAiCompatible,
        thinking_variants: vec![],
        supports_forced_tool_choice: false,
        operations: vec![kanto_contracts::providers::operations::ProviderOperation::Conversation],
        capabilities: Default::default(),
        metadata: serde_json::json!({"source":"remote"}),
    };
    let mut later = model.clone();
    later.id = "aaa-later-in-remote-order".into();
    let mut remote = ProviderRemoteState {
        models: vec![model.clone(), later],
        subscription_quota: quota::Status::Unavailable,
        payg: payg::Status::Unavailable,
        account_label: None,
        updated_credential: None,
        codex_usage: None,
    };
    let snapshot = Observation::from_remote("openrouter", &remote, 7).unwrap();
    scoped::publish_account_observation(database, "owner", "openrouter", "first", &snapshot)
        .await
        .unwrap();
    let (revision, stored) = scoped::account_observation(database, "owner", "openrouter", "first")
        .await
        .unwrap();
    assert_eq!(stored.models, remote.models);
    assert_eq!(stored.models[0], model);
    assert_eq!(stored.cached_at, 7);
    assert_eq!(stored.usage.subscription_quota, remote.subscription_quota);
    assert_eq!(stored.usage.payg, remote.payg);
    assert!(
        scoped::account_observation(database, "owner", "openrouter", "second")
            .await
            .is_err()
    );
    assert!(
        scoped::account_observation(database, "other", "openrouter", "first")
            .await
            .is_err()
    );

    // Inference resolves only this account's observation and captured revision.
    let mut request: ChatRequest = serde_json::from_value(serde_json::json!({
        "provider_id":"openrouter", "model_id":model.id, "account_id":"first", "messages":[]
    }))
    .unwrap();
    assert_eq!(
        crate::providers::inference::client::selected_model(
            database,
            &request,
            "owner",
            Some(stored.model_revision)
        )
        .await
        .unwrap(),
        model
    );
    request.account_id = Some("second".into());
    assert!(
        crate::providers::inference::client::selected_model(database, &request, "owner", None)
            .await
            .is_err()
    );
    request.account_id = Some("first".into());
    assert!(crate::providers::inference::client::selected_model(
        database,
        &request,
        "owner",
        Some(stored.model_revision + 1)
    )
    .await
    .is_err());

    remote.models = vec![model.clone(), model.clone()];
    assert!(Observation::from_remote("openrouter", &remote, 8).is_err());
    remote.models = vec![model.clone()];
    remote.models[0].id.clear();
    assert!(Observation::from_remote("openrouter", &remote, 8)
        .unwrap()
        .models
        .is_empty());
    remote.models[0] = model.clone();
    remote.models[0].endpoint.clear();
    assert!(Observation::from_remote("openrouter", &remote, 8).is_err());
    assert!(Observation::from_remote("unknown-provider", &remote, 8).is_err());

    let before = serde_json::to_value(&stored).unwrap();
    sqlx::query("create trigger reject_observation before update of observation on provider_account_scopes when new.account_id='first' begin select raise(abort,'fixture failure'); end")
        .execute(database.sqlite_pool().unwrap()).await.unwrap();
    remote.models = vec![model];
    remote.models[0].id = "replacement".into();
    assert!(scoped::publish_account_observation(
        database,
        "owner",
        "openrouter",
        "first",
        &Observation::from_remote("openrouter", &remote, 9).unwrap()
    )
    .await
    .is_err());
    let (after_revision, after) =
        scoped::account_observation(database, "owner", "openrouter", "first")
            .await
            .unwrap();
    assert_eq!(after_revision, revision);
    assert_eq!(after.model_revision, stored.model_revision);
    assert_eq!(
        serde_json::to_value(after).unwrap(),
        before,
        "failed publication must retain the complete last good observation"
    );
    sqlx::query("drop trigger reject_observation")
        .execute(database.sqlite_pool().unwrap())
        .await
        .unwrap();
    scoped::publish_account_observation(
        database,
        "owner",
        "openrouter",
        "second",
        &Observation::from_remote("openrouter", &remote, 9).unwrap(),
    )
    .await
    .unwrap();
    let (_, first) = scoped::account_observation(database, "owner", "openrouter", "first")
        .await
        .unwrap();
    assert_eq!(
        serde_json::to_value(first).unwrap(),
        before,
        "publishing another account must not change the first"
    );
}
