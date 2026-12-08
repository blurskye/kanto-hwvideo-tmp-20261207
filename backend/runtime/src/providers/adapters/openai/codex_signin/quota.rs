//! ChatGPT Codex `/backend-api/wham/usage` normalization.

use crate::providers::{
    payg::{self, Balance},
    quota::{
        reset_from_unix_milliseconds, reset_from_unix_seconds, Period, Snapshot, Window, WindowKind,
    },
};
use serde_json::Value;

pub(crate) struct Parsed {
    pub subscription: Option<Snapshot>,
    pub payg: Option<payg::Snapshot>,
}

pub(super) fn verified_allowance(
    raw: &Value,
    upstream: Option<&str>,
) -> Option<crate::providers::adapter::VerifiedAllowance> {
    let subject = raw.get("account_id")?.as_str()?;
    if Some(subject) != upstream || crate::providers::usage_reporting::bounded(subject).is_err() {
        return None;
    }
    let allowed = raw.pointer("/rate_limit/allowed")?.as_bool()?;
    Some(crate::providers::adapter::VerifiedAllowance {
        subject: subject.into(),
        allowed,
    })
}

pub(crate) fn windows(raw: &Value) -> Vec<Window> {
    let rate_limit = raw.get("rate_limit").or_else(|| raw.get("rate_limits"));
    let mut windows = Vec::new();
    if let Some(rate_limit) = rate_limit {
        for (key, label) in [
            ("primary_window", "primary"),
            ("secondary_window", "secondary"),
            ("primary", "primary"),
            ("secondary", "secondary"),
        ] {
            if windows.iter().any(|window: &Window| window.id == label) {
                continue;
            }
            if let Some(window) = parse_window(rate_limit.get(key), label, label) {
                windows.push(window);
            }
        }
    }
    if let Some(code_review) = raw.get("code_review_rate_limit") {
        if let Some(window) = parse_window(
            code_review
                .get("primary_window")
                .or_else(|| code_review.get("primary")),
            "code-review",
            "code review",
        ) {
            windows.push(window);
        }
    }
    windows
}

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Parsed> {
    let windows = windows(raw);
    let subscription = (!windows.is_empty()).then_some(Snapshot {
        plan: raw
            .get("plan_type")
            .and_then(Value::as_str)
            .map(str::to_owned),
        windows,
    });
    let payg = parse_credits(raw.get("credits"));
    if subscription.is_none() && payg.is_none() {
        anyhow::bail!("Codex usage response has no usable rate-limit or credit fields")
    }
    Ok(Parsed { subscription, payg })
}

fn parse_window(raw: Option<&Value>, id: &str, fallback_label: &str) -> Option<Window> {
    let raw = raw?.as_object()?;
    let used_percent = raw
        .get("used_percent")
        .or_else(|| raw.get("usedPercent"))
        .and_then(Value::as_f64)?;
    if !used_percent.is_finite() || !(0.0..=100.0).contains(&used_percent) {
        return None;
    }
    let seconds = raw
        .get("limit_window_seconds")
        .or_else(|| raw.get("window_seconds"))
        .and_then(Value::as_u64);
    let label = seconds
        .map(window_label)
        .unwrap_or_else(|| fallback_label.to_owned());
    Some(Window {
        id: id.to_owned(),
        label,
        kind: WindowKind::Other,
        period: seconds
            .map(|seconds| Period::Rolling { seconds })
            .unwrap_or(Period::Unknown),
        used: None,
        limit: None,
        remaining: None,
        used_percent: Some(used_percent),
        reset_at: parse_reset(raw),
        breakdown: Vec::new(),
    })
}

fn parse_reset(raw: &serde_json::Map<String, Value>) -> Option<String> {
    let value = raw
        .get("reset_at")
        .or_else(|| raw.get("resetsAt"))
        .or_else(|| raw.get("reset_time_ms"))?;
    if let Some(milliseconds) = raw.get("reset_time_ms").and_then(Value::as_i64) {
        return reset_from_unix_milliseconds(milliseconds);
    }
    if let Some(seconds) = value.as_i64() {
        return reset_from_unix_seconds(seconds);
    }
    value.as_str().map(str::to_owned)
}

