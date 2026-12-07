//! Reserve, dispatch and settle provider operations within the existing database writer.

use super::*;
use crate::storage::db::queries::attachments as attachment_queries;
use crate::storage::db::queries::media_remote_jobs as remote_queries;
use crate::storage::db::queries::media_settings as media_queries;

/// Who keeps a provider route reserved. A run's attempt is authorized by its live
/// run. A foreground media operation is authorized by its own journaled record, its
/// project directory and its chat. Each of these is read again at every use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Owner {
    Run(String),
    Media(MediaOwner),
    MemoryEmbedding(String),
}
/// A foreground media operation and the project directory and chat it was admitted
/// with. Its checks read the current grant and chat state, not the state at admission.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MediaOwner {
    pub operation_id: String,
    pub project_id: String,
    pub chat_id: Option<i64>,
}
impl Owner {
    fn id(&self) -> &str {
        match self {
            Self::Run(id) | Self::MemoryEmbedding(id) => id.as_str(),
            Self::Media(media) => media.operation_id.as_str(),
        }
    }
    /// The principal must still be enabled. A media operation also needs its project
    /// directory to be granted to it now.
    async fn authorize_principal(
        &self,
        tx: &mut Transaction<'_>,
        principal: &str,
    ) -> anyhow::Result<()> {
        match self {
            Self::Run(_) | Self::MemoryEmbedding(_) => authorize(tx, principal).await,
            Self::Media(media) => {
                media_queries::authorize(tx, principal, Some(&media.project_id)).await
            }
        }
    }
    /// Whether this owner may still reserve or send. A media operation must still be
    /// open in its project, and its chat must still be one it may write to.
    async fn allowed(&self, tx: &mut Transaction<'_>, principal: &str) -> anyhow::Result<bool> {
        match self {
            Self::Run(run) => queries::run_allowed(tx, principal, run).await,
            Self::MemoryEmbedding(id) => {
                crate::storage::db::queries::memory::provider_embeddings::require_request_in(
                    tx, id, principal,
                )
                .await?;
                Ok(true)
            }
            Self::Media(media) => {
                // The original proof is checked in this same writer, before every send.
                if !remote_queries::proof_current(tx, principal, &media.operation_id).await? {
                    return Ok(false);
                }
                if !media_queries::dispatchable(
                    tx,
                    principal,
                    &media.operation_id,
                    &media.project_id,
                )
                .await?
                {
                    return Ok(false);
                }
                match media.chat_id {
                    Some(chat) => {
                        attachment_queries::chat_output_allowed(
                            tx,
                            principal,
                            chat,
                            &media.project_id,
                        )
                        .await
                    }
                    None => Ok(true),
                }
            }
        }
    }
    fn refusal(&self) -> Failure {
        match self {
            Self::Run(_) | Self::MemoryEmbedding(_) => Failure::Denied,
            Self::Media(_) => Failure::Invalid(
                "This media operation is no longer open for sending. Nothing was sent.",
            ),
        }
    }
}

pub(crate) async fn reserve_operation(
    database: &Database,
    accepted: &AcceptedSelection,
    run_id: &str,
    logical_id: &str,
    required: &CapabilityRequirements,
    continuity: &Continuity,
    now: i64,
) -> anyhow::Result<ReservedOperation> {
    reserve_owned(
        database,
        accepted,
        &Owner::Run(run_id.to_owned()),
        logical_id,
        required,
        continuity,
        now,
    )
    .await
}

/// Reserves a route for any owner. A foreground media operation is journaled before
/// this call, so a cancel that arrives while the route is chosen is seen.
pub(crate) async fn reserve_owned(
    database: &Database,
    accepted: &AcceptedSelection,
    owner: &Owner,
    logical_id: &str,
    required: &CapabilityRequirements,
    continuity: &Continuity,
    now: i64,
) -> anyhow::Result<ReservedOperation> {
    let mut tx = database.write_transaction().await?;
    let reserved = reserve_in(
        &mut tx, accepted, owner, logical_id, required, continuity, now, false,
    )
    .await?;
    tx.commit().await?;
    Ok(reserved)
}

/// Native input is not measured. Reserve exact catalog maxima separately
/// from capability demand, including the declared alias contract.
pub(crate) async fn reserve_native_operation_in(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    run_id: &str,
    logical_id: &str,
    required: &CapabilityRequirements,
    continuity: &Continuity,
    now: i64,
) -> anyhow::Result<ReservedOperation> {
    reserve_in(
        tx,
        accepted,
        &Owner::Run(run_id.to_owned()),
        logical_id,
        required,
        continuity,
        now,
        true,
    )
    .await
}
pub(crate) async fn reserve_owned_in(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    owner: &Owner,
    logical_id: &str,
    required: &CapabilityRequirements,
    continuity: &Continuity,
    now: i64,
) -> anyhow::Result<ReservedOperation> {
    reserve_in(
        tx, accepted, owner, logical_id, required, continuity, now, false,
    )
    .await
}

