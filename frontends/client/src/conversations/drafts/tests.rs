use super::*;
use dioxus::fullstack::{encode_stream_frame, JsonEncoding};
use std::{cell::Cell, collections::VecDeque, rc::Rc};

struct Chunks {
    bytes: VecDeque<Result<Vec<u8>, ClientError>>,
    dropped: Rc<Cell<bool>>,
}
impl Drop for Chunks {
    fn drop(&mut self) {
        self.dropped.set(true);
    }
}
impl Body for Chunks {
    async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
        self.bytes.pop_front().transpose()
    }
}
fn ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    match future
        .as_mut()
        .poll(&mut std::task::Context::from_waker(std::task::Waker::noop()))
    {
        std::task::Poll::Ready(value) => value,
        _ => panic!("synchronous fixture"),
    }
}
fn draft(revision: u64, text: &str) -> ComposerDraft {
    ComposerDraft {
        chat_id: 7,
        revision,
        text: text.into(),
    }
}
fn frame(value: &ComposerDraft) -> Vec<u8> {
    encode_stream_frame::<_, JsonEncoding>(value)
        .unwrap()
        .to_vec()
}
fn stream(bytes: Vec<u8>, after: u64) -> DraftSnapshots<Chunks> {
    DraftSnapshots::new(
        Chunks {
            bytes: VecDeque::from([Ok(bytes)]),
            dropped: Rc::new(Cell::new(false)),
        },
        7,
        after,
    )
}

