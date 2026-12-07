use super::*;
use kanto_contracts::providers::{accounts::ConnectProviderAccountRequest, wire::*};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[tokio::test]
async fn http_tool_turns_finish_on_done_but_keep_only_observations_on_read_error() {
    let body = format!(
        "data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call","function":{"name":"read","arguments":"{}"}}]},"finish_reason":"tool_calls"}]}),
        json!({"choices":[],"usage":{"prompt_tokens":12,"completion_tokens":3}})
    );
    let (events, result) = exchange(body.into_bytes(), &[], &[], None, None, false, None).await;
    result.unwrap();
    assert!(events.iter().any(|event| matches!(event, ChatStreamEvent::ToolCall { call } if call.id == "call" && call.name == "read")));
    assert!(events.iter().any(|event| matches!(
        event,
        ChatStreamEvent::Usage {
            input_tokens: Some(12),
            output_tokens: Some(3),
            ..
        }
    )));
    assert!(matches!(events.last(), Some(ChatStreamEvent::Done)));

    let body = format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call",
            "function":{"name":"read","arguments":"{}"}}]}}]})
    );
    let (events, result) = exchange(body.into_bytes(), &[], &[], None, None, true, None).await;
    assert!(result.unwrap_err().is::<reqwest::Error>());
    assert_eq!(
        events,
        vec![
            ChatStreamEvent::ToolCallStart {
                id: "call".into(),
                name: "read".into(),
            },
            ChatStreamEvent::ToolCallArgumentsDelta {
                id: "call".into(),
                delta: "{}".into(),
            },
        ]
    );
}

#[tokio::test]
async fn invalid_utf8_preserves_the_received_reasoning_prefix() {
    let mut body = format!(
        "data: {}\n\n",
        json!({"choices":[{"delta":{"reasoning_content":"思考 🦀 آخر"}}]})
    )
    .into_bytes();
    body.push(0xff);
    let (events, result) = exchange(body, &[], &[], None, None, false, None).await;
    assert!(result.is_err());
    assert!(
        matches!(&events[..], [ChatStreamEvent::ThinkingDelta { text }] if text == "思考 🦀 آخر")
    );
}

#[tokio::test]
async fn pv3c_5_keepalive_bytes_allow_long_reasoning() {
    assert_eq!(PROVIDER_TTFT_TIMEOUT.as_secs(), 300);
    let body = b"data: {\"choices\":[{\"delta\":{\"content\":\"answer\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_vec();
    let (events, result) = exchange(body, &[], &[130, 130, 130], None, None, false, None).await;
    result.unwrap();
    assert!(matches!(events.last(), Some(ChatStreamEvent::Done)));
}

#[tokio::test]
async fn pv3c_9_transient_rejections_retry_in_the_same_admission() {
    let body = b"data: {\"choices\":[{\"delta\":{\"content\":\"answer\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_vec();
    let (_, result) = exchange(body, &[429, 429], &[], None, None, false, None).await;
    result.unwrap();
}

#[tokio::test]
async fn pv3c_18_retry_after_delays_the_transport_retry() {
    let body = b"data: {\"choices\":[{\"delta\":{\"content\":\"answer\"},\"finish_reason\":\"stop\"}]}\n\ndata: [DONE]\n\n".to_vec();
    let started = tokio::time::Instant::now();
    let (_, result) = exchange(body, &[429], &[], Some("2"), None, false, None).await;
    result.unwrap();
    assert!(started.elapsed() >= Duration::from_secs(2));
}

#[tokio::test]
async fn accepted_idle_streams_fail_without_replay() {
    let (_, result) = exchange(Vec::new(), &[], &[301], None, None, false, None).await;
    let error = result.unwrap_err();
    assert!(matches!(
        error.downcast_ref::<ProviderTimeout>(),
        Some(ProviderTimeout::TransportIdle)
    ));
    assert!(!super::super::provider_error_retryable(&error));
}

#[tokio::test]
async fn rejection_retries_stop_after_three_sends_and_keep_advice() {
    let (_, result) = exchange(
        Vec::new(),
        &[429, 429, 429],
        &[],
        Some("0"),
        None,
        false,
        None,
    )
    .await;
    let error = result.unwrap_err().downcast::<ProviderHttpError>().unwrap();
    assert_eq!(error.status, Some(429));
    assert_eq!(error.retry_after, Some(Duration::ZERO));
}

#[tokio::test]
async fn accepted_stream_errors_keep_typed_advice_without_replay() {
    let body = format!(
        "data: {}\n\ndata: {}\n\n",
        json!({"choices":[{"delta":{"tool_calls":[{"index":0,"id":"call",
            "function":{"name":"read","arguments":"{}"}}]}}]}),
        json!({"error":{"code":429,"message":"Try later","headers":{"retry-after":"4"}}})
    );
    let (events, result) = exchange(body.into_bytes(), &[], &[], None, None, false, None).await;
    assert_eq!(
        events,
        vec![
            ChatStreamEvent::ToolCallStart {
                id: "call".into(),
                name: "read".into(),
            },
            ChatStreamEvent::ToolCallArgumentsDelta {
                id: "call".into(),
                delta: "{}".into(),
            },
        ]
    );
    let error = result.unwrap_err().downcast::<ProviderHttpError>().unwrap();
    assert_eq!(error.retry_after, Some(Duration::from_secs(4)));
    assert_eq!(error.reason, super::super::ProviderFailureReason::RateLimit);
    assert_eq!(error.message, "Try later");
    assert!(!error.retryable);
}

