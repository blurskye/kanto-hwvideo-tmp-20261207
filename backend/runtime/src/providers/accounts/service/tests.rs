//! Loopback OAuth redirect validation.
use super::*;
use kanto_contracts::providers::accounts::{OAuthFlow, OAuthStartIntent};
use std::time::Duration;

// Browser sign-ins use the provider's fixed callback ports.
static BROWSER_SIGN_IN: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[tokio::test]
async fn catalog_push_tracks_model_revisions_and_coalesces_one_committed_outcome() {
    use kanto_contracts::events::{AppEvent, ChangeDomain};
    let (_root, resources, _, _) = super::late_authorization_tests::fixture().await;
    let db = &resources.store.database;
    let account = replacement_metadata("catalog-push", "custom", "Fixture", "", None);
    provider_queries::reserve_account(db, "owner", &account, now())
        .await
        .unwrap();
    let mut observation = Observation {
        model_revision: 0,
        models: vec![],
        cached_at: 1,
        account_label: None,
        usage: kanto_contracts::providers::usage::ProviderUsage {
            subscription_quota: kanto_contracts::providers::quota::Status::Unavailable,
            payg: kanto_contracts::providers::payg::Status::Unavailable,
        },
    };
    let mut events = db.signals().subscribe();
    publish_observation(db, "owner", "custom", &account.id, &observation)
        .await
        .unwrap();
    for domain in [ChangeDomain::Accounts, ChangeDomain::Catalog] {
        let event = events.try_recv().unwrap();
        assert_eq!(event.principal, "owner");
        assert_eq!(event.event, AppEvent::DataChanged { domain });
    }
    assert!(
        publish_observation(db, "other", "custom", &account.id, &observation)
            .await
            .is_err()
    );
    let mut rolled_back = db.write_transaction().await.unwrap();
    provider_queries::advance_account_epoch_in(&mut rolled_back, "owner", &account.id)
        .await
        .unwrap();
    rolled_back.rollback().await.unwrap();
    assert!(events.try_recv().is_err());
    observation.cached_at += 1;
    publish_observation(db, "owner", "custom", &account.id, &observation)
        .await
        .unwrap();
    assert_eq!(
        events.try_recv().unwrap().event,
        AppEvent::DataChanged {
            domain: ChangeDomain::Accounts
        }
    );
    assert!(events.try_recv().is_err());
    let mut tx = db.write_transaction().await.unwrap();
    provider_queries::advance_account_epoch_in(&mut tx, "owner", &account.id)
        .await
        .unwrap();
    publish_observation_in(&mut tx, "owner", &account.id, &observation, false, None)
        .await
        .unwrap();
    assert!(events.try_recv().is_err());
    tx.commit().await.unwrap();
    assert_eq!(
        events.try_recv().unwrap().event,
        AppEvent::DataChanged {
            domain: ChangeDomain::Accounts
        }
    );
    assert_eq!(
        events.try_recv().unwrap().event,
        AppEvent::DataChanged {
            domain: ChangeDomain::Catalog
        }
    );
    assert!(events.try_recv().is_err());
}

#[tokio::test]
async fn a_stalled_account_connection_times_out_and_releases_credential_operations() {
    let (_root, resources, caller, _) = super::late_authorization_tests::fixture().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let (accepted, connected) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        use tokio::io::AsyncReadExt as _;

        let (mut stream, _) = listener.accept().await.unwrap();
        // Receiving request bytes means the exchange and its deadline have started.
        stream.read_u8().await.unwrap();
        let _ = accepted.send(());
        std::future::pending::<()>().await;
        drop(stream);
    });
    let r = ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
        operation_id: "stalled-connect".into(), expected_revision: None,
        id: "stalled-account".into(), provider_id: "custom".into(), label: "Fixture".into(),
        credential: serde_json::json!({"api_key":"fixture", "models_url":format!("{origin}/models"), "inference_url":format!("{origin}/chat/completions")}).to_string(),
    };
    let operation = {
        let resources = resources.clone();
        let caller = caller.clone();
        tokio::spawn(async move {
            connect_account(
                &resources.store.database,
                &resources.credentials,
                "owner",
                &r,
                &caller,
            )
            .await
        })
    };
    tokio::time::timeout(Duration::from_secs(5), connected)
        .await
        .unwrap()
        .unwrap();
    assert!(resources.credentials.operations().try_lock().is_ok());
    assert!(resources
        .credentials
        .try_lock_account("stalled-account")
        .is_err());
    assert!(resources
        .credentials
        .try_lock_account("unrelated-account")
        .is_ok());
    tokio::time::pause();
    tokio::time::advance(ACCOUNT_REQUEST_TIMEOUT + Duration::from_secs(1)).await;
    tokio::time::resume();
    let error = tokio::time::timeout(Duration::from_secs(5), operation)
        .await
        .unwrap()
        .unwrap()
        .err()
        .unwrap();
    assert_eq!(error.to_string(), "The provider didn't answer in 30 s");
    assert!(resources.credentials.operations().try_lock().is_ok());
    resources
        .credentials
        .set_credential("unrelated", "still usable")
        .unwrap();
    assert_eq!(
        resources
            .credentials
            .credential("unrelated")
            .unwrap()
            .as_deref(),
        Some("still usable")
    );
    peer.abort();
    let _ = peer.await;
    // Shutdown also ends an in-flight exchange rather than waiting for its deadline.
    resources.handles.lifecycle.request_stop();
    let deadline = tokio::time::Instant::now() + ACCOUNT_REQUEST_TIMEOUT;
    let error = bounded_remote::<()>(&caller, deadline, std::future::pending())
        .await
        .unwrap_err();
    assert!(error.to_string().contains("runtime stopped"));
}

