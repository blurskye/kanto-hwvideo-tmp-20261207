//! Durable observed Kanto traffic. Uses existing admission/provider settlement owners, never
//! performs inference, metadata refresh or a second execution loop.
use crate::storage::db::{queries::providers::usage_reporting as queries, Database, Transaction};
use kanto_contracts::providers::{quota::SubjectSnapshot, usage::reporting::*};
use std::collections::BTreeMap;

pub mod aggregation;
#[cfg(test)]
mod tests;

#[derive(Debug)]
pub struct InvalidQuery;

impl std::fmt::Display for InvalidQuery {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Use a valid bounded range (up to 90 days / 744 buckets) and filters.")
    }
}

impl std::error::Error for InvalidQuery {}

/// Backend-only observation: principal is frozen by runtime admission, not public request JSON.
pub struct AttemptObservation {
    pub principal_id: String,
    pub attempt: AttemptView,
}
#[derive(Clone)]
pub struct UsageReporting {
    database: Database,
}
impl UsageReporting {
    pub fn new(database: Database) -> Self {
        Self { database }
    }
    pub async fn record_attempt(&self, observation: &AttemptObservation) -> anyhow::Result<()> {
        let mut tx = self.database.write_transaction().await?;
        Self::record_attempt_in(&mut tx, observation).await?;
        tx.commit().await
    }
    /// Logical routing custody and Pending reporting commit in one writer, so
    /// restart cannot strand an unreported reservation or a phantom request.
    pub(crate) async fn record_attempt_in(
        tx: &mut Transaction<'_>,
        observation: &AttemptObservation,
    ) -> anyhow::Result<()> {
        validate_attempt(&observation.attempt)?;
        anyhow::ensure!(
            observation.attempt.revision == 0 && observation.attempt.outcome == Outcome::Pending,
            "Usage admission must precede dispatch"
        );
        anyhow::ensure!(
            observation.attempt.tokens == Tokens::default() && observation.attempt.costs.is_empty(),
            "Admission has no measured usage"
        );
        if !queries::insert_attempt_in(tx, &observation.principal_id, &observation.attempt).await? {
            let existing = queries::attempt_in(
                tx,
                &observation.principal_id,
                &observation.attempt.attempt_id,
            )
            .await?;
            anyhow::ensure!(
                existing.as_ref() == Some(&observation.attempt),
                "Usage operation identity is unavailable or already changed"
            );
        }
        Ok(())
    }
    pub async fn settle_attempt(
        &self,
        observation: &AttemptObservation,
        expected_revision: u64,
    ) -> anyhow::Result<()> {
        let mut tx = self.database.write_transaction().await?;
        Self::settle_attempt_in(&mut tx, observation, expected_revision).await?;
        tx.commit().await
    }
    /// Existing provider pump shares this transaction with its route custody
    /// settlement. Neither side can publish half a terminal usage fact.
    pub(crate) async fn settle_attempt_in(
        tx: &mut Transaction<'_>,
        observation: &AttemptObservation,
        expected_revision: u64,
    ) -> anyhow::Result<()> {
        let row = &observation.attempt;
        validate_attempt(row)?;
        anyhow::ensure!(
            expected_revision < i64::MAX as u64 && row.revision == expected_revision + 1,
            "Invalid usage revision"
        );
        let existing = queries::attempt_in(tx, &observation.principal_id, &row.attempt_id)
            .await?
            .ok_or_else(|| anyhow::anyhow!("Usage attempt was not admitted"))?;
        if existing == *row {
            return Ok(());
        }
        let mut original_route = existing.route.clone();
        original_route.observed_tier = row.route.observed_tier.clone();
        anyhow::ensure!(
            existing.logical_id == row.logical_id
                && existing.logical_started_at == row.logical_started_at
                && existing.started_at == row.started_at
                && existing.run_id == row.run_id
                && existing.project_id == row.project_id
                && existing.agent_id == row.agent_id
                && existing.operation == row.operation
                && existing.origin == row.origin
                && original_route == row.route
                && existing.failover_reason == row.failover_reason
                && row.observed_at >= existing.observed_at,
            "Usage correction cannot rewrite provenance"
        );
        // A cancelled attempt stays cancelled even when usage arrives later. Unknown may be reconciled.
        anyhow::ensure!(
            existing.outcome == Outcome::Pending
                || existing.outcome == Outcome::Unknown
                || existing.outcome == row.outcome,
            "Usage correction cannot rewrite settled outcome"
        );
        anyhow::ensure!(
            queries::revise_attempt_in(tx, &observation.principal_id, row, expected_revision)
                .await?,
            "Usage revision changed"
        );
        if let Some(total) = row.tokens.total {
            // An actual adapter total is a correction to ONE commitment, not
            // another charge. Unknown/partial custody stays active; measured
            // usage alone cannot establish completion or authorize replay.
            crate::storage::db::queries::providers::pools::reconcile_reported_tokens_in(
                tx,
                &observation.principal_id,
                &row.attempt_id,
                total,
            )
            .await?;
        }
        Ok(())
    }
    pub async fn requests(
        &self,
        principal: &str,
        query: UsageQuery,
    ) -> anyhow::Result<RequestPage> {
        authorize(&self.database, principal).await?;
        validate_query(&query).map_err(|_| InvalidQuery)?;
        let page = queries::requests(&self.database, principal, &query).await?;
        authorize(&self.database, principal).await?;
        Ok(page)
    }
    pub async fn report(&self, principal: &str, query: UsageQuery) -> anyhow::Result<UsageReport> {
        authorize(&self.database, principal).await?;
        validate_query(&query).map_err(|_| InvalidQuery)?;
        let (rows, truncated) = queries::report_rows(&self.database, principal, &query).await?;
        let collection_started_at = queries::collection_start(&self.database, principal).await?;
        authorize(&self.database, principal).await?;
        let report = aggregation::report(query, &rows, now(), collection_started_at, truncated);
        anyhow::ensure!(
            serde_json::to_vec(&report)?.len() <= 3 * 1024 * 1024,
            "Report exceeds transport bound; narrow filters or granularity"
        );
        Ok(report)
    }
    pub async fn daily_provider_costs(
        caller: &crate::identity::caller::AuthenticatedCaller,
        range: DailyProviderCostQuery,
    ) -> anyhow::Result<DailyProviderCosts> {
        let query = UsageQuery {
            from: range.from,
            until: range.until,
            granularity: Granularity::Day,
            utc_offset_minutes: range.utc_offset_minutes,
            provider_id: None,
            account_id: None,
            pool_id: None,
            alias_id: None,
            model_id: None,
            project_id: None,
            agent_id: None,
            operation: None,
            origin: None,
            outcome: None,
            search: String::new(),
            cursor: None,
            page_size: 1,
        };
        validate_query(&query).map_err(|_| InvalidQuery)?;
        caller.verify().await?;
        let database = &caller.resources().store.database;
        let principal = caller.principal().user_id();
        let (rows, truncated) = queries::report_rows(database, principal, &query).await?;
        let collection_started_at = queries::collection_start(database, principal).await?;
        caller.verify().await?;
        Ok(aggregation::daily_provider_costs(
            range,
            &rows,
            now(),
            collection_started_at,
            truncated,
        ))
    }

