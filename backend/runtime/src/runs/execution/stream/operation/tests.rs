//! Positive finite-bound regression through original root/child execution and
//! their physical provider cleanup owners. No catalog shrinking/default cap.
use super::*;
mod allowance;
use crate::accepted_fixture;
use crate::{
    identity::caller::AuthenticatedCaller,
    resources::RuntimeResources,
    storage::db::test_support::{self, Fixture},
};
use kanto_contracts::{
    configuration::StoredAgent,
    runs::{AgentChatIntent, AgentEvent, AgentRunMode},
};
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
#[path = "../../../admission/delegated_connectors/tests/positive_fixture.rs"]
mod original_fixture;
const PROMPT: &str = "bound regression Ω\r\n你好🙂\n\n";
const REASONING: &str = "original-owner Ω\r\n你好🙂\n\n";

async fn provider(
    listener: tokio::net::TcpListener,
    posts: Arc<AtomicUsize>,
    hold: Arc<tokio::sync::Notify>,
) {
    loop {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0; 2048];
        loop {
            let n = socket.read(&mut chunk).await.unwrap();
            assert!(n > 0);
            bytes.extend_from_slice(&chunk[..n]);
            assert!(bytes.len() < 1024 * 1024);
            if bytes.windows(4).any(|p| p == b"\r\n\r\n") {
                break;
            }
        }
        if bytes.starts_with(b"GET /models ") {
            // Same ORIGINAL context/output ceilings as the failed root/child
            // fixtures. tool_call truthfully advertises this owned test protocol;
            // no model/input/output ceiling is shrunk to authorize routing.
            let body = serde_json::json!({"data":[{"id":"fixture-model","display_name":"Fixture",
                "limit":{"context":100000,"output":1000},"modalities":{"input":["text"],"output":["text"]},
                "tool_call":true,"reasoning":false}]}).to_string();
            socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).as_bytes()).await.unwrap();
            continue;
        }
        assert!(bytes.starts_with(b"POST /chat/completions "));
        posts.fetch_add(1, Ordering::SeqCst);
        let event = serde_json::json!({"choices":[{"index":0,"delta":{"reasoning_content":REASONING},"finish_reason":null}]});
        // A genuine partial tool frame: the held request never supplies a
        // terminal marker, so abort must not execute or replay this call.
        let tool = serde_json::json!({"choices":[{"index":0,"delta":{"tool_calls":[{"index":0,"id":"bounded-tool","type":"function","function":{"name":"file_read","arguments":"{\"path\":\"allowed.txt\"}"}}]},"finish_reason":null}]});
        socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\ndata: {event}\n\ndata: {tool}\n\n").as_bytes()).await.unwrap();
        hold.notified().await;
        socket.shutdown().await.unwrap();
    }
}
async fn setup(fixture: &Fixture, origin: &str) -> (RuntimeResources, AuthenticatedCaller) {
    test_support::seed_user(&fixture.database, "owner").await;
    let (resources, caller) = accepted_fixture::resources(fixture).await;
    let network = crate::configuration::network::NetworkSettings::new(
        fixture.database.clone(),
        resources.credentials.clone(),
    );
    network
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
    crate::providers::accounts::service::connect_account(
        &fixture.database,
        &resources.credentials,
        "owner",
        &kanto_contracts::providers::accounts::ConnectProviderAccountRequest {
            region: String::new(),
            method: String::new(),
            operation_id: "bounds-connect".into(),
            expected_revision: None,
            id: "bounds-account".into(),
            provider_id: "custom".into(),
            label: "Owned bounds fixture".into(),
            credential:
                serde_json::json!({"api_key":"fixture-only","models_url":format!("{origin}/models"),
                "inference_url":format!("{origin}/chat/completions"),"protocol":"openai_compatible"})
                .to_string(),
        },
        &caller,
    )
    .await
    .unwrap();
    accepted_fixture::consent(&resources, &caller, 3, 8, 60).await;
    (resources, caller)
}
fn intent(agent: Option<&str>) -> AgentChatIntent {
    AgentChatIntent {
        codemode: None,
        project_directory_id: None,
        preferred_account_id: Some("bounds-account".into()),
        chat_id: 1,
        bot_id: None,
        access_scope: kanto_contracts::runs::access::AccessScope::WorkspaceWrite,
        mode: AgentRunMode::Build,
        prompt: PROMPT.into(),
        model_selection: None,
        agent_id: agent.map(str::to_owned),
        preferred_provider_id: Some("custom".into()),
        preferred_model_id: Some("fixture-model".into()),
        thinking_variant: None,
        speed_variant: None,
        attachment_ids: vec![],
        worktree: None,
    }
}
#[tokio::test]
async fn pending_usage_denial_rolls_back_the_entire_shared_route_reservation() {
    let f = original_fixture::fixture().await;
    let accepted = f.queue("pending-usage-rollback").await;
    let context = f.context();
    let database = context.database;
    crate::runs::lifecycle::mark_running(database, &accepted.run_id)
        .await
        .unwrap();
    let runtime = crate::runs::coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("original-model"),
        Some("original-account"),
    )
    .await
    .unwrap()
    .pop()
    .unwrap();
    let counts = crate::storage::db::queries::providers::pools::tests::consumer_reservation_counts;
    assert_eq!(counts(database).await, (0, 0));

    // The label bound is 4096 bytes, not the 256-byte usage ID bound.
    let label = "界".repeat(1365) + "x";
    for (account_label, should_reserve) in [(label.clone() + "x", false), (label, true)] {
        sqlx::query("update provider_accounts set label=$1 where id='original-account'")
            .bind(account_label)
            .execute(database.sqlite_pool().unwrap())
            .await
            .unwrap();
        let operation = LogicalOperation::load(
            &context,
            &runtime,
            "original-model",
            "original-account",
            &accepted.run_id,
            &[],
            &[],
            None,
            crate::runs::execution::TurnPurpose::Answer,
        )
        .await
        .unwrap();
        let result = operation.reserve_once(&context, &accepted.run_id).await;
        if should_reserve {
            let (_, receipt) = result.unwrap();
            assert_eq!(counts(database).await, (1, 1));
            receipt.not_sent(database).await.unwrap();
        } else {
            let error = result
                .err()
                .expect("oversized usage label must be rejected");
            assert_eq!(error.to_string(), "Invalid usage label size");
            assert_eq!(counts(database).await, (0, 0));
        }
    }
    f.close().await;
}