#[tokio::test]
async fn invalid_credentials_and_stale_revisions_release_the_original() {
    use super::late_authorization_tests::{catalog_server, credential_edit, fixture};
    let (_root, resources, caller, _) = fixture().await;
    let database = &resources.store.database;
    let mut invalid = credential_edit("http://127.0.0.1:1", "invalid-json", "x", "label", None);
    invalid.credential = "not JSON".into();
    let error = connect_account(database, &resources.credentials, "owner", &invalid, &caller)
        .await
        .err()
        .unwrap();
    assert!(error.is::<AccountRefused>());
    assert_eq!(
        account_operation_status(database, "owner", "credential-edit:invalid-json")
            .await
            .unwrap()
            .status,
        "failed"
    );
    assert!(pending_account_operations(database, "owner")
        .await
        .unwrap()
        .operations
        .is_empty());
    assert!(provider_queries::account(database, "custom", "owned")
        .await
        .unwrap()
        .is_none());
    let (url, server) = catalog_server(1).await;
    let corrected = credential_edit(&url, "corrected", "correct-key", "label", None);
    let connected = connect_account(
        database,
        &resources.credentials,
        "owner",
        &corrected,
        &caller,
    )
    .await
    .unwrap();
    assert!(connected.credential_present);
    let stale = credential_edit(
        &url,
        "stale-edit",
        "correct-key",
        "label",
        Some(connected.revision.unwrap() - 1),
    );
    let error = connect_account(database, &resources.credentials, "owner", &stale, &caller)
        .await
        .err()
        .unwrap();
    assert!(error.is::<AccountRefused>());
    assert!(pending_account_operations(database, "owner")
        .await
        .unwrap()
        .operations
        .is_empty());
    server.await.unwrap();
    resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await;
    drop((resources, caller));
}

#[test]
fn accepts_only_the_matching_loopback_oauth_redirect() {
    let authorization = "https://example.com/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A54545%2Fcallback&state=secret";
    assert!(validated_loopback_callback(
        authorization,
        "http://localhost:54545/callback?code=ok&state=secret"
    )
    .is_ok());
    assert!(validated_loopback_callback(
        authorization,
        "http://localhost:54546/callback?code=ok&state=secret"
    )
    .is_err());
    assert!(validated_loopback_callback(
        authorization,
        "http://localhost:54545/callback?code=ok&state=wrong"
    )
    .is_err());
}

/// The sign-in's callback address on 127.0.0.1 and its `state`.
fn browser_callback(attempt: &OAuthAttemptView) -> (url::Url, String) {
    let authorization = url::Url::parse(attempt.verification_uri.as_ref().unwrap()).unwrap();
    let query = authorization
        .query_pairs()
        .collect::<std::collections::HashMap<_, _>>();
    let mut callback = url::Url::parse(query.get("redirect_uri").unwrap()).unwrap();
    assert_eq!(callback.host_str(), Some("localhost"));
    callback.set_host(Some("127.0.0.1")).unwrap();
    (callback, query.get("state").unwrap().to_string())
}

