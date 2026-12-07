//! DeepSeek `/user/balance` response normalization.

use crate::providers::payg::{finite_number, Balance, Snapshot};
use serde_json::Value;
use std::collections::HashSet;

pub(crate) fn parse(raw: &Value) -> anyhow::Result<Snapshot> {
    anyhow::ensure!(
        raw.get("is_available").and_then(Value::as_bool) == Some(true),
        "DeepSeek account balance is unavailable"
    );
    let entries = raw
        .get("balance_infos")
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow::anyhow!("DeepSeek balance response has no balance_infos array"))?;
    let mut currencies = HashSet::new();
    let balances = entries
        .iter()
        .filter_map(|entry| {
            let code = entry.get("currency")?.as_str()?.trim();
            if code.len() != 3 || !code.bytes().all(|byte| byte.is_ascii_alphabetic()) {
                return None;
            }
            let currency = code.to_ascii_uppercase();
            let amount = finite_number(entry.get("total_balance")?)?;
            if !currencies.insert(currency.clone()) {
                return None;
            }
            Some(Balance {
                id: format!("available-{}", currency.to_ascii_lowercase()),
                label: "available balance".to_owned(),
                currency,
                available: amount,
                granted: entry.get("granted_balance").and_then(finite_number),
                cash: entry.get("topped_up_balance").and_then(finite_number),
                credit_limit: None,
                outstanding: None,
            })
        })
        .collect::<Vec<_>>();
    if balances.is_empty() {
        anyhow::bail!("DeepSeek balance response has no usable balances")
    }
    Ok(Snapshot {
        balances,
        ..Snapshot::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_documented_balance_response() {
        let snapshot = parse(&json!({
            "is_available": true,
            "balance_infos": [{
                "currency": "CNY",
                "total_balance": "110.00",
                "granted_balance": "10.00",
                "topped_up_balance": "100.00"
            }]
        }))
        .unwrap();
        assert_eq!(snapshot.balances[0].currency, "CNY");
        assert_eq!(snapshot.balances[0].available, 110.0);
        assert_eq!(snapshot.balances[0].granted, Some(10.0));
        assert_eq!(snapshot.balances[0].cash, Some(100.0));
    }
}
