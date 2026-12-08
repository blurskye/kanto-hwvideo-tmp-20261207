//! Z.AI Coding Plan quota wire-format parser.
//!
//! The monitor endpoint is provider-specific and undocumented. Keep its field
//! interpretation here, beside the adapter, rather than teaching shared HTTP
//! discovery about Z.AI identities or payload shapes.

use crate::providers::quota::{
    reset_from_unix_milliseconds, Breakdown, Period, Snapshot, Window, WindowKind,
};
use serde_json::{Map, Value};
use std::collections::BTreeSet;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    if raw.get("success").and_then(Value::as_bool) == Some(false) {
        anyhow::bail!("Z.AI quota response reported failure")
    }
    if raw
        .get("code")
        .and_then(Value::as_i64)
        .is_some_and(|code| code != 200)
    {
        anyhow::bail!("Z.AI quota response returned a non-success code")
    }

    let payload = raw.get("data").unwrap_or(raw);
    let limits = payload
        .get("limits")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("Z.AI quota response has no limits array"))?;
    let windows = limits.iter().filter_map(parse_window).collect::<Vec<_>>();
    if windows.is_empty() {
        anyhow::bail!("Z.AI quota response has no usable limit windows")
    }
    let mut seen = BTreeSet::new();
    anyhow::ensure!(
        windows.iter().all(|window| seen.insert(&window.id)),
        "Z.AI quota response has ambiguous limit windows"
    );

    Ok(Snapshot {
        plan: payload
            .get("level")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|level| !level.is_empty())
            .map(str::to_owned),
        windows,
        ..Snapshot::default()
    })
}

fn parse_window(value: &Value) -> Option<Window> {
    let limit = value.as_object()?;
    let limit_type = string(limit, "type")?;
    let unit = unsigned(limit, "unit");
    let number = unsigned(limit, "number");
    let period = period(unit, number);
    let kind = match limit_type {
        "TOKENS_LIMIT" => WindowKind::Tokens,
        "CREDIT_LIMIT" => WindowKind::Credits,
        // Z.AI uses TIME_LIMIT for the separate MCP/search-tool allowance.
        "TIME_LIMIT" => WindowKind::ToolCalls,
        "RATE_LIMIT" | "TIMES_LIMIT" => WindowKind::Requests,
        _ => WindowKind::Other,
    };

    // Despite its name, `usage` is the allowance/capacity in observed Z.AI
    // responses. `currentValue` is consumed usage and `remaining` is capacity
    // left. Prefer those explicit fields and never derive invented values.
    let capacity = number_value(limit, "usage");
    let consumed = number_value(limit, "currentValue");
    let remaining = number_value(limit, "remaining");
    let used_percent = percentage(limit);
    if capacity.is_none() && consumed.is_none() && remaining.is_none() && used_percent.is_none() {
        return None;
    }

    Some(Window {
        id: format!(
            "{}-{}-{}",
            limit_type.to_ascii_lowercase(),
            unit.unwrap_or_default(),
            number.unwrap_or_default()
        ),
        label: label(limit_type, unit, number),
        kind,
        period,
        used: consumed,
        limit: capacity,
        remaining,
        used_percent,
        reset_at: integer(limit, "nextResetTime").and_then(reset_from_unix_milliseconds),
        breakdown: parse_breakdown(limit.get("usageDetails")),
    })
}

fn period(unit: Option<u64>, number: Option<u64>) -> Period {
    match (unit, number) {
        (Some(3), Some(hours)) if hours > 0 => Period::Rolling {
            seconds: hours.saturating_mul(60 * 60),
        },
        (Some(6), Some(1)) => Period::Weekly,
        (Some(5), Some(1)) => Period::Monthly,
        _ => Period::Unknown,
    }
}

fn label(limit_type: &str, unit: Option<u64>, number: Option<u64>) -> String {
    match (unit, number) {
        (Some(3), Some(hours)) if hours > 0 => format!("{hours}h"),
        (Some(6), Some(1)) => "week".to_owned(),
        (Some(5), Some(1)) => "month".to_owned(),
        _ if limit_type == "TIME_LIMIT" => "tools".to_owned(),
        _ => limit_type.trim_end_matches("_LIMIT").to_ascii_lowercase(),
    }
}

