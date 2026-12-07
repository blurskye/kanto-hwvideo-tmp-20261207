//! Claude subscription usage and optional overage-budget normalization.

use crate::providers::{
    payg::{self, Budget, SpendPeriod},
    quota::{Period, Snapshot, Window, WindowKind},
};
use serde_json::Value;
use std::collections::HashSet;

pub(crate) struct Parsed {
    pub subscription: Option<Snapshot>,
    pub payg: Option<payg::Snapshot>,
}

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Parsed> {
    let mut windows = Vec::new();
    for (key, label, period) in [
        ("five_hour", "5h", Period::Rolling { seconds: 18_000 }),
        ("seven_day", "weekly", Period::Weekly),
        ("seven_day_opus", "Opus weekly", Period::Weekly),
        ("seven_day_sonnet", "Sonnet weekly", Period::Weekly),
        ("seven_day_oauth_apps", "OAuth apps weekly", Period::Weekly),
        ("seven_day_cowork", "Cowork weekly", Period::Weekly),
    ] {
        if let Some(window) = parse_legacy_window(raw.get(key), key, label, period) {
            windows.push(window);
        }
    }

    let mut ids = windows
        .iter()
        .map(|window| window.id.clone())
        .collect::<HashSet<_>>();
    if let Some(limits) = raw.get("limits").and_then(Value::as_array) {
        for (index, limit) in limits.iter().enumerate() {
            if let Some(window) = parse_limit(limit, index) {
                if ids.insert(window.id.clone()) {
                    windows.push(window);
                }
            }
        }
    }

    let subscription = (!windows.is_empty()).then_some(Snapshot {
        plan: None,
        windows,
    });
    let payg = parse_extra_usage(raw.get("extra_usage"));
    if subscription.is_none() && payg.is_none() {
        anyhow::bail!("Claude usage response has no usable allowance or overage fields")
    }
    Ok(Parsed { subscription, payg })
}

fn parse_legacy_window(
    raw: Option<&Value>,
    id: &str,
    label: &str,
    period: Period,
) -> Option<Window> {
    let raw = raw?.as_object()?;
    let used_percent = percent(raw.get("utilization")?)?;
    Some(Window {
        id: id.to_owned(),
        label: label.to_owned(),
        kind: WindowKind::Other,
        period,
        used: None,
        limit: None,
        remaining: None,
        used_percent: Some(used_percent),
        reset_at: raw
            .get("resets_at")
            .and_then(Value::as_str)
            .map(str::to_owned),
        breakdown: Vec::new(),
    })
}

fn parse_limit(raw: &Value, index: usize) -> Option<Window> {
    let kind = raw.get("kind").and_then(Value::as_str)?;
    let used_percent = percent(raw.get("percent")?)?;
    let model = raw
        .pointer("/scope/model/display_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let (id, label, period) = match kind {
        "session" => (
            "five_hour".to_owned(),
            "5h".to_owned(),
            Period::Rolling { seconds: 18_000 },
        ),
        "weekly_all" => ("seven_day".to_owned(), "weekly".to_owned(), Period::Weekly),
        "weekly_scoped" => {
            let model = model.unwrap_or("model");
            (
                format!("weekly-scoped-{model}"),
                format!("{model} weekly"),
                Period::Weekly,
            )
        }
        _ => (
            format!("{kind}-{index}"),
            kind.replace('_', " "),
            Period::Unknown,
        ),
    };
    Some(Window {
        id,
        label,
        kind: WindowKind::Other,
        period,
        used: None,
        limit: None,
        remaining: None,
        used_percent: Some(used_percent),
        reset_at: raw
            .get("resets_at")
            .and_then(Value::as_str)
            .map(str::to_owned),
        breakdown: Vec::new(),
    })
}

fn percent(value: &Value) -> Option<f64> {
    value.as_f64().filter(|n| (0.0..=100.0).contains(n))
}

fn parse_extra_usage(raw: Option<&Value>) -> Option<payg::Snapshot> {
    let raw = raw?.as_object()?;
    if raw.get("is_enabled").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let nonnegative = |value: &Value| value.as_f64().filter(|n| n.is_finite() && *n >= 0.0);
    let limit_cents = nonnegative(raw.get("monthly_limit")?)?;
    let used_cents = nonnegative(raw.get("used_credits")?)?;
    let currency = match raw.get("currency") {
        None => "USD",
        Some(value) => {
            let code = value.as_str()?.trim();
            if code.len() != 3 || !code.bytes().all(|byte| byte.is_ascii_alphabetic()) {
                return None;
            }
            code
        }
    };
    let limit = limit_cents / 100.0;
    let used = used_cents / 100.0;
    Some(payg::Snapshot {
        budgets: vec![Budget {
            id: "extra-usage".to_owned(),
            label: "extra usage".to_owned(),
            currency: currency.to_ascii_uppercase(),
            limit,
            used,
            remaining: (limit - used).max(0.0),
            period: SpendPeriod::Monthly,
        }],
        ..payg::Snapshot::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn separates_subscription_windows_from_paid_overage() {
        let parsed = parse(&json!({
            "five_hour":{"utilization":25.0,"resets_at":"2026-01-28T15:00:00Z"},
            "seven_day":{"utilization":40.0,"resets_at":"2026-02-01T00:00:00Z"},
            "seven_day_opus":null,
            "extra_usage":{"is_enabled":true,"used_credits":500,"monthly_limit":10000,"currency":"USD"}
        }))
        .unwrap();
        let subscription = parsed.subscription.unwrap();
        assert_eq!(subscription.windows[0].used_percent, Some(25.0));
        let overage = parsed.payg.unwrap();
        assert_eq!(overage.budgets[0].limit, 100.0);
        assert_eq!(overage.budgets[0].used, 5.0);
        assert_eq!(overage.budgets[0].remaining, 95.0);
    }
}
