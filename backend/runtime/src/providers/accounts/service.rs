//! Provider account lifecycle: connect, refresh and observation publication.
//! The API keeps the handlers, principal checks and `ServerFnError` mapping.
use crate::credentials::CredentialCustody;
mod network;
use crate::credentials::service::{keep_saved, save_credential, SavedSecret};
use crate::identity::caller::AuthenticatedCaller;
use crate::providers::accounts::observation::{self, Observation};
use crate::resources::OwnedWork;
use crate::storage::db::queries::providers::account_effects;
pub use crate::storage::db::queries::providers::account_effects::AccountRevisionConflict;
use crate::storage::db::{queries::providers as provider_queries, Database, Transaction};
use futures_util::FutureExt as _;
use kanto_contracts::providers::accounts::{
    ConnectProviderAccountRequest, OAuthAttemptView, ProviderAccountView,
};
use kanto_contracts::providers::usage::ProviderUsageView;
use std::sync::{Arc, Mutex};

#[derive(Debug)]
pub struct AccountRefused(pub String);

impl std::fmt::Display for AccountRefused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for AccountRefused {}

async fn account_result<T>(
    database: &Database,
    attempt_id: &str,
    refuse_without_receipt: bool,
    result: anyhow::Result<T>,
) -> anyhow::Result<T> {
    match result {
        Err(error) if !error.is::<AccountRefused>() => {
            let attempt = provider_queries::connection_attempt(database, attempt_id).await?;
            if attempt
                .as_ref()
                .map_or(refuse_without_receipt, |a| a.status == "failed")
            {
                if error.to_string().contains("in progress") {
                    return Err(AccountRefused("A provider credential operation is in progress. Wait for it to finish and try again.".into()).into());
                }
                let message = error.downcast_ref::<crate::providers::discovery::CredentialRejected>()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| attempt.and_then(|a| a.error).unwrap_or_else(||
                        "The account changed or its settings are invalid. Reload the account and check your input.".into()));
                Err(AccountRefused(message).into())
            } else {
                Err(error)
            }
        }
        result => result,
    }
}

fn account_failure_reason(error: &anyhow::Error, otherwise: &str) -> String {
    error
        .downcast_ref::<crate::providers::discovery::CredentialRejected>()
        .map(ToString::to_string)
        .or_else(|| {
            error
                .downcast_ref::<crate::providers::discovery::DiscoveryFailure>()
                .map(ToString::to_string)
        })
        .or_else(|| error.downcast_ref::<Unconfirmed>().map(ToString::to_string))
        .unwrap_or_else(|| otherwise.into())
}

async fn discover(
    adapter: &dyn crate::providers::ProviderAdapter,
    client: &mut crate::providers::data::AdapterClient,
    credential: &str,
    caller: &AuthenticatedCaller,
    region: &str,
) -> anyhow::Result<crate::providers::ProviderRemoteState> {
    let deadline = tokio::time::Instant::now() + ACCOUNT_REQUEST_TIMEOUT;
    client.set_operation_deadline(deadline);
    bounded_remote(
        caller,
        deadline,
        adapter.refresh_remote(client, credential, region),
    )
    .await
}

fn now() -> i64 {
    crate::storage::unix_timestamp().unwrap_or_default() as i64
}

const ACCOUNT_REQUEST_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// Bound the complete adapter exchange, including response bodies and discovery.
async fn bounded_remote<T>(
    caller: &AuthenticatedCaller,
    deadline: tokio::time::Instant,
    remote: impl std::future::Future<Output = anyhow::Result<T>>,
) -> anyhow::Result<T> {
    tokio::select! {
        result = tokio::time::timeout_at(deadline, remote) => match result {
            Ok(Err(error)) if !is_timeout(&error) => Err(error),
            Ok(Ok(value)) => Ok(value),
            // The adapter client's own request timeout means the same thing as ours.
            _ => Err(Unconfirmed("The provider didn't answer in 30 s").into()),
        },
        _ = caller.resources().handles.lifecycle.wait_for_stop() =>
            Err(Unconfirmed("Provider runtime stopped during the account request; outcome not confirmed.").into()),
    }
}

fn is_timeout(error: &anyhow::Error) -> bool {
    error.chain().any(|cause| {
        cause.is::<crate::configuration::network::http::RequestTimedOut>()
            || cause
                .downcast_ref::<reqwest::Error>()
                .is_some_and(reqwest::Error::is_timeout)
    })
}

/// A timeout or shutdown ended the exchange; the message is ours, so a failed
/// attempt can show it as is.
#[derive(Debug)]
struct Unconfirmed(&'static str);

impl std::fmt::Display for Unconfirmed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for Unconfirmed {}

fn save_token_callback(
    saved: Arc<Mutex<Option<SavedSecret>>>,
) -> impl Fn(String) -> futures_util::future::BoxFuture<'static, anyhow::Result<()>> + Send + Sync {
    move |credential| {
        let secret = crate::credentials::service::save_credential(&credential);
        *saved
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(secret);
        Box::pin(async { Ok(()) })
    }
}

