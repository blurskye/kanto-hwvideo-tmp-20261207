//! The Quota & usage page's calls: the machine's usage over a range of days, and each
//! account's plan. The range names come from the shared presentation module.

use crate::api::*;
use crate::machines::{self, describe};
use kanto_client::providers::usage_reporting::{export, UsageReportingConnection};
use kanto_contracts::providers::inventory::find_provider;
use kanto_contracts::providers::usage::reporting::*;
use kanto_frontend_shared::presentation::usage::{is_hourly, range_label, RANGE_DAYS};
use std::time::{SystemTime, UNIX_EPOCH};

const DAY_SECONDS: i64 = 86_400;

/// The ranges the page offers.
pub(crate) fn ranges() -> Vec<UsageRangeChoice> {
    RANGE_DAYS
        .iter()
        .map(|&days| UsageRangeChoice {
            days,
            label: range_label(days).to_owned(),
        })
        .collect()
}

/// The machine's usage over the last `days` days, for every provider and account.
pub(crate) async fn summary(
    machine_id: String,
    days: u32,
    provider_id: Option<String>,
    search: String,
) -> Result<UsageSummary, String> {
    if !RANGE_DAYS.contains(&days) {
        return Err("Choose a usage range.".into());
    }
    let connection = machines::connection(&machine_id)?;
    let until = now_seconds();
    let report = connection
        .usage_report(UsageQuery {
            from: until - i64::from(days) * DAY_SECONDS,
            until,
            granularity: if is_hourly(days) {
                Granularity::Hour
            } else {
                Granularity::Day
            },
            utc_offset_minutes: 0,
            provider_id,
            account_id: None,
            pool_id: None,
            alias_id: None,
            model_id: None,
            project_id: None,
            agent_id: None,
            operation: None,
            origin: None,
            outcome: None,
            search,
            cursor: None,
            page_size: 1,
        })
        .await
        .map_err(describe)?;
    let buckets = report
        .buckets
        .iter()
        .map(|bucket| UsageBucket {
            starts_at: bucket.starts_at,
            input_tokens: bucket.statistics.input.value.and_then(token_count),
            output_tokens: bucket.statistics.output.value.and_then(token_count),
            total_tokens: bucket.statistics.total_tokens.value.and_then(token_count),
            total_tokens_partial: partial(&bucket.statistics.total_tokens),
            costs: costs(&bucket.statistics.costs),
        })
        .collect();
    let providers = report
        .breakdowns
        .iter()
        .filter(|row| row.kind == BreakdownKind::Provider)
        .map(|row| UsageProviderTotal {
            id: row.id.clone(),
            label: find_provider(&row.id).map_or(row.id.clone(), |p| p.label.to_owned()),
            requests: count(row.statistics.logical_requests),
            tokens: row.statistics.total_tokens.value.and_then(token_count),
            costs: costs(&row.statistics.costs),
        })
        .collect();
    let totals = report.summary;
    Ok(UsageSummary {
        from: report.query.from,
        until: report.query.until,
        granularity: report.query.granularity.into(),
        requests: count(totals.logical_requests),
        succeeded: count(totals.succeeded),
        failed: count(totals.failed),
        input_tokens: totals.input.value.map(count),
        output_tokens: totals.output.value.map(count),
        total_tokens: totals.total_tokens.value.and_then(token_count),
        total_tokens_partial: partial(&totals.total_tokens),
        buckets,
        providers,
        truncated: report.truncated,
        costs: costs(&totals.costs),
    })
}

pub(crate) async fn report(
    machine_id: String,
    query: PhoneUsageQuery,
) -> Result<PhoneUsageReport, String> {
    let connection = machines::connection(&machine_id)?;
    read_report(&connection, query).await
}

async fn read_report(
    connection: &impl UsageReportingConnection,
    query: PhoneUsageQuery,
) -> Result<PhoneUsageReport, String> {
    connection
        .usage_report(query.into())
        .await
        .map(Into::into)
        .map_err(describe)
}

