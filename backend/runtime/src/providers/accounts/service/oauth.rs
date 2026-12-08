//! One lifecycle-owned Effect carries OAuth start AND completion. Losing the
//! HTTP response does not detach a second, unregistered credential writer.
use super::*;
use crate::credentials::service::SavedSecret;
use crate::providers::{
    accounts::{ConnectionAttempt, ProviderAccount},
    data::AdapterClient,
    OAuthConnection, OAuthDeviceAuthorization,
};
use kanto_contracts::providers::accounts::{OAuthFlow, OAuthStartIntent};
use std::{sync::Arc, time::Duration};

pub async fn start_oauth(
    database: &Database,
    custody: &CredentialCustody,
    operation: Arc<tokio::sync::Mutex<()>>,
    principal: &str,
    intent: OAuthStartIntent,
    caller: AuthenticatedCaller,
) -> anyhow::Result<OAuthAttemptView> {
    let OAuthStartIntent {
        provider_id: provider,
        method,
        attempt_id,
        flow,
        target,
    } = intent;
    // Identity is retained by the client BEFORE submission, including lost ACK.
    effect_id("oauth", &attempt_id)?;
    anyhow::ensure!(
        Arc::ptr_eq(custody.operations(), &operation),
        "OAuth custody owner mismatch."
    );
    let method = sign_in_method(&provider, &method)?;
    let admission = caller
        .admit_for(database, principal, custody)
        .await
        .map_err(|_| AccountRefused("Could not start provider sign-in. Try again.".into()))?;
    let owner = caller.owner().clone();
    let (database, custody, principal) = (database.clone(), custody.clone(), principal.to_owned());
    let (reply, receive) = tokio::sync::oneshot::channel();
    owner.spawn(OwnedWork::Effect, None, async move {
        let _admission = admission;
        let expected_revision = target.as_ref().map(|target| target.expected_revision);
        let mut attempt = ConnectionAttempt { id: attempt_id, provider_id: provider, method, account_id: target.map(|target| target.account_id),
            auth_kind: "oauth".into(), status: "outcome_unknown".into(), verification_uri: None,
            user_code: None, expires_at: None, error: None };
        // A start refused before acceptance (a repeated attempt id, a stopped
        // runtime) must not touch the accepted row, so it only answers the caller.
        let accepted = async {
            caller.verify().await?;
            let adapter = oauth_adapter(&attempt.provider_id, &attempt.method)
                .ok_or_else(|| anyhow::anyhow!("This connection does not sign in."))?;
            anyhow::ensure!(adapter.method_spec().is_some_and(|method| method.auth.supports_oauth_flow(flow)), "This provider does not support the selected sign-in flow.");
            accept_sign_in(&database, &principal, &attempt, expected_revision, &caller).await?;
            Ok::<_, anyhow::Error>(adapter)
        }.await;
        let adapter = match accepted {
            Ok(adapter) => adapter,
            Err(error) => {
                let _ = reply.send(Err(error));
                return;
            }
        };
        let start = async {
            // Proxy/UA capture may resolve custody. Never capture under its lock.
            // A capture stuck behind a long refresh still ends with the runtime, a
            // replacement, or a bound. It holds no lock while it waits.
            let client = tokio::select! {
                biased;
                _ = caller.owner().wait_for_stop() => anyhow::bail!("Runtime stopped during provider sign-in."),
                _ = replaced(&database, &attempt.id) => anyhow::bail!("A newer sign-in replaced this one."),
                value = tokio::time::timeout(Duration::from_secs(10), network::oauth(&database, &custody, &principal, adapter, &attempt, &caller)) => {
                    value.map_err(|_| anyhow::anyhow!("Account egress could not be captured in time. Try again."))??
                }
            };
            // The sign-in this one replaced stops within seconds; wait for it.
            let oauth = custody.lock_oauth(&principal, &attempt.provider_id).await?;
            // A sign-in replaced while it waited for the lock must not open a callback port.
            client.authorize_dispatch().await?;
            caller.verify().await?;
            let authorization = tokio::select! {
                biased;
                _ = caller.owner().wait_for_stop() => anyhow::bail!("Runtime stopped during provider sign-in."),
                _ = replaced(&database, &attempt.id) => anyhow::bail!("A newer sign-in replaced this one."),
                value = tokio::time::timeout(Duration::from_secs(60), adapter.start_oauth_flow(&client, None, flow)) => value??,
            };
            let started = StartedSignIn {
                adapter,
                authorization: authorization.clone(),
                _oauth: oauth,
            };
            let recorded: anyhow::Result<()> = async {
                caller.verify().await?;
                own_oauth(&database, &principal, &attempt.id).await?;
                let verification_uri = verification_url(&attempt.provider_id, &authorization.verification_uri)
                    .ok_or_else(|| anyhow::anyhow!("The provider returned an invalid sign-in address."))?;
                attempt.status = match flow { OAuthFlow::Browser => "browser_authorization_required", OAuthFlow::DeviceCode => "device_code_required" }.into();
                attempt.verification_uri = Some(verification_uri.into());
                attempt.user_code = Some(authorization.user_code.clone());
                attempt.expires_at = Some(now().saturating_add(i64::try_from(authorization.expires_in_seconds)?));
                account_effects::settle(&database, &principal, &attempt, now()).await
            }
            .await;
            // An error here drops `started`, which abandons the flow it started.
            recorded?;
            Ok::<_, anyhow::Error>((started, client))
        }.await;
        match start {
            Ok((started, client)) => {
                // Public ACK follows committed authorization metadata. Completion
                // keeps this same task/admission even when receiver is gone.
                let _ = reply.send(Ok(oauth_attempt_view(attempt.clone())));
                // A completed sign-in settles its own receipt in the transaction that
                // publishes the account, so only a failure is settled here.
                if let Err(error) = finish(&database, &custody, &principal, &attempt, started.authorization.clone(), client, &caller).await {
                    ended(&mut attempt, &error);
                    // The ACK already returned and this task is detached, so logging is the only
                    // surface. The update only matches a sign-in that is still unfinished; one a
                    // newer sign-in replaced is already ended.
                    if let Err(error) = account_effects::settle(&database, &principal, &attempt, now()).await {
                        tracing::warn!(
                            %error,
                            attempt_id = %attempt.id,
                            provider_id = %attempt.provider_id,
                            "OAuth sign-in outcome was not recorded; the attempt keeps its last committed status"
                        );
                    }
                }
            },
            Err(error) => {
                ended(&mut attempt, &error);
                let _ = account_effects::settle(&database, &principal, &attempt, now()).await;
                let _ = reply.send(Err(error));
            },
        }
    }).ok_or_else(|| AccountRefused("Provider runtime stopped before sign-in dispatch.".into()))?;
    receive.await.map_err(|_| {
        anyhow::anyhow!("Provider sign-in ACK unavailable; inspect the retained attempt.")
    })?
}