    /// Parent calls AFTER revision-CAS publication of a successful authenticated observation.
    /// Freshness and ordinary permission are adapter facts; never infer permission from time.
    pub async fn record_quota(&self, principal: &str, row: &SubjectSnapshot) -> anyhow::Result<()> {
        authorize(&self.database, principal).await?;
        validate_quota(row)?;
        let key = subject_key(row);
        anyhow::ensure!(
            queries::publish_quota(&self.database, principal, &key, row).await?,
            "Quota publication revision changed"
        );
        Ok(())
    }
    pub(crate) async fn record_quota_in(
        tx: &mut crate::storage::db::Transaction<'_>,
        principal: &str,
        row: &SubjectSnapshot,
    ) -> anyhow::Result<()> {
        validate_quota(row)?;
        anyhow::ensure!(
            queries::publish_quota_in(tx, principal, &subject_key(row), row).await?,
            "Quota publication is stale."
        );
        Ok(())
    }

    pub(crate) async fn record_passive_quota(
        &self,
        principal: &str,
        row: &SubjectSnapshot,
    ) -> anyhow::Result<()> {
        authorize(&self.database, principal).await?;
        validate_quota(row)?;
        anyhow::ensure!(
            !has_reset_facts(row),
            "Passive quota cannot carry reset or permission facts"
        );
        anyhow::ensure!(
            queries::publish_passive_quota(&self.database, principal, row).await?,
            "Quota publication revision changed"
        );
        Ok(())
    }
    pub async fn quota(
        &self,
        principal: &str,
        account: &str,
    ) -> anyhow::Result<Option<SubjectSnapshot>> {
        authorize(&self.database, principal).await?;
        let result = queries::quota(&self.database, principal, account).await?;
        authorize(&self.database, principal).await?;
        Ok(result)
    }
    pub async fn accounts(&self, principal: &str) -> anyhow::Result<Vec<AccountUsage>> {
        authorize(&self.database, principal).await?;
        let rows = queries::accounts(&self.database, principal).await?;
        let mut reset_history =
            crate::storage::db::queries::providers::reset_operations::used_per_account(
                &self.database,
                principal,
            )
            .await?;
        let mut latest_resets: BTreeMap<String, ResetOperation> =
            crate::storage::db::queries::providers::reset_operations::latest_per_account(
                &self.database,
                principal,
            )
            .await?
            .into_iter()
            .map(|operation| (operation.account_id.clone(), operation))
            .collect();
        anyhow::ensure!(
            rows.len() <= 500,
            "Account monitoring bound exceeded; narrow provider scope"
        );
        #[derive(serde::Deserialize)]
        struct CachedUsage {
            usage: kanto_contracts::providers::usage::ProviderUsage,
            cached_at: i64,
        }

        let mut result = vec![];
        for (
            account_id,
            provider_id,
            method,
            label,
            enabled,
            payload,
            quota_payload,
            passive,
            revision,
        ) in rows
        {
            let observation = payload
                .map(|p| -> anyhow::Result<CachedUsage> {
                    anyhow::ensure!(
                        p.len() <= crate::providers::accounts::observation::MAX_OBSERVATION_BYTES,
                        "Invalid account observation size"
                    );
                    Ok(serde_json::from_str(&p)?)
                })
                .transpose()?;
            let mut quota = quota_payload.map(decode_quota).transpose()?;
            if let (Some(revision), Some(observation)) = (revision, &observation) {
                if quota.as_ref().is_none_or(|sample| {
                    sample.observed_at < observation.cached_at && !has_reset_facts(sample)
                }) {
                    let projected = crate::providers::accounts::observation::quota_usage_snapshot(
                        &provider_id,
                        &account_id,
                        u64::try_from(revision)?,
                        &observation.usage,
                        observation.cached_at,
                    );
                    if !projected.windows.is_empty() {
                        quota = Some(projected);
                    }
                }
            }
            let mut passive_quota = passive.map(decode_quota).transpose()?.filter(|sample| {
                !sample.windows.is_empty()
                    && sample.observed_at < sample.fresh_until
                    && quota.as_ref().is_none_or(|q| newer_quota(sample, q))
            });
            if quota.as_ref().is_none_or(|q| !has_reset_facts(q)) {
                quota = passive_quota.take().or(quota);
            }
            let mut cached_usage =
                observation.map(|o| kanto_contracts::providers::usage::ProviderUsageView {
                    provider_id: provider_id.clone(),
                    account_id: account_id.clone(),
                    usage: o.usage,
                    cached_at: o.cached_at,
                });
            let unpriced_credit_quantity = cached_usage.as_mut().and_then(|view| {
                let (usage, quantity) = crate::providers::accounts::observation::reportable_usage(
                    &provider_id,
                    view.usage.clone(),
                );
                view.usage = usage;
                quantity
            });
            let plan = cached_usage
                .as_ref()
                .and_then(|u| match &u.usage.subscription_quota {
                    kanto_contracts::providers::quota::Status::Available(s) => s.plan.clone(),
                    _ => None,
                });
            let latest_reset = latest_resets.remove(&account_id);
            result.push(AccountUsage {
                reset_support: crate::providers::resets::support(&provider_id, &method),
                latest_reset,
                reset_history: reset_history.remove(&account_id).unwrap_or_default(),
                account_id,
                provider_id,
                label,
                enabled,
                plan,
                quota,
                passive_quota,
                cached_usage,
                unpriced_credit_quantity,
            });
        }
        authorize(&self.database, principal).await?;
        anyhow::ensure!(
            serde_json::to_vec(&result)?.len() <= 3 * 1024 * 1024,
            "Account monitoring exceeds transport bound; narrow account scope"
        );
        Ok(result)
    }
}

