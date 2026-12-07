use super::*;

#[tokio::test]
async fn unknown_costs_stay_unknown_after_later_priced_turns() {
    let fixture = crate::storage::db::test_support::Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, "usage-run", 1, "{}")
        .await
        .unwrap();
    for (input, price, expected_input, accumulated) in [
        (Some(1.0), 1.0, Some(1.0), 1.0),
        (None, 2.0, None, 3.0),
        (Some(4.0), 4.0, None, 7.0),
    ] {
        let pricing = ModelPricing {
            input,
            output: Some(price),
            cache_read: Some(price),
            cache_write: Some(price),
            ..Default::default()
        };
        persist_context_usage(
            &fixture.database,
            "usage-run",
            "fixture",
            "model",
            3_000_000,
            1_000_000,
            1_000_000,
            1_000_000,
            None,
            &pricing,
        )
        .await
        .unwrap();
        let usage = load_chat_context_usage(&fixture.database, 1)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(usage.input_cost, expected_input);
        assert_eq!(usage.output_cost, Some(accumulated));
        assert_eq!(usage.cache_read_cost, Some(accumulated));
        assert_eq!(usage.cache_write_cost, Some(accumulated));
    }
}

#[test]
fn catalog_pricing_separates_cost_types_and_cache_savings() {
    use kanto_contracts::providers::usage::reporting::{CostParts, Subset, Tokens};
    let pricing = ModelPricing {
        input: Some(4.0),
        output: Some(12.0),
        cache_read: Some(1.0),
        cache_write: Some(5.0),
    };
    let tokens = Tokens {
        input: Some(1_000),
        output: Some(100),
        cached_input: Some(600),
        cache_write: Some(100),
        cached_input_semantics: Subset::Included,
        cache_write_semantics: Subset::Included,
        ..Default::default()
    };
    assert_eq!(
        catalog_cost_parts(&tokens, &pricing),
        Some(CostParts {
            input: Some(1_200),
            cache_read: Some(600),
            cache_write: Some(500),
            output: Some(1_200),
            saved: Some(1_800),
        }),
    );
    let mut incomplete = tokens;
    incomplete.cached_input = None;
    let cost = catalog_cost_parts(&incomplete, &pricing).unwrap();
    assert!(cost.input.is_none() && cost.saved.is_none());
    assert_eq!(cost.output, Some(1_200));
}

#[test]
fn calculates_per_million_token_cost() {
    assert_eq!(token_cost(250_000, Some(2.0)), Some(0.5));
    assert_eq!(token_cost(0, None), Some(0.0));
    assert_eq!(token_cost(1, None), None);

    let model: kanto_contracts::providers::metadata::Model =
        serde_json::from_value(serde_json::json!({
            "id": "model",
            "name": "Model",
            "endpoint": "https://example.com/v1",
            "protocol": "OpenAiCompatible",
            "thinking_variants": [],
            "supports_forced_tool_choice": false,
            "metadata": {"cost": {"input": -1.0, "output": 1e308}},
        }))
        .unwrap();
    let pricing = model.pricing();
    assert_eq!(pricing.input, None);
    let scaled = token_cost(2, pricing.output).unwrap();
    assert!(scaled.is_finite() && (scaled / 2e302 - 1.0).abs() < 1e-12);
    assert_eq!(token_cost(2_000_000, pricing.output), None);
}
