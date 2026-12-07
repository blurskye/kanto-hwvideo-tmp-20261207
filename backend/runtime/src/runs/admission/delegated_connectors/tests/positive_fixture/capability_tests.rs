//! Authority regressions registered once, beside positive_fixture, in the original delegated
//! connector tests hub. Shared fixture imports must not duplicate these regressions under
//! unrelated test owners.
use super::positive_fixture::{
    assert_catalog, assert_decoded, at_with_descriptor, descriptor, fixture, intent, terminal,
    tool_or_answer, Fixture,
};
use crate::{
    providers::{
        inference::{admission as single, client, framing::StreamFraming},
        Model, ModelProtocol,
    },
    runs::{admission, coordinator, lifecycle},
    storage::db::{queries, test_support},
};
use kanto_contracts::{
    providers::{
        pools::{CapabilityRequirements, ModelSelection, PreflightPool, RouteUnavailable},
        wire::{
            ChatMessage, ChatRequest, ChatRole, ChatStreamEvent, FinishReason, ToolChoice,
            ToolDefinition,
        },
    },
    runs::RunLifecycleState,
};
use serde_json::{json, Value};
use std::{
    sync::{atomic::Ordering, Arc},
    time::Duration,
};

fn read_definition() -> ToolDefinition {
    crate::tools::registry::builtin_tools()
        .iter()
        .find(|t| t.name == "file_read")
        .unwrap()
        .clone()
}
fn request(choice: ToolChoice) -> ChatRequest {
    ChatRequest {
        operation_output_budget: None,
        cache_key: None,
        realtime_call: None,
        realtime_text_only: false,
        provider_id: "custom".into(),
        account_id: Some("original-account".into()),
        model_id: "original-model".into(),
        api_key: String::new(),
        messages: vec![ChatMessage::text(
            ChatRole::User,
            "Return the requested file-read call; do not claim the file was read.",
        )],
        thinking_variant: None,
        speed_variant: None,
        tools: vec![read_definition()],
        tool_choice: choice,
    }
}
async fn decoded(f: &Fixture) -> Model {
    client::selected_model(
        &f.resources.store.database,
        &request(ToolChoice::Auto),
        "owner",
        None,
    )
    .await
    .unwrap()
}
async fn preflight(f: &Fixture, forced: bool) -> Vec<RouteUnavailable> {
    let view = crate::providers::pools::preflight(
        &f.resources.store.database,
        "owner",
        PreflightPool {
            selection: ModelSelection::Direct {
                provider_id: "custom".into(),
                account_id: "original-account".into(),
                model_id: "original-model".into(),
                protocol: ModelProtocol::OpenAiCompatible,
            },
            requirements: CapabilityRequirements {
                tools: true,
                forced_tool_choice: forced,
                ..Default::default()
            },
        },
    )
    .await
    .unwrap();
    assert_eq!(view.routes.len(), 1);
    view.routes[0].reasons.clone()
}

#[tokio::test]
async fn actual_configured_decoder_does_not_trust_unused_forced_choice_metadata() {
    let mut unadvertised = descriptor("original-model");
    unadvertised.as_object_mut().unwrap().remove("capabilities");
    // Tool support and unrecognized top-level flags do not advertise forced choice.
    unadvertised["supported_parameters"] = json!(["tools"]);
    unadvertised["tool_choice"] = json!(true);
    unadvertised["forced_tool_choice"] = json!(true);
    let f = at_with_descriptor(&test_support::Fixture::sqlite().await, unadvertised).await;
    assert_decoded(&decoded(&f).await, false);
    assert!(preflight(&f, false).await.is_empty());
    assert_eq!(
        preflight(&f, true).await,
        [RouteUnavailable::ForcedChoiceUnsupported]
    );
    let model = decoded(&f).await;
    let adapter = crate::providers::adapters::find_adapter("custom", "").unwrap();
    let error = adapter
        .prepare_request(&model, &request(ToolChoice::Tool("file_read".into())), true)
        .err()
        .expect("unknown support is not force-enabled");
    assert!(error
        .to_string()
        .contains("does not support required or named tool choice"));
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        0,
        "decoded/preflight evidence never starts inference"
    );
    f.close().await;
}