pub(crate) async fn requests(
    machine_id: String,
    query: PhoneUsageQuery,
) -> Result<PhoneUsageRequestPage, String> {
    let connection = machines::connection(&machine_id)?;
    read_requests(&connection, query).await
}

async fn read_requests(
    connection: &impl UsageReportingConnection,
    query: PhoneUsageQuery,
) -> Result<PhoneUsageRequestPage, String> {
    let page = connection
        .usage_requests(query.into())
        .await
        .map_err(describe)?;
    Ok(PhoneUsageRequestPage {
        requests: page
            .requests
            .into_iter()
            .map(|request| {
                let first = request.attempts.first().ok_or_else(|| {
                    describe(kanto_client::connection::ClientError::InvalidResponse)
                })?;
                Ok(PhoneUsageRequest {
                    key: UsageCursor {
                        started_at: first.logical_started_at,
                        logical_id: request.id,
                    },
                    attempts: request.attempts.into_iter().map(Into::into).collect(),
                })
            })
            .collect::<Result<_, String>>()?,
        next: page.next.map(Into::into),
        observed_at: page.observed_at,
    })
}

pub(crate) async fn request(
    machine_id: String,
    query: PhoneUsageQuery,
    selected: UsageCursor,
) -> Result<PhoneUsageRequest, String> {
    let connection = machines::connection(&machine_id)?;
    read_request(&connection, query, selected).await
}

async fn read_request(
    connection: &impl UsageReportingConnection,
    query: PhoneUsageQuery,
    selected: UsageCursor,
) -> Result<PhoneUsageRequest, String> {
    read_requests(connection, query)
        .await?
        .requests
        .into_iter()
        .find(|request| request.key == selected)
        .ok_or_else(|| "Open the request again.".to_owned())
}

pub(crate) async fn export_report(
    machine_id: String,
    query: PhoneUsageQuery,
    format: UsageExportFormat,
) -> Result<PhoneUsageExport, String> {
    let connection = machines::connection(&machine_id)?;
    read_export(&connection, query, format).await
}

async fn read_export(
    connection: &impl UsageReportingConnection,
    query: PhoneUsageQuery,
    format: UsageExportFormat,
) -> Result<PhoneUsageExport, String> {
    // Both exporters consume the bounded report, independently of request pagination.
    let report = connection
        .usage_report(query.into())
        .await
        .map_err(describe)?;
    let (name, mime_type, content) = match format {
        UsageExportFormat::Json => (
            "kanto-usage.json",
            "application/json",
            export::json(&report).map_err(describe)?,
        ),
        UsageExportFormat::Csv => ("kanto-usage.csv", "text/csv", export::csv(&report)),
    };
    Ok(PhoneUsageExport {
        name: name.into(),
        mime_type: mime_type.into(),
        bytes: content.into_bytes(),
    })
}

impl From<AttemptView> for PhoneUsageAttempt {
    fn from(value: AttemptView) -> Self {
        Self {
            attempt_id: value.attempt_id,
            revision: value.revision,
            started_at: value.started_at,
            observed_at: value.observed_at,
            run_id: value.run_id,
            project_id: value.project_id,
            agent_id: value.agent_id,
            operation: value.operation,
            origin: value.origin.into(),
            route: value.route.into(),
            outcome: value.outcome.into(),
            duration_ms: value.duration_ms,
            first_token_ms: value.first_token_ms,
            generation_ms: value.generation_ms,
            tokens: value.tokens.into(),
            costs: value.costs.into_iter().map(Into::into).collect(),
            failover_reason: value.failover_reason,
        }
    }
}

impl From<Route> for UsageRoute {
    fn from(value: Route) -> Self {
        Self {
            provider_id: value.provider_id,
            account_id: value.account_id,
            account_label: value.account_label,
            model_id: value.model_id,
            protocol: value.protocol,
            pool_id: value.pool_id,
            alias_id: value.alias_id,
            pool_revision: value.pool_revision,
            requested_tier: value.requested_tier,
            observed_tier: value.observed_tier,
        }
    }
}

