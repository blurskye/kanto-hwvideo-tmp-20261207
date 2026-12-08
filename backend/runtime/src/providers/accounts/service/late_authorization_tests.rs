//! Disposable owner races for late account authorization; loopback servers only, no live URLs.
use super::*;
use crate::resources::RuntimeResources;
use std::{sync::Arc, time::Duration};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(in crate::providers::accounts) struct FixtureDir(std::path::PathBuf);

impl Drop for FixtureDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

// Bind the directory guard first so it drops after the runtime and caller.
pub(in crate::providers::accounts) async fn fixture(
) -> (FixtureDir, RuntimeResources, AuthenticatedCaller, String) {
    let root = std::env::temp_dir().join(format!(
        "kanto-account-effects-{:032x}",
        rand::random::<u128>()
    ));
    std::fs::create_dir(&root).unwrap();
    let directory = FixtureDir(root);
    let root = &directory.0;
    let url = format!(
        "sqlite://{}?mode=rwc",
        root.join("fixture.sqlite").display()
    );
    let store = crate::storage::installed::DurableStore::connect_at(&url, root)
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", "fixture", 1)
        .await
        .unwrap();
    let resources = RuntimeResources::from_store(store, root).unwrap();
    let session = resources
        .store
        .identity()
        .issue_session("owner", now())
        .await
        .unwrap();
    let caller = AuthenticatedCaller::from_session(resources.clone(), session.token.clone())
        .await
        .unwrap();
    (directory, resources, caller, session.token)
}

#[tokio::test]
async fn account_file_cleanup_preserves_paths_that_can_belong_to_a_live_claude_account() {
    let (_root, resources, caller, _) = fixture().await;
    let db = &resources.store.database;
    for (id, provider) in [
        ("Shared", "claude"),
        ("shared", "claude"),
        ("SHARED", "custom"),
        ("orphan", "custom"),
    ] {
        let account = crate::providers::accounts::ProviderAccount {
            id: id.into(),
            provider_id: provider.into(),
            label: id.into(),
            enabled: true,
            credential_present: false,
            method: String::new(),
            region: String::new(),
        };
        provider_queries::reserve_account(db, "owner", &account, 1)
            .await
            .unwrap();
    }
    let config = |id| {
        crate::providers::adapters::claude::claude_code::config_dir(&resources.data_dir, id)
            .unwrap()
    };
    // Use each deletion's spelling so the check also exercises the potentially
    // aliased removal on a case-sensitive test filesystem.
    for id in ["shared", "SHARED", "orphan"] {
        std::fs::create_dir_all(config(id)).unwrap();
    }
    delete_account(
        db,
        &resources.credentials,
        &caller,
        "claude",
        "shared",
        &resources.data_dir,
    )
    .await
    .unwrap();
    assert!(config("shared").is_dir());
    for id in ["SHARED", "orphan"] {
        assert!(provider_queries::delete_account(db, "custom", id)
            .await
            .unwrap());
    }
    recover_deleted_account_files(db, &resources.data_dir)
        .await
        .unwrap();
    assert!(config("SHARED").is_dir());
    assert!(!config("orphan").exists());
    let root = resources.data_dir.clone();
    drop(resources);
    drop(caller);
    std::fs::remove_dir_all(root).unwrap();
}

async fn metadata_server() -> (
    String,
    Arc<tokio::sync::Notify>,
    Arc<tokio::sync::Notify>,
    tokio::task::JoinHandle<()>,
) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let (e, r) = (entered.clone(), release.clone());
    let task = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut header = Vec::new();
        let mut byte = [0u8; 1];
        while !header.ends_with(b"\r\n\r\n") {
            socket.read_exact(&mut byte).await.unwrap();
            header.push(byte[0]);
            assert!(header.len() <= 16 * 1024);
        }
        e.notify_one();
        r.notified().await;
        let body = r#"{"data":[{"id":"exact-model","display_name":"原 model","limit":{"context":8192,"output":128},"modalities":{"input":["text"],"output":["text"]}}]}"#;
        let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
        socket.write_all(response.as_bytes()).await.unwrap();
    });
    (url, entered, release, task)
}
fn request(url: &str, op: &str) -> ConnectProviderAccountRequest {
    ConnectProviderAccountRequest { region: String::new(),
        method: String::new(), operation_id: op.into(), expected_revision: None, id: "owned".into(), provider_id: "custom".into(), label: " 原\r\nlabel\n".into(),
        credential: serde_json::json!({"api_key":"protected-fixture", "models_url":format!("{url}/models"), "inference_url":format!("{url}/chat/completions")}).to_string() }
}

