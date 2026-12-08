use super::*;
use crate::in_process::{InProcessBody, InProcessConnection};
use kanto_contracts::projects::language::{ByteRange, SyntaxSpan, SyntaxSupport};
use std::{cell::RefCell, rc::Rc};
fn request() -> CapturedSyntaxRequest {
    CapturedSyntaxRequest {
        runtime_id: "r".into(),
        client_epoch: "history-epoch".into(),
        evidence: CapturedEvidence {
            chat_id: 7,
            message_id: 42,
            file: EvidenceFile::Presentation,
            side: EvidenceSide::After,
            presentation_revision: "a".repeat(64),
            source_digest: "b".repeat(64),
            source_bytes: 6,
        },
        range: ByteRange { start: 0, end: 6 },
    }
}
fn view(request: CapturedSyntaxRequest) -> CapturedSyntaxView {
    CapturedSyntaxView {
        request,
        language: "rust".into(),
        support: SyntaxSupport::TreeSitter,
        queried_text: "é🙂".into(),
        highlights: vec![],
    }
}
#[test]
fn exact_byte_digest_matches_standard_sha256_vectors() {
    assert_eq!(
        source_digest(""),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        source_digest("abc"),
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    assert_ne!(source_digest("中文🙂\r\n"), source_digest("中文🙂\n"));
}
#[tokio::test]
async fn exact_route_envelope_invalid_requests_and_authority_errors() {
    let calls = Rc::new(RefCell::new(Vec::new()));
    let captured = calls.clone();
    let connection = InProcessConnection::from_dispatch(move |path, body, streaming| {
        captured
            .borrow_mut()
            .push((path.to_owned(), body, streaming));
        Box::pin(async { Err(ClientError::Forbidden) })
    });
    let mut bad = request();
    bad.range.end = 7;
    assert_eq!(
        connection.captured_tool_syntax(bad).await,
        Err(ClientError::InvalidRequest)
    );
    assert!(calls.borrow().is_empty());
    let request = request();
    assert_eq!(
        connection.captured_tool_syntax(request.clone()).await,
        Err(ClientError::Forbidden)
    );
    assert_eq!(
        *calls.borrow(),
        vec![(
            "/api/conversations/captured-syntax".into(),
            serde_json::json!({"request": request}),
            false
        )]
    );
}
#[tokio::test]
async fn mismatched_identity_side_range_and_invalid_spans_are_not_accepted() {
    let original = request();
    let good = view(original.clone());
    let mut bad_id = good.clone();
    bad_id.request.evidence.message_id = 43;
    let mut bad_side = good.clone();
    bad_side.request.evidence.side = EvidenceSide::Before;
    let mut bad_range = good.clone();
    bad_range.request.range.start = 1;
    let mut bad_utf8 = good.clone();
    bad_utf8.highlights.push(SyntaxSpan {
        range: ByteRange { start: 1, end: 2 },
        capture: "string".into(),
    });
    for reply in [bad_id, bad_side, bad_range, bad_utf8] {
        let bytes = serde_json::to_vec(&reply).unwrap();
        let connection = InProcessConnection::from_dispatch(move |_, _, _| {
            let bytes = bytes.clone();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        assert_eq!(
            connection.captured_tool_syntax(original.clone()).await,
            Err(ClientError::Incompatible)
        );
    }
    let bytes = serde_json::to_vec(&good).unwrap();
    let connection = InProcessConnection::from_dispatch(move |_, _, _| {
        let bytes = bytes.clone();
        Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
    });
    assert_eq!(
        connection.captured_tool_syntax(original).await.unwrap(),
        good
    );
}
