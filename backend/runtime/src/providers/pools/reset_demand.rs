//! Explicit, just-in-time reset demand for the existing work/provider owner.
//! No dashboard/refresh invokes this. Unsupported account bridges spend nothing.
use super::*;
use crate::providers::resets::{
    AuthorizedDemand, OrdinaryCapacity, ResetEffectAuthority, ResetOwner,
};
use kanto_contracts::providers::usage::reporting::{
    RedeemReset, ResetOperation, ResetPolicy, ResetState,
};
use std::{future::Future, pin::Pin, sync::Arc};

/// Owned captures from the SAME operation/runtime. No borrowed RunContext or
/// independently elided work strings cross the existing reset callback boundary.
pub(crate) struct PoolResetAuthority {
    pub database: Database,
    pub selected: AcceptedSelection,
    pub run_id: String,
    /// Stable accepted work identity supplied by the task/continuation owner.
    pub work_id: String,
    pub required: CapabilityRequirements,
    pub continuity: Continuity,
    pub lifecycle: Arc<crate::resources::RuntimeLifecycle>,
}
impl PoolResetAuthority {
    fn proof(&self) -> crate::providers::resets::ResetProof {
        crate::providers::resets::ResetProof::Automatic {
            database: self.database.clone(),
            run: self.run_id.clone(),
            principal: self.selected.principal().to_owned(),
        }
    }
    pub(crate) async fn demand(&self) -> anyhow::Result<Option<AuthorizedDemand>> {
        let mut tx = self.database.transaction().await?;
        self.demand_in(&mut tx, None).await
    }

    async fn demand_in(
        &self,
        tx: &mut crate::storage::db::Transaction<'_>,
        target: Option<(&str, &str)>,
    ) -> anyhow::Result<Option<AuthorizedDemand>> {
        if !valid_id(&self.work_id) {
            return Err(Failure::Denied.into());
        }
        let Some(pool) = &self.selected.pool else {
            return Ok(None);
        };
        if pool.configuration.reset_policy == ResetPolicy::ManualOnly {
            return Ok(None);
        }
        authorize(tx, self.selected.principal()).await?;
        if !queries::run_allowed(tx, self.selected.principal(), &self.run_id).await? {
            return Err(Failure::Denied.into());
        }
        routing::check_current_pool(tx, &self.selected).await?;
        if self.lifecycle.is_stopping()
            || !crate::storage::db::queries::providers::reset_operations::model_budget_eligible_in(
                tx,
                self.selected.principal(),
                &self.run_id,
                crate::providers::usage_reporting::now(),
            )
            .await?
        {
            return Ok(None);
        }
        let Some(routes) = self.routes(tx, pool).await? else {
            return Ok(None);
        };
        // The remaining routes must all be exhausted and otherwise ready.
        let eligible = routes
            .iter()
            .filter(|r| r.only_capacity_blocks())
            .collect::<Vec<_>>();
        if eligible.is_empty()
            || target.is_some_and(|(provider, account)| {
                !eligible.iter().any(|candidate| {
                    candidate.route.provider_id == provider && candidate.route.account_id == account
                })
            })
            || eligible.iter().any(|r| {
                !r.view.reasons.contains(&RouteUnavailable::QuotaExhausted)
                    || r.view.reasons.contains(&RouteUnavailable::CoolingDown)
                    || r.view.reasons.contains(&RouteUnavailable::SharedCapacity)
            })
        {
            return Ok(None);
        }
        Ok(Some(AuthorizedDemand {
            work_id: self.work_id.clone(),
            policy: pool.configuration.reset_policy,
            ordinary_pool_capacity: OrdinaryCapacity::ConfirmedExhausted,
            pool_reset_authorized: true,
            cancelled: false,
        }))
    }
    pub(super) async fn exhausted_routes(&self) -> anyhow::Result<Vec<ConcreteRoute>> {
        let Some(pool) = &self.selected.pool else {
            return Ok(Vec::new());
        };
        let mut tx = self.database.transaction().await?;
        routing::check_current_pool(&mut tx, &self.selected).await?;
        let Some(routes) = self.routes(&mut tx, pool).await? else {
            return Ok(Vec::new());
        };
        Ok(routes
            .into_iter()
            .filter(|candidate| {
                !candidate.view.reasons.is_empty()
                    && candidate
                        .view
                        .reasons
                        .iter()
                        .all(|reason| *reason == RouteUnavailable::QuotaExhausted)
            })
            .map(|candidate| candidate.route)
            .collect())
    }
    async fn routes(
        &self,
        tx: &mut Transaction<'_>,
        pool: &PoolView,
    ) -> anyhow::Result<Option<Vec<routing::Candidate>>> {
        let limits = &pool.configuration.limits;
        let pressure =
            queries::pool_pressure(tx, &pool.id, limits.reserved_tokens.is_some()).await?;
        if pressure.active >= u64::from(limits.concurrent_operations)
            || routing::pool_limit(pool, &pressure, 0)
        {
            return Ok(None);
        }
        let required = capabilities::merge(
            self.selected
                .alias
                .as_ref()
                .map(|alias| &alias.requirements),
            &self.required,
        )?;
        let mut routes = routing::candidates_with_limit(
            tx,
            &self.selected,
            &required,
            &self.continuity,
            crate::providers::usage_reporting::now(),
            false,
        )
        .await?;
        let remaining = limits
            .reserved_tokens
            .map(|limit| limit.saturating_sub(pressure.tokens));
        for route in &mut routes {
            let _ = routing::native_tokens(route, &required, remaining);
        }
        Ok(Some(routes))
    }

