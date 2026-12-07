use super::*;
use crate::storage::installed::DurableStore;

#[tokio::test]
async fn sqlite_only_save_load_rotate_delete_and_missing_file_reference() {
    let root = std::env::temp_dir().join(format!(
        "kanto-sqlite-credentials-{:032x}",
        rand::random::<u128>()
    ));
    let store = DurableStore::connect_at(
        &crate::storage::installed::local_sqlite_url(&root).unwrap(),
        &root,
    )
    .await
    .unwrap();
    let credentials = CredentialStore::open_in(&root).unwrap();
    let account = ProviderAccount {
        region: String::new(),
        method: String::new(),
        id: "account".into(),
        provider_id: "openai".into(),
        label: "Account".into(),
        enabled: true,
        credential_present: false,
    };
    upsert_account(
        &store.database,
        &credentials,
        &account,
        Some("first-secret"),
        1,
    )
    .await
    .unwrap();
    assert_eq!(
        credential(&store.database, &credentials, "account")
            .await
            .unwrap()
            .as_deref(),
        Some("first-secret")
    );
    assert_eq!(
        provider_queries::credential_blob(&store.database, "account")
            .await
            .unwrap()
            .as_deref(),
        Some("first-secret")
    );
    rotate_credential(&store.database, &credentials, "account", "rotated-secret")
        .await
        .unwrap();
    drop(store);
    let reopened = DurableStore::connect_at(
        &crate::storage::installed::local_sqlite_url(&root).unwrap(),
        &root,
    )
    .await
    .unwrap();
    assert_eq!(
        credential(&reopened.database, &credentials, "account")
            .await
            .unwrap()
            .as_deref(),
        Some("rotated-secret")
    );
    provider_queries::upsert_account(
        &reopened.database,
        &account,
        Some("bootstrap://provider.old"),
        2,
    )
    .await
    .unwrap();
    assert!(credential(&reopened.database, &credentials, "account")
        .await
        .unwrap()
        .is_none());
    assert!(
        !provider_queries::account_by_id(&reopened.database, "account")
            .await
            .unwrap()
            .unwrap()
            .credential_present
    );
    assert!(
        delete_account(&reopened.database, &credentials, "openai", "account")
            .await
            .unwrap()
    );
    assert!(
        provider_queries::credential_blob(&reopened.database, "account")
            .await
            .unwrap()
            .is_none()
    );
    assert!(!root.join("bootstrap.json").exists());
    drop((reopened, credentials));
    std::fs::remove_dir_all(root).unwrap();
}
