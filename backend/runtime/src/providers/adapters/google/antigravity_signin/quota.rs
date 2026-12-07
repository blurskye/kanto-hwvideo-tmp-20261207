//! Antigravity model allowance normalization from `fetchAvailableModels`.

use crate::providers::quota::{Period, Snapshot, Window, WindowKind};
use serde_json::Value;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    let models = raw
        .get("models")
        .and_then(Value::as_object)
        .ok_or_else(|| anyhow::anyhow!("Antigravity response has no models object"))?;
    let windows = models
        .iter()
        .filter_map(|(id, model)| {
            let quota = model.get("quotaInfo")?;
            let remaining_fraction = quota.get("remainingFraction")?.as_f64()?;
            if !(0.0..=1.0).contains(&remaining_fraction) {
                return None;
            }
            let label = model
                .get("displayName")
                .and_then(Value::as_str)
                .unwrap_or(id);
            Some(Window {
                id: id.clone(),
                label: label.to_owned(),
                kind: WindowKind::Other,
                // The response exposes reset time but not a stable duration.
                period: Period::Unknown,
                used: None,
                limit: None,
                remaining: None,
                used_percent: Some((1.0 - remaining_fraction) * 100.0),
                reset_at: quota
                    .get("resetTime")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                breakdown: Vec::new(),
            })
        })
        .collect::<Vec<_>>();
    if windows.is_empty() {
        anyhow::bail!("Antigravity response has no model quotaInfo entries")
    }
    Ok(Snapshot {
        windows,
        ..Snapshot::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_remaining_fraction_without_inventing_a_period() {
        let snapshot = parse(&json!({"models":{
            "gemini-3-pro":{
                "displayName":"Gemini 3 Pro",
                "quotaInfo":{"remainingFraction":0.8,"resetTime":"2026-02-08T10:00:00Z"}
            }
        }}))
        .unwrap();
        assert!((snapshot.windows[0].used_percent.unwrap() - 20.0).abs() < 1e-9);
        assert_eq!(snapshot.windows[0].period, Period::Unknown);
    }
}
