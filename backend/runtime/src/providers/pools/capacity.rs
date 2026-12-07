//! Record exact rejection cooldowns.

use super::*;

#[derive(Clone, Copy)]
pub(crate) enum CapacityCheck {
    Reserving,
    Dispatching,
}

pub(crate) async fn capacity_reasons(
    tx: &mut Transaction<'_>,
    route: &ExactRoute,
    account: (Option<&CapacityFacts>, u64),
    subject: (Option<&CapacityFacts>, u64),
    check: CapacityCheck,
    now: i64,
) -> anyhow::Result<Vec<RouteUnavailable>> {
    let (account_facts, account_active) = account;
    let (subject_facts, subject_active) = subject;
    let full = |active, limit: u16| match check {
        CapacityCheck::Reserving => active >= u64::from(limit),
        // Dispatch is already included in pressure; equality is permitted.
        CapacityCheck::Dispatching => active > u64::from(limit),
    };
    let cooling_down =
        |facts: &CapacityFacts| facts.cooldown_until.is_some_and(|until| now < until);
    let mut reasons = Vec::new();
    if full(
        account_active,
        account_facts.map_or(1, |facts| facts.max_concurrent),
    ) || subject_facts.is_some_and(|facts| full(subject_active, facts.max_concurrent))
    {
        reasons.push(RouteUnavailable::SharedCapacity);
    }
    let facts = || [account_facts, subject_facts].into_iter().flatten();
    // A predicted reset or stale availability TTL does not clear exhaustion.
    if facts().any(|facts| facts.quota_blocked == Some(true)) {
        reasons.push(RouteUnavailable::QuotaExhausted);
    }
    let mut cooling = facts().any(cooling_down);
    for key in [
        format!("provider:{}", route.provider_id),
        target_capacity_key(route)?,
    ] {
        cooling |= queries::capacity_facts(tx, &key)
            .await?
            .as_ref()
            .is_some_and(cooling_down);
    }
    if cooling {
        reasons.push(RouteUnavailable::CoolingDown);
    }
    Ok(reasons)
}

pub(crate) fn target_capacity_key(exact: &ExactRoute) -> anyhow::Result<String> {
    Ok(format!(
        "target:{}",
        uuid::Uuid::new_v5(&uuid::Uuid::NAMESPACE_URL, &serde_json::to_vec(exact)?)
    ))
}
pub(crate) async fn record_rejection_cooldown(
    database: &Database,
    rejection: &ConfirmedRejection,
    route: &ConcreteRoute,
    now: i64,
) -> anyhow::Result<()> {
    let Some(until) = rejection.cooldown_until else {
        return Ok(());
    };
    if until <= now {
        return Ok(());
    }
    if rejection.route != route.exact() || !rejection.domain.blocks(route) {
        return Err(Failure::Denied.into());
    }
    let mut tx = database.write_transaction().await?;
    record_rejection_cooldown_in(&mut tx, rejection, route, now).await?;
    tx.commit().await
}
pub(crate) async fn record_rejection_cooldown_in(
    tx: &mut Transaction<'_>,
    rejection: &ConfirmedRejection,
    route: &ConcreteRoute,
    now: i64,
) -> anyhow::Result<()> {
    if rejection.route != route.exact() || !rejection.domain.blocks(route) {
        return Err(Failure::Denied.into());
    }
    if let Some(until) = rejection.cooldown_until.filter(|until| *until > now) {
        queries::extend_cooldown(
            tx,
            &rejection.domain.capacity_key()?,
            until.min(now.saturating_add(3600)),
            now,
        )
        .await?;
    }
    Ok(())
}