/// Connect (or re-connect) one provider account: validate the credential against
/// the provider, reserve the identity, then commit the staged credential
/// with the metadata, observation and receipt in one transaction. Returns
/// the client-facing account view fields.
pub async fn connect_account(
    database: &Database,
    credentials: &CredentialCustody,
    principal: &str,
    request: &ConnectProviderAccountRequest,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<ProviderAccountView> {
    let admission = caller.admit_for(database, principal, credentials).await?;
    let owner = caller.owner().clone();
    let (database, credentials, principal, request, caller) = (
        database.clone(),
        credentials.clone(),
        principal.to_owned(),
        request.clone(),
        caller.clone(),
    );
    let task = owner
        .spawn(OwnedWork::Effect, None, async move {
            let _admission = admission;
            let result =
                connect_owned(&database, &credentials, &principal, &request, &caller).await;
            account_result(
                &database,
                &format!("credential-edit:{}", request.operation_id),
                // A new account's earlier request may still be about to accept this ID.
                !request.id.is_empty(),
                result,
            )
            .await
        })
        .ok_or_else(|| anyhow::anyhow!("Provider runtime stopped before connection dispatch."))?;
    task.await.map_err(|_| {
        anyhow::anyhow!("Connection outcome not confirmed; inspect the retained operation.")
    })?
}

async fn connect_owned(
    database: &Database,
    credentials: &CredentialCustody,
    principal: &str,
    request: &ConnectProviderAccountRequest,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<ProviderAccountView> {
    caller.verify().await?;
    let operation_id = request.operation_id.as_str();
    let expected_revision = request.expected_revision;
    let attempt_id = effect_id("credential-edit", operation_id)?;
    require_new_effect(database, principal, &attempt_id).await?;
    // New connections get authority-generated identities, not a frontend
    // account-count ID that concurrent clients could silently overwrite.
    let id = if request.id.is_empty() {
        format!("account-{:032x}", rand::random::<u128>())
    } else {
        request.id.clone()
    };
    let provider_id = request.provider_id.as_str();
    let label = request.label.as_str();
    let credential = request.credential.as_str();
    // The same invalid input cannot have been accepted by an earlier request.
    if id.len() > 256
        || provider_id.is_empty()
        || label.trim().is_empty()
        || label.len() > 512
        || credential.len() > 128 * 1024
    {
        return Err(AccountRefused(
            "Account/provider/label are required; limits are 256-byte ID, 512-byte label and 128 KiB credential.".into(),
        )
        .into());
    }
    let adapter = crate::providers::adapters::find_adapter(provider_id, &request.method)
        .ok_or_else(|| AccountRefused("Choose a connection method for this account.".into()))?;
    if credential.is_empty() && adapter.requires_credential() {
        return Err(AccountRefused("Sign in to use this connection method.".into()).into());
    }
    let method = adapter
        .spec()
        .method(&request.method)
        .expect("validated method");
    let region = resolved_region(method, &request.region)
        .map_err(|error| AccountRefused(error.to_string()))?;
    let existing = if provider_queries::account_by_id(database, &id)
        .await?
        .is_some()
    {
        Some(own_account(database, principal, provider_id, &id).await?)
    } else {
        provider_queries::ensure_account_id_available(database, &id).await?;
        None
    };
    observation::provider_principal(database, principal).await?;
    anyhow::ensure!(
        existing.is_some() == expected_revision.is_some(),
        "Existing account edits require its captured publication revision."
    );
    // Only this account is exclusive while discovery waits on the provider.
    // Refuse contention before accepting a new placeholder/operation.
    let _refresh = credentials.try_lock_account(&id)?;
    let mut account = replacement_metadata(&id, provider_id, label, &region, existing.as_ref());
    account.method = adapter
        .spec()
        .method(&request.method)
        .expect("validated method")
        .id
        .into();
    // Placeholder and retained intent commit atomically. A concurrent duplicate
    // operation cannot create an orphan second identity or replay validation.
    let mut accepted = None;
    if existing.is_none() {
        let attempt = pending_effect(&attempt_id, provider_id, &id, "credential_replacement");
        account_effects::accept_new_account(database, principal, &account, &attempt, now(), caller)
            .await?;
        accepted = Some(attempt);
    }
    let publication = provider_queries::publication_payload(database, principal, &id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Account revision unavailable."))?
        .0;
    anyhow::ensure!(
        expected_revision.is_none_or(|expected| expected == publication),
        "Account edit revision conflict; no provider request was sent."
    );
    let expected_revision = publication;
    let captured = match network::account(database, credentials, principal, adapter, &id).await {
        Ok(captured) => captured,
        Err(error) => {
            if let Some(attempt) = accepted.as_mut() {
                fail_connection(
                    database,
                    principal,
                    attempt,
                    Some(expected_revision),
                    "Check the account's network settings and try again. No provider request was sent.",
                )
                .await?;
            }
            return Err(error);
        }
    };
    // Claim ONCE under the existing serialized credential owner, BEFORE effect.
    // Journal contains no credential/hash. Unknown/lost ACK is inspect-only.
    caller.verify().await?;
    let mut attempt = match accepted {
        Some(attempt) => attempt,
        None => {
            begin_effect(
                database,
                principal,
                &attempt_id,
                provider_id,
                &id,
                "credential_replacement",
                caller,
            )
            .await?
        }
    };
    let received = Arc::new(Mutex::new(None));
    let mut client = network::guarded_account(
        captured,
        database,
        adapter,
        principal,
        &id,
        &attempt_id,
        expected_revision,
        caller,
    )
    .with_request_timeout(ACCOUNT_REQUEST_TIMEOUT)
    .with_token_received(save_token_callback(received.clone()));
    let remote = match discover(adapter, &mut client, credential, caller, &region).await {
        Ok(remote) => remote,
        Err(error) => {
            let saved = received
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .take();
            if let Some(saved) = saved {
                crate::credentials::service::keep_saved(database, credentials, &id, &saved).await?;
            } else if !adapter.uses_oauth() {
                let reason = account_failure_reason(
                    &error,
                    "Provider credential validation failed. Check the key and connection settings.",
                );
                fail_connection(
                    database,
                    principal,
                    &mut attempt,
                    existing.is_none().then_some(expected_revision),
                    &reason,
                )
                .await?;
            }
            return Err(error);
        }
    };
    // The credential the account holds from here on goes to custody before any
    // check can fail: the one the provider just rotated, or the one supplied.
    let durable_credential = remote
        .updated_credential
        .as_deref()
        .or((!credential.is_empty()).then_some(credential));
    let saved_by_callback = received
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    // Discovery can change the snapshot the token callback already saved, such as the
    // project it filled in. A final credential from discovery is the one the account keeps.
    let saved = match (saved_by_callback, remote.updated_credential.as_deref()) {
        (Some(saved), None) => Some(saved),
        _ => durable_credential.map(crate::credentials::service::save_credential),
    };
    let credential_saved = saved.is_some();
    // Frozen operation provenance is not a permission to ignore revocation.
    client.authorize_dispatch().await?;
    own_account(database, principal, provider_id, &id).await?;
    let current_revision = provider_queries::publication_payload(database, principal, &id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Account no longer available."))?
        .0;
    anyhow::ensure!(
        current_revision == expected_revision,
        "Account changed during credential validation; outcome requires review."
    );
    let observation = match Observation::from_remote(provider_id, &remote, now()) {
        Ok(observation) => observation,
        Err(error) => {
            if !adapter.uses_oauth() {
                fail_connection(
                    database,
                    principal,
                    &mut attempt,
                    existing.is_none().then_some(expected_revision),
                    "The provider returned an invalid model catalog.",
                )
                .await?;
            }
            return Err(error);
        }
    };
    caller.verify().await?;
    // A replacement credential may belong to another upstream identity, so it is
    // only ever swapped in with the account's metadata, the epoch invalidation,
    // the observation and the receipt: one transaction, or none of it.
    let mut tx =
        begin_publication(database, caller, principal, &account.id, expected_revision).await?;
    provider_queries::invalidate_account_observation_in(&mut tx, principal, &account.id, true)
        .await?;
    provider_queries::upsert_account_in(&mut tx, &account, None, now()).await?;
    if existing
        .as_ref()
        .is_some_and(|old| old.method != account.method)
        && saved.is_none()
    {
        provider_queries::clear_method_credential_in(&mut tx, &account.id).await?;
    }
    if let Some(saved) = &saved {
        saved.swap_in(&mut tx, &account.id, now()).await?;
    }
    publish_observation_in(
        &mut tx,
        principal,
        &account.id,
        &observation,
        false,
        remote.codex_usage.as_ref().map(|fact| (provider_id, fact)),
    )
    .await?;
    attempt.status = "connected".into();
    account_effects::settle_in(&mut tx, principal, &attempt, now()).await?;
    let revision = account_effects::revision_in(&mut tx, principal, provider_id, &account.id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Account revision unavailable after publication."))?;
    tx.commit().await?;
    account.credential_present = credential_saved;
    let mut view = account_view(account);
    view.revision = Some(revision);
    view.operation_id = Some(operation_id.to_owned());
    Ok(view)
}

async fn fail_connection(
    database: &Database,
    principal: &str,
    attempt: &mut crate::providers::accounts::ConnectionAttempt,
    placeholder_revision: Option<i64>,
    reason: &str,
) -> anyhow::Result<()> {
    attempt.status = "failed".into();
    attempt.error = Some(reason.into());
    if let Some(revision) = placeholder_revision {
        account_effects::fail_new_account(database, principal, attempt, revision, now()).await
    } else {
        account_effects::settle(database, principal, attempt, now()).await
    }
}

fn effect_id(kind: &str, operation: &str) -> anyhow::Result<String> {
    anyhow::ensure!(
        !operation.is_empty()
            && operation.len() <= 128
            && operation
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
        "Account effect requires a bounded retained operation ID."
    );
    Ok(format!("{kind}:{operation}"))
}
async fn require_new_effect(database: &Database, principal: &str, id: &str) -> anyhow::Result<()> {
    observation::provider_principal(database, principal).await?;
    if provider_queries::connection_attempt(database, id)
        .await?
        .is_some()
    {
        own_oauth(database, principal, id).await?;
        anyhow::bail!(
            "Account operation already accepted; inspect its original receipt, never replay it."
        );
    }
    Ok(())
}
async fn begin_effect(
    database: &Database,
    principal: &str,
    id: &str,
    provider: &str,
    account: &str,
    kind: &str,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<crate::providers::accounts::ConnectionAttempt> {
    require_new_effect(database, principal, id).await?;
    let accepted = pending_effect(id, provider, account, kind);
    account_effects::accept(database, principal, &accepted, now(), caller).await?;
    Ok(accepted)
}

fn pending_effect(
    id: &str,
    provider: &str,
    account: &str,
    kind: &str,
) -> crate::providers::accounts::ConnectionAttempt {
    crate::providers::accounts::ConnectionAttempt {
        method: String::new(),
        id: id.into(),
        provider_id: provider.into(),
        account_id: Some(account.into()),
        auth_kind: kind.into(),
        status: "outcome_unknown".into(),
        verification_uri: None,
        user_code: None,
        expires_at: None,
        error: None,
    }
}

fn replacement_metadata(
    id: &str,
    provider: &str,
    label: &str,
    region: &str,
    existing: Option<&crate::providers::accounts::ProviderAccount>,
) -> crate::providers::accounts::ProviderAccount {
    crate::providers::accounts::ProviderAccount {
        method: String::new(),
        region: region.to_owned(),
        id: id.to_owned(),
        provider_id: provider.to_owned(),
        label: label.to_owned(),
        // Replacement never silently resumes a disabled account.
        enabled: existing.is_none_or(|account| account.enabled),
        credential_present: existing.is_some_and(|account| account.credential_present),
    }
}

/// The region an account stores: the request's choice, or the method's first region when
/// the request names none. A region the method does not offer is refused.
fn resolved_region(
    method: &kanto_contracts::providers::metadata::ConnectionMethod,
    requested: &str,
) -> anyhow::Result<String> {
    let region: &str = match method.regions.first() {
        Some(first) if requested.is_empty() => first.id,
        _ => requested,
    };
    let offered = if method.regions.is_empty() {
        region.is_empty()
    } else {
        method.region(region).is_some()
    };
    anyhow::ensure!(offered, "Choose a region this connection offers.");
    Ok(region.to_owned())
}

/// Refresh one account's provider observation, persisting a rotated credential
/// when the provider returns one.
pub async fn refresh_account(
    database: &Database,
    credentials: &CredentialCustody,
    principal: &str,
    provider_id: &str,
    account_id: &str,
    operation_id: &str,
    expected_revision: i64,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<kanto_contracts::providers::accounts::AccountRefreshView> {
    let admission = caller.admit_for(database, principal, credentials).await?;
    let owner = caller.owner().clone();
    let (database, credentials, principal, provider_id, account_id, operation_id, caller) = (
        database.clone(),
        credentials.clone(),
        principal.to_owned(),
        provider_id.to_owned(),
        account_id.to_owned(),
        operation_id.to_owned(),
        caller.clone(),
    );
    let task = owner
        .spawn(OwnedWork::Effect, None, async move {
            let _admission = admission;
            let result = refresh_owned(
                &database,
                &credentials,
                &principal,
                &provider_id,
                &account_id,
                &operation_id,
                expected_revision,
                &caller,
            )
            .await;
            account_result(
                &database,
                &format!("observation-refresh:{operation_id}"),
                true,
                result,
            )
            .await
        })
        .ok_or_else(|| anyhow::anyhow!("Provider runtime stopped before refresh dispatch."))?;
    task.await.map_err(|_| {
        anyhow::anyhow!("Refresh outcome not confirmed; inspect the retained operation.")
    })?
}

async fn refresh_owned(
    database: &Database,
    credentials: &CredentialCustody,
    principal: &str,
    provider_id: &str,
    account_id: &str,
    operation_id: &str,
    expected_revision: i64,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<kanto_contracts::providers::accounts::AccountRefreshView> {
    caller.verify().await?;
    let attempt_id = effect_id("observation-refresh", operation_id)?;
    require_new_effect(database, principal, &attempt_id).await?;
    let adapter =
        crate::providers::adapters::account_adapter(database, provider_id, Some(account_id))
            .await?;
    refresh_with(
        adapter,
        database,
        credentials,
        principal,
        account_id,
        operation_id,
        &attempt_id,
        expected_revision,
        caller,
    )
    .await
}

/// The refresh itself, against the provider adapter the caller resolved.
async fn refresh_with(
    adapter: &dyn crate::providers::ProviderAdapter,
    database: &Database,
    credentials: &CredentialCustody,
    principal: &str,
    account_id: &str,
    operation_id: &str,
    attempt_id: &str,
    expected_revision: i64,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<kanto_contracts::providers::accounts::AccountRefreshView> {
    let provider_id = adapter.spec().id;
    let account = own_account(database, principal, provider_id, account_id).await?;
    anyhow::ensure!(
        !adapter.requires_credential() || account.credential_present,
        "Provider credential was not found."
    );
    let captured = network::account(database, credentials, principal, adapter, &account.id).await?;
    let refresh = Arc::new(credentials.try_lock_account(account_id)?);
    caller.verify().await?;
    anyhow::ensure!(
        account_effects::revision(database, principal, provider_id, account_id).await?
            == Some(expected_revision),
        "Account refresh revision conflict; no provider request was sent."
    );
    let mut attempt = pending_effect(attempt_id, provider_id, &account.id, "observation_refresh");
    account_effects::accept_observation(database, principal, &attempt, now(), caller).await?;
    let credential = crate::credentials::service::credential(database, credentials, &account.id)
        .await?
        .unwrap_or_default();
    anyhow::ensure!(
        !adapter.requires_credential() || !credential.is_empty(),
        "Sign in to use this connection method."
    );
    let received = Arc::new(Mutex::new(None));
    let mut client = network::guarded_account(
        captured,
        database,
        adapter,
        principal,
        account_id,
        attempt_id,
        expected_revision,
        caller,
    )
    // Do not let the adapter's ordinary 15-second timeout cut discovery short.
    .with_request_timeout(ACCOUNT_REQUEST_TIMEOUT)
    .with_token_received({
        let (database, credentials, account_id, received, owner) = (
            database.clone(),
            credentials.clone(),
            account_id.to_owned(),
            received.clone(),
            caller.owner().clone(),
        );
        move |credential| {
            let (database, credentials, account_id, refresh) = (
                database.clone(),
                credentials.clone(),
                account_id.clone(),
                refresh.clone(),
            );
            // Hand off the received token before waiting. Discovery can be
            // dropped on timeout, and shutdown can abort the refresh itself.
            let write = owner.spawn_account_rotation(async move {
                let _refresh = refresh;
                let saved = save_credential(&credential);
                let keep = || keep_saved(&database, &credentials, &account_id, &saved);
                if keep().await.is_ok() {
                    return Ok(());
                }
                let result = keep().await;
                if let Err(error) = &result {
                    tracing::warn!(%error, "A rotated provider credential could not be stored.");
                }
                result
            });
            let write = async move {
                write
                    .await
                    .unwrap_or_else(|error| Err(error.into()))
                    .map_err(Arc::new)
            }
            .shared();
            *received
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(write.clone());
            Box::pin(async move { write.await.map_err(|error| anyhow::anyhow!("{error:#}")) })
        }
    });
    let remote = discover(adapter, &mut client, &credential, caller, &account.region).await;
    let received = received
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take();
    let rotated = received.is_some()
        || remote
            .as_ref()
            .is_ok_and(|remote| remote.updated_credential.is_some());
    if let Some(write) = received {
        // Discovery may have timed out while the write was queued.
        let _ = write.await;
    }
    // Save a final rotation, if returned separately, before attempting publication.
    let published = async {
        let remote = remote?;
        if let Some(secret) = &remote.updated_credential {
            client.token_received(secret.clone()).await?;
        }
        client.authorize_dispatch().await?;
        let account = own_account(database, principal, provider_id, account_id).await?;
        let observation = Observation::from_remote(provider_id, &remote, now())?;
        caller.verify().await?;
        let mut tx =
            begin_publication(database, caller, principal, &account.id, expected_revision).await?;
        publish_observation_in(
            &mut tx,
            principal,
            &account.id,
            &observation,
            false,
            remote.codex_usage.as_ref().map(|fact| (provider_id, fact)),
        )
        .await?;
        attempt.status = "connected".into();
        account_effects::settle_in(&mut tx, principal, &attempt, now()).await?;
        tx.commit().await?;
        Ok::<_, anyhow::Error>(observation)
    }
    .await;
    let observation = match published {
        Ok(observation) => observation,
        Err(error) => {
            if !rotated && !adapter.uses_oauth() {
                attempt.status = "failed".into();
                attempt.error = Some(account_failure_reason(
                    &error,
                    "Provider refresh failed. Check the connection and try again.",
                ));
                account_effects::settle(database, principal, &attempt, now()).await?;
            }
            return Err(error);
        }
    };
    let revision = account_effects::revision(database, principal, provider_id, account_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Account revision unavailable after refresh."))?;
    Ok(kanto_contracts::providers::accounts::AccountRefreshView {
        operation_id: operation_id.to_owned(),
        revision,
        usage: ProviderUsageView {
            provider_id: provider_id.to_owned(),
            account_id: account_id.to_owned(),
            usage: observation::reportable_usage(provider_id, observation.usage).0,
            cached_at: observation.cached_at,
        },
    })
}

/// The principal must own the account before any observation is published.
pub use super::scoped::{account_observation, own_account, own_oauth};

/// Publish one observation with the revision and model-change checks.
pub use super::scoped::publish_account_observation as publish_observation;

/// [`publish_observation`] inside the writer that commits it with the rest of
/// one outcome.
use super::scoped::publish_observation_in;

/// Open the one writer that publishes a validated provider outcome. The original
/// authority and the revision the provider request was made against are checked
/// inside it, so nothing commits if either changed.
async fn begin_publication<'a>(
    database: &'a Database,
    caller: &AuthenticatedCaller,
    principal: &str,
    account: &str,
    expected_revision: i64,
) -> anyhow::Result<Transaction<'a>> {
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let (revision, ..) = provider_queries::publication_payload_in(&mut tx, principal, account)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Account no longer available."))?;
    anyhow::ensure!(
        revision == expected_revision,
        "Account changed during the provider request; outcome requires review."
    );
    Ok(tx)
}

pub fn oauth_attempt_view(
    attempt: crate::providers::accounts::ConnectionAttempt,
) -> OAuthAttemptView {
    // Status reads can also encounter addresses recorded before validation.
    let verification_uri = attempt
        .verification_uri
        .as_deref()
        .and_then(|raw| oauth::verification_url(&attempt.provider_id, raw))
        .map(String::from);
    OAuthAttemptView {
        id: attempt.id,
        provider_id: attempt.provider_id,
        status: attempt.status,
        verification_uri,
        user_code: attempt.user_code,
        account_id: attempt.account_id,
        error: attempt.error,
    }
}

async fn claude_code_connection_message() -> Option<String> {
    crate::providers::adapters::claude::claude_code::readiness()
        .await
        .err()
        .map(|error| error.to_string())
}

pub fn account_view(account: crate::providers::accounts::ProviderAccount) -> ProviderAccountView {
    let credential_present = account.credential_present
        || crate::providers::adapters::find_adapter(&account.provider_id, &account.method)
            .is_some_and(|adapter| !adapter.requires_credential());
    ProviderAccountView {
        region: account.region,
        method: account.method,
        connection_message: None,
        revision: None,
        operation_id: None,
        claim_required: false,
        id: account.id,
        provider_id: account.provider_id,
        label: account.label,
        enabled: account.enabled,
        credential_present,
        signed_in_as: None,
        plan: None,
    }
}

mod oauth;
pub use oauth::start_oauth;

/// Forward a browser redirect to the provider's loopback callback after the
/// submitted URL is validated against the attempt's authorization URL.
pub async fn submit_oauth_redirect(
    database: &Database,
    principal: &str,
    attempt_id: &str,
    redirect_url: &str,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<()> {
    let custody = caller.custody();
    let admission = caller.admit_for(database, principal, &custody).await?;
    let owner = caller.owner().clone();
    let (database, principal, attempt_id, redirect_url, caller) = (
        database.clone(),
        principal.to_owned(),
        attempt_id.to_owned(),
        redirect_url.to_owned(),
        caller.clone(),
    );
    owner
        .spawn(OwnedWork::Effect, None, async move {
            let _admission = admission;
            redirect_owned(&database, &principal, &attempt_id, &redirect_url, &caller).await
        })
        .ok_or_else(|| anyhow::anyhow!("Runtime stopped before OAuth callback."))?
        .await
        .map_err(|_| {
            anyhow::anyhow!("OAuth redirect outcome not confirmed; inspect the original attempt.")
        })?
}

async fn redirect_owned(
    database: &Database,
    principal: &str,
    attempt_id: &str,
    redirect_url: &str,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<()> {
    caller.verify().await?;
    own_oauth(database, principal, attempt_id).await?;
    let attempt = provider_queries::connection_attempt(database, attempt_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Provider sign-in was not found."))?;
    anyhow::ensure!(
        attempt.status == "browser_authorization_required",
        "This provider sign-in is not waiting for an OAuth redirect."
    );
    let authorization_url = attempt
        .verification_uri
        .as_deref()
        .ok_or_else(|| anyhow::anyhow!("Provider sign-in has no authorization URL."))?;
    let callback = validated_loopback_callback(authorization_url, redirect_url)
        .map_err(|error| AccountRefused(format!("OAuth callback was not sent: {error}")))?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(crate::configuration::network::user_agent::kanto_default())
        .timeout(std::time::Duration::from_secs(5))
        .build()?;
    let mut effect = crate::providers::accounts::ConnectionAttempt {
        method: String::new(),
        id: effect_id("oauth-redirect", attempt_id)?,
        provider_id: attempt.provider_id.clone(),
        account_id: None,
        auth_kind: "oauth_redirect".into(),
        status: "outcome_unknown".into(),
        verification_uri: None,
        user_code: None,
        expires_at: None,
        error: None,
    };
    account_effects::accept(database, principal, &effect, now(), caller).await?;
    let request = client.get(callback).build()?;
    // Loopback callback is deliberately no-proxy, bounded and no-redirect.
    // Original owned session/attempt are revalidated immediately before ONE
    // execution. The accepted redirect identity is never replayable.
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    anyhow::ensure!(
        account_effects::oauth_redirect_pending_in(&mut tx, principal, &attempt, now()).await?,
        "OAuth attempt no longer accepts a redirect."
    );
    tx.commit().await?;
    let response = client.execute(request).await.map_err(|_| {
        anyhow::anyhow!("OAuth callback outcome not confirmed; inspect this same attempt.")
    })?;
    anyhow::ensure!(
        response.status().is_success()
            || (attempt.provider_id == "google" && response.status() == reqwest::StatusCode::FOUND),
        "OAuth callback was not acknowledged; do not replay it."
    );
    caller.verify().await?;
    effect.status = "connected".into();
    account_effects::settle(database, principal, &effect, now()).await?;
    Ok(())
}

/// The current principal has no observable receipt for the requested operation.
#[derive(Debug)]
pub struct AccountOperationNotObserved;

impl std::fmt::Display for AccountOperationNotObserved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Account operation has no accepted receipt.")
    }
}
impl std::error::Error for AccountOperationNotObserved {}

pub async fn account_operation_status(
    database: &Database,
    principal: &str,
    id: &str,
) -> anyhow::Result<kanto_contracts::providers::accounts::AccountOperationView> {
    observation::provider_principal(database, principal).await?;
    // An operation outside this principal's scope is not observable either.
    if provider_queries::oauth_owner(database, id)
        .await?
        .as_deref()
        != Some(principal)
    {
        return Err(AccountOperationNotObserved.into());
    }
    let attempt = provider_queries::connection_attempt(database, id)
        .await?
        .ok_or(AccountOperationNotObserved)?;
    anyhow::ensure!(
        matches!(
            attempt.auth_kind.as_str(),
            "credential_replacement"
                | "observation_refresh"
                | "oauth_redirect"
                | "account_metadata"
        ),
        "This is not an account metadata operation."
    );
    Ok(kanto_contracts::providers::accounts::AccountOperationView {
        kind: operation_kind(&attempt.auth_kind),
        id: attempt.id,
        provider_id: attempt.provider_id,
        account_id: attempt.account_id,
        status: attempt.status,
        error: attempt.error,
    })
}

fn operation_kind(kind: &str) -> kanto_contracts::providers::accounts::AccountOperationKind {
    use kanto_contracts::providers::accounts::AccountOperationKind as K;
    match kind {
        "credential_replacement" => K::CredentialReplacement,
        "account_metadata" => K::MetadataUpdate,
        "observation_refresh" => K::ObservationRefresh,
        "oauth" => K::OAuthSignIn,
        "oauth_redirect" => K::OAuthRedirect,
        _ => K::Unknown,
    }
}

pub async fn pending_account_operations(
    database: &Database,
    principal: &str,
) -> anyhow::Result<kanto_contracts::providers::accounts::AccountOperationPage> {
    observation::provider_principal(database, principal).await?;
    let mut rows = account_effects::pending(database, principal).await?;
    let has_more = rows.len() > 64;
    rows.truncate(64);
    Ok(kanto_contracts::providers::accounts::AccountOperationPage {
        has_more,
        operations: rows
            .into_iter()
            .map(
                |r| kanto_contracts::providers::accounts::AccountOperationView {
                    kind: operation_kind(&r.auth_kind),
                    id: r.id,
                    provider_id: r.provider_id,
                    account_id: r.account_id,
                    status: r.status,
                    error: None,
                },
            )
            .collect(),
    })
}

/// Sign-ins still open when the runtime starts have no task left to finish them.
pub async fn end_unfinished_oauth(database: &Database) -> anyhow::Result<u64> {
    account_effects::end_unfinished_oauth(database, now()).await
}

pub async fn oauth_status(
    database: &Database,
    principal: &str,
    attempt_id: &str,
) -> anyhow::Result<OAuthAttemptView> {
    own_oauth(database, principal, attempt_id).await?;
    provider_queries::connection_attempt(database, attempt_id)
        .await?
        .map(oauth_attempt_view)
        .ok_or_else(|| anyhow::anyhow!("Provider sign-in was not found."))
}

/// Setup needs credential presence, not a model catalog or a viewer projection.
pub(crate) async fn has_connected_account(
    database: &Database,
    principal: &str,
) -> anyhow::Result<bool> {
    let mut check_claude_code = false;
    for (provider, method, present) in
        provider_queries::enabled_account_credentials(database, principal).await?
    {
        if kanto_contracts::providers::inventory::find_provider(&provider).is_none() {
            continue;
        }
        if !present
            && !crate::providers::adapters::find_adapter(&provider, &method)
                .is_some_and(|adapter| !adapter.requires_credential())
        {
            continue;
        }
        if provider == "claude" && method == "claude_code" {
            check_claude_code = true;
        } else {
            return Ok(true);
        }
    }
    Ok(check_claude_code
        && crate::providers::adapters::claude::claude_code::readiness()
            .await
            .is_ok())
}

/// Accounts visible to the principal, with claim state and credential presence.
pub async fn list_account_views(
    database: &Database,
    principal: &str,
    provider_id: &str,
) -> anyhow::Result<Vec<ProviderAccountView>> {
    let rows = provider_queries::list_account_settings(database, principal, provider_id).await?;
    let mut views = Vec::with_capacity(rows.len());
    let mut claude_readiness = None;
    for row in rows {
        let (account, revision, signed_in_as, plan) = row.into_parts();
        let mut view = account_view(account);
        view.claim_required = revision.is_none();
        view.revision = revision;
        view.signed_in_as = signed_in_as;
        view.plan = plan.filter(|plan| !plan.trim().is_empty());
        if provider_id == "claude" && view.method == "claude_code" {
            if claude_readiness.is_none() {
                claude_readiness = Some(claude_code_connection_message().await);
            }
            view.connection_message = claude_readiness.clone().flatten();
        }
        views.push(view);
    }
    Ok(views)
}

pub async fn list_models(
    database: &Database,
    principal: &str,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<kanto_contracts::providers::catalog::AccountCatalog> {
    use kanto_contracts::providers::catalog::{AccountCatalog, CatalogModelView};

    let (revision, observation) =
        account_observation(database, principal, provider_id, account_id).await?;
    let mut views = Vec::new();
    let notice_adapter =
        crate::providers::adapters::account_adapter(database, provider_id, Some(account_id))
            .await
            .ok();
    for payload in observation.models {
        if !payload.is_selectable() {
            continue;
        }
        let selection_notice = notice_adapter
            .and_then(|adapter| adapter.model_selection_notice(&payload))
            .map(str::to_owned);
        views.push(CatalogModelView {
            selection_notice,
            family: payload.family(),
            id: payload.id,
            label: payload.name,
            protocol: payload.protocol,
            speed_variants: payload
                .capabilities
                .speed
                .value()
                .map(|speed| speed.variants.clone())
                .unwrap_or_default(),
            supports_forced_tool_choice: payload.supports_forced_tool_choice,
            operations: payload.operations,
            capabilities: payload.capabilities,
            cached_at: observation.cached_at,
        });
    }
    let usage = Some(ProviderUsageView {
        provider_id: provider_id.to_owned(),
        account_id: account_id.to_owned(),
        usage: observation::reportable_usage(provider_id, observation.usage).0,
        cached_at: observation.cached_at,
    });
    Ok(AccountCatalog {
        provider_id: provider_id.to_owned(),
        account_id: account_id.to_owned(),
        revision,
        models: views,
        usage,
    })
}

pub async fn load_usage(
    database: &Database,
    principal: &str,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<ProviderUsageView> {
    let account = own_account(database, principal, provider_id, account_id).await?;
    let credential_required =
        crate::providers::adapters::find_adapter(provider_id, &account.method)
            .map(crate::providers::ProviderAdapter::requires_credential)
            .unwrap_or(true);
    anyhow::ensure!(
        !credential_required || account.credential_present,
        "Sign in to this account again."
    );
    // Cached metadata inspection is allowed while an account is paused; this
    // does not make its inference/model selection eligible again.
    let (_, _, payload) =
        provider_queries::account_observation_payload(database, principal, account_id)
            .await?
            .ok_or_else(|| {
                anyhow::anyhow!("Account observation is unavailable; refresh metadata.")
            })?;
    let payload = payload.ok_or_else(|| anyhow::anyhow!("Account observation is unavailable."))?;
    let observation = Observation::from_persisted(&payload)?;
    Ok(ProviderUsageView {
        provider_id: provider_id.to_owned(),
        account_id: account_id.to_owned(),
        usage: observation::reportable_usage(provider_id, observation.usage).0,
        cached_at: observation.cached_at,
    })
}

/// Update the label/enabled state of one owned account.
pub async fn update_account(
    database: &Database,
    principal: &str,
    request: &kanto_contracts::providers::accounts::UpdateProviderAccountRequest,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<ProviderAccountView> {
    let result = update_owned(database, principal, request, caller).await;
    if result
        .as_ref()
        .is_err_and(|error| error.is::<AccountRevisionConflict>())
    {
        return result;
    }
    account_result(
        database,
        &format!("account-metadata:{}", request.operation_id),
        true,
        result,
    )
    .await
}

async fn update_owned(
    database: &Database,
    principal: &str,
    request: &kanto_contracts::providers::accounts::UpdateProviderAccountRequest,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<ProviderAccountView> {
    let custody = caller.custody();
    let _admission = caller.admit_for(database, principal, &custody).await?;
    let _operation = custody
        .operations()
        .try_lock()
        .map_err(|_| anyhow::anyhow!("Provider credential operation in progress."))?;
    // The account's own lock, so a refresh or tool call that is rotating this
    // account's credential is never cut off by a pause or rename.
    let _refresh = custody.try_lock_account(&request.id)?;
    effect_id("account-metadata", &request.operation_id)?;
    let current = own_account(database, principal, &request.provider_id, &request.id).await?;
    // A pause or rename names no connection; the account keeps the one it has.
    let keeps_connection = request.method.is_empty();
    let method = kanto_contracts::providers::inventory::find_provider(&request.provider_id)
        .and_then(|spec| {
            spec.method(if keeps_connection {
                &current.method
            } else {
                &request.method
            })
        })
        .ok_or_else(|| anyhow::anyhow!("Choose a connection method for this account."))?;
    let changed_method = current.method != method.id;
    let old_kind = kanto_contracts::providers::inventory::find_provider(&request.provider_id)
        .and_then(|spec| spec.method(&current.method))
        .map(|m| m.credential());
    let changed_credential = changed_method && old_kind != Some(method.credential());
    let mut request = request.clone();
    request.method = method.id.into();
    if keeps_connection {
        request.region = current.region.clone();
    }
    request.region = resolved_region(method, &request.region)?;
    let request = &request;
    let account = crate::providers::accounts::ProviderAccount {
        region: request.region.clone(),
        method: request.method.clone(),
        id: current.id,
        provider_id: current.provider_id,
        label: request.label.clone(),
        enabled: request.enabled,
        credential_present: current.credential_present && !changed_credential,
    };
    anyhow::ensure!(
        !account.label.trim().is_empty() && account.label.len() <= 512,
        "Account label must contain 1–512 bytes."
    );
    anyhow::ensure!(
        request.expected_revision >= 0,
        "Account revision is required."
    );
    caller.verify().await?;
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    let revision = account_effects::update_metadata_in(&mut tx, principal, request, now()).await?;
    if changed_credential {
        provider_queries::clear_method_credential_in(&mut tx, &account.id).await?;
    }
    tx.commit().await?;
    let mut view = account_view(account);
    view.revision = Some(revision);
    view.operation_id = Some(request.operation_id.clone());
    if view.provider_id == "claude" && view.method == "claude_code" {
        drop(_refresh);
        drop(_operation);
        view.connection_message = claude_code_connection_message().await;
    }
    Ok(view)
}

/// Preview the number of routes that would be removed with this account.
pub async fn account_removal_impact(
    caller: &AuthenticatedCaller,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<kanto_contracts::providers::accounts::AccountRemoval> {
    let database = &caller.resources().store.database;
    let principal = caller.principal().user_id();
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    if !provider_queries::owns_account_in(&mut tx, principal, provider_id, account_id).await? {
        return Err(super::scoped::ScopeDenied.into());
    }
    let pool_routes = provider_queries::pools::account_route_count_in(
        &mut tx,
        principal,
        provider_id,
        account_id,
    )
    .await?;
    tx.commit().await?;
    Ok(kanto_contracts::providers::accounts::AccountRemoval { pool_routes })
}

/// Delete one owned account, its stored secret and the files it keeps outside the database.
pub async fn delete_account(
    database: &Database,
    custody: &CredentialCustody,
    caller: &AuthenticatedCaller,
    provider_id: &str,
    account_id: &str,
    data_dir: &std::path::Path,
) -> anyhow::Result<kanto_contracts::providers::accounts::AccountRemoval> {
    use kanto_contracts::providers::accounts::AccountRemoval;
    let principal = caller.principal().user_id();
    caller.require_resources(database, principal, custody)?;
    // The account's own lock, taken before anything is read: no refresh, tool
    // call or edit of this account is running, and none can start, until its
    // rows are gone. The rows, including the observation, go in one transaction.
    let _refresh = custody.try_lock_account(account_id)?;
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    if !provider_queries::owns_account_in(&mut tx, principal, provider_id, account_id).await? {
        let removed =
            provider_queries::account_removal_in(&mut tx, principal, provider_id, account_id)
                .await?;
        tx.commit().await?;
        return match removed {
            Some((pending, pool_routes)) => {
                if pending {
                    clean_deleted_account(database, principal, provider_id, account_id, data_dir)
                        .await;
                }
                Ok(AccountRemoval { pool_routes })
            }
            None => Err(super::scoped::ScopeDenied.into()),
        };
    }
    let lost_tools = provider_queries::account_bound_tools_in(&mut tx, account_id).await?;
    let pool_routes = provider_queries::pools::remove_account_in(
        &mut tx,
        principal,
        provider_id,
        account_id,
        now(),
    )
    .await?;
    anyhow::ensure!(
        provider_queries::delete_account_in(&mut tx, provider_id, account_id, pool_routes).await?,
        "Provider account was not found."
    );
    if !lost_tools.is_empty() {
        super::scoped::rebind_tools_after_delete_in(&mut tx, principal, provider_id, lost_tools)
            .await?;
    }
    tx.commit().await?;
    clean_deleted_account(database, principal, provider_id, account_id, data_dir).await;
    Ok(AccountRemoval { pool_routes })
}

async fn remove_deleted_claude_files(
    database: &Database,
    data_dir: &std::path::Path,
    account_id: &str,
) -> anyhow::Result<()> {
    // Keep account creation out between the alias check and local removal.
    let mut tx = database.write_transaction().await?;
    if !provider_queries::claude_account_path_in_use(&mut tx, account_id).await? {
        crate::providers::adapters::remove_account_files(data_dir, "claude", account_id)?;
    }
    tx.commit().await
}

/// Retry file cleanup for accounts deleted before cleanup could finish.
pub async fn recover_deleted_account_files(
    database: &Database,
    data_dir: &std::path::Path,
) -> anyhow::Result<()> {
    for id in provider_queries::deleted_account_ids_without_live_claude_path(database).await? {
        if let Err(error) = remove_deleted_claude_files(database, data_dir, &id).await {
            tracing::warn!(%error, "Deleted provider account files could not be removed yet.");
        }
    }
    Ok(())
}

async fn clean_deleted_account(
    database: &Database,
    principal: &str,
    provider_id: &str,
    account_id: &str,
    data_dir: &std::path::Path,
) {
    let cleanup = async {
        if provider_id == "claude" {
            remove_deleted_claude_files(database, data_dir, account_id).await?;
        }
        provider_queries::finish_deleted_account_cleanup(
            database,
            principal,
            provider_id,
            account_id,
        )
        .await
    };
    if let Err(error) = cleanup.await {
        tracing::warn!(%error, provider_id, account_id, "Deleted provider account cleanup is pending");
    }
}

async fn retry_deleted_account_cleanup(
    resources: &crate::resources::RuntimeResources,
) -> anyhow::Result<()> {
    let database = &resources.store.database;
    for (principal, provider_id, account_id) in
        provider_queries::pending_deleted_account_cleanup(database).await?
    {
        let Ok(_account) = resources.credentials.try_lock_account(&account_id) else {
            continue;
        };
        clean_deleted_account(
            database,
            &principal,
            &provider_id,
            &account_id,
            &resources.data_dir,
        )
        .await;
    }
    Ok(())
}

/// Retry scoped file cleanup at daemon startup and while the installation is running.
pub fn start_deleted_account_cleanup(resources: &crate::resources::RuntimeResources) {
    let owned = resources.clone();
    let lifecycle = &resources.handles.lifecycle;
    let _cleanup = lifecycle.spawn(OwnedWork::Effect, None, async move {
        let lifecycle = &owned.handles.lifecycle;
        loop {
            tokio::select! {
                biased;
                _ = lifecycle.wait_for_stop() => break,
                result = retry_deleted_account_cleanup(&owned) => {
                    if let Err(error) = result {
                        tracing::warn!(%error, "Could not read pending provider account cleanup");
                    }
                }
            }
            tokio::select! {
                biased;
                _ = lifecycle.wait_for_stop() => break,
                _ = tokio::time::sleep(std::time::Duration::from_secs(60)) => {}
            }
        }
    });
}

pub async fn claim_account(
    database: &Database,
    principal: &str,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<()> {
    observation::provider_principal(database, principal).await?;
    anyhow::ensure!(
        provider_queries::account(database, provider_id, account_id)
            .await?
            .is_some(),
        "Provider account was not found."
    );
    provider_queries::claim_account_scope(database, principal, account_id).await?;
    // The insert is a no-op when another principal already owns the scope; the
    // ownership check is what rejects that claim.
    own_account(database, principal, provider_id, account_id).await?;
    Ok(())
}

/// The loopback-callback validation used by the browser OAuth redirect.
pub fn validated_loopback_callback(
    authorization_url: &str,
    submitted_url: &str,
) -> anyhow::Result<url::Url> {
    use std::collections::HashMap;

    let authorization = url::Url::parse(authorization_url)?;
    let authorization_query = authorization.query_pairs().collect::<HashMap<_, _>>();
    let expected = authorization_query
        .get("redirect_uri")
        .ok_or_else(|| anyhow::anyhow!("Provider authorization has no redirect URI"))?;
    let expected = url::Url::parse(expected)?;
    let submitted = url::Url::parse(submitted_url.trim())?;
    let loopback = matches!(expected.host_str(), Some("localhost" | "127.0.0.1" | "::1"));
    if expected.scheme() != "http"
        || !loopback
        || submitted.scheme() != expected.scheme()
        || submitted.host_str() != expected.host_str()
        || submitted.port_or_known_default() != expected.port_or_known_default()
        || submitted.path() != expected.path()
        || !submitted.username().is_empty()
        || submitted.password().is_some()
        || submitted.fragment().is_some()
    {
        anyhow::bail!("OAuth redirect does not match the expected local callback")
    }
    let submitted_query = submitted.query_pairs().collect::<HashMap<_, _>>();
    if let Some(expected_state) = authorization_query.get("state") {
        if submitted_query.get("state") != Some(expected_state) {
            anyhow::bail!("OAuth redirect state does not match")
        }
    }
    {
        let mut results = submitted
            .query_pairs()
            .filter(|(key, _)| matches!(key.as_ref(), "code" | "error"));
        anyhow::ensure!(
            results
                .next()
                .is_some_and(|(_, value)| !value.trim().is_empty())
                && results.next().is_none(),
            "OAuth redirect must contain exactly one authorization result"
        );
    }
    Ok(submitted)
}

#[cfg(test)]
mod credential_edit_tests;
#[cfg(test)]
pub(super) mod late_authorization_tests;
#[cfg(test)]
mod rotation_tests;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod failure_tests;
