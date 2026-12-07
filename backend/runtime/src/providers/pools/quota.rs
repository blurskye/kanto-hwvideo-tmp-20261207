//! Best-effort allowance refresh and verified quota publication before routing.
use super::*;
use crate::storage::db::queries::providers::usage_reporting as usage_queries;
use futures_util::{stream::FuturesUnordered, StreamExt};

const REFRESH_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);
const REFRESH_INTERVAL: i64 = 180;

async fn within_refresh_budget<T>(
    refresh: impl std::future::Future<Output = T>,
) -> Result<T, tokio::time::error::Elapsed> {
    tokio::time::timeout(REFRESH_BUDGET, refresh).await
}

#[cfg(test)]
#[tokio::test(start_paused = true)]
async fn the_refresh_budget_bounds_a_hanging_refresh_to_three_seconds() {
    let start = tokio::time::Instant::now();
    assert!(within_refresh_budget(std::future::pending::<()>())
        .await
        .is_err());
    assert_eq!(start.elapsed(), std::time::Duration::from_secs(3));
}

/// Continuing chats use passive response observations. Only route selection for
/// a new/unavailable preference needs a bounded best-effort allowance read.
pub(crate) async fn refresh_pool_usage(
    context: &crate::runs::coordinator::RunContext<'_>,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
    selected: &AcceptedSelection,
    required: &CapabilityRequirements,
    continuity: &Continuity,
) {
    if !selected.is_pool() {
        return;
    }
    let refresh = async {
        let preferred = match continuity {
            Continuity::Portable { preferred } | Continuity::Http { preferred } => {
                preferred.as_ref()
            }
            Continuity::Opaque(owner) => Some(owner),
        };
        if let Some(preferred) = preferred {
            let mut tx = context.database.transaction().await?;
            let candidates = routing::candidates(
                &mut tx,
                selected,
                required,
                continuity,
                crate::providers::usage_reporting::now(),
            )
            .await?;
            if candidates
                .iter()
                .any(|c| c.view.reasons.is_empty() && c.route.exact() == *preferred)
            {
                return Ok::<(), anyhow::Error>(());
            }
        }
        let mut accounts = BTreeSet::new();
        let pending = FuturesUnordered::new();
        for route in selected.enabled_targets() {
            if matches!(route.provider_id.as_str(), "openai" | "claude")
                && accounts.insert(route.account_id.clone())
            {
                pending.push(async move {
                    if let Err(error) =
                        refresh_usage_if_expired(context, request, run, &route, None).await
                    {
                        tracing::debug!(error = %error, "Allowance refresh unavailable");
                    }
                    if let Err(error) = synchronize_usage_quota(
                        context.database,
                        selected.principal(),
                        &route.provider_id,
                        &route.account_id,
                        crate::providers::usage_reporting::now(),
                    )
                    .await
                    {
                        tracing::debug!(error = %error, "Allowance synchronization unavailable");
                    }
                });
            }
        }
        pending.collect::<Vec<_>>().await;
        Ok(())
    };
    match within_refresh_budget(refresh).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::debug!(error = %error, "Allowance refresh unavailable"),
        Err(_) => tracing::debug!("Allowance refresh timed out; routing with cached facts"),
    }
}

/// After an opted-in reset, obtain fresh allowance evidence through the new
/// run's ordinary guarded read path. Never spend a reset credit.
pub(crate) async fn refresh_resumed_usage(
    context: &crate::runs::coordinator::RunContext<'_>,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
) -> anyhow::Result<()> {
    let Some(ModelSelection::Direct {
        provider_id,
        account_id,
        model_id,
        protocol,
    }) = request.model_selection.as_ref()
    else {
        return Ok(());
    };
    if !matches!(provider_id.as_str(), "openai" | "claude") {
        return Ok(());
    }
    let Some(reset) =
        crate::storage::db::queries::runs::resume::continued_after_reset(context.database, run)
            .await?
    else {
        return Ok(());
    };
    let route = ExactRoute {
        provider_id: provider_id.clone(),
        account_id: account_id.clone(),
        model_id: model_id.clone(),
        protocol: *protocol,
    };
    let _ = within_refresh_budget(refresh_usage_if_expired(
        context,
        request,
        run,
        &route,
        Some(reset),
    ))
    .await;
    synchronize_usage_quota(
        context.database,
        request.execution_principal().ok_or(Failure::Denied)?,
        provider_id,
        account_id,
        crate::providers::usage_reporting::now(),
    )
    .await
}

