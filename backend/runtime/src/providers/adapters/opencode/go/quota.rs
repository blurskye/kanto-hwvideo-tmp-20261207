//! OpenCode Go `/zen/go/v1/usage` allowance normalization.

use crate::providers::quota::{Period, Snapshot, Window, WindowKind};
use serde_json::Value;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    let usage = raw.get("usage").unwrap_or(raw);
    let windows = [
        ("rolling", "5h", Period::Rolling { seconds: 18_000 }),
        ("weekly", "weekly", Period::Weekly),
        ("monthly", "monthly", Period::Monthly),
    ]
    .into_iter()
    .filter_map(|(key, label, period)| parse_window(usage.get(key), key, label, period))
    .collect::<Vec<_>>();
    if windows.is_empty() {
        anyhow::bail!("OpenCode Go usage response has no usable windows")
    }
    Ok(Snapshot {
        plan: Some("Go".to_owned()),
        windows,
    })
}

fn parse_window(raw: Option<&Value>, id: &str, label: &str, period: Period) -> Option<Window> {
    let raw = raw?.as_object()?;
    let used_percent = raw
        .get("percent")
        .or_else(|| raw.get("usagePercent"))
        .and_then(Value::as_f64)
        .filter(|percent| (0.0..=100.0).contains(percent))?;
    Some(Window {
        id: id.to_owned(),
        label: label.to_owned(),
        kind: WindowKind::Credits,
        period,
        used: None,
        limit: None,
        remaining: None,
        used_percent: Some(used_percent),
        reset_at: raw
            .get("resetsAt")
            .and_then(Value::as_str)
            .map(str::to_owned),
        breakdown: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_current_key_usage_response() {
        let snapshot = parse(&json!({"usage":{
            "rolling":{"status":"ok","percent":39,"resetsAt":"2026-08-17T12:30:33Z"},
            "weekly":{"status":"ok","percent":15,"resetsAt":"2026-08-24T00:00:00Z"},
            "monthly":{"status":"ok","percent":13,"resetsAt":"2026-09-01T04:14:25Z"}
        }}))
        .unwrap();
        assert_eq!(snapshot.windows.len(), 3);
        assert_eq!(snapshot.windows[0].used_percent, Some(39.0));
        assert_eq!(snapshot.windows[2].period, Period::Monthly);
    }
}