#[tokio::test]
async fn review_broken_rejection_bodies_keep_status_and_retry_advice() {
    for body in [b"".as_slice(), b"{"] {
        let (_, result) = exchange(
            Vec::new(),
            &[502, 429],
            &[],
            Some("2"),
            Some(body),
            false,
            None,
        )
        .await;
        let error = result.unwrap_err().downcast::<ProviderHttpError>().unwrap();
        assert_eq!(error.status, Some(502));
        assert_eq!(error.retry_after, Some(Duration::from_secs(2)));
    }
}

#[tokio::test]
async fn review_rejections_are_observed_before_retrying() {
    let mut observed = Vec::new();
    let mut retries = Vec::new();
    let (_, result) = exchange(
        Vec::new(),
        &[429, 429],
        &[],
        None,
        None,
        false,
        Some((&mut observed, &mut retries)),
    )
    .await;
    result.unwrap();
    assert_eq!(
        observed
            .iter()
            .map(|h| h["x-fixture-attempt"].to_str().unwrap())
            .collect::<Vec<_>>(),
        ["1", "2", "3"]
    );
    assert_eq!(
        retries,
        [(1, 500), (2, 1000)].map(|(attempt, delay_ms)| {
            AgentEvent::RetryScheduled {
                turn: 3,
                attempt,
                max: 2,
                delay_ms,
                reason: super::super::ProviderFailureReason::RateLimit,
                user_started: true,
            }
        })
    );
}