#[tokio::test]
async fn actual_configured_decoder_accepts_shared_forced_choice_metadata() {
    for declaration in [
        json!({"supported_parameters":["tools","tool_choice"]}),
        json!({"capabilities":{"supports":{"forced_tool_choice":true}}}),
    ] {
        let mut advertised = descriptor("original-model");
        advertised.as_object_mut().unwrap().remove("capabilities");
        advertised
            .as_object_mut()
            .unwrap()
            .extend(declaration.as_object().unwrap().clone());
        let f = at_with_descriptor(&test_support::Fixture::sqlite().await, advertised).await;
        let model = decoded(&f).await;
        assert_decoded(&model, true);
        assert!(preflight(&f, false).await.is_empty());
        assert!(preflight(&f, true).await.is_empty());
        let adapter = crate::providers::adapters::find_adapter("custom", "").unwrap();
        for (choice, expected) in [
            (ToolChoice::Required, json!("required")),
            (
                ToolChoice::Tool("file_read".into()),
                json!({"type":"function","function":{"name":"file_read"}}),
            ),
        ] {
            let body = adapter
                .prepare_request(&model, &request(choice), true)
                .unwrap()
                .body;
            assert_eq!(body["tool_choice"], expected);
        }
        assert_eq!(
            f.calls.load(Ordering::SeqCst),
            0,
            "decoded/preflight evidence never starts inference"
        );
        f.close().await;
    }
}

#[tokio::test]
async fn actual_decoded_choice_lowers_and_fragmented_tool_frames_finish_in_received_order() {
    use crate::providers::protocols::ProviderStreamParser;
    let f = fixture().await;
    assert_catalog(&f.context(), "original-model", "original-account").await;
    assert!(preflight(&f, true).await.is_empty());
    let model = decoded(&f).await;
    let adapter = crate::providers::adapters::find_adapter("custom", "").unwrap();
    for choice in [ToolChoice::Required, ToolChoice::Tool("file_read".into())] {
        let intent = request(choice.clone());
        let body = adapter.prepare_request(&model, &intent, true).unwrap().body;
        match choice {
            ToolChoice::Required => assert_eq!(body["tool_choice"], "required"),
            ToolChoice::Tool(_) => assert_eq!(
                body["tool_choice"],
                json!({"type":"function","function":{"name":"file_read"}})
            ),
            _ => unreachable!(),
        }
        let wire = tool_or_answer(&body);
        let mut parser =
            crate::providers::protocols::ProtocolStreamParser::new(model.protocol, intent.tools);
        let mut events = Vec::new();
        for character in wire.chars() {
            events.extend(parser.push(&character.to_string()).unwrap());
        }
        // Compatible tools are buffered by the pinned parser until finish().
        assert!(!events
            .iter()
            .any(|e| matches!(e, ChatStreamEvent::ToolCall { .. })));
        events.extend(parser.finish().unwrap());
        let calls: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                ChatStreamEvent::ToolCall { call } => Some(call),
                _ => None,
            })
            .collect();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].name, "file_read");
        assert_eq!(calls[0].arguments, json!({"path":"allowed.txt"}));
        let mut framing = StreamFraming::default();
        for event in &events {
            framing.observe(event);
        }
        assert!(framing.successful());
        assert_eq!(framing.closing(), Some(ChatStreamEvent::Done));
        assert!(events.iter().any(|e| matches!(
            e,
            ChatStreamEvent::Finish {
                reason: FinishReason::ToolCalls
            }
        )));
        let mut followup = body;
        followup["messages"].as_array_mut().unwrap().push(
            json!({"role":"tool","tool_call_id":"original-tool","content":"previous result"}),
        );
        assert_eq!(
            tool_or_answer(&followup),
            wire,
            "history cannot override this turn's forced choice"
        );
    }
    assert_eq!(f.calls.load(Ordering::SeqCst), 0);
    f.close().await;
}

