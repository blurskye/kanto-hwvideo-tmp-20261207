//! Goal persistence and follow-up planning admission through the HTTP client.

use super::*;
use crate::app::tests::*;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc,
};

#[test]
fn unconfirmed_planning_admission_keeps_the_goal_but_fails_the_command() {
    // The exact E2E shape: goal/create succeeds and the daemon processes
    // the follow-up /plan start (so a run may well have been admitted),
    // but the response is HTTP 500. The client cannot prove non-submission,
    // so the command must confirm only the saved goal on stdout and fail.
    let admitted = Arc::new(AtomicBool::new(false));
    let daemon_admitted = Arc::clone(&admitted);
    let daemon = ScriptedDaemon::start(move |path, body| match path {
        "/api/conversations/goal/create" => ScriptReply::Json(
            200,
            serde_json::json!({
                "chat_id": 7,
                "revision": 1,
                "value": body["value"].clone(),
            }),
        ),
        "/api/app/runtime/default/load" | "/api/app/chat/runtime/load" => {
            ScriptReply::Json(200, serde_json::Value::Null)
        }
        "/api/v3/agent/composer/submit" => {
            daemon_admitted.store(true, Ordering::SeqCst);
            ScriptReply::Json(500, serde_json::json!(null))
        }
        _ => ScriptReply::Json(404, serde_json::json!(null)),
    });
    let session = fixture_session(&daemon.origin);
    let runtime = runtime();
    let mut output = Vec::new();
    let mut error = Vec::new();
    let result = runtime
        .block_on(run_goal(
            &session,
            &local_target(),
            None,
            false,
            vec!["Ship".into(), "safely".into()],
            None,
            &mut output,
            &mut error,
        ))
        .map_err(|e| format!("{e:#}"));
    assert!(
        result.is_err(),
        "a planning admission that cannot be confirmed must fail the command"
    );
    let message = result.unwrap_err();
    assert!(
        message.contains("Couldn't confirm the run started"),
        "{message}"
    );
    assert!(
        !message.contains("not submitted"),
        "the propagated error must not assert non-submission: {message}"
    );
    assert!(
        admitted.load(Ordering::SeqCst),
        "the fixture must show the daemon processed the start before failing"
    );
    let stdout = String::from_utf8(output).unwrap();
    let stderr = String::from_utf8(error).unwrap();
    assert_eq!(
        stdout, "Goal · chat 7 · version 1\nShip safely\nApplies to new runs.\n",
        "stdout must confirm only the saved goal"
    );
    assert!(stderr.contains("goal saved"), "{stderr}");
    assert!(stderr.contains("couldn't confirm"), "{stderr}");
    assert!(
        stderr.contains(&kanto_client::connection::ClientError::Rejected(500).to_string()),
        "{stderr}"
    );
    assert!(
        !stderr.contains("not submitted") && !stderr.contains("not be submitted"),
        "must not assert the planning run was never submitted: {stderr}"
    );
    let requests = daemon.requests();
    assert_eq!(requests[0].0, "/api/conversations/goal/create");
    assert_eq!(requests[0].1["value"], "Ship safely");
    let starts: Vec<_> = requests
        .iter()
        .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
        .collect();
    assert_eq!(
        starts.len(),
        1,
        "planning is submitted exactly once with no automatic retry"
    );
    assert_eq!(starts[0].1["submitted"]["intent"]["chat_id"], 7);
    assert_eq!(starts[0].1["submitted"]["intent"]["mode"], "plan");
    assert_eq!(starts[0].1["submitted"]["intent"]["prompt"], "Ship safely");
}

