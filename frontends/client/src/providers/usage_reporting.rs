//! Usage calls over existing authenticated HTTP/Iroh/in-process transport. No canonical storage.
use crate::connection::{ClientError, ClientSession, Reply};
use kanto_contracts::providers::usage::reporting::*;
use std::future::Future;
pub mod export;

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
const LAST_USAGE_SECOND: i64 = 253_402_300_799;

pub trait DailyProviderCostsConnection {
    fn daily_provider_costs(
        &self,
        query: DailyProviderCostQuery,
    ) -> impl Future<Output = Result<DailyProviderCosts, ClientError>>;
}

pub trait UsageReportingConnection {
    fn usage_report(
        &self,
        query: UsageQuery,
    ) -> impl Future<Output = Result<UsageReport, ClientError>>;
    fn usage_requests(
        &self,
        query: UsageQuery,
    ) -> impl Future<Output = Result<RequestPage, ClientError>>;
    fn usage_accounts(&self) -> impl Future<Output = Result<Vec<AccountUsage>, ClientError>>;
    fn reset_history(
        &self,
        request: ResetHistoryRequest,
    ) -> impl Future<Output = Result<ResetHistoryPage, ClientError>>;
    fn inspect_reset(
        &self,
        operation_id: String,
    ) -> impl Future<Output = Result<Option<ResetOperation>, ClientError>>;
    fn redeem_reset(
        &self,
        request: RedeemReset,
    ) -> impl Future<Output = Result<ResetOperation, ClientError>>;
    fn refresh_reset_quota(
        &self,
        request: RefreshResetQuota,
    ) -> impl Future<Output = Result<kanto_contracts::providers::quota::SubjectSnapshot, ClientError>>;
    fn check_reset(
        &self,
        operation_id: String,
    ) -> impl Future<Output = Result<ResetOperation, ClientError>>;
}
impl<C: DailyProviderCostsConnection> ClientSession<C> {
    pub async fn daily_provider_costs(
        &self,
        query: DailyProviderCostQuery,
    ) -> Reply<DailyProviderCosts> {
        self.reply(self.connection().daily_provider_costs(query).await)
    }
}

