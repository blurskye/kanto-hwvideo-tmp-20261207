//! Gemini Code Assist `retrieveUserQuota` response normalization.

use crate::providers::quota::{Period, Snapshot, Window, WindowKind};
use serde_json::Value;
use std::collections::HashSet;

pub(super) struct Bucket {
    model_id: Option<String>,
    token_type: String,
    remaining: Option<f64>,
    remaining_fraction: Option<f64>,
    reset_at: Option<String>,
}

pub(super) fn parse(raw: &Value) -> anyhow::Result<Vec<Bucket>> {
    let buckets = raw
        .get("buckets")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("Gemini quota response has no buckets array"))?;
    Ok(buckets.iter().filter_map(parse_bucket).collect())
}

fn parse_bucket(raw: &Value) -> Option<Bucket> {
    let bucket = raw.as_object()?;
    Some(Bucket {
        model_id: bucket
            .get("modelId")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|model| !model.is_empty())
            .map(str::to_owned),
        token_type: bucket
            .get("tokenType")
            .and_then(Value::as_str)
            .unwrap_or("quota")
            .to_owned(),
        remaining_fraction: bucket
            .get("remainingFraction")
            .and_then(Value::as_f64)
            .filter(|value| (0.0..=1.0).contains(value)),
        remaining: bucket
            .get("remainingAmount")
            .and_then(Value::as_str)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && *value >= 0.0),
        reset_at: bucket
            .get("resetTime")
            .and_then(Value::as_str)
            .map(str::to_owned),
    })
}

pub(super) fn model_ids(buckets: &[Bucket]) -> Vec<String> {
    let mut seen = HashSet::new();
    buckets
        .iter()
        .filter_map(|bucket| bucket.model_id.as_deref())
        .filter(|model| seen.insert(*model))
        .map(str::to_owned)
        .collect()
}

pub(super) fn snapshot(buckets: Vec<Bucket>, plan: Option<String>) -> Option<Snapshot> {
    let windows = buckets
        .into_iter()
        .enumerate()
        .filter_map(|(index, bucket)| bucket.into_window(index))
        .collect::<Vec<_>>();
    (!windows.is_empty()).then_some(Snapshot {
        plan,
        windows,
        ..Snapshot::default()
    })
}

impl Bucket {
    fn into_window(self, index: usize) -> Option<Window> {
        if self.remaining_fraction.is_none() && self.remaining.is_none() {
            return None;
        }
        let kind = match self.token_type.to_ascii_uppercase().as_str() {
            "REQUEST" | "REQUESTS" => WindowKind::Requests,
            "TOKEN" | "TOKENS" => WindowKind::Tokens,
            "CREDIT" | "CREDITS" => WindowKind::Credits,
            _ => WindowKind::Other,
        };
        Some(Window {
            id: format!("{}-{index}", self.model_id.as_deref().unwrap_or("account")),
            label: self.model_id.unwrap_or(self.token_type),
            kind,
            period: Period::Unknown,
            used: None,
            limit: None,
            remaining: self.remaining,
            used_percent: self.remaining_fraction.map(|fraction| (1.0 - fraction) * 100.0),
            reset_at: self.reset_at,
            breakdown: Vec::new(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_code_assist_bucket() {
        let buckets = parse(
            &json!({"buckets":[{"modelId":"gemini-2.5-pro","tokenType":"REQUESTS","remainingFraction":0.75,"resetTime":"2025-10-22T16:01:15Z"}]}),
        )
        .unwrap();
        let snapshot = snapshot(buckets, Some("standard".to_owned())).unwrap();
        assert_eq!(snapshot.windows[0].kind, WindowKind::Requests);
        assert_eq!(snapshot.windows[0].used_percent, Some(25.0));
        assert_eq!(
            snapshot.windows[0].reset_at.as_deref(),
            Some("2025-10-22T16:01:15Z")
        );
    }
}
