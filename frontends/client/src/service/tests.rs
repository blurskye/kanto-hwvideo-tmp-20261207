use super::*;
use dioxus::fullstack::{encode_stream_frame, JsonEncoding};
use kanto_contracts::runs::AgentEvent;
use std::collections::VecDeque;

struct Chunks(VecDeque<Result<Vec<u8>, ClientError>>);
impl Body for Chunks {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        self.0.pop_front().transpose()
    }
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(value) => value,
        _ => panic!("fixture is synchronous"),
    }
}
fn event(sequence: i64, size: usize) -> SequencedAgentEvent {
    SequencedAgentEvent {
        sequence,
        event: AgentEvent::AssistantDelta {
            text: "x".repeat(size),
        },
    }
}
fn frame(event: &SequencedAgentEvent) -> Vec<u8> {
    encode_stream_frame::<_, JsonEncoding>(event)
        .unwrap()
        .to_vec()
}
#[test]
fn headers_payloads_and_coalesced_frames_have_identical_semantics() {
    let expected = [event(1, 1), event(2, 300), event(3, 70000)];
    let bytes = expected.iter().flat_map(frame).collect::<Vec<_>>();
    for chunk_size in [1, 2, 3, 4, 9, 10, 11, 17, 1024, bytes.len()] {
        let mut stream = FramedEvents::new(
            Chunks(bytes.chunks(chunk_size).map(|c| Ok(c.to_vec())).collect()),
            0,
        );
        for item in &expected {
            assert_eq!(ready(stream.next()).unwrap().as_ref(), Some(item));
        }
        assert_eq!(ready(stream.next()), Ok(None));
    }
    let expected = [
        event(1, MAX_RESPONSE / 2),
        event(2, MAX_RESPONSE / 2),
        event(3, MAX_RESPONSE / 2),
    ];
    let bytes = expected.iter().flat_map(frame).collect::<Vec<_>>();
    assert!(bytes.len() > MAX_RESPONSE);
    let mut stream = FramedEvents::new(Chunks(VecDeque::from([Ok(bytes)])), 0);
    for item in expected {
        assert_eq!(ready(stream.next()).unwrap(), Some(item));
    }
    assert_eq!(ready(stream.next()), Ok(None));
}
#[test]
fn malformed_truncated_and_disconnected_streams_do_not_complete_runs() {
    let good = frame(&event(1, 300));
    for cut in [1, 2, 3, 4, 5, good.len() - 1] {
        let mut stream = FramedEvents::new(Chunks(VecDeque::from([Ok(good[..cut].to_vec())])), 0);
        assert_eq!(ready(stream.next()), Err(ClientError::InvalidResponse));
        assert_eq!(ready(stream.next()), Ok(None));
    }
    for bytes in [
        vec![0x02, 0],
        vec![0x81, 0],
        vec![0x82, 0x80],
        vec![0x82, 126, 0, 1],
        vec![0x82, 127, 0, 0, 0, 0, 0, 0, 0, 1],
    ] {
        let mut stream = FramedEvents::new(Chunks(VecDeque::from([Ok(bytes)])), 0);
        assert_eq!(ready(stream.next()), Err(ClientError::InvalidResponse));
    }
    let mut bytes = vec![0x82, 127];
    bytes.extend_from_slice(&((MAX_RESPONSE as u64) + 1).to_be_bytes());
    let mut stream = FramedEvents::new(Chunks(VecDeque::from([Ok(bytes)])), 0);
    assert_eq!(ready(stream.next()), Err(ClientError::ResponseTooLarge));
    let mut stream = FramedEvents::new(
        Chunks(VecDeque::from([
            Ok(good[..4].to_vec()),
            Err(ClientError::Offline),
        ])),
        0,
    );
    assert_eq!(ready(stream.next()), Err(ClientError::Offline));

    // A resumed stream may not repeat or skip a sequence, and a failed frame
    // must leave the last accepted cursor intact.
    for sequence in [8, 10] {
        let bytes = [event(8, 3), event(sequence, 3), event(9, 3)]
            .iter()
            .flat_map(frame)
            .collect();
        let mut stream = FramedEvents::new(Chunks(VecDeque::from([Ok(bytes)])), 7);
        assert_eq!(ready(stream.next()), Ok(Some(event(8, 3))));
        assert_eq!(ready(stream.next()), Err(ClientError::InvalidResponse));
        assert_eq!(stream.after_sequence, 8);
        assert_eq!(ready(stream.next()), Ok(None));
    }
}

