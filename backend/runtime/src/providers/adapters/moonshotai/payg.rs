//! Moonshot/Kimi Open Platform PAYG balance normalization.

use crate::providers::payg::{finite_number, Balance, Snapshot};
use serde_json::Value;

pub(crate) fn parse_usd(raw: &Value) -> anyhow::Result<Snapshot> {
    parse(raw, "USD")
}

pub(crate) fn parse_cny(raw: &Value) -> anyhow::Result<Snapshot> {
    parse(raw, "CNY")
}

fn parse(raw: &Value, currency: &str) -> anyhow::Result<Snapshot> {
    if raw.get("status").and_then(Value::as_bool) == Some(false) {
        anyhow::bail!("Moonshot balance response reported failure")
    }
    let data = raw.get("data").unwrap_or(raw);
    let available = data
        .get("available_balance")
        .or_else(|| data.get("total_balance"))
        .and_then(finite_number)
        .ok_or_else(|| anyhow::anyhow!("Moonshot balance response has no available balance"))?;
    Ok(Snapshot {
        balances: vec![Balance {
            id: "available".to_owned(),
            label: "available balance".to_owned(),
            currency: currency.to_owned(),
            available,
            cash: data.get("cash_balance").and_then(finite_number),
            granted: data
                .get("voucher_balance")
                .or_else(|| data.get("granted_balance"))
                .and_then(finite_number),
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
    fn parses_documented_kimi_open_platform_balance() {
        let snapshot = parse_cny(&json!({
            "code": 0,
            "data": {
                "available_balance": 49.58894,
                "voucher_balance": 46.58893,
                "cash_balance": 3.00001
            },
            "scode": "0x0",
            "status": true
        }))
        .unwrap();
        let balance = &snapshot.balances[0];
        assert_eq!(balance.currency, "CNY");
        assert_eq!(balance.available, 49.58894);
        assert_eq!(balance.granted, Some(46.58893));
        assert_eq!(balance.cash, Some(3.00001));
    }
}
