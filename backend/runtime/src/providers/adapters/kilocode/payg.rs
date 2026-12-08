//! Kilo Gateway profile-balance normalization.
//!
//! The endpoint is used by Kilo's provider integrations but is not part of the
//! public gateway API reference, so parsing is intentionally narrow.

use crate::providers::payg::{finite_number, Balance, Snapshot};
use serde_json::Value;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    let available = raw
        .get("balance")
        .and_then(finite_number)
        .ok_or_else(|| anyhow::anyhow!("Kilo balance response has no numeric balance"))?;
    Ok(Snapshot {
        balances: vec![Balance {
            id: "available".to_owned(),
            label: "available balance".to_owned(),
            currency: "USD".to_owned(),
            available,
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
    fn accepts_only_the_observed_balance_field() {
        assert_eq!(parse(&json!({"balance":12.5})).unwrap().balances[0].available, 12.5);
        assert!(parse(&json!({"credits":12.5})).is_err());
    }
}