#[test]
fn lost_start_response_is_unconfirmed_and_never_called_unsubmitted() {
    // Transport loss after the daemon accepted the start request: the CLI
    // has no receipt, so it keeps the saved goal, fails nonzero, and does
    // not claim the run does not exist or retry it.
    let admitted = Arc::new(AtomicBool::new(false));
    let daemon_admitted = Arc::clone(&admitted);
    let daemon = ScriptedDaemon::start(move |path, body| match path {
        "/api/conversations/goal/create" => ScriptReply::Json(
            200,
            serde_json::json!({
                "chat_id": 7,
                "revision": 1,
                "value": body["value"].clone(),
            }),
        ),
        "/api/app/runtime/default/load" | "/api/app/chat/runtime/load" => {
            ScriptReply::Json(200, serde_json::Value::Null)
        }
        "/api/v3/agent/composer/submit" => {
            daemon_admitted.store(true, Ordering::SeqCst);
            ScriptReply::Lost
        }
        _ => ScriptReply::Json(404, serde_json::json!(null)),
    });
    let session = fixture_session(&daemon.origin);
    let runtime = runtime();
    let mut output = Vec::new();
    let mut error = Vec::new();
    let result = runtime
        .block_on(run_goal(
            &session,
            &local_target(),
            None,
            false,
            vec!["Ship".into(), "safely".into()],
            None,
            &mut output,
            &mut error,
        ))
        .map_err(|e| format!("{e:#}"));
    assert!(
        result.is_err(),
        "a lost admission response must fail the command"
    );
    let message = result.unwrap_err();
    assert!(
        message.contains("Couldn't confirm the run started"),
        "{message}"
    );
    assert!(
        !message.contains("not submitted"),
        "the propagated error must not assert non-submission: {message}"
    );
    assert!(admitted.load(Ordering::SeqCst));
    let stdout = String::from_utf8(output).unwrap();
    let stderr = String::from_utf8(error).unwrap();
    assert_eq!(
        stdout, "Goal · chat 7 · version 1\nShip safely\nApplies to new runs.\n",
        "stdout must confirm only the saved goal"
    );
    assert!(stderr.contains("goal saved"), "{stderr}");
    assert!(stderr.contains("couldn't confirm"), "{stderr}");
    assert!(
        stderr.contains(&kanto_client::connection::ClientError::Offline.to_string()),
        "{stderr}"
    );
    assert!(
        !stderr.contains("not submitted") && !stderr.contains("not be submitted"),
        "must not assert the planning run was never submitted: {stderr}"
    );
    let starts = daemon
        .requests()
        .iter()
        .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
        .count();
    assert_eq!(starts, 1, "a lost response must not be retried");
}

#[test]
fn rejected_goal_save_still_fails_without_starting_a_plan() {
    let daemon = ScriptedDaemon::start(|path, _| match path {
        "/api/conversations/goal/create" => ScriptReply::Json(500, serde_json::json!(null)),
        _ => ScriptReply::Json(404, serde_json::json!(null)),
    });
    let session = fixture_session(&daemon.origin);
    let runtime = runtime();
    let mut output = Vec::new();
    let mut error = Vec::new();
    let result = runtime
        .block_on(run_goal(
            &session,
            &local_target(),
            None,
            false,
            vec!["unstoreable".into()],
            None,
            &mut output,
            &mut error,
        ))
        .map_err(|e| format!("{e:#}"));
    assert!(result.is_err(), "a refused goal save must propagate");
    assert!(output.is_empty());
    assert!(
        error.is_empty(),
        "a refused goal save issues no partial-save notice"
    );
    assert!(
        !daemon
            .requests()
            .iter()
            .any(|(path, _)| path == "/api/v3/agent/composer/submit"),
        "no planning run may start when the goal itself was refused"
    );
}

