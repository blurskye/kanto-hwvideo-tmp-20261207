//! Eligibility precedes deterministic ranking. Shared pressure is read under the
//! same writer transaction that persists a new physical attempt.
use super::*;
use crate::providers::accounts::observation::Observation;
use crate::providers::{adapters::find_adapter, Model};
use kanto_contracts::runs::RunStop;
use std::collections::BTreeMap;

#[derive(Clone)]
pub(super) struct Candidate {
    pub view: RoutePreflight,
    pub route: ConcreteRoute,
    pub model: Option<Model>,
    pub priority: u16,
    pub weight: u16,
    pub comparison_group: Option<String>,
    pub remaining_ppm: Option<u32>,
    pub next_reset: Option<i64>,
    pub advertised: bool,
    usage_limit: Option<RunStop>,
}

pub(super) async fn check_current_pool(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
) -> anyhow::Result<()> {
    if let Some(pool) = &accepted.pool {
        let current = queries::load(tx, &accepted.principal, &pool.id)
            .await?
            .ok_or(Failure::Denied)?;
        if current.revision != pool.revision {
            return Err(Failure::Conflict.into());
        }
        if current.retired || current.configuration.paused {
            return Err(Failure::Unavailable(RouteUnavailable::PoolPaused).into());
        }
    }
    Ok(())
}
pub(super) async fn validate_binding(
    tx: &mut Transaction<'_>,
    principal: &str,
    route: &ConcreteRoute,
) -> anyhow::Result<()> {
    let account = queries::account_snapshot(tx, principal, &route.account_id, false)
        .await?
        .filter(|a| a.provider_id == route.provider_id)
        .ok_or(Failure::Denied)?;
    if !account.enabled || !account.valid || account.model_revision != route.model_revision {
        return Err(Failure::Conflict.into());
    }
    let binding = queries::subject_binding(tx, &route.account_id).await?;
    if binding.as_ref().map(|(key, _)| key) != route.subject_key.as_ref()
        || binding.map(|(_, rev)| rev) != route.subject_revision
    {
        return Err(Failure::Conflict.into());
    }
    let now = crate::storage::unix_timestamp()? as i64;
    let account = queries::capacity_facts(tx, &format!("account:{}", route.account_id)).await?;
    let subject = match &route.subject_key {
        Some(key) => queries::capacity_facts(tx, key).await?,
        None => None,
    };
    if account.as_ref().map(|facts| facts.revision) != route.account_capacity_revision
        || subject.as_ref().map(|facts| facts.revision) != route.subject_capacity_revision
    {
        return Err(Failure::Conflict.into());
    }
    let account_active = queries::active_slots(tx, Some(&route.account_id), None).await?;
    let subject_active = match &route.subject_key {
        Some(key) if subject.is_some() => queries::active_slots(tx, None, Some(key)).await?,
        _ => 0,
    };
    let reasons = capacity_reasons(
        tx,
        &route.exact(),
        (account.as_ref(), account_active),
        (subject.as_ref(), subject_active),
        CapacityCheck::Dispatching,
        now,
    )
    .await?;
    if let Some(reason) = reasons.into_iter().next() {
        return Err(Failure::Unavailable(reason).into());
    }
    Ok(())
}

pub(super) fn pool_limit(pool: &PoolView, pressure: &queries::Pressure, tokens: u64) -> bool {
    let limits = &pool.configuration.limits;
    limits
        .physical_attempts
        .is_some_and(|n| pressure.attempts >= n)
        || limits
            .reserved_tokens
            .is_some_and(|n| tokens > n.saturating_sub(pressure.tokens))
}

