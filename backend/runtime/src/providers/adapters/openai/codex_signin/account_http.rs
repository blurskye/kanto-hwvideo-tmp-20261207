//! Factory for the primary Codex backend-client HTTP reset bridge. The bridge
//! verifies upstream identity with authenticated usage before reading or spending allowance.
//! This factory never consumes a credit or retries unknown external effects.
//! Every request and every credential write carries the reset's original proof.
use crate::{
    credentials::CredentialCustody,
    providers::{
        data::AdapterClient,
        resets::{codex::CodexResetBridge, ResetProof},
    },
    storage::db::Database,
};

pub(crate) async fn reset_bridge(
    database: &Database,
    custody: &CredentialCustody,
    operations: &tokio::sync::Mutex<()>,
    proof: &ResetProof,
    principal: &str,
    account: &str,
) -> anyhow::Result<CodexResetBridge> {
    // The original authority is checked before any credential, egress or identity work starts.
    proof.verify().await?;
    let owned =
        crate::providers::accounts::service::own_account(database, principal, "openai", account)
            .await?;
    anyhow::ensure!(
        matches!(
            crate::providers::resets::support(&owned.provider_id, &owned.method),
            kanto_contracts::providers::usage::reporting::ResetSupport::Supported { .. }
        ),
        "This account connection does not support banked resets."
    );
    anyhow::ensure!(
        owned.enabled && owned.credential_present,
        "Codex reset account is disabled or missing its credential."
    );
    // Same physical custody/pointer guard and captured proxy resolution BEFORE
    // entering OAuth rotation custody. Every request then uses metadata only.
    let client = AdapterClient::capture_account(
        database,
        custody,
        operations,
        principal,
        &super::ADAPTER,
        account,
    )
    .await?
    .with_dispatch_guard(std::sync::Arc::new(proof.clone()))
    .with_token_received(rotation_callback(
        database.clone(),
        custody.clone(),
        account.into(),
        proof.clone(),
    ));
    let capture = client
        .capture()
        .ok_or_else(|| anyhow::anyhow!("Codex reset transport is unavailable."))?
        .clone();
    let operation = operations
        .try_lock()
        .map_err(|_| anyhow::anyhow!("Provider credential operation in progress."))?;
    let refresh = custody.try_lock_account(account)?;
    let stored = crate::credentials::service::credential(database, custody, account)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Codex reset credential is unavailable."))?;
    let (credential, needs_persistence) =
        super::fresh_credential(&client, &stored)
            .await
            .map_err(|_| {
                anyhow::anyhow!("Codex authentication outcome is not confirmed; no reset was sent.")
            })?;
    capture
        .for_dispatch(i64::try_from(crate::storage::unix_timestamp()?)?)
        .await?;
    if needs_persistence {
        // Ownership is rechecked; only the credential reference is written.
        crate::providers::accounts::service::own_account(database, principal, "openai", account)
            .await?;
        crate::credentials::service::rotate_credential_proven(
            database,
            custody,
            account,
            &serde_json::to_string(&credential)?,
            proof,
        )
        .await?;
    }
    drop(refresh);
    drop(operation);
    let upstream = credential
        .account_id
        .as_deref()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| {
            anyhow::anyhow!("Codex reset requires a verified upstream account identity.")
        })?;
    let mut headers = super::codex_headers(
        &credential.access_token,
        Some(upstream),
        super::CODEX_CLIENT_VERSION,
    );
    capture.apply_user_agent_to(&mut headers);
    let headers = crate::providers::inference::headers_from_pairs(headers)?;
    CodexResetBridge::from_authenticated(
        database.clone(),
        capture,
        principal.into(),
        account.into(),
        upstream.into(),
        headers,
        proof.clone(),
    )
    .await
}

/// Retains a token the provider already rotated before checking publication
/// authority. Logout can refuse the reference swap without losing the response.
fn rotation_callback(
    database: Database,
    custody: CredentialCustody,
    account: String,
    proof: ResetProof,
) -> impl Fn(String) -> futures_util::future::BoxFuture<'static, anyhow::Result<()>> + Send + Sync {
    move |credential| {
        let (database, custody, account, proof) = (
            database.clone(),
            custody.clone(),
            account.clone(),
            proof.clone(),
        );
        Box::pin(async move {
            crate::credentials::service::rotate_credential_proven(
                &database,
                &custody,
                &account,
                &credential,
                &proof,
            )
            .await
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn a_received_rotation_commits_to_sqlite_even_if_logout_refuses_follow_up() {
        let root =
            std::env::temp_dir().join(format!("kanto-reset-rotation-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources =
            crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
        let session = store
            .identity()
            .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
            .await
            .unwrap();
        let caller = crate::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            session.token.clone(),
        )
        .await
        .unwrap();
        let account = crate::providers::accounts::ProviderAccount {
            region: String::new(),
            method: String::new(),
            id: "account".into(),
            provider_id: "openai".into(),
            label: "Fixture".into(),
            enabled: true,
            credential_present: false,
        };
        crate::storage::db::queries::providers::reserve_account(
            &store.database,
            "owner",
            &account,
            1,
        )
        .await
        .unwrap();
        crate::credentials::service::upsert_account(
            &store.database,
            &resources.credentials,
            &account,
            Some("old"),
            1,
        )
        .await
        .unwrap();
        let callback = rotation_callback(
            store.database.clone(),
            resources.credentials.clone(),
            account.id.clone(),
            ResetProof::Manual(caller),
        );
        store
            .identity()
            .revoke_session(&session.token)
            .await
            .unwrap();
        assert!(callback("received-replacement".into()).await.is_err());
        assert_eq!(
            crate::credentials::service::credential(
                &store.database,
                &resources.credentials,
                &account.id
            )
            .await
            .unwrap()
            .as_deref(),
            Some("received-replacement")
        );
        drop(callback);
        drop(resources);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}
