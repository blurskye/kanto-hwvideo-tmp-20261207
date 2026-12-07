use super::*;
mod after_transport;
mod dispatch;
mod rejection;

fn model(endpoint: &str) -> providers::Model {
    providers::Model {
        id: "fixture".into(),
        name: "Fixture".into(),
        endpoint: endpoint.into(),
        protocol: providers::ModelProtocol::OpenAiResponses,
        thinking_variants: vec![],
        supports_forced_tool_choice: true,
        operations: vec![kanto_contracts::providers::operations::ProviderOperation::Conversation],
        capabilities: Default::default(),
        metadata: Value::Null,
    }
}
fn request(endpoint: &str) -> providers::AuthenticatedRequest {
    providers::AuthenticatedRequest {
        endpoint: endpoint.into(),
        body: json!({"model":"fixture","instructions":"fixed","input":[{"role":"user","content":"first"}],"store":false,"stream":true}),
        headers: vec![providers::HeaderPair {
            name: "authorization".into(),
            value: "Bearer fixture-only".into(),
        }],
        updated_credential: None,
    }
}
struct TestSession {
    session: Arc<tokio::sync::Mutex<Session>>,
    fixture: tokio::sync::OnceCell<SessionFixture>,
    pending: tokio::sync::Mutex<
        Option<(
            super::super::admission::AcceptedOperation,
            crate::resources::Admission,
        )>,
    >,
}
struct SessionFixture {
    resources: crate::resources::RuntimeResources,
    caller: crate::identity::caller::AuthenticatedCaller,
    token: String,
    root: std::path::PathBuf,
}
impl Drop for SessionFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}
impl TestSession {
    async fn lock(&self) -> tokio::sync::MutexGuard<'_, Session> {
        self.session.lock().await
    }
}
fn entry() -> Arc<TestSession> {
    Arc::new(TestSession {
        session: Arc::new(tokio::sync::Mutex::new(Session {
            connection: None,
            http_only: false,
            used: Instant::now(),
        })),
        fixture: tokio::sync::OnceCell::new(),
        pending: tokio::sync::Mutex::new(None),
    })
}
impl SessionFixture {
    async fn open(endpoint: &str) -> Self {
        use tokio::io::AsyncWriteExt;
        let root = std::env::temp_dir().join(format!("kanto-session-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&root).unwrap();
        let store = crate::storage::installed::DurableStore::connect_at("sqlite::memory:", &root)
            .await
            .unwrap();
        store
            .identity()
            .create_initial_admin("owner", "owner", "fixture", 1)
            .await
            .unwrap();
        let resources =
            crate::resources::RuntimeResources::from_store(store.clone(), &root).unwrap();
        let now = crate::storage::unix_timestamp().unwrap() as i64;
        let session = store.identity().issue_session("owner", now).await.unwrap();
        let token = session.token.clone();
        let caller = crate::identity::caller::AuthenticatedCaller::from_session(
            resources.clone(),
            session.token,
        )
        .await
        .unwrap();
        let owner = crate::configuration::network::NetworkSettings::new(
            store.database.clone(),
            resources.credentials.clone(),
        );
        owner
            .save(
                &caller,
                kanto_contracts::network_settings::SaveNetworkSettingsRequest {
                    expected_revision: 0,
                    configuration: kanto_contracts::network_settings::NetworkConfiguration {
                        default_egress: kanto_contracts::network_settings::EgressBinding::Direct,
                        ..Default::default()
                    },
                },
            )
            .await
            .unwrap();
        let models = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let models_url = format!("http://{}/models", models.local_addr().unwrap());
        let discovery = tokio::spawn(async move {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), models.accept())
                .await
                .unwrap()
                .unwrap();
            let head = super::super::read_fixture_http_head(&mut socket).await;
            assert_eq!(head.lines().next(), Some("GET /models HTTP/1.1"));
            let body = json!({"data":[{"id":"fixture","display_name":"Fixture","limit":{"context":100000,"output":1000},"modalities":{"input":["text"],"output":["text"]},"reasoning":false}]}).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
        });
        crate::providers::accounts::service::connect_account(&store.database, &resources.credentials, "owner",
            &kanto_contracts::providers::accounts::ConnectProviderAccountRequest { region: String::new(),
        method: String::new(),
                operation_id: "session-connect".into(), expected_revision: None,
                id: "session-account".into(), provider_id: "custom".into(), label: "Owned session".into(),
                credential: json!({"api_key":"fixture-only","models_url":models_url,"inference_url":endpoint,"protocol":"openai_responses"}).to_string(),
            }, &caller).await.unwrap();
        discovery.await.unwrap();
        Self {
            resources,
            caller,
            token,
            root,
        }
    }
}