pub(crate) async fn authorize(database: &Database, principal: &str) -> anyhow::Result<()> {
    crate::providers::accounts::observation::provider_principal(database, principal).await
}
fn validate_query(q: &UsageQuery) -> anyhow::Result<()> {
    anyhow::ensure!(
        q.from >= 0
            && q.until > q.from
            && q.until <= 253_402_300_799
            && q.until - q.from <= 90 * 86400,
        "Usage range must be within 90 days"
    );
    let offset = i64::from(q.utc_offset_minutes) * 60;
    anyhow::ensure!(
        (q.until - 1 + offset).div_euclid(q.granularity.seconds())
            - (q.from + offset).div_euclid(q.granularity.seconds())
            + 1
            <= 744,
        "Too many report buckets"
    );
    anyhow::ensure!(
        (-840..=840).contains(&q.utc_offset_minutes)
            && (1..=100).contains(&q.page_size)
            && q.search.len() <= 256,
        "Invalid reporting bounds"
    );
    for id in [
        &q.provider_id,
        &q.account_id,
        &q.pool_id,
        &q.alias_id,
        &q.model_id,
        &q.project_id,
        &q.agent_id,
        &q.operation,
    ]
    .into_iter()
    .flatten()
    {
        bounded(id)?;
    }
    if let Some(c) = &q.cursor {
        bounded(&c.logical_id)?;
        anyhow::ensure!(
            c.started_at >= q.from && c.started_at < q.until,
            "Invalid page cursor"
        );
    }
    Ok(())
}
pub(crate) fn bounded(value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(
        !value.is_empty() && value.len() <= 256 && !value.chars().any(char::is_control),
        "Invalid usage identifier"
    );
    Ok(())
}
pub(crate) const MAX_USAGE_TOKENS: u64 = 1_000_000_000_000;