impl From<Tokens> for UsageTokens {
    fn from(value: Tokens) -> Self {
        Self {
            input: value.input,
            output: value.output,
            cached_input: value.cached_input,
            cache_write: value.cache_write,
            reasoning: value.reasoning,
            total: value.total,
            cached_input_semantics: value.cached_input_semantics.into(),
            cache_write_semantics: value.cache_write_semantics.into(),
            reasoning_semantics: value.reasoning_semantics.into(),
            source: value.source,
        }
    }
}

impl From<Subset> for UsageSubset {
    fn from(value: Subset) -> Self {
        match value {
            Subset::Included => Self::Included,
            Subset::Additional => Self::Additional,
            Subset::Unknown => Self::Unknown,
        }
    }
}

impl From<Cost> for UsageAttemptCost {
    fn from(value: Cost) -> Self {
        Self {
            millionths: value.millionths,
            currency: value.currency,
            basis: value.basis.into(),
            source: value.source,
            price_version: value.price_version,
            priced_at: value.priced_at,
        }
    }
}

impl From<Granularity> for UsageGranularity {
    fn from(value: Granularity) -> Self {
        match value {
            Granularity::Hour => Self::Hour,
            Granularity::Day => Self::Day,
        }
    }
}

impl From<UsageGranularity> for Granularity {
    fn from(value: UsageGranularity) -> Self {
        match value {
            UsageGranularity::Hour => Self::Hour,
            UsageGranularity::Day => Self::Day,
        }
    }
}

impl From<Origin> for UsageOrigin {
    fn from(value: Origin) -> Self {
        match value {
            Origin::Chat => Self::Chat,
            Origin::Worker => Self::Worker,
            Origin::Schedule => Self::Schedule,
            Origin::Tool => Self::Tool,
            Origin::Compaction => Self::Compaction,
            Origin::Other => Self::Other,
        }
    }
}

impl From<UsageOrigin> for Origin {
    fn from(value: UsageOrigin) -> Self {
        match value {
            UsageOrigin::Chat => Self::Chat,
            UsageOrigin::Worker => Self::Worker,
            UsageOrigin::Schedule => Self::Schedule,
            UsageOrigin::Tool => Self::Tool,
            UsageOrigin::Compaction => Self::Compaction,
            UsageOrigin::Other => Self::Other,
        }
    }
}

impl From<Outcome> for UsageOutcome {
    fn from(value: Outcome) -> Self {
        match value {
            Outcome::Pending => Self::Pending,
            Outcome::Succeeded => Self::Succeeded,
            Outcome::Rejected => Self::Rejected,
            Outcome::Failed => Self::Failed,
            Outcome::Cancelled => Self::Cancelled,
            Outcome::Unknown => Self::Unknown,
        }
    }
}

impl From<UsageOutcome> for Outcome {
    fn from(value: UsageOutcome) -> Self {
        match value {
            UsageOutcome::Pending => Self::Pending,
            UsageOutcome::Succeeded => Self::Succeeded,
            UsageOutcome::Rejected => Self::Rejected,
            UsageOutcome::Failed => Self::Failed,
            UsageOutcome::Cancelled => Self::Cancelled,
            UsageOutcome::Unknown => Self::Unknown,
        }
    }
}

impl From<CostBasis> for UsageCostBasis {
    fn from(value: CostBasis) -> Self {
        match value {
            CostBasis::ProviderBilled => Self::ProviderBilled,
            CostBasis::EstimatedApi => Self::EstimatedApi,
            CostBasis::SubscriptionApiEquivalent => Self::SubscriptionApiEquivalent,
        }
    }
}