// Every lower-session fixture retains an actual authenticated disposable runtime,
// accepted one-operation journal and owned admission slot; never an Ok callback.
async fn exchange(
    entry: Arc<TestSession>,
    authenticated: &providers::AuthenticatedRequest,
    adapter: &dyn providers::ProviderAdapter,
    model: &providers::Model,
    tools: &[ToolDefinition],
    tx: &tokio::sync::mpsc::Sender<ChatStreamEvent>,
    body: Value,
) -> anyhow::Result<bool> {
    let fixture = entry
        .fixture
        .get_or_init(|| SessionFixture::open(&authenticated.endpoint))
        .await;
    let intent = kanto_contracts::providers::wire::ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "custom".into(),
        model_id: "fixture".into(),
        account_id: Some("session-account".into()),
        api_key: String::new(),
        messages: vec![providers::ChatMessage::text(
            providers::ChatRole::User,
            body["input"].to_string(),
        )],
        thinking_variant: None,
        speed_variant: None,
        tools: vec![],
        tool_choice: Default::default(),
    };
    let mut pending = entry.pending.lock().await;
    if pending.is_none() {
        *pending = Some(
            super::super::admission::accept(
                &fixture.resources,
                &fixture.caller,
                super::super::admission::IntentBounds::new(&uuid::Uuid::new_v4().to_string(), 120)?,
                &intent,
            )
            .await?,
        );
    }
    let accepted = pending.as_ref().expect("retained accepted scope").0.clone();
    let network = super::super::network::capture(
        &fixture.resources.store.database,
        &fixture.resources.credentials,
        &fixture.resources.store.provider_operations,
        "owner",
        "custom",
        Some("session-account"),
    )
    .await?;
    let outcome = super::exchange(
        entry.session.clone(),
        authenticated,
        adapter,
        model,
        tools,
        tx,
        &mut VecDeque::new(),
        body,
        &Default::default(),
        &network,
        Arc::new(accepted.clone()),
    )
    .await;
    match outcome {
        Ok(StreamOutcome::HttpFallback(_proof)) => Ok(false), // keep SAME slot/identity for HTTP
        Ok(StreamOutcome::Generation { completed }) => {
            accepted.settle(completed).await?;
            pending.take();
            Ok(true)
        }
        Err(error) => {
            accepted.settle(false).await?;
            pending.take();
            Err(error)
        }
    }
}
fn output() -> Value {
    json!({"type":"message","id":"msg_fixture","role":"assistant","status":"completed","content":[{"type":"output_text","text":"Done"}]})
}
async fn reply(socket: &mut WebSocketStream<tokio::net::TcpStream>) {
    for event in [
        json!({"type":"response.output_text.delta","delta":"Done"}),
        json!({"type":"response.output_item.done","output_index":0,"item":output()}),
        json!({"type":"response.completed","response":{"id":"resp_fixture","output":[output()]}}),
    ] {
        socket
            .send(Message::Text(event.to_string().into()))
            .await
            .unwrap();
    }
}
async fn receive(socket: &mut WebSocketStream<tokio::net::TcpStream>) -> Value {
    let frame = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_str(frame.to_text().unwrap()).unwrap()
}