fn parse_breakdown(value: Option<&Value>) -> Vec<Breakdown> {
    value
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let entry = entry.as_object()?;
            let model = string(entry, "modelCode").or_else(|| string(entry, "model"))?;
            let used =
                number_value(entry, "currentValue").or_else(|| number_value(entry, "usage"));
            let used_percent = percentage(entry);
            if used.is_none() && used_percent.is_none() {
                return None;
            }
            Some(Breakdown {
                id: model.to_owned(),
                label: model.to_owned(),
                used,
                used_percent,
            })
        })
        .collect()
}

fn string<'a>(value: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    value
        .get(key)?
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
}

fn unsigned(value: &Map<String, Value>, key: &str) -> Option<u64> {
    value.get(key)?.as_u64()
}

fn integer(value: &Map<String, Value>, key: &str) -> Option<i64> {
    value.get(key)?.as_i64()
}

fn number_value(value: &Map<String, Value>, key: &str) -> Option<f64> {
    value
        .get(key)?
        .as_f64()
        .filter(|number| number.is_finite() && *number >= 0.0)
}

fn percentage(value: &Map<String, Value>) -> Option<f64> {
    number_value(value, "percentage").filter(|number| *number <= 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_token_and_tool_windows_without_reversing_usage_fields() {
        let snapshot = parse(&json!({
            "code": 200,
            "success": true,
            "data": {
                "level": "pro",
                "limits": [
                    {
                        "type": "TOKENS_LIMIT",
                        "unit": 3,
                        "number": 5,
                        "usage": 800000000,
                        "currentValue": 127694464,
                        "remaining": 672305536,
                        "percentage": 15,
                        "nextResetTime": 1770648402389_i64
                    },
                    {
                        "type": "TIME_LIMIT",
                        "unit": 5,
                        "number": 1,
                        "usage": 4000,
                        "currentValue": 1828,
                        "remaining": 2172,
                        "percentage": 45,
                        "usageDetails": [{"modelCode": "search-prime", "usage": 1433}]
                    }
                ]
            }
        }))
        .unwrap();

        assert_eq!(snapshot.plan.as_deref(), Some("pro"));
        assert_eq!(snapshot.windows[0].kind, WindowKind::Tokens);
        assert_eq!(
            snapshot.windows[0].period,
            Period::Rolling { seconds: 18_000 }
        );
        assert_eq!(snapshot.windows[0].limit, Some(800000000.0));
        assert_eq!(snapshot.windows[0].used, Some(127694464.0));
        assert_eq!(snapshot.windows[0].remaining, Some(672305536.0));
        assert_eq!(snapshot.windows[1].kind, WindowKind::ToolCalls);
        assert_eq!(snapshot.windows[1].breakdown[0].id, "search-prime");
    }

    #[test]
    fn parses_new_credit_limit_plans() {
        let snapshot = parse(&json!({
            "code": 200,
            "data": {
                "level": "lite",
                "limits": [
                    {"type":"CREDIT_LIMIT","unit":3,"number":5,"usage":2000,"currentValue":2005,"remaining":0,"percentage":100,"nextResetTime":1786624439633_i64},
                    {"type":"CREDIT_LIMIT","unit":6,"number":1,"usage":10000,"currentValue":2005,"remaining":7994,"percentage":20,"nextResetTime":1787210351998_i64}
                ]
            },
            "success": true
        }))
        .unwrap();

        assert_eq!(snapshot.windows[0].kind, WindowKind::Credits);
        assert_eq!(
            snapshot.windows[0].period,
            Period::Rolling { seconds: 18_000 }
        );
        assert_eq!(snapshot.windows[1].period, Period::Weekly);
    }

    #[test]
    fn rejects_successful_json_that_is_not_a_quota_payload() {
        assert!(parse(&json!({"code": 200, "data": {}})).is_err());
        assert!(parse(&json!({"success": false, "data": {"limits": []}})).is_err());
    }
}
