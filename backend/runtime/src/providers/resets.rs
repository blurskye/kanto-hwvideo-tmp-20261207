//! Banked benefit owner, independent of dashboard refresh. No provider purchases or inference.
//! Codex's primary backend client documents authenticated reset-credit HTTP operations.
//! The concrete bridge uses the existing adapter's protected account/network capture, never
//! unrelated CLI credentials. Caller-facing manual flows live in `resets::manual`.
use crate::{
    configuration::network::HttpDispatchGuard,
    credentials::service::WriteProof,
    identity::caller::AuthenticatedCaller,
    providers::usage_reporting::{authorize, bounded, now, subject_key},
    storage::db::{
        queries::providers::{reset_operations as queries, usage_reporting as usage_queries},
        Database, Transaction,
    },
};
use futures_util::future::BoxFuture;
use kanto_contracts::providers::usage::reporting::*;
use std::{future::Future, pin::Pin};

pub mod codex;
pub mod manual;

/// Only connections with an installed account-bound reset bridge are supported.
/// Redemption still needs verified identity and fresh exhaustion evidence.
pub fn support(provider: &str, method: &str) -> ResetSupport {
    if provider == "openai" && method == "codex_signin" {
        return ResetSupport::Supported {
            protocol: "Codex reset credits".into(),
        };
    }
    ResetSupport::Unavailable {
        reason: "Banked resets are not available for this connection.".into(),
        evidence: None,
    }
}

/// Narrow authenticated existing-engine bridge. Must never read unrelated CLI credentials or
/// choose a different account. Errors after dispatch are unknown, not permission to retry.
pub type ResetDispatchGuard<'effect> = std::sync::Arc<
    dyn Fn() -> std::pin::Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + 'effect>>
        + Send
        + Sync
        + 'effect,
