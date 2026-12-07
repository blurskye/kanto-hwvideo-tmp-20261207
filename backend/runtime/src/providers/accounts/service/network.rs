//! Account and OAuth transport construction. Capture BEFORE credential custody
//! lock; every adapter auxiliary request rechecks current account/attempt scope.
use crate::{
    configuration::network::{
        CapturedHttpClient, HttpDispatchGuard, NetworkSettings, NetworkTarget,
    },
    credentials::CredentialCustody,
    identity::caller::AuthenticatedCaller,
    providers::{accounts::ConnectionAttempt, data::AdapterClient, ProviderAdapter},
    storage::db::{queries::providers as queries, Database},
};
use std::{future::Future, pin::Pin, sync::Arc};
#[cfg(test)]
mod tests;

pub(super) async fn account(
    database: &Database,
    custody: &CredentialCustody,
    principal: &str,
    adapter: &dyn ProviderAdapter,
    account: &str,
) -> anyhow::Result<CapturedHttpClient> {
    super::own_account(database, principal, adapter.spec().id, account).await?;
    NetworkSettings::new(database.clone(), custody.clone())
        .http_client(
            principal,
            None,
            &NetworkTarget {
                provider_id: Some(adapter.spec().id.into()),
                account_id: Some(account.into()),
                consumer: None,
            },
            super::now(),
        )
        .await
        .map_err(|_| {
            anyhow::anyhow!("Account egress could not be captured; no provider request was sent.")
        })
}
pub(super) async fn oauth(
    database: &Database,
    custody: &CredentialCustody,
    principal: &str,
    adapter: &dyn ProviderAdapter,
    attempt: &ConnectionAttempt,
    caller: &AuthenticatedCaller,
) -> anyhow::Result<AdapterClient> {
    super::own_oauth(database, principal, &attempt.id).await?;
    let capture = NetworkSettings::new(database.clone(), custody.clone())
        .http_client(
            principal,
            None,
            &NetworkTarget {
                provider_id: Some(adapter.spec().id.into()),
                account_id: attempt.account_id.clone(),
                consumer: None,
            },
            super::now(),
        )
        .await
        .map_err(|_| {
            anyhow::anyhow!("OAuth egress could not be captured; no provider request was sent.")
        })?;
    Ok(
        AdapterClient::from_captured(capture, database.clone(), adapter)
            .with_runtime_data_dir(&caller.resources().data_dir)
            .with_dispatch_guard(Arc::new(OAuthDispatch {
                database: database.clone(),
                principal: principal.into(),
                attempt: attempt.clone(),
                caller: caller.clone(),
            })),
    )
}
pub(super) fn guarded_account(
    capture: CapturedHttpClient,
    database: &Database,
    adapter: &dyn ProviderAdapter,
    principal: &str,
    account: &str,
    attempt: &str,
    revision: i64,
    caller: &AuthenticatedCaller,
) -> AdapterClient {
    AdapterClient::from_captured(capture, database.clone(), adapter)
        .with_runtime_data_dir(&caller.resources().data_dir)
        .with_dispatch_guard(Arc::new(AccountDispatch {
            database: database.clone(),
            principal: principal.into(),
            provider: adapter.spec().id.into(),
            account: account.into(),
            attempt: attempt.into(),
            revision,
            caller: caller.clone(),
        }))
}
struct AccountDispatch {
    database: Database,
    principal: String,
    provider: String,
    account: String,
    attempt: String,
    revision: i64,
    caller: AuthenticatedCaller,
}
impl HttpDispatchGuard for AccountDispatch {
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        self.authorize()
    }

    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.caller.verify().await?;
            super::own_account(
                &self.database,
                &self.principal,
                &self.provider,
                &self.account,
            )
            .await?;
            super::own_oauth(&self.database, &self.principal, &self.attempt).await?;
            let attempt = queries::connection_attempt(&self.database, &self.attempt)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Account operation no longer exists."))?;
            anyhow::ensure!(
                attempt.provider_id == self.provider
                    && attempt.account_id.as_deref() == Some(self.account.as_str())
                    && attempt.status == "outcome_unknown",
                "Account operation no longer owns dispatch."
            );
            anyhow::ensure!(
                queries::account_effects::revision(
                    &self.database,
                    &self.principal,
                    &self.provider,
                    &self.account
                )
                .await?
                    == Some(self.revision),
                "Account changed before auxiliary provider request; no request was sent."
            );
            self.caller.verify().await?;
            Ok(())
        })
    }
    fn authorize_effect(
        &self,
        effect: crate::configuration::network::HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        // Auxiliary account requests only check current authority; they never claim a generation.
        Box::pin(async move {
            anyhow::ensure!(
                effect == crate::configuration::network::HttpDispatchEffect::Current,
                "This effect owner cannot authorize typed provider dispatch; no request was sent."
            );
            self.authorize().await
        })
    }
}
struct OAuthDispatch {
    database: Database,
    principal: String,
    attempt: ConnectionAttempt,
    caller: AuthenticatedCaller,
}
impl HttpDispatchGuard for OAuthDispatch {
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        self.authorize()
    }

    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move {
            self.caller.verify().await?;
            anyhow::ensure!(
                queries::account_effects::oauth_can_dispatch(
                    &self.database,
                    &self.principal,
                    &self.attempt,
                    super::now(),
                )
                .await?,
                "OAuth attempt or account changed; no request was sent."
            );
            self.caller.verify().await?;
            Ok(())
        })
    }
    fn authorize_effect(
        &self,
        effect: crate::configuration::network::HttpDispatchEffect,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        // Sign-in requests only check current authority; they never claim a generation.
        Box::pin(async move {
            anyhow::ensure!(
                effect == crate::configuration::network::HttpDispatchEffect::Current,
                "This effect owner cannot authorize typed provider dispatch; no request was sent."
            );
            self.authorize().await
        })
    }
}