pub(crate) fn bounded_token_count(value: u64) -> Option<u64> {
    (value <= MAX_USAGE_TOKENS).then_some(value)
}

/// An omitted counter leaves the last measurement alone; a supplied invalid one clears it.
pub(crate) fn observe_token_count(current: &mut Option<u64>, update: Option<u64>) {
    if let Some(value) = update {
        *current = bounded_token_count(value);
    }
}

/// Unavailable or out-of-range provider measurements are not billed as zero.
pub(crate) fn valid_token_count(value: &u64) -> bool {
    bounded_token_count(*value).is_some()
}

pub(crate) fn validate_attempt(row: &AttemptView) -> anyhow::Result<()> {
    for id in [
        &row.logical_id,
        &row.attempt_id,
        &row.route.provider_id,
        &row.route.account_id,
        &row.route.model_id,
        &row.route.protocol,
        &row.operation,
    ] {
        bounded(id)?;
    }
    anyhow::ensure!(
        !row.route.account_label.is_empty() && row.route.account_label.len() <= 4096,
        "Invalid usage label size"
    );
    anyhow::ensure!(
        row.revision <= i64::MAX as u64
            && row.logical_started_at >= 0
            && row.started_at >= row.logical_started_at
            && row.observed_at >= row.started_at
            && row.observed_at <= 253_402_300_799,
        "Invalid usage measurement time"
    );
    if let Some(code) = &row.failover_reason {
        anyhow::ensure!(
            code.len() <= 64
                && code
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b == b'_' || b.is_ascii_digit()),
            "Failover reason must be a safe classification code"
        );
    }
    for value in [
        row.tokens.input,
        row.tokens.output,
        row.tokens.cached_input,
        row.tokens.cache_write,
        row.tokens.reasoning,
        row.tokens.total,
    ]
    .into_iter()
    .flatten()
    {
        anyhow::ensure!(
            valid_token_count(&value),
            "Usage token measurement exceeds bounds"
        );
    }
    for id in [
        &row.run_id,
        &row.project_id,
        &row.agent_id,
        &row.route.pool_id,
        &row.route.alias_id,
        &row.route.requested_tier,
        &row.route.observed_tier,
    ]
    .into_iter()
    .flatten()
    {
        bounded(id)?;
    }
    anyhow::ensure!(row.tokens.source.len() <= 256, "Invalid token provenance");
    if row.tokens.input.is_some() || row.tokens.output.is_some() || row.tokens.total.is_some() {
        bounded(&row.tokens.source)?;
    }
    anyhow::ensure!(
        row.costs.len() <= 3 && serde_json::to_vec(row)?.len() <= 32768,
        "Usage record exceeds bounds"
    );
    let mut costs = std::collections::BTreeSet::new();
    for c in &row.costs {
        anyhow::ensure!(
            c.millionths <= 1_000_000_000_000
                && c.currency.len() == 3
                && c.currency.bytes().all(|b| b.is_ascii_uppercase())
                && costs.insert((c.currency.clone(), c.basis)),
            "Invalid or duplicate cost denomination"
        );
        bounded(&c.source)?;
        if c.basis != CostBasis::ProviderBilled {
            anyhow::ensure!(
                c.price_version.is_some() && c.priced_at.is_some(),
                "Estimated costs need dated price provenance"
            );
        }
    }
    Ok(())
}
fn decode_quota(payload: String) -> anyhow::Result<SubjectSnapshot> {
    anyhow::ensure!(payload.len() <= 128 * 1024, "Invalid quota record size");
    let quota = serde_json::from_str(&payload)?;
    validate_quota(&quota)?;
    Ok(quota)
}

