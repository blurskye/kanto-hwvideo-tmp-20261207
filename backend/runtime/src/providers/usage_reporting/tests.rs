use super::*;
use crate::storage::db::queries::providers::usage_reporting::tests::{
    attempt, attempt_stored, database, query,
};
#[tokio::test]
async fn responses_zero_cache_counters_keep_total_token_coverage() {
    use crate::providers::protocols::{ProtocolStreamParser, ProviderStreamParser};
    use kanto_contracts::providers::{catalog::ModelProtocol, wire::ChatStreamEvent};
    let mut parser = ProtocolStreamParser::new(ModelProtocol::OpenAiResponses, vec![]);
    let events = parser
        .push(&format!(
            "data: {}\n\n",
            serde_json::json!({
                "type":"response.completed", "response":{"usage":{
                    "input_tokens":100, "output_tokens":20,
                    "input_tokens_details":{"cached_tokens":0}
                }}
            })
        ))
        .unwrap();
    let db = database().await;
    let service = UsageReporting::new(db);
    let mut row = attempt("zero-cache", "zero-cache", "account-a");
    service
        .record_attempt(&AttemptObservation {
            principal_id: "owner".into(),
            attempt: row.clone(),
        })
        .await
        .unwrap();
    row.revision = 1;
    row.outcome = Outcome::Succeeded;
    row.tokens.source = "OpenAI Responses usage".into();
    for event in events {
        if let ChatStreamEvent::Usage {
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
        } = event
        {
            row.tokens.input = input_tokens;
            row.tokens.output = output_tokens;
            row.tokens.cached_input = cache_read_tokens;
            row.tokens.cache_write = cache_write_tokens;
        }
    }
    assert_eq!(row.tokens.cached_input, Some(0));
    assert_eq!(row.tokens.cached_input_semantics, Subset::Unknown);
    service
        .settle_attempt(
            &AttemptObservation {
                principal_id: "owner".into(),
                attempt: row,
            },
            0,
        )
        .await
        .unwrap();
    let report = service.report("owner", query()).await.unwrap();
    assert_eq!(report.summary.total_tokens.value, Some(120));
    assert_eq!(report.summary.total_tokens.reported, 1);
}

#[tokio::test]
async fn late_usage_updates_cancelled_attempt_once_without_rewriting_outcome_or_route() {
    let db = database().await;
    let service = UsageReporting::new(db.clone());
    let mut observation = AttemptObservation {
        principal_id: "owner".into(),
        attempt: attempt("a", "logical", "account-a"),
    };
    service.record_attempt(&observation).await.unwrap();
    observation.attempt.revision = 1;
    observation.attempt.outcome = Outcome::Cancelled;
    service.settle_attempt(&observation, 0).await.unwrap();
    observation.attempt.revision = 2;
    observation.attempt.tokens.input = Some(100);
    observation.attempt.tokens.output = Some(20);
    observation.attempt.tokens.source = "fixture".into();
    service.settle_attempt(&observation, 1).await.unwrap();
    service.settle_attempt(&observation, 1).await.unwrap();
    let report = service.report("owner", query()).await.unwrap();
    assert_eq!(report.summary.physical_attempts, 1);
    assert_eq!(report.summary.cancelled, 1);
    assert_eq!(report.summary.total_tokens.value, Some(120));
    observation.attempt.revision = 3;
    observation.attempt.route.account_id = "account-b".into();
    assert!(service.settle_attempt(&observation, 2).await.is_err());
}
#[tokio::test]
async fn disabled_principal_cannot_inspect_but_received_settlement_still_persists() {
    let db = database().await;
    let service = UsageReporting::new(db.clone());
    let mut observation = AttemptObservation {
        principal_id: "owner".into(),
        attempt: attempt("a", "a", "account-a"),
    };
    service.record_attempt(&observation).await.unwrap();
    crate::storage::db::queries::settings_fixtures::disable_principal(&db, "owner").await;
    assert!(service.report("owner", query()).await.is_err());
    observation.attempt.revision = 1;
    observation.attempt.outcome = Outcome::Unknown;
    service.settle_attempt(&observation, 0).await.unwrap();
    let stored = attempt_stored(&db, "owner", "a").await.unwrap().unwrap();
    assert_eq!(stored.revision, 1);
    assert_eq!(stored.outcome, Outcome::Unknown);
}
#[tokio::test]
async fn reporting_keeps_exact_unicode_crlf_label_bytes() {
    let db = database().await;
    let service = UsageReporting::new(db);
    let mut row = attempt("unicode", "logical", "account-a");
    row.route.account_label = "λ漢字e\u{301}\r\n\n".into();
    service
        .record_attempt(&AttemptObservation {
            principal_id: "owner".into(),
            attempt: row.clone(),
        })
        .await
        .unwrap();
    let page = service.requests("owner", query()).await.unwrap();
    assert_eq!(
        page.requests[0].attempts[0].route.account_label.as_bytes(),
        row.route.account_label.as_bytes()
    );
}
#[tokio::test]
async fn codex_credit_projection_is_not_usd_and_stored_bytes_are_unchanged() {
    let db = database().await;
    let payload = serde_json::json!({
        "models": [],
        "usage": {
            "subscription_quota": {"status": "unavailable"},
            "payg": {"status": "available", "data": {"unpriced_credit_quantity": 5.39}}
        },
        "cached_at": 100
    })
    .to_string();
    crate::storage::db::queries::settings_fixtures::set_account_provider(
        &db,
        "account-a",
        "openai",
    )
    .await;
    crate::storage::db::queries::settings_fixtures::set_observation(&db, "account-a", &payload)
        .await;
    let rows = UsageReporting::new(db.clone())
        .accounts("owner")
        .await
        .unwrap();
    let row = rows.iter().find(|a| a.account_id == "account-a").unwrap();
    assert_eq!(row.unpriced_credit_quantity, Some(5.39));
    assert_eq!(
        row.cached_usage.as_ref().unwrap().usage.payg,
        kanto_contracts::providers::payg::Status::Unavailable
    );
    let stored =
        crate::storage::db::queries::settings_fixtures::observation(&db, "account-a").await;
    assert_eq!(stored.as_bytes(), payload.as_bytes());
}
#[test]
fn query_bounds_fail_closed() {
    let mut q = query();
    q.until = q.from;
    assert!(validate_query(&q).is_err());
    q.until = 91 * 86400;
    assert!(validate_query(&q).is_err());
}