impl<C: UsageReportingConnection> ClientSession<C> {
    pub async fn usage_report(&self, query: UsageQuery) -> Reply<UsageReport> {
        self.reply(self.connection().usage_report(query).await)
    }
    pub async fn usage_requests(&self, query: UsageQuery) -> Reply<RequestPage> {
        self.reply(self.connection().usage_requests(query).await)
    }
    pub async fn usage_accounts(&self) -> Reply<Vec<AccountUsage>> {
        self.reply(self.connection().usage_accounts().await)
    }
    pub async fn reset_history(&self, request: ResetHistoryRequest) -> Reply<ResetHistoryPage> {
        self.reply(self.connection().reset_history(request).await)
    }
    pub async fn redeem_reset(&self, request: RedeemReset) -> Reply<ResetOperation> {
        self.reply(self.connection().redeem_reset(request).await)
    }
    pub async fn refresh_reset_quota(
        &self,
        request: RefreshResetQuota,
    ) -> Reply<kanto_contracts::providers::quota::SubjectSnapshot> {
        self.reply(self.connection().refresh_reset_quota(request).await)
    }
    pub async fn check_reset(&self, operation_id: String) -> Reply<ResetOperation> {
        self.reply(self.connection().check_reset(operation_id).await)
    }
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> DailyProviderCostsConnection
    for crate::service::ServiceConnection<T>
{
    async fn daily_provider_costs(
        &self,
        query: DailyProviderCostQuery,
    ) -> Result<DailyProviderCosts, ClientError> {
        let report: DailyProviderCosts = self
            .json(
                "/api/provider/usage/daily-costs",
                serde_json::json!({"query":query}),
            )
            .await?;
        if report.query != query
            || report.rows.len() > 1024
            || !report.rows.windows(2).all(|rows| {
                (rows[0].starts_at, &rows[0].provider_id)
                    < (rows[1].starts_at, &rows[1].provider_id)
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(report)
    }
}

#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
impl<T: crate::service::Transport> UsageReportingConnection
    for crate::service::ServiceConnection<T>
{
    async fn usage_report(&self, query: UsageQuery) -> Result<UsageReport, ClientError> {
        let report: UsageReport = self
            .json(
                "/api/provider/usage/report",
                serde_json::json!({"query":query}),
            )
            .await?;
        if !valid_report(&query, &report) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(report)
    }
    async fn usage_requests(&self, query: UsageQuery) -> Result<RequestPage, ClientError> {
        let page: RequestPage = self
            .json(
                "/api/provider/usage/requests",
                serde_json::json!({"query":query}),
            )
            .await?;
        let limit = usize::from(query.page_size).min(100);
        if page.requests.len() > limit || !(0..=LAST_USAGE_SECOND).contains(&page.observed_at) {
            return Err(ClientError::InvalidResponse);
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut previous = query
            .cursor
            .as_ref()
            .map(|c| (c.started_at, c.logical_id.as_str()));
        for request in &page.requests {
            let first = request
                .attempts
                .first()
                .ok_or(ClientError::InvalidResponse)?;
            let key = (first.logical_started_at, request.id.as_str());
            let mut attempt_ids = std::collections::BTreeSet::new();
            if request.id.is_empty()
                || !ids.insert(&request.id)
                || key.0 < query.from
                || key.0 >= query.until
                || previous.is_some_and(|p| key >= p)
                || request.attempts.len() > 16
                || request.attempts.iter().any(|attempt| {
                    attempt.logical_id != request.id
                        || attempt.logical_started_at != key.0
                        || attempt.started_at < key.0
                        || attempt.observed_at < attempt.started_at
                        || attempt.observed_at > LAST_USAGE_SECOND
                        || attempt.attempt_id.is_empty()
                        || !attempt_ids.insert(&attempt.attempt_id)
                })
            {
                return Err(ClientError::InvalidResponse);
            }
            previous = Some(key);
        }
        if page.next.as_ref().is_some_and(|next| {
            let key = (next.started_at, next.logical_id.as_str());
            if !page.partial {
                return page.requests.is_empty() || previous != Some(key);
            }
            // An unreadable trailing request can advance the cursor without being displayed.
            key.1.is_empty()
                || key.1.len() > 256
                || key.1.chars().any(char::is_control)
                || key.0 < query.from
                || key.0 >= query.until
                || previous.is_some_and(|last| key > last)
                || query
                    .cursor
                    .as_ref()
                    .is_some_and(|c| key >= (c.started_at, c.logical_id.as_str()))
        }) {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn usage_accounts(&self) -> Result<Vec<AccountUsage>, ClientError> {
        let mut accounts: Vec<AccountUsage> = self
            .json("/api/provider/usage/accounts", serde_json::json!({}))
            .await?;
        let mut ids = std::collections::BTreeSet::new();
        if accounts.len() > 500
            || accounts.iter().any(|a| {
                !ids.insert(&a.account_id)
                    || a.quota
                        .iter()
                        .chain(&a.passive_quota)
                        .any(|q| q.account_id != a.account_id || q.provider_id != a.provider_id)
                    || a.cached_usage.as_ref().is_some_and(|q| {
                        q.account_id != a.account_id || q.provider_id != a.provider_id
                    })
                    || a.latest_reset.as_ref().is_some_and(|r| {
                        r.account_id != a.account_id || r.provider_id != a.provider_id
                    })
            })
        {
            return Err(ClientError::InvalidResponse);
        }
        for account in &mut accounts {
            if let ResetSupport::Unavailable { evidence, .. } = &mut account.reset_support {
                *evidence = evidence
                    .as_deref()
                    .and_then(|raw| url::Url::parse(raw).ok())
                    .filter(|url| url.scheme() == "https" && url.has_host())
                    .map(|url| url.to_string());
            }
        }
        Ok(accounts)
    }
    async fn reset_history(
        &self,
        request: ResetHistoryRequest,
    ) -> Result<ResetHistoryPage, ClientError> {
        let page: ResetHistoryPage = self
            .json(
                "/api/provider/reset/history",
                serde_json::json!({"request":request}),
            )
            .await?;
        if page.resets.len() > RESET_HISTORY_PAGE_SIZE {
            return Err(ClientError::InvalidResponse);
        }
        Ok(page)
    }
    async fn inspect_reset(
        &self,
        operation_id: String,
    ) -> Result<Option<ResetOperation>, ClientError> {
        let value: Option<ResetOperation> = self
            .json(
                "/api/provider/reset/inspect",
                serde_json::json!({"operation_id":operation_id}),
            )
            .await?;
        if value
            .as_ref()
            .is_some_and(|v| v.operation_id != operation_id)
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(value)
    }
    async fn redeem_reset(&self, request: RedeemReset) -> Result<ResetOperation, ClientError> {
        let value: ResetOperation = self
            .json(
                "/api/provider/reset/redeem",
                serde_json::json!({"request":request}),
            )
            .await?;
        if value.operation_id != request.operation_id
            || value.account_id != request.account_id
            || value.provider_id != request.provider_id
            || value.quota_revision != request.expected_quota_revision
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(value)
    }
    async fn refresh_reset_quota(
        &self,
        request: RefreshResetQuota,
    ) -> Result<kanto_contracts::providers::quota::SubjectSnapshot, ClientError> {
        let snapshot: kanto_contracts::providers::quota::SubjectSnapshot = self
            .json(
                "/api/provider/reset/refresh",
                serde_json::json!({"request":request}),
            )
            .await?;
        if snapshot.provider_id != request.provider_id || snapshot.account_id != request.account_id
        {
            return Err(ClientError::InvalidResponse);
        }
        Ok(snapshot)
    }
    async fn check_reset(&self, operation_id: String) -> Result<ResetOperation, ClientError> {
        let value: ResetOperation = self
            .json(
                "/api/provider/reset/check",
                serde_json::json!({"operation_id":operation_id}),
            )
            .await?;
        if value.operation_id != operation_id {
            return Err(ClientError::InvalidResponse);
        }
        Ok(value)
    }
}
#[cfg(any(
    feature = "native-client",
    feature = "browser-client",
    feature = "iroh-client",
    feature = "in-process-client"
))]
fn valid_report(query: &UsageQuery, report: &UsageReport) -> bool {
    if report.query != *query
        || query.from < 0
        || query.until <= query.from
        || query.until > LAST_USAGE_SECOND
        || query.until - query.from > 90 * 86_400
        || !(-840..=840).contains(&query.utc_offset_minutes)
        || report.buckets.len() > 744
        || report.scanned_attempts > 20_000
        || report.breakdowns.len() > 1152
        || !(0..=LAST_USAGE_SECOND).contains(&report.observed_at)
        || report
            .collection_started_at
            .is_some_and(|start| !(0..=LAST_USAGE_SECOND).contains(&start))
    {
        return false;
    }

    let offset = i64::from(query.utc_offset_minutes) * 60;
    let step = query.granularity.seconds();
    // The first bucket may start before the query when it straddles the lower bound.
    let first = (query.from + offset).div_euclid(step) * step - offset;
    let scanned = u64::from(report.scanned_attempts);
    if (query.until - 1 - first) / step >= 744
        || report.buckets.iter().any(|b| {
            b.starts_at < first || b.starts_at >= query.until || (b.starts_at - first) % step != 0
        })
        || report
            .buckets
            .windows(2)
            .any(|w| w[0].starts_at >= w[1].starts_at)
    {
        return false;
    }

    std::iter::once(&report.summary)
        .chain(report.buckets.iter().map(|b| &b.statistics))
        .chain(report.breakdowns.iter().map(|b| &b.statistics))
        .all(|s| {
            let outcomes = [
                s.succeeded,
                s.rejected,
                s.failed,
                s.cancelled,
                s.unknown,
                s.pending,
            ];
            s.physical_attempts <= scanned
                && s.logical_requests <= s.physical_attempts
                && s.failovers <= s.physical_attempts
                && outcomes.iter().all(|n| *n <= s.physical_attempts)
                && outcomes.iter().sum::<u64>() == s.physical_attempts
        })
}

#[cfg(test)]
mod tests;