fn parse_credits(raw: Option<&Value>) -> Option<payg::Snapshot> {
    let raw = raw?.as_object()?;
    if raw.get("has_credits").and_then(Value::as_bool) == Some(false) {
        return None;
    }
    if raw.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    // WHAM credits are a native quantity, not documented USD money. Never relabel a
    // subscription/purchased credit count as a monetary balance without a denomination.
    let available = payg::finite_number(raw.get("balance")?)?;
    if available < 0.0 {
        return None;
    }
    if raw.get("currency").and_then(Value::as_str) != Some("USD") {
        return Some(payg::Snapshot {
            unpriced_credit_quantity: Some(available),
            ..payg::Snapshot::default()
        });
    }
    Some(payg::Snapshot {
        balances: vec![Balance {
            id: "codex-usd-credits".to_owned(),
            label: "Codex credits".to_owned(),
            currency: "USD".to_owned(),
            available,
            cash: None,
            granted: None,
            credit_limit: None,
            outstanding: None,
        }],
        ..payg::Snapshot::default()
    })
}

fn window_label(seconds: u64) -> String {
    if seconds % 604_800 == 0 {
        let weeks = seconds / 604_800;
        return if weeks == 1 {
            "weekly".to_owned()
        } else {
            format!("{weeks} weeks")
        };
    }
    if seconds % 3600 == 0 {
        return format!("{}h", seconds / 3600);
    }
    format!("{seconds}s")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_dynamic_windows_and_separates_purchased_credits() {
        let parsed = parse(&json!({
            "plan_type":"plus",
            "rate_limit":{
                "primary_window":{"used_percent":12,"limit_window_seconds":18000,"reset_at":1745180000},
                "secondary_window":{"used_percent":24,"limit_window_seconds":604800,"reset_at":1745780000}
            },
            "code_review_rate_limit":{
                "primary_window":{"used_percent":3,"limit_window_seconds":604800,"reset_at":1745780000}
            },
            "credits":{"has_credits":true,"unlimited":false,"balance":5.39}
        }))
        .unwrap();
        let subscription = parsed.subscription.unwrap();
        assert_eq!(subscription.plan.as_deref(), Some("plus"));
        assert_eq!(subscription.windows[0].label, "5h");
        assert_eq!(subscription.windows[1].label, "weekly");
        assert_eq!(subscription.windows[2].id, "code-review");
        let payg = parsed.payg.unwrap();
        assert_eq!(payg.unpriced_credit_quantity, Some(5.39));
        assert!(
            payg.balances.is_empty(),
            "undocumented credit units are not USD"
        );
    }

    #[test]
    fn ordinary_allowance_recovery_requires_the_same_verified_subject() {
        let raw = json!({"account_id":"upstream-account","rate_limit":{"allowed":true}});
        let usage = crate::providers::adapter::CodexUsage {
            observed_at_millis: 80_123,
            verified: verified_allowance(&raw, Some("upstream-account")),
        };
        let observation = crate::providers::accounts::observation::Observation {
            model_revision: 0,
            models: vec![],
            usage: kanto_contracts::providers::usage::ProviderUsage {
                subscription_quota: crate::providers::quota::Status::Unavailable,
                payg: payg::Status::Unavailable,
            },
            cached_at: 100,
            account_label: None,
        };
        let sample = crate::providers::accounts::observation::remote_quota_snapshot(
            "openai",
            "local-account",
            1,
            &observation,
            Some(&usage),
        );
        assert_eq!(
            crate::providers::usage_reporting::subject_key(&sample),
            "subject:upstream-account"
        );
        assert_eq!(sample.ordinary_usage_allowed, Some(true));
        assert_eq!(sample.observed_at, 80);
        assert_eq!(sample.observed_at_millis, Some(80_123));
        assert_eq!(sample.fresh_until, 140);
        assert!(verified_allowance(&raw, Some("other-account")).is_none());
        assert!(verified_allowance(&raw, None).is_none());
        assert!(verified_allowance(
            &json!({"account_id":"upstream-account","rate_limit":{"allowed":"true"}}),
            Some("upstream-account"),
        )
        .is_none());
    }

    #[test]
    fn credit_balance_requires_explicit_monetary_denomination() {
        for raw in [
            json!({"balance": 4.0}),
            json!({"balance": "4.0", "currency":"credits"}),
        ] {
            let parsed = parse_credits(Some(&raw)).unwrap();
            assert_eq!(parsed.unpriced_credit_quantity, Some(4.0));
            assert!(parsed.balances.is_empty());
        }
        assert_eq!(
            parse_credits(Some(&json!({"balance": 4.0, "currency":"USD"})))
                .unwrap()
                .balances[0]
                .currency,
            "USD"
        );
    }

    #[tokio::test]
    async fn fresh_native_credits_reach_account_reporting_without_money() {
        let db = crate::storage::db::queries::providers::usage_reporting::tests::database().await;
        let parsed =
            parse(&json!({"credits":{"has_credits":true,"unlimited":false,"balance":5.39}}))
                .unwrap();
        let remote = crate::providers::adapter::ProviderRemoteState {
            models: vec![],
            subscription_quota: crate::providers::quota::Status::Unavailable,
            payg: payg::Status::Available(parsed.payg.unwrap()),
            account_label: None,
            updated_credential: None,
            codex_usage: None,
        };
        let observation = crate::providers::accounts::observation::Observation::from_remote(
            "openai", &remote, 100,
        )
        .unwrap();
        crate::storage::db::queries::settings_fixtures::set_account_provider(
            &db,
            "account-a",
            "openai",
        )
        .await;
        crate::storage::db::queries::settings_fixtures::set_observation(
            &db,
            "account-a",
            &serde_json::to_string(&observation).unwrap(),
        )
        .await;
        let accounts = crate::providers::usage_reporting::UsageReporting::new(db)
            .accounts("owner")
            .await
            .unwrap();
        let account = accounts
            .iter()
            .find(|account| account.account_id == "account-a")
            .unwrap();
        assert_eq!(account.unpriced_credit_quantity, Some(5.39));
        assert_eq!(
            account.cached_usage.as_ref().unwrap().usage.payg,
            payg::Status::Unavailable
        );
    }

    #[tokio::test]
    async fn confirmed_usd_credits_survive_observation_storage_and_usage_views() {
        use crate::providers::accounts::observation::{reportable_usage, Observation};
        let db = crate::storage::db::queries::providers::usage_reporting::tests::database().await;
        let parsed = parse(&json!({"credits":{"currency":"USD","balance":5.39}})).unwrap();
        let remote = crate::providers::adapter::ProviderRemoteState {
            models: vec![],
            subscription_quota: crate::providers::quota::Status::Unavailable,
            payg: payg::Status::Available(parsed.payg.unwrap()),
            account_label: None,
            updated_credential: None,
            codex_usage: None,
        };
        let observation = Observation::from_remote("openai", &remote, 100).unwrap();
        crate::storage::db::queries::settings_fixtures::set_account_provider(
            &db,
            "account-a",
            "openai",
        )
        .await;
        crate::storage::db::queries::settings_fixtures::set_observation(
            &db,
            "account-a",
            &serde_json::to_string(&observation).unwrap(),
        )
        .await;
        let (_, reloaded) = crate::providers::accounts::scoped::account_observation(
            &db,
            "owner",
            "openai",
            "account-a",
        )
        .await
        .unwrap();
        let (usage, quantity) = reportable_usage("openai", reloaded.usage);
        assert_eq!(quantity, None);
        assert_eq!(usage, observation.usage);
        let accounts = crate::providers::usage_reporting::UsageReporting::new(db)
            .accounts("owner")
            .await
            .unwrap();
        let account = accounts
            .iter()
            .find(|account| account.account_id == "account-a")
            .unwrap();
        assert_eq!(account.unpriced_credit_quantity, None);
        assert_eq!(account.cached_usage.as_ref().unwrap().usage, usage);
        let payg::Status::Available(snapshot) = usage.payg else {
            panic!("USD balance was removed")
        };
        assert_eq!(snapshot.balances[0].currency, "USD");
        assert_eq!(snapshot.balances[0].available, 5.39);
    }

    #[test]
    fn does_not_label_month_long_team_windows_as_weekly() {
        assert_eq!(window_label(2_628_000), "730h");
    }
}
