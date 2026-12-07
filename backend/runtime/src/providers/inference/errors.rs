//! Shared HTTP/SSE failure evidence. Retry hints never authorize replay.
use reqwest::header::HeaderMap;
use serde_json::Value;
use std::time::{Duration, SystemTime};

use super::ProviderHttpError;
use kanto_contracts::providers::{
    wire::{ChatStreamEvent, FinishReason},
    ProviderFailureReason,
};

pub(crate) fn failure_reason(raw: &Value, status: Option<u16>) -> ProviderFailureReason {
    let error = raw
        .get("error")
        .filter(|error| error.is_object())
        .unwrap_or(raw);
    let codes = [error.get("type"), error.get("code")];
    let has = |expected: &[&str]| {
        codes
            .iter()
            .flatten()
            .filter_map(|v| v.as_str())
            .any(|code| {
                expected
                    .iter()
                    .any(|expected| code.eq_ignore_ascii_case(expected))
            })
    };
    let numeric = [error.get("code"), error.get("status"), raw.get("status")]
        .into_iter()
        .flatten()
        .filter_map(Value::as_u64);
    let status_is = |expected: &[u16]| {
        status.is_some_and(|s| expected.contains(&s))
            || numeric
                .clone()
                .any(|s| u16::try_from(s).is_ok_and(|s| expected.contains(&s)))
    };
    if has(&[
        "insufficient_quota",
        "credit_balance_exhausted",
        "organization_spend_limit_exceeded",
        "project_spend_limit_exceeded",
        "usage_not_included",
        "billing_error",
        "GoUsageLimitError",
        "BudgetLimitError",
        "FreeUsageLimitError",
        "CreditLimitExceeded",
    ]) || status_is(&[402])
    {
        ProviderFailureReason::QuotaExceeded
    } else if has(&["authentication_error", "invalid_api_key", "invalid_token"])
        || status_is(&[401, 407])
    {
        ProviderFailureReason::Authentication
    } else if has(&[
        "rate_limit_error",
        "rate_limit_exceeded",
        "slow_down",
        "too_many_requests",
    ]) || status_is(&[429])
    {
        ProviderFailureReason::RateLimit
    } else if has(&[
        "overloaded_error",
        "server_error",
        "server_is_overloaded",
        "api_error",
    ]) || status_is(&[500, 502, 503, 504, 529])
    {
        ProviderFailureReason::Overloaded
    } else {
        ProviderFailureReason::Other
    }
}

pub(crate) fn stream_failure(
    raw: &Value,
    reason: ProviderFailureReason,
) -> (ProviderHttpError, [ChatStreamEvent; 2]) {
    let retryable = matches!(
        reason,
        ProviderFailureReason::RateLimit | ProviderFailureReason::Overloaded
    );
    let generic = match reason {
        ProviderFailureReason::QuotaExceeded => "Provider credit limit reached.",
        ProviderFailureReason::RateLimit => "Provider rate limit exceeded.",
        ProviderFailureReason::Overloaded => "Provider is temporarily overloaded.",
        ProviderFailureReason::Authentication => "Provider rejected the credential.",
        ProviderFailureReason::Other => "Provider stream request failed.",
    };
    // Keep only the normal message field here. The transport owns exact
    // credential redaction BEFORE shortening or publishing this event.
    let message = raw
        .pointer("/error/message")
        .or_else(|| raw.get("message"))
        .and_then(Value::as_str)
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(generic)
        .to_owned();
    let failure = ProviderHttpError {
        message: generic.into(),
        retryable,
        context_too_long: false,
        reason,
        status: None,
        retry_after: retry_after(&HeaderMap::new(), raw, SystemTime::now(), reason),
        authentication_rejected: false,
    };
    let events = [
        ChatStreamEvent::Error { message, retryable },
        ChatStreamEvent::Finish {
            reason: FinishReason::Error,
        },
    ];
    (failure, events)
}

fn delay(value: &str, milliseconds: bool, now: SystemTime, limit: Duration) -> Option<Duration> {
    let seconds = value
        .trim()
        .parse::<f64>()
        .ok()
        .map(|n| if milliseconds { n / 1000.0 } else { n });
    let duration = if let Some(seconds) = seconds {
        if !seconds.is_finite() || seconds < 0.0 {
            return None;
        }
        Duration::from_secs_f64(seconds.min(limit.as_secs_f64()))
    } else if !milliseconds {
        let date = chrono::DateTime::parse_from_rfc2822(value.trim()).ok()?;
        let time: SystemTime = date.with_timezone(&chrono::Utc).into();
        time.duration_since(now).unwrap_or_default().min(limit)
    } else {
        return None;
    };
    Some(duration)
}

pub(crate) fn retry_after(
    headers: &HeaderMap,
    raw: &Value,
    now: SystemTime,
    reason: ProviderFailureReason,
) -> Option<Duration> {
    // A quota reset is displayed, not slept through. Preserve the reported
    // delay instead of using the transient-retry budget.
    let limit = if reason == ProviderFailureReason::QuotaExceeded {
        Duration::from_secs(i64::MAX as u64)
    } else {
        Duration::from_secs(30)
    };
    let embedded = raw.pointer("/error/headers").or_else(|| raw.get("headers"));
    let header = |name: &str| {
        headers.get(name).and_then(|v| v.to_str().ok()).or_else(|| {
            embedded
                .and_then(Value::as_object)
                .and_then(|h| h.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)))
                .and_then(|(_, v)| v.as_str())
        })
    };
    header("retry-after-ms")
        .and_then(|v| delay(v, true, now, limit))
        .or_else(|| header("retry-after").and_then(|v| delay(v, false, now, limit)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn retry_advice_accepts_seconds_milliseconds_dates_and_bounds() {
        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        for (name, value, expected) in [
            ("retry-after", "2", Some(2000)),
            ("retry-after-ms", "250", Some(250)),
            ("retry-after", "Sun, 09 Sep 2001 01:46:42 GMT", Some(2000)),
            ("retry-after", "999999999999999999999", Some(30000)),
            ("retry-after", "-1", None),
            ("retry-after", "NaN", None),
            ("retry-after", "nonsense", None),
        ] {
            let mut headers = HeaderMap::new();
            headers.insert(
                reqwest::header::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
            assert_eq!(
                retry_after(
                    &headers,
                    &Value::Null,
                    now,
                    ProviderFailureReason::RateLimit
                )
                .map(|d| d.as_millis()),
                expected
            );
            assert_eq!(
                retry_after(
                    &HeaderMap::new(),
                    &json!({"error":{"headers":{name:value}}}),
                    now,
                    ProviderFailureReason::RateLimit,
                )
                .map(|d| d.as_millis()),
                expected
            );
        }
    }
}