async fn reserve_in(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    owner: &Owner,
    logical_id: &str,
    required: &CapabilityRequirements,
    continuity: &Continuity,
    now: i64,
    native: bool,
) -> anyhow::Result<ReservedOperation> {
    if !valid_id(logical_id) || !valid_id(owner.id()) {
        return Err(Failure::Invalid("Operation lineage is invalid.").into());
    }
    let required = capabilities::merge(accepted.alias.as_ref().map(|a| &a.requirements), required)?;
    owner.authorize_principal(tx, &accepted.principal).await?;
    if !owner.allowed(tx, &accepted.principal).await? {
        return Err(owner.refusal().into());
    }
    routing::check_current_pool(tx, accepted).await?;
    if !queries::logical_scope_matches(
        tx,
        &accepted.principal,
        logical_id,
        owner.id(),
        accepted.pool.as_ref().map(|p| p.id.as_str()),
        accepted.alias.as_ref().and_then(|a| a.id.as_deref()),
        accepted.pool.as_ref().map(|p| p.revision),
    )
    .await?
    {
        return Err(Failure::RetryUnsafe.into());
    }
    let attempts = queries::attempts(tx, &accepted.principal, logical_id).await?;
    let max = accepted
        .pool
        .as_ref()
        .map_or(0, |p| p.configuration.max_alternates);
    if attempts.len() > usize::from(max)
        || attempts
            .last()
            .is_some_and(|r| !r.safe_retry || !matches!(r.state.as_str(), "not_sent" | "rejected"))
    {
        return Err(Failure::RetryUnsafe.into());
    }
    // Never return a replayable reservation after a lost acknowledgement. Parent
    // inspects/reconciles persisted attempts, not another dispatch of the same ID.
    let tokens = required
        .input_tokens
        .checked_add(required.output_tokens)
        .ok_or(Failure::Invalid("Token reservation overflows."))?;
    let mut routing_sequence = 0;
    let mut remaining = None;
    if let Some(pool) = &accepted.pool {
        let limits = &pool.configuration.limits;
        let pressure =
            queries::pool_pressure(tx, &pool.id, limits.reserved_tokens.is_some()).await?;
        routing_sequence = pressure.attempts;
        if routing::pool_limit(pool, &pressure, if native { 0 } else { tokens }) {
            return Err(Failure::Unavailable(RouteUnavailable::PoolLimit).into());
        }
        if pressure.active >= u64::from(limits.concurrent_operations) {
            return Err(Failure::PoolBusy.into());
        }
        remaining = limits
            .reserved_tokens
            .map(|limit| limit.saturating_sub(pressure.tokens));
    }
    let mut candidates =
        routing::candidates_with_limit(tx, accepted, &required, continuity, now, false).await?;
    // At most one physical attempt per account/model target; gateway domains are
    // excluded by parent adapter failure classification before any fresh call.
    for candidate in &mut candidates {
        if attempts.iter().any(|a| {
            a.route.exact() == candidate.route.exact()
                || a.failure_domain
                    .as_ref()
                    .is_some_and(|domain| domain.blocks(&candidate.route))
        }) {
            candidate
                .view
                .reasons
                .push(RouteUnavailable::ConfigurationChanged);
        }
    }
    // Native accounting uses the current concrete catalog, not the unmeasured
    // prompt or the representative model chosen for preparation.
    let commitments: Vec<_> = if native {
        candidates
            .iter_mut()
            .filter(|candidate| candidate.only_capacity_blocks())
            .filter_map(|candidate| {
                let tokens = routing::native_tokens(candidate, &required, remaining)?;
                candidate
                    .view
                    .reasons
                    .is_empty()
                    .then(|| (candidate.route.target_id.clone(), tokens))
            })
            .collect()
    } else {
        Vec::new()
    };
    let route = routing::choose(
        candidates,
        accepted,
        continuity,
        logical_id,
        attempts.len() as u64,
        routing_sequence,
    )?;
    let tokens = if native {
        commitments
            .into_iter()
            .find_map(|(target, tokens)| (target == route.target_id).then_some(tokens))
            .ok_or(Failure::Conflict)?
    } else {
        tokens
    };
    let record = queries::ReservationRecord {
        id: id(),
        ordinal: u8::try_from(attempts.len())?,
        state: "reserved".into(),
        route: route.clone(),
        safe_retry: false,
        failure_domain: None,
    };
    queries::reserve(
        tx,
        &accepted.principal,
        owner.id(),
        logical_id,
        &record,
        tokens,
        now,
    )
    .await?;
    Ok(ReservedOperation {
        id: record.id,
        ordinal: record.ordinal,
        route,
    })
}

/// Call immediately before existing transport custody. This persisted marker is
/// conservative: crash here means unknown, never proof of rejection. Transport's
/// AttemptControl still atomically arbitrates cancellation versus physical send.
pub(crate) async fn begin_dispatch(
    database: &Database,
    accepted: &AcceptedSelection,
    reservation: &ReservedOperation,
    run_id: &str,
) -> anyhow::Result<()> {
    begin_owned_dispatch(
        database,
        accepted,
        reservation,
        &Owner::Run(run_id.to_owned()),
    )
    .await
}

