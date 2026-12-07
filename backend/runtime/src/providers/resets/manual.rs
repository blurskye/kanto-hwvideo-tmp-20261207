//! Manual banked-reset flows for the verified caller. Each public function admits its work through
//! the runtime and runs every provider effect on an owned task, so an abandoned HTTP request neither
//! cancels nor repeats it. Every outcome stays inspectable by its operation ID.
use super::{
    codex::CodexResetBridge, same_reset, AuthorizedDemand, Failure, ResetEffectAuthority,
    ResetOwner, ResetProof,
};
use crate::{
    identity::caller::AuthenticatedCaller,
    providers::{accounts::observation::owned_account, usage_reporting::now},
    resources::{Admission, OwnedWork},
    storage::db::{queries::providers::reset_operations as queries, Database},
};
use kanto_contracts::providers::{
    quota::SubjectSnapshot,
    usage::reporting::{
        RedeemReset, ResetHistoryPage, ResetHistoryRequest, ResetOperation, ResetState,
    },
};
use std::future::Future;

const CODEX: &str = "openai";

/// Read-only allowance refresh. It publishes a fresh quota sample and consumes nothing.
pub async fn refresh_quota(
    caller: &AuthenticatedCaller,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<SubjectSnapshot> {
    let admission = admit(caller).await?;
    let owned = caller.clone();
    let (provider_id, account_id) = (provider_id.to_owned(), account_id.to_owned());
    run_owned(caller, admission, async move {
        let bridge = codex_bridge(&owned, &provider_id, &account_id).await?;
        bridge.refresh_and_publish().await
    })
    .await
}

/// Read saved-reset history for a currently owned account without provider I/O.
pub async fn history(
    caller: &AuthenticatedCaller,
    request: ResetHistoryRequest,
) -> anyhow::Result<ResetHistoryPage> {
    if request.before.as_ref().is_some_and(|cursor| {
        !kanto_contracts::configuration::SearchSettings::valid_id(&cursor.operation_id)
    }) {
        return Err(Failure::NotFound.into());
    }
    let database = &caller.resources().store.database;
    let principal = caller.principal().user_id();
    let mut tx = database.write_transaction().await?;
    caller.verify_in_transaction(&mut tx).await?;
    if !crate::storage::db::queries::providers::owns_account_in(
        &mut tx,
        principal,
        &request.provider_id,
        &request.account_id,
    )
    .await?
    {
        return Err(Failure::NotFound.into());
    }
    let page = queries::history_in(&mut tx, principal, &request).await?;
    tx.commit().await?;
    Ok(page)
}

/// Manual redemption of one banked reset. A known operation ID returns its persisted record with no
/// bridge, token refresh or network call. A new ID is claimed, rechecked right before the single
/// provider POST, and settled exactly once.
pub async fn redeem(
    caller: &AuthenticatedCaller,
    request: RedeemReset,
) -> anyhow::Result<ResetOperation> {
    caller.verify().await?;
    if let Some(existing) = reset_owner(caller)
        .inspect(caller.principal().user_id(), &request.operation_id)
        .await?
    {
        if !same_reset(&existing, &request) {
            return Err(Failure::Conflict.into());
        }
        return Ok(existing);
    }
    let admission = admit(caller).await?;
    let owned = caller.clone();
    run_owned(caller, admission, async move {
        redeem_owned(&owned, request).await
    })
    .await
}

/// Settles what can be settled without starting a new reset. CheckingOutcome asks the provider's
/// read-only reconciliation, and Confirmed refreshes the allowance. Claimed and Dispatching belong to
/// the live redeem or to startup recovery, so they are returned unchanged.
pub async fn check(
    caller: &AuthenticatedCaller,
    operation_id: &str,
) -> anyhow::Result<ResetOperation> {
    caller.verify().await?;
    let operation = reset_owner(caller)
        .inspect(caller.principal().user_id(), operation_id)
        .await?
        .ok_or(Failure::NotFound)?;
    match operation.state {
        ResetState::CheckingOutcome | ResetState::Confirmed => {
            let admission = admit(caller).await?;
            let owned = caller.clone();
            run_owned(caller, admission, async move {
                check_owned(&owned, operation).await
            })
            .await
        }
        _ => Ok(operation),
    }
}

/// Settles claims interrupted by a crash. It runs under the exclusive installation lease before any
/// provider work can start, and it never calls a bridge.
pub async fn recover(database: &Database) -> anyhow::Result<()> {
    let settled = queries::recover_interrupted(database, now()).await?;
    if settled > 0 {
        tracing::info!(
            settled,
            "Settled interrupted banked-reset claims from local state. No provider request was sent."
        );
    }
    Ok(())
}

/// Runs on the owned task. The owner claims the operation, rechecks authority, sends at most one
/// POST and settles the result. Only a confirmed reset triggers the allowance refresh.
async fn redeem_owned(
    caller: &AuthenticatedCaller,
    request: RedeemReset,
) -> anyhow::Result<ResetOperation> {
    let bridge = codex_bridge(caller, &request.provider_id, &request.account_id).await?;
    let owner = reset_owner(caller);
    let principal = caller.principal().user_id();
    let authority = CallerResetAuthority { caller };
    let operation = owner
        .redeem(&bridge, &authority, principal, request.clone(), None)
        .await?;
    if operation.state == ResetState::Confirmed {
        settle_confirmed(caller, &bridge, &request).await;
    }
    owner
        .inspect(principal, &request.operation_id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("Reset operation missing"))
}

async fn check_owned(
    caller: &AuthenticatedCaller,
    operation: ResetOperation,
) -> anyhow::Result<ResetOperation> {
    let request = RedeemReset {
        provider_id: operation.provider_id.clone(),
        account_id: operation.account_id.clone(),
        operation_id: operation.operation_id.clone(),
        expected_quota_revision: operation.quota_revision,
    };
    let principal = caller.principal().user_id();
    let owner = reset_owner(caller);
    match operation.state {
        ResetState::CheckingOutcome => {
            let bridge = codex_bridge(caller, &request.provider_id, &request.account_id).await?;
            owner.reconcile(&bridge, principal, &request).await
        }
        // Only Confirmed reaches here; the refresh is best effort and the operation is returned either way.
        _ => {
            caller.verify().await?;
            if !owner.verify_recovery(principal, &request).await? {
                if let Ok(bridge) =
                    codex_bridge(caller, &request.provider_id, &request.account_id).await
                {
                    settle_confirmed(caller, &bridge, &request).await;
                }
            }
            owner
                .inspect(principal, &request.operation_id)
                .await?
                .ok_or_else(|| anyhow::anyhow!("Reset operation missing"))
        }
    }
}

/// The consumed reset is already durable, so a failed allowance refresh cannot change its outcome.
/// The operation stays Confirmed and locked, and Check runs this again.
async fn settle_confirmed(
    caller: &AuthenticatedCaller,
    bridge: &CodexResetBridge,
    request: &RedeemReset,
) {
    let refreshed = async {
        caller.verify().await?;
        bridge.refresh_and_publish().await?;
        reset_owner(caller)
            .verify_recovery(caller.principal().user_id(), request)
            .await?;
        Ok::<(), anyhow::Error>(())
    }
    .await;
    if refreshed.is_err() {
        tracing::warn!(
            operation_id = %request.operation_id,
            "Allowance refresh after a confirmed banked reset did not finish. Check retries it."
        );
    }
}

/// The adapter checks ownership and enablement before binding the bridge to the account.
/// The bridge verifies upstream identity in its authenticated usage read.
async fn codex_bridge(
    caller: &AuthenticatedCaller,
    provider_id: &str,
    account_id: &str,
) -> anyhow::Result<CodexResetBridge> {
    if provider_id != CODEX {
        return Err(Failure::Unavailable.into());
    }
    let resources = caller.resources();
    crate::providers::adapters::openai::codex_signin::reset_bridge(
        &resources.store.database,
        &resources.credentials,
        &resources.handles.provider_operations,
        &ResetProof::Manual(caller.clone()),
        caller.principal().user_id(),
        account_id,
    )
    .await
    .map_err(|_| Failure::Unavailable.into())
}

/// Effect-time authority for a manual reset. Automatic work demand never applies. The original caller
/// proof and the account's current enablement are checked right before the POST.
struct CallerResetAuthority<'a> {
    caller: &'a AuthenticatedCaller,
}
impl ResetEffectAuthority for CallerResetAuthority<'_> {
    async fn recheck(
        &self,
        principal: &str,
        provider: &str,
        account: &str,
        demand: Option<&AuthorizedDemand>,
    ) -> anyhow::Result<()> {
        anyhow::ensure!(
            demand.is_none(),
            "Manual reset cannot use automatic work demand"
        );
        anyhow::ensure!(
            principal == self.caller.principal().user_id(),
            "Reset caller changed"
        );
        // verify() also refuses a stopping runtime and a session or device whose epoch moved.
        self.caller.verify().await?;
        let account = owned_account(
            &self.caller.resources().store.database,
            principal,
            provider,
            account,
        )
        .await?;
        anyhow::ensure!(account.enabled, "Account is disabled");
        Ok(())
    }
}

