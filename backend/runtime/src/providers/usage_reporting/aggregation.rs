//! Pure bounded aggregation. Counts are observations with coverage, not invented upstream totals.
use kanto_contracts::providers::usage::reporting::*;
use std::collections::{BTreeMap, BTreeSet};

fn total(tokens: &Tokens) -> Option<u64> {
    if let Some(total) = tokens.total {
        return Some(total);
    }
    let mut total = tokens.input?.checked_add(tokens.output?)?;
    for (value, semantics) in [
        (tokens.cached_input, tokens.cached_input_semantics),
        (tokens.cache_write, tokens.cache_write_semantics),
        (tokens.reasoning, tokens.reasoning_semantics),
    ] {
        if let Some(value) = value.filter(|value| *value != 0) {
            match semantics {
                Subset::Included => {}
                Subset::Additional => total = total.checked_add(value)?,
                Subset::Unknown => return None,
            }
        }
    }
    Some(total)
}
fn measure(values: impl Iterator<Item = Option<u64>>, attempts: u64) -> Measurement {
    let mut result = Measurement {
        value: None,
        reported: 0,
        attempts,
    };
    let mut sum = 0u64;
    let mut overflow = false;
    for value in values.flatten() {
        result.reported += 1;
        match sum.checked_add(value) {
            Some(n) => sum = n,
            None => overflow = true,
        }
    }
    if result.reported > 0 && !overflow {
        result.value = Some(sum);
    }
    result
}
fn percentile(values: &[u64], percentile: usize) -> Option<u64> {
    let index = (values.len() * percentile).div_ceil(100).saturating_sub(1);
    values.get(index).copied()
}
pub fn statistics(rows: &[&AttemptView]) -> Statistics {
    let n = rows.len() as u64;
    let mut result = Statistics {
        logical_requests: rows
            .iter()
            .filter(|r| !r.is_sdk_session())
            .map(|r| &r.logical_id)
            .collect::<BTreeSet<_>>()
            .len() as u64,
        physical_attempts: rows.iter().filter(|r| !r.is_sdk_session()).count() as u64,
        ..Default::default()
    };
    for row in rows.iter().filter(|r| !r.is_sdk_session()) {
        match row.outcome {
            Outcome::Succeeded => result.succeeded += 1,
            Outcome::Rejected => result.rejected += 1,
            Outcome::Failed => result.failed += 1,
            Outcome::Cancelled => result.cancelled += 1,
            Outcome::Unknown => result.unknown += 1,
            Outcome::Pending => result.pending += 1,
        }
        if row.failover_reason.is_some() {
            result.failovers += 1;
        }
    }
    result.input = measure(rows.iter().map(|r| r.tokens.input), n);
    result.output = measure(rows.iter().map(|r| r.tokens.output), n);
    result.cached_input = measure(rows.iter().map(|r| r.tokens.cached_input), n);
    result.cache_write = measure(rows.iter().map(|r| r.tokens.cache_write), n);
    result.reasoning = measure(rows.iter().map(|r| r.tokens.reasoning), n);
    result.total_tokens = measure(rows.iter().map(|r| total(&r.tokens)), n);
    result.costs = cost_totals(rows);
    let part = |project: fn(&CostParts) -> Option<u64>| {
        measure(
            rows.iter()
                .map(|row| row.cost_parts.as_ref().and_then(project)),
            n,
        )
    };
    result.cost_parts = CostPartTotals {
        input: part(|cost| cost.input),
        cache_read: part(|cost| cost.cache_read),
        cache_write: part(|cost| cost.cache_write),
        output: part(|cost| cost.output),
        saved: part(|cost| cost.saved),
    };
    let mut durations: Vec<u64> = rows.iter().filter_map(|r| r.duration_ms).collect();
    durations.sort_unstable();
    result.duration_reported = durations.len() as u64;
    result.duration_p50_ms = percentile(&durations, 50);
    result.duration_p95_ms = percentile(&durations, 95);
    let mut first: Vec<u64> = rows.iter().filter_map(|r| r.first_token_ms).collect();
    first.sort_unstable();
    result.first_token_reported = first.len() as u64;
    result.first_token_p50_ms = percentile(&first, 50);
    result.first_token_p95_ms = percentile(&first, 95);
    result
}

fn cost_totals(rows: &[&AttemptView]) -> Vec<CostTotal> {
    let n = rows.len() as u64;
    let mut costs: BTreeMap<(String, CostBasis), (u64, u64)> = BTreeMap::new();
    for row in rows {
        for c in &row.costs {
            let entry = costs.entry((c.currency.clone(), c.basis)).or_default();
            // Validated per-record and collection bounds make overflow impossible (<= 2e19 is
            // further bounded by runtime to 1e12/record). Never mix cost bases/currencies.
            entry.0 = entry
                .0
                .checked_add(c.millionths)
                .expect("validated bounded cost");
            entry.1 += 1;
        }
    }
    costs
        .into_iter()
        .map(|((currency, basis), (millionths, reported))| CostTotal {
            currency,
            basis,
            millionths,
            reported,
            attempts: n,
        })
        .collect()
}