impl From<BreakdownKind> for UsageBreakdownKind {
    fn from(value: BreakdownKind) -> Self {
        match value {
            BreakdownKind::Provider => Self::Provider,
            BreakdownKind::Account => Self::Account,
            BreakdownKind::Pool => Self::Pool,
            BreakdownKind::Alias => Self::Alias,
            BreakdownKind::Model => Self::Model,
            BreakdownKind::Project => Self::Project,
            BreakdownKind::Agent => Self::Agent,
            BreakdownKind::Operation => Self::Operation,
            BreakdownKind::Origin => Self::Origin,
        }
    }
}

impl From<Cursor> for UsageCursor {
    fn from(value: Cursor) -> Self {
        Self {
            started_at: value.started_at,
            logical_id: value.logical_id,
        }
    }
}

impl From<UsageCursor> for Cursor {
    fn from(value: UsageCursor) -> Self {
        Self {
            started_at: value.started_at,
            logical_id: value.logical_id,
        }
    }
}

impl From<UsageQuery> for PhoneUsageQuery {
    fn from(value: UsageQuery) -> Self {
        Self {
            from: value.from,
            until: value.until,
            granularity: value.granularity.into(),
            utc_offset_minutes: value.utc_offset_minutes,
            provider_id: value.provider_id,
            account_id: value.account_id,
            pool_id: value.pool_id,
            alias_id: value.alias_id,
            model_id: value.model_id,
            project_id: value.project_id,
            agent_id: value.agent_id,
            operation: value.operation,
            origin: value.origin.map(Into::into),
            outcome: value.outcome.map(Into::into),
            search: value.search,
            cursor: value.cursor.map(Into::into),
            page_size: value.page_size,
        }
    }
}

impl From<PhoneUsageQuery> for UsageQuery {
    fn from(value: PhoneUsageQuery) -> Self {
        Self {
            from: value.from,
            until: value.until,
            granularity: value.granularity.into(),
            utc_offset_minutes: value.utc_offset_minutes,
            provider_id: value.provider_id,
            account_id: value.account_id,
            pool_id: value.pool_id,
            alias_id: value.alias_id,
            model_id: value.model_id,
            project_id: value.project_id,
            agent_id: value.agent_id,
            operation: value.operation,
            origin: value.origin.map(Into::into),
            outcome: value.outcome.map(Into::into),
            search: value.search,
            cursor: value.cursor.map(Into::into),
            page_size: value.page_size,
        }
    }
}

impl From<Measurement> for UsageMeasurement {
    fn from(value: Measurement) -> Self {
        Self {
            value: value.value,
            reported: value.reported,
            attempts: value.attempts,
        }
    }
}

impl From<CostTotal> for UsageCostTotal {
    fn from(value: CostTotal) -> Self {
        Self {
            currency: value.currency,
            basis: value.basis.into(),
            millionths: value.millionths,
            reported: value.reported,
            attempts: value.attempts,
        }
    }
}

impl From<Statistics> for UsageStatistics {
    fn from(value: Statistics) -> Self {
        Self {
            logical_requests: value.logical_requests,
            physical_attempts: value.physical_attempts,
            succeeded: value.succeeded,
            rejected: value.rejected,
            failed: value.failed,
            cancelled: value.cancelled,
            unknown: value.unknown,
            pending: value.pending,
            failovers: value.failovers,
            input: value.input.into(),
            output: value.output.into(),
            cached_input: value.cached_input.into(),
            cache_write: value.cache_write.into(),
            reasoning: value.reasoning.into(),
            total_tokens: value.total_tokens.into(),
            costs: value.costs.into_iter().map(Into::into).collect(),
            duration_p50_ms: value.duration_p50_ms,
            duration_p95_ms: value.duration_p95_ms,
            duration_reported: value.duration_reported,
            first_token_p50_ms: value.first_token_p50_ms,
            first_token_p95_ms: value.first_token_p95_ms,
            first_token_reported: value.first_token_reported,
        }
    }
}

impl From<Bucket> for UsageReportBucket {
    fn from(value: Bucket) -> Self {
        Self {
            starts_at: value.starts_at,
            statistics: value.statistics.into(),
        }
    }
}