pub(super) async fn candidates(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    actual: &CapabilityRequirements,
    continuity: &Continuity,
    now: i64,
) -> anyhow::Result<Vec<Candidate>> {
    let required = capabilities::merge(accepted.alias.as_ref().map(|a| &a.requirements), actual)?;
    let limited = if let Some(pool) = &accepted.pool {
        let limits = &pool.configuration.limits;
        if limits.physical_attempts.is_some() || limits.reserved_tokens.is_some() {
            let pressure =
                queries::pool_pressure(tx, &pool.id, limits.reserved_tokens.is_some()).await?;
            let tokens = required
                .input_tokens
                .checked_add(required.output_tokens)
                .ok_or(Failure::Invalid("Token reservation overflows."))?;
            pool_limit(pool, &pressure, tokens)
        } else {
            false
        }
    } else {
        false
    };
    candidates_with_limit(tx, accepted, &required, continuity, now, limited).await
}

pub(super) async fn candidates_with_limit(
    tx: &mut Transaction<'_>,
    accepted: &AcceptedSelection,
    required: &CapabilityRequirements,
    continuity: &Continuity,
    now: i64,
    limited: bool,
) -> anyhow::Result<Vec<Candidate>> {
    let targets = if let Some(alias) = &accepted.alias {
        alias.targets.clone()
    } else if let ModelSelection::Direct {
        provider_id,
        account_id,
        model_id,
        protocol,
    } = &accepted.selection
    {
        vec![TargetDraft {
            id: Some("exact-direct-pin".into()),
            provider_id: provider_id.clone(),
            account_id: account_id.clone(),
            model_id: model_id.clone(),
            protocol: *protocol,
            enabled: true,
            priority: None,
            weight: None,
        }]
    } else {
        return Err(Failure::Conflict.into());
    };
    // Read only referenced accounts and decode each catalog once, even when
    // several targets use different models from the same account.
    let mut accounts = BTreeMap::new();
    for target in &targets {
        if accounts.contains_key(&target.account_id) {
            continue;
        }
        let account =
            queries::account_snapshot(tx, &accepted.principal, &target.account_id, true).await?;
        let models = account
            .as_ref()
            .filter(|a| a.valid)
            .and_then(|a| a.observation.as_deref())
            .and_then(|payload| Observation::from_persisted(payload).ok())
            .map(|observation| observation.models);
        accounts.insert(target.account_id.clone(), (account, models));
    }
    // Multiple aliases/models in one account reuse this metadata/pressure fetch.
    type CachedPressure = (
        Option<String>,
        Option<i64>,
        u64,
        u64,
        Option<CapacityFacts>,
        Option<CapacityFacts>,
    );
    let mut pressures: BTreeMap<String, CachedPressure> = BTreeMap::new();
    let mut result = Vec::with_capacity(targets.len());
    for target in targets {
        let member = accepted.target_member(&target);
        let enabled = accepted.target_enabled(&target);
        let target_id = target.id.clone().ok_or(Failure::Conflict)?;
        let mut view = RoutePreflight {
            target_id: target_id.clone(),
            provider_id: target.provider_id.clone(),
            account_id: target.account_id.clone(),
            model_id: target.model_id.clone(),
            reasons: if limited {
                vec![RouteUnavailable::PoolLimit]
            } else {
                vec![]
            },
        };
        if !enabled {
            view.reasons.push(RouteUnavailable::MembershipDisabled);
        }
        let (snapshot, models) = &accounts[&target.account_id];
        let account = snapshot
            .as_ref()
            .filter(|a| a.provider_id == target.provider_id);
        let mut model = None;
        if let Some(account) = account {
            if !account.enabled {
                view.reasons.push(RouteUnavailable::AccountDisabled);
            }
            if let Some(models) = models {
                model = models
                    .iter()
                    .find(|m| m.id == target.model_id && m.is_selectable())
                    .cloned();
                if model.is_none() {
                    view.reasons.push(RouteUnavailable::ModelMissing);
                }
            } else {
                view.reasons.push(RouteUnavailable::CatalogUnavailable);
            }
        } else {
            view.reasons.push(RouteUnavailable::OwnershipLost);
        }
        if let Some(adapter) = crate::providers::adapters::find_adapter(
            &target.provider_id,
            account.map(|a| a.method.as_str()).unwrap_or_default(),
        ) {
            if adapter.session_provider().is_some() && accepted.require_session_limits().is_err() {
                view.reasons.push(RouteUnavailable::EngineUnsupported);
            }
            if adapter.requires_credential() && account.is_none_or(|a| !a.credential_present) {
                view.reasons.push(RouteUnavailable::CatalogUnavailable);
            }
            if let Some(model) = &model {
                if model.protocol != target.protocol {
                    view.reasons.push(RouteUnavailable::ProtocolChanged);
                }
                let mut reasons = capabilities::reasons(adapter, model, required);
                // Direct chat can try the adapter's tool transport. An alias
                // promising tools still needs affirmative catalog evidence.
                if accepted.alias.is_none()
                    && required.operation
                        == kanto_contracts::providers::operations::ProviderOperation::Conversation
                {
                    reasons.retain(|reason| *reason != RouteUnavailable::ToolsUnknown);
                }
                view.reasons.extend(reasons);
            }
        } else {
            view.reasons.push(RouteUnavailable::OperationUnsupported);
        }
        let (
            subject,
            subject_revision,
            account_pressure,
            subject_pressure,
            account_facts,
            subject_facts,
        ) = if let Some(cached) = pressures.get(&target.account_id) {
            cached.clone()
        } else {
            let binding = queries::subject_binding(tx, &target.account_id).await?;
            let subject = binding.as_ref().map(|(key, _)| key.clone());
            let account_facts =
                queries::capacity_facts(tx, &format!("account:{}", target.account_id)).await?;
            let subject_facts = match &subject {
                Some(key) => queries::capacity_facts(tx, key).await?,
                None => None,
            };
            let account_pressure =
                queries::active_slots(tx, Some(&target.account_id), None).await?;
            let subject_pressure = match &subject {
                Some(key) => queries::active_slots(tx, None, Some(key)).await?,
                None => 0,
            };
            let value = (
                subject,
                binding.map(|(_, revision)| revision),
                account_pressure,
                subject_pressure,
                account_facts,
                subject_facts,
            );
            pressures.insert(target.account_id.clone(), value.clone());
            value
        };
        let exact = ExactRoute {
            provider_id: target.provider_id.clone(),
            account_id: target.account_id.clone(),
            model_id: target.model_id.clone(),
            protocol: target.protocol,
        };
        view.reasons.extend(
            capacity_reasons(
                tx,
                &exact,
                (account_facts.as_ref(), account_pressure),
                (subject_facts.as_ref(), subject_pressure),
                CapacityCheck::Reserving,
                now,
            )
            .await?,
        );
        if matches!(continuity, Continuity::Http { .. })
            && exact.protocol == ModelProtocol::ClaudeAgentSdk
        {
            view.reasons.push(RouteUnavailable::OperationUnsupported);
        }
        if matches!(continuity, Continuity::Opaque(owner) if owner != &exact) {
            view.reasons.push(RouteUnavailable::OpaqueContinuity);
        }
        let ranking = [subject_facts.as_ref(), account_facts.as_ref()]
            .into_iter()
            .flatten()
            .filter(|c| c.observed_at.floor() <= now as f64 && now < c.valid_until)
            .max_by(|a, b| a.observed_at.total_cmp(&b.observed_at));
        let route = ConcreteRoute {
            provider_id: target.provider_id,
            account_id: target.account_id.clone(),
            model_id: target.model_id,
            protocol: target.protocol,
            target_id,
            pool_id: accepted.pool.as_ref().map(|p| p.id.clone()),
            alias_id: accepted.alias.as_ref().and_then(|a| a.id.clone()),
            pool_revision: accepted.pool.as_ref().map(|p| p.revision),
            pool_slug_at_selection: accepted.pool.as_ref().map(|p| p.configuration.slug.clone()),
            alias_slug_at_selection: accepted.alias.as_ref().map(|a| a.slug.clone()),
            routing_strategy: accepted.pool.as_ref().map(|p| p.configuration.strategy),
            continuity_preserved: false,
            account_capacity_revision: account_facts.as_ref().map(|c| c.revision),
            subject_capacity_revision: subject_facts.as_ref().map(|c| c.revision),
            account_revision: account.map_or(-1, |a| a.revision),
            model_revision: account.map_or(-1, |a| a.model_revision),
            subject_key: subject,
            subject_revision,
        };
        let usage_limit = account
            .filter(|_| view.reasons.contains(&RouteUnavailable::QuotaExhausted))
            .map(|account| {
                // Every blocked window must reopen before this route can take work.
                let resets_at = [&account_facts, &subject_facts]
                    .into_iter()
                    .flatten()
                    .filter(|facts| facts.quota_blocked == Some(true))
                    .map(|facts| facts.recovery_at.filter(|reset| *reset >= now))
                    .collect::<Option<Vec<_>>>()
                    .and_then(|resets| resets.into_iter().max());
                RunStop::UsageLimit {
                    provider: route.provider_id.clone(),
                    account_id: route.account_id.clone(),
                    account_label: account.label.clone(),
                    model: route.model_id.clone(),
                    resets_at,
                }
            });
        result.push(Candidate {
            usage_limit,
            view,
            route,
            model,
            advertised: enabled,
            priority: target
                .priority
                .unwrap_or_else(|| member.map_or(0, |m| m.priority)),
            weight: target
                .weight
                .unwrap_or_else(|| member.map_or(1, |m| m.weight)),
            comparison_group: ranking.and_then(|r| r.comparison_group.clone()),
            remaining_ppm: ranking.and_then(|r| r.remaining_ppm),
            next_reset: ranking.and_then(|r| r.next_reset_at),
        });
    }
    Ok(result)
}

