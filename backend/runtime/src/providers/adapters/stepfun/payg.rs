//! StepFun documented `/v1/accounts` PAYG balance normalization.

use crate::providers::payg::{finite_number, Balance, Snapshot};
use serde_json::Value;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    let available = raw
        .get("balance")
        .and_then(finite_number)
        .ok_or_else(|| anyhow::anyhow!("StepFun account response has no balance"))?;
    Ok(Snapshot {
        balances: vec![Balance {
            id: "available".to_owned(),
            label: match raw.get("type").and_then(Value::as_str) {
                Some("postpaid") => "available postpaid balance".to_owned(),
                _ => "available prepaid balance".to_owned(),
            },
            currency: "CNY".to_owned(),
            available,
            cash: raw.get("total_cash_balance").and_then(finite_number),
            granted: raw.get("total_voucher_balance").and_then(finite_number),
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
    fn parses_documented_account_response() {
        let snapshot = parse(&json!({
            "object":"account",
            "type":"prepaid",
            "balance":26.0,
            "total_cash_balance":0.0,
            "total_voucher_balance":26.0
        }))
        .unwrap();
        let balance = &snapshot.balances[0];
        assert_eq!(balance.available, 26.0);
        assert_eq!(balance.cash, Some(0.0));
        assert_eq!(balance.granted, Some(26.0));
    }
}
