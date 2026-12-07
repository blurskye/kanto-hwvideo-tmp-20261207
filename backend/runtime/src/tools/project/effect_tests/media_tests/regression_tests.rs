use super::*;
use crate::providers::usage_reporting::UsageReporting;
use kanto_contracts::providers::usage::reporting::{Origin, Outcome};

async fn operation_id(project: &TestProject) -> String {
    sqlx::query_scalar("select operation_id from media_operations")
        .fetch_one(project.fixture.database.sqlite_pool().unwrap())
        .await
        .unwrap()
}

fn usage_query() -> kanto_contracts::providers::usage::reporting::UsageQuery {
    let mut query = crate::storage::db::queries::providers::usage_reporting::tests::query();
    let now = crate::providers::usage_reporting::now();
    query.from = now - 60;
    query.until = now + 60;
    query.account_id = Some(ACCOUNT.into());
    query.operation = Some("image_generation".into());
    query.page_size = 100;
    query
}

#[tokio::test]
async fn codex_generation_is_available_but_edit_is_refused_before_acceptance() {
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let choices = crate::providers::operations::media::choices(
        &project.fixture.database,
        project.caller.principal(),
    )
    .await
    .unwrap();
    let image = choices
        .choices
        .iter()
        .find(|choice| choice.kind == MediaKind::Image)
        .unwrap();
    assert!(image.available);
    assert!(!image.supports_image_edit);
    let result = Attempt::try_admit(
        &project,
        MediaBody::ImageEdit {
            prompt: "change it".into(),
            input: MediaInput {
                attachment_id: "image".into(),
                sha256: "0".repeat(64),
            },
            mask: None,
            options: Default::default(),
        },
    )
    .await;
    assert!(matches!(result, Err(Failure::Unsupported)));
    assert_eq!(
        count(&project, "select count(*) from media_operations").await,
        0
    );
    assert_eq!(
        count(&project, "select count(*) from provider_route_reservations").await,
        0
    );
    assert!(peer.requests().is_empty());
    assert!(tool(&project, generate_auto("an image")).await.ok);
}

#[tokio::test]
async fn foreground_and_tool_media_are_reported_with_measured_usage_after_reload() {
    let peer = Peer::start(
        "200 OK",
        json!({
            "data": [{"b64_json": STANDARD.encode(png(1, 1))}],
            "usage": {"input_tokens": 10, "output_tokens": 20, "total_tokens": 30}
        })
        .to_string(),
    )
    .await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let attempt = Attempt::admit(&project).await;
    let id = operation_id(&project).await;
    let completed = attempt.run(Arc::new(Sends::default())).await.unwrap();
    assert_eq!(completed.state, MediaState::Completed);
    assert!(tool(&project, generate_auto("an image")).await.ok);
    let service = UsageReporting::new(project.fixture.database.clone());
    let page = service.requests("owner", usage_query()).await.unwrap();
    assert_eq!(page.requests.len(), 2);
    for request in &page.requests {
        assert_eq!(request.attempts.len(), 1);
        let attempt = &request.attempts[0];
        assert_eq!(attempt.outcome, Outcome::Succeeded);
        assert_eq!(attempt.tokens.input, Some(10));
        assert_eq!(attempt.tokens.output, Some(20));
        assert_eq!(attempt.tokens.total, Some(30));
        assert!(attempt.costs.is_empty());
        assert_eq!(attempt.route.account_id, ACCOUNT);
        assert_eq!(
            attempt.origin,
            if request.id == id {
                Origin::Other
            } else {
                Origin::Tool
            }
        );
    }
    let report = UsageReporting::new(project.fixture.database.clone())
        .report("owner", usage_query())
        .await
        .unwrap();
    assert_eq!(report.summary.physical_attempts, 2);
    assert_eq!(report.summary.total_tokens.value, Some(60));
}

#[tokio::test]
async fn authentication_and_quota_errors_survive_public_operation_readback() {
    for (status, expected) in [
        ("401 Unauthorized", Failure::Authentication),
        ("403 Forbidden", Failure::Authentication),
        ("429 Too Many Requests", Failure::RateLimited),
    ] {
        let peer = Peer::start(
            status,
            json!({"error": "private provider body"}).to_string(),
        )
        .await;
        let project = ready(AccessScope::FullAccess, &peer.url).await;
        let attempt = Attempt::admit(&project).await;
        let media = attempt.media.clone();
        let principal = attempt.principal.clone();
        let result = attempt.run(Arc::new(Sends::default())).await.unwrap();
        assert_eq!(result.state, MediaState::Failed);
        let reloaded = media
            .inspect(&principal, &result.operation_id)
            .await
            .unwrap();
        assert_eq!(
            reloaded.explanation.as_deref(),
            Some(expected.to_string().as_str())
        );
        assert_eq!(peer.requests().len(), 1);
    }
}

#[tokio::test]
async fn normalized_transcript_larger_than_wire_limit_remains_readable() {
    use kanto_contracts::media_settings::{TranscriptSegment, TranscriptionResult};
    let peer = Peer::start("200 OK", image_reply()).await;
    let project = ready(AccessScope::FullAccess, &peer.url).await;
    let attempt = Attempt::admit(&project).await;
    let mut view = attempt
        .media
        .inspect(&attempt.principal, &operation_id(&project).await)
        .await
        .unwrap();
    let transcript = TranscriptionResult {
        text: "x".repeat(524_288),
        segments: (0..10_000)
            .map(|_| TranscriptSegment {
                start_ms: 1000,
                end_ms: 1000,
                text: "x".repeat(11),
            })
            .collect(),
    };
    assert!(serde_json::to_vec(&transcript).unwrap().len() > 1024 * 1024);
    crate::providers::operations::media::write_state(
        &project.fixture.database,
        "owner",
        &mut view,
        MediaState::Completed,
        Some(&transcript),
        false,
    )
    .await
    .unwrap();
    assert_eq!(
        attempt
            .media
            .inspect(&attempt.principal, &view.operation_id)
            .await
            .unwrap()
            .state,
        MediaState::Completed
    );
    assert!(
        attempt
            .media
            .transcript(&attempt.principal, &view.operation_id)
            .await
            .unwrap()
            == transcript
    );
}