/// The first send of a reservation. It runs the live checks, then marks the
/// reservation dispatching once. The mark cannot be taken twice, so every later send
/// runs `check_owned_dispatch` instead.
pub(crate) async fn begin_owned_dispatch(
    database: &Database,
    accepted: &AcceptedSelection,
    reservation: &ReservedOperation,
    owner: &Owner,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    begin_owned_dispatch_in(&mut tx, accepted, reservation, owner).await?;
    tx.commit().await
}

/// The live checks that every send passes, including the first: the principal and the
/// owner's own state, and the route's account, subject and pool. Capacity is not
/// checked, since this reservation already holds its slot and must not fail itself.
pub(crate) async fn check_owned_dispatch(
    database: &Database,
    accepted: &AcceptedSelection,
    reservation: &ReservedOperation,
    owner: &Owner,
) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    check_dispatch_in(&mut tx, accepted, reservation, owner).await?;
    tx.commit().await
}

/// Read-only route/owner proof in a caller's existing publication writer.
pub(crate) async fn check_owned_dispatch_in(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    reservation: &ReservedOperation,
    owner: &Owner,
) -> anyhow::Result<()> {
    check_dispatch_in(tx, accepted, reservation, owner).await
}

async fn check_dispatch_in(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    reservation: &ReservedOperation,
    owner: &Owner,
) -> anyhow::Result<()> {
    owner.authorize_principal(tx, &accepted.principal).await?;
    if !owner.allowed(tx, &accepted.principal).await? {
        return Err(owner.refusal().into());
    }
    routing::check_current_pool(tx, accepted).await?;
    routing::validate_binding(tx, &accepted.principal, &reservation.route).await
}

pub(crate) async fn settle_operation(
    database: &Database,
    accepted: &AcceptedSelection,
    reservation: &ReservedOperation,
    outcome: AttemptOutcome,
    now: i64,
) -> anyhow::Result<bool> {
    let mut tx = database.write_transaction().await?;
    let changed = settle_operation_in(&mut tx, accepted, reservation, outcome, now).await?;
    tx.commit().await?;
    Ok(changed)
}
pub(crate) async fn settle_operation_in(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    reservation: &ReservedOperation,
    outcome: AttemptOutcome,
    now: i64,
) -> anyhow::Result<bool> {
    let confirmed_unsent = matches!(outcome, AttemptOutcome::ConfirmedNotSent);
    let (state, safe, domain, tokens) = match outcome {
        AttemptOutcome::NotSent | AttemptOutcome::ConfirmedNotSent => {
            ("not_sent", true, None, Some(0))
        }
        AttemptOutcome::ConfirmedRejected {
            safe_to_retry,
            failure_domain,
        } => ("rejected", safe_to_retry, Some(failure_domain), Some(0)),
        AttemptOutcome::Completed { reported_tokens } => {
            ("completed", false, None, reported_tokens)
        }
        AttemptOutcome::PartialResponse => ("partial", false, None, None),
        AttemptOutcome::Unknown => ("unknown", false, None, None),
    };
    // Settlement must remain possible after revocation/cancellation, otherwise
    // usage and commitments would be stranded. It grants no new effect.
    queries::settle(
        tx,
        &accepted.principal,
        &reservation.id,
        state,
        safe,
        confirmed_unsent,
        domain.as_ref(),
        tokens,
        now,
    )
    .await
}

/// Installation startup runs before any request is admitted, so no owner of an open
/// reservation or direct operation survives. Their slots are released here.
pub(crate) async fn end_abandoned_operations(database: &Database) -> anyhow::Result<()> {
    let mut tx = database.write_transaction().await?;
    queries::end_abandoned_in(&mut tx, crate::providers::usage_reporting::now()).await?;
    tx.commit().await
}

/// A provider session retains capacity for its entire lifetime. Its internal
/// requests cannot use the HTTP per-request gates; recheck run, pool and account
/// policy here and interrupt the whole session when this capture is revoked.
pub(crate) async fn require_current_session(
    database: &Database,
    accepted: &AcceptedSelection,
    reservation: &ReservedOperation,
    run: &str,
) -> anyhow::Result<()> {
    let mut tx = database.transaction().await?;
    authorize(&mut tx, accepted.principal()).await?;
    anyhow::ensure!(
        queries::run_allowed(&mut tx, accepted.principal(), run).await?,
        "Provider session authority ended."
    );
    routing::check_current_pool(&mut tx, accepted).await?;
    routing::validate_binding(&mut tx, accepted.principal(), &reservation.route).await?;
    accepted.require_session_limits()
}

pub(crate) async fn begin_owned_dispatch_in(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    reservation: &ReservedOperation,
    owner: &Owner,
) -> anyhow::Result<()> {
    check_dispatch_in(tx, accepted, reservation, owner).await?;
    if !queries::begin_dispatch(tx, &accepted.principal, &reservation.id, owner.id()).await? {
        return Err(Failure::RetryUnsafe.into());
    }
    Ok(())
}