// SAME accepted one-operation writer/caller/custody/lifecycle, not a bare
// AuthenticatedCaller pretending to authorize typed Generation or a raw-client probe.
async fn stream_original(
    f: Fixture,
    operation: &str,
    intent: ChatRequest,
) -> (Fixture, single::AcceptedOperation, Vec<ChatStreamEvent>) {
    let (accepted, admission) = single::accept(
        &f.resources,
        &f.caller,
        single::IntentBounds::new(operation, 60).unwrap(),
        &intent,
    )
    .await
    .unwrap();
    let (f, events) = stream_accepted(f, &accepted, admission, intent).await;
    (f, accepted, events)
}
async fn stream_accepted(
    f: Fixture,
    accepted: &single::AcceptedOperation,
    admission: crate::resources::Admission,
    intent: ChatRequest,
) -> (Fixture, Vec<ChatStreamEvent>) {
    let resources = f.resources.clone();
    let original = accepted.clone();
    let mut task = f
        .resources
        .handles
        .lifecycle
        .spawn(
            crate::resources::OwnedWork::ProviderStream,
            None,
            async move {
                let _admission = admission;
                let (tx, mut rx) = tokio::sync::mpsc::channel(client::STREAM_QUEUE);
                let guard: Arc<dyn crate::configuration::network::HttpDispatchGuard> =
                    Arc::new(original.clone());
                let control = client::OperationControl::new();
                // The transport waits whenever the bounded queue is full, so the
                // reader runs while it produces, not after it returned.
                let (streamed, events) = tokio::join!(
                    client::stream_chat_inner(
                        &resources.store.database,
                        &resources.credentials,
                        &resources.handles.provider_sessions,
                        &resources.handles.provider_operations,
                        intent,
                        "owner",
                        Some(original.catalog_revision()),
                        &control,
                        tx,
                        guard,
                    ),
                    async {
                        let mut events = Vec::new();
                        while let Some(mut event) = rx.recv().await {
                            original.record(&mut event).await.unwrap();
                            events.push(event);
                        }
                        events
                    }
                );
                streamed.unwrap();
                events
            },
        )
        .unwrap();
    let result = match tokio::time::timeout(Duration::from_secs(10), &mut task).await {
        Ok(result) => result,
        Err(_) => {
            task.abort();
            let result = task.await;
            f.close().await;
            panic!("provider stream did not finish within the bound: {result:?}");
        }
    };
    match result {
        Ok(events) => (f, events),
        Err(error) => {
            f.close().await;
            panic!("provider stream failed to join: {error}");
        }
    }
}

#[tokio::test]
async fn an_original_stream_longer_than_the_reader_queue_is_read_while_it_streams() {
    const EVENTS: usize = client::STREAM_QUEUE + 4;
    let f = fixture().await;
    let mut intent = request(ToolChoice::Auto);
    intent.messages = vec![ChatMessage::text(
        ChatRole::User,
        format!("ORIGINAL_MANY_EVENTS {EVENTS}"),
    )];
    let (f, accepted, events) = stream_original(f, "original-many-events", intent).await;
    let text = events
        .iter()
        .filter_map(|e| match e {
            ChatStreamEvent::Delta { text } => Some(text.as_str()),
            _ => None,
        })
        .collect::<String>();
    assert_eq!(
        text,
        (0..EVENTS).map(|n| format!("{n};")).collect::<String>(),
        "every event arrives once, in order"
    );
    let mut framing = StreamFraming::default();
    for event in &events {
        framing.observe(event);
    }
    assert!(framing.successful());
    accepted.settle(framing.successful()).await.unwrap();
    f.close().await;
}