#[tokio::test]
async fn reuses_one_connection_and_only_sends_a_verified_suffix() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let first = receive(&mut socket).await;
        assert_eq!(first["type"], "response.create");
        assert!(first.get("stream").is_none());
        assert!(first.get("previous_response_id").is_none());
        reply(&mut socket).await;
        let next = receive(&mut socket).await;
        assert_eq!(next["previous_response_id"], "resp_fixture");
        assert_eq!(next["input"], json!([{"role":"user","content":"second"}]));
        reply(&mut socket).await;
    });
    let session = entry();
    let model = model(&endpoint);
    let mut request = request(&endpoint);
    let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    assert!(exchange(
        session.clone(),
        &request,
        adapter,
        &model,
        &[],
        &tx,
        wire_body(&request.body).unwrap()
    )
    .await
    .unwrap());
    request.body["input"]
        .as_array_mut()
        .unwrap()
        .extend([output(), json!({"role":"user","content":"second"})]);
    assert!(exchange(
        session.clone(),
        &request,
        adapter,
        &model,
        &[],
        &tx,
        wire_body(&request.body).unwrap()
    )
    .await
    .unwrap());
    peer.await.unwrap();
}

#[tokio::test]
async fn missing_continuation_retries_full_once_before_any_model_output() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        receive(&mut socket).await;
        reply(&mut socket).await;
        assert!(receive(&mut socket)
            .await
            .get("previous_response_id")
            .is_some());
        socket.send(Message::Text(json!({"type":"error","error":{"code":"previous_response_not_found","message":"Expired"}}).to_string().into())).await.unwrap();
        let full = receive(&mut socket).await;
        assert!(full.get("previous_response_id").is_none());
        assert_eq!(full["input"].as_array().unwrap().len(), 3);
        reply(&mut socket).await;
    });
    let session = entry();
    let model = model(&endpoint);
    let mut request = request(&endpoint);
    let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    exchange(
        session.clone(),
        &request,
        adapter,
        &model,
        &[],
        &tx,
        wire_body(&request.body).unwrap(),
    )
    .await
    .unwrap();
    request.body["input"]
        .as_array_mut()
        .unwrap()
        .extend([output(), json!({"role":"user","content":"second"})]);
    exchange(
        session,
        &request,
        adapter,
        &model,
        &[],
        &tx,
        wire_body(&request.body).unwrap(),
    )
    .await
    .unwrap();
    peer.await.unwrap();
}

#[tokio::test]
async fn an_idle_close_reconnects_with_full_input_before_sending_the_next_generation() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let (closed, ready) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        receive(&mut socket).await;
        reply(&mut socket).await;
        socket.close(None).await.unwrap();
        closed.send(()).unwrap();
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        let request = receive(&mut socket).await;
        assert!(request.get("previous_response_id").is_none());
        assert_eq!(request["input"].as_array().unwrap().len(), 3);
        reply(&mut socket).await;
    });
    let session = entry();
    let model = model(&endpoint);
    let mut request = request(&endpoint);
    let adapter = crate::providers::adapters::find_adapter("openai", "").unwrap();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    exchange(
        session.clone(),
        &request,
        adapter,
        &model,
        &[],
        &tx,
        wire_body(&request.body).unwrap(),
    )
    .await
    .unwrap();
    ready.await.unwrap();
    tokio::task::yield_now().await;
    request.body["input"]
        .as_array_mut()
        .unwrap()
        .extend([output(), json!({"role":"user","content":"next"})]);
    exchange(
        session,
        &request,
        adapter,
        &model,
        &[],
        &tx,
        wire_body(&request.body).unwrap(),
    )
    .await
    .unwrap();
    peer.await.unwrap();
}

#[tokio::test]
async fn disconnect_after_output_drops_the_connection_without_replay() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        receive(&mut socket).await;
        socket
            .send(Message::Text(
                json!({"type":"response.output_text.delta","delta":"partial"})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        socket.close(None).await.unwrap();
    });
    let session = entry();
    let request = request(&endpoint);
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    assert!(exchange(
        session.clone(),
        &request,
        crate::providers::adapters::find_adapter("openai", "").unwrap(),
        &model(&endpoint),
        &[],
        &tx,
        wire_body(&request.body).unwrap()
    )
    .await
    .is_err());
    assert!(session.lock().await.connection.is_none());
    peer.await.unwrap();
}

