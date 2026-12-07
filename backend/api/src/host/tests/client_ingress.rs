//! Registered-route acceptance over the extracted frontend transport. This
//! fixture starts the real ingress/store/runtime, so it stays in the api crate
//! and calls the client transport as an end-to-end consumer.
#![cfg(all(test, feature = "server"))]
use kanto_client::{
    connection::{ClientError, GoalConnection, RunEvents},
    conversations::ConversationConnection,
    http::HttpConnection,
    service::FramedEvents,
};
use kanto_contracts::{conversations::sessions::ChatProjectChange, runs::SequencedAgentEvent};
use serde_json::json;

// Server global-store migration is not complete. Execute registered-route acceptance
// in its own process so this fixture cannot replace another test/runtime authority.
#[cfg(feature = "server")]
#[test]
fn registered_ingress_in_owned_process() {
    crate::test_directory::run_in_child(
        "KANTO_CLIENT_INGRESS_FIXTURE",
        "host::tests::client_ingress::registered_ingress_in_owned_process",
        &[],
        |root| {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(registered_ingress(root))
        },
    );
}

#[cfg(feature = "server")]
async fn registered_ingress(root: &std::path::Path) {
    use crate::{auth::http::HttpState, host};
    use kanto_client::connection::{ClientSession, ResourceContext};
    use kanto_contracts::runs::AgentEvent;
    use kanto_runtime::storage::installed::DurableStore;
    let store = DurableStore::connect("sqlite::memory:").await.unwrap();
    let installation = root.join("installation");
    let resources =
        crate::resources::RuntimeResources::from_store(store.clone(), &installation).unwrap();
    let hash = store
        .identity()
        .hash_password("isolated fixture password")
        .await
        .unwrap();
    store
        .identity()
        .create_initial_admin("fixture-owner", "fixture-owner", &hash, 1)
        .await
        .unwrap();
    let now = kanto_runtime::storage::unix_timestamp().unwrap() as i64;
    let token = store
        .identity()
        .issue_session("fixture-owner", now)
        .await
        .unwrap();
    let caller = kanto_runtime::identity::caller::AuthenticatedCaller::from_session(
        resources.clone(),
        token.token.clone(),
    )
    .await
    .unwrap();
    let chat = store.create_chat("Fixture chat").await.unwrap();
    let saved = kanto_runtime::conversations::goals::save_chat_goal(
        &caller,
        chat,
        0,
        Some("Preserve the exact goal"),
    )
    .await
    .unwrap();
    let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let received = calls.clone();
    let wire_requests = std::sync::Arc::new(std::sync::Mutex::new(Vec::<serde_json::Value>::new()));
    let received_requests = wire_requests.clone();
    let provider_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let provider_origin = format!("http://{}", provider_listener.local_addr().unwrap());
    let provider_app = dioxus::server::axum::Router::new()
        .route("/models", dioxus::server::axum::routing::get(|| async {
            dioxus::server::axum::Json(json!({"data":[{"id":"ingress-model","limit":{"context":100000,"output":1000},
                "modalities":{"input":["text"],"output":["text"]},"tool_call":true,"reasoning":false}]}))
        }))
        .route("/chat/completions", dioxus::server::axum::routing::post(move |dioxus::server::axum::Json(body): dioxus::server::axum::Json<serde_json::Value>| {
            received_requests.lock().unwrap().push(body);
            received.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            async move { ([ ("content-type", "text/event-stream") ],
                format!("data: {}\n\ndata: {}\n\ndata: [DONE]\n\n",
                    json!({"choices":[{"index":0,"delta":{"content":"Recorded fixture answer — 界"},"finish_reason":null}]}),
                    json!({"choices":[{"index":0,"delta":{},"finish_reason":"stop"}],"usage":{"prompt_tokens":100,"completion_tokens":20}})) ) }
        }));
    let provider = tokio::spawn(async move {
        dioxus::server::axum::serve(provider_listener, provider_app)
            .await
            .unwrap();
    });
    kanto_runtime::providers::accounts::service::connect_account(
        &store.database,
        &resources.credentials,
        "fixture-owner",
        &kanto_contracts::providers::accounts::ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "ingress-connect".into(),
            expected_revision: None,
            id: "ingress-account".into(),
            provider_id: "custom".into(),
            label: "Disposable ingress account".into(),
            credential:
                json!({"api_key":"fixture-only","models_url":format!("{provider_origin}/models"),
                "inference_url":format!("{provider_origin}/chat/completions"),"protocol":"openai_compatible"})
                .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    let context = resources
        .run_context()
        .with_authenticated_admission(caller.clone());
    let intent = serde_json::from_value(json!({"chat_id":chat,"prompt":"Fixture transport answer","access_scope":"read_only",
        "preferred_provider_id":"custom","preferred_model_id":"ingress-model","preferred_account_id":"ingress-account"})).unwrap();
    kanto_runtime::configuration::queue_saved_chat_fixture(&context, intent, "fixture-run")
        .await
        .unwrap();
    kanto_runtime::runs::coordinator::ensure_run_started(&context, "fixture-run")
        .await
        .unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if kanto_runtime::runs::lifecycle::status(&store.database, "fixture-run")
            .await
            .unwrap()
            .is_some_and(kanto_runtime::runs::lifecycle::is_terminal)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "original provider-backed ingress attempt did not settle"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        kanto_runtime::runs::lifecycle::status(&store.database, "fixture-run")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed)
    );
    assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
    let expected: Vec<_> =
        kanto_runtime::runs::events::events_after(&store.database, "fixture-run", 0)
            .await
            .unwrap()
            .into_iter()
            .map(|(_, event)| event)
            .collect();
    assert!(expected.contains(&AgentEvent::AssistantDelta {
        text: "Recorded fixture answer — 界".into()
    }));
    assert_eq!(
        expected
            .iter()
            .filter(|v| matches!(v, AgentEvent::RunCompleted))
            .count(),
        1
    );
    assert_eq!(
        expected
            .iter()
            .filter(|v| matches!(v, AgentEvent::Done))
            .count(),
        1
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let security = HttpState::new(&store, installation, &origin).unwrap();
    let runtime_id = security.runtime_id.clone();
    let router = host::router(host::headless_frontend(), resources.clone(), security);
    let server = tokio::spawn(async move {
        dioxus::server::axum::serve(listener, router).await.unwrap();
    });
    // A cookie swap cannot give a captured operation another principal's authority.
    let before_mismatch = store.list_chats().await.unwrap().len();
    let raw = reqwest::Client::builder().no_proxy().build().unwrap();
    let mismatch = raw
        .post(format!("{origin}/api/conversations/goal/create"))
        .header("origin", &origin)
        .header("cookie", format!("kanto_session={}", token.token))
        .header("x-kanto-principal", "previous-browser-principal")
        .json(&serde_json::json!({"value":"must not execute"}))
        .send()
        .await
        .unwrap();
    assert_eq!(mismatch.status().as_u16(), 412);
    assert_eq!(store.list_chats().await.unwrap().len(), before_mismatch);
    // Same user, later login and A→B→A login do not bless the earlier session.
    let newer = store
        .identity()
        .issue_session("fixture-owner", now)
        .await
        .unwrap();
    let returned = store
        .identity()
        .issue_session("fixture-owner", now)
        .await
        .unwrap();
    let binding = kanto_contracts::identity::SessionBinding {
        runtime_id: runtime_id.clone(),
        principal_id: "fixture-owner".into(),
        session_id: kanto_runtime::identity::session_binding(&token.token),
    };
    let project_directory =
        std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join("authorized-project");
    std::fs::create_dir(&project_directory).unwrap();
    let payload = serde_json::json!({"path":project_directory.to_str().unwrap()});
    for (cookie, expected_runtime) in [
        (&newer.token, &runtime_id),
        (&returned.token, &runtime_id),
        (&token.token, &"0".repeat(32)),
    ] {
        let response = raw
            .post(format!("{origin}/api/workspaces/register"))
            .header("origin", &origin)
            .header("cookie", format!("kanto_session={cookie}"))
            .header("x-kanto-runtime", expected_runtime)
            .header("x-kanto-principal", &binding.principal_id)
            .header("x-kanto-session", &binding.session_id)
            .json(&payload)
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 412);
    }
    let missing = raw
        .post(format!("{origin}/api/workspaces/register"))
        .header("origin", &origin)
        .header("cookie", format!("kanto_session={}", token.token))
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status().as_u16(), 428);
    let http = HttpConnection::new(&origin, &token.token).unwrap();
    use kanto_client::{projects::ProjectConnection, workflows::WorkflowsConnection};
    use kanto_contracts::workflows::{Definition, Reference, SaveWorkflow};

    let workflow = http
        .save_workflow_definition(SaveWorkflow {
            id: "review-project".into(),
            expected_revision: 0,
            definition: Definition {
                title: "Review project".into(),
                description: String::new(),
                code: "args".into(),
            },
        })
        .await
        .unwrap();
    assert_eq!(
        http.load_workflow_definition(workflow.reference.clone())
            .await
            .unwrap(),
        workflow
    );
    assert!(matches!(
        http.load_workflow_definition(Reference {
            id: workflow.reference.id,
            revision: workflow.reference.revision + 1,
        })
        .await,
        Err(ClientError::Rejected(404))
    ));

    assert!(
        http.projects().await.unwrap().is_empty(),
        "rejected authority must not register a project"
    );
    let accepted = raw
        .post(format!("{origin}/api/workspaces/register"))
        .header("origin", &origin)
        .header("cookie", format!("kanto_session={}", token.token))
        .header("x-kanto-runtime", &binding.runtime_id)
        .header("x-kanto-principal", &binding.principal_id)
        .header("x-kanto-session", &binding.session_id)
        .json(&payload)
        .send()
        .await
        .unwrap();
    assert_eq!(accepted.status().as_u16(), 200);
    assert_eq!(http.projects().await.unwrap().len(), 1);
    // A fresh install has no saved chat limits and still chats: the first message
    // is accepted over HTTP and completes. A request the caller must fix is a 400
    // with its message, not a 500.
    let submit = |model: &'static str, nonce: &'static str| {
        let body = json!({"submitted":{
            "reference":{"runtime_id": &binding.runtime_id, "nonce": nonce},
            "intent":{"chat_id":0,"prompt":"First message","access_scope":"read_only",
                "preferred_provider_id":"custom","preferred_model_id":model,
                "preferred_account_id":"ingress-account"},
            "composer_draft":null}});
        raw.post(format!("{origin}/api/v3/agent/composer/submit"))
            .header("origin", &origin)
            .header("cookie", format!("kanto_session={}", token.token))
            .header("x-kanto-runtime", &binding.runtime_id)
            .header("x-kanto-principal", &binding.principal_id)
            .header("x-kanto-session", &binding.session_id)
            .json(&body)
            .send()
    };
    let refused = submit("no-such-model", "fresh_install_refused_0001")
        .await
        .unwrap();
    assert_eq!(refused.status().as_u16(), 400);
    assert!(refused.text().await.unwrap().contains("unavailable"));
    let first = submit("ingress-model", "fresh_install_first_0001")
        .await
        .unwrap();
    assert_eq!(first.status().as_u16(), 200);
    let first: serde_json::Value = first.json().await.unwrap();
    let first_run = first["receipt"]["run"]["run_id"].as_str().unwrap();
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        if kanto_runtime::runs::lifecycle::status(&store.database, first_run)
            .await
            .unwrap()
            .is_some_and(kanto_runtime::runs::lifecycle::is_terminal)
        {
            break;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the first message without saved limits did not settle"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(
        kanto_runtime::runs::lifecycle::status(&store.database, first_run)
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed)
    );
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "one provider request per accepted answer: {:?}",
        wire_requests.lock().unwrap()
    );
    let title_query =
        kanto_runtime::providers::usage_reporting::UsageReporting::new(store.database.clone());
    let query=serde_json::from_value(json!({"from":now-60,"until":now+60,"granularity":"hour","utc_offset_minutes":0,"operation":"title","search":"","page_size":20})).unwrap();
    let titles = title_query.requests("fixture-owner", query).await.unwrap();
    assert!(
        titles.requests.is_empty(),
        "the backend must not dispatch a title attempt"
    );
    let first_chat = first["receipt"]["run"]["chat_id"].as_i64().unwrap();
    let usage = kanto_runtime::runs::usage::load_chat_context_usage(&store.database, first_chat)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        (usage.input_tokens, usage.output_tokens),
        (100, 20),
        "the conversation window reflects the answer token counts"
    );
    let history = kanto_runtime::conversations::service::load_chat(&store.database, first_chat)
        .await
        .unwrap();
    let answers: Vec<_> = history
        .iter()
        .filter(|message| message.role == "assistant")
        .collect();
    assert_eq!(
        answers.len(),
        1,
        "only the answered turn belongs in history"
    );
    assert_eq!(answers[0].content, "Recorded fixture answer — 界");
    let context = ResourceContext {
        runtime_id: "fixture-A".into(),
        principal_id: "fixture-owner".into(),
        project_directory_id: None,
    };
    let session = ClientSession::new(http.clone(), context.clone());
    assert_eq!(
        session.goal(chat).await.into_current(&session).unwrap(),
        saved
    );
    use kanto_frontend_shared::commands::goal::GoalCommand;
    let created = session
        .apply_goal(0, GoalCommand::Set("Created atomically".into()), None)
        .await
        .into_current(&session)
        .unwrap();
    assert_eq!(created.revision, 1);
    let updated = session
        .apply_goal(
            created.chat_id,
            GoalCommand::Set("New goal".into()),
            Some(1),
        )
        .await
        .into_current(&session)
        .unwrap();
    assert_eq!(updated.revision, 2);
    assert_eq!(
        session
            .save_goal(created.chat_id, 1, Some("stale".into()))
            .await
            .into_current(&session),
        Err(ClientError::Conflict)
    );
    let cleared = session
        .apply_goal(created.chat_id, GoalCommand::Clear, Some(2))
        .await
        .into_current(&session)
        .unwrap();
    assert_eq!(cleared.revision, 3);
    assert_eq!(cleared.value, None);
    let before = store.list_chats().await.unwrap().len();
    assert!(matches!(
        session.create_goal(" ".into()).await.into_current(&session),
        Err(ClientError::InvalidRequest
            | ClientError::Refused {
                status: 400 | 422,
                ..
            })
    ));
    assert_eq!(store.list_chats().await.unwrap().len(), before);
    let pool = store.database.sqlite_pool().expect("sqlite fixture");
    sqlx::query("create trigger reject_fixture_goal before insert on chat_goals when new.value='reject-fixture' begin select raise(abort,'fixture failure'); end")
        .execute(pool).await.unwrap();
    assert_eq!(
        session
            .create_goal("reject-fixture".into())
            .await
            .into_current(&session),
        Err(ClientError::Rejected(503))
    );
    assert_eq!(
        store.list_chats().await.unwrap().len(),
        before,
        "failed goal insert must roll back its new chat"
    );
    assert_eq!(
        session
            .goal(created.chat_id)
            .await
            .into_current(&session)
            .unwrap(),
        cleared
    );
    sqlx::query("drop trigger reject_fixture_goal")
        .execute(pool)
        .await
        .unwrap();
    let late_error = session.save_goal(created.chat_id, 1, None).await;
    let other_view = ClientSession::new(http.clone(), context.clone());
    assert_eq!(
        late_error.into_current(&other_view),
        Err(ClientError::StaleContext)
    );
    let inspection = session
        .inspect_run("fixture-run")
        .await
        .into_current(&session)
        .unwrap()
        .unwrap();
    assert_eq!(
        inspection.status,
        kanto_contracts::runs::RunLifecycleState::Completed
    );
    let mut stream = session
        .subscribe_run("fixture-run", 0)
        .await
        .into_current(&session)
        .unwrap();
    let switched = ClientSession::new(http.clone(), context);
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        assert_eq!(stream.run_id(), "fixture-run");
        for (i, event) in expected.iter().enumerate() {
            let envelope = stream.next().await.into_current(&session).unwrap().unwrap();
            assert_eq!(envelope.sequence, i as i64 + 1);
            assert_eq!(&envelope.event, event);
        }
        assert!(stream
            .next()
            .await
            .into_current(&session)
            .unwrap()
            .is_none());

        let mut replay = session
            .subscribe_run("fixture-run", 2)
            .await
            .into_current(&session)
            .unwrap();
        for (i, event) in expected.iter().enumerate().skip(2) {
            let envelope = replay.next().await.into_current(&session).unwrap().unwrap();
            assert_eq!(envelope.sequence, i as i64 + 1);
            assert_eq!(&envelope.event, event);
        }
        assert!(replay
            .next()
            .await
            .into_current(&session)
            .unwrap()
            .is_none());

        let mut replay = session
            .subscribe_run("fixture-run", 2)
            .await
            .into_current(&session)
            .unwrap();
        let stale = replay.next().await;
        assert_eq!(
            stale.into_current(&switched),
            Err(ClientError::StaleContext)
        );
    })
    .await
    .expect("terminal run streams must replay and reach EOF");
    assert_eq!(
        kanto_runtime::storage::db::queries::runs::agent_run_status(&store.database, "fixture-run")
            .await
            .unwrap()
            .as_deref(),
        Some("completed")
    );
    assert_eq!(
        HttpConnection::new(&origin, "invalid-fixture")
            .unwrap()
            .goal(chat)
            .await,
        Err(ClientError::Unauthorized)
    );
    // A cancellation round trip on an already terminal run remains settled.
    session
        .cancel_run("fixture-run")
        .await
        .into_current(&session)
        .unwrap();

    let project_id = http
        .create_project("Move target".into(), None)
        .await
        .unwrap();
    let attached_chat = store.create_chat("Chat with an attachment").await.unwrap();
    let mut tx = store.database.transaction().await.unwrap();
    kanto_runtime::storage::db::queries::runs::chat_admission::insert_user_message(
        &mut tx,
        attached_chat,
        "See attached",
        None,
        &[kanto_contracts::attachments::StoredAttachment {
            id: "fixture-attachment".into(),
            name: "notes.txt".into(),
            content_type: "text/plain".into(),
            size: 4,
        }],
    )
    .await
    .unwrap();
    tx.commit().await.unwrap();

    let mut change = ChatProjectChange {
        chat_id: attached_chat,
        project_id: Some(project_id),
        expected_project_id: None,
    };
    assert_eq!(
        http.move_chat(change.clone()).await,
        Err(ClientError::Refused {
            status: 422,
            message: "Chats with attachments can't move to another project.".into(),
        })
    );
    change.expected_project_id = change.project_id;
    assert_eq!(http.move_chat(change).await, Err(ClientError::Conflict));

    store.identity().revoke_session(&token.token).await.unwrap();
    assert_eq!(http.goal(chat).await, Err(ClientError::Unauthorized));
    assert!(
        caller.verify().await.is_err(),
        "new same-principal logins never revive the revoked original capture"
    );
    assert_eq!(
        calls.load(std::sync::atomic::Ordering::SeqCst),
        2,
        "replay/subscription/cancellation never resend inference"
    );
    assert!(resources
        .shutdown_owned_work(std::time::Duration::from_secs(3))
        .await
        .clean());
    server.abort();
    let _ = server.await;
    provider.abort();
    let _ = provider.await;
}