impl From<Breakdown> for UsageBreakdown {
    fn from(value: Breakdown) -> Self {
        Self {
            kind: value.kind.into(),
            id: value.id,
            statistics: value.statistics.into(),
        }
    }
}

impl From<UsageReport> for PhoneUsageReport {
    fn from(value: UsageReport) -> Self {
        Self {
            query: value.query.into(),
            summary: value.summary.into(),
            buckets: value.buckets.into_iter().map(Into::into).collect(),
            breakdowns: value.breakdowns.into_iter().map(Into::into).collect(),
            observed_at: value.observed_at,
            collection_started_at: value.collection_started_at,
            truncated: value.truncated,
            scanned_attempts: value.scanned_attempts,
            source: value.source,
        }
    }
}

/// Account identity and the reported quota and reset summary.
pub(crate) async fn accounts(machine_id: String) -> Result<Vec<UsageAccountRow>, String> {
    let connection = machines::connection(&machine_id)?;
    let accounts = connection.usage_accounts().await.map_err(describe)?;
    let now = now_seconds();
    Ok(accounts
        .into_iter()
        .map(|account| UsageAccountRow {
            limits: account_limits(&account),
            resets: crate::resets::saved(&account, now),
            provider_label: find_provider(&account.provider_id)
                .map_or(account.provider_id.clone(), |provider| {
                    provider.label.to_owned()
                }),
            account_id: account.account_id,
            provider_id: account.provider_id,
            label: account.label,
            plan: account.plan,
            enabled: account.enabled,
        })
        .collect())
}

fn account_limits(
    account: &kanto_contracts::providers::usage::reporting::AccountUsage,
) -> Vec<String> {
    use kanto_contracts::providers::quota::Status;
    use kanto_frontend_shared::presentation::relative_time::relative_time;

    let now = now_seconds();
    let mut limits = Vec::new();
    let mut add_window = |window: &kanto_contracts::providers::quota::Window,
                          unit: Option<&str>| {
        let allowance = match (window.remaining, unit, window.used_percent) {
            (Some(remaining), Some(unit), _) => format!("{remaining:.2} {unit} remaining"),
            (Some(remaining), _, _) => format!("{remaining:.2} remaining"),
            (None, _, Some(used)) => format!("{:.1}% used", used),
            _ => "Allowance not reported".to_owned(),
        };
        let reset = window
            .reset_at
            .as_ref()
            .map_or_else(String::new, |at| format!(" · Resets {at}"));
        limits.push(format!("{}: {allowance}{reset}", window.label));
    };
    if let Some(quota) = account
        .quota
        .as_ref()
        .filter(|quota| !quota.windows.is_empty())
    {
        for window in &quota.windows {
            add_window(&window.window, Some(&window.unit));
        }
        if quota.fresh_until <= now {
            limits.push("Allowance data is out of date".into());
        }
    } else if let Some(usage) = &account.cached_usage {
        if let Status::Available(snapshot) = &usage.usage.subscription_quota {
            for window in &snapshot.windows {
                add_window(window, None);
            }
            if !snapshot.windows.is_empty() {
                let when = relative_time(Some(usage.cached_at), now);
                limits.push(if when.is_empty() {
                    "Cached allowance".into()
                } else {
                    format!("Cached allowance · {when}")
                });
            }
        }
    }
    if limits.is_empty() {
        limits.push("Allowance not reported".into());
    }
    if let Some(reset) = &account.latest_reset {
        limits.push(kanto_frontend_shared::presentation::resets::label(reset.state).to_owned());
    }
    limits
}

fn costs(values: &[CostTotal]) -> Vec<UsageCost> {
    values
        .iter()
        .map(|cost| UsageCost {
            currency: cost.currency.clone(),
            basis: cost.basis.into(),
            millionths: count(cost.millionths),
        })
        .collect()
}

fn token_count(value: u64) -> Option<i64> {
    i64::try_from(value).ok()
}

fn partial(measurement: &Measurement) -> bool {
    measurement.value.is_some() && measurement.reported < measurement.attempts
}

