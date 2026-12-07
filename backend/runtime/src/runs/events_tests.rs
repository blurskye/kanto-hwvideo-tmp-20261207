//! Event-shape contracts: durable tool lifecycle and
//! lifecycle events stay readable across versions.
use crate::conversations::StoredMessage;
use crate::runs::coordinator::utf8_prefix;
use crate::runs::events::{events_after, record_tool_result};
use crate::storage::db::{queries::runs as repo, test_support::Fixture};
use kanto_contracts::providers::wire::{ChatMessage, ToolCall};
use kanto_contracts::runs::{AgentEvent, ToolOutcome};
use kanto_contracts::tools::ToolPresentation;

#[test]
fn old_context_events_default_missing_costs() {
    let event: AgentEvent = serde_json::from_value(serde_json::json!({
        "type": "context_usage",
        "provider_id": "provider",
        "model_id": "model",
        "input_tokens": 10,
        "output_tokens": 2,
        "context_window": 100
    }))
    .unwrap();
    assert!(matches!(
        event,
        AgentEvent::ContextUsage {
            input_cost: None,
            cache_read_cost: None,
            ..
        }
    ));
}

#[test]
fn streamed_tool_arguments_are_utf8_safely_bounded() {
    assert_eq!(utf8_prefix("abc", 2), "ab");
    assert_eq!(utf8_prefix("éclair", 1), "");
    assert_eq!(utf8_prefix("éclair", 2), "é");
}

#[test]
fn tool_lifecycle_events_are_durable_and_backward_compatible() {
    let started = AgentEvent::ToolStarted {
        call_id: "call-1".into(),
        name: "file_read".into(),
        target: Some("src/lib.rs".into()),
        presentation_json: Some("{\"kind\":\"read\"}".into()),
    };
    assert_eq!(
        serde_json::from_str::<AgentEvent>(&serde_json::to_string(&started).unwrap()).unwrap(),
        started
    );
    let old_result: AgentEvent = serde_json::from_value(serde_json::json!({
        "type":"tool_result",
        "call_id":"call-1",
        "name":"file_read",
        "output":"content",
        "ok":true
    }))
    .unwrap();
    assert!(matches!(
        old_result,
        AgentEvent::ToolResult {
            outcome: None,
            duration_ms: None,
            ..
        }
    ));
}

#[test]
fn lifecycle_events_round_trip_and_terminal_states_are_explicit() {
    let event = AgentEvent::ChildRunStarted {
        run_id: "child".into(),
        agent_id: "reviewer".into(),
        agent_name: "Vega".into(),
        task: "Check the sources".into(),
        depth: 1,
    };
    assert_eq!(
        serde_json::from_str::<AgentEvent>(&serde_json::to_string(&event).unwrap()).unwrap(),
        event
    );
}

#[tokio::test]
async fn unfinished_tool_projection_ignores_settled_and_unrelated_output() {
    let (fixture, _, _) = run_with_call("projection-run").await;
    let db = &fixture.database;
    for n in 0..40 {
        for event in [
            serde_json::json!({"type":"thinking_delta","text":"雪".repeat(8192)}),
            serde_json::json!({"type":"tool_started","call_id":format!("done-{n}"),"name":"file_read"}),
            serde_json::json!({"type":"tool_result","call_id":format!("done-{n}"),"output":"large".repeat(8192),"ok":true,"name":"file_read"}),
        ] {
            repo::append_agent_event(db, "projection-run", &event.to_string())
                .await
                .unwrap();
        }
    }
    repo::append_agent_event(
        db,
        "projection-run",
        r#"{"type":"tool_started","call_id":"open","name":"file_read","target":"a.txt"}"#,
    )
    .await
    .unwrap();
    let open = repo::events::unfinished_tools(db, "projection-run")
        .await
        .unwrap();
    assert_eq!(
        open,
        vec![(
            "open".into(),
            "file_read".into(),
            Some("a.txt".into()),
            None
        )]
    );
    crate::runs::events::persist_unfinished_tools(
        db,
        1,
        "projection-run",
        crate::runs::lifecycle::TerminalStatus::Interrupted,
        "Interrupted",
    )
    .await
    .unwrap();
    assert!(repo::events::unfinished_tools(db, "projection-run")
        .await
        .unwrap()
        .is_empty());
}

