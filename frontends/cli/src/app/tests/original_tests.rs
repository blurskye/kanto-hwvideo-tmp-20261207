use super::*;
use kanto_contracts::runs::submissions::*;

#[test]
fn ordinary_cli_lost_ack_reconciles_original_once_without_resave_or_legacy_start() {
    let original = Arc::new(Mutex::new(None::<ComposerSubmissionReference>));
    let recorded = original.clone();
    let daemon = ScriptedDaemon::start(move |path, body| match path {
        "/api/app/chat/runtime/load" | "/api/app/runtime/default/load" => {
            ScriptReply::Json(200, serde_json::Value::Null)
        }
        "/api/conversations/access" => ScriptReply::Json(200, serde_json::Value::Null),
        "/api/v3/agent/composer/submit" => {
            let submitted: SubmitComposerRun =
                serde_json::from_value(body["submitted"].clone()).unwrap();
            assert!(submitted.reference.is_valid());
            assert_eq!(submitted.intent.prompt, "原文 e\u{301} 👩‍💻\r\n末尾\n");
            assert_eq!(submitted.intent.chat_id, 7);
            assert!(submitted.composer_draft.is_none());
            *recorded.lock().unwrap() = Some(submitted.reference);
            ScriptReply::Lost
        }
        "/api/v3/agent/composer/submission/status" => {
            let reference: ComposerSubmissionReference =
                serde_json::from_value(body["reference"].clone()).unwrap();
            assert_eq!(Some(&reference), recorded.lock().unwrap().as_ref());
            ScriptReply::Json(
                200,
                serde_json::to_value(ComposerSubmissionStatus::Accepted(
                    ComposerSubmissionReceipt {
                        reference,
                        run: kanto_contracts::runs::StartedAgentRun {
                            run_id: "original-run".into(),
                            chat_id: 7,
                            title: "fixture".into(),
                        },
                        user_message_id: 11,
                        accepted_at: 1,
                        draft: ComposerDraftDisposition::NotSubmitted,
                    },
                ))
                .unwrap(),
            )
        }
        _ => ScriptReply::Json(404, serde_json::Value::Null),
    });
    let session = fixture_session(&daemon.origin);
    let mut options = access_options(
        7,
        Some(kanto_contracts::runs::access::AccessScope::ReadOnly),
    );
    options.prompt = "原文 e\u{301} 👩‍💻\r\n末尾\n".into();
    let started = runtime()
        .block_on(submit_prompt(&session, options, &mut Vec::new()))
        .unwrap();
    assert_eq!(started.run_id, "original-run");
    let requests = daemon.requests();
    for path in [
        "/api/v3/agent/composer/submit",
        "/api/v3/agent/composer/submission/status",
    ] {
        assert_eq!(
            requests.iter().filter(|(seen, _)| seen == path).count(),
            1,
            "original operation only: {path}"
        );
    }
    assert!(!requests
        .iter()
        .any(|(path, _)| path == "/api/v2/agent/run/start"
            || path == "/api/agent/run/active"
            || path == "/api/conversations/access"));
}
#[test]
fn not_observed_500_and_disconnected_reads_remain_unknown_with_one_post() {
    for read_status in [200, 500, 0] {
        let daemon = ScriptedDaemon::start(move |path, _| match path {
            "/api/app/chat/runtime/load" | "/api/app/runtime/default/load" => {
                ScriptReply::Json(200, serde_json::Value::Null)
            }
            "/api/v3/agent/composer/submit" => ScriptReply::Json(500, serde_json::Value::Null),
            "/api/v3/agent/composer/submission/status" if read_status == 0 => ScriptReply::Lost,
            "/api/v3/agent/composer/submission/status" => {
                ScriptReply::Json(read_status, serde_json::json!({"status":"not_observed"}))
            }
            _ => ScriptReply::Json(404, serde_json::Value::Null),
        });
        let session = fixture_session(&daemon.origin);
        let error = runtime()
            .block_on(submit_prompt(
                &session,
                access_options(7, None),
                &mut Vec::new(),
            ))
            .err()
            .unwrap()
            .to_string();
        assert!(error.contains("Couldn't confirm the run started"));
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
                .filter(|(path, _)| path == "/api/v3/agent/composer/submission/status")
                .count(),
            3
        );
        assert!(!requests
            .iter()
            .any(|(path, _)| path == "/api/conversations/access"
                || path == "/api/v2/agent/run/start"
                || path == "/api/agent/run/active"));
    }
}
#[test]
fn accepted_boundary_failure_keeps_actual_run_instead_of_rejecting_or_restarting() {
    let daemon = ScriptedDaemon::start(|path, body| match path {
        "/api/app/chat/runtime/load" | "/api/app/runtime/default/load" => {
            ScriptReply::Json(200, serde_json::Value::Null)
        }
        "/api/v3/agent/composer/submit" => {
            let ScriptReply::Json(status, mut value) = composer_ack(body, "original-run") else {
                unreachable!()
            };
            value["startup"] = serde_json::json!("boundary_failed");
            ScriptReply::Json(status, value)
        }
        _ => ScriptReply::Json(404, serde_json::Value::Null),
    });
    let session = fixture_session(&daemon.origin);
    let mut error = Vec::new();
    let started = runtime()
        .block_on(submit_prompt(&session, access_options(7, None), &mut error))
        .unwrap();
    assert_eq!(started.run_id, "original-run");
    assert!(String::from_utf8(error)
        .unwrap()
        .contains("the run was accepted"));
    assert_eq!(
        daemon
            .requests()
            .iter()
            .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
            .count(),
        1
    );
}
#[test]
fn unknown_cli_owner_offers_normal_inspection_and_eof_preserves_unknown_without_retry() {
    let daemon = ScriptedDaemon::start(|path, _| match path {
        "/api/app/chat/runtime/load" | "/api/app/runtime/default/load" => {
            ScriptReply::Json(200, serde_json::Value::Null)
        }
        "/api/v3/agent/composer/submit" => ScriptReply::Lost,
        "/api/v3/agent/composer/submission/status" => {
            ScriptReply::Json(200, serde_json::json!({"status":"not_observed"}))
        }
        _ => ScriptReply::Json(404, serde_json::Value::Null),
    });
    let session = fixture_session(&daemon.origin);
    let rt = runtime();
    let failure = rt
        .block_on(submit_prompt(
            &session,
            access_options(7, None),
            &mut Vec::new(),
        ))
        .err()
        .unwrap();
    assert!(failure.downcast_ref::<original::Unconfirmed>().is_some());
    assert!(!format!(
        "{:?}",
        failure.downcast_ref::<original::Unconfirmed>().unwrap()
    )
    .contains("inspect"));
    let mut input = std::io::Cursor::new(b"\n".to_vec());
    let mut error = Vec::new();
    let result = rt.block_on(original::inspect_unconfirmed(
        Err(failure),
        &session,
        &local_target(),
        &mut input,
        false,
        &mut Vec::new(),
        &mut error,
    ));
    assert!(result.is_err());
    assert!(String::from_utf8(error).unwrap().contains("Enter checks"));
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
            .filter(|(path, _)| path == "/api/v3/agent/composer/submission/status")
            .count(),
        6
    );
}