async fn await_reasoning(resources: &RuntimeResources, run: &str, posts: &AtomicUsize) {
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            let events = crate::runs::events::events_after(&resources.store.database, run, 0)
                .await
                .unwrap();
            let reasoning = events
                .iter()
                .filter_map(|(_, event)| match event {
                    AgentEvent::ThinkingDelta { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<String>();
            if !reasoning.is_empty() {
                assert_eq!(reasoning.as_bytes(), REASONING.as_bytes());
                break;
            }
            assert!(
                !crate::runs::lifecycle::status(&resources.store.database, run)
                    .await
                    .unwrap()
                    .is_some_and(crate::runs::lifecycle::is_terminal),
                "positive work must reach its original provider"
            );
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(posts.load(Ordering::SeqCst), 1);
}
async fn cleanup(
    resources: &RuntimeResources,
    run: &str,
    root: &str,
    hold: &tokio::sync::Notify,
    posts: &AtomicUsize,
) {
    assert!(
        crate::runs::coordinator::try_acquire_run_owner(&resources.data_dir, run)
            .unwrap()
            .is_none()
    );
    assert!(resources.handles.lifecycle.abort_execution_for_run(run));
    hold.notify_one();
    tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while resources.handles.lifecycle.owns_provider_stream(run)
            || crate::runs::coordinator::try_acquire_run_owner(&resources.data_dir, run)
                .unwrap()
                .is_none()
        {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    let (models, tools, attempts, tokens, state) =
        crate::storage::db::queries::providers::inference::tests::native_evidence(
            &resources.store.database,
            root,
            run,
        )
        .await;
    assert_eq!((models, tools, attempts, tokens), (1, 0, 1, 101000));
    assert!(
        matches!(state.as_str(), "partial" | "unknown"),
        "received incomplete work never becomes completed or refunded"
    );
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    let events = crate::runs::events::events_after(&resources.store.database, run, 0)
        .await
        .unwrap();
    assert_eq!(
        events
            .iter()
            .filter_map(|(_, event)| match event {
                AgentEvent::ThinkingDelta { text } => Some(text.as_str()),
                _ => None,
            })
            .collect::<String>()
            .as_bytes(),
        REASONING.as_bytes()
    );
    // A child may already have recorded interruption while this observer joins
    // its provider. That receipt is not execution of the partial tool call.
    for (_, event) in &events {
        if let AgentEvent::ToolResult {
            ok,
            outcome,
            output,
            ..
        } = event
        {
            assert!(!ok);
            assert_eq!(*outcome, Some(kanto_contracts::runs::ToolOutcome::Unknown));
            assert!(output.starts_with("Result unknown:"));
        }
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finite_native_direct_root_reaches_original_provider_and_cleanup_without_zero_reservation()
{
    let fixture = Fixture::sqlite().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let posts = Arc::new(AtomicUsize::new(0));
    let hold = Arc::new(tokio::sync::Notify::new());
    let peer = tokio::spawn(provider(listener, posts.clone(), hold.clone()));
    let (resources, caller) = setup(&fixture, &origin).await;
    let request = accepted_fixture::queue(&resources, &caller, intent(None), "bounds-root").await;
    let context = accepted_fixture::context(&resources, &caller);
    crate::runs::coordinator::ensure_run_started(&context, "bounds-root")
        .await
        .unwrap();
    await_reasoning(&resources, "bounds-root", &posts).await;
    cleanup(&resources, "bounds-root", "bounds-root", &hold, &posts).await;
    peer.abort();
    let _ = peer.await;
    resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(3))
        .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ordinary_elapsed_deadline_stops_a_provider_after_its_first_delta() {
    let fixture = Fixture::sqlite().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let posts = Arc::new(AtomicUsize::new(0));
    let hold = Arc::new(tokio::sync::Notify::new());
    let peer = tokio::spawn(provider(listener, posts.clone(), hold));
    let (resources, caller) = setup(&fixture, &origin).await;
    // The budget starts at admission, before the provider can emit a delta.
    // Leave room for the real SQLite admission and HTTP round trip under load.
    accepted_fixture::consent(&resources, &caller, 3, 8, 15).await;
    accepted_fixture::queue(&resources, &caller, intent(None), "elapsed-root").await;
    let context = accepted_fixture::context(&resources, &caller);
    crate::runs::coordinator::ensure_run_started(&context, "elapsed-root")
        .await
        .unwrap();
    await_reasoning(&resources, "elapsed-root", &posts).await;
    tokio::time::timeout(Duration::from_secs(25), async {
        loop {
            if crate::runs::lifecycle::status(&fixture.database, "elapsed-root")
                .await
                .unwrap()
                .is_some_and(crate::runs::lifecycle::is_terminal)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .expect("The elapsed budget did not stop the hanging provider");
    assert_eq!(
        crate::runs::lifecycle::status(&fixture.database, "elapsed-root")
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Cancelled)
    );
    assert_eq!(posts.load(Ordering::SeqCst), 1);
    let mut tx = fixture.database.transaction().await.unwrap();
    assert_eq!(
        crate::storage::db::queries::providers::pools::pressure(
            &mut tx,
            Some("bounds-account"),
            None,
            None
        )
        .await
        .unwrap()
        .active,
        0
    );
    tx.commit().await.unwrap();
    // The terminal row is saved before the executor drops its physical owner.
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            if crate::runs::coordinator::try_acquire_run_owner(&fixture.root, "elapsed-root")
                .unwrap()
                .is_some()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("Deadline cancellation must release the physical owner");
    let text = crate::storage::db::queries::conversations::load_chat(&fixture.database, 1)
        .await
        .unwrap();
    assert!(text.iter().any(|row| row.content == REASONING));
    peer.abort();
    let _ = peer.await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn finite_native_direct_child_shares_original_root_debit_and_cleanup_owner() {
    let fixture = Fixture::sqlite().await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let posts = Arc::new(AtomicUsize::new(0));
    let hold = Arc::new(tokio::sync::Notify::new());
    let peer = tokio::spawn(provider(listener, posts.clone(), hold.clone()));
    let (resources, caller) = setup(&fixture, &origin).await;
    let mut configuration =
        crate::configuration::service::load(&fixture.database, caller.principal())
            .await
            .unwrap();
    configuration.preferences.subagents_enabled = true;
    configuration.set_primary_agent_prompt_text(original_fixture::CUSTOM.into());
    for (id, main, instructions) in [
        ("bounds-lead", true, "lead only"),
        ("bounds-worker", false, original_fixture::WORKER),
    ] {
        configuration.agents.push(StoredAgent {
            tools: None,
            id: id.into(),
            name: id.into(),
            is_main_agent: main,
            is_subagent: !main,
            description: String::new(),
            icon: String::new(),
            provider: "custom".into(),
            model: "fixture-model".into(),
            default_thinking_variant: "Default".into(),
            prompt: instructions.into(),
            tail: None,
            model_selection: None,
        });
    }
    crate::configuration::service::save_verified(&resources, &caller, configuration)
        .await
        .unwrap();
    let parent = accepted_fixture::queue(
        &resources,
        &caller,
        intent(Some("bounds-lead")),
        "bounds-parent",
    )
    .await;
    crate::runs::lifecycle::mark_running(&fixture.database, "bounds-parent")
        .await
        .unwrap();
    let owned = resources.clone();
    let runner = tokio::spawn(async move {
        let installation = crate::hooks::HookInstallation {
            events: crate::hooks::NATIVE_EVENTS.to_vec(),
            ..Default::default()
        };
        let hooks = crate::hooks::native::load(&owned, &parent, "bounds-parent", &installation)
            .await
            .unwrap();
        let context = owned.run_context();
        crate::hooks::native::scope(
            Some(hooks),
            crate::runs::children::delegate(
                &context,
                "bounds-parent",
                1,
                0,
                crate::runs::children::Delegate::Subagent("bounds-worker"),
                PROMPT,
                false,
                false,
                None,
            ),
        )
        .await
    });
    let child = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        loop {
            if let Some(child) = crate::storage::db::queries::providers::inference::tests::child_of(
                &fixture.database,
                "bounds-parent",
            )
            .await
            {
                break child;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    await_reasoning(&resources, &child, &posts).await;
    let (_, stored, _, root, depth) =
        crate::runs::service::load_execution(&fixture.database, &child)
            .await
            .unwrap()
            .unwrap();
    assert_eq!((root.as_str(), depth), ("bounds-parent", 1));
    assert_ne!(stored.chat_id, 1);
    assert_eq!(stored.execution_principal(), Some("owner"));
    assert_eq!(
        stored.instructions.as_deref().unwrap().as_bytes(),
        original_fixture::worker_instructions(&[original_fixture::WORKER]).as_bytes()
    );
    assert_eq!(
        stored
            .configuration
            .as_ref()
            .unwrap()
            .primary_agent_prompt_text()
            .as_bytes(),
        original_fixture::CUSTOM.as_bytes()
    );
    assert_eq!(stored.prompt.as_bytes(), PROMPT.as_bytes());
    assert_eq!(stored.bot_id(), None);
    assert!(stored
        .memory_settings
        .as_ref()
        .is_none_or(|memory| !memory.settings.layers.agent));
    cleanup(&resources, &child, "bounds-parent", &hold, &posts).await;
    let result = runner.await.unwrap();
    assert!(result.is_err(), "interrupted child is not success");
    peer.abort();
    let _ = peer.await;
    resources
        .handles
        .lifecycle
        .shutdown(std::time::Duration::from_secs(3))
        .await;
}

#[tokio::test]
async fn native_reservations_in_one_single_slot_pool_wait_and_cancel() {
    use kanto_contracts::providers::{catalog::ModelProtocol, pools::*};
    let f = original_fixture::fixture().await;
    let database = &f.resources.store.database;
    let pool = pools::save(
        &f.caller,
        SavePool {
            pool_id: None,
            expected_revision: 0,
            draft: PoolDraft {
                // This fixture tests capacity waits, not provider quota ranking.
                strategy: RoutingStrategy::Ordered,
                slug: "single-slot".into(),
                label: "One shared slot".into(),
                members: vec![PoolMember {
                    provider_id: "custom".into(),
                    account_id: "original-account".into(),
                    enabled: true,
                    priority: 0,
                    weight: 1,
                }],
                aliases: vec![AliasDraft {
                    id: None,
                    slug: "original".into(),
                    label: "Original".into(),
                    declared_identity: "original-model".into(),
                    requirements: Default::default(),
                    targets: vec![TargetDraft {
                        id: None,
                        provider_id: "custom".into(),
                        account_id: "original-account".into(),
                        model_id: "original-model".into(),
                        protocol: ModelProtocol::OpenAiCompatible,
                        enabled: true,
                        priority: None,
                        weight: None,
                    }],
                }],
                ..Default::default()
            },
        },
    )
    .await
    .unwrap();
    let mut intent = original_fixture::intent();
    intent.preferred_provider_id = None;
    intent.preferred_account_id = None;
    intent.preferred_model_id = None;
    intent.model_selection = Some(ModelSelection::PoolAlias {
        pool_id: pool.id,
        alias_id: pool.configuration.aliases[0].id.clone().unwrap(),
        revision: pool.revision,
    });
    let first = f.queue_intent(intent.clone(), "pool-first").await;
    let second = f.queue_intent(intent.clone(), "pool-second").await;
    for run in [&first.run_id, &second.run_id] {
        crate::runs::lifecycle::mark_running(database, run)
            .await
            .unwrap();
        crate::tasks::limits::reserve_model(database, run)
            .await
            .unwrap();
    }
    // This exercises native reservation/wait ownership, not physical input or
    // output enforcement. No generation is dispatched to the custom provider.
    let operation = |request: AdmittedRunRequest| {
        let selected = request.selected_pool.clone().unwrap();
        LogicalOperation {
            wait_deadline: Instant::now() + CAPACITY_WAIT,
            required: selected.requirements(),
            selected,
            request,
            logical_id: uuid::Uuid::new_v4().to_string(),
            started_at: crate::providers::usage_reporting::now(),
            continuity: Continuity::Portable { preferred: None },
            origin: Origin::Chat,
            purpose: crate::runs::execution::TurnPurpose::Answer,
        }
    };
    let first_request = crate::runs::service::load_execution(database, &first.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    let second_request = crate::runs::service::load_execution(database, &second.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    let (first_op, second_op) = (operation(first_request.clone()), operation(second_request));
    let context = f.context();
    let (_, held) = first_op.reserve(&context, &first.run_id).await.unwrap();
    // Admission happens while the only account slot is already occupied. The
    // actual coordinator must load the zero-demand alias and wait, not refuse.
    let third = crate::runs::admission::admit_agent_chat(
        &context,
        f.caller.principal(),
        intent.clone(),
        crate::runs::admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    let mut waiting = Box::pin(second_op.reserve(&context, &second.run_id));
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut waiting)
            .await
            .is_err(),
        "the same pool's occupied slot queues the second operation"
    );
    // The queued reservation keeps running while the release commits. Left
    // paused mid-transaction, it holds a read lock that the release's commit
    // waits for, and this one task would wait out the busy timeout.
    let (released, acquired) = tokio::join!(
        held.not_sent(database),
        tokio::time::timeout(Duration::from_secs(3), waiting),
    );
    released.unwrap();
    let (_, held) = acquired.unwrap().unwrap();
    crate::tasks::limits::reserve_model(database, &first.run_id)
        .await
        .unwrap();
    let first_op = operation(first_request);
    let mut waiting = Box::pin(first_op.reserve(&context, &first.run_id));
    assert!(
        tokio::time::timeout(Duration::from_millis(250), &mut waiting)
            .await
            .is_err()
    );
    // Same as above: the paused reservation must keep running while the
    // cancellation commits, so it can observe the cancellation.
    let (cancelled, ended) = tokio::join!(
        crate::runs::cancellation::request_cancellation(database, &first.run_id),
        tokio::time::timeout(Duration::from_secs(3), waiting),
    );
    cancelled.unwrap();
    let error = ended
        .unwrap()
        .err()
        .expect("cancellation ends the capacity wait");
    assert!(
        error
            .downcast_ref::<crate::runs::cancellation::RunCancelled>()
            .is_some(),
        "cancellation ended the wait with another error: {error:#}"
    );
    assert!(
        wait_or_fail(
            &context,
            &second.run_id,
            Instant::now(),
            pools::Failure::PoolBusy.into()
        )
        .await
        .is_err(),
        "an expired wait stays bounded"
    );
    held.not_sent(database).await.unwrap();
    original_fixture::terminal(database, &third.run_id).await;
    assert_eq!(
        crate::runs::lifecycle::status(database, &third.run_id)
            .await
            .unwrap(),
        Some(kanto_contracts::runs::RunLifecycleState::Completed)
    );
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        1,
        "only the normally admitted operation sends inference"
    );
    let request = crate::runs::service::load_execution(database, &second.run_id)
        .await
        .unwrap()
        .unwrap()
        .1;
    crate::tasks::limits::reserve_model(database, &second.run_id)
        .await
        .unwrap();
    let holding_op = operation(request);
    let (_, held) = holding_op.reserve(&context, &second.run_id).await.unwrap();
    let deadline_run = f.queue_intent(intent, "pool-deadline").await;
    crate::runs::lifecycle::mark_running(database, &deadline_run.run_id)
        .await
        .unwrap();
    crate::tasks::limits::reserve_model(database, &deadline_run.run_id)
        .await
        .unwrap();
    let mut deadline_op = operation(
        crate::runs::service::load_execution(database, &deadline_run.run_id)
            .await
            .unwrap()
            .unwrap()
            .1,
    );
    deadline_op.wait_deadline = Instant::now() + Duration::from_millis(200);
    let deadline_error = tokio::time::timeout(
        Duration::from_secs(5),
        deadline_op.reserve(&context, &deadline_run.run_id),
    )
    .await
    .expect("bounded queue expires")
    .err()
    .expect("capacity is still held");
    assert!(waits_for_capacity(&deadline_error));
    held.not_sent(database).await.unwrap();
    crate::runs::lifecycle::settle(
        database,
        &deadline_run.run_id,
        crate::runs::lifecycle::TerminalStatus::Failed,
        Some("Queue deadline expired"),
    )
    .await
    .unwrap();
    crate::runs::lifecycle::settle(
        database,
        &first.run_id,
        crate::runs::lifecycle::TerminalStatus::Cancelled,
        None,
    )
    .await
    .unwrap();
    crate::runs::lifecycle::settle(
        database,
        &second.run_id,
        crate::runs::lifecycle::TerminalStatus::Completed,
        None,
    )
    .await
    .unwrap();
    f.close().await;
}

#[tokio::test]
async fn abandoned_failed_settlement_releases_capacity_without_refunding_usage() {
    let f = original_fixture::fixture().await;
    let accepted = f.queue("failed-accounting").await;
    let database = &f.resources.store.database;
    let context = f.context();
    crate::runs::lifecycle::mark_running(database, &accepted.run_id)
        .await
        .unwrap();
    crate::tasks::limits::reserve_model(database, &accepted.run_id)
        .await
        .unwrap();
    let runtime = crate::runs::coordinator::resolve_runtimes(
        &context,
        "owner",
        Some("custom"),
        Some("original-model"),
        Some("original-account"),
    )
    .await
    .unwrap()
    .remove(0);
    let messages = vec![ChatMessage::text(
        kanto_contracts::providers::wire::ChatRole::User,
        "test",
    )];
    let operation = LogicalOperation::load(
        &context,
        &runtime,
        "original-model",
        "original-account",
        &accepted.run_id,
        &messages,
        &[],
        None,
        crate::runs::execution::TurnPurpose::Answer,
    )
    .await
    .unwrap();
    let (_, receipt) = operation.reserve(&context, &accepted.run_id).await.unwrap();
    receipt
        .begin_generation(database, &accepted.run_id)
        .await
        .unwrap();
    crate::runs::events::append_event(
        database,
        &accepted.run_id,
        &AgentEvent::AssistantDelta {
            text: "retained prefix".into(),
        },
    )
    .await
    .unwrap();
    sqlx::query("create trigger refuse_provider_settlement before update of state on provider_route_reservations when old.state='dispatching' begin select raise(abort,'fixture settlement failure'); end").execute(database.sqlite_pool().unwrap()).await.unwrap();
    assert!(receipt.settle(database).await.is_err());
    assert!(
        crate::storage::db::queries::providers::pools::has_active_run_reservations(
            database,
            &accepted.run_id
        )
        .await
        .unwrap()
    );
    sqlx::query("drop trigger refuse_provider_settlement")
        .execute(database.sqlite_pool().unwrap())
        .await
        .unwrap();
    crate::runs::coordinator::ensure_run_started(&context, &accepted.run_id)
        .await
        .unwrap();
    let (state, tokens): (String, i64) =
        sqlx::query_as("select state,tokens from provider_route_reservations where run_id=$1")
            .bind(&accepted.run_id)
            .fetch_one(database.sqlite_pool().unwrap())
            .await
            .unwrap();
    assert_eq!(state, "unknown");
    assert!(tokens > 0, "uncertain dispatched usage is not refunded");
    let rows = crate::storage::db::queries::conversations::load_chat(database, accepted.chat_id)
        .await
        .unwrap();
    assert!(rows.iter().any(|row| row.content == "retained prefix"));
    f.positive().await;
    f.close().await;
}

#[test]
fn only_account_or_pool_concurrency_is_worth_waiting_for() {
    let blocked = |reasons: Vec<RouteUnavailable>| {
        anyhow::Error::new(pools::Failure::NoRoutes(vec![
            kanto_contracts::providers::pools::RoutePreflight {
                target_id: "target".into(),
                provider_id: "custom".into(),
                account_id: "account".into(),
                model_id: "model".into(),
                reasons,
            },
        ]))
    };
    assert!(waits_for_capacity(&blocked(vec![
        RouteUnavailable::SharedCapacity
    ])));
    // Capacity that frees when an operation ends is the only transient cause;
    // anything that stays true until reconfigured fails at once.
    assert!(!waits_for_capacity(&blocked(vec![
        RouteUnavailable::SharedCapacity,
        RouteUnavailable::QuotaExhausted
    ])));
    assert!(!waits_for_capacity(&blocked(vec![
        RouteUnavailable::QuotaExhausted
    ])));
    assert!(!waits_for_capacity(&blocked(vec![])));
    assert!(!waits_for_capacity(&anyhow::anyhow!("unrelated failure")));
    assert!(waits_for_capacity(&anyhow::Error::new(
        pools::Failure::PoolBusy
    )));
    assert!(!waits_for_capacity(&anyhow::Error::new(
        pools::Failure::Unavailable(RouteUnavailable::PoolLimit)
    )));
}