/// Reuse the account-bound read-only discovery path only when its facts expire.
/// Provider response observations normally keep this cache warm.
async fn refresh_usage_if_expired(
    context: &crate::runs::coordinator::RunContext<'_>,
    request: &crate::runs::context::AdmittedRunRequest,
    run: &str,
    route: &ExactRoute,
    after_reset: Option<i64>,
) -> anyhow::Result<()> {
    let principal = request.execution_principal().ok_or(Failure::Denied)?;
    let _refresh = context.credentials.try_lock_account(&route.account_id)?;
    let now = crate::providers::usage_reporting::now();
    let reporting =
        crate::providers::usage_reporting::UsageReporting::new(context.database.clone());
    if crate::providers::usage_reporting::quota_decision(
        context.database,
        principal,
        &route.provider_id,
        &route.account_id,
        now,
    )
    .await?
    .is_some_and(|q| match after_reset {
        Some(reset) => q.has_allowance_observation && q.observed_at >= reset,
        None => q.fresh || now.saturating_sub(q.observed_at) < REFRESH_INTERVAL,
    }) {
        return Ok(());
    }
    let (revision, _) = crate::providers::accounts::observation::account_observation(
        context.database,
        principal,
        &route.provider_id,
        &route.account_id,
    )
    .await?;
    // A timeout still counts as an attempt, but must not replace the last windows.
    let retry_before = after_reset.unwrap_or_else(|| now.saturating_sub(REFRESH_INTERVAL - 1));
    if !usage_queries::record_refresh_attempt(
        context.database,
        principal,
        &route.provider_id,
        &route.account_id,
        revision,
        now,
        retry_before,
    )
    .await?
    {
        return Ok(());
    }
    let adapter = crate::providers::adapters::account_adapter(
        context.database,
        &route.provider_id,
        Some(&route.account_id),
    )
    .await
    .map_err(|_| Failure::Denied)?;
    let guard = crate::runs::execution::dispatch::provider_http_guard_with_receipt(
        context, request, run, None,
    );
    let client = crate::providers::data::AdapterClient::capture_account(
        context.database,
        &context.credentials,
        &context.handles.provider_operations,
        principal,
        adapter,
        &route.account_id,
    )
    .await?
    .with_runtime_data_dir(&context.data_dir)
    .with_dispatch_guard(guard.clone())
    .with_token_received(crate::credentials::service::rotation_callback(
        context.database,
        &context.credentials,
        Some(&route.account_id),
    ));
    let credential = crate::credentials::service::credential(
        context.database,
        &context.credentials,
        &route.account_id,
    )
    .await?
    .ok_or(Failure::Denied)?;
    let account =
        crate::storage::db::queries::providers::account_by_id(context.database, &route.account_id)
            .await?
            .ok_or(Failure::Denied)?;
    let remote = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        adapter.refresh_remote(&client, &credential, &account.region),
    )
    .await??;
    if let Some(credential) = &remote.updated_credential {
        crate::credentials::service::rotate_credential(
            context.database,
            &context.credentials,
            &route.account_id,
            credential,
        )
        .await?;
    }
    guard.authorize().await?;
    let observation = crate::providers::accounts::observation::Observation::from_remote(
        &route.provider_id,
        &remote,
        crate::providers::usage_reporting::now(),
    )?;
    let snapshot = crate::providers::accounts::observation::remote_quota_snapshot(
        &route.provider_id,
        &route.account_id,
        u64::try_from(revision)?,
        &observation,
        remote.codex_usage.as_ref(),
    );
    if snapshot.windows.is_empty() {
        return Ok(());
    }
    reporting.record_passive_quota(principal, &snapshot).await
}

