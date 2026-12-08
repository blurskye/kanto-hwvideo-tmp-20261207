//! Provider-neutral pay-as-you-go accounting contract.
//!
//! PAYG data is monetary account state, not a subscription allowance. Provider
//! adapters normalize balances and observed spend here so the API and UI never
//! present currency as a resettable quota window.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "status", content = "data", rename_all = "snake_case")]
pub enum Status {
    Available(Snapshot),
    Unavailable,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Snapshot {
    /// Provider-native credits without a monetary denomination, kept separate from money.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unpriced_credit_quantity: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub balances: Vec<Balance>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub spend: Vec<Spend>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub budgets: Vec<Budget>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Balance {
    pub id: String,
    pub label: String,
    pub currency: String,
    /// Funds currently available for future requests.
    pub available: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cash: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub granted: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credit_limit: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outstanding: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Budget {
    pub id: String,
    pub label: String,
    pub currency: String,
    pub limit: f64,
    pub used: f64,
    pub remaining: f64,
    pub period: SpendPeriod,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Spend {
    pub id: String,
    pub label: String,
    pub currency: String,
    pub amount: f64,
    pub period: SpendPeriod,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SpendPeriod {
    Lifetime,
    Daily,
    Weekly,
    Monthly,
    BillingCycle,
    Unknown,
}
