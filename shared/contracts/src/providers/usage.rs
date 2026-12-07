//! Independently optional subscription and PAYG observations.
use serde::{Deserialize, Serialize};

/// Safe request history/reporting vocabulary. Existing cached usage stays unchanged.
pub mod reporting;
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderUsage {
    pub subscription_quota: super::quota::Status,
    pub payg: super::payg::Status,
}
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProviderUsageView {
    pub provider_id: String,
    pub account_id: String,
    #[serde(flatten)]
    pub usage: ProviderUsage,
    pub cached_at: i64,
}

#[cfg(test)]
mod serialization_tests {
    use super::*;
    #[test]
    fn usage_view_keeps_subscription_and_payg_as_sibling_fields() {
        let value = serde_json::to_value(ProviderUsageView {
            provider_id: "p".into(),
            account_id: "a".into(),
            usage: ProviderUsage {
                subscription_quota: crate::providers::quota::Status::Unavailable,
                payg: crate::providers::payg::Status::Unavailable,
            },
            cached_at: 1,
        })
        .unwrap();
        assert_eq!(value["subscription_quota"]["status"], "unavailable");
        assert_eq!(value["payg"]["status"], "unavailable");
        assert!(value.get("quota").is_none());
        assert!(value.get("usage").is_none());
    }
}