impl crate::credentials::service::WriteProof for CallerResetAuthority<'_> {
    fn verify_in_transaction<'a, 'd: 'a>(
        &'a self,
        tx: &'a mut crate::storage::db::Transaction<'d>,
    ) -> futures_util::future::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move { self.caller.verify_in_transaction(tx).await })
    }
}

fn reset_owner(caller: &AuthenticatedCaller) -> ResetOwner {
    ResetOwner::new(caller.resources().store.database.clone())
}

async fn admit(caller: &AuthenticatedCaller) -> anyhow::Result<Admission> {
    let resources = caller.resources();
    caller
        .admit_for(
            &resources.store.database,
            caller.principal().user_id(),
            &resources.credentials,
        )
        .await
}

/// Runs one provider effect on an owned task. Dropping the HTTP future does not cancel it, and the
/// admission is held until the effect has really finished.
async fn run_owned<T: Send + 'static>(
    caller: &AuthenticatedCaller,
    admission: Admission,
    effect: impl Future<Output = anyhow::Result<T>> + Send + 'static,
) -> anyhow::Result<T> {
    let task = caller
        .owner()
        .spawn(OwnedWork::Effect, None, async move {
            let _admission = admission;
            effect.await
        })
        .ok_or_else(|| anyhow::anyhow!("Provider runtime stopped before reset dispatch."))?;
    task.await.map_err(|_| {
        anyhow::anyhow!("Reset outcome not confirmed; inspect the retained operation.")
    })?
}

#[cfg(test)]
mod tests;