#[test]
fn original_status_wrong_chat_or_draft_cannot_acknowledge_cli_request() {
    for wrong_draft in [false, true] {
        let daemon = ScriptedDaemon::start(move |path, body| match path {
            "/api/app/chat/runtime/load" | "/api/app/runtime/default/load" => {
                ScriptReply::Json(200, serde_json::Value::Null)
            }
            "/api/v3/agent/composer/submit" => ScriptReply::Lost,
            "/api/v3/agent/composer/submission/status" => ScriptReply::Json(
                200,
                serde_json::json!({
                    "status":"accepted", "receipt": {"reference":body["reference"],
                        "run":{"run_id":"not-this-turn", "chat_id":if wrong_draft {7} else {8}, "title":"fixture"},
                        "user_message_id":1, "accepted_at":1,
                        "draft": if wrong_draft {serde_json::json!({"disposition":"retained","chat_id":7,"submitted_revision":1})} else {serde_json::json!({"disposition":"not_submitted"})}}
                }),
            ),
            _ => ScriptReply::Json(404, serde_json::Value::Null),
        });
        let session = fixture_session(&daemon.origin);
        use kanto_client::connection::ClientError;
        let failure = runtime()
            .block_on(submit_prompt(
                &session,
                access_options(7, None),
                &mut Vec::new(),
            ))
            .err()
            .expect("mismatched receipts cannot confirm the submission");
        let unconfirmed = failure.downcast_ref::<original::Unconfirmed>().unwrap();
        assert_eq!(
            std::error::Error::source(unconfirmed).and_then(|error| error.downcast_ref()),
            Some(&ClientError::InvalidResponse)
        );

        let requests = daemon.requests();
        let submitted: Vec<_> = requests
            .iter()
            .filter(|(path, _)| path == "/api/v3/agent/composer/submit")
            .collect();
        let observed: Vec<_> = requests
            .iter()
            .filter(|(path, _)| path == "/api/v3/agent/composer/submission/status")
            .collect();
        assert_eq!(submitted.len(), 1);
        assert_eq!(observed.len(), 1);
        assert_eq!(
            observed[0].1["reference"],
            submitted[0].1["submitted"]["reference"]
        );
    }
}