impl Candidate {
    pub(super) fn only_capacity_blocks(&self) -> bool {
        self.view.reasons.iter().all(|reason| {
            matches!(
                reason,
                RouteUnavailable::QuotaExhausted
                    | RouteUnavailable::CoolingDown
                    | RouteUnavailable::SharedCapacity
            )
        })
    }
}

// Apply the same exact native commitment to route choice and reset demand.
pub(super) fn native_tokens(
    candidate: &mut Candidate,
    required: &CapabilityRequirements,
    remaining: Option<u64>,
) -> Option<u64> {
    let model = candidate.model.as_ref()?;
    let output = (required.output_tokens > 0).then_some(required.output_tokens);
    let Ok(tokens) =
        direct_reservation_ceilings(model, output).and_then(ReservationCeilings::total)
    else {
        candidate
            .view
            .reasons
            .push(RouteUnavailable::OutputBoundUnsupported);
        return None;
    };
    if remaining.is_some_and(|limit| tokens > limit) {
        candidate.view.reasons.push(RouteUnavailable::PoolLimit);
        return None;
    }
    Some(tokens)
}

pub(super) fn no_routes(accepted: &AcceptedSelection, candidates: Vec<Candidate>) -> anyhow::Error {
    // Disabled targets aren't candidates. A mixed failure (quota plus another
    // blocker on a usable target) is not evidence that the run hit its limit.
    let mut enabled = candidates
        .iter()
        .filter(|candidate| candidate.advertised)
        .peekable();
    let stop = if enabled.peek().is_some()
        && enabled.clone().all(|candidate| {
            candidate.usage_limit.is_some()
                && candidate
                    .view
                    .reasons
                    .iter()
                    .all(|reason| *reason == RouteUnavailable::QuotaExhausted)
        }) {
        enabled
            .filter_map(|candidate| {
                let stop = candidate.usage_limit.as_ref()?;
                let RunStop::UsageLimit { resets_at, .. } = stop;
                Some((
                    (resets_at.is_none(), *resets_at, &candidate.route.target_id),
                    stop,
                ))
            })
            .min_by_key(|(key, _)| *key)
            .map(|(_, stop)| stop.clone())
    } else {
        None
    };
    let error = accepted.no_routes(
        candidates
            .into_iter()
            .map(|candidate| candidate.view)
            .collect(),
    );
    match stop {
        Some(stop) => error.context(stop),
        None => error,
    }
}