fn has_reset_facts(row: &SubjectSnapshot) -> bool {
    row.verified_subject.is_some()
        || row.ordinary_usage_allowed.is_some()
        || row.benefits.is_some()
        || row.available_reset_count.is_some()
}

fn newer_quota(sample: &SubjectSnapshot, current: &SubjectSnapshot) -> bool {
    sample.observed_at > current.observed_at
        || (sample.observed_at == current.observed_at
            && current.fresh_until == current.observed_at
            && sample.fresh_until > sample.observed_at)
}

fn fresh_at(row: &SubjectSnapshot, now: i64) -> bool {
    row.observed_at <= now && now < row.fresh_until
}

pub(crate) fn validate_quota(row: &SubjectSnapshot) -> anyhow::Result<()> {
    bounded(&row.account_id)?;
    bounded(&row.provider_id)?;
    bounded(&row.source)?;
    if let Some(subject) = &row.verified_subject {
        bounded(subject)?;
    }
    anyhow::ensure!(
        row.revision <= i64::MAX as u64
            && row.observed_at >= 0
            && row
                .observed_at_millis
                .is_none_or(|ms| ms.div_euclid(1000) == row.observed_at)
            && row.fresh_until >= row.observed_at
            && row.fresh_until - row.observed_at <= 3600
            && row.windows.len() <= 64
            && row.benefits.as_ref().is_none_or(|v| v.len() <= 100),
        "Invalid quota bounds"
    );
    anyhow::ensure!(
        row.fresh_until <= 253_402_300_799
            && row.available_reset_count.is_none_or(|v| v <= 1_000_000)
            && serde_json::to_vec(row)?.len() <= 128 * 1024,
        "Quota envelope exceeds bounds"
    );
    let mut benefit_ids = std::collections::BTreeSet::new();
    if let Some(benefits) = &row.benefits {
        for b in benefits {
            bounded(&b.id)?;
            anyhow::ensure!(
                benefit_ids.insert(&b.id)
                    && b.affected_windows.len() <= 64
                    && b.expires_at
                        .is_none_or(|v| (0..=253_402_300_799).contains(&v)),
                "Invalid reset benefit"
            );
            for id in &b.affected_windows {
                bounded(id)?;
            }
        }
    }
    let mut ids = std::collections::BTreeSet::new();
    for m in &row.windows {
        bounded(&m.window.id)?;
        bounded(&m.unit)?;
        bounded(&m.semantics)?;
        anyhow::ensure!(ids.insert(&m.window.id), "Duplicate quota window");
        for value in [
            m.window.used,
            m.window.limit,
            m.window.remaining,
            m.window.used_percent,
        ]
        .into_iter()
        .flatten()
        {
            anyhow::ensure!(value.is_finite() && value >= 0.0, "Invalid quota measure");
        }
    }
    Ok(())
}
pub(crate) fn subject_key(row: &SubjectSnapshot) -> String {
    match &row.verified_subject {
        Some(s) => format!("subject:{s}"),
        None => format!("account:{}", row.account_id),
    }
}
pub(crate) fn now() -> i64 {
    time::OffsetDateTime::now_utc().unix_timestamp()
}

