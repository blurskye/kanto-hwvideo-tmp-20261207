use super::*;
use kanto_contracts::providers::usage::reporting::DailyProviderCosts;

#[tokio::test]
async fn daily_costs_are_authenticated_and_do_not_fabricate_observations() {
    let (_root, store, app) = app().await;
    let now = crate::auth::http::now().unwrap();
    let token = store
        .identity()
        .issue_session("owner", now)
        .await
        .unwrap()
        .token;
    let path = "/api/provider/usage/daily-costs";
    let valid = r#"{"query":{"from":0,"until":86400,"utc_offset_minutes":0}}"#;
    let response = app
        .clone()
        .oneshot(request(path, "POST", None, valid))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = app
        .clone()
        .oneshot(request(path, "POST", Some(&token), valid))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let report: DailyProviderCosts =
        serde_json::from_slice(&to_bytes(response.into_body(), 4096).await.unwrap()).unwrap();
    assert!(report.rows.is_empty());
    assert!(!report.truncated);

    let invalid = r#"{"query":{"from":1,"until":1,"utc_offset_minutes":0}}"#;
    let response = app
        .oneshot(request(path, "POST", Some(&token), invalid))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
}