const FULL_OUTPUT: &str = "full result 雪 e\u{301}\r\nsecond line\n";

async fn run_with_call(run: &str) -> (Fixture, ToolCall, ToolPresentation) {
    let fixture = Fixture::sqlite().await;
    repo::submissions::fixture::insert_agent_run(&fixture.database, run, 1, "{}")
        .await
        .unwrap();
    let call = ToolCall {
        id: "call-1".into(),
        name: "file_read".into(),
        arguments: serde_json::json!({"path": "a.txt"}),
    };
    let presentation = crate::tools::presentation::presentation(&call).await;
    let mut assistant =
        ChatMessage::text(kanto_contracts::providers::wire::ChatRole::Assistant, "");
    assistant.tool_calls.push(call.clone());
    repo::reasoning::persist_answer_segment(
        &fixture.database,
        run,
        "",
        Some(&serde_json::to_string(&assistant).unwrap()),
    )
    .await
    .unwrap();
    (fixture, call, presentation)
}

async fn tool_rows(fixture: &Fixture) -> Vec<StoredMessage> {
    crate::storage::db::queries::conversations::load_chat(&fixture.database, 1)
        .await
        .unwrap()
        .into_iter()
        .filter(|message| message.role == "tool")
        .collect()
}

async fn tool_results(fixture: &Fixture, run: &str) -> Vec<AgentEvent> {
    events_after(&fixture.database, run, 0)
        .await
        .unwrap()
        .into_iter()
        .map(|(_, event)| event)
        .filter(|event| matches!(event, AgentEvent::ToolResult { .. }))
        .collect()
}

#[tokio::test]
async fn a_native_tool_result_commits_row_replay_and_event_together() {
    let (fixture, call, presentation) = run_with_call("tool-run").await;
    record_tool_result(
        &fixture.database,
        "tool-run",
        1,
        &call,
        &crate::tools::presentation::ok(FULL_OUTPUT),
        "bounded model view",
        &presentation,
        ToolOutcome::Success,
        7,
    )
    .await
    .unwrap();
    let rows = tool_rows(&fixture).await;
    assert_eq!(rows.len(), 1);
    assert_eq!(
        rows[0].content, FULL_OUTPUT,
        "the transcript row keeps the full output"
    );
    assert_eq!(rows[0].tool_success, Some(true));
    let replay: ChatMessage =
        serde_json::from_str(rows[0].provider_payload_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        replay.content, "bounded model view",
        "the provider replay carries the model-facing view"
    );
    assert_eq!(replay.tool_call_id.as_deref(), Some("call-1"));
    let results = tool_results(&fixture, "tool-run").await;
    assert_eq!(results.len(), 1);
    assert!(matches!(
        &results[0],
        AgentEvent::ToolResult {
            call_id,
            output,
            ok: true,
            outcome: Some(ToolOutcome::Success),
            duration_ms: Some(7),
            ..
        } if call_id == "call-1" && output == FULL_OUTPUT
    ));
}

/// Row and event are one write. If the event is refused, the already-run call
/// must not leave a result row behind: recovery would close the same call a
/// second time and the replay would carry two answers for one tool call.
#[tokio::test]
async fn a_refused_result_event_leaves_no_transcript_row_behind() {
    let (fixture, call, presentation) = run_with_call("refused-run").await;
    crate::storage::db::test_support::execute(
        &fixture.database,
        "create trigger fixture_reject_tool_result before insert on agent_run_events when json_extract(new.event_json,'$.type')='tool_result' begin select raise(abort,'fixture result event fault'); end",
    )
    .await
    .unwrap();
    let error = record_tool_result(
        &fixture.database,
        "refused-run",
        1,
        &call,
        &crate::tools::presentation::ok(FULL_OUTPUT),
        FULL_OUTPUT,
        &presentation,
        ToolOutcome::Success,
        7,
    )
    .await
    .expect_err("a refused result event must fail the settlement");
    assert!(format!("{error:#}").contains("fixture result event fault"));
    assert!(
        tool_rows(&fixture).await.is_empty(),
        "no result row may outlive its refused event"
    );
    assert!(tool_results(&fixture, "refused-run").await.is_empty());
}
