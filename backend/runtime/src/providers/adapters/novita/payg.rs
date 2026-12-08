//! Novita documented billing-balance response normalization.

use crate::providers::payg::{finite_number, Balance, Snapshot};
use serde_json::Value;

const BILLING_UNITS_PER_USD: f64 = 10_000.0;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    let available = amount(raw, "availableBalance")
        .ok_or_else(|| anyhow::anyhow!("Novita balance response has no availableBalance"))?;
    Ok(Snapshot {
        balances: vec![Balance {
            id: "available".to_owned(),
            label: "available balance".to_owned(),
            currency: "USD".to_owned(),
            available,
            cash: amount(raw, "cashBalance"),
            granted: None,
            credit_limit: amount(raw, "creditLimit"),
            outstanding: amount(raw, "outstandingInvoices"),
        }],
        ..Snapshot::default()
    })
}

fn amount(raw: &Value, key: &str) -> Option<f64> {
    raw.get(key)
        .and_then(finite_number)
        .map(|value| value / BILLING_UNITS_PER_USD)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn converts_documented_ten_thousandth_usd_units() {
        let snapshot = parse(&json!({
            "availableBalance": "125000",
            "cashBalance": "100000",
            "creditLimit": "50000",
            "outstandingInvoices": "2500"
        }))
        .unwrap();
        let balance = &snapshot.balances[0];
        assert_eq!(balance.available, 12.5);
        assert_eq!(balance.cash, Some(10.0));
        assert_eq!(balance.credit_limit, Some(5.0));
        assert_eq!(balance.outstanding, Some(0.25));
    }
}
