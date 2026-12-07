use super::*;
#[test]
fn public_query_rejects_asserted_authority() {
    let query = UsageQuery {
        from: 1,
        until: 100,
        granularity: Granularity::Hour,
        utc_offset_minutes: 0,
        provider_id: None,
        account_id: None,
        pool_id: None,
        alias_id: None,
        model_id: None,
        project_id: None,
        agent_id: None,
        operation: None,
        origin: None,
        outcome: None,
        search: String::new(),
        cursor: None,
        page_size: 25,
    };
    let mut value = serde_json::to_value(&query).unwrap();
    assert_eq!(
        serde_json::from_value::<UsageQuery>(value.clone()).unwrap(),
        query
    );
    value["principal_id"] = serde_json::json!("administrator");
    assert!(serde_json::from_value::<UsageQuery>(value).is_err());
    let reset = RedeemReset {
        provider_id: "p".into(),
        account_id: "a".into(),
        operation_id: "id".into(),
        expected_quota_revision: 1,
    };
    let mut value = serde_json::to_value(&reset).unwrap();
    assert_eq!(
        serde_json::from_value::<RedeemReset>(value.clone()).unwrap(),
        reset
    );
    value["grants"] = serde_json::json!(["reset:any"]);
    assert!(serde_json::from_value::<RedeemReset>(value).is_err());
}
#[test]
fn optional_measurements_preserve_unknown_vs_reported_zero() {
    let unknown = serde_json::to_value(Tokens::default()).unwrap();
    assert!(unknown["input"].is_null());
    assert_eq!(unknown["cached_input_semantics"], "unknown");
    let zero = serde_json::to_value(Tokens {
        input: Some(0),
        ..Tokens::default()
    })
    .unwrap();
    assert_eq!(zero["input"], 0);
    assert!(zero["total"].is_null());
}
#[test]
fn legacy_cached_provider_usage_has_exact_unchanged_keys() {
    let usage = super::super::ProviderUsage {
        subscription_quota: crate::providers::quota::Status::Unavailable,
        payg: crate::providers::payg::Status::Unavailable,
    };
    assert_eq!(serde_json::to_string(&usage).unwrap(),"{\"subscription_quota\":{\"status\":\"unavailable\"},\"payg\":{\"status\":\"unavailable\"}}");
}