pub(crate) fn now_millis() -> i64 {
    let time = time::OffsetDateTime::now_utc();
    time.unix_timestamp() * 1000 + i64::from(time.millisecond())
}

/// Router consumes a scoped, current fact. Expired/unknown observations do not become capacity.
#[derive(Debug, Clone, PartialEq)]
pub struct QuotaDecision {
    pub subject_key: String,
    pub revision: u64,
    /// Confirmed exhaustion and its own observation time, not the window time.
    pub confirmed_exhausted: Option<(bool, f64)>,
    pub has_allowance_observation: bool,
    pub observed_at: i64,
    pub observed_at_millis: Option<i64>,
    pub fresh_until: i64,
    pub fresh: bool,
    pub comparison_group: Option<String>,
    pub remaining_ppm: Option<u32>,
    pub next_reset_at: Option<i64>,
    pub recovery_at: Option<i64>,
    pub(crate) recovery_at_after_rejection: Option<i64>,
}

struct QuotaRanking {
    group: String,
    remaining: u32,
    next_reset: Option<i64>,
    recovery_at: Option<i64>,
    recovery_at_after_rejection: Option<i64>,
}

fn ordinary_window_id(provider: &str, id: &str) -> bool {
    match provider {
        "openai" => matches!(id, "primary" | "secondary"),
        "claude" => matches!(id, "five_hour" | "seven_day"),
        _ => false,
    }
}