#[tokio::test]
async fn cancellation_drops_inflight_socket_and_checkpoint() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let (started, ready) = tokio::sync::oneshot::channel();
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        receive(&mut socket).await;
        started.send(()).unwrap();
        let end = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .expect("cancelled session kept the socket open");
        assert!(
            !matches!(end, Some(Ok(message)) if !message.is_close()),
            "the peer must see the socket close after cancellation"
        );
    });
    let session = entry();
    let owned = session.clone();
    let request = request(&endpoint);
    let (tx, rx) = tokio::sync::mpsc::channel(16);
    let mut worker = tokio::spawn(async move {
        let selected_model = model(&endpoint);
        tokio::select! {
            _ = closed(&tx) => {},
            result = exchange(owned,&request,crate::providers::adapters::find_adapter("openai", "").unwrap(),&selected_model,&[],&tx,wire_body(&request.body).unwrap()) =>
                panic!("inference should remain pending, got {result:?}"),
        }
    });
    tokio::time::timeout(Duration::from_secs(30), async {
        // Fixture setup or admission may fail before the peer accepts. Surface
        // that failure instead of waiting for a readiness signal it cannot send.
        tokio::select! {
            result = &mut worker => panic!("inference ended before the socket was ready: {result:?}"),
            result = ready => result.expect("the peer ended before receiving response.create"),
        }
        drop(rx);
        worker.await.unwrap();
        assert!(session.lock().await.connection.is_none());
        peer.await.unwrap();
    })
    .await
    .expect("socket readiness and cancellation must finish");
}

#[tokio::test]
async fn forwarding_loses_no_event_when_the_wait_for_room_is_dropped() {
    let (tx, mut rx) = tokio::sync::mpsc::channel(1);
    let mut parsed: VecDeque<ChatStreamEvent> = ["a", "b", "c"]
        .into_iter()
        .map(|text| ChatStreamEvent::Delta { text: text.into() })
        .collect();
    // The queue holds one event, so the wait for room for "b" is dropped by the
    // timeout exactly as cancellation drops it.
    assert!(
        tokio::time::timeout(Duration::from_millis(50), forward(&tx, &mut parsed))
            .await
            .is_err()
    );
    assert_eq!(parsed.len(), 2, "only the queued event left `parsed`");
    let reader = async {
        let mut text = String::new();
        while let Some(event) = rx.recv().await {
            let ChatStreamEvent::Delta { text: delta } = event else {
                panic!("expected forwarded text, got {event:?}");
            };
            text.push_str(&delta);
        }
        text
    };
    let queue = &mut parsed;
    let forwarding = async move { forward(&tx, queue).await };
    let (forwarded, text) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(forwarding, reader)
    })
    .await
    .expect("forwarding should drain and close the channel");
    assert!(forwarded);
    assert_eq!(text, "abc", "every event arrives once, in order");
    assert!(parsed.is_empty());
}

#[tokio::test]
async fn an_incomplete_response_done_leaves_no_connection_or_checkpoint() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let mut socket = tokio_tungstenite::accept_async(tcp).await.unwrap();
        receive(&mut socket).await;
        for event in [
            json!({"type":"response.output_text.delta","delta":"Done"}),
            json!({"type":"response.output_item.done","output_index":0,"item":output()}),
            json!({"type":"response.done","response":{"id":"resp_cut","status":"incomplete",
                "incomplete_details":{"reason":"max_output_tokens"},"output":[output()]}}),
        ] {
            socket
                .send(Message::Text(event.to_string().into()))
                .await
                .unwrap();
        }
        // A response that did not complete may not seed a continuation, so the
        // client must drop the socket instead of keeping it.
        let _ = tokio::time::timeout(Duration::from_secs(5), socket.next())
            .await
            .unwrap();
    });
    let session = entry();
    let request = request(&endpoint);
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    exchange(
        session.clone(),
        &request,
        crate::providers::adapters::find_adapter("openai", "").unwrap(),
        &model(&endpoint),
        &[],
        &tx,
        wire_body(&request.body).unwrap(),
    )
    .await
    .unwrap();
    assert!(session.lock().await.connection.is_none());
    peer.await.unwrap();
}