#[test]
fn binary_framing_is_exact_at_every_header_and_unicode_boundary() {
    let expected = [
        draft(0, ""),
        draft(1, " \r\n中🙂e\u{301}\t\n"),
        draft(2, &"界".repeat(30_000)),
        draft(3, ""),
    ];
    let bytes: Vec<_> = expected.iter().flat_map(frame).collect();
    for size in [1, 2, 3, 4, 9, 10, 11, 1024, bytes.len()] {
        let body = Chunks {
            bytes: bytes.chunks(size).map(|c| Ok(c.to_vec())).collect(),
            dropped: Rc::new(Cell::new(false)),
        };
        let dropped = body.dropped.clone();
        let mut reader = DraftSnapshots::new(body, 7, 0);
        for value in &expected {
            assert_eq!(ready(reader.next()).unwrap().as_ref(), Some(value));
        }
        assert_eq!(ready(reader.next()).unwrap(), None);
        assert!(dropped.get());
    }
}
#[test]
fn initial_resume_snapshot_can_equal_cursor_but_later_revisions_cannot() {
    let initial = draft(8, "kept");
    let mut reader = stream([frame(&initial), frame(&draft(9, ""))].concat(), 8);
    assert_eq!(ready(reader.next()).unwrap(), Some(initial.clone()));
    assert_eq!(ready(reader.next()).unwrap(), Some(draft(9, "")));
    for invalid in [draft(7, "old"), draft(8, "different")] {
        let mut reader = stream([frame(&initial), frame(&invalid)].concat(), 8);
        ready(reader.next()).unwrap();
        assert_eq!(ready(reader.next()), Err(ClientError::InvalidResponse));
        assert_eq!(ready(reader.next()), Ok(None));
    }
    let mut reader = stream(frame(&draft(7, "old")), 8);
    assert_eq!(ready(reader.next()), Err(ClientError::InvalidResponse));
}
#[test]
fn bounds_foreign_chat_invalid_revision_and_truncated_wire_close_body() {
    let escaped_ceiling = draft(1, &"\0".repeat(MAX_COMPOSER_DRAFT_BYTES));
    assert_eq!(
        ready(stream(frame(&escaped_ceiling), 0).next()).unwrap(),
        Some(escaped_ceiling),
        "wire bound permits maximal JSON escaping without truncation"
    );
    let mut foreign = draft(1, "private");
    foreign.chat_id = 8;
    for value in [
        foreign,
        draft(0, "impossible"),
        draft(u64::MAX, "overflow"),
        draft(1, &"x".repeat(MAX_COMPOSER_DRAFT_BYTES + 1)),
    ] {
        let dropped = Rc::new(Cell::new(false));
        let body = Chunks {
            bytes: VecDeque::from([Ok(frame(&value))]),
            dropped: dropped.clone(),
        };
        let mut reader = DraftSnapshots::new(body, 7, 0);
        // The public terminal behavior is independent of the error's cause.
        assert!(ready(reader.next()).is_err());
        assert_eq!(ready(reader.next()), Ok(None));
        assert!(dropped.get());
    }
    let good = frame(&draft(2, "exact"));
    for cut in [1, 2, good.len() - 1] {
        let mut reader = stream(good[..cut].to_vec(), 0);
        assert_eq!(ready(reader.next()), Err(ClientError::InvalidResponse));
    }
    for bad in [
        vec![0x81, 0],
        vec![0x02, 0],
        vec![0x82, 0x80],
        vec![0x82, 126, 0, 1],
    ] {
        assert_eq!(
            ready(stream(bad, 0).next()),
            Err(ClientError::InvalidResponse)
        );
    }
    let mut header = vec![0x82, 127];
    header.extend_from_slice(&((MAX_DRAFT_FRAME_BYTES + 1) as u64).to_be_bytes());
    assert_eq!(
        ready(stream(header, 0).next()),
        Err(ClientError::ResponseTooLarge)
    );
}
#[test]
fn typed_payload_rejects_missing_extra_duplicate_or_noninteger_fields() {
    for json in [
        r#"{"chat_id":7,"revision":1}"#,
        r#"{"chat_id":7,"revision":1,"text":"x","principal_id":"foreign"}"#,
        r#"{"chat_id":7,"revision":1,"revision":2,"text":"x"}"#,
        r#"{"chat_id":7,"revision":-1,"text":"x"}"#,
        r#"{"chat_id":7,"revision":1.5,"text":"x"}"#,
        r#"{"chat_id":7,"revision":1,"text":"x"}{}"#,
        "",
    ] {
        assert!(json.len() < 126);
        let bytes = [vec![0x82, json.len() as u8], json.as_bytes().to_vec()].concat();
        let mut reader = stream(bytes, 0);
        assert_eq!(ready(reader.next()), Err(ClientError::InvalidResponse));
        assert_eq!(ready(reader.next()), Ok(None));
    }
    assert_eq!(
        ready(stream(br#"{"chat_id":7,"revision":1,"text":"x"}"#.to_vec(), 0).next()),
        Err(ClientError::InvalidResponse),
        "JSONL is not the registered binary wire"
    );
}
#[test]
fn dropping_subscription_does_not_read_or_resubmit_anything() {
    use crate::service::Deadline;
    use std::cell::RefCell;

    struct Wire<'a> {
        requests: &'a RefCell<Vec<(String, serde_json::Value, bool)>>,
        reads: Rc<Cell<usize>>,
        dropped: Rc<Cell<bool>>,
    }
    struct RecordedBody {
        reads: Rc<Cell<usize>>,
        dropped: Rc<Cell<bool>>,
    }
    impl Body for RecordedBody {
        async fn chunk(&mut self) -> Result<Option<Vec<u8>>, ClientError> {
            self.reads.set(self.reads.get() + 1);
            Ok(None)
        }
    }
    impl Drop for RecordedBody {
        fn drop(&mut self) {
            self.dropped.set(true);
        }
    }
    impl Transport for Wire<'_> {
        type Body = RecordedBody;
        async fn post(
            &self,
            path: &str,
            body: serde_json::Value,
            deadline: Deadline,
        ) -> Result<Self::Body, ClientError> {
            self.requests.borrow_mut().push((
                path.to_owned(),
                body,
                matches!(deadline, Deadline::Stream),
            ));
            Ok(RecordedBody {
                reads: self.reads.clone(),
                dropped: self.dropped.clone(),
            })
        }
    }

    let requests = RefCell::new(vec![]);
    let reads = Rc::new(Cell::new(0));
    let dropped = Rc::new(Cell::new(false));
    let connection = ServiceConnection(Wire {
        requests: &requests,
        reads: reads.clone(),
        dropped: dropped.clone(),
    });
    let reader = ready(connection.subscribe_composer_draft(7, 2)).unwrap();
    assert!(!dropped.get());
    drop(reader);
    assert_eq!(
        *requests.borrow(),
        vec![(
            "/api/conversations/draft/stream".to_owned(),
            json!({"chat_id":7,"after_revision":2}),
            true,
        )]
    );
    assert_eq!(reads.get(), 0);
    assert!(dropped.get());
}

