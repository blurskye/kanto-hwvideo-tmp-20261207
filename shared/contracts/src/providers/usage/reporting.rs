//! Safe statistical metadata only: never prompt bodies, credentials or private replay.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Pending,
    Succeeded,
    Rejected,
    Failed,
    Cancelled,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    Chat,
    Worker,
    Schedule,
    Tool,
    Compaction,
    Other,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Subset {
    Included,
    Additional,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tokens {
    pub input: Option<u64>,
    pub output: Option<u64>,
    pub cached_input: Option<u64>,
    pub cache_write: Option<u64>,
    pub reasoning: Option<u64>,
    pub total: Option<u64>,
    pub cached_input_semantics: Subset,
    pub cache_write_semantics: Subset,
    pub reasoning_semantics: Subset,
    /// Exact adapter/protocol measurement semantics, not a tokenizer equivalence claim.
    pub source: String,
}
impl Default for Tokens {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            cached_input: None,
            cache_write: None,
            reasoning: None,
            total: None,
            cached_input_semantics: Subset::Unknown,
            cache_write_semantics: Subset::Unknown,
            reasoning_semantics: Subset::Unknown,
            source: String::new(),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CostBasis {
    ProviderBilled,
    EstimatedApi,
    SubscriptionApiEquivalent,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Cost {
    /// Decimal minor precision as integer millionths of the named currency.
    pub millionths: u64,
    pub currency: String,
    pub basis: CostBasis,
    pub source: String,
    pub price_version: Option<String>,
    pub priced_at: Option<i64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Route {
    pub provider_id: String,
    pub account_id: String,
    pub account_label: String,
    pub model_id: String,
    pub protocol: String,
    pub pool_id: Option<String>,
    pub alias_id: Option<String>,
    pub pool_revision: Option<u64>,
    pub requested_tier: Option<String>,
    pub observed_tier: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AttemptView {
    pub logical_id: String,
    pub attempt_id: String,
    pub revision: u64,
    pub logical_started_at: i64,
    pub started_at: i64,
    pub observed_at: i64,
    pub run_id: Option<String>,
    pub project_id: Option<String>,
    pub agent_id: Option<String>,
    pub operation: String,
    pub origin: Origin,
    pub route: Route,
    pub outcome: Outcome,
    pub duration_ms: Option<u64>,
    pub first_token_ms: Option<u64>,
    pub generation_ms: Option<u64>,
    pub tokens: Tokens,
    pub costs: Vec<Cost>,
    /// Catalog estimates in millionths of USD, independent of provider-billed totals.
    pub cost_parts: Option<CostParts>,
    /// Adapter-classified safe code, never a raw upstream error/body.
    pub failover_reason: Option<String>,
}
impl AttemptView {
    /// SDK results describe session turns, not observable HTTP requests.
    pub fn is_sdk_session(&self) -> bool {
        self.route.protocol == "claude_agent_sdk" && self.operation == "sdk_session"
    }
}
/// Catalog-priced parts of an attempt, in millionths of USD. Unknown is null, not zero.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostParts {
    pub input: Option<u64>,
    pub cache_read: Option<u64>,
    pub cache_write: Option<u64>,
    pub output: Option<u64>,
    pub saved: Option<u64>,
}

/// Cost estimates with independent coverage for each component.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostPartTotals {
    pub input: Measurement,
    pub cache_read: Measurement,
    pub cache_write: Measurement,
    pub output: Measurement,
    pub saved: Measurement,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LogicalRequest {
    pub id: String,
    pub attempts: Vec<AttemptView>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    pub started_at: i64,
    pub logical_id: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Granularity {
    Hour,
    Day,
}
impl Granularity {
    pub fn seconds(self) -> i64 {
        match self {
            Self::Hour => 3600,
            Self::Day => 86400,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsageQuery {
    pub from: i64,
    pub until: i64,
    pub granularity: Granularity,
    /// Explicit fixed UTC offset; bucket labels carry this offset. DST zones need parent zone support.
    pub utc_offset_minutes: i32,
    pub provider_id: Option<String>,
    pub account_id: Option<String>,
    pub pool_id: Option<String>,
    pub alias_id: Option<String>,
    pub model_id: Option<String>,
    pub project_id: Option<String>,
    pub agent_id: Option<String>,
    pub operation: Option<String>,
    pub origin: Option<Origin>,
    pub outcome: Option<Outcome>,
    pub search: String,
    pub cursor: Option<Cursor>,
    pub page_size: u16,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestPage {
    pub requests: Vec<LogicalRequest>,
    pub next: Option<Cursor>,
    /// Some retained records could not be read.
    pub partial: bool,
    pub observed_at: i64,
}
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Measurement {
    pub value: Option<u64>,
    pub reported: u64,
    pub attempts: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CostTotal {
    pub currency: String,
    pub basis: CostBasis,
    pub millionths: u64,
    pub reported: u64,
    pub attempts: u64,
}
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Statistics {
    pub logical_requests: u64,
    pub physical_attempts: u64,
    pub succeeded: u64,
    pub rejected: u64,
    pub failed: u64,
    pub cancelled: u64,
    pub unknown: u64,
    pub pending: u64,
    pub failovers: u64,
    pub input: Measurement,
    pub output: Measurement,
    pub cached_input: Measurement,
    pub cache_write: Measurement,
    pub reasoning: Measurement,
    pub total_tokens: Measurement,
    pub costs: Vec<CostTotal>,
    #[serde(default)]
    pub cost_parts: CostPartTotals,
    pub duration_p50_ms: Option<u64>,
    pub duration_p95_ms: Option<u64>,
    pub duration_reported: u64,
    pub first_token_p50_ms: Option<u64>,
    pub first_token_p95_ms: Option<u64>,
    pub first_token_reported: u64,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Bucket {
    pub starts_at: i64,
    pub statistics: Statistics,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BreakdownKind {
    Provider,
    Account,
    Pool,
    Alias,
    Model,
    Project,
    Agent,
    Operation,
    Origin,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Breakdown {
    pub kind: BreakdownKind,
    pub id: String,
    pub statistics: Statistics,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageReport {
    pub query: UsageQuery,
    pub summary: Statistics,
    pub buckets: Vec<Bucket>,
    pub breakdowns: Vec<Breakdown>,
    pub observed_at: i64,
    pub collection_started_at: Option<i64>,
    /// Bounded collection does not invent full-range totals when a safety ceiling is reached.
    pub truncated: bool,
    pub scanned_attempts: u32,
    pub source: String,
}
/// Half-open range of Unix seconds and a fixed offset for local day boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DailyProviderCostQuery {
    pub from: i64,
    pub until: i64,
    pub utc_offset_minutes: i32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyProviderCost {
    pub starts_at: i64,
    pub provider_id: String,
    pub observed_attempts: u64,
    /// An empty list means costs were not observed, not that the provider was free.
    pub costs: Vec<CostTotal>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DailyProviderCosts {
    pub query: DailyProviderCostQuery,
    pub rows: Vec<DailyProviderCost>,
    pub observed_at: i64,
    pub collection_started_at: Option<i64>,
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AccountUsage {
    pub account_id: String,
    pub provider_id: String,
    pub label: String,
    pub enabled: bool,
    pub plan: Option<String>,
    pub quota: Option<super::super::quota::SubjectSnapshot>,
    /// A newer ordinary window reading, separate from the reset snapshot's freshness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub passive_quota: Option<super::super::quota::SubjectSnapshot>,
    pub cached_usage: Option<super::ProviderUsageView>,
    /// Preserved provider quantity with unverified monetary denomination; never USD or resets.
    pub unpriced_credit_quantity: Option<f64>,
    pub reset_support: ResetSupport,
    /// Most recent reset operation for this account. Keeps its ID and outcome visible after a reload.
    pub latest_reset: Option<ResetOperation>,
    /// Confirmed saved resets, newest first, up to 32 per account.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reset_history: Vec<UsedReset>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum ResetSupport {
    Unavailable {
        reason: String,
        evidence: Option<String>,
    },
    Supported {
        protocol: String,
    },
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetPolicy {
    ManualOnly,
    OnAccountExhaustion,
    OnPoolExhaustion,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResetState {
    Claimed,
    Dispatching,
    CheckingOutcome,
    Confirmed,
    NotConsumed,
    RecoveryVerified,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RedeemReset {
    pub provider_id: String,
    pub account_id: String,
    pub operation_id: String,
    pub expected_quota_revision: u64,
}
/// Read-only allowance refresh for one account. It never consumes a banked reset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RefreshResetQuota {
    pub provider_id: String,
    pub account_id: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetOperation {
    pub operation_id: String,
    pub provider_id: String,
    pub account_id: String,
    pub quota_revision: u64,
    pub state: ResetState,
    pub revision: u64,
    pub updated_at: i64,
}

#[cfg(test)]
mod tests;

/// A provider reset that Kanto confirmed as consumed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UsedReset {
    pub operation_id: String,
    /// Unknown for spends recorded before the window scope was retained.
    pub kind: Option<SavedResetKind>,
    /// Unix seconds; the recorded provider dispatch time when available.
    pub used_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavedResetKind {
    Full,
    Session,
}

pub const RESET_HISTORY_PAGE_SIZE: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetHistoryCursor {
    pub used_at: i64,
    pub operation_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetHistoryRequest {
    pub provider_id: String,
    pub account_id: String,
    pub before: Option<ResetHistoryCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResetHistoryPage {
    pub resets: Vec<UsedReset>,
    pub next_before: Option<ResetHistoryCursor>,
}
