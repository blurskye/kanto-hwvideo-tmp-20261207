//! Saved scoped Kanto HTTP identity. No native-client impersonation, arbitrary
//! header editor, browser identity override or cross-account shared fingerprint.
use super::{caller_failure, Failure};
use crate::{
    identity::{caller::AuthenticatedCaller, Principal},
    storage::db::{queries::credentials::named as queries, Database},
};
pub use kanto_contracts::network_settings::{AccountUserAgent, UserAgentSettings, UserAgentView};

pub fn kanto_default() -> String {
    format!("KantoBot/{}", env!("CARGO_PKG_VERSION"))
}
fn header(value: &str) -> Result<reqwest::header::HeaderValue, Failure> {
    if value.is_empty() || value.len() > 512 || !value.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return Err(Failure::Invalid);
    }
    reqwest::header::HeaderValue::from_str(value).map_err(|_| Failure::Invalid)
}
fn validate(settings: &UserAgentSettings) -> Result<(), Failure> {
    if settings.providers.len() > 256 || settings.accounts.len() > 1024 {
        return Err(Failure::Invalid);
    }
    if let Some(value) = &settings.default {
        header(value)?;
    }
    for (provider, value) in &settings.providers {
        if kanto_contracts::providers::inventory::find_provider(provider).is_none() {
            return Err(Failure::Invalid);
        }
        header(value)?;
    }
    for (id, account) in &settings.accounts {
        if id.is_empty()
            || id.len() > 256
            || kanto_contracts::providers::inventory::find_provider(&account.provider_id).is_none()
        {
            return Err(Failure::Invalid);
        }
        header(&account.value)?;
    }
    Ok(())
}
/// Metadata is returned only to the verified configuring principal. Runtime
/// callers capture a header, not a settings document for another account.
pub async fn load(database: &Database, principal: &Principal) -> Result<UserAgentView, Failure> {
    let mut tx = database
        .transaction()
        .await
        .map_err(crate::credentials::named::query_failure)?;
    queries::authorize(&mut tx, principal.user_id(), None, true)
        .await
        .map_err(crate::credentials::named::query_failure)?;
    let (revision, settings) = queries::http_identity::load(&mut tx, principal.user_id())
        .await
        .map_err(crate::credentials::named::query_failure)?;
    Ok(UserAgentView { revision, settings })
}
pub async fn save(
    caller: &AuthenticatedCaller,
    expected_revision: i64,
    settings: UserAgentSettings,
    now: i64,
) -> Result<UserAgentView, Failure> {
    if expected_revision < 0 || expected_revision == i64::MAX || now < 0 {
        return Err(Failure::Invalid);
    }
    validate(&settings)?;
    let database = &caller.resources().store.database;
    let principal = caller.principal();
    // Account ownership is checked by http_identity::save in this same writer.
    let mut tx = database
        .write_transaction()
        .await
        .map_err(crate::credentials::named::query_failure)?;
    caller
        .verify_in_transaction(&mut tx)
        .await
        .map_err(caller_failure)?;
    let revision = queries::http_identity::save(
        &mut tx,
        principal.user_id(),
        expected_revision,
        &settings,
        now,
    )
    .await
    .map_err(crate::credentials::named::query_failure)?;
    tx.commit()
        .await
        .map_err(crate::credentials::named::query_failure)?;
    Ok(UserAgentView { revision, settings })
}
pub(super) async fn capture(
    database: &Database,
    principal: &str,
    provider: &str,
    account: Option<&str>,
) -> Result<(i64, reqwest::header::HeaderValue), Failure> {
    crate::providers::accounts::observation::provider_principal(database, principal)
        .await
        .map_err(|_| Failure::Forbidden)?;
    if let Some(account) = account {
        crate::providers::accounts::service::own_account(database, principal, provider, account)
            .await
            .map_err(|_| Failure::Forbidden)?;
    }
    let mut tx = database
        .transaction()
        .await
        .map_err(crate::credentials::named::query_failure)?;
    let (revision, settings) = queries::http_identity::load(&mut tx, principal)
        .await
        .map_err(crate::credentials::named::query_failure)?;
    validate(&settings)?;
    let value = account
        .and_then(|id| settings.accounts.get(id))
        .filter(|value| value.provider_id == provider)
        .map(|value| value.value.as_str())
        .or_else(|| settings.providers.get(provider).map(String::as_str))
        .or(settings.default.as_deref());
    Ok((revision, header(value.unwrap_or(&kanto_default()))?))
}