#[cfg(feature = "in-process-client")]
#[tokio::test]
async fn captured_typed_operations_use_registered_paths_and_preserve_errors() {
    use crate::in_process::{InProcessBody, InProcessConnection};
    for error in [
        ClientError::Unauthorized,
        ClientError::Forbidden,
        ClientError::Conflict,
        ClientError::StaleContext,
    ] {
        let expected = error.clone();
        let connection = InProcessConnection::from_dispatch(move |path, body, streaming| {
            assert_eq!(path, "/api/conversations/draft/save");
            assert!(!streaming);
            let request: SaveComposerDraft =
                serde_json::from_value(body["request"].clone()).unwrap();
            assert_eq!(request.text, " \r\n中🙂\n");
            assert_eq!(request.chat_id, 0);
            let error = error.clone();
            Box::pin(async move { Err(error) })
        });
        assert_eq!(
            connection
                .save_composer_draft(SaveComposerDraft {
                    chat_id: 0,
                    expected_revision: 2,
                    text: " \r\n中🙂\n".into()
                })
                .await,
            Err(expected)
        );
    }
    let connection = InProcessConnection::from_dispatch(|path, body, streaming| {
        let chat = body["chat_id"]
            .as_i64()
            .or_else(|| body["request"]["chat_id"].as_i64())
            .unwrap();
        let value = ComposerDraft {
            chat_id: chat,
            revision: 3,
            text: " \r\n中🙂\n".into(),
        };
        let bytes = match path {
            "/api/conversations/draft/load" => {
                assert!(!streaming);
                serde_json::to_vec(&value).unwrap()
            }
            "/api/conversations/draft/save" => {
                assert!(!streaming);
                assert_eq!(body["request"]["expected_revision"], 1);
                serde_json::to_vec(&value).unwrap()
            }
            "/api/conversations/draft/stream" => {
                assert!(streaming);
                assert_eq!(body["after_revision"], 3);
                frame(&value)
            }
            _ => panic!("unregistered path"),
        };
        Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
    });
    assert_eq!(connection.load_composer_draft(0).await.unwrap().chat_id, 0);
    assert_eq!(
        connection
            .save_composer_draft(SaveComposerDraft {
                chat_id: 0,
                expected_revision: 1,
                text: " \r\n中🙂\n".into()
            })
            .await
            .unwrap()
            .revision,
        3,
        "idempotent same text at a stale revision"
    );
    let mut reader = connection.subscribe_composer_draft(0, 3).await.unwrap();
    assert_eq!(reader.next().await.unwrap().unwrap().text, " \r\n中🙂\n");
    assert_eq!(
        connection.load_composer_draft(-1).await,
        Err(ClientError::InvalidRequest)
    );
}

#[cfg(feature = "in-process-client")]
#[tokio::test]
async fn recovered_pages_must_be_newest_first_below_the_cursor() {
    use crate::in_process::{InProcessBody, InProcessConnection};
    use kanto_contracts::conversations::drafts::RecoveredDraft;
    fn row(id: i64) -> RecoveredDraft {
        RecoveredDraft {
            id,
            chat_id: 0,
            chat_title: None,
            project_id: None,
            text: format!("lost {id}"),
            saved_at: 1,
            provider_id: None,
            model_id: None,
            interrupted: false,
            unconfirmed_text: None,
        }
    }
    for (before, ids, next, ok) in [
        (None, vec![9, 8, 7, 6, 5, 4, 3, 2], Some(2), true),
        (Some(2), vec![1], None, true),
        // Not below the cursor, or not newest first.
        (Some(2), vec![2], None, false),
        (None, vec![1, 3], None, false),
        // A next cursor on a short page.
        (None, vec![3], Some(3), false),
    ] {
        let page = RecoveredDraftPage {
            drafts: ids.into_iter().map(row).collect(),
            next,
            total: 9,
        };
        let bytes = serde_json::to_vec(&page).unwrap();
        let connection = InProcessConnection::from_dispatch(move |path, body, _| {
            assert_eq!(path, "/api/conversations/draft/recovered");
            assert_eq!(body["before"], serde_json::json!(before));
            let bytes = bytes.clone();
            Box::pin(async move { Ok(InProcessBody::from_bytes(bytes)) })
        });
        let result = connection.recovered_drafts(before).await;
        if ok {
            assert_eq!(result.unwrap(), page);
        } else {
            assert_eq!(result, Err(ClientError::InvalidResponse));
        }
    }
    let connection = InProcessConnection::from_dispatch(move |path, body, _| {
        assert_eq!(path, "/api/conversations/draft/recovered/discard");
        assert_eq!(body["id"], 4);
        Box::pin(async { Ok(InProcessBody::from_bytes(b"null".to_vec())) })
    });
    connection.discard_recovered_draft(4).await.unwrap();
    assert_eq!(
        connection.discard_recovered_draft(0).await,
        Err(ClientError::InvalidRequest)
    );
}