fn hash(value: &str) -> u64 {
    value.bytes().fold(0xcbf29ce484222325, |state, b| {
        (state ^ u64::from(b)).wrapping_mul(0x100000001b3)
    })
}
pub(super) fn choose(
    candidates: Vec<Candidate>,
    accepted: &AcceptedSelection,
    continuity: &Continuity,
    logical: &str,
    retry_ordinal: u64,
    routing_sequence: u64,
) -> anyhow::Result<ConcreteRoute> {
    if !candidates
        .iter()
        .any(|candidate| candidate.view.reasons.is_empty())
    {
        return Err(no_routes(accepted, candidates));
    }
    let mut eligible = candidates
        .into_iter()
        .filter(|c| c.view.reasons.is_empty())
        .collect::<Vec<_>>();
    let preferred = match continuity {
        Continuity::Portable { preferred } | Continuity::Http { preferred } => preferred.as_ref(),
        Continuity::Opaque(owner) => Some(owner),
    };
    if let Some(owner) = preferred {
        if let Some(index) = eligible.iter().position(|c| c.route.exact() == *owner) {
            let mut route = eligible.swap_remove(index).route;
            route.continuity_preserved = true;
            return Ok(route);
        }
    }
    let priority = eligible.iter().map(|c| c.priority).min().unwrap_or(0);
    eligible.retain(|c| c.priority == priority);
    let strategy = accepted
        .pool
        .as_ref()
        .map_or(RoutingStrategy::Ordered, |p| p.configuration.strategy);
    if matches!(
        strategy,
        RoutingStrategy::Weighted | RoutingStrategy::RoundRobin
    ) {
        eligible.sort_by(|a, b| a.route.target_id.cmp(&b.route.target_id));
    }
    match strategy {
        RoutingStrategy::Ordered => {}
        RoutingStrategy::Weighted => {
            let total = eligible.iter().map(|c| u64::from(c.weight)).sum::<u64>();
            let mut selected = hash(logical).wrapping_add(retry_ordinal) % total.max(1);
            let mut index = 0;
            for (i, c) in eligible.iter().enumerate() {
                if selected < u64::from(c.weight) {
                    index = i;
                    break;
                }
                selected -= u64::from(c.weight);
            }
            return Ok(eligible.swap_remove(index).route);
        }
        RoutingStrategy::RoundRobin => {
            let index = (routing_sequence % eligible.len() as u64) as usize;
            return Ok(eligible.swap_remove(index).route);
        }
        RoutingStrategy::SoonestReset | RoutingStrategy::QuotaAware => {
            let has_rank = |c: &Candidate| {
                c.comparison_group.is_some()
                    && match strategy {
                        RoutingStrategy::SoonestReset => c.next_reset.is_some(),
                        _ => c.remaining_ppm.is_some(),
                    }
            };
            // Pick the first reported group in normal pool order. Never compare
            // different providers/windows, or turn missing facts into a refusal.
            if let Some(first) = eligible.iter().find(|c| has_rank(c)) {
                let group = first.comparison_group.clone();
                let provider = first.route.provider_id.clone();
                eligible.sort_by_key(|c| {
                    let comparable = has_rank(c)
                        && c.comparison_group == group
                        && c.route.provider_id == provider;
                    (
                        !comparable,
                        if comparable {
                            match strategy {
                                RoutingStrategy::SoonestReset => c.next_reset.unwrap(),
                                _ => i64::from(1_000_000 - c.remaining_ppm.unwrap()),
                            }
                        } else {
                            0
                        },
                    )
                });
            }
        }
    }
    Ok(eligible.remove(0).route)
}