#[test]
fn a_refused_input_keeps_the_sentence_its_body_names() {
    let body = r#"{"message":"error running server function: This folder is not a Git repository. (details: None)","code":400,"data":{"ServerError":{"message":"This folder is not a Git repository.","code":400}}}"#;
    let mut chunks = Chunks(VecDeque::from([Ok(body.as_bytes().to_vec())]));
    assert_eq!(
        ready(check_response_body(
            400,
            Some("application/json"),
            false,
            &mut chunks
        )),
        Err(ClientError::Refused {
            status: 400,
            message: "This folder is not a Git repository.".into(),
        })
    );
}

#[test]
fn a_provider_sign_in_refusal_preserves_the_selected_account() {
    use crate::connection::ProviderSignInRequired;
    let payload = br#"{"kind":"provider_sign_in_required","provider_id":"openai","account_id":"codex","provider_label":"OpenAI"}"#;
    let mut chunks = Chunks(VecDeque::from([Ok(payload.to_vec())]));
    let error = ready(check_response_body(
        422,
        Some("application/json"),
        false,
        &mut chunks,
    ))
    .unwrap_err();
    assert_eq!(
        error,
        ClientError::ProviderSignInRequired(ProviderSignInRequired {
            provider_id: "openai".into(),
            account_id: "codex".into(),
            provider_label: "OpenAI".into(),
            saved: None,
        }),
    );
    assert!(error.definitely_rejected());
    assert_eq!(error.to_string(), "Sign in to OpenAI again");
    let payload = br#"{"kind":"provider_sign_in_required","provider_id":"openai","account_id":"codex","provider_label":"OpenAI","saved":{"chat_id":7,"message_id":9}}"#;
    let mut chunks = Chunks(VecDeque::from([Ok(payload.to_vec())]));
    match ready(check_response_body(
        422,
        Some("application/json"),
        false,
        &mut chunks,
    )) {
        Err(ClientError::ProviderSignInRequired(refusal)) => assert_eq!(
            refusal.saved,
            Some(kanto_contracts::runs::submissions::UnsentMessage {
                chat_id: 7,
                message_id: 9
            }),
            "the kept message's place travels with the refusal"
        ),
        other => panic!("expected a sign-in refusal, got {:?}", other.err()),
    }
}

#[test]
fn a_refusal_without_a_runtime_sentence_stays_invalid_request() {
    let mut chunks = Chunks(VecDeque::from([Ok(b"<html>bad request</html>".to_vec())]));
    assert_eq!(
        ready(check_response_body(
            422,
            Some("text/html"),
            false,
            &mut chunks
        )),
        Err(ClientError::InvalidRequest)
    );
}

#[test]
fn other_statuses_keep_their_typed_errors_without_reading_the_body() {
    struct UnreadBody;
    impl Body for UnreadBody {
        async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
            panic!("only refusal responses may read the body");
        }
    }
    let mut chunks = UnreadBody;
    assert_eq!(
        ready(check_response_body(
            409,
            Some("application/json"),
            false,
            &mut chunks
        )),
        Err(ClientError::Conflict)
    );
    assert_eq!(
        ready(check_response_body(
            500,
            Some("application/json"),
            false,
            &mut chunks
        )),
        Err(ClientError::Rejected(500))
    );
}

#[test]
fn a_reply_with_no_content_needs_no_type() {
    let mut chunks = Chunks(VecDeque::new());
    assert_eq!(
        ready(check_response_body(204, None, false, &mut chunks)),
        Ok(())
    );
    assert_eq!(
        ready(check_response_body(200, None, false, &mut chunks)),
        Err(ClientError::InvalidResponse)
    );
}