/// Compare only documented ordinary percent windows from the same provider.
/// Window IDs and durations are part of the group, never account identity.
fn quota_ranking(row: &SubjectSnapshot) -> Option<QuotaRanking> {
    use kanto_contracts::providers::quota::Period;
    if !matches!(row.provider_id.as_str(), "openai" | "claude") {
        return None;
    }
    let mut windows = row
        .windows
        .iter()
        .filter(|w| ordinary_window_id(&row.provider_id, &w.window.id))
        .collect::<Vec<_>>();
    windows.sort_by_key(|w| &w.window.id);
    if windows.is_empty() {
        return None;
    }
    let mut group = format!("{}:ordinary", row.provider_id);
    let mut remaining = 1_000_000;
    let mut resets = Vec::new();
    let mut blocking_resets = Vec::new();
    for w in windows {
        if w.unit != "provider_allowance_percent"
            || w.semantics != format!("{}:ordinary:{}", row.provider_id, w.window.id)
        {
            return None;
        }
        let seconds = match &w.window.period {
            Period::Rolling { seconds } => *seconds,
            Period::Weekly if row.provider_id == "claude" => 604_800,
            _ => return None,
        };
        if seconds == 0 {
            return None;
        }
        let used = w
            .window
            .used_percent
            .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))?;
        group.push_str(&format!(":{}:{seconds}", w.window.id));
        remaining = remaining.min(((100.0 - used) * 10_000.0).round() as u32);
        let reset = w
            .window
            .reset_at
            .as_deref()
            .and_then(|v| chrono::DateTime::parse_from_rfc3339(v).ok())
            .map(|v| v.timestamp());
        resets.push(reset);
        if used == 100.0 {
            blocking_resets.push(reset);
        }
    }
    // Do not guess a reset for an unreported ordinary window.
    let next_reset = resets
        .into_iter()
        .collect::<Option<Vec<_>>>()
        .and_then(|values| values.into_iter().min());
    // Rounded metrics alone cannot confirm exhaustion. Once the provider
    // denies ordinary usage, every identified exhausted window must reopen.
    let recovery_at = if row.ordinary_usage_allowed == Some(false) {
        blocking_resets
            .iter()
            .copied()
            .collect::<Option<Vec<_>>>()
            .and_then(|values| values.into_iter().max())
    } else {
        None
    };
    // A live quota rejection can supply missing exhaustion evidence, but
    // without an allowance flag we use it only with one identified blocker.
    let recovery_at_after_rejection = match (row.ordinary_usage_allowed, blocking_resets.as_slice())
    {
        (None, [reset]) => *reset,
        _ => recovery_at,
    };
    Some(QuotaRanking {
        group,
        remaining,
        next_reset,
        recovery_at,
        recovery_at_after_rejection,
    })
}
pub async fn quota_decision(
    database: &Database,
    principal: &str,
    provider: &str,
    account: &str,
    now: i64,
) -> anyhow::Result<Option<QuotaDecision>> {
    let selected = crate::providers::accounts::observation::owned_account(
        database, principal, provider, account,
    )
    .await?;
    anyhow::ensure!(selected.enabled, "Account is disabled");
    let (stored, passive) = queries::quota_for_routing(database, principal, account).await?;
    let mut sample = stored.as_ref();
    if let Some(passive) = passive.as_ref() {
        if sample.is_none_or(
            |current| match (fresh_at(passive, now), fresh_at(current, now)) {
                (true, false) => true,
                (false, true) => false,
                _ => newer_quota(passive, current),
            },
        ) {
            sample = Some(passive);
        }
    }
    // Ordinary account discovery already carries authenticated allowance facts.
    // Use those too, without requiring the reset-specific manual check path.
    let catalog;
    let mut from_catalog = false;
    if sample
        .as_ref()
        .is_none_or(|q| q.fresh_until <= now && q.observed_at_millis.is_none())
    {
        if let Some((revision, observation)) =
            crate::providers::accounts::scoped::optional_account_observation(
                database, principal, provider, account,
            )
            .await?
        {
            if sample
                .as_ref()
                .is_none_or(|q| observation.cached_at > q.observed_at)
            {
                from_catalog = true;
                catalog = crate::providers::accounts::observation::quota_reporting_snapshot(
                    provider,
                    account,
                    u64::try_from(revision)?,
                    &observation,
                );
                sample = Some(&catalog);
            }
        }
    }
    Ok(sample.map(|row| {
        let fresh = fresh_at(row, now);
        let ranking = fresh.then(|| quota_ranking(row)).flatten();
        let authoritative = stored.as_ref().filter(|q| q.revision == row.revision);
        QuotaDecision {
            comparison_group: ranking.as_ref().map(|r| r.group.clone()),
            remaining_ppm: ranking.as_ref().map(|r| r.remaining),
            next_reset_at: ranking.as_ref().and_then(|r| r.next_reset),
            recovery_at: ranking.as_ref().and_then(|r| r.recovery_at),
            recovery_at_after_rejection: ranking.and_then(|r| r.recovery_at_after_rejection),
            subject_key: subject_key(authoritative.unwrap_or(row)),
            revision: row.revision,
            // A catalog timestamp can follow the actual usage read. It is not
            // evidence of a read after a quota reset.
            has_allowance_observation: !from_catalog
                && !row.source.ends_with(":allowance_refresh_attempt")
                && (row.ordinary_usage_allowed.is_some()
                    || row.windows.iter().any(|w| {
                        ordinary_window_id(&row.provider_id, &w.window.id)
                            && w.unit == "provider_allowance_percent"
                            && w.semantics
                                == format!("{}:ordinary:{}", row.provider_id, w.window.id)
                            && w.window
                                .used_percent
                                .is_some_and(|used| (0.0..=100.0).contains(&used))
                    })),
            observed_at: row.observed_at,
            observed_at_millis: row.observed_at_millis,
            fresh_until: row.fresh_until,
            fresh,
            confirmed_exhausted: authoritative.filter(|q| fresh_at(q, now)).and_then(|q| {
                q.ordinary_usage_allowed.map(|allowed| {
                    let at = q
                        .observed_at_millis
                        .map_or(q.observed_at as f64, |ms| ms as f64 / 1000.0);
                    (!allowed, at)
                })
            }),
        }
    }))
}
