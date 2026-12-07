//! MiniMax Token Plan `/v1/token_plan/remains` normalization.
//!
//! MiniMax's `*_usage_count` fields are observed to contain remaining counts,
//! despite their names. Percentage-only plans use explicit remaining-percent
//! fields. Status-only zero/zero buckets are skipped because upstream status 3
//! has had conflicting meanings across plan generations.

use crate::providers::quota::{reset_from_unix_milliseconds, Period, Snapshot, Window, WindowKind};
use serde_json::Value;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    if raw
        .pointer("/base_resp/status_code")
        .and_then(Value::as_i64)
        .is_some_and(|code| code != 0)
    {
        anyhow::bail!("MiniMax quota response reported failure")
    }
    let entries = raw
        .get("model_remains")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("MiniMax quota response has no model_remains array"))?;
    let mut windows = Vec::new();
    for entry in entries {
        if let Some(window) = parse_window(entry, WindowScope::Current) {
            windows.push(window);
        }
        if let Some(window) = parse_window(entry, WindowScope::Weekly) {
            windows.push(window);
        }
    }
    if windows.is_empty() {
        anyhow::bail!("MiniMax quota response has no usable allowance windows")
    }
    Ok(Snapshot {
        windows,
        ..Snapshot::default()
    })
}

#[derive(Clone, Copy)]
enum WindowScope {
    Current,
    Weekly,
}

fn parse_window(entry: &Value, scope: WindowScope) -> Option<Window> {
    let model = entry.get("model_name")?.as_str()?.trim();
    if model.is_empty() {
        return None;
    }
    let (total_key, remaining_key, remaining_percent_key, status_key, start_key, end_key, suffix) =
        match scope {
            WindowScope::Current => (
                "current_interval_total_count",
                "current_interval_usage_count",
                "current_interval_remaining_percent",
                "current_interval_status",
                "start_time",
                "end_time",
                "current",
            ),
            WindowScope::Weekly => (
                "current_weekly_total_count",
                "current_weekly_usage_count",
                "current_weekly_remaining_percent",
                "current_weekly_status",
                "weekly_start_time",
                "weekly_end_time",
                "weekly",
            ),
        };
    let total = number(entry.get(total_key));
    let remaining_count = number(entry.get(remaining_key));
    let status = entry.get(status_key).and_then(Value::as_i64);
    let remaining_percent = number(entry.get(remaining_percent_key));
    let (used, limit, remaining, used_percent) = match (total, remaining_count) {
        (Some(total), Some(remaining)) if total > 0.0 && (0.0..=total).contains(&remaining) => {
            let used = total - remaining;
            (
                Some(used),
                Some(total),
                Some(remaining),
                Some((used / total) * 100.0),
            )
        }
        _ if status == Some(1) || status == Some(2) => {
            let used_percent =
                remaining_percent.map(|remaining| (100.0 - remaining).clamp(0.0, 100.0));
            if used_percent.is_none() {
                return None;
            }
            (None, None, None, used_percent)
        }
        _ => return None,
    };
    let start = entry.get(start_key).and_then(Value::as_i64);
    let end = entry.get(end_key).and_then(Value::as_i64);
    let period = match scope {
        WindowScope::Weekly => Period::Weekly,
        WindowScope::Current => match (start, end) {
            (Some(start), Some(end)) if end > start => Period::Rolling {
                seconds: ((end - start) / 1000) as u64,
            },
            _ => Period::Unknown,
        },
    };
    Some(Window {
        id: format!("{model}-{suffix}"),
        label: match scope {
            WindowScope::Current => format!("{model} current window"),
            WindowScope::Weekly => format!("{model} weekly"),
        },
        kind: WindowKind::Requests,
        period,
        used,
        limit,
        remaining,
        used_percent,
        reset_at: end.and_then(reset_from_unix_milliseconds),
        breakdown: Vec::new(),
    })
}

fn number(value: Option<&Value>) -> Option<f64> {
    value?.as_f64().filter(|number| number.is_finite())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn treats_misnamed_usage_count_as_remaining() {
        let snapshot = parse(&json!({
            "model_remains": [{
                "model_name": "MiniMax-M*",
                "start_time": 1778616000000_i64,
                "end_time": 1778634000000_i64,
                "current_interval_total_count": 1500,
                "current_interval_usage_count": 1417,
                "current_weekly_total_count": 10000,
                "current_weekly_usage_count": 9000,
                "weekly_end_time": 1779062400000_i64
            }],
            "base_resp": {"status_code": 0, "status_msg": "success"}
        }))
        .unwrap();
        assert_eq!(snapshot.windows[0].used, Some(83.0));
        assert_eq!(snapshot.windows[0].remaining, Some(1417.0));
        assert_eq!(
            snapshot.windows[0].period,
            Period::Rolling { seconds: 18_000 }
        );
        assert_eq!(snapshot.windows[1].used, Some(1000.0));
    }

    #[test]
    fn uses_authoritative_percent_for_time_based_plans() {
        let snapshot = parse(&json!({
            "model_remains": [{
                "model_name": "general",
                "current_interval_total_count": 0,
                "current_interval_usage_count": 0,
                "current_interval_remaining_percent": 99,
                "current_interval_status": 1,
                "current_weekly_total_count": 0,
                "current_weekly_usage_count": 0,
                "current_weekly_remaining_percent": 69,
                "current_weekly_status": 1
            }],
            "base_resp": {"status_code": 0}
        }))
        .unwrap();
        assert_eq!(snapshot.windows[0].used_percent, Some(1.0));
        assert_eq!(snapshot.windows[1].used_percent, Some(31.0));
    }

    #[test]
    fn skips_ambiguous_zero_zero_status_three_buckets() {
        assert!(parse(&json!({
            "model_remains": [{
                "model_name": "video",
                "current_interval_total_count": 0,
                "current_interval_usage_count": 0,
                "current_interval_remaining_percent": 100,
                "current_interval_status": 3
            }],
            "base_resp": {"status_code": 0}
        }))
        .is_err());
    }
}
