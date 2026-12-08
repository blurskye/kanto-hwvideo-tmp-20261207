//! Actual Codex backend-client HTTP reset protocol, not an app-server emulator.
//! Primary source: openai/codex backend-client/src/client/rate_limit_resets.rs and
//! backend-client/src/types.rs, inspected 2026-10-05. No consume retry/redirects.
use crate::{
    configuration::network::CapturedHttpClient,
    credentials::service::WriteProof,
    providers::{
        resets::{ResetBridge, ResetDispatchGuard, ResetProof, ResetResult},
        usage_reporting::{bounded, now, now_millis},
    },
    storage::db::Database,
};
use futures_util::StreamExt;
use kanto_contracts::providers::quota::{MeasuredWindow, ResetBenefit, SubjectSnapshot};
use reqwest::header::{HeaderMap, AUTHORIZATION};
use serde_json::Value;

const BASE: &str = "https://chatgpt.com/backend-api/wham";
const MAX_BODY: usize = 128 * 1024;

/// Only the existing Codex account adapter constructs this from its authorized
/// credential custody/rotation and no-redirect captured egress. No Debug/serde;
/// headers never enter an event, ordinary view, error or frontend DTO.
pub(crate) struct CodexResetBridge {
    database: Database,
    transport: CapturedHttpClient,
    principal: String,
    account: String,
    upstream: String,
    scope_revision: i64,
    headers: HeaderMap,
    /// Original authority for every request, the consume dispatch and the quota publication.
    proof: ResetProof,
    #[cfg(test)]
    base: Option<String>,
}
impl CodexResetBridge {
    pub(crate) async fn from_authenticated(
        database: Database,
        transport: CapturedHttpClient,
        principal: String,
        account: String,
        upstream: String,
        mut headers: HeaderMap,
        proof: ResetProof,
    ) -> anyhow::Result<Self> {
        bounded(&principal)?;
        bounded(&account)?;
        bounded(&upstream)?;
        anyhow::ensure!(
            headers.get(AUTHORIZATION).is_some_and(|h| !h.is_empty())
                && headers
                    .get("chatgpt-account-id")
                    .and_then(|h| h.to_str().ok())
                    == Some(upstream.as_str()),
            "Codex reset authentication is not bound to the selected account."
        );
        if let Some(value) = headers.get_mut(AUTHORIZATION) {
            value.set_sensitive(true);
        }
        let (scope_revision, _) = crate::providers::accounts::observation::account_observation(
            &database, &principal, "openai", &account,
        )
        .await?;
        Ok(Self {
            database,
            transport,
            principal,
            account,
            upstream,
            scope_revision,
            headers,
            proof,
            #[cfg(test)]
            base: None,
        })
    }
    fn endpoint(&self, path: &str) -> String {
        #[cfg(test)]
        if let Some(base) = &self.base {
            return format!("{base}/{path}");
        }
        format!("{BASE}/{path}")
    }
    async fn current(&self) -> anyhow::Result<()> {
        let (revision, _) = crate::providers::accounts::observation::account_observation(
            &self.database,
            &self.principal,
            "openai",
            &self.account,
        )
        .await?;
        anyhow::ensure!(
            revision == self.scope_revision,
            "Codex account capture changed; no reset dispatch."
        );
        Ok(())
    }
    async fn read(&self, path: &str) -> anyhow::Result<Value> {
        self.current().await?;
        let request = self
            .transport
            .get(self.endpoint(path))
            .headers(self.headers.clone())
            .guarded(std::sync::Arc::new(self.proof.clone()));
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            let response = request
                .send()
                .await
                .map_err(|_| anyhow::anyhow!("Codex reset metadata response unavailable."))?;
            bounded_json(response).await
        })
        .await
        .map_err(|_| anyhow::anyhow!("Codex reset metadata timed out."))?
    }
    /// Metadata only; never spends a reset. The account owner passes the real
    /// successful CAS revision and publishes this sample AFTER its ordinary
    /// observation commit. A failed details read preserves unknown benefits.
    pub(crate) async fn refresh_quota(
        &self,
        publication_revision: u64,
    ) -> anyhow::Result<SubjectSnapshot> {
        let raw = self.read("usage").await?;
        let observed_at_millis = now_millis();
        let details = self.read("rate-limit-reset-credits").await.ok();
        normalize_usage(
            &raw,
            details.as_ref(),
            &self.account,
            &self.upstream,
            publication_revision,
            observed_at_millis,
        )
    }
    /// Publish a NEW successful account observation and its quota sample in the
    /// same CAS writer. Preserve models, monetary provenance and unrelated
    /// account state. Consumption alone never releases waiting work.
    pub(crate) async fn refresh_and_publish(&self) -> anyhow::Result<SubjectSnapshot> {
        let (revision, _) = crate::providers::accounts::observation::account_observation(
            &self.database,
            &self.principal,
            "openai",
            &self.account,
        )
        .await?;
        anyhow::ensure!(
            revision == self.scope_revision,
            "Codex account changed before metadata refresh."
        );
        let next = u64::try_from(
            revision
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("Account revision exhausted."))?,
        )?;
        let snapshot = self.refresh_quota(next).await?;
        self.current().await?;
        self.proof.verify().await?;
        // Do not reconstruct/rewrite the cached model catalog or old usage
        // payload. Its timestamp stays old; the dedicated quota fact is fresh.
        // The same writer that publishes the quota checks the original authority.
        let mut tx = self.database.write_transaction().await?;
        self.proof.verify_in_transaction(&mut tx).await?;
        anyhow::ensure!(
            crate::storage::db::queries::providers::usage_reporting::publish_reset_quota(
                &mut tx,
                &self.principal,
                &self.account,
                revision,
                &snapshot
            )
            .await?,
            "Codex account changed before quota publication."
        );
        tx.commit().await?;
        // Publish verified recovery to routing before another chat's admission
        // can reject the old exhaustion fact. Both manual flows use this owner.
        crate::providers::pools::synchronize_usage_quota(
            &self.database,
            &self.principal,
            "openai",
            &self.account,
            now(),
        )
        .await?;
        Ok(snapshot)
    }
}
impl ResetBridge for CodexResetBridge {
    fn supports(&self, provider: &str, account: &str) -> bool {
        provider == "openai" && account == self.account
    }
    async fn consume<'effect>(
        &'effect self,
        provider: &'effect str,
        account: &'effect str,
        operation: &'effect str,
        benefit: &'effect str,
        before_effect: ResetDispatchGuard<'effect>,
    ) -> anyhow::Result<ResetResult> {
        anyhow::ensure!(
            self.supports(provider, account),
            "Codex reset account binding unavailable."
        );
        bounded(operation)?;
        bounded(benefit)?;
        let request = self
            .transport
            .post(self.endpoint("rate-limit-reset-credits/consume"))
            .headers(self.headers.clone())
            .json(&serde_json::json!({"redeem_request_id": operation, "credit_id": benefit}))
            .guarded(std::sync::Arc::new(self.proof.clone()));
        // The writer records the effect once. The original proof is checked
        // again after the final transport wait, just before physical execute.
        // A refusal there is positively unsent even though effect_at committed.
        let permitted = std::sync::atomic::AtomicBool::new(false);
        let result = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            self.current().await?;
            let response = request
                .send_with_final_guard(
                    || async {
                        self.current().await?;
                        before_effect().await?;
                        Ok(())
                    },
                    || async {
                        self.current().await?;
                        self.proof.verify().await?;
                        permitted.store(true, std::sync::atomic::Ordering::SeqCst);
                        Ok(())
                    },
                )
                .await
                .map_err(|_| anyhow::anyhow!("Codex reset outcome unconfirmed."))?;
            bounded_json(response).await
        })
        .await;
        Ok(match result {
            Ok(Ok(raw)) => normalize_http_consume(&raw),
            _ if !permitted.load(std::sync::atomic::Ordering::SeqCst) => ResetResult::NotConsumed,
            _ => ResetResult::Unknown,
        })
    }
    async fn reconcile(
        &self,
        provider: &str,
        account: &str,
        operation: &str,
    ) -> anyhow::Result<ResetResult> {
        anyhow::ensure!(
            self.supports(provider, account),
            "Codex reset account binding unavailable."
        );
        bounded(operation)?;
        let benefit =
            crate::storage::db::queries::providers::reset_operations::benefit_for_operation(
                &self.database,
                &self.principal,
                operation,
            )
            .await?
            .ok_or_else(|| anyhow::anyhow!("Reset operation binding missing."))?;
        let raw = self.read("rate-limit-reset-credits").await?;
        // The current public GET lists status but not the redeem_request_id.
        // Redeemed by somebody else is not proof of THIS operation. No POST is
        // sent even though the upstream consume supports idempotency keys.
        let _status = raw
            .get("credits")
            .and_then(Value::as_array)
            .and_then(|rows| {
                rows.iter()
                    .find(|row| row.get("id").and_then(Value::as_str) == Some(benefit.as_str()))
            });
        Ok(ResetResult::Unknown)
    }
}
async fn bounded_json(response: reqwest::Response) -> anyhow::Result<Value> {
    anyhow::ensure!(
        response.status().is_success(),
        "Codex reset response was not confirmed."
    );
    anyhow::ensure!(
        response
            .content_length()
            .is_none_or(|n| n <= MAX_BODY as u64),
        "Codex reset response exceeds bound."
    );
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| anyhow::anyhow!("Codex reset response interrupted."))?;
        anyhow::ensure!(
            bytes.len().saturating_add(chunk.len()) <= MAX_BODY,
            "Codex reset response exceeds bound."
        );
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes)
        .map_err(|_| anyhow::anyhow!("Codex reset response shape unavailable."))
}
fn normalize_http_consume(raw: &Value) -> ResetResult {
    match raw.get("code").and_then(Value::as_str) {
        Some("reset" | "already_redeemed") => ResetResult::Consumed,
        Some("nothing_to_reset" | "no_credit") => ResetResult::NotConsumed,
        _ => ResetResult::Unknown,
    }
}
fn timestamp(raw: Option<&Value>) -> anyhow::Result<Option<i64>> {
    match raw {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => chrono::DateTime::parse_from_rfc3339(value)
            .map(|v| Some(v.timestamp()))
            .map_err(|_| anyhow::anyhow!("Invalid Codex reset expiry.")),
        _ => anyhow::bail!("Invalid Codex reset expiry shape."),
    }
}
fn count(raw: Option<&Value>) -> anyhow::Result<Option<u64>> {
    match raw {
        None | Some(Value::Null) => Ok(None),
        Some(value) => Ok(Some(
            value
                .as_u64()
                .filter(|n| *n <= 1_000_000)
                .ok_or_else(|| anyhow::anyhow!("Invalid Codex reset count."))?,
        )),
    }
}
fn normalize_usage(
    raw: &Value,
    details: Option<&Value>,
    account: &str,
    upstream: &str,
    revision: u64,
    observed_at_millis: i64,
) -> anyhow::Result<SubjectSnapshot> {
    // Missing account proof is unknown, never a guessed subject or recovered allowance.
    let verified = raw.get("account_id").and_then(Value::as_str);
    anyhow::ensure!(
        verified.is_none_or(|id| id == upstream),
        "Codex usage account binding mismatch."
    );
    let windows = crate::providers::adapters::openai::codex_signin::quota::windows(raw)
        .into_iter()
        .map(|window| {
            let ordinary = matches!(window.id.as_str(), "primary" | "secondary");
            MeasuredWindow {
                semantics: format!(
                    "openai:{}:{}",
                    if ordinary { "ordinary" } else { "code_review" },
                    window.id
                ),
                operation: Some(
                    if ordinary {
                        "conversation"
                    } else {
                        "code_review"
                    }
                    .into(),
                ),
                window,
                unit: "provider_allowance_percent".into(),
                model_ids: vec![],
            }
        })
        .collect::<Vec<_>>();
    // Display all supported windows, but only ordinary allowances are resettable.
    let mut benefits = None;
    let mut available = count(raw.pointer("/rate_limit_reset_credits/available_count"))?;
    if let Some(details) = details {
        available = count(details.get("available_count"))?;
        let rows = details
            .get("credits")
            .and_then(Value::as_array)
            .ok_or_else(|| anyhow::anyhow!("Codex reset details unavailable."))?;
        anyhow::ensure!(rows.len() <= 100, "Codex reset benefit bound exceeded.");
        let effects = windows
            .iter()
            .filter(|w| matches!(w.window.id.as_str(), "primary" | "secondary"))
            .map(|w| w.window.id.clone())
            .collect::<Vec<_>>();
        let mut parsed = vec![];
        for row in rows {
            let id = row
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| anyhow::anyhow!("Codex reset benefit identity missing."))?;
            bounded(id)?;
            parsed.push(ResetBenefit {
                id: id.into(),
                expires_at: timestamp(row.get("expires_at"))?,
                affected_windows: effects.clone(),
                available: verified.is_some()
                    && !effects.is_empty()
                    && row.get("reset_type").and_then(Value::as_str) == Some("codex_rate_limits")
                    && row.get("status").and_then(Value::as_str) == Some("available"),
            });
        }
        benefits = Some(parsed);
    }
    let observed_at = observed_at_millis.div_euclid(1000);
    let snapshot = SubjectSnapshot {
        provider_id: "openai".into(),
        account_id: account.into(),
        verified_subject: verified.map(str::to_owned),
        revision,
        observed_at,
        observed_at_millis: Some(observed_at_millis),
        fresh_until: observed_at.saturating_add(60),
        source: "Codex backend-client wham usage/reset-credit details".into(),
        ordinary_usage_allowed: verified
            .and_then(|_| raw.pointer("/rate_limit/allowed").and_then(Value::as_bool)),
        windows,
        benefits,
        available_reset_count: available,
    };
    crate::providers::usage_reporting::validate_quota(&snapshot)?;
    Ok(snapshot)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn http_wire_is_snake_case_and_unknown_is_not_success() {
        assert_eq!(
            normalize_http_consume(&serde_json::json!({"code":"already_redeemed"})),
            ResetResult::Consumed
        );
        for raw in [
            serde_json::json!({"outcome":"alreadyRedeemed"}),
            serde_json::json!({"code":"next_version"}),
            serde_json::json!({}),
        ] {
            assert_eq!(normalize_http_consume(&raw), ResetResult::Unknown);
        }
    }
    #[test]
    fn allowance_binding_expiry_effects_and_missing_are_factual() {
        let usage = serde_json::json!({"account_id":"upstream", "rate_limit":{"allowed":false,
            "primary_window":{"used_percent":100,"limit_window_seconds":18000,"reset_at":1800000000},
            "secondary_window":{"used_percent":100,"limit_window_seconds":604800}},
            "code_review_rate_limit":{"primary_window":{"used_percent":12,"limit_window_seconds":604800}},
            "rate_limit_reset_credits":{"available_count":2}});
        let details = serde_json::json!({"available_count":2,"credits":[{"id":"credit", "reset_type":"codex_rate_limits", "status":"available", "expires_at":"2026-07-17T00:00:00Z"}]});
        let row = normalize_usage(&usage, Some(&details), "local", "upstream", 7, 100_123).unwrap();
        assert_eq!(row.ordinary_usage_allowed, Some(false));
        assert_eq!(row.observed_at, 100);
        assert_eq!(row.observed_at_millis, Some(100_123));
        assert_eq!(row.fresh_until, 160);
        let discovered = crate::providers::adapters::openai::codex_signin::quota::parse(&usage)
            .unwrap()
            .subscription
            .unwrap();
        assert_eq!(
            row.windows
                .iter()
                .map(|w| w.window.clone())
                .collect::<Vec<_>>(),
            discovered.windows
        );
        assert_eq!(row.windows.len(), 3);
        assert_eq!(row.windows[0].window.label, "5h");
        assert_eq!(
            row.benefits.as_ref().unwrap()[0].affected_windows,
            ["primary", "secondary"]
        );
        assert!(row.benefits.as_ref().unwrap()[0].expires_at.is_some());
        assert!(normalize_usage(&usage, Some(&details), "local", "other", 7, 100_123).is_err());
        let mut no_binding = usage.clone();
        no_binding.as_object_mut().unwrap().remove("account_id");
        let unknown =
            normalize_usage(&no_binding, Some(&details), "local", "upstream", 7, 100_123).unwrap();
        assert!(unknown.ordinary_usage_allowed.is_none());
        assert!(unknown.verified_subject.is_none());
        assert!(!unknown.benefits.unwrap()[0].available);
        let unknown = normalize_usage(
            &serde_json::json!({}),
            None,
            "local",
            "upstream",
            7,
            100_123,
        )
        .unwrap();
        assert!(unknown.available_reset_count.is_none());
        assert!(unknown.benefits.is_none());
    }
}
