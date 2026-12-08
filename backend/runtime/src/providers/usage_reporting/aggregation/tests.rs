use super::*;

#[test]
fn cost_parts_keep_unpriced_attempts_out_of_each_components_coverage() {
    let mut priced = attempt("one", "logical-one", "account");
    priced.cost_parts = Some(CostParts {
        input: Some(400),
        cache_read: Some(100),
        cache_write: Some(20),
        output: Some(800),
        saved: Some(300),
    });
    let unpriced = attempt("two", "logical-two", "account");
    let stats = statistics(&[&priced, &unpriced]);
    assert_eq!(stats.cost_parts.input.value, Some(400));
    assert_eq!(stats.cost_parts.cache_read.value, Some(100));
    assert_eq!(stats.cost_parts.cache_write.value, Some(20));
    assert_eq!(stats.cost_parts.output.value, Some(800));
    assert_eq!(
        stats.cost_parts.saved,
        Measurement {
            value: Some(300),
            reported: 1,
            attempts: 2
        }
    );
}
use crate::storage::db::queries::providers::usage_reporting::tests::{attempt, query};
#[test]
fn logical_vs_attempts_subsets_unknown_coverage_currencies_and_cost_bases() {
    let mut a = attempt("a", "logical", "account-a");
    a.outcome = Outcome::Succeeded;
    a.tokens = Tokens {
        input: Some(100),
        output: Some(20),
        cached_input: Some(50),
        reasoning: Some(8),
        cached_input_semantics: Subset::Included,
        reasoning_semantics: Subset::Included,
        ..Tokens::default()
    };
    a.duration_ms = Some(25);
    a.first_token_ms = Some(4);
    a.costs = vec![Cost {
        millionths: 100,
        currency: "USD".into(),
        basis: CostBasis::ProviderBilled,
        source: "provider".into(),
        price_version: None,
        priced_at: None,
    }];
    let mut b = attempt("b", "logical", "account-b");
    b.outcome = Outcome::Unknown;
    b.failover_reason = Some("confirmed_rejection".into());
    b.costs = vec![Cost {
        millionths: 200,
        currency: "EUR".into(),
        basis: CostBasis::EstimatedApi,
        source: "price".into(),
        price_version: Some("v1".into()),
        priced_at: Some(100),
    }];
    let s = statistics(&[&a, &b]);
    assert_eq!(s.logical_requests, 1);
    assert_eq!(s.physical_attempts, 2);
    assert_eq!(s.total_tokens.value, Some(120));
    assert_eq!(s.total_tokens.reported, 1);
    assert_eq!(s.total_tokens.attempts, 2);
    assert_eq!(s.cached_input.value, Some(50));
    assert_eq!(s.costs.len(), 2);
    assert_eq!(s.duration_p95_ms, Some(25));
    assert_eq!(s.duration_reported, 1);
    assert_eq!(s.unknown, 1);
    a.tokens.cached_input_semantics = Subset::Unknown;
    assert_eq!(total(&a.tokens), None);
    a.tokens.total = Some(120);
    assert_eq!(total(&a.tokens), Some(120));
}
#[test]
fn absent_measurements_and_unobserved_buckets_are_gaps_not_zero() {
    let a = attempt("a", "logical", "account-a");
    let report = report(query(), &[a], 1000, Some(100), false);
    assert_eq!(report.buckets.len(), 1);
    assert_eq!(report.summary.total_tokens.value, None);
    assert!(report.summary.costs.is_empty());
    let empty = report.query.clone();
    let report = super::report(empty, &[], 1000, None, false);
    assert!(report.buckets.is_empty());
    assert_eq!(report.collection_started_at, None);
}
#[test]
fn daily_costs_group_by_local_day_provider_currency_and_basis_without_fabricating_zeroes() {
    let mut a = attempt("a", "logical-a", "account-a");
    a.logical_started_at = 82_799;
    a.route.provider_id = "provider-a".into();
    a.costs = vec![Cost {
        millionths: 100,
        currency: "USD".into(),
        basis: CostBasis::ProviderBilled,
        source: "bill".into(),
        price_version: None,
        priced_at: None,
    }];
    let mut b = a.clone();
    b.logical_started_at = 82_800;
    b.costs[0].basis = CostBasis::EstimatedApi;
    let mut c = b.clone();
    c.route.provider_id = "provider-b".into();
    c.costs.clear();

    let report = daily_provider_costs(
        DailyProviderCostQuery {
            from: 0,
            until: 90_000,
            utc_offset_minutes: 60,
        },
        &[b, c, a],
        90_000,
        Some(1),
        true,
    );
    assert!(report.truncated);
    assert_eq!(report.rows.len(), 3);
    assert_eq!(report.rows[0].starts_at, -3600);
    assert_eq!(report.rows[0].costs[0].basis, CostBasis::ProviderBilled);
    assert_eq!(report.rows[1].starts_at, 82_800);
    assert_eq!(report.rows[1].costs[0].basis, CostBasis::EstimatedApi);
    assert_eq!(report.rows[2].provider_id, "provider-b");
    assert!(report.rows[2].costs.is_empty());
}

#[test]
fn cost_bases_never_sum_subscription_equivalent_into_money_spent() {
    let mut a = attempt("a", "logical", "account-a");
    a.costs = vec![
        Cost {
            millionths: 10,
            currency: "USD".into(),
            basis: CostBasis::ProviderBilled,
            source: "bill".into(),
            price_version: None,
            priced_at: None,
        },
        Cost {
            millionths: 30,
            currency: "USD".into(),
            basis: CostBasis::SubscriptionApiEquivalent,
            source: "price".into(),
            price_version: Some("v1".into()),
            priced_at: Some(100),
        },
    ];
    let costs = statistics(&[&a]).costs;
    assert_eq!(
        costs
            .iter()
            .map(|cost| (cost.currency.as_str(), cost.basis, cost.millionths))
            .collect::<BTreeSet<_>>(),
        BTreeSet::from([
            ("USD", CostBasis::ProviderBilled, 10),
            ("USD", CostBasis::SubscriptionApiEquivalent, 30),
        ])
    );
    assert_eq!(costs.len(), 2);
}