#[tokio::test]
async fn concurrent_original_choice_acceptance_commits_one_identity_and_one_real_dispatch() {
    let f = fixture().await;
    let intent = request(ToolChoice::Tool("file_read".into()));
    let (first, second) = tokio::join!(
        single::accept(
            &f.resources,
            &f.caller,
            single::IntentBounds::new("contended-original-choice", 60).unwrap(),
            &intent
        ),
        single::accept(
            &f.resources,
            &f.caller,
            single::IntentBounds::new("contended-original-choice", 60).unwrap(),
            &intent
        ),
    );
    assert_eq!(usize::from(first.is_ok()) + usize::from(second.is_ok()), 1);
    let (accepted, admission) = first.ok().or_else(|| second.ok()).unwrap();
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        0,
        "acceptance itself never infers"
    );
    let (f, events) = stream_accepted(f, &accepted, admission, intent.clone()).await;
    let mut framing = StreamFraming::default();
    for event in &events {
        framing.observe(event);
    }
    assert!(framing.successful());
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, ChatStreamEvent::ToolCall { .. }))
            .count(),
        1
    );
    assert_eq!(
        events
            .iter()
            .filter(|e| matches!(e, ChatStreamEvent::Done))
            .count(),
        1
    );
    accepted.settle(framing.successful()).await.unwrap();
    assert!(single::accept(
        &f.resources,
        &f.caller,
        single::IntentBounds::new("contended-original-choice", 60).unwrap(),
        &intent
    )
    .await
    .is_err());
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}

#[tokio::test]
async fn already_dispatched_original_choice_cannot_authorize_a_second_generation_from_its_debit() {
    use crate::configuration::network::{HttpDispatchEffect, HttpDispatchGuard};
    let f = fixture().await;
    let (f, accepted, events) = stream_original(
        f,
        "nonreplayable-original-choice",
        request(ToolChoice::Required),
    )
    .await;
    let mut framing = StreamFraming::default();
    for event in &events {
        framing.observe(event);
    }
    assert!(framing.successful());
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        1,
        "the original real request began before this guard regression"
    );
    // Dispatching custody is NOT authority for another body/effect. No second
    // request is sent by this regression; it probes the typed guard only.
    let duplicate = accepted
        .authorize_effect(HttpDispatchEffect::Generation)
        .await;
    accepted.settle(framing.successful()).await.unwrap();
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
    assert!(duplicate.is_err(), "an already-begun original operation must not authorize a second generation from its existing debit");
}

#[tokio::test]
async fn named_and_required_original_http_choices_produce_actual_calls_without_claiming_file_effects(
) {
    for choice in [ToolChoice::Required, ToolChoice::Tool("file_read".into())] {
        let f = fixture().await;
        let intent = request(choice);
        let (f, accepted, events) = stream_original(f, "original-choice", intent.clone()).await;
        let mut framing = StreamFraming::default();
        for event in &events {
            framing.observe(event);
        }
        assert!(framing.successful());
        assert_eq!(
            events
                .iter()
                .filter(|e| matches!(e, ChatStreamEvent::Done))
                .count(),
            1
        );
        let calls: Vec<_> = events
            .iter()
            .filter_map(|e| match e {
                ChatStreamEvent::ToolCall { call } => Some(call),
                _ => None,
            })
            .collect();
        assert_eq!(calls.len(), 1);
        assert_eq!(
            (calls[0].id.as_str(), calls[0].name.as_str()),
            ("original-tool", "file_read")
        );
        assert_eq!(calls[0].arguments, json!({"path":"allowed.txt"}));
        accepted.settle(framing.successful()).await.unwrap();
        assert!(single::accept(
            &f.resources,
            &f.caller,
            single::IntentBounds::new("original-choice", 60).unwrap(),
            &intent
        )
        .await
        .is_err());
        assert_eq!(f.calls.load(Ordering::SeqCst), 1);
        assert!(
            !f.root.join("allowed.txt").exists(),
            "direct inference proposes a call; only the native tool owner executes it"
        );
        let mut tx = f.resources.store.database.transaction().await.unwrap();
        let pressure =
            queries::providers::pools::pressure(&mut tx, Some("original-account"), None, None)
                .await
                .unwrap();
        assert_eq!(
            (pressure.active, pressure.attempts, pressure.tokens),
            (0, 1, 101000)
        );
        tx.rollback().await.unwrap();
        f.close().await;
    }
}