#[tokio::test]
async fn revoked_original_session_after_metadata_response_cannot_publish_credentials_or_replay_unknown(
) {
    let (_root, resources, caller, token) = fixture().await;
    let (url, entered, release, server) = metadata_server().await;
    let req = request(&url, "retained-revoked");
    let (r, c, q) = (resources.clone(), caller.clone(), req.clone());
    let send = tokio::spawn(async move {
        connect_account(&r.store.database, &r.credentials, "owner", &q, &c).await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    resources
        .store
        .identity()
        .revoke_session(&token)
        .await
        .unwrap();
    let fresh = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    release.notify_one();
    server.await.unwrap();
    assert!(send.await.unwrap().is_err());
    assert!(crate::credentials::service::credential(
        &resources.store.database,
        &resources.credentials,
        "owned"
    )
    .await
    .unwrap()
    .is_none());
    let receipt = account_operation_status(
        &resources.store.database,
        "owner",
        "credential-edit:retained-revoked",
    )
    .await
    .unwrap();
    assert_eq!(receipt.status, "outcome_unknown");
    assert!(connect_account(
        &resources.store.database,
        &resources.credentials,
        "owner",
        &req,
        &fresh
    )
    .await
    .is_err());
    assert_eq!(
        list_account_views(&resources.store.database, "owner", "custom")
            .await
            .unwrap()[0]
            .label,
        " 原\r\nlabel\n"
    );
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(resources);
    drop(caller);
    drop(fresh);
}

#[tokio::test]
async fn dropped_ingress_waiter_does_not_drop_owned_accepted_connection_effect() {
    let (_root, resources, caller, _) = fixture().await;
    let (url, entered, release, server) = metadata_server().await;
    let req = request(&url, "retained-disconnect");
    let (r, c, q) = (resources.clone(), caller.clone(), req.clone());
    let waiter = tokio::spawn(async move {
        connect_account(&r.store.database, &r.credentials, "owner", &q, &c).await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    assert!(resources.handles.lifecycle.outstanding() > 0);
    waiter.abort();
    let _ = waiter.await;
    assert!(
        resources.handles.lifecycle.outstanding() > 0,
        "owned effect must retain SAME lifecycle/custody after request drops"
    );
    release.notify_one();
    server.await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if resources.handles.lifecycle.outstanding() == 0 {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let receipt = account_operation_status(
        &resources.store.database,
        "owner",
        "credential-edit:retained-disconnect",
    )
    .await
    .unwrap();
    assert_eq!(receipt.status, "connected");
    assert!(connect_account(
        &resources.store.database,
        &resources.credentials,
        "owner",
        &req,
        &caller
    )
    .await
    .is_err());
    let views = list_account_views(&resources.store.database, "owner", "custom")
        .await
        .unwrap();
    assert_eq!(views.len(), 1);
    assert_eq!(views[0].revision, Some(2));
    assert!(views[0].operation_id.is_none());
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(resources);
    drop(caller);
}

#[tokio::test]
async fn browser_redirect_is_one_lifecycle_owned_loopback_effect_after_lost_waiter() {
    let (_root, resources, caller, _) = fixture().await;
    let (url, entered, release, server) = metadata_server().await;
    let callback = format!("{url}/callback");
    let mut authorization = url::Url::parse("https://provider.invalid/authorize").unwrap();
    authorization
        .query_pairs_mut()
        .append_pair("redirect_uri", &callback)
        .append_pair("state", "fixture-original-state");
    let mut attempt = crate::providers::accounts::ConnectionAttempt {
        method: String::new(),
        id: "retained-oauth".into(),
        provider_id: "custom".into(),
        account_id: None,
        auth_kind: "oauth".into(),
        status: "outcome_unknown".into(),
        verification_uri: None,
        user_code: None,
        expires_at: None,
        error: None,
    };
    account_effects::accept_oauth(&resources.store.database, "owner", &attempt, now())
        .await
        .unwrap();
    attempt.status = "browser_authorization_required".into();
    attempt.verification_uri = Some(authorization.into());
    attempt.expires_at = Some(now() + 60);
    account_effects::settle(&resources.store.database, "owner", &attempt, now())
        .await
        .unwrap();
    for invalid in [
        "not a callback".to_owned(),
        format!("{callback}?code=protected-fixture-code&state=wrong-state"),
        format!("{callback}?code=&state=fixture-original-state"),
        format!("{callback}?code=one&code=two&state=fixture-original-state"),
        format!("{callback}?code=one&error=access_denied&state=fixture-original-state"),
    ] {
        let error = submit_oauth_redirect(
            &resources.store.database,
            "owner",
            "retained-oauth",
            &invalid,
            &caller,
        )
        .await
        .unwrap_err();
        assert!(error.is::<AccountRefused>());
        assert!(
            provider_queries::connection_attempt(
                &resources.store.database,
                "oauth-redirect:retained-oauth"
            )
            .await
            .unwrap()
            .is_none(),
            "invalid input must not reserve the redirect operation"
        );
    }
    let redirect = format!("{callback}?code=protected-fixture-code&state=fixture-original-state");
    let (r, c, value) = (resources.clone(), caller.clone(), redirect.clone());
    let waiter = tokio::spawn(async move {
        submit_oauth_redirect(&r.store.database, "owner", "retained-oauth", &value, &c).await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    waiter.abort();
    let _ = waiter.await;
    assert!(resources.handles.lifecycle.outstanding() > 0);
    release.notify_one();
    server.await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while resources.handles.lifecycle.outstanding() > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let receipt = account_operation_status(
        &resources.store.database,
        "owner",
        "oauth-redirect:retained-oauth",
    )
    .await
    .unwrap();
    assert_eq!(receipt.status, "connected");
    assert!(submit_oauth_redirect(
        &resources.store.database,
        "owner",
        "retained-oauth",
        &redirect,
        &caller
    )
    .await
    .is_err());
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(resources);
    drop(caller);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metadata_update_waits_for_an_independent_database_writer() {
    let (_root, resources, caller, _) = fixture().await;
    let db = &resources.store.database;
    let account = crate::providers::accounts::ProviderAccount {
        region: String::new(),
        method: String::new(),
        id: "stable".into(),
        provider_id: "custom".into(),
        label: "Before".into(),
        enabled: false,
        credential_present: false,
    };
    provider_queries::reserve_account(db, "owner", &account, 1)
        .await
        .unwrap();
    let request = kanto_contracts::providers::accounts::UpdateProviderAccountRequest {
        region: String::new(),
        method: String::new(),
        operation_id: "metadata-wait".into(),
        expected_revision: 0,
        id: "stable".into(),
        provider_id: "custom".into(),
        label: "After".into(),
        enabled: false,
    };
    let writer = db.write_transaction().await.unwrap();
    let (owned, proof) = (db.clone(), caller.clone());
    let mut edit =
        tokio::spawn(async move { update_account(&owned, "owner", &request, &proof).await });
    assert!(
        tokio::time::timeout(Duration::from_millis(150), &mut edit)
            .await
            .is_err(),
        "metadata edit must wait for the independent writer"
    );
    writer.commit().await.unwrap();
    let view = tokio::time::timeout(Duration::from_secs(5), edit)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    assert_eq!(view.label, "After");
    assert_eq!(view.revision, Some(1));
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(caller);
    drop(resources);
}

#[tokio::test]
async fn metadata_owner_uses_same_custody_lock_and_original_session_in_its_writer() {
    let (_root, resources, caller, token) = fixture().await;
    let db = &resources.store.database;
    let account = crate::providers::accounts::ProviderAccount {
        region: String::new(),
        method: String::new(),
        id: "stable".into(),
        provider_id: "custom".into(),
        label: "旧\r\nlabel\n".into(),
        enabled: false,
        credential_present: false,
    };
    provider_queries::reserve_account(db, "owner", &account, 1)
        .await
        .unwrap();
    let request = kanto_contracts::providers::accounts::UpdateProviderAccountRequest {
        region: String::new(),
        method: String::new(),
        operation_id: "metadata-retained".into(),
        expected_revision: 0,
        id: "stable".into(),
        provider_id: "custom".into(),
        label: " 新\r\nlabel\n".into(),
        enabled: false,
    };
    let held = resources.credentials.operations().lock().await;
    assert!(update_account(db, "owner", &request, &caller)
        .await
        .is_err());
    assert!(
        provider_queries::connection_attempt(db, "account-metadata:metadata-retained")
            .await
            .unwrap()
            .is_none()
    );
    drop(held);
    caller.verify().await.unwrap();
    resources
        .store
        .identity()
        .revoke_session(&token)
        .await
        .unwrap();
    let mut tx = db.transaction().await.unwrap();
    assert!(
        caller.verify_in_transaction(&mut tx).await.is_err(),
        "session checked in the same mutation writer, not only before it"
    );
    drop(tx);
    assert!(update_account(db, "owner", &request, &caller)
        .await
        .is_err());
    let fresh = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let view = update_account(db, "owner", &request, &fresh).await.unwrap();
    assert_eq!(view.revision, Some(1));
    assert_eq!(view.operation_id.as_deref(), Some("metadata-retained"));
    assert!(!view.enabled);
    assert_eq!(view.label, " 新\r\nlabel\n");
    assert!(
        update_account(db, "owner", &request, &fresh).await.is_err(),
        "accepted local operation is inspect-only"
    );
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(resources);
    drop(caller);
    drop(fresh);
}

#[tokio::test]
async fn caller_cannot_admit_another_database_custody_or_stopped_runtime() {
    let (_root, resources, caller, _) = fixture().await;
    let (_other_root, other, other_caller, _) = fixture().await;
    assert!(caller
        .admit_for(&other.store.database, "owner", &resources.credentials)
        .await
        .is_err());
    assert!(caller
        .admit_for(&resources.store.database, "owner", &other.credentials)
        .await
        .is_err());
    let transplanted = CredentialCustody::new(
        other.credentials.store().clone(),
        resources.credentials.operations().clone(),
    );
    assert!(
        caller
            .admit_for(&resources.store.database, "owner", &transplanted)
            .await
            .is_err(),
        "equal operation mutex cannot authorize a different credential file handle"
    );
    resources.handles.lifecycle.request_stop();
    assert!(caller
        .admit_for(&resources.store.database, "owner", &resources.credentials)
        .await
        .is_err());
    drop(resources);
    drop(other);
    drop(caller);
    drop(other_caller);
}

// Loopback model catalog that answers `count` sequential requests.
pub(super) async fn catalog_server(count: usize) -> (String, tokio::task::JoinHandle<()>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let task = tokio::spawn(async move {
        for _ in 0..count {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut header = Vec::new();
            let mut byte = [0u8; 1];
            while !header.ends_with(b"\r\n\r\n") {
                socket.read_exact(&mut byte).await.unwrap();
                header.push(byte[0]);
                assert!(header.len() <= 16 * 1024);
            }
            let body = r#"{"data":[{"id":"exact-model","display_name":"原 model","limit":{"context":8192,"output":128},"modalities":{"input":["text"],"output":["text"]}}]}"#;
            let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}", body.len(), body);
            socket.write_all(response.as_bytes()).await.unwrap();
        }
    });
    (url, task)
}

pub(super) fn credential_edit(
    url: &str,
    operation: &str,
    secret: &str,
    label: &str,
    expected_revision: Option<i64>,
) -> ConnectProviderAccountRequest {
    ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
        operation_id: operation.into(),
        expected_revision,
        id: "owned".into(),
        provider_id: "custom".into(),
        label: label.into(),
        credential: serde_json::json!({"api_key":secret, "models_url":format!("{url}/models"), "inference_url":format!("{url}/chat/completions")}).to_string(),
    }
}

// Every fact a credential edit publishes: the observation scope, the account
// row, the credential reference and the credential it resolves to.
async fn published_state(resources: &RuntimeResources) -> String {
    let (database, custody) = (&resources.store.database, &resources.credentials);
    format!(
        "{:?}",
        (
            provider_queries::publication_payload(database, "owner", "owned")
                .await
                .unwrap(),
            provider_queries::account(database, "custom", "owned")
                .await
                .unwrap(),
            provider_queries::credential_blob(database, "owned")
                .await
                .unwrap(),
            crate::credentials::service::credential(database, custody, "owned")
                .await
                .unwrap(),
        )
    )
}

#[tokio::test]
async fn edit_and_refresh_publish_one_state_and_retire_the_replaced_secret() {
    let (_root, resources, caller, _) = fixture().await;
    let (database, custody) = (&resources.store.database, &resources.credentials);
    let (url, server) = catalog_server(3).await;
    let first = credential_edit(&url, "edit-first", "first-secret", "first label", None);
    let connected = connect_account(database, custody, "owner", &first, &caller)
        .await
        .unwrap();
    assert_eq!(connected.revision, Some(2));
    let first_reference = provider_queries::credential_blob(database, "owned")
        .await
        .unwrap()
        .unwrap();
    let second = credential_edit(
        &url,
        "edit-second",
        "second-secret",
        "second label",
        Some(2),
    );
    let edited = connect_account(database, custody, "owner", &second, &caller)
        .await
        .unwrap();
    assert_eq!(edited.revision, Some(4));
    let second_reference = provider_queries::credential_blob(database, "owned")
        .await
        .unwrap()
        .unwrap();
    assert_ne!(first_reference, second_reference);
    let serialized: serde_json::Value = serde_json::from_str(&second_reference).unwrap();
    assert_eq!(serialized["api_key"], "second-secret");
    assert_eq!(
        provider_queries::account(database, "custom", "owned")
            .await
            .unwrap()
            .unwrap()
            .label,
        "second label"
    );
    let refreshed = refresh_account(
        database,
        custody,
        "owner",
        "custom",
        "owned",
        "refresh-one",
        4,
        &caller,
    )
    .await
    .unwrap();
    assert_eq!(refreshed.revision, 5);
    assert_eq!(
        account_operation_status(database, "owner", "observation-refresh:refresh-one")
            .await
            .unwrap()
            .status,
        "connected"
    );
    assert_eq!(
        provider_queries::credential_blob(database, "owned")
            .await
            .unwrap()
            .unwrap(),
        second_reference,
        "a refresh that rotates nothing keeps the credential reference"
    );
    server.abort();
    let _ = server.await;
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(resources);
    drop(caller);
}

#[tokio::test]
async fn revoked_caller_cannot_delete_an_owned_provider_account() {
    let (_root, resources, caller, token) = fixture().await;
    let db = &resources.store.database;
    let account = crate::providers::accounts::ProviderAccount {
        id: "stable".into(),
        provider_id: "custom".into(),
        label: "Original".into(),
        enabled: true,
        credential_present: true,
        region: String::new(),
        method: String::new(),
    };
    provider_queries::reserve_account(db, "owner", &account, 1)
        .await
        .unwrap();
    provider_queries::upsert_account(db, &account, Some("fixture-secret"), 1)
        .await
        .unwrap();
    resources
        .store
        .identity()
        .revoke_session(&token)
        .await
        .unwrap();

    assert!(delete_account(
        db,
        &resources.credentials,
        &caller,
        "custom",
        &account.id,
        &resources.data_dir,
    )
    .await
    .is_err());
    assert!(provider_queries::account(db, "custom", &account.id)
        .await
        .unwrap()
        .is_some());
    assert_eq!(
        provider_queries::credential_blob(db, &account.id)
            .await
            .unwrap()
            .as_deref(),
        Some("fixture-secret")
    );

    let root = resources.data_dir.clone();
    drop(caller);
    drop(resources);
    std::fs::remove_dir_all(root).unwrap();
}

#[tokio::test]
async fn edit_and_delete_respect_the_account_lock_and_maintenance_retries_cleanup() {
    let (_root, resources, caller, token) = fixture().await;
    let db = &resources.store.database;
    let account = crate::providers::accounts::ProviderAccount {
        region: String::new(),
        method: "claude_code".into(),
        id: "stable".into(),
        provider_id: "claude".into(),
        label: "Original".into(),
        enabled: true,
        credential_present: false,
    };
    provider_queries::reserve_account(db, "owner", &account, 1)
        .await
        .unwrap();
    provider_queries::upsert_account(db, &account, Some("held-secret"), 1)
        .await
        .unwrap();
    let request = kanto_contracts::providers::accounts::UpdateProviderAccountRequest {
        region: String::new(),
        method: String::new(),
        operation_id: "metadata-held".into(),
        expected_revision: 0,
        id: "stable".into(),
        provider_id: "claude".into(),
        label: "Renamed".into(),
        enabled: true,
    };
    // A refresh or tool call that is rotating this account's credential holds
    // this lock for as long as it runs.
    let held = resources.credentials.try_lock_account("stable").unwrap();
    let edit = update_account(db, "owner", &request, &caller)
        .await
        .map(|_| ());
    let delete = delete_account(
        db,
        &resources.credentials,
        &caller,
        "claude",
        "stable",
        &resources.data_dir,
    )
    .await;
    for refused in [edit, delete.map(|_| ())] {
        let message = refused.unwrap_err().to_string();
        assert!(message.contains("in progress"), "{message}");
    }
    assert!(
        provider_queries::connection_attempt(db, "account-metadata:metadata-held")
            .await
            .unwrap()
            .is_none(),
        "a refused edit accepts no receipt"
    );
    assert_eq!(
        provider_queries::account(db, "claude", "stable")
            .await
            .unwrap()
            .unwrap()
            .label,
        "Original"
    );
    assert_eq!(
        account_effects::revision(db, "owner", "claude", "stable")
            .await
            .unwrap(),
        Some(0),
        "a refused deletion invalidates nothing"
    );
    assert_eq!(
        crate::credentials::service::credential(db, &resources.credential_store, "stable")
            .await
            .unwrap()
            .as_deref(),
        Some("held-secret")
    );
    drop(held);
    update_account(db, "owner", &request, &caller)
        .await
        .unwrap();
    resources
        .store
        .identity()
        .revoke_session(&token)
        .await
        .unwrap();
    assert!(delete_account(
        db,
        &resources.credentials,
        &caller,
        "claude",
        "stable",
        &resources.data_dir,
    )
    .await
    .is_err());
    assert_eq!(
        crate::credentials::service::credential(db, &resources.credential_store, "stable")
            .await
            .unwrap()
            .as_deref(),
        Some("held-secret")
    );
    let caller = crate::identity::caller::test_support::caller(&resources, "owner")
        .await
        .unwrap();
    let account_dir = resources.data_dir.join("providers/claude/stable");
    std::fs::create_dir_all(account_dir.parent().unwrap()).unwrap();
    // A file in place of the folder forces remove_dir_all to fail.
    std::fs::write(&account_dir, "blocked").unwrap();
    delete_account(
        db,
        &resources.credentials,
        &caller,
        "claude",
        "stable",
        &resources.data_dir,
    )
    .await
    .unwrap();
    assert!(provider_queries::account_by_id(db, "stable")
        .await
        .unwrap()
        .is_none());
    assert!(provider_queries::credential_blob(db, "stable")
        .await
        .unwrap()
        .is_none());
    retry_deleted_account_cleanup(&resources).await.unwrap();
    assert!(account_dir.is_file());
    assert_eq!(
        provider_queries::deleted_account_cleanup(db, "owner", "claude", "stable")
            .await
            .unwrap(),
        Some(true)
    );

    std::fs::remove_file(&account_dir).unwrap();
    std::fs::create_dir(&account_dir).unwrap();
    std::fs::write(account_dir.join("session"), "private fixture").unwrap();
    retry_deleted_account_cleanup(&resources).await.unwrap();
    assert!(!account_dir.exists());
    assert_eq!(
        provider_queries::deleted_account_cleanup(db, "owner", "claude", "stable")
            .await
            .unwrap(),
        Some(false)
    );
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(resources);
    drop(caller);
}

#[tokio::test]
async fn account_deletion_waiting_for_the_writer_rechecks_the_original_session() {
    let (_root, resources, caller, token) = fixture().await;
    let db = &resources.store.database;
    let account = crate::providers::accounts::ProviderAccount {
        region: String::new(),
        method: String::new(),
        id: "stable".into(),
        provider_id: "custom".into(),
        label: "Original".into(),
        enabled: true,
        credential_present: false,
    };
    provider_queries::reserve_account(db, "owner", &account, 1)
        .await
        .unwrap();
    let mut writer = db.write_transaction().await.unwrap();
    {
        let delete = delete_account(
            db,
            &resources.credentials,
            &caller,
            "custom",
            &account.id,
            &resources.data_dir,
        );
        tokio::pin!(delete);
        assert!(futures_util::poll!(&mut delete).is_pending());
        crate::storage::db::queries::runs::original_authority::fixture_revoke_session_in(
            &mut writer,
            &token,
        )
        .await;
        writer.commit().await.unwrap();
        assert!(delete.await.is_err());
    }
    assert!(provider_queries::account(db, "custom", &account.id)
        .await
        .unwrap()
        .is_some());
    let root = resources.data_dir.clone();
    drop((caller, resources));
    std::fs::remove_dir_all(root).unwrap();
}

async fn accepted_sign_in(
    resources: &RuntimeResources,
    id: &str,
) -> crate::providers::accounts::ConnectionAttempt {
    let attempt = crate::providers::accounts::ConnectionAttempt {
        method: String::new(),
        id: id.into(),
        provider_id: "custom".into(),
        account_id: None,
        auth_kind: "oauth".into(),
        status: "outcome_unknown".into(),
        verification_uri: None,
        user_code: None,
        expires_at: None,
        error: None,
    };
    account_effects::accept_oauth(&resources.store.database, "owner", &attempt, now())
        .await
        .unwrap();
    attempt
}

fn completed_sign_in(label: &str) -> crate::providers::OAuthConnection {
    crate::providers::OAuthConnection {
        credential: "one-time-credential".into(),
        account_label: label.into(),
        remote: crate::providers::ProviderRemoteState {
            models: Vec::new(),
            subscription_quota: crate::providers::quota::Status::Unavailable,
            payg: crate::providers::payg::Status::Unavailable,
            account_label: None,
            updated_credential: None,
            codex_usage: None,
        },
    }
}

#[tokio::test]
async fn a_completed_sign_in_publishes_account_credential_observation_and_receipt_together() {
    let (_root, resources, caller, _) = fixture().await;
    let (database, custody) = (&resources.store.database, &resources.credentials);
    let attempt = accepted_sign_in(&resources, "signed-in").await;
    let connection = completed_sign_in("Signed in 原");
    // The one-time credential is staged in memory before publication.
    let saved = crate::credentials::service::save_credential(&connection.credential);
    assert!(
        provider_queries::credential_blob(database, "custom:signed-in")
            .await
            .unwrap()
            .is_none()
    );
    oauth::publish_connection(
        database,
        custody,
        "owner",
        &attempt,
        &connection,
        &saved,
        &caller,
    )
    .await
    .unwrap();

    let view = oauth_status(database, "owner", "signed-in").await.unwrap();
    assert_eq!(view.status, "connected");
    assert_eq!(view.account_id.as_deref(), Some("signed-in"));
    assert_eq!(
        provider_queries::account(database, "custom", "signed-in")
            .await
            .unwrap()
            .unwrap()
            .label,
        "Signed in 原"
    );
    assert_eq!(
        crate::credentials::service::credential(database, custody, "signed-in")
            .await
            .unwrap()
            .as_deref(),
        Some("one-time-credential")
    );
    assert_eq!(
        account_effects::revision(database, "owner", "custom", "signed-in")
            .await
            .unwrap(),
        Some(1),
        "the first observation is published with the account"
    );
    let count: i64 = sqlx::query_scalar("select count(*) from provider_credentials")
        .fetch_one(database.sqlite_pool().unwrap())
        .await
        .unwrap();
    assert_eq!(
        count, 1,
        "the published credential is the only provider row"
    );
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(resources);
    drop(caller);
}

#[tokio::test]
async fn refresh_replaces_pre_parser_observation_with_fresh_model_limits() {
    let (_root, resources, caller, _) = fixture().await;
    let (database, custody) = (&resources.store.database, &resources.credentials);
    let (url, server) = catalog_server(2).await;
    connect_account(
        database,
        custody,
        "owner",
        &credential_edit(&url, "connect-old", "fixture", "Fixture", None),
        &caller,
    )
    .await
    .unwrap();
    let (_, mut old) = account_observation(database, "owner", "custom", "owned")
        .await
        .unwrap();
    old.cached_at = 1;
    old.models[0].capabilities = Default::default();
    publish_observation(database, "owner", "custom", "owned", &old)
        .await
        .unwrap();
    let (revision, _) = account_observation(database, "owner", "custom", "owned")
        .await
        .unwrap();
    let refreshed = refresh_account(
        database,
        custody,
        "owner",
        "custom",
        "owned",
        "refresh-old",
        revision,
        &caller,
    )
    .await
    .unwrap();
    let (new_revision, fresh) = account_observation(database, "owner", "custom", "owned")
        .await
        .unwrap();
    assert_eq!(new_revision, refreshed.revision);
    assert!(fresh.cached_at > old.cached_at);
    assert_eq!(fresh.models.len(), 1);
    assert_eq!(
        fresh.models[0].capabilities.context_window.value(),
        Some(&8192)
    );
    assert_eq!(
        fresh.models[0].capabilities.max_output_tokens.value(),
        Some(&128)
    );
    server.await.unwrap();
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(caller);
    drop(resources);
}

#[tokio::test]
async fn refresh_publishes_a_catalog_received_after_fifteen_seconds() {
    let (_root, resources, caller, _) = fixture().await;
    let (database, custody) = (&resources.store.database, &resources.credentials);
    let (url, initial_server) = catalog_server(1).await;
    connect_account(
        database,
        custody,
        "owner",
        &credential_edit(&url, "connect-slow", "fixture", "Fixture", None),
        &caller,
    )
    .await
    .unwrap();
    initial_server.await.unwrap();
    let (_, mut old) = account_observation(database, "owner", "custom", "owned")
        .await
        .unwrap();
    old.cached_at = 1;
    publish_observation(database, "owner", "custom", "owned", &old)
        .await
        .unwrap();
    let (revision, _) = account_observation(database, "owner", "custom", "owned")
        .await
        .unwrap();
    let (url, entered, release, server) = metadata_server().await;
    let credential = credential_edit(&url, "slow-catalog", "fixture", "Fixture", None).credential;
    crate::credentials::service::rotate_credential(database, custody, "owned", &credential)
        .await
        .unwrap();
    let (r, c) = (resources.clone(), caller.clone());
    let refreshing = tokio::spawn(async move {
        refresh_account(
            &r.store.database,
            &r.credentials,
            "owner",
            "custom",
            "owned",
            "refresh-slow",
            revision,
            &c,
        )
        .await
    });
    tokio::time::timeout(Duration::from_secs(5), entered.notified())
        .await
        .unwrap();
    tokio::time::pause();
    tokio::time::advance(Duration::from_secs(16)).await;
    tokio::time::resume();
    release.notify_one();
    let refreshed = refreshing.await.unwrap().unwrap();
    server.await.unwrap();
    let (revision, fresh) = account_observation(database, "owner", "custom", "owned")
        .await
        .unwrap();
    assert_eq!(revision, refreshed.revision);
    assert!(fresh.cached_at > old.cached_at);
    assert_eq!(fresh.models.len(), 1);
    assert_eq!(
        fresh.models[0].capabilities.context_window.value(),
        Some(&8192)
    );
    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop(caller);
    drop(resources);
}
