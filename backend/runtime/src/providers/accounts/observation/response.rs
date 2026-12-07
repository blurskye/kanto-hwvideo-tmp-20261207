//! Passive allowance facts from authenticated inference response headers.
use super::{quota_reporting_snapshot, Observation};
use crate::{providers::usage_reporting::UsageReporting, storage::db::Database};
use kanto_contracts::providers::{
    quota::{Period, Snapshot, Status, Window, WindowKind},
    usage::ProviderUsage,
};
use reqwest::header::HeaderMap;

fn number(headers: &HeaderMap, key: &str) -> Option<f64> {
    headers
        .get(key)?
        .to_str()
        .ok()?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite())
}

fn windows(provider: &str, headers: &HeaderMap) -> Vec<Window> {
    let fields: &[(&str, &str, u64)] = match provider {
        "openai" => &[
            ("primary", "x-codex-primary", 0),
            ("secondary", "x-codex-secondary", 0),
        ],
        "claude" => &[
            ("five_hour", "anthropic-ratelimit-unified-5h", 18_000),
            ("seven_day", "anthropic-ratelimit-unified-7d", 604_800),
        ],
        _ => return vec![],
    };
    fields
        .iter()
        .filter_map(|(id, prefix, fixed_seconds)| {
            let (used_percent, seconds, reset_key) = if provider == "openai" {
                let minutes = number(headers, &format!("{prefix}-window-minutes"))?;
                if minutes <= 0.0 || minutes.fract() != 0.0 || minutes > 525_600.0 {
                    return None;
                }
                (
                    number(headers, &format!("{prefix}-used-percent"))?,
                    (minutes * 60.0) as u64,
                    format!("{prefix}-reset-at"),
                )
            } else {
                (
                    number(headers, &format!("{prefix}-utilization"))? * 100.0,
                    *fixed_seconds,
                    format!("{prefix}-reset"),
                )
            };
            if !(0.0..=100.0).contains(&used_percent) {
                return None;
            }
            let reset_at = headers
                .get(&reset_key)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<i64>().ok())
                .and_then(crate::providers::quota::reset_from_unix_seconds);
            Some(Window {
                id: (*id).into(),
                label: (*id).into(),
                kind: WindowKind::Other,
                period: Period::Rolling { seconds },
                used: None,
                limit: None,
                remaining: None,
                used_percent: Some(used_percent),
                reset_at,
                breakdown: vec![],
            })
        })
        .collect()
}

pub(crate) async fn record(
    database: &Database,
    principal: &str,
    provider: &str,
    account: &str,
    headers: &HeaderMap,
) -> anyhow::Result<()> {
    let windows = windows(provider, headers);
    if windows.is_empty() {
        return Ok(());
    }
    let (revision, _) = super::account_observation(database, principal, provider, account).await?;
    let observation = Observation {
        model_revision: 0,
        models: vec![],
        cached_at: crate::providers::usage_reporting::now(),
        usage: ProviderUsage {
            subscription_quota: Status::Available(Snapshot {
                plan: None,
                windows,
            }),
            payg: kanto_contracts::providers::payg::Status::Unavailable,
        },
        account_label: None,
    };
    let sample =
        quota_reporting_snapshot(provider, account, u64::try_from(revision)?, &observation);
    UsageReporting::new(database.clone())
        .record_passive_quota(principal, &sample)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_only_reported_percent_windows_and_reset_times() {
        let mut headers = HeaderMap::new();
        headers.insert("x-codex-primary-used-percent", "20".parse().unwrap());
        headers.insert("x-codex-primary-window-minutes", "300".parse().unwrap());
        headers.insert("x-codex-primary-reset-at", "1800000000".parse().unwrap());
        let codex = windows("openai", &headers);
        assert_eq!(codex.len(), 1);
        assert_eq!(codex[0].used_percent, Some(20.0));
        assert!(codex[0].reset_at.is_some());
        assert!(windows("claude", &headers).is_empty());
        headers.insert(
            "anthropic-ratelimit-unified-5h-utilization",
            "0.4".parse().unwrap(),
        );
        headers.insert(
            "anthropic-ratelimit-unified-5h-reset",
            "1800000000".parse().unwrap(),
        );
        let claude = windows("claude", &headers);
        assert_eq!(claude[0].used_percent, Some(40.0));
        assert!(claude[0].reset_at.is_some());
        headers.insert("x-codex-primary-used-percent", "NaN".parse().unwrap());
        assert!(windows("openai", &headers).is_empty());
    }
}