fn count(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

pub(crate) fn now_seconds() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_secs()).unwrap_or(i64::MAX)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use kanto_client::in_process::{InProcessBody, InProcessConnection};
    use serde_json::json;

    fn captured_query() -> PhoneUsageQuery {
        PhoneUsageQuery {
            from: 1,
            until: 61,
            granularity: UsageGranularity::Hour,
            utc_offset_minutes: -60,
            provider_id: Some("provider".into()),
            account_id: Some("account".into()),
            pool_id: Some("pool".into()),
            alias_id: Some("alias".into()),
            model_id: Some("model".into()),
            project_id: Some("project".into()),
            agent_id: Some("agent".into()),
            operation: Some("chat".into()),
            origin: Some(UsageOrigin::Worker),
            outcome: Some(UsageOutcome::Succeeded),
            search: "word".into(),
            cursor: Some(UsageCursor {
                started_at: 23,
                logical_id: "request".into(),
            }),
            page_size: 8,
        }
    }

    #[tokio::test]
    async fn quota_requests_preserve_captured_filters_cursor_and_attempt_route() {
        let query = PhoneUsageQuery {
            page_size: 8,
            ..captured_query()
        };
        let connection = request_connection(&query, "selected", true);
        let page = read_requests(&connection, query.clone()).await.unwrap();
        let row = &page.requests[0];
        assert_eq!(page.next.as_ref(), Some(&row.key));
        assert_eq!(row.attempts[0].route.pool_revision, Some(9));
        assert_eq!(row.attempts[0].route.provider_id, "predecessor");
        assert!(
            read_requests(&request_connection(&query, "other", false), query)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn quota_request_detail_refuses_a_different_logical_request() {
        let query = PhoneUsageQuery {
            page_size: 1,
            ..captured_query()
        };
        let connection = request_connection(&query, "selected", true);
        let selected = read_requests(&connection, query.clone())
            .await
            .unwrap()
            .requests
            .remove(0);
        assert_eq!(
            read_request(&connection, query.clone(), selected.key.clone())
                .await
                .unwrap(),
            selected
        );
        let other = request_connection(&query, "other", true);
        assert!(read_request(&other, query, selected.key).await.is_err());
    }

    fn request_connection(
        query: &PhoneUsageQuery,
        id: &'static str,
        valid_cursor: bool,
    ) -> InProcessConnection {
        let expected = serde_json::to_value(UsageQuery::from(query.clone())).unwrap();
        InProcessConnection::from_dispatch(move |path, body, _| {
            assert_eq!(path, "/api/provider/usage/requests");
            assert_eq!(body["query"], expected);
            let page = json!({
                "observed_at":30,
                "partial":false,
                "next":{"started_at": if valid_cursor { 20 } else { 21 }, "logical_id":id},
                "requests":[{"id":id,"attempts":[{
                    "logical_id":id,"logical_started_at":20,"attempt_id":"try-1","revision":2,
                    "started_at":20,"observed_at":21,"origin":"worker","operation":"chat","outcome":"failed",
                    "route":{"provider_id":"predecessor","account_id":"old","account_label":"Old account",
                        "model_id":"previous","protocol":"http","pool_revision":9},
                    "tokens": Tokens::default(), "costs":[]
                }]}]
            });
            Box::pin(async move {
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&page).unwrap(),
                ))
            })
        })
    }

    #[tokio::test]
    async fn quota_export_keeps_filtered_bounded_rows_and_unknown_cost() {
        let mut query = captured_query();
        query.until = 10 * 3_600;
        query.search = "a,\"b".into();
        query.until = 36_000;
        let expected = UsageQuery::from(query.clone());
        let mock_query = expected.clone();
        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            assert_eq!(path, "/api/provider/usage/report");
            assert_eq!(body["query"], serde_json::to_value(&mock_query).unwrap());
            let report = UsageReport {
                query: mock_query.clone(),
                summary: Statistics::default(),
                buckets: (0..10)
                    .map(|hour| Bucket {
                        starts_at: hour * mock_query.granularity.seconds(),
                        statistics: Statistics::default(),
                    })
                    .collect(),
                breakdowns: vec![],
                observed_at: mock_query.until,
                collection_started_at: Some(2),
                truncated: true,
                scanned_attempts: 20000,
                source: "local".into(),
            };
            Box::pin(async move {
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&report).unwrap(),
                ))
            })
        });
        let json = read_export(&connection, query.clone(), UsageExportFormat::Json)
            .await
            .unwrap();
        let exported: UsageReport = serde_json::from_slice(&json.bytes).unwrap();
        assert_eq!(exported.query, expected);
        assert_eq!(exported.buckets.len(), 10);
        assert!(exported.truncated);
        assert_eq!(json.mime_type, "application/json");

        let csv = read_export(&connection, query, UsageExportFormat::Csv)
            .await
            .unwrap();
        let csv_text = String::from_utf8(csv.bytes).unwrap();
        assert_eq!(csv.name, "kanto-usage.csv");
        assert!(csv_text.lines().nth(1).unwrap().contains(r#"a,\""b"#));
        assert!(csv_text.lines().nth(1).unwrap().ends_with(",true,36000"));
        assert_eq!(csv_text.lines().count(), 13);
        assert!(csv_text
            .lines()
            .last()
            .unwrap()
            .ends_with(r#","","","","""#));
    }

    #[tokio::test]
    async fn quota_full_query_preserves_partial_measurements_and_breakdowns() {
        let query = captured_query();
        let connection = InProcessConnection::from_dispatch(|path, body, _| {
            assert_eq!(path, "/api/provider/usage/report");
            assert_eq!(
                body["query"],
                json!({
                    "from":1,"until":61,"granularity":"hour","utc_offset_minutes":-60,"provider_id":"provider",
                    "account_id":"account","pool_id":"pool","alias_id":"alias","model_id":"model","project_id":"project",
                    "agent_id":"agent","operation":"chat","origin":"worker","outcome":"succeeded","search":"word",
                    "cursor":{"started_at":23,"logical_id":"request"},"page_size":8
                })
            );
            let stats = Statistics {
                cached_input: Measurement {
                    value: Some(5),
                    reported: 1,
                    attempts: 2,
                },
                cache_write: Measurement {
                    value: None,
                    reported: 0,
                    attempts: 2,
                },
                costs: vec![CostTotal {
                    currency: "EUR".into(),
                    basis: CostBasis::EstimatedApi,
                    millionths: 17,
                    reported: 1,
                    attempts: 2,
                }],
                ..Default::default()
            };
            let report = UsageReport {
                query: serde_json::from_value(body["query"].clone()).unwrap(),
                summary: stats.clone(),
                buckets: vec![],
                breakdowns: vec![Breakdown {
                    kind: BreakdownKind::Project,
                    id: "project".into(),
                    statistics: stats,
                }],
                observed_at: 55,
                collection_started_at: Some(2),
                truncated: true,
                scanned_attempts: 2,
                source: "local".into(),
            };
            Box::pin(async move {
                Ok(InProcessBody::from_bytes(
                    serde_json::to_vec(&report).unwrap(),
                ))
            })
        });
        let report = read_report(&connection, query.clone()).await.unwrap();
        assert_eq!(report.query, query);
        assert_eq!(report.breakdowns[0].kind, UsageBreakdownKind::Project);
        let stats = &report.breakdowns[0].statistics;
        assert_eq!(
            (
                stats.cached_input.value,
                stats.cached_input.reported,
                stats.cached_input.attempts,
                stats.cache_write.value
            ),
            (Some(5), 1, 2, None)
        );
        assert_eq!(
            (
                &*stats.costs[0].currency,
                stats.costs[0].basis,
                stats.costs[0].millionths
            ),
            ("EUR", UsageCostBasis::EstimatedApi, 17)
        );
        assert!(report.truncated);
    }
}
