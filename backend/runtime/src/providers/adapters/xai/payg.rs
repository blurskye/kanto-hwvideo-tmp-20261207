//! xAI inference-key prepaid credit normalization.
//!
//! `api.x.ai/v1/billing/credits` is used by current account-balance clients but
//! is not in xAI's public inference API reference. The documented Management API
//! uses a different credential and is therefore not called by this adapter.

use crate::providers::payg::{finite_number, Balance, Snapshot};
use serde_json::Value;

const CENTS_PER_USD: f64 = 100.0;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    let cents = raw
        .pointer("/total/val")
        .and_then(finite_number)
        .ok_or_else(|| anyhow::anyhow!("xAI credit response has no total.val"))?;
    Ok(Snapshot {
        balances: vec![Balance {
            id: "prepaid".to_owned(),
            label: "prepaid credits".to_owned(),
            currency: "USD".to_owned(),
            available: cents / CENTS_PER_USD,
            cash: None,
            granted: None,
            credit_limit: None,
            outstanding: None,
        }],
        ..Snapshot::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn converts_observed_cent_units() {
        assert_eq!(
            parse(&json!({"total":{"val":"1250"}})).unwrap().balances[0].available,
            12.5
        );
    }
}