#[test]
fn acknowledged_planning_run_is_still_consumed() {
    let daemon = ScriptedDaemon::start(|path, body| match path {
        "/api/conversations/goal/create" => ScriptReply::Json(
            200,
            serde_json::json!({
                "chat_id": 7,
                "revision": 1,
                "value": body["value"].clone(),
            }),
        ),
        "/api/app/runtime/default/load" => ScriptReply::Json(200, serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => composer_ack(body, "run-plan"),
        "/api/app/chat/runtime/load" => ScriptReply::Json(
            200,
            serde_json::json!({
                "chat_id": 7, "agent_id": "a", "provider_id": "p", "model_id": "m",
                "thinking_variant": kanto_contracts::providers::ThinkingVariant::Default,
                "worktree": "linked-checkout"
            }),
        ),
        kanto_contracts::daemon::observation::RUN_EVENTS => {
            let payload = stream_frame(serde_json::json!({
                "sequence": 1,
                "event": {"type": "assistant_delta", "text": "Plan ready"}
            }));
            let payload = [
                payload,
                stream_frame(serde_json::json!({
                    "sequence": 2,
                    "event": {"type": "assistant_message_completed"}
                })),
            ]
            .concat();
            let payload = [
                payload,
                stream_frame(serde_json::json!({
                    "sequence": 3,
                    "event": {"type": "run_completed"}
                })),
            ]
            .concat();
            ScriptReply::Stream(payload)
        }
        _ => ScriptReply::Json(404, serde_json::json!(null)),
    });
    let session = fixture_session(&daemon.origin);
    let runtime = runtime();
    let mut output = Vec::new();
    let mut error = Vec::new();
    runtime
        .block_on(run_goal(
            &session,
            &local_target(),
            None,
            false,
            vec!["Ship".into(), "safely".into()],
            None,
            &mut output,
            &mut error,
        ))
        .map_err(|e| format!("{e:#}"))
        .expect("an acknowledged planning run must be consumed");
    let stdout = String::from_utf8(output).unwrap();
    let stderr = String::from_utf8(error).unwrap();
    assert!(stdout.contains("Goal · chat 7 · version 1"), "{stdout}");
    assert!(stdout.contains("Plan ready"), "{stdout}");
    assert!(
        stderr.contains("run-plan"),
        "the acknowledged run receipt must be preserved: {stderr}"
    );
    let requests = daemon.requests();
    let starts: Vec<_> = requests
        .iter()
        .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
        .collect();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0].1["submitted"]["intent"]["worktree"],
        "linked-checkout"
    );
    let streams: Vec<_> = requests
        .iter()
        .filter(|(path, _)| path == kanto_contracts::daemon::observation::RUN_EVENTS)
        .collect();
    assert_eq!(
        streams.len(),
        1,
        "the acknowledged run must be subscribed once"
    );
    assert_eq!(streams[0].1["run_id"], "run-plan");
    assert_eq!(streams[0].1["after_sequence"], 0);
}

#[test]
fn acknowledged_run_stream_failure_still_fails_and_keeps_the_receipt() {
    // Admission is acknowledged, so the run is durably submitted and any
    // later stream failure must propagate (it is not an admission case).
    let daemon = ScriptedDaemon::start(|path, body| match path {
        "/api/conversations/goal/create" => ScriptReply::Json(
            200,
            serde_json::json!({
                "chat_id": 7,
                "revision": 1,
                "value": body["value"].clone(),
            }),
        ),
        "/api/app/runtime/default/load" => ScriptReply::Json(200, serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => composer_ack(body, "run-plan"),
        "/api/app/chat/runtime/load" => ScriptReply::Json(200, serde_json::Value::Null),
        kanto_contracts::daemon::observation::RUN_EVENTS => {
            ScriptReply::Json(500, serde_json::json!(null))
        }
        _ => ScriptReply::Json(404, serde_json::json!(null)),
    });
    let session = fixture_session(&daemon.origin);
    let runtime = runtime();
    let mut output = Vec::new();
    let mut error = Vec::new();
    let result = runtime
        .block_on(run_goal(
            &session,
            &local_target(),
            None,
            false,
            vec!["Ship".into(), "safely".into()],
            None,
            &mut output,
            &mut error,
        ))
        .map_err(|e| format!("{e:#}"));
    assert!(
        result.is_err(),
        "a failure after acknowledged admission must still fail the command"
    );
    let stdout = String::from_utf8(output).unwrap();
    let stderr = String::from_utf8(error).unwrap();
    assert_eq!(
        stdout,
        "Goal · chat 7 · version 1\nShip safely\nApplies to new runs.\n"
    );
    assert!(
        stderr.contains("run-plan"),
        "the known receipt must survive the stream failure: {stderr}"
    );
    assert!(
        result
            .unwrap_err()
            .contains(&kanto_client::connection::ClientError::Rejected(500).to_string()),
        "{stderr}"
    );
    let requests = daemon.requests();
    assert_eq!(
        requests
            .iter()
            .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
            .count(),
        1
    );
    assert_eq!(
        requests
            .iter()
            .filter(|(path, _)| path == kanto_contracts::daemon::observation::RUN_EVENTS)
            .count(),
        1,
        "a failed stream must not be resubscribed automatically"
    );
}
