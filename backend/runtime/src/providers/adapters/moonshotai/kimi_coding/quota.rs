//! Kimi Coding `/coding/v1/usages` allowance normalization.

use crate::providers::quota::{Period, Snapshot, Window, WindowKind};
use serde_json::Value;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    let mut windows = Vec::new();
    if let Some(usage) = raw.get("usage") {
        if let Some(window) = parse_detail("weekly", "weekly", Period::Weekly, usage) {
            windows.push(window);
        }
    }
    if let Some(limits) = raw.get("limits").and_then(Value::as_array) {
        for (index, limit) in limits.iter().enumerate() {
            let Some(detail) = limit.get("detail") else {
                continue;
            };
            let period = parse_period(limit.get("window"));
            let label = period_label(&period);
            if let Some(window) = parse_detail(&format!("rolling-{index}"), &label, period, detail)
            {
                windows.push(window);
            }
        }
    }
    if windows.is_empty() {
        anyhow::bail!("Kimi usage response has no usable allowance windows")
    }
    Ok(Snapshot {
        plan: raw
            .pointer("/user/membership/level")
            .and_then(Value::as_str)
            .map(str::to_owned),
        windows,
    })
}

fn parse_detail(id: &str, label: &str, period: Period, detail: &Value) -> Option<Window> {
    let limit = number(detail.get("limit"));
    let used = number(detail.get("used"));
    let remaining = number(detail.get("remaining"));
    if limit.is_none() && used.is_none() && remaining.is_none() {
        return None;
    }
    let used_percent = match (used, limit) {
        (Some(used), Some(limit)) if limit > 0.0 && used <= limit => Some((used / limit) * 100.0),
        _ => None,
    };
    Some(Window {
        id: id.to_owned(),
        label: label.to_owned(),
        kind: WindowKind::Requests,
        period,
        used,
        limit,
        remaining,
        used_percent,
        reset_at: detail
            .get("resetTime")
            .and_then(Value::as_str)
            .map(str::to_owned),
        breakdown: Vec::new(),
    })
}

fn parse_period(window: Option<&Value>) -> Period {
    let Some(window) = window else {
        return Period::Unknown;
    };
    let Some(duration) = window.get("duration").and_then(Value::as_u64) else {
        return Period::Unknown;
    };
    let multiplier = match window.get("timeUnit").and_then(Value::as_str) {
        Some("TIME_UNIT_SECOND") => 1,
        Some("TIME_UNIT_MINUTE") => 60,
        Some("TIME_UNIT_HOUR") => 60 * 60,
        Some("TIME_UNIT_DAY") => 24 * 60 * 60,
        _ => return Period::Unknown,
    };
    Period::Rolling {
        seconds: duration.saturating_mul(multiplier),
    }
}

fn period_label(period: &Period) -> String {
    match period {
        Period::Rolling { seconds } if seconds % 3600 == 0 => format!("{}h", seconds / 3600),
        Period::Rolling { seconds } => format!("{seconds}s"),
        Period::Weekly => "weekly".to_owned(),
        Period::Monthly => "monthly".to_owned(),
        Period::Unknown => "usage window".to_owned(),
    }
}

fn number(value: Option<&Value>) -> Option<f64> {
    let value = value?;
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse::<f64>().ok())
        .filter(|number| number.is_finite() && *number >= 0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_weekly_and_five_hour_windows() {
        let snapshot = parse(&json!({
            "user": {"membership": {"level": "LEVEL_ADVANCED"}},
            "usage": {"limit":"2048","used":"214","remaining":"1834","resetTime":"2026-01-09T15:23:13Z"},
            "limits":[{
                "window":{"duration":300,"timeUnit":"TIME_UNIT_MINUTE"},
                "detail":{"limit":"200","used":"139","remaining":"61","resetTime":"2026-01-06T13:33:02Z"}
            }]
        }))
        .unwrap();
        assert_eq!(snapshot.plan.as_deref(), Some("LEVEL_ADVANCED"));
        assert_eq!(snapshot.windows[0].period, Period::Weekly);
        assert_eq!(snapshot.windows[0].remaining, Some(1834.0));
        assert_eq!(
            snapshot.windows[1].period,
            Period::Rolling { seconds: 18_000 }
        );
        assert_eq!(snapshot.windows[1].used_percent, Some(69.5));
    }

    #[test]
    fn does_not_invent_zero_usage_for_missing_detail() {
        assert!(parse(
            &json!({"limits":[{"window":{"duration":300,"timeUnit":"TIME_UNIT_MINUTE"}}]})
        )
        .is_err());
    }
}
