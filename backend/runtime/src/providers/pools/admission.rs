//! Preflight and admit captured model selections against current routing policy.

use super::*;

/// Safe catalog/preflight: no inference, reset spending or quota refresh.
pub async fn preflight(
    database: &Database,
    principal: &str,
    request: PreflightPool,
) -> anyhow::Result<PoolPreflight> {
    capabilities::validate_requirements(&request.requirements)?;
    let mut tx = database.transaction().await?;
    let accepted = resolve_selection(
        &mut tx,
        principal,
        request.selection.clone(),
        EngineRouting::NativePerOperation,
    )
    .await?;
    let candidates = routing::candidates(
        &mut tx,
        &accepted,
        &request.requirements,
        &Continuity::Portable { preferred: None },
        crate::storage::unix_timestamp()? as i64,
    )
    .await?;
    let caps = capabilities::intersection(
        &candidates
            .iter()
            .filter(|c| c.advertised)
            .map(|c| c.model.as_ref().map(|m| &m.capabilities))
            .collect::<Vec<_>>(),
    );
    Ok(PoolPreflight { selection: request.selection, routes: candidates.into_iter().map(|c| c.view).collect(), capabilities: caps,
        quota_support: "Only fresh backend-verified quota constraints block/rank routes. Missing or stale quota is unknown; account-wide reservations remain enforced. No reset is spent by preflight.".into() })
}

pub(crate) async fn admit_selection(
    database: &Database,
    principal: &str,
    selection: ModelSelection,
    engine: EngineRouting,
) -> anyhow::Result<AcceptedSelection> {
    let mut tx = database.transaction().await?;
    let accepted = resolve_selection(&mut tx, principal, selection, engine).await?;
    let routes = routing::candidates(
        &mut tx,
        &accepted,
        &accepted.requirements(),
        &Continuity::Portable { preferred: None },
        crate::storage::unix_timestamp()? as i64,
    )
    .await?;
    if !routes
        .iter()
        .any(|c| admission_eligible(&accepted, &c.view))
    {
        return Err(routing::no_routes(&accepted, routes));
    }
    Ok(accepted)
}

/// Accept a selection whose routes are checked when the operation reserves one,
/// against its own requirements. `admit_selection` checks them against
/// conversation requirements, which a media model does not meet.
pub(crate) async fn accept_selection(
    database: &Database,
    principal: &str,
    selection: ModelSelection,
    engine: EngineRouting,
) -> anyhow::Result<AcceptedSelection> {
    let mut tx = database.transaction().await?;
    resolve_selection(&mut tx, principal, selection, engine).await
}

async fn resolve_selection(
    tx: &mut Transaction<'_>,
    principal: &str,
    selection: ModelSelection,
    engine: EngineRouting,
) -> anyhow::Result<AcceptedSelection> {
    authorize(tx, principal).await?;
    let (pool, alias) = match &selection {
        ModelSelection::Direct {
            provider_id,
            account_id,
            model_id,
            ..
        } => {
            if !valid_id(provider_id)
                || !valid_id(account_id)
                || model_id.is_empty()
                || model_id.len() > 512
                || model_id.chars().any(char::is_control)
            {
                return Err(Failure::Denied.into());
            }
            (None, None)
        }
        ModelSelection::PoolAlias {
            pool_id,
            alias_id,
            revision,
        } => {
            if matches!(engine, EngineRouting::ExactOnly) {
                return Err(Failure::Unavailable(RouteUnavailable::EngineUnsupported).into());
            }
            let pool = queries::load(tx, principal, pool_id)
                .await?
                .ok_or(Failure::Denied)?;
            if pool.revision != *revision {
                return Err(Failure::Conflict.into());
            }
            if pool.retired {
                return Err(Failure::Unavailable(RouteUnavailable::PoolRetired).into());
            }
            if pool.configuration.paused {
                return Err(Failure::Unavailable(RouteUnavailable::PoolPaused).into());
            }
            let alias = pool
                .configuration
                .aliases
                .iter()
                .find(|a| a.id.as_deref() == Some(alias_id))
                .cloned()
                .ok_or(Failure::Conflict)?;
            (Some(pool), Some(alias))
        }
    };
    Ok(AcceptedSelection {
        principal: principal.into(),
        selection,
        pool,
        alias,
    })
}

/// Freeze a representative for the existing context/tool preparation. No spend
/// or reservation; each physical operation chooses again before dispatch.
pub(crate) async fn admission_route(
    database: &Database,
    accepted: &AcceptedSelection,
) -> anyhow::Result<ConcreteRoute> {
    let mut tx = database.transaction().await?;
    authorize(&mut tx, accepted.principal()).await?;
    routing::check_current_pool(&mut tx, accepted).await?;
    let continuity = Continuity::Portable { preferred: None };
    let mut candidates = routing::candidates(
        &mut tx,
        accepted,
        &accepted.requirements(),
        &continuity,
        crate::storage::unix_timestamp()? as i64,
    )
    .await?;
    // A representative is preparation, not authority to spend. Explicit reset
    // policy may accept exhausted work; its first dispatch MUST recover quota.
    for candidate in &mut candidates {
        if admission_eligible(accepted, &candidate.view) {
            candidate.view.reasons.clear();
        }
    }
    routing::choose(candidates, accepted, &continuity, "admission", 0, 0)
}

/// Recheck the captured selection INSIDE the normal admission writer. Pool
/// edits A-B-A still change revision; no current-default substitution.
pub(crate) async fn recheck_admission(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    principal: &str,
    minimum_input: u64,
) -> anyhow::Result<()> {
    if accepted.principal() != principal {
        return Err(Failure::Denied.into());
    }
    authorize(tx, principal).await?;
    routing::check_current_pool(tx, accepted).await?;
    let mut required = accepted.requirements();
    required.input_tokens = required.input_tokens.max(minimum_input);
    let routes = routing::candidates(
        tx,
        accepted,
        &required,
        &Continuity::Portable { preferred: None },
        crate::storage::unix_timestamp()? as i64,
    )
    .await?;
    if !routes.iter().any(|r| admission_eligible(accepted, &r.view)) {
        return Err(accepted.no_routes(routes.into_iter().map(|r| r.view).collect()));
    }
    Ok(())
}
fn admission_eligible(accepted: &AcceptedSelection, route: &RoutePreflight) -> bool {
    route.admission_eligible(accepted.pool.as_ref().map_or(
        kanto_contracts::providers::usage::reporting::ResetPolicy::ManualOnly,
        |p| p.configuration.reset_policy,
    ))
}