#[tokio::test]
async fn tls_uses_an_explicit_provider_and_rejects_invalid_peers_without_panicking() {
    use tokio::io::AsyncWriteExt;
    let connector = tls_connector().unwrap();
    assert!(matches!(connector, tokio_tungstenite::Connector::Rustls(_)));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("https://{}/responses", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (mut socket, _) = listener.accept().await.unwrap();
        socket
            .write_all(b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
    });
    let request = request(&endpoint);
    let session = entry();
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let result = exchange(
        session.clone(),
        &request,
        crate::providers::adapters::find_adapter("openai", "").unwrap(),
        &model(&endpoint),
        &[],
        &tx,
        wire_body(&request.body).unwrap(),
    )
    .await;
    assert!(
        result.is_err(),
        "Non-TLS peers must not be accepted as secure providers"
    );
    assert!(session.lock().await.connection.is_none());
    peer.await.unwrap();
}

#[test]
fn a_session_timeout_cannot_be_retried_by_the_outer_runtime() {
    let timeout: anyhow::Error = ProviderTimeout::FirstOutput.into();
    assert_eq!(
        timeout.to_string(),
        format!(
            "provider produced no model output within {} seconds",
            PROVIDER_TTFT_TIMEOUT.as_secs()
        ),
    );
    assert!(!super::super::provider_error_retryable(&timeout));
    assert!(!super::super::provider_error_retryable(
        &SessionFailure(timeout).into()
    ));
}

#[tokio::test]
async fn unsupported_upgrade_uses_http_without_sending_a_generation() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let endpoint = format!("http://{}/responses", listener.local_addr().unwrap());
    let peer = tokio::spawn(async move {
        let (tcp, _) = listener.accept().await.unwrap();
        let result = tokio_tungstenite::accept_hdr_async(
            tcp,
            |_: &tungstenite::handshake::server::Request,
             _: tungstenite::handshake::server::Response| {
                Err(tungstenite::http::Response::builder()
                    .status(404)
                    .body(Some("No WebSockets".to_owned()))
                    .unwrap())
            },
        )
        .await;
        assert!(result.is_err());
    });
    let session = entry();
    let request = request(&endpoint);
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    for _ in 0..2 {
        assert!(!exchange(
            session.clone(),
            &request,
            crate::providers::adapters::find_adapter("openai", "").unwrap(),
            &model(&endpoint),
            &[],
            &tx,
            wire_body(&request.body).unwrap()
        )
        .await
        .unwrap());
    }
    assert!(session.lock().await.http_only);
    let pending = session.pending.lock().await.take().unwrap();
    let fixture = session.fixture.get().unwrap();
    let evidence = crate::storage::db::queries::providers::inference::tests::evidence(
        &fixture.resources.store.database,
        pending.0.operation_id(),
    )
    .await;
    assert_eq!(
        (
            evidence.operations,
            evidence.active,
            evidence.state.as_str()
        ),
        (1, 1, "accepted")
    );
    pending.0.settle(false).await.unwrap();
    let evidence = crate::storage::db::queries::providers::inference::tests::evidence(
        &fixture.resources.store.database,
        pending.0.operation_id(),
    )
    .await;
    assert_eq!(
        (
            evidence.operations,
            evidence.active,
            evidence.state.as_str()
        ),
        (1, 0, "not_sent")
    );
    peer.await.unwrap();
}

