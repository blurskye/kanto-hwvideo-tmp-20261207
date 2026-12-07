//! GitHub Copilot `/copilot_internal/user` quota normalization.

use crate::providers::quota::{Period, Snapshot, Window, WindowKind};
use serde_json::Value;

pub(super) fn parse(raw: &Value) -> Option<Snapshot> {
    let reset_at = raw
        .get("quota_reset_date_utc")
        .or_else(|| raw.get("quota_reset_date"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    let plan = nonempty_string(raw.get("copilot_plan"));
    let windows = raw
        .get("quota_snapshots")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        .filter_map(|(name, snapshot)| parse_window(name, snapshot, reset_at.clone()))
        .collect::<Vec<_>>();
    if plan.is_none() && windows.is_empty() {
        return None;
    }
    Some(Snapshot {
        plan,
        windows,
        ..Snapshot::default()
    })
}

pub(super) fn account_label(raw: &Value) -> Option<String> {
    nonempty_string(raw.get("login"))
}

fn nonempty_string(value: Option<&Value>) -> Option<String> {
    value?
        .as_str()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn request_count(value: Option<&Value>) -> Option<f64> {
    // Reject counts beyond the exact integer range of the quota view's f64.
    const MAX_REQUESTS: f64 = 9_007_199_254_740_991.0;
    value?
        .as_f64()
        .filter(|count| (0.0..=MAX_REQUESTS).contains(count))
}

fn parse_window(name: &str, raw: &Value, reset_at: Option<String>) -> Option<Window> {
    let snapshot = raw.as_object()?;
    if snapshot.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let limit = request_count(snapshot.get("entitlement"));
    let remaining = request_count(
        snapshot
            .get("remaining")
            .or_else(|| snapshot.get("quota_remaining")),
    )
    .filter(|remaining| limit.is_none_or(|limit| *remaining <= limit));
    let used = limit
        .zip(remaining)
        .map(|(limit, remaining)| limit - remaining);
    // If both counts are known, derive the ratio from them rather than
    // publishing a contradictory reported percentage.
    let used_percent = match (limit, used) {
        (Some(limit), _) if limit == 0.0 => None,
        (Some(limit), Some(used)) => Some((used / limit) * 100.0),
        _ => snapshot
            .get("percent_remaining")
            .and_then(Value::as_f64)
            .filter(|percent| (0.0..=100.0).contains(percent))
            .map(|remaining| 100.0 - remaining),
    };
    if limit.is_none() && remaining.is_none() && used_percent.is_none() {
        return None;
    }
    Some(Window {
        id: name.to_owned(),
        label: name.replace('_', " "),
        kind: WindowKind::Requests,
        period: Period::Unknown,
        used,
        limit,
        remaining,
        used_percent,
        reset_at,
        breakdown: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_copilot_entitlements_and_drops_unknown_fields() {
        let snapshot = parse(&json!({
            "login":"octocat",
            "copilot_plan":"individual",
            "secret":"drop-me",
            "quota_reset_date_utc":"2026-07-01T00:00:00Z",
            "quota_snapshots":{
                "premium_interactions":{
                    "entitlement":300,
                    "remaining":212,
                    "unlimited":false,
                    "internal":"drop-me"
                }
            }
        }))
        .unwrap();
        assert_eq!(
            account_label(&json!({"login":"octocat"})).as_deref(),
            Some("octocat")
        );
        assert_eq!(snapshot.windows[0].used, Some(88.0));
        assert_eq!(snapshot.windows[0].limit, Some(300.0));
        assert_eq!(snapshot.windows[0].remaining, Some(212.0));
    }
}