#[tokio::test]
async fn original_eof_remains_unknown_and_cannot_replay_or_readmit() {
    let f = fixture().await;
    let mut intent = request(ToolChoice::Auto);
    intent.messages = vec![ChatMessage::text(ChatRole::User, "ORIGINAL_CAPABILITY_EOF")];
    let (f, accepted, events) = stream_original(f, "original-eof", intent.clone()).await;
    let mut framing = StreamFraming::default();
    for event in &events {
        framing.observe(event);
    }
    assert!(!framing.successful());
    assert!(events.iter().any(
        |e| matches!(e, ChatStreamEvent::Delta { text } if text == "original partial 雪\r\n")
    ));
    assert!(!events
        .iter()
        .any(|e| matches!(e, ChatStreamEvent::Done | ChatStreamEvent::ToolCall { .. })));
    accepted.settle(framing.successful()).await.unwrap();
    assert!(single::accept(
        &f.resources,
        &f.caller,
        single::IntentBounds::new("original-eof", 60).unwrap(),
        &intent
    )
    .await
    .is_err());
    let mut tx = f.resources.store.database.transaction().await.unwrap();
    let pressure =
        queries::providers::pools::pressure(&mut tx, Some("original-account"), None, None)
            .await
            .unwrap();
    assert_eq!(
        (pressure.active, pressure.attempts, pressure.tokens),
        (0, 1, 101000)
    );
    tx.rollback().await.unwrap();
    // The unknown outcome keeps its usage and no-replay record but no longer holds the
    // account slot, so a different operation is admitted.
    {
        // Dropped before the fixture closes, so its slot is not owned work at shutdown.
        let (other, _other_slot) = single::accept(
            &f.resources,
            &f.caller,
            single::IntentBounds::new("not-a-retry-grant", 60).unwrap(),
            &intent,
        )
        .await
        .unwrap();
        other.settle(false).await.unwrap();
    }
    assert_eq!(f.calls.load(Ordering::SeqCst), 1);
    f.close().await;
}

#[tokio::test]
async fn completed_original_native_turn_releases_capacity_before_distinct_positive_work() {
    let f = fixture().await;
    f.positive().await;
    assert!(preflight(&f, true).await.is_empty());
    let mut tx = f.resources.store.database.transaction().await.unwrap();
    let pressure =
        queries::providers::pools::pressure(&mut tx, Some("original-account"), None, None)
            .await
            .unwrap();
    assert_eq!(
        (pressure.active, pressure.attempts, pressure.tokens),
        // The answer uses the ordinary provider ledger and releases its active capacity.
        (0, 1, 101000)
    );
    tx.rollback().await.unwrap();
    let accepted = admission::admit_agent_chat(
        &f.context(),
        f.caller.principal(),
        intent(),
        admission::AdmissionScope::Conversation,
    )
    .await
    .unwrap();
    terminal(&f.resources.store.database, &accepted.run_id).await;
    assert_eq!(
        lifecycle::status(&f.resources.store.database, &accepted.run_id)
            .await
            .unwrap(),
        Some(RunLifecycleState::Completed)
    );
    assert_eq!(f.calls.load(Ordering::SeqCst), 2);
    coordinator::ensure_run_started(&f.context(), &accepted.run_id)
        .await
        .unwrap();
    assert_eq!(
        f.calls.load(Ordering::SeqCst),
        2,
        "observing the original run never sends again"
    );
    f.close().await;
}