pub(super) fn daily_provider_costs(
    query: DailyProviderCostQuery,
    rows: &[AttemptView],
    observed_at: i64,
    collection_started_at: Option<i64>,
    truncated: bool,
) -> DailyProviderCosts {
    const MAX_GROUPS: usize = 1024;
    const MAX_TOTALS: usize = 4096;
    let offset = i64::from(query.utc_offset_minutes) * 60;
    let seconds = Granularity::Day.seconds();
    let mut groups: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for row in rows {
        let day = (row.logical_started_at + offset).div_euclid(seconds) * seconds - offset;
        groups
            .entry((day, row.route.provider_id.as_str()))
            .or_default()
            .push(row);
    }
    let mut truncated = truncated || groups.len() > MAX_GROUPS;
    let mut totals_left = MAX_TOTALS;
    let mut rows = Vec::new();
    for ((starts_at, provider_id), attempts) in groups.into_iter().take(MAX_GROUPS) {
        let costs = cost_totals(&attempts);
        if costs.len() > totals_left {
            truncated = true;
            break;
        }
        totals_left -= costs.len();
        rows.push(DailyProviderCost {
            starts_at,
            provider_id: provider_id.into(),
            observed_attempts: attempts.len() as u64,
            costs,
        });
    }
    DailyProviderCosts {
        query,
        rows,
        observed_at,
        collection_started_at,
        truncated,
    }
}

pub fn report(
    query: UsageQuery,
    rows: &[AttemptView],
    observed_at: i64,
    collection_started_at: Option<i64>,
    truncated: bool,
) -> UsageReport {
    let refs: Vec<_> = rows.iter().collect();
    let summary = statistics(&refs);
    let seconds = query.granularity.seconds();
    let offset = i64::from(query.utc_offset_minutes) * 60;
    let mut groups: BTreeMap<i64, Vec<&AttemptView>> = BTreeMap::new();
    for row in rows {
        let bucket = (row.logical_started_at + offset).div_euclid(seconds) * seconds - offset;
        groups.entry(bucket).or_default().push(row);
    }
    // Empty buckets remain gaps (no row), never a fake zero traffic point across unobserved history.
    let buckets = groups
        .into_iter()
        .map(|(starts_at, rows)| Bucket {
            starts_at,
            statistics: statistics(&rows),
        })
        .collect();
    let mut breakdowns = vec![];
    let mut truncated = truncated;
    for kind in [
        BreakdownKind::Provider,
        BreakdownKind::Account,
        BreakdownKind::Pool,
        BreakdownKind::Alias,
        BreakdownKind::Model,
        BreakdownKind::Project,
        BreakdownKind::Agent,
        BreakdownKind::Operation,
        BreakdownKind::Origin,
    ] {
        let mut groups: BTreeMap<String, Vec<&AttemptView>> = BTreeMap::new();
        for row in rows {
            let id = match kind {
                BreakdownKind::Provider => Some(row.route.provider_id.clone()),
                BreakdownKind::Account => Some(row.route.account_id.clone()),
                BreakdownKind::Pool => row.route.pool_id.clone(),
                BreakdownKind::Alias => row.route.alias_id.clone(),
                BreakdownKind::Model => Some(row.route.model_id.clone()),
                BreakdownKind::Project => row.project_id.clone(),
                BreakdownKind::Agent => row.agent_id.clone(),
                BreakdownKind::Operation => Some(row.operation.clone()),
                BreakdownKind::Origin => Some(format!("{:?}", row.origin)),
            };
            if let Some(id) = id {
                groups.entry(id).or_default().push(row);
            }
        }
        // Explicit source bound: not a truncated list silently masquerading as full breakdown.
        if groups.len() > 128 {
            truncated = true;
        }
        for (id, rows) in groups.into_iter().take(128) {
            breakdowns.push(Breakdown {
                kind: kind.clone(),
                id,
                statistics: statistics(&rows),
            });
        }
    }
    UsageReport {
        query,
        summary,
        buckets,
        breakdowns,
        observed_at,
        collection_started_at,
        truncated,
        scanned_attempts: rows.len() as u32,
        source:
            "Kanto-observed provider attempts and SDK session turns; provider-reported tokens (tokenizers may differ)"
                .into(),
    }
}

#[cfg(test)]
mod tests;