async fn reject_browser_sign_in(
    resources: &crate::resources::RuntimeResources,
    attempt: &OAuthAttemptView,
) {
    let (mut callback, state) = browser_callback(attempt);
    callback
        .query_pairs_mut()
        .append_pair("state", &state)
        .append_pair("error", "access_denied");
    reqwest::get(callback).await.unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while resources.handles.lifecycle.outstanding() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

async fn start_browser(
    resources: &crate::resources::RuntimeResources,
    caller: &AuthenticatedCaller,
    id: &str,
) -> anyhow::Result<OAuthAttemptView> {
    start_oauth(
        &resources.store.database,
        &resources.credentials,
        resources.credentials.operations().clone(),
        "owner",
        OAuthStartIntent {
            provider_id: "openai".into(),
            method: "codex_signin".into(),
            attempt_id: id.into(),
            flow: OAuthFlow::Browser,
            target: None,
        },
        caller.clone(),
    )
    .await
}

async fn pending_ids(resources: &crate::resources::RuntimeResources) -> Vec<String> {
    pending_account_operations(&resources.store.database, "owner")
        .await
        .unwrap()
        .operations
        .into_iter()
        .map(|operation| operation.id)
        .collect()
}

async fn wait_for_live_sign_ins(resources: &crate::resources::RuntimeResources, count: usize) {
    tokio::time::timeout(Duration::from_secs(15), async {
        while resources.handles.lifecycle.outstanding() != count {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .expect("sign-in tasks did not settle");
}

#[tokio::test]
async fn a_new_sign_in_replaces_an_abandoned_one_and_a_denied_one_can_be_retried() {
    let _browser = BROWSER_SIGN_IN.lock().await;
    let (_root, resources, caller, _) = super::late_authorization_tests::fixture().await;
    let database = &resources.store.database;
    let first = start_browser(&resources, &caller, "oauth-first")
        .await
        .unwrap();
    assert_eq!(first.status, "browser_authorization_required");
    assert_eq!(pending_ids(&resources).await, ["oauth-first"]);

    // The browser tab was closed: nobody ever calls back. Starting again replaces it.
    let next = start_browser(&resources, &caller, "oauth-next")
        .await
        .unwrap();
    assert_eq!(next.status, "browser_authorization_required");
    let replaced = oauth_status(database, "owner", "oauth-first")
        .await
        .unwrap();
    assert_eq!(replaced.status, "failed");
    assert!(replaced.error.unwrap().contains("replaced"));
    assert_eq!(pending_ids(&resources).await, ["oauth-next"]);
    wait_for_live_sign_ins(&resources, 1).await;
    assert!(
        start_browser(&resources, &caller, "oauth-first")
            .await
            .is_err(),
        "an attempt id is never reused"
    );
    assert_eq!(
        oauth_status(database, "owner", "oauth-first")
            .await
            .unwrap()
            .status,
        "failed"
    );

    // Browser pre-connects, favicon requests and look-alike callbacks do not end it.
    let (callback, state) = browser_callback(&next);
    let _pre_connect =
        tokio::net::TcpStream::connect((callback.host_str().unwrap(), callback.port().unwrap()))
            .await
            .unwrap();
    let mut favicon = callback.clone();
    favicon.set_path("/favicon.ico");
    let mut mismatched = callback.clone();
    mismatched
        .query_pairs_mut()
        .append_pair("state", "not-this-sign-in")
        .append_pair("code", "stolen");
    let mut denied_elsewhere = callback.clone();
    denied_elsewhere
        .query_pairs_mut()
        .append_pair("state", "not-this-sign-in")
        .append_pair("error", "access_denied");
    for (url, status) in [
        (favicon, 400),
        (callback.clone(), 400),
        (mismatched, 400),
        (denied_elsewhere, 400),
    ] {
        assert_eq!(reqwest::get(url).await.unwrap().status(), status);
    }
    let mut no_code = callback.clone();
    no_code.query_pairs_mut().append_pair("state", &state);
    assert_eq!(reqwest::get(no_code).await.unwrap().status(), 400);
    let still_waiting = oauth_status(database, "owner", "oauth-next").await.unwrap();
    assert_eq!(still_waiting.status, "browser_authorization_required");
    assert_eq!(pending_ids(&resources).await, ["oauth-next"]);

    // The provider reports the sign-in denied: it ends as failed, not unknown.
    reject_browser_sign_in(&resources, &next).await;
    let denied = oauth_status(database, "owner", "oauth-next").await.unwrap();
    assert_eq!(denied.status, "failed");
    assert!(denied.error.unwrap().starts_with("The sign-in failed"));
    assert!(pending_ids(&resources).await.is_empty());
    let third = start_browser(&resources, &caller, "oauth-third")
        .await
        .unwrap();
    assert_eq!(third.status, "browser_authorization_required");
    reject_browser_sign_in(&resources, &third).await;

    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop((resources, caller));
}

#[tokio::test]
async fn an_expired_device_code_ends_the_attempt_and_a_new_sign_in_can_start() {
    let _browser = BROWSER_SIGN_IN.lock().await;
    let (_root, resources, caller, _) = super::late_authorization_tests::fixture().await;
    let database = &resources.store.database;
    // Codex's device-code endpoints are fixed https URLs, so the code is made to
    // run out by settling the way the owned task does when its wait ends.
    let mut attempt = crate::providers::accounts::ConnectionAttempt {
        method: String::new(),
        id: "oauth-device".into(),
        provider_id: "openai".into(),
        account_id: None,
        auth_kind: "oauth".into(),
        status: "outcome_unknown".into(),
        verification_uri: None,
        user_code: None,
        expires_at: None,
        error: None,
    };
    account_effects::accept_oauth(database, "owner", &attempt, now())
        .await
        .unwrap();
    attempt.status = "device_code_required".into();
    attempt.verification_uri = Some("https://auth.openai.com/codex/device".into());
    attempt.user_code = Some("ABCD-EFGH".into());
    attempt.expires_at = Some(now() - 60);
    account_effects::settle(database, "owner", &attempt, now())
        .await
        .unwrap();
    assert_eq!(pending_ids(&resources).await, ["oauth-device"]);
    let mut changes = database.signals().subscribe();

    oauth::ended(
        &mut attempt,
        &anyhow::anyhow!("device authorization expired"),
    );
    account_effects::settle(database, "owner", &attempt, now())
        .await
        .unwrap();
    let view = oauth_status(database, "owner", "oauth-device")
        .await
        .unwrap();
    let change = changes.try_recv().unwrap();
    assert_eq!(change.principal, "owner");
    assert_eq!(
        change.event,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Accounts
        }
    );
    assert!(changes.try_recv().is_err());
    assert_eq!(view.status, "expired");
    assert_eq!(
        view.error.as_deref(),
        Some("The sign-in code expired. Start again.")
    );
    assert!(view.user_code.is_none() && view.verification_uri.is_none());
    assert!(pending_ids(&resources).await.is_empty());

    let next = start_browser(&resources, &caller, "oauth-after-expiry")
        .await
        .unwrap();
    assert_eq!(next.status, "browser_authorization_required");
    assert_eq!(
        oauth_status(database, "owner", "oauth-device")
            .await
            .unwrap()
            .status,
        "expired",
        "starting again leaves an ended attempt as it was"
    );
    reject_browser_sign_in(&resources, &next).await;

    assert!(resources
        .handles
        .lifecycle
        .shutdown(Duration::from_secs(1))
        .await
        .clean());
    drop((resources, caller));
}

#[tokio::test]
async fn sign_ins_left_open_by_the_last_run_end_when_the_runtime_starts() {
    let (_root, resources, caller, _) = super::late_authorization_tests::fixture().await;
    let database = &resources.store.database;
    let attempt = crate::providers::accounts::ConnectionAttempt {
        method: String::new(),
        id: "oauth-left-open".into(),
        provider_id: "openai".into(),
        account_id: None,
        auth_kind: "oauth".into(),
        status: "outcome_unknown".into(),
        verification_uri: None,
        user_code: None,
        expires_at: None,
        error: None,
    };
    account_effects::accept_oauth(database, "owner", &attempt, now())
        .await
        .unwrap();
    assert_eq!(pending_ids(&resources).await, ["oauth-left-open"]);
    let mut changes = database.signals().subscribe();
    assert_eq!(end_unfinished_oauth(database).await.unwrap(), 1);
    let change = changes.try_recv().unwrap();
    assert_eq!(change.principal, "owner");
    assert_eq!(
        change.event,
        kanto_contracts::events::AppEvent::DataChanged {
            domain: kanto_contracts::events::ChangeDomain::Accounts
        }
    );
    assert!(changes.try_recv().is_err());
    let view = oauth_status(database, "owner", "oauth-left-open")
        .await
        .unwrap();
    assert_eq!(view.status, "failed");
    assert!(view.error.unwrap().contains("Start again"));
    assert!(pending_ids(&resources).await.is_empty());
    drop(caller);
    drop(resources);
}

#[test]
fn sign_in_without_a_method_uses_the_only_sign_in_or_asks() {
    use super::oauth::sign_in_method;
    // The web, desktop and phone apps send no method.
    assert_eq!(sign_in_method("openai", "").unwrap(), "codex_signin");
    assert_eq!(sign_in_method("github_copilot", "").unwrap(), "signin");
    assert_eq!(
        sign_in_method("google", "").unwrap_err().to_string(),
        "Choose how to connect."
    );
    assert!(sign_in_method("deepseek", "").is_err());
    assert_eq!(
        sign_in_method("google", "gemini_signin").unwrap(),
        "gemini_signin"
    );
}