async fn exchange(
    body: Vec<u8>,
    rejections: &[u16],
    heartbeats: &[u64],
    retry_after: Option<&str>,
    rejection_body: Option<&[u8]>,
    close_early: bool,
    observations: Option<(&mut Vec<reqwest::header::HeaderMap>, &mut Vec<AgentEvent>)>,
) -> (Vec<ChatStreamEvent>, anyhow::Result<()>) {
    let root =
        std::env::temp_dir().join(format!("kanto-stream-completion-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&root).unwrap();
    let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("owner", "owner", "fixture", 1)
        .await
        .unwrap();
    let resources = crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
    let session = store
        .identity()
        .issue_session("owner", crate::storage::unix_timestamp().unwrap() as i64)
        .await
        .unwrap();
    let caller = crate::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        session.token,
    )
    .await
    .unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let (release, held) = tokio::sync::oneshot::channel();
    let rejections = rejections.to_vec();
    let heartbeats = heartbeats.to_vec();
    let retry_after = retry_after.map(str::to_owned);
    let rejection_body = rejection_body.map(<[u8]>::to_vec);
    let inference_url = format!("{address}/chat/completions");
    let paused = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let peer_paused = paused.clone();
    let peer = tokio::spawn(async move {
        for attempt in 0..rejections.len() + 2 {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut data = Vec::new();
            loop {
                let mut chunk = [0; 8192];
                let n = socket.read(&mut chunk).await.unwrap();
                assert!(n > 0 && data.len() < 1024 * 1024);
                data.extend_from_slice(&chunk[..n]);
                if let Some(end) = data.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                    let head = std::str::from_utf8(&data[..end]).unwrap();
                    let length = head
                        .lines()
                        .filter_map(|line| line.split_once(':'))
                        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
                        .map(|(_, length)| length.trim().parse::<usize>().unwrap())
                        .unwrap_or(0);
                    if data.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            if attempt == 0 {
                let body = json!({"data":[{"id":"fixture","limit":{"context":1000,"input":1000,"output":100},"modalities":{"input":["text"],"output":["text"]},"reasoning":false}]}).to_string();
                socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            } else if let Some(status) = rejections.get(attempt - 1) {
                let retry = retry_after
                    .as_deref()
                    .map(|value| format!("Retry-After: {value}\r\n"))
                    .unwrap_or_default();
                let body = rejection_body.as_deref().unwrap_or(b"{}");
                socket.write_all(format!("HTTP/1.1 {status} Rejected\r\n{retry}X-Fixture-Attempt: {attempt}\r\nContent-Length: 2\r\nConnection: close\r\n\r\n").as_bytes()).await.unwrap();
                socket.write_all(body).await.unwrap();
                if body.is_empty() {
                    tokio::time::pause();
                    peer_paused.store(true, std::sync::atomic::Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_secs(16)).await;
                    if peer_paused.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        tokio::time::resume();
                    }
                }
            } else {
                socket.write_all(format!("HTTP/1.1 200 OK\r\nX-Fixture-Attempt: {attempt}\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n").as_bytes()).await.unwrap();
                if !heartbeats.is_empty() {
                    tokio::time::pause();
                    peer_paused.store(true, std::sync::atomic::Ordering::SeqCst);
                }
                for delay in heartbeats {
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                    socket.write_all(b"3\r\n:\n\n\r\n").await.unwrap();
                }
                // Paused time models the idle gaps, not the asynchronous SQL
                // read that rechecks credential custody before publication.
                if !body.is_empty() && peer_paused.swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    tokio::time::resume();
                }
                socket
                    .write_all(format!("{:x}\r\n", body.len()).as_bytes())
                    .await
                    .unwrap();
                socket.write_all(&body).await.unwrap();
                socket.write_all(b"\r\n").await.unwrap();
                // Close early or hold the socket open; neither sends a terminating HTTP chunk.
                if !close_early {
                    let _ = tokio::time::timeout(
                        Duration::from_secs(if body.is_empty() { 1001 } else { 2 }),
                        held,
                    )
                    .await;
                }
                return;
            }
        }
    });
    crate::providers::accounts::service::connect_account(&store.database, &resources.credentials, "owner", &ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
        operation_id:"completion-connect".into(), expected_revision:None, id:"account".into(), provider_id:"custom".into(), label:"Fixture".into(),
        credential:json!({"api_key":"fixture-only","models_url":format!("{address}/models"),"inference_url":format!("{address}/chat/completions"),"protocol":"openai_compatible"}).to_string(),
    }, &caller).await.unwrap();
    let request = ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "custom".into(),
        model_id: "fixture".into(),
        account_id: Some("account".into()),
        api_key: String::new(),
        messages: vec![ChatMessage::text(ChatRole::User, "hello")],
        thinking_variant: None,
        speed_variant: None,
        tools: vec![],
        tool_choice: Default::default(),
    };
    let (accepted, _slot) = crate::providers::inference::admission::accept(
        &resources,
        &caller,
        crate::providers::inference::admission::IntentBounds::new("completion", 1200).unwrap(),
        &request,
    )
    .await
    .unwrap();
    let (tx, mut rx) = tokio::sync::mpsc::channel(32);
    let control = OperationControl::new();
    let result = if let Some((observations, retries)) = observations {
        let db = &store.database;
        crate::storage::db::test_support::execute(
            db,
            "insert into chats(id,title) values(1,'Chat')",
        )
        .await
        .unwrap();
        crate::storage::db::queries::runs::fixture::insert_agent_run(db, "retry-run", 1, "{}")
            .await
            .unwrap();
        let network = network::capture(
            &store.database,
            &resources.credentials,
            &store.provider_operations,
            "owner",
            "custom",
            Some("account"),
        )
        .await
        .unwrap();
        let authenticated = providers::AuthenticatedRequest {
            endpoint: inference_url,
            body: json!({"model":"fixture","stream":true}),
            headers: vec![],
            updated_credential: None,
        };
        let result = send_generation(
            &network,
            &authenticated,
            providers::adapters::find_adapter("custom", "").unwrap(),
            std::sync::Arc::new(accepted.clone()),
            &control.0,
            &crate::credentials::scrub::Scrubber::default(),
            Some(RetryRecording {
                run_id: "retry-run",
                turn: 3,
                database: db,
            }),
            |headers| {
                observations.push(headers);
                std::future::ready(())
            },
        )
        .await
        .map(|_| ());
        retries.extend(
            crate::runs::events::events_after(db, "retry-run", 0)
                .await
                .unwrap()
                .into_iter()
                .map(|(_, event)| event),
        );
        drop(tx);
        result
    } else {
        tokio::time::timeout(
            Duration::from_secs(1000),
            stream_chat_inner(
                &store.database,
                &resources.credentials,
                &store.provider_sessions,
                &store.provider_operations,
                request,
                "owner",
                None,
                &control,
                tx,
                std::sync::Arc::new(accepted.clone()),
            ),
        )
        .await
        .expect("stream completion or failure must not wait for HTTP EOF")
    };
    if paused.swap(false, std::sync::atomic::Ordering::SeqCst) {
        tokio::time::resume();
    }
    let mut events = Vec::new();
    while let Some(mut event) = rx.recv().await {
        if !matches!(event, ChatStreamEvent::NativeReplay { .. }) {
            accepted.record(&mut event).await.unwrap();
        }
        events.push(event);
    }
    accepted.settle(result.is_ok()).await.unwrap();
    let stored = crate::storage::db::queries::providers::inference::tests::received_events(
        &store.database,
        "completion",
    )
    .await;
    let restored: Vec<ChatStreamEvent> = stored
        .iter()
        .map(|event| serde_json::from_str(event).unwrap())
        .collect();
    assert_eq!(
        restored,
        events
            .iter()
            .filter(|event| matches!(event, ChatStreamEvent::Usage { .. }))
            .cloned()
            .collect::<Vec<_>>()
    );
    let _ = release.send(());
    peer.abort();
    let _ = peer.await;
    resources.shutdown_owned_work(Duration::from_secs(1)).await;
    let _ = std::fs::remove_dir_all(root);
    (events, result)
}
