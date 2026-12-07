//! Provider-neutral pay-as-you-go accounting contract.
//!
//! PAYG data is monetary account state, not a subscription allowance. Provider
//! adapters normalize balances and observed spend here so the API and UI never
//! present currency as a resettable quota window.

pub use kanto_contracts::providers::payg::*;

pub fn finite_number(value: &serde_json::Value) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str()?.parse::<f64>().ok())
        .filter(|number| number.is_finite())
}
