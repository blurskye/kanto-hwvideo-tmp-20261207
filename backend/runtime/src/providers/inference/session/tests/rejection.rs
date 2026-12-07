//! The original once-only claim permits only one explicitly rejected cached
//! continuation repair; any acknowledgement/prefix/uncertainty defeats it.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn missing() -> Value {
    json!({"type":"error","status":400,"error":{
        "type":"invalid_request_error","code":"previous_response_not_found",
        "param":"previous_response_id","message":"Expired fixture checkpoint"}})
}
async fn no_create(socket: &mut WebSocketStream<tokio::net::TcpStream>) {
    loop {
        match tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap()
        {
            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
            Some(Ok(Message::Text(frame))) => panic!(
                "uncertain operation sent another application frame: {} bytes",
                frame.len()
            ),
            _ => break, // actual close/drop, not a fabricated peer completion
        }
    }
}
async fn assert_original_unknown(entry: &TestSession) {
    use crate::storage::db::queries::providers::inference::tests as evidence;

    let fixture = entry.fixture.get().unwrap();
    let db = &fixture.resources.store.database;
    let operations = evidence::direct_operation_ids(db, "session-account").await;
    assert_eq!(operations.len(), 2);
    let first = evidence::evidence(db, &operations[0]).await;
    let original = evidence::evidence(db, &operations[1]).await;
    assert_eq!(first.state, "completed");
    assert_eq!(original.state, "unknown");
    assert_eq!(
        original.active, 0,
        "the Unknown outcome no longer holds a slot"
    );
    assert_eq!(original.attempts, 2, "each operation was accepted once");
    assert_eq!(
        original.tokens, 202_000,
        "both attempts keep their token debit"
    );
}

#[tokio::test]
async fn cached_continuation_error_after_any_application_receipt_never_repairs_or_replays() {
    for prefix in [
        json!({"type":"response.created","response":{"id":"acknowledged"}}),
        json!({"type":"response.in_progress","response":{"id":"acknowledged"}}),
        json!({"type":"response.output_text.delta","delta":"received 雪\r\n"}),
        json!({"type":"response.output_item.added","output_index":0,"item":{"type":"reasoning","id":"private-item"}}),
        json!({"type":"response.fixture_future_event"}),
        json!({"type":"unrecognized.fixture_event"}),
    ] {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
        let count = Arc::new(AtomicUsize::new(0));
        let seen = count.clone();
        let peer = tokio::spawn(async move {
            let (tcp, _) = listener.accept().await.unwrap();
            let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
            receive(&mut socket).await;
            seen.fetch_add(1, Ordering::SeqCst);
            reply(&mut socket).await;
            assert!(receive(&mut socket)
                .await
                .get("previous_response_id")
                .is_some());
            seen.fetch_add(1, Ordering::SeqCst);
            for event in [prefix, missing()] {
                socket
                    .send(Message::Text(event.to_string().into()))
                    .await
                    .unwrap();
            }
            no_create(&mut socket).await;
        });
        let entry = entry();
        let mut request = request(&endpoint);
        let model = model(&endpoint);
        let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        exchange(
            entry.clone(),
            &request,
            adapter,
            &model,
            &[],
            &tx,
            wire_body(&request.body).unwrap(),
        )
        .await
        .unwrap();
        request.body["input"].as_array_mut().unwrap().extend([
            output(),
            json!({"role":"user","content":"next exact 雪\r\nlone\rfinal\n"}),
        ]);
        exchange(
            entry.clone(),
            &request,
            adapter,
            &model,
            &[],
            &tx,
            wire_body(&request.body).unwrap(),
        )
        .await
        .unwrap_err();
        peer.await.unwrap();
        assert_eq!(count.load(Ordering::SeqCst), 2);
        assert!(entry.lock().await.connection.is_none());
        assert_original_unknown(&entry).await;
    }
}

#[tokio::test]
async fn a_second_cached_continuation_rejection_never_sends_a_third_create_or_new_claim() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let count = Arc::new(AtomicUsize::new(0));
    let seen = count.clone();
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        receive(&mut socket).await;
        seen.fetch_add(1, Ordering::SeqCst);
        reply(&mut socket).await;
        assert!(receive(&mut socket)
            .await
            .get("previous_response_id")
            .is_some());
        seen.fetch_add(1, Ordering::SeqCst);
        socket
            .send(Message::Text(missing().to_string().into()))
            .await
            .unwrap();
        let full = receive(&mut socket).await;
        seen.fetch_add(1, Ordering::SeqCst);
        assert!(full.get("previous_response_id").is_none());
        assert_eq!(full["input"].as_array().unwrap().len(), 3);
        assert_eq!(full["instructions"], "fixed");
        assert_eq!(
            full["input"][2]["content"],
            "next exact 雪\r\nlone\rfinal\n"
        );
        socket
            .send(Message::Text(missing().to_string().into()))
            .await
            .unwrap();
        no_create(&mut socket).await;
    });
    let entry = entry();
    let mut request = request(&endpoint);
    let model = model(&endpoint);
    let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    exchange(
        entry.clone(),
        &request,
        adapter,
        &model,
        &[],
        &tx,
        wire_body(&request.body).unwrap(),
    )
    .await
    .unwrap();
    request.body["input"].as_array_mut().unwrap().extend([
        output(),
        json!({"role":"user","content":"next exact 雪\r\nlone\rfinal\n"}),
    ]);
    exchange(
        entry.clone(),
        &request,
        adapter,
        &model,
        &[],
        &tx,
        wire_body(&request.body).unwrap(),
    )
    .await
    .unwrap_err();
    peer.await.unwrap();
    assert_eq!(
        count.load(Ordering::SeqCst),
        3,
        "one original create, one rejected suffix, one exact full create"
    );
    assert!(entry.lock().await.connection.is_none());
    assert_original_unknown(&entry).await;
}

#[tokio::test]
async fn review_websocket_failures_keep_retry_advice_without_replay() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        receive(&mut socket).await;
        socket.send(Message::Text(json!({"type":"response.failed","response":{"error":{"code":"rate_limit_exceeded","message":"Try later: fixture-only","headers":{"retry-after":"4"}}}}).to_string().into())).await.unwrap();
        no_create(&mut socket).await;
    });
    let request = request(&endpoint);
    let (tx, mut rx) = tokio::sync::mpsc::channel(16);
    let error = exchange(
        entry(),
        &request,
        crate::providers::adapters::find_adapter("openai", "").unwrap(),
        &model(&endpoint),
        &[],
        &tx,
        wire_body(&request.body).unwrap(),
    )
    .await
    .unwrap_err();
    let failure = SessionFailure(error);
    let typed = failure.0.downcast_ref::<ProviderHttpError>().unwrap();
    assert_eq!(typed.retry_after, Some(Duration::from_secs(4)));
    assert_eq!(typed.message, "Try later: [REDACTED]");
    assert!(!super::super::super::provider_error_retryable(
        &failure.into()
    ));
    assert!(
        rx.try_recv().is_err(),
        "failure is returned once, not published twice"
    );
    peer.await.unwrap();
}
