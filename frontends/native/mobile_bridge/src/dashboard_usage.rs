//! The Dashboard's Usage section: what each provider account has left, and what the last days
//! cost at API prices, split by provider. After the web's `features/workspace/dashboard/usage.rs`.

use crate::api::{
    DashboardAccount, DashboardAccounts, DashboardLimit, DashboardSpend, UsedDay, UsedPart,
};
use crate::machines::{self, describe};
use kanto_client::providers::usage_reporting::{
    DailyProviderCostsConnection, UsageReportingConnection,
};
use kanto_contracts::providers::inventory::find_provider;
use kanto_contracts::providers::usage::reporting::{
    AccountUsage, Bucket, CostBasis, CostTotal, DailyProviderCost, DailyProviderCostQuery,
    Granularity, UsageQuery,
};
use kanto_contracts::providers::{payg, quota};
use kanto_frontend_shared::presentation::relative_time::parse_timestamp;

const HOUR: i64 = 3_600;

/// The machine's accounts that report something left, in the server's order.
pub(crate) async fn accounts(machine_id: String) -> Result<DashboardAccounts, String> {
    let connection = machines::connection(&machine_id)?;
    let rows = connection.usage_accounts().await.map_err(describe)?;
    Ok(dashboard_accounts(&rows, crate::quota::now_seconds()))
}

/// The days that start at `starts` (local midnights, oldest first), up to `now`.
pub(crate) async fn used_days(
    machine_id: String,
    starts: Vec<i64>,
    now: i64,
    utc_offset_minutes: i32,
) -> Result<Vec<UsedDay>, String> {
    let from = *starts.first().ok_or("Choose the days to read.")?;
    if !starts.windows(2).all(|pair| pair[0] < pair[1]) {
        return Err("Choose the days to read.".into());
    }
    let until = now.max(from + 1);
    let connection = machines::connection(&machine_id)?;
    let costs = connection
        .daily_provider_costs(DailyProviderCostQuery {
            from,
            until,
            utc_offset_minutes,
        })
        .await
        .map_err(describe)?;
    let report = connection
        .usage_report(UsageQuery {
            from,
            until,
            granularity: Granularity::Hour,
            utc_offset_minutes,
            provider_id: None,
            account_id: None,
            pool_id: None,
            alias_id: None,
            model_id: None,
            project_id: None,
            agent_id: None,
            operation: None,
            origin: None,
            outcome: None,
            search: String::new(),
            cursor: None,
            page_size: 1,
        })
        .await
        .map_err(describe)?;
    Ok(week(&costs.rows, &report.buckets, &starts, now))
}

fn dashboard_accounts(rows: &[AccountUsage], now: i64) -> DashboardAccounts {
    DashboardAccounts {
        connected: !rows.is_empty(),
        accounts: rows
            .iter()
            .filter(|row| row.enabled)
            .filter_map(|row| account(row, now))
            .collect(),
    }
}

