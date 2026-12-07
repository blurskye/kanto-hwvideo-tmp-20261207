//! OpenRouter current-key PAYG spend and budget normalization.

use crate::providers::payg::{finite_number, Budget, Snapshot, Spend, SpendPeriod};
use serde_json::Value;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    let data = raw
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("OpenRouter key response has no data object"))?;

    let mut spend = Vec::new();
    push_spend(
        &mut spend,
        data.get("usage"),
        "lifetime",
        SpendPeriod::Lifetime,
    );
    push_spend(
        &mut spend,
        data.get("usage_daily"),
        "today",
        SpendPeriod::Daily,
    );
    push_spend(
        &mut spend,
        data.get("usage_weekly"),
        "this week",
        SpendPeriod::Weekly,
    );
    push_spend(
        &mut spend,
        data.get("usage_monthly"),
        "this month",
        SpendPeriod::Monthly,
    );

    let budgets = match (
        data.get("limit").and_then(finite_number),
        data.get("limit_remaining").and_then(finite_number),
    ) {
        (Some(limit), Some(remaining)) if remaining <= limit => vec![Budget {
            id: "api-key-limit".to_owned(),
            label: "API key spending limit".to_owned(),
            currency: "USD".to_owned(),
            limit,
            used: limit - remaining,
            remaining,
            period: reset_period(data.get("limit_reset").and_then(Value::as_str)),
        }],
        _ => Vec::new(),
    };

    if spend.is_empty() && budgets.is_empty() {
        anyhow::bail!("OpenRouter key response has no usable spend or limit fields")
    }
    Ok(Snapshot {
        spend,
        budgets,
        ..Snapshot::default()
    })
}

fn push_spend(target: &mut Vec<Spend>, raw: Option<&Value>, label: &str, period: SpendPeriod) {
    if let Some(amount) = raw.and_then(finite_number) {
        target.push(Spend {
            id: label.replace(' ', "-"),
            label: label.to_owned(),
            currency: "USD".to_owned(),
            amount,
            period,
        });
    }
}

fn reset_period(value: Option<&str>) -> SpendPeriod {
    match value {
        Some("monthly") => SpendPeriod::Monthly,
        Some("daily") => SpendPeriod::Daily,
        Some("weekly") => SpendPeriod::Weekly,
        Some(_) => SpendPeriod::Unknown,
        None => SpendPeriod::Lifetime,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_documented_current_key_response() {
        let snapshot = parse(&json!({"data": {
            "limit": 100,
            "limit_remaining": 74.5,
            "limit_reset": "monthly",
            "usage": 250,
            "usage_daily": 1.5,
            "usage_weekly": 8.5,
            "usage_monthly": 25.5
        }}))
        .unwrap();
        assert!(snapshot.balances.is_empty());
        assert_eq!(snapshot.budgets[0].remaining, 74.5);
        assert_eq!(snapshot.budgets[0].period, SpendPeriod::Monthly);
        assert_eq!(snapshot.budgets[0].used, 25.5);
        assert_eq!(snapshot.budgets[0].used + snapshot.budgets[0].remaining, snapshot.budgets[0].limit);
        assert_eq!(snapshot.spend[0].amount, 250.0);
    }
}