pub(crate) async fn synchronize_usage_quota(
    database: &Database,
    principal: &str,
    provider: &str,
    account: &str,
    now: i64,
) -> anyhow::Result<()> {
    let Some(decision) = crate::providers::usage_reporting::quota_decision(
        database, principal, provider, account, now,
    )
    .await?
    else {
        return Ok(());
    };
    // An elapsed/stale sample is not proof that an exhausted account recovered.
    if !decision.fresh {
        return Ok(());
    }
    let mut tx = database.write_transaction().await?;
    authorize(&mut tx, principal).await?;
    let selected = queries::account_snapshot(&mut tx, principal, account, false)
        .await?
        .filter(|a| a.provider_id == provider)
        .ok_or(Failure::Denied)?;
    if !selected.enabled || !selected.valid {
        // Routing handles ineligible accounts; quota synchronization is optional.
        return Ok(());
    }
    if u64::try_from(selected.revision)? != decision.revision {
        return Err(Failure::Conflict.into());
    }
    let key = if let Some(subject) = decision.subject_key.strip_prefix("subject:") {
        if !valid_id(subject) {
            return Err(Failure::Denied.into());
        }
        // The reporting sample proves identity within this provider.
        let key = VerifiedQuotaSubject {
            issuer: provider.into(),
            identity: subject.into(),
        }
        .key()?;
        if !queries::bind_subject(&mut tx, account, &key).await? {
            // An active unbound request must finish before rebinding. Keep the
            // account's existing limits and let routing consider other members.
            tx.rollback().await?;
            return Ok(());
        }
        key
    } else {
        if decision.subject_key != format!("account:{account}") {
            return Err(Failure::Denied.into());
        }
        format!("account:{account}")
    };
    let previous = queries::capacity_facts(&mut tx, &key).await?;
    let observed_at = decision
        .observed_at_millis
        .map_or(decision.observed_at as f64, |millis| millis as f64 / 1000.0);
    let quota_revision = i64::try_from(decision.revision)?;
    let mut facts = previous.unwrap_or_else(|| CapacityFacts {
        key,
        revision: 0,
        max_concurrent: 1,
        quota_blocked: None,
        quota_observed_at: None,
        comparison_group: None,
        remaining_ppm: None,
        next_reset_at: None,
        recovery_at: None,
        quota_account: None,
        quota_revision: None,
        cooldown_until: None,
        observed_at,
        valid_until: decision.fresh_until,
    });
    let revision = facts.revision;
    let newer_windows = revision == 0
        || observed_at > facts.observed_at
        || (observed_at == facts.observed_at
            && facts.quota_account.as_deref() == Some(account)
            && facts
                .quota_revision
                .is_some_and(|previous| quota_revision > previous));
    // Windows and confirmed permission may come from different reads or accounts.
    let permission = decision
        .confirmed_exhausted
        .filter(|&(_, at)| facts.quota_observed_at.is_none_or(|previous| at > previous));
    if !newer_windows && permission.is_none() {
        tx.commit().await?;
        return Ok(());
    }
    if let Some((blocked, at)) = permission {
        facts.quota_blocked = Some(blocked);
        facts.quota_observed_at = Some(at);
    }
    if newer_windows {
        facts.comparison_group = decision.comparison_group;
        facts.remaining_ppm = decision.remaining_ppm;
        facts.next_reset_at = decision.next_reset_at;
        facts.recovery_at = decision.recovery_at;
        facts.quota_account = Some(account.to_owned());
        facts.quota_revision = Some(quota_revision);
        facts.observed_at = observed_at;
        facts.valid_until = decision.fresh_until;
    }
    facts.revision = revision.checked_add(1).ok_or(Failure::Conflict)?;
    if !queries::publish_capacity(&mut tx, &facts, revision).await? {
        return Err(Failure::Conflict.into());
    }
    tx.commit().await
}