fn account(row: &AccountUsage, now: i64) -> Option<DashboardAccount> {
    let snapshot = row.passive_quota.as_ref().or(row.quota.as_ref());
    let cached = row.cached_usage.as_ref().map(|view| &view.usage);
    let plan_quota = cached.and_then(|usage| match &usage.subscription_quota {
        quota::Status::Available(snapshot) => Some(snapshot),
        quota::Status::Unavailable => None,
    });
    let mut limits: Vec<DashboardLimit> = match snapshot.filter(|s| !s.windows.is_empty()) {
        Some(snapshot) => snapshot
            .windows
            .iter()
            .filter_map(|measured| limit_of(&measured.window))
            .collect(),
        None => plan_quota
            .map(|plan| plan.windows.iter().filter_map(limit_of).collect())
            .unwrap_or_default(),
    };
    // The one that runs out first leads: the least left, and of two alike the one that resets
    // later.
    limits.sort_by(|a, b| {
        a.left
            .cmp(&b.left)
            .then(b.reset_at.unwrap_or(0).cmp(&a.reset_at.unwrap_or(0)))
    });
    let spend = cached.and_then(|usage| match &usage.payg {
        payg::Status::Available(snapshot) => spend_of(snapshot),
        payg::Status::Unavailable => None,
    });
    if limits.is_empty() && spend.is_none() {
        return None;
    }
    let plan = row
        .plan
        .clone()
        .or_else(|| plan_quota.and_then(|plan| plan.plan.clone()));
    let provider = find_provider(&row.provider_id);
    Some(DashboardAccount {
        provider_id: row.provider_id.clone(),
        account_id: row.account_id.clone(),
        name: provider.map_or_else(|| row.provider_id.clone(), |p| p.label.to_owned()),
        label: row.label.clone(),
        logo_svg: provider.map(|p| p.logo_svg.to_owned()),
        sub: [Some(row.label.clone()), plan]
            .into_iter()
            .flatten()
            .filter(|part| !part.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
        limits,
        spend,
        resets: crate::resets::saved(row, now),
    })
}

/// What is left of one window; none when the provider reported neither a percent nor amounts.
fn limit_of(window: &quota::Window) -> Option<DashboardLimit> {
    let used = window
        .used_percent
        .filter(|percent| percent.is_finite())
        .or_else(|| {
            window
                .used
                .zip(window.limit)
                .filter(|(_, limit)| *limit > 0.0)
                .map(|(used, limit)| used / limit * 100.0)
        })
        .or_else(|| {
            window
                .remaining
                .zip(window.limit)
                .filter(|(_, limit)| *limit > 0.0)
                .map(|(left, limit)| 100.0 - left / limit * 100.0)
        })
        .filter(|used| used.is_finite())?;
    Some(DashboardLimit {
        id: window.id.clone(),
        label: window.label.clone(),
        left: (100.0 - used).round().clamp(0.0, 100.0) as u8,
        reset_at: window.reset_at.as_deref().and_then(parse_timestamp),
    })
}

fn spend_of(snapshot: &payg::Snapshot) -> Option<DashboardSpend> {
    if let Some(budget) = snapshot
        .budgets
        .iter()
        .find(|budget| budget.limit.is_finite() && budget.limit > 0.0)
    {
        return Some(DashboardSpend::Budget {
            left: (budget.limit - budget.used).max(0.0),
            limit: budget.limit,
            currency: budget.currency.clone(),
            period: period_text(&budget.period).map(str::to_owned),
        });
    }
    snapshot
        .balances
        .iter()
        .find(|balance| balance.available.is_finite())
        .map(|balance| DashboardSpend::Balance {
            left: balance.available,
            currency: balance.currency.clone(),
        })
}

fn period_text(period: &payg::SpendPeriod) -> Option<&'static str> {
    match period {
        payg::SpendPeriod::Daily => Some("today"),
        payg::SpendPeriod::Weekly => Some("this week"),
        payg::SpendPeriod::Monthly => Some("this month"),
        payg::SpendPeriod::BillingCycle => Some("this cycle"),
        payg::SpendPeriod::Lifetime | payg::SpendPeriod::Unknown => None,
    }
}

/// What a cost list adds up to at API prices, in millionths of a US dollar: the API estimate,
/// or the API price of a subscription request.
fn api_price(costs: &[CostTotal]) -> i64 {
    costs
        .iter()
        .filter(|cost| {
            cost.currency == "USD"
                && matches!(
                    cost.basis,
                    CostBasis::EstimatedApi | CostBasis::SubscriptionApiEquivalent
                )
        })
        .map(|cost| i64::try_from(cost.millionths).unwrap_or(i64::MAX))
        .fold(0, i64::saturating_add)
}

/// Which day a time falls on. The last day runs at most 26 hours, a day across a clock change.
fn day_index(starts: &[i64], at: i64) -> Option<usize> {
    let index = starts.iter().rposition(|start| *start <= at)?;
    let end = starts
        .get(index + 1)
        .copied()
        .unwrap_or(starts[index] + 26 * HOUR);
    (at < end).then_some(index)
}