pub(super) fn verification_url(provider: &str, raw: &str) -> Option<url::Url> {
    let host = match provider {
        "alibaba" => "chat.qwen.ai",
        "claude" => "claude.ai",
        "github_copilot" => "github.com",
        "google" => "accounts.google.com",
        "moonshotai" => "auth.kimi.com",
        "openai" => "auth.openai.com",
        "xai" => "auth.x.ai",
        _ => return None,
    };
    let url = url::Url::parse(raw).ok()?;
    (url.scheme() == "https"
        && url.host_str() == Some(host)
        && url.port().is_none()
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

async fn accept_sign_in(
    database: &Database,
    principal: &str,
    attempt: &ConnectionAttempt,
    expected_revision: Option<i64>,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    account_effects::accept_oauth_in(&mut tx, principal, attempt, expected_revision, now()).await?;
    tx.commit().await
}

/// A sign-in that did not finish ends as expired or failed, with a message the
/// user can act on, so they can start another.
pub(super) fn ended(attempt: &mut ConnectionAttempt, error: &anyhow::Error) {
    // The provider gives up at the expiry time; the stored time is taken just after.
    let expired = attempt.expires_at.is_some_and(|at| now() + 5 >= at);
    let what = if attempt
        .user_code
        .as_deref()
        .is_some_and(|code| !code.is_empty())
    {
        "code"
    } else {
        "link"
    };
    attempt.error = Some(if expired {
        format!("The sign-in {what} expired. Start again.")
    } else {
        format!("The sign-in failed: {error}. Start again.")
    });
    attempt.status = if expired { "expired" } else { "failed" }.into();
    attempt.verification_uri = None;
    attempt.user_code = None;
    attempt.expires_at = None;
}

/// Resolves once a newer sign-in has replaced this one. Otherwise the wait for
/// the user would run to its own expiry, holding the browser callback port.
async fn replaced(database: &Database, id: &str) {
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        if let Ok(attempt) = provider_queries::connection_attempt(database, id).await {
            if !attempt.is_some_and(|attempt| attempt.unfinished()) {
                return;
            }
        }
    }
}

/// A started browser or device sign-in that nothing has finished. Dropping it
/// abandons the flow, so an error, a cancelled task or a completion future that
/// never ran all release what the adapter holds for it.
struct StartedSignIn {
    adapter: &'static dyn crate::providers::adapter::ProviderAdapter,
    authorization: OAuthDeviceAuthorization,
    // Drop abandons the flow before this releases the sign-in lock.
    _oauth: tokio::sync::OwnedMutexGuard<()>,
}

impl Drop for StartedSignIn {
    fn drop(&mut self) {
        self.adapter.abandon_oauth_flow(&self.authorization);
    }
}

async fn finish(
    database: &Database,
    custody: &CredentialCustody,
    principal: &str,
    attempt: &ConnectionAttempt,
    authorization: OAuthDeviceAuthorization,
    client: AdapterClient,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<()> {
    caller.require_resources(database, principal, custody)?;
    let adapter = oauth_adapter(&attempt.provider_id, &attempt.method)
        .ok_or_else(|| anyhow::anyhow!("Provider is not registered."))?;
    client.authorize_dispatch().await?;
    // What can be checked without the provider is checked before it consumes the
    // one-time authorization.
    if attempt.account_id.is_none() {
        ensure_new_identity(database, &attempt.id).await?;
    }
    let received = Arc::new(Mutex::new(None));
    let client = client.with_token_received(save_token_callback(received.clone()));
    let expires_at = attempt
        .expires_at
        .ok_or_else(|| anyhow::anyhow!("OAuth authorization has no expiry."))?;
    let timeout = completion_timeout(expires_at, now());
    let connection = tokio::select! {
        biased;
        _ = caller.owner().wait_for_stop() => anyhow::bail!("Runtime stopped during provider sign-in."),
        _ = replaced(database, &attempt.id) => anyhow::bail!("A newer sign-in replaced this one."),
        value = tokio::time::timeout(timeout, adapter.finish_oauth(&client, authorization)) => value??,
    };
    // The early token is held in memory only. Neither it nor the final
    // credential replaces the account's credential until the SQLite commit.
    let _early = received
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    // The final credential includes discovery fields that the early token
    // callback may not yet have known (for example Gemini's project).
    let saved = crate::credentials::service::save_credential(&connection.credential);
    client.authorize_dispatch().await?;
    publish_connection(
        database,
        custody,
        principal,
        attempt,
        &connection,
        &saved,
        caller,
    )
    .await?;
    Ok(())
}

fn completion_timeout(expires_at: i64, now: i64) -> Duration {
    // Keep the displayed approval window, plus a minute for exchange and discovery.
    Duration::from_secs((expires_at.saturating_sub(now).max(0) as u64).saturating_add(60))
}

#[cfg(test)]
mod tests {
    use super::super::late_authorization_tests::fixture;
    use super::*;
    use crate::resources::RuntimeResources;

    #[test]
    fn verification_urls_allow_shipped_sign_in_hosts_only() {
        for (provider, address) in [
            ("alibaba", "https://chat.qwen.ai/authorize?user_code=CODE"),
            ("claude", "https://claude.ai/oauth/authorize"),
            ("github_copilot", "https://github.com/login/device"),
            ("google", "https://accounts.google.com/o/oauth2/v2/auth"),
            ("moonshotai", "https://auth.kimi.com/device?user_code=CODE"),
            ("openai", "https://auth.openai.com/codex/device"),
            ("xai", "https://auth.x.ai/device?user_code=CODE"),
        ] {
            assert_eq!(
                verification_url(provider, address).unwrap().as_str(),
                address
            );
        }
        for address in [
            "javascript:void(0)",
            "http://chat.qwen.ai/authorize",
            "https://github.com/login/device",
            "https://chat.qwen.ai.example.test/authorize",
            "https://user:pass@chat.qwen.ai/authorize",
            "https://chat.qwen.ai:444/authorize",
            "not an address",
        ] {
            assert!(verification_url("alibaba", address).is_none(), "{address}");
        }
    }

    fn bound_attempt(id: &str) -> ConnectionAttempt {
        ConnectionAttempt {
            id: id.into(),
            provider_id: "openai".into(),
            method: "codex_signin".into(),
            account_id: Some("original".into()),
            auth_kind: "oauth".into(),
            status: "outcome_unknown".into(),
            verification_uri: None,
            user_code: None,
            expires_at: None,
            error: None,
        }
    }

    async fn existing_account(resources: &RuntimeResources) {
        let db = &resources.store.database;
        let mut tx = db.write_transaction().await.unwrap();
        let account = ProviderAccount {
            id: "original".into(),
            provider_id: "openai".into(),
            method: "codex_signin".into(),
            region: String::new(),
            label: "My account".into(),
            enabled: false,
            credential_present: true,
        };
        provider_queries::reserve_account_in(&mut tx, "owner", &account, now())
            .await
            .unwrap();
        provider_queries::set_credential_in(&mut tx, "original", "old", now())
            .await
            .unwrap();
        tx.commit().await.unwrap();
    }

    async fn complete(
        resources: &RuntimeResources,
        caller: &AuthenticatedCaller,
        attempt: &ConnectionAttempt,
    ) -> anyhow::Result<()> {
        let connection = OAuthConnection {
            credential: "new".into(),
            account_label: "Provider label".into(),
            remote: crate::providers::ProviderRemoteState {
                models: vec![],
                subscription_quota: crate::providers::quota::Status::Unavailable,
                payg: crate::providers::payg::Status::Unavailable,
                account_label: None,
                updated_credential: None,
                codex_usage: None,
            },
        };
        let saved = crate::credentials::service::save_credential(&connection.credential);
        publish_connection(
            &resources.store.database,
            &resources.credentials,
            "owner",
            attempt,
            &connection,
            &saved,
            caller,
        )
        .await
    }

    #[tokio::test]
    async fn reauthorization_binds_the_matching_account_and_settles_once() {
        let (_root, resources, caller, _) = fixture().await;
        existing_account(&resources).await;
        let db = &resources.store.database;
        let observation = Observation {
            model_revision: 0,
            models: vec![],
            usage: kanto_contracts::providers::usage::ProviderUsage {
                subscription_quota: crate::providers::quota::Status::Unavailable,
                payg: crate::providers::payg::Status::Unavailable,
            },
            cached_at: 1,
            account_label: None,
        };
        publish_observation(db, "owner", "openai", "original", &observation)
            .await
            .unwrap();
        let attempt = bound_attempt("retained");
        accept_sign_in(db, "owner", &attempt, Some(1), &caller)
            .await
            .unwrap();
        assert!(accept_sign_in(db, "owner", &attempt, Some(1), &caller)
            .await
            .is_err());
        let accepted = oauth_status(db, "owner", &attempt.id).await.unwrap();
        assert_eq!(
            (accepted.status.as_str(), accepted.account_id.as_deref()),
            ("outcome_unknown", Some("original"))
        );
        let mut unbound = attempt.clone();
        unbound.account_id = None;
        assert!(complete(&resources, &caller, &unbound).await.is_err());
        complete(&resources, &caller, &attempt).await.unwrap();
        assert!(complete(&resources, &caller, &attempt).await.is_err());
        let receipt = oauth_status(db, "owner", &attempt.id).await.unwrap();
        assert_eq!(
            (receipt.status.as_str(), receipt.account_id.as_deref()),
            ("connected", Some("original"))
        );
        let accounts = provider_queries::list_accounts(db, "openai").await.unwrap();
        assert_eq!(accounts.len(), 1);
        assert_eq!(
            (accounts[0].label.as_str(), accounts[0].enabled),
            ("My account", false)
        );
        assert_eq!(
            provider_queries::credential_blob(db, "original")
                .await
                .unwrap()
                .as_deref(),
            Some("new")
        );
        let (revision, model_revision, _) =
            provider_queries::account_observation_payload(db, "owner", "original")
                .await
                .unwrap()
                .unwrap();
        assert_eq!(revision, 2);
        assert_eq!(
            model_revision, 2,
            "a new sign-in invalidates unchanged models"
        );
        drop((resources, caller));
    }

    #[tokio::test]
    async fn reauthorization_keeps_credentials_when_refused_cancelled_replaced_or_interrupted() {
        let (_root, resources, caller, _) = fixture().await;
        existing_account(&resources).await;
        let db = &resources.store.database;
        let mut wrong_method = bound_attempt("wrong-method");
        wrong_method.method = "api_key".into();
        let stale = bound_attempt("stale");
        crate::storage::db::test_support::seed_user(db, "other").await;
        let other = crate::identity::caller::test_support::caller(&resources, "other")
            .await
            .unwrap();
        assert!(accept_sign_in(db, "other", &stale, Some(0), &other)
            .await
            .is_err());
        drop(other);
        for (attempt, revision) in [(&wrong_method, 0), (&stale, 1)] {
            assert!(
                accept_sign_in(db, "owner", attempt, Some(revision), &caller)
                    .await
                    .is_err()
            );
            assert!(provider_queries::connection_attempt(db, &attempt.id)
                .await
                .unwrap()
                .is_none());
        }

        let mut cancelled = bound_attempt("cancelled");
        accept_sign_in(db, "owner", &cancelled, Some(0), &caller)
            .await
            .unwrap();
        provider_queries::advance_account_epoch(db, "owner", "original")
            .await
            .unwrap();
        assert!(complete(&resources, &caller, &cancelled).await.is_err());
        ended(&mut cancelled, &anyhow::anyhow!("approval cancelled"));
        account_effects::settle(db, "owner", &cancelled, now())
            .await
            .unwrap();
        assert!(complete(&resources, &caller, &cancelled).await.is_err());

        let replaced = bound_attempt("replaced");
        let interrupted = bound_attempt("interrupted");
        accept_sign_in(db, "owner", &replaced, Some(1), &caller)
            .await
            .unwrap();
        accept_sign_in(db, "owner", &interrupted, Some(1), &caller)
            .await
            .unwrap();
        assert!(complete(&resources, &caller, &replaced).await.is_err());
        assert_eq!(end_unfinished_oauth(db).await.unwrap(), 1);
        assert!(complete(&resources, &caller, &interrupted).await.is_err());

        assert_eq!(
            provider_queries::credential_blob(db, "original")
                .await
                .unwrap()
                .as_deref(),
            Some("old")
        );
        assert_eq!(
            provider_queries::list_accounts(db, "openai")
                .await
                .unwrap()
                .len(),
            1
        );
        drop((resources, caller));
    }

    #[tokio::test(start_paused = true)]
    async fn completion_waits_through_the_displayed_device_code_lifetime() {
        let lifetime = 30 * 60;
        let timeout = completion_timeout(100 + lifetime, 100);
        assert_eq!(timeout, Duration::from_secs(lifetime as u64 + 60));
        let approved = tokio::time::timeout(timeout, async {
            tokio::time::sleep(Duration::from_secs(16 * 60)).await;
            "connected"
        })
        .await
        .unwrap();
        assert_eq!(approved, "connected");
        assert_eq!(
            completion_timeout(100 + lifetime, 100 + 10 * 60),
            Duration::from_secs(21 * 60)
        );
    }
}

/// A sign-in creates its account under the attempt's id, which must be free.
async fn ensure_new_identity(database: &Database, id: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        provider_queries::account_by_id(database, id)
            .await?
            .is_none(),
        "OAuth account identity already exists."
    );
    provider_queries::ensure_account_id_available(database, id).await
}

/// Publish a completed sign-in under the target account's lock. The accepted
/// binding and revision, credential, observation and receipt settle together.
pub(super) async fn publish_connection(
    database: &Database,
    custody: &CredentialCustody,
    principal: &str,
    attempt: &ConnectionAttempt,
    connection: &OAuthConnection,
    saved: &SavedSecret,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<()> {
    let id = attempt.account_id.as_deref().unwrap_or(&attempt.id);
    let _refresh = custody.try_lock_account(id)?;
    let observation = Observation::from_remote(&attempt.provider_id, &connection.remote, now())?;
    let mut connected = attempt.clone();
    connected.account_id = Some(id.to_owned());
    connected.status = "connected".into();
    connected.verification_uri = None;
    connected.user_code = None;
    connected.expires_at = None;

    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    if attempt.account_id.is_none() {
        anyhow::ensure!(
            !connection.account_label.trim().is_empty() && connection.account_label.len() <= 512,
            "Provider account label is unavailable or exceeds the supported bound."
        );
        let account = ProviderAccount {
            region: String::new(),
            method: attempt.method.clone(),
            id: id.to_owned(),
            provider_id: attempt.provider_id.clone(),
            label: connection.account_label.clone(),
            enabled: true,
            credential_present: false,
        };
        provider_queries::reserve_account_in(&mut tx, principal, &account, now()).await?;
    }
    // Check the accepted revision before publication advances it.
    account_effects::settle_in(&mut tx, principal, &connected, now()).await?;
    saved.swap_in(&mut tx, id, now()).await?;
    publish_observation_in(
        &mut tx,
        principal,
        id,
        &observation,
        attempt.account_id.is_some(),
        connection
            .remote
            .codex_usage
            .as_ref()
            .map(|fact| (attempt.provider_id.as_str(), fact)),
    )
    .await?;
    tx.commit().await
}

/// The method a sign-in starts with. Apps that never ask which method to use send
/// none; that works when the company has exactly one way to sign in.
pub(super) fn sign_in_method(provider: &str, method: &str) -> anyhow::Result<String> {
    if !method.is_empty() {
        return Ok(method.to_owned());
    }
    let spec = kanto_contracts::providers::inventory::find_provider(provider)
        .ok_or_else(|| anyhow::anyhow!("Unknown provider."))?;
    let mut sign_ins = spec.methods.iter().filter(|method| {
        matches!(
            method.auth,
            kanto_contracts::providers::metadata::AuthType::OAuth { .. }
        )
    });
    match (sign_ins.next(), sign_ins.next()) {
        (Some(only), None) => Ok(only.id.to_owned()),
        (None, _) => anyhow::bail!("This provider does not sign in."),
        _ => anyhow::bail!("Choose how to connect."),
    }
}

/// The adapter for a connection method that signs in. An empty method is the default.
fn oauth_adapter(
    provider: &str,
    method: &str,
) -> Option<&'static dyn crate::providers::ProviderAdapter> {
    let spec = kanto_contracts::providers::inventory::find_provider(provider)?;
    let method = spec.method(method)?;
    matches!(
        method.auth,
        kanto_contracts::providers::metadata::AuthType::OAuth { .. }
    )
    .then(|| crate::providers::adapters::find_adapter(provider, method.id))
    .flatten()
}