>;
pub trait ResetBridge: Send + Sync {
    fn supports(&self, provider: &str, account: &str) -> bool;
    fn consume<'effect>(
        &'effect self,
        provider: &'effect str,
        account: &'effect str,
        operation: &'effect str,
        benefit: &'effect str,
        before_effect: ResetDispatchGuard<'effect>,
    ) -> impl Future<Output = anyhow::Result<ResetResult>> + Send + 'effect;
    /// Read/reconcile the SAME operation identity; not another consumption request.
    fn reconcile(
        &self,
        provider: &str,
        account: &str,
        operation: &str,
    ) -> impl Future<Output = anyhow::Result<ResetResult>>;
}
/// Existing runtime work/grant owner rechecks cancellation/budgets/ordinary pool capacity just
/// before the effect. Captured demand is provenance, not current permission.
pub trait ResetEffectAuthority: Send + Sync + WriteProof {
    fn verify_effect_in<'a, 'd: 'a>(
        &'a self,
        tx: &'a mut Transaction<'d>,
        _provider: &'a str,
        _account: &'a str,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        self.verify_in_transaction(tx)
    }

    fn recheck(
        &self,
        principal: &str,
        provider: &str,
        account: &str,
        demand: Option<&AuthorizedDemand>,
    ) -> impl Future<Output = anyhow::Result<()>> + Send;
}
/// Typed refusals from the owner and the manual flows. The API maps them to status codes; every
/// other error is internal and is never shown to a client.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    NotFound,
    /// The displayed evidence is stale or unconfirmed; check the allowance again.
    RefreshNeeded,
    /// Current evidence does not show a usable reset for this account.
    NotEligible,
    /// The account reserve keeps every available reset unspent.
    Reserved,
    /// Another reset holds the account or subject, or the operation ID names a different reset.
    Conflict,
    /// The account cannot be bound to a verified reset bridge right now.
    Unavailable,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NotFound => "Reset operation was not found.",
            Self::RefreshNeeded => "Check the allowance again; the reset state shown is not current.",
            Self::NotEligible => "No verified reset is available for this account right now.",
            Self::Reserved => "Your reset reserve keeps the available resets unspent.",
            Self::Conflict => "Another reset is in progress for this account. Check its outcome first.",
            Self::Unavailable => "This account cannot use a reset right now. Check that it is enabled and signed in, then try again.",
        })
    }
}
impl std::error::Error for Failure {}
/// An operation ID names one reset. A retry must match the account, provider and quota revision the
/// reset was created with.
fn same_reset(operation: &ResetOperation, request: &RedeemReset) -> bool {
    operation.account_id == request.account_id
        && operation.provider_id == request.provider_id
        && operation.quota_revision == request.expected_quota_revision
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResetResult {
    Consumed,
    NotConsumed,
    Unknown,
}
/// Original authority behind one reset bridge. A manual reset carries the verified caller, whose
/// session or device proof is rechecked before each provider touch and inside each write that
/// persists or publishes provider state. An automatic reset carries no caller: its demand owner
/// rechecks authority before each physical POST, as before.
#[derive(Clone)]
pub(crate) enum ResetProof {
    Manual(AuthenticatedCaller),
    Automatic {
        database: Database,
        run: String,
        principal: String,
    },
}
impl ResetProof {
    pub(crate) async fn verify(&self) -> anyhow::Result<()> {
        match self {
            Self::Manual(caller) => caller.verify().await,
            Self::Automatic { database, .. } => {
                let mut tx = database.transaction().await?;
                self.verify_in_transaction(&mut tx).await
            }
        }
    }
}
impl WriteProof for ResetProof {
    fn verify_in_transaction<'a, 'd: 'a>(
        &'a self,
        tx: &'a mut Transaction<'d>,
    ) -> BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            match self {
                Self::Manual(caller) => caller.verify_in_transaction(tx).await,
                Self::Automatic { run, principal, .. } => {
                    crate::storage::db::queries::runs::original_authority::require_current_run_in(
                        tx, run,
                    )
                    .await?;
                    anyhow::ensure!(
                        crate::storage::db::queries::providers::reset_operations::model_budget_eligible_in(
                            tx, principal, run, crate::providers::usage_reporting::now(),
                        ).await?,
                        "Automatic reset work stopped or its budget expired."
                    );
                    Ok(())
                }
            }
        })
    }
}
/// The shared HTTP guard reuses the caller proof above, so each captured request is refused before
/// its physical send if the original authority has gone.
impl HttpDispatchGuard for ResetProof {
    fn authorize(&self) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move { self.verify().await })
    }
    fn authorize_after_transport(
        &self,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send + '_>> {
        Box::pin(async move { self.verify().await })
    }
}
/// Runtime-owned eligible demand, never deserialize from ingress. Automatic resets are accepted
/// only after the existing router checks ordinary capacity, grants, cancellation and work limits.
pub struct AuthorizedDemand {
    pub work_id: String,
    pub policy: ResetPolicy,
    pub ordinary_pool_capacity: OrdinaryCapacity,
    pub pool_reset_authorized: bool,
    pub cancelled: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrdinaryCapacity {
    Available,
    ConfirmedExhausted,
    Unknown,
}
#[derive(Clone)]
pub struct ResetOwner {
    database: Database,
}
impl ResetOwner {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
    pub async fn inspect(
        &self,
        principal: &str,
        id: &str,
    ) -> anyhow::Result<Option<ResetOperation>> {
        authorize(&self.database, principal).await?;
        bounded(id)?;
        queries::operation(&self.database, principal, id).await
    }
    pub async fn save_policy(
        &self,
        principal: &str,
        provider: &str,
        account: &str,
        expected: u64,
        mode: ResetPolicy,
        reserve: u64,
        daily: Option<u64>,
        work: Option<u64>,
    ) -> anyhow::Result<()> {
        crate::providers::accounts::observation::owned_account(
            &self.database,
            principal,
            provider,
            account,
        )
        .await?;
        anyhow::ensure!(
            expected < i64::MAX as u64
                && reserve <= 100000
                && daily.is_none_or(|v| v <= 100000)
                && work.is_none_or(|v| v <= 100000),
            "Invalid reset policy bounds"
        );
        anyhow::ensure!(
            queries::save_policy(
                &self.database,
                principal,
                account,
                expected,
                mode,
                reserve,
                daily,
                work
            )
            .await?,
            "Reset policy changed"
        );
        Ok(())
    }
    pub async fn redeem(
        &self,
        bridge: &impl ResetBridge,
        authority: &impl ResetEffectAuthority,
        principal: &str,
        request: RedeemReset,
        demand: Option<&AuthorizedDemand>,
    ) -> anyhow::Result<ResetOperation> {
        authorize(&self.database, principal).await?;
        bounded(&request.operation_id)?;
        bounded(&request.provider_id)?;
        bounded(&request.account_id)?;
        if let Some(existing) =
            queries::operation(&self.database, principal, &request.operation_id).await?
        {
            if !same_reset(&existing, &request) {
                return Err(Failure::Conflict.into());
            }
            // A retry returns the persisted record and never dispatches again. Startup recovery
            // settles interrupted claims, so no retry chooses a new target.
            return Ok(existing);
        }
        if !bridge.supports(&request.provider_id, &request.account_id) {
            return Err(Failure::Unavailable.into());
        }
        crate::providers::accounts::observation::owned_account(
            &self.database,
            principal,
            &request.provider_id,
            &request.account_id,
        )
        .await?;
        let time = now();
        let quota = usage_queries::quota(&self.database, principal, &request.account_id)
            .await?
            .ok_or(Failure::RefreshNeeded)?;
        anyhow::ensure!(
            quota.provider_id == request.provider_id,
            "Quota provider does not match the reset"
        );
        if quota.revision != request.expected_quota_revision
            || quota.observed_at > time
            || time >= quota.fresh_until
        {
            return Err(Failure::RefreshNeeded.into());
        }
        match quota.ordinary_usage_allowed {
            Some(false) => {}
            None => return Err(Failure::RefreshNeeded.into()),
            // A usable ordinary allowance means no reset is needed.
            Some(true) => return Err(Failure::NotEligible.into()),
        }
        let policy = queries::policy(&self.database, principal, &request.account_id).await?;
        if let Some(d) = demand {
            bounded(&d.work_id)?;
            anyhow::ensure!(
                !d.cancelled
                    && d.pool_reset_authorized
                    && policy.mode != ResetPolicy::ManualOnly
                    && d.policy != ResetPolicy::ManualOnly,
                "Automatic reset is not authorized"
            );
            anyhow::ensure!(
                d.ordinary_pool_capacity == OrdinaryCapacity::ConfirmedExhausted,
                "Usable or unverified ordinary pool capacity must not spend resets"
            );
            // Stricter account or selected pool policy wins. No dashboard supplies demand.
            if policy.mode == ResetPolicy::OnPoolExhaustion
                || d.policy == ResetPolicy::OnPoolExhaustion
            {
                anyhow::ensure!(
                    d.ordinary_pool_capacity == OrdinaryCapacity::ConfirmedExhausted,
                    "Ordinary pool capacity first"
                );
            }
        }
        let count = quota.available_reset_count.ok_or(Failure::RefreshNeeded)?;
        if count <= policy.reserve {
            return Err(Failure::Reserved.into());
        }
        let benefit = quota
            .benefits
            .as_ref()
            .and_then(|benefits| {
                benefits
                    .iter()
                    .filter(|b| {
                        b.available
                            && b.expires_at.is_none_or(|expiry| expiry > time)
                            && !b.affected_windows.is_empty()
                            && b.affected_windows
                                .iter()
                                .all(|id| quota.windows.iter().any(|m| &m.window.id == id))
                    })
                    .min_by_key(|b| b.expires_at.unwrap_or(i64::MAX))
            })
            .ok_or(Failure::NotEligible)?;
        let claimed = queries::claim(
            &self.database,
            principal,
            &request,
            &subject_key(&quota),
            &benefit.id,
            demand.map(|d| d.work_id.as_str()),
            policy.revision,
            time,
            demand.is_some(),
        )
        .await?;
        if !claimed {
            // Another reset holds the account or subject, or the account, quota or policy moved.
            return Err(Failure::Conflict.into());
        }
        let predispatch = async {
            authorize(&self.database, principal).await?;
            anyhow::ensure!(
                demand.is_none_or(|d| !d.cancelled),
                "Work was cancelled before reset effect"
            );
            authority
                .recheck(principal, &request.provider_id, &request.account_id, demand)
                .await?;
            anyhow::ensure!(
                queries::dispatch(
                    &self.database,
                    principal,
                    &request.operation_id,
                    policy.revision,
                    now()
                )
                .await?,
                "Reset authority changed before dispatch"
            );
            Ok::<(), anyhow::Error>(())
        }
        .await;
        if let Err(error) = predispatch {
            // No bridge has been invoked. Positive non-dispatch may close the
            // claim, including after revocation. A failed write remains locked.
            queries::transition(
                &self.database,
                principal,
                &request.operation_id,
                ResetState::Claimed,
                ResetState::NotConsumed,
                now(),
            )
            .await?;
            return Err(error);
        }
        // This callback is consumed at the bridge's LAST physical POST boundary,
        // after credential/transport preparation. A prior early check is not a grant.
        // Erase this real borrowed late-check future at its Fn boundary; do
        // not manufacture static authority or drop the physical POST guard.
        let before_effect: ResetDispatchGuard<'_> = std::sync::Arc::new(|| {
            Box::pin(async {
                authorize(&self.database, principal).await?;
                authority
                    .recheck(principal, &request.provider_id, &request.account_id, demand)
                    .await?;
                // The original authority and the effect are checked in one writer transaction: a
                // revocation that commits first refuses the effect, and a recorded effect keeps it.
                let mut tx = self.database.write_transaction().await?;
                authority
                    .verify_effect_in(&mut tx, &request.provider_id, &request.account_id)
                    .await?;
                anyhow::ensure!(
                    queries::effect_current(
                        &mut tx,
                        principal,
                        &request.operation_id,
                        policy.revision,
                        now()
                    )
                    .await?,
                    "Reset account/quota/subject/policy changed before physical dispatch."
                );
                tx.commit().await?;
                Ok(())
            })
        });
        let result = bridge
            .consume(
                &request.provider_id,
                &request.account_id,
                &request.operation_id,
                &benefit.id,
                before_effect,
            )
            .await
            .unwrap_or(ResetResult::Unknown);
        let next = match result {
            ResetResult::Consumed => ResetState::Confirmed,
            ResetResult::NotConsumed => ResetState::NotConsumed,
            ResetResult::Unknown => ResetState::CheckingOutcome,
        };
        // If persistence fails after external effect, Dispatching remains locked for reconciliation.
        anyhow::ensure!(
            queries::transition(
                &self.database,
                principal,
                &request.operation_id,
                ResetState::Dispatching,
                next,
                now()
            )
            .await?,
            "Reset settlement changed"
        );
        self.inspect(principal, &request.operation_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Reset operation missing"))
    }
    /// Parent recovery calls with frozen protected bridge bindings. Never invokes consume again.
    pub async fn reconcile(
        &self,
        bridge: &impl ResetBridge,
        principal: &str,
        request: &RedeemReset,
    ) -> anyhow::Result<ResetOperation> {
        authorize(&self.database, principal).await?;
        let operation = self
            .inspect(principal, &request.operation_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Reset operation missing"))?;
        anyhow::ensure!(
            operation.account_id == request.account_id
                && operation.provider_id == request.provider_id
                && operation.quota_revision == request.expected_quota_revision
                && bridge.supports(&request.provider_id, &request.account_id),
            "Reset binding unavailable"
        );
        if matches!(
            operation.state,
            ResetState::Dispatching | ResetState::CheckingOutcome
        ) {
            let outcome = bridge
                .reconcile(
                    &request.provider_id,
                    &request.account_id,
                    &request.operation_id,
                )
                .await
                .unwrap_or(ResetResult::Unknown);
            let next = match outcome {
                ResetResult::Consumed => ResetState::Confirmed,
                ResetResult::NotConsumed => ResetState::NotConsumed,
                ResetResult::Unknown => ResetState::CheckingOutcome,
            };
            queries::transition(
                &self.database,
                principal,
                &request.operation_id,
                operation.state,
                next,
                now(),
            )
            .await?;
        }
        self.inspect(principal, &request.operation_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Reset operation missing"))
    }
    /// A confirmed consumption alone is NOT recovery. A newer provider-confirmed allowance sample
    /// must be persisted, and remain current, before the subject lock can release waiting work.
    pub async fn verify_recovery(
        &self,
        principal: &str,
        request: &RedeemReset,
    ) -> anyhow::Result<bool> {
        authorize(&self.database, principal).await?;
        let operation = self
            .inspect(principal, &request.operation_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Reset operation missing"))?;
        anyhow::ensure!(
            operation.account_id == request.account_id
                && operation.provider_id == request.provider_id
                && operation.quota_revision == request.expected_quota_revision,
            "Reset binding changed"
        );
        queries::verify_recovery(&self.database, principal, request, now()).await
    }
}

#[cfg(test)]
mod tests;