    // This leaf has ONE real spending-capable bridge. A concrete boundary
    // establishes Send for its actual future, not an invented promise for every
    // implementation of ResetBridge's unconstrained future-returning methods.
    pub(crate) fn redeem<'effect>(
        &'effect self,
        bridge: &'effect crate::providers::resets::codex::CodexResetBridge,
        request: RedeemReset,
    ) -> Pin<Box<dyn Future<Output = anyhow::Result<ResetOperation>> + Send + 'effect>> {
        Box::pin(async move {
            crate::runs::service::require_current_authority(&self.database, &self.run_id).await?;
            let demand = self.demand().await?.ok_or_else(|| anyhow::anyhow!("Ordinary eligible pool capacity is available, unknown, or reset policy is manual; no benefit was spent."))?;
            self.recheck(
                self.selected.principal(),
                &request.provider_id,
                &request.account_id,
                Some(&demand),
            )
            .await?;
            ResetOwner::new(self.database.clone())
                .redeem(
                    bridge,
                    self,
                    self.selected.principal(),
                    request,
                    Some(&demand),
                )
                .await
        })
    }
}
impl crate::credentials::service::WriteProof for PoolResetAuthority {
    fn verify_in_transaction<'a, 'd: 'a>(
        &'a self,
        tx: &'a mut crate::storage::db::Transaction<'d>,
    ) -> futures_util::future::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            anyhow::ensure!(!self.lifecycle.is_stopping(), "Runtime is stopping.");
            crate::credentials::service::WriteProof::verify_in_transaction(&self.proof(), tx).await
        })
    }
}
impl ResetEffectAuthority for PoolResetAuthority {
    fn verify_effect_in<'a, 'd: 'a>(
        &'a self,
        tx: &'a mut crate::storage::db::Transaction<'d>,
        provider: &'a str,
        account: &'a str,
    ) -> futures_util::future::BoxFuture<'a, anyhow::Result<()>> {
        Box::pin(async move {
            crate::credentials::service::WriteProof::verify_in_transaction(self, tx).await?;
            anyhow::ensure!(
                self.demand_in(tx, Some((provider, account)))
                    .await?
                    .is_some(),
                "Ordinary pool capacity or reset authority changed; no reset dispatch."
            );
            Ok(())
        })
    }

    async fn recheck(
        &self,
        principal: &str,
        provider: &str,
        account: &str,
        demand: Option<&AuthorizedDemand>,
    ) -> anyhow::Result<()> {
        if principal != self.selected.principal() {
            return Err(Failure::Denied.into());
        }
        let Some(demand) = demand else {
            return Err(Failure::Denied.into());
        };
        if demand.work_id != self.work_id {
            return Err(Failure::Denied.into());
        }
        crate::runs::service::require_current_authority(&self.database, &self.run_id).await?;
        let current = self.demand().await?.ok_or_else(|| {
            anyhow::anyhow!("Ordinary pool capacity or reset authority changed; no reset dispatch.")
        })?;
        if current.policy != demand.policy {
            return Err(Failure::Conflict.into());
        }
        if !self
            .selected
            .exact_targets()
            .iter()
            .any(|r| r.provider_id == provider && r.account_id == account)
        {
            return Err(Failure::Denied.into());
        }
        if !self
            .exhausted_routes()
            .await?
            .iter()
            .any(|route| route.provider_id == provider && route.account_id == account)
        {
            return Err(Failure::Denied.into());
        }
        Ok(())
    }
}