/// The days from the daily cost per provider (cost and its split) and an hourly report (tokens,
/// and each day's cost by this time of day, so today is set against like for like).
fn week(costs: &[DailyProviderCost], buckets: &[Bucket], starts: &[i64], now: i64) -> Vec<UsedDay> {
    let mut days: Vec<UsedDay> = starts
        .iter()
        .map(|start| UsedDay {
            starts_at: *start,
            cost: 0,
            by_now: 0,
            tokens: None,
            parts: Vec::new(),
        })
        .collect();
    let mut providers: Vec<(String, i64)> = Vec::new();
    let mut by_day: Vec<(usize, &str, i64)> = Vec::new();
    for row in costs {
        // A daily row starts at midnight by the query's fixed offset; two hours in lands on the
        // right local day across a clock change.
        let Some(index) = day_index(starts, row.starts_at + 2 * HOUR) else {
            continue;
        };
        let cost = api_price(&row.costs);
        days[index].cost = days[index].cost.saturating_add(cost);
        by_day.push((index, &row.provider_id, cost));
        match providers.iter_mut().find(|(id, _)| *id == row.provider_id) {
            Some((_, total)) => *total = total.saturating_add(cost),
            None => providers.push((row.provider_id.clone(), cost)),
        }
    }
    // The same providers in the same order every day, the biggest over the days first.
    providers.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    for day in &mut days {
        day.parts = providers
            .iter()
            .map(|(id, _)| UsedPart {
                provider_id: id.clone(),
                name: find_provider(id).map_or_else(|| id.clone(), |p| p.label.to_owned()),
                cost: 0,
            })
            .collect();
    }
    for (index, provider, cost) in by_day {
        if let Some(part) = days[index]
            .parts
            .iter_mut()
            .find(|part| part.provider_id == provider)
        {
            part.cost = part.cost.saturating_add(cost);
        }
    }
    let clock = now - starts.last().copied().unwrap_or(now);
    for bucket in buckets {
        let Some(index) = day_index(starts, bucket.starts_at) else {
            continue;
        };
        let day = &mut days[index];
        if let Some(tokens) = bucket.statistics.total_tokens.value {
            let tokens = i64::try_from(tokens).unwrap_or(i64::MAX);
            day.tokens = Some(day.tokens.unwrap_or(0).saturating_add(tokens));
        }
        if bucket.starts_at - day.starts_at < clock {
            day.by_now = day
                .by_now
                .saturating_add(api_price(&bucket.statistics.costs));
        }
    }
    days
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_contracts::providers::usage::reporting::{Measurement, Statistics};
    use serde_json::json;

    const DAY: i64 = 86_400;

    fn cost(basis: CostBasis, millionths: u64) -> CostTotal {
        CostTotal {
            currency: "USD".into(),
            basis,
            millionths,
            reported: 1,
            attempts: 1,
        }
    }

    fn bucket(starts_at: i64, tokens: u64, millionths: u64) -> Bucket {
        Bucket {
            starts_at,
            statistics: Statistics {
                total_tokens: Measurement {
                    value: Some(tokens),
                    reported: 1,
                    attempts: 1,
                },
                costs: vec![cost(CostBasis::EstimatedApi, millionths)],
                ..Default::default()
            },
        }
    }

    #[test]
    fn the_week_splits_cost_by_provider_and_counts_today_by_this_time() {
        let starts = [0, DAY, 2 * DAY];
        let now = 2 * DAY + 10 * HOUR;
        let costs = [
            DailyProviderCost {
                starts_at: 0,
                provider_id: "openai".into(),
                observed_attempts: 2,
                costs: vec![
                    cost(CostBasis::EstimatedApi, 2_000_000),
                    // Billed money is not an API price.
                    cost(CostBasis::ProviderBilled, 9_000_000),
                ],
            },
            DailyProviderCost {
                starts_at: 2 * DAY,
                provider_id: "anthropic".into(),
                observed_attempts: 1,
                costs: vec![cost(CostBasis::SubscriptionApiEquivalent, 5_000_000)],
            },
            DailyProviderCost {
                starts_at: 2 * DAY,
                provider_id: "openai".into(),
                observed_attempts: 1,
                costs: vec![cost(CostBasis::EstimatedApi, 1_000_000)],
            },
        ];
        let buckets = [
            bucket(3 * HOUR, 100, 1_500_000),
            // Later in the day than it is now: in the day's cost, not in its cost by now.
            bucket(20 * HOUR, 50, 500_000),
            bucket(2 * DAY + 9 * HOUR, 70, 6_000_000),
        ];
        let days = week(&costs, &buckets, &starts, now);
        assert_eq!(
            days.iter().map(|day| day.cost).collect::<Vec<_>>(),
            [2_000_000, 0, 6_000_000]
        );
        assert_eq!(
            days.iter().map(|day| day.by_now).collect::<Vec<_>>(),
            [1_500_000, 0, 6_000_000]
        );
        assert_eq!(
            days.iter().map(|day| day.tokens).collect::<Vec<_>>(),
            [Some(150), None, Some(70)]
        );
        // Biggest over the days first, on every day.
        for day in &days {
            assert_eq!(
                day.parts
                    .iter()
                    .map(|part| part.provider_id.as_str())
                    .collect::<Vec<_>>(),
                ["anthropic", "openai"]
            );
        }
        assert_eq!(days[2].parts[0].cost, 5_000_000);
        assert_eq!(days[0].parts[1].cost, 2_000_000);
    }

    #[test]
    fn accounts_lead_with_the_tightest_limit_and_skip_ones_that_report_nothing() {
        let rows: Vec<AccountUsage> = serde_json::from_value(json!([
            {
                "account_id": "work", "provider_id": "openai", "label": "Work", "enabled": true,
                "plan": "Pro", "cached_usage": null, "unpriced_credit_quantity": null,
                "reset_support": {"status": "unavailable", "reason": "unsupported"},
                "latest_reset": null,
                "quota": {
                    "provider_id": "openai", "account_id": "work", "verified_subject": null,
                    "revision": 1, "observed_at": 1, "fresh_until": 2, "source": "provider",
                    "ordinary_usage_allowed": true, "available_reset_count": 2,
                    "windows": [
                        {"unit": "requests", "semantics": "plan", "model_ids": [],
                            "window": {"id": "week", "label": "Weekly", "kind": "requests",
                            "period": {"kind": "weekly"}, "used_percent": 40.0,
                            "reset_at": "1970-01-02T00:00:00Z"}},
                        {"unit": "requests", "semantics": "plan", "model_ids": [],
                            "window": {"id": "5h", "label": "5 hours", "kind": "requests",
                            "period": {"kind": "rolling", "seconds": 18000}, "used": 90.0,
                            "limit": 100.0}}
                    ]
                }
            },
            {
                "account_id": "off", "provider_id": "openai", "label": "Off", "enabled": false,
                "plan": null, "quota": null, "cached_usage": null,
                "unpriced_credit_quantity": null,
                "reset_support": {"status": "unavailable", "reason": "unsupported"},
                "latest_reset": null
            },
            {
                "account_id": "bare", "provider_id": "deepseek", "label": "Bare",
                "enabled": true, "plan": null, "quota": null, "cached_usage": null,
                "unpriced_credit_quantity": null,
                "reset_support": {"status": "unavailable", "reason": "unsupported"},
                "latest_reset": null
            }
        ]))
        .unwrap();
        let usage = dashboard_accounts(&rows, 1);
        assert!(usage.connected);
        assert_eq!(usage.accounts.len(), 1);
        let account = &usage.accounts[0];
        assert_eq!(account.sub, "Work · Pro");
        assert_eq!(account.resets, None);
        assert_eq!(
            account
                .limits
                .iter()
                .map(|limit| (limit.label.as_str(), limit.left, limit.reset_at))
                .collect::<Vec<_>>(),
            [("5 hours", 10, None), ("Weekly", 60, Some(DAY))]
        );
        assert!(!dashboard_accounts(&[], 1).connected);
    }
}
