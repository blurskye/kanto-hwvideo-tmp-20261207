//! Original saved-policy dispatch regression; no external send.
use super::*;

#[tokio::test]
async fn original_captured_egress_refuses_saved_policy_replacement_and_aba_without_rebinding() {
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
    let now = i64::try_from(crate::storage::unix_timestamp().unwrap()).unwrap();
    let original = resources
        .store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap();
    let caller = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        original.token,
    )
    .await
    .unwrap();
    let owner = NetworkSettings::new(fixture.database.clone(), resources.credentials.clone());
    let direct = NetworkConfiguration {
        default_egress: EgressBinding::Direct,
        ..Default::default()
    };
    let saved = owner
        .save(
            &caller,
            SaveNetworkSettingsRequest {
                expected_revision: 0,
                configuration: direct.clone(),
            },
        )
        .await
        .unwrap();
    assert_eq!(saved.revision, 1);
    let target = NetworkTarget::default();
    let captured = owner
        .http_client("owner", None, &target, now)
        .await
        .unwrap();
    assert!(captured.for_dispatch(now).await.is_ok());
    assert_eq!(
        captured.plan(),
        &EgressPlan {
            revision: 1,
            egress: EffectiveEgress::Direct
        }
    );
    let changed = owner
        .save(
            &caller,
            SaveNetworkSettingsRequest {
                expected_revision: 1,
                configuration: NetworkConfiguration::default(),
            },
        )
        .await
        .unwrap();
    assert_eq!(changed.revision, 2);
    assert!(matches!(
        captured.for_dispatch(now).await,
        Err(Failure::Conflict)
    ));
    let restored = owner
        .save(
            &caller,
            SaveNetworkSettingsRequest {
                expected_revision: 2,
                configuration: direct,
            },
        )
        .await
        .unwrap();
    assert_eq!(restored.revision, 3);
    assert!(
        matches!(captured.for_dispatch(now).await, Err(Failure::Conflict)),
        "equal route text is not the original policy revision"
    );
    assert_eq!(
        captured.plan(),
        &EgressPlan {
            revision: 1,
            egress: EffectiveEgress::Direct
        }
    );
    let fresh = owner
        .http_client("owner", None, &target, now)
        .await
        .unwrap();
    assert_eq!(fresh.plan().revision, 3);
    assert!(fresh.for_dispatch(now).await.is_ok());
    drop(fresh);
    drop(captured);
    drop(owner);
    drop(caller);
    drop(resources);
    drop(fixture.database);
    std::fs::remove_dir_all(&fixture.root).unwrap();
}