/// One just-in-time attempt owned by the EXISTING provider operation. It is
/// never called by dashboard/preflight or direct pins. No polling/new scheduler.
/// All captures are owned before returning: this future borrows no caller frame.
pub(crate) fn try_for_operation(
    context: &crate::runs::coordinator::RunContext<'_>,
    selected: &AcceptedSelection,
    run: &str,
    required: &CapabilityRequirements,
    continuity: &Continuity,
) -> Pin<Box<dyn Future<Output = anyhow::Result<bool>> + Send + 'static>> {
    let database = context.database.clone();
    let credentials = context.credentials.clone();
    let operations = context.handles.provider_operations.clone();
    let lifecycle = context.handles.lifecycle.clone();
    let selected = selected.clone();
    let run = run.to_owned();
    let required = required.clone();
    let continuity = continuity.clone();
    Box::pin(async move {
        let Some((task, _root)) =
            crate::storage::db::queries::tasks::task_for_run(&database, &run).await?
        else {
            return Ok(false);
        };
        let authority = PoolResetAuthority {
            database: database.clone(),
            selected: selected.clone(),
            run_id: run,
            work_id: format!("task:{task}"),
            required,
            continuity,
            lifecycle,
        };
        if authority.demand().await?.is_none() {
            return Ok(false);
        }
        let owner = ResetOwner::new(database.clone());
        for target in authority.exhausted_routes().await? {
            if target.provider_id != "openai" {
                continue;
            }
            let reporting =
                crate::providers::usage_reporting::UsageReporting::new(database.clone());
            let mut quota = reporting
                .quota(selected.principal(), &target.account_id)
                .await?;
            let time = crate::providers::usage_reporting::now();
            if quota.as_ref().is_none_or(|q| {
                q.observed_at > time
                    || q.fresh_until <= time
                    || q.ordinary_usage_allowed.is_none()
                    || q.benefits.is_none()
            }) {
                // Reset demand must not depend on a recent manual allowance check.
                let refreshed = async {
                    let bridge = crate::providers::adapters::openai::codex_signin::reset_bridge(
                        &database,
                        &credentials,
                        &operations,
                        &authority.proof(),
                        selected.principal(),
                        &target.account_id,
                    )
                    .await?;
                    bridge.refresh_and_publish().await
                }
                .await;
                match refreshed {
                    Ok(sample) => quota = Some(sample),
                    Err(error) => {
                        tracing::debug!(error = %error, "Reset allowance refresh unavailable");
                        continue;
                    }
                }
            }
            let Some(quota) = quota else {
                continue;
            };
            let time = crate::providers::usage_reporting::now();
            if quota.observed_at > time || quota.fresh_until <= time {
                continue;
            }
            if quota.ordinary_usage_allowed == Some(true) {
                return Ok(true);
            }
            if quota.ordinary_usage_allowed != Some(false)
                || quota.benefits.as_ref().is_none_or(|rows| {
                    !rows
                        .iter()
                        .any(|b| b.available && b.expires_at.is_none_or(|expiry| expiry > time))
                })
            {
                continue;
            }
            let policy = crate::storage::db::queries::providers::reset_operations::policy(
                &database,
                selected.principal(),
                &target.account_id,
            )
            .await?;
            if policy.mode == ResetPolicy::ManualOnly
                || quota
                    .available_reset_count
                    .is_none_or(|n| n <= policy.reserve)
            {
                continue;
            }
            let bridge = crate::providers::adapters::openai::codex_signin::reset_bridge(
                &database,
                &credentials,
                &operations,
                &authority.proof(),
                selected.principal(),
                &target.account_id,
            )
            .await?;
            let request = RedeemReset {
                operation_id: uuid::Uuid::new_v4().to_string(),
                provider_id: target.provider_id.clone(),
                account_id: target.account_id.clone(),
                expected_quota_revision: quota.revision,
            };
            let operation = authority.redeem(&bridge, request.clone()).await?;
            match operation.state {
                ResetState::Confirmed => {}
                ResetState::NotConsumed => {
                    // No reset took effect. The ordinary reservation still checks
                    // current authority and limits if a route has recovered.
                    let mut tx = database.transaction().await?;
                    let routes = routing::candidates(
                        &mut tx,
                        &authority.selected,
                        &authority.required,
                        &authority.continuity,
                        crate::providers::usage_reporting::now(),
                    )
                    .await?;
                    return Ok(routes.iter().any(|route| route.view.reasons.is_empty()));
                }
                _ => {
                    anyhow::bail!("Reset consumption is not confirmed. The same subject remains locked; no reset or inference is replayed.");
                }
            }
            // Refresh after confirmed consumption, preserving the same subject.
            let bridge = crate::providers::adapters::openai::codex_signin::reset_bridge(
                &database,
                &credentials,
                &operations,
                &authority.proof(),
                selected.principal(),
                &target.account_id,
            )
            .await?;
            bridge.refresh_and_publish().await?;
            anyhow::ensure!(
                owner
                    .verify_recovery(selected.principal(), &request)
                    .await?,
                "Allowance recovery is not verified; no inference dispatch."
            );
            synchronize_usage_quota(
                &database,
                selected.principal(),
                &target.provider_id,
                &target.account_id,
                crate::providers::usage_reporting::now(),
            )
            .await?;
            return Ok(true);
        }
        Ok(false)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::db::queries::providers::pools::tests::fixture;
    #[tokio::test]
    async fn direct_or_manual_policy_does_not_mint_reset_demand() {
        let db = fixture().await;
        let selection = admit_selection(
            &db,
            "owner",
            ModelSelection::Direct {
                provider_id: "openai".into(),
                account_id: "a".into(),
                model_id: "gpt-6".into(),
                protocol: ModelProtocol::OpenAiResponses,
            },
            EngineRouting::ExactOnly,
        )
        .await
        .unwrap();
        let required = CapabilityRequirements::default();
        let continuity = Continuity::Portable { preferred: None };
        let lifecycle = crate::resources::RuntimeLifecycle::new_shared();
        let authority = PoolResetAuthority {
            database: db.clone(),
            selected: selection,
            run_id: "run".into(),
            work_id: "work".into(),
            required,
            continuity,
            lifecycle,
        };
        assert!(authority.demand().await.unwrap().is_none());
    }
}