#[test]
fn continuation_accepts_response_bookkeeping_but_not_semantic_or_unknown_changes() {
    let first = wire_body(&request("https://provider.test/responses").body).unwrap();
    let message = json!({"type":"message","id":"msg_a","status":"completed","role":"assistant","phase":"final_answer","content":[{"type":"output_text","text":"Done","annotations":[],"logprobs":[]}]});
    let call = json!({"type":"function_call","id":"fc_a","status":"completed","call_id":"call_a","name":"file_read","arguments":"{\"path\":\"a\", \"limit\":1}"});
    let reasoning =
        json!({"type":"reasoning","id":"rs_a","summary":[],"encrypted_content":"opaque-a"});
    let checkpoint = Checkpoint {
        request: first.clone(),
        output: vec![message, call, reasoning],
        id: "resp_a".into(),
    };
    let saved = checkpoint.output.clone();
    let mut next = first;
    next["input"]
        .as_array_mut()
        .unwrap()
        .extend(checkpoint.output.clone());
    next["input"]
        .as_array_mut()
        .unwrap()
        .push(json!({"type":"function_call_output","call_id":"call_a","output":"contents"}));
    for index in 1..=3 {
        next["input"][index].as_object_mut().unwrap().remove("id");
    }
    next["input"][1]["content"][0]
        .as_object_mut()
        .unwrap()
        .remove("annotations");
    next["input"][1]["content"][0]
        .as_object_mut()
        .unwrap()
        .remove("logprobs");
    next["input"][2]["arguments"] = json!("{\"limit\":1,\"path\":\"a\"}");
    assert_eq!(
        continuation(&next, Some(&checkpoint)).unwrap()["input"],
        json!([{"type":"function_call_output","call_id":"call_a","output":"contents"}])
    );
    for (pointer, value) in [
        ("/input/1/content/0/text", json!("different")),
        ("/input/1/phase", json!("commentary")),
        ("/input/2/call_id", json!("call_other")),
        ("/input/2/name", json!("write_file")),
        ("/input/2/arguments", json!("{\"limit\":2,\"path\":\"a\"}")),
        ("/input/3/encrypted_content", json!("opaque-b")),
    ] {
        let mut changed = next.clone();
        *changed.pointer_mut(pointer).unwrap() = value;
        assert!(
            continuation(&changed, Some(&checkpoint)).is_none(),
            "{pointer}"
        );
    }
    let mut unknown = next.clone();
    unknown["input"][2]["namespace"] = json!("other");
    assert!(continuation(&unknown, Some(&checkpoint)).is_none());
    assert!(!providers::same_responses_item(
        &json!({"type":"item_reference","id":"one"}),
        &json!({"type":"item_reference","id":"two"})
    ));
    assert!(!providers::same_responses_item(
        &json!({"type":"reasoning","id":"one"}),
        &json!({"type":"reasoning","id":"two"})
    ));
    assert_eq!(
        checkpoint.output, saved,
        "Comparison must not rewrite stored replay"
    );
}

#[test]
fn continuation_rejects_configuration_or_prefix_changes_and_pool_keys_isolate_auth() {
    let mut request = request("https://provider.test/responses");
    let first = wire_body(&request.body).unwrap();
    let checkpoint = Checkpoint {
        request: first.clone(),
        output: vec![output()],
        id: "resp_fixture".into(),
    };
    let mut next = first.clone();
    next["input"]
        .as_array_mut()
        .unwrap()
        .extend([output(), json!({"role":"user","content":"next"})]);
    assert!(continuation(&next, Some(&checkpoint)).is_some());
    next["instructions"] = "changed".into();
    assert!(continuation(&next, Some(&checkpoint)).is_none());
    next["instructions"] = "fixed".into();
    next["input"][0]["content"] = "changed history".into();
    assert!(continuation(&next, Some(&checkpoint)).is_none());
    let key = identity("scope-a", &request).unwrap();
    assert_ne!(key, identity("scope-b", &request).unwrap());
    request.headers[0].value = "Bearer rotated".into();
    assert_ne!(key, identity("scope-a", &request).unwrap());
    let pool = Pool::default();
    for n in 0..CAPACITY {
        assert!(pool.get(n.to_string()).unwrap().is_some());
    }
    assert!(pool.get("full".into()).unwrap().is_none());
}
