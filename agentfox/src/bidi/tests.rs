use super::launch::*;
use super::operations::*;
use super::profile::*;
use super::*;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};

async fn next_test_packet(stream: &mut tokio::net::UnixStream, pending: &mut Vec<u8>) -> Value {
    loop {
        if let Some(index) = pending.iter().position(|byte| *byte == 0) {
            let packet = serde_json::from_slice(&pending[..index]).unwrap();
            pending.drain(..=index);
            return packet;
        }
        let mut chunk = [0u8; 4096];
        let read = stream.read(&mut chunk).await.unwrap();
        assert!(read > 0, "test BiDi command pipe closed");
        pending.extend_from_slice(&chunk[..read]);
    }
}

fn test_bidi_pipe() -> (
    BidiConnection,
    tokio::net::UnixStream,
    tokio::net::UnixStream,
) {
    let (event_browser, event_agent) = StdUnixStream::pair().unwrap();
    let (command_agent, command_browser) = StdUnixStream::pair().unwrap();
    let pipe = BidiConnection::new(event_agent, command_agent).unwrap();
    event_browser.set_nonblocking(true).unwrap();
    command_browser.set_nonblocking(true).unwrap();
    (
        pipe,
        tokio::net::UnixStream::from_std(event_browser).unwrap(),
        tokio::net::UnixStream::from_std(command_browser).unwrap(),
    )
}

async fn send_test_packet(stream: &mut tokio::net::UnixStream, packet: Value) {
    let mut bytes = serde_json::to_vec(&packet).unwrap();
    bytes.push(0);
    stream.write_all(&bytes).await.unwrap();
}

fn test_root(name: &str) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "agentfox-profile-{name}-{}-{}",
        std::process::id(),
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
    ));
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .unwrap();
    path
}

#[tokio::test]
async fn broadcasts_forwarded_events_without_retaining_them_in_command_queue() {
    let (pipe, mut event_browser, _command_browser) = test_bidi_pipe();
    let mut events = pipe.subscribe_events();
    let packet = json!({
        "method":"agentfox:browser.notification",
        "params":{"origin":"https://x.com","action":"shown"}
    });
    send_test_packet(&mut event_browser, packet.clone()).await;
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(1), events.recv())
            .await
            .unwrap()
            .unwrap(),
        packet
    );
    assert!(pipe
        .next_event_methods(
            Duration::from_millis(10),
            &["agentfox:browser.notification"]
        )
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn bounds_queued_and_pending_bidi_commands_at_64() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let calls = (0..65)
        .map(|index| {
            let pipe = pipe.clone();
            tokio::spawn(async move { pipe.call("test.block", json!({ "index": index })).await })
        })
        .collect::<Vec<_>>();

    let mut pending = Vec::new();
    let mut ids = Vec::new();
    for _ in 0..64 {
        let packet = tokio::time::timeout(
            Duration::from_secs(2),
            next_test_packet(&mut command_browser, &mut pending),
        )
        .await
        .expect("the first 64 commands must reach the wire");
        ids.push(packet["id"].as_u64().unwrap());
    }
    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            next_test_packet(&mut command_browser, &mut pending),
        )
        .await
        .is_err(),
        "a 65th command reached the wire before a permit was released"
    );

    let first = ids.remove(0);
    event_browser
        .write_all(format!("{{\"type\":\"success\",\"id\":{first},\"result\":{{}}}}\0").as_bytes())
        .await
        .unwrap();
    let packet = tokio::time::timeout(
        Duration::from_secs(2),
        next_test_packet(&mut command_browser, &mut pending),
    )
    .await
    .expect("the queued command must reach the wire after a response");
    ids.push(packet["id"].as_u64().unwrap());
    for id in ids {
        event_browser
            .write_all(format!("{{\"type\":\"success\",\"id\":{id},\"result\":{{}}}}\0").as_bytes())
            .await
            .unwrap();
    }
    for call in calls {
        call.await.unwrap().unwrap();
    }
}

#[tokio::test]
async fn dropping_a_call_retires_its_id_and_releases_its_permit() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let call = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.cancel", json!({})).await })
    };
    let mut pending = Vec::new();
    let packet = next_test_packet(&mut command_browser, &mut pending).await;
    let id = packet["id"].as_u64().unwrap();
    assert_eq!(pipe.permits.available_permits(), 63);
    call.abort();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while pipe.permits.available_permits() != 64 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(pipe.permits.available_permits(), 64);
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":id,"result":{"late":true}}),
    )
    .await;
    let next = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.after-cancel", json!({})).await })
    };
    let packet = next_test_packet(&mut command_browser, &mut pending).await;
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":packet["id"],"result":{"ok":true}}),
    )
    .await;
    assert_eq!(next.await.unwrap().unwrap()["ok"], true);
    assert!(pipe.failure().is_none());
}

#[tokio::test]
async fn timed_out_data_call_is_retired_without_disabling_the_connection() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let timed_out = {
        let pipe = pipe.clone();
        tokio::spawn(async move {
            pipe.call_until_event("network.getData", json!({}), &["test.event"])
                .await
        })
    };
    let mut pending = Vec::new();
    let first = next_test_packet(&mut command_browser, &mut pending).await;
    let error = tokio::time::timeout(Duration::from_secs(4), timed_out)
        .await
        .expect("network.getData did not use its short timeout")
        .unwrap()
        .unwrap_err();
    assert!(error.contains("command retired; connection remains available"));
    assert!(pipe.failure().is_none());

    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":first["id"],"result":{"late":true}}),
    )
    .await;
    let next = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.after-timeout", json!({})).await })
    };
    let packet = next_test_packet(&mut command_browser, &mut pending).await;
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":packet["id"],"result":{"ok":true}}),
    )
    .await;
    assert_eq!(next.await.unwrap().unwrap()["ok"], true);
    assert!(pipe.failure().is_none());
}

#[tokio::test]
async fn ordinary_serial_errors_do_not_fail_the_pipe_and_cleanup_errors_are_reported() {
    for kind in 0..3 {
        let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
        let call = {
            let pipe = pipe.clone();
            tokio::spawn(async move {
                match kind {
                    0 => pipe
                        .call_until_event("test.error", json!({}), &["test.event"])
                        .await
                        .map(|(value, _)| value),
                    1 => {
                        pipe.call_with_cleanup("test.error", json!({}), "test.cleanup", json!({}))
                            .await
                    }
                    _ => pipe
                        .call_with_cleanup_until_event(
                            "test.error",
                            json!({}),
                            "test.cleanup",
                            json!({}),
                            &["test.event"],
                        )
                        .await
                        .map(|value| json!(value)),
                }
            })
        };
        let mut pending = Vec::new();
        let main = next_test_packet(&mut command_browser, &mut pending).await;
        send_test_packet(
                &mut event_browser,
                json!({"type":"error","id":main["id"],"error":"invalid argument","message":"main failed"}),
            )
            .await;
        if kind != 0 {
            let cleanup = next_test_packet(&mut command_browser, &mut pending).await;
            assert_eq!(cleanup["method"], "test.cleanup");
            send_test_packet(
                &mut event_browser,
                json!({"type":"success","id":cleanup["id"],"result":{}}),
            )
            .await;
        }
        assert!(call.await.unwrap().unwrap_err().contains("main failed"));
        assert!(pipe.failure().is_none());
        assert_eq!(pipe.permits.available_permits(), 64);

        let following = {
            let pipe = pipe.clone();
            tokio::spawn(async move { pipe.call("test.following", json!({})).await })
        };
        let packet = next_test_packet(&mut command_browser, &mut pending).await;
        send_test_packet(
            &mut event_browser,
            json!({"type":"success","id":packet["id"],"result":{"ok":true}}),
        )
        .await;
        assert_eq!(following.await.unwrap().unwrap()["ok"], true);
    }

    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let call = {
        let pipe = pipe.clone();
        tokio::spawn(async move {
            pipe.call_with_cleanup("test.error", json!({}), "test.cleanup-error", json!({}))
                .await
        })
    };
    let mut pending = Vec::new();
    let main = next_test_packet(&mut command_browser, &mut pending).await;
    send_test_packet(
        &mut event_browser,
        json!({"type":"error","id":main["id"],"error":"invalid argument","message":"main failed"}),
    )
    .await;
    let cleanup = next_test_packet(&mut command_browser, &mut pending).await;
    send_test_packet(
            &mut event_browser,
            json!({"type":"error","id":cleanup["id"],"error":"unknown error","message":"cleanup failed"}),
        )
        .await;
    let error = call.await.unwrap().unwrap_err();
    assert!(error.contains("main failed"));
    assert!(error.contains("cleanup failed"));
    assert!(pipe.failure().is_none());
}

#[tokio::test]
async fn dropping_serial_calls_retires_ids_runs_cleanup_and_restores_permits() {
    for cleanup_kind in 0..3 {
        let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
        let call = {
            let pipe = pipe.clone();
            tokio::spawn(async move {
                match cleanup_kind {
                    0 => pipe
                        .call_until_event("test.cancel-serial", json!({}), &["test.event"])
                        .await
                        .map(|(value, _)| value),
                    1 => {
                        pipe.call_with_cleanup(
                            "test.cancel-serial",
                            json!({}),
                            "test.cleanup",
                            json!({}),
                        )
                        .await
                    }
                    _ => pipe
                        .call_with_cleanup_until_event(
                            "test.cancel-serial",
                            json!({}),
                            "test.cleanup",
                            json!({}),
                            &["test.event"],
                        )
                        .await
                        .map(|value| json!(value)),
                }
            })
        };
        let mut pending = Vec::new();
        let main = next_test_packet(&mut command_browser, &mut pending).await;
        let main_id = main["id"].as_u64().unwrap();
        call.abort();
        if cleanup_kind == 1 {
            let packet = tokio::time::timeout(
                Duration::from_secs(1),
                next_test_packet(&mut command_browser, &mut pending),
            )
            .await
            .expect("cancelled compound did not send mandatory cleanup");
            assert_eq!(packet["method"], "test.cleanup");
            send_test_packet(
                &mut event_browser,
                json!({"type":"success","id":packet["id"],"result":{}}),
            )
            .await;
        } else if cleanup_kind == 2 {
            send_test_packet(
                &mut event_browser,
                json!({"method":"test.event","params":{}}),
            )
            .await;
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while pipe.permits.available_permits() != 64 && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(pipe.permits.available_permits(), 64);
        let next = {
            let pipe = pipe.clone();
            tokio::spawn(async move { pipe.call("test.after-serial-cancel", json!({})).await })
        };
        let packet = next_test_packet(&mut command_browser, &mut pending).await;
        send_test_packet(
            &mut event_browser,
            json!({"type":"success","id":main_id,"result":{"late":true}}),
        )
        .await;
        send_test_packet(
            &mut event_browser,
            json!({"type":"success","id":packet["id"],"result":{"ok":true}}),
        )
        .await;
        assert_eq!(next.await.unwrap().unwrap()["ok"], true);
        assert!(pipe.failure().is_none());
    }
}

#[tokio::test]
async fn cancelled_event_call_does_not_block_prompt_handling() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let call = {
        let pipe = pipe.clone();
        tokio::spawn(async move {
            pipe.call_with_cleanup_until_event(
                "input.performActions",
                json!({}),
                "input.releaseActions",
                json!({}),
                &["browsingContext.userPromptOpened"],
            )
            .await
        })
    };
    let mut pending = Vec::new();
    let main = next_test_packet(&mut command_browser, &mut pending).await;
    call.abort();
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":main["id"],"result":{}}),
    )
    .await;
    send_test_packet(
        &mut event_browser,
        json!({"method":"browsingContext.userPromptOpened","params":{"type":"prompt"}}),
    )
    .await;

    let following = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.following", json!({})).await })
    };
    let packet = next_test_packet(&mut command_browser, &mut pending).await;
    assert_eq!(packet["method"], "test.following");
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":packet["id"],"result":{"ok":true}}),
    )
    .await;
    assert_eq!(following.await.unwrap().unwrap()["ok"], true);
    assert!(pipe.failure().is_none());
    assert_eq!(pipe.permits.available_permits(), 64);
}

#[tokio::test]
async fn cancelled_cleanup_error_fails_the_pipe_after_consuming_late_main() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let call = {
        let pipe = pipe.clone();
        tokio::spawn(async move {
            pipe.call_with_cleanup("test.cancel", json!({}), "test.cleanup", json!({}))
                .await
        })
    };
    let mut pending = Vec::new();
    let main = next_test_packet(&mut command_browser, &mut pending).await;
    call.abort();
    let cleanup = next_test_packet(&mut command_browser, &mut pending).await;
    assert_eq!(cleanup["method"], "test.cleanup");
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":main["id"],"result":{"late":true}}),
    )
    .await;
    send_test_packet(
            &mut event_browser,
            json!({"type":"error","id":cleanup["id"],"error":"unknown error","message":"release failed"}),
        )
        .await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while pipe.failure().is_none() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(pipe
        .failure()
        .is_some_and(|error| error.contains("cancelled command cleanup failed")
            && error.contains("release failed")));
    assert_eq!(pipe.permits.available_permits(), 64);
}

#[tokio::test]
async fn cancellation_after_main_response_with_failed_cleanup_fails_both_serial_variants() {
    for until_event in [false, true] {
        let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
        let call = {
            let pipe = pipe.clone();
            tokio::spawn(async move {
                if until_event {
                    pipe.call_with_cleanup_until_event(
                        "test.main",
                        json!({}),
                        "test.cleanup",
                        json!({}),
                        &["test.event"],
                    )
                    .await
                    .map(|value| json!(value))
                } else {
                    pipe.call_with_cleanup("test.main", json!({}), "test.cleanup", json!({}))
                        .await
                }
            })
        };
        let mut pending = Vec::new();
        let main = next_test_packet(&mut command_browser, &mut pending).await;
        send_test_packet(
            &mut event_browser,
            json!({"type":"success","id":main["id"],"result":{"done":true}}),
        )
        .await;
        let cleanup = next_test_packet(&mut command_browser, &mut pending).await;
        assert_eq!(cleanup["method"], "test.cleanup");
        call.abort();
        send_test_packet(
                &mut event_browser,
                json!({"type":"error","id":cleanup["id"],"error":"unknown error","message":"cleanup failed after main"}),
            )
            .await;
        let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
        while pipe.failure().is_none() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(
            pipe.failure().as_deref(),
            Some("cancelled command cleanup failed after main response")
        );
        assert_eq!(pipe.permits.available_permits(), 64);
    }
}

#[tokio::test]
async fn malformed_response_envelopes_fail_simple_and_serial_calls() {
    for (packet, expected) in [
        (
            json!({"type":"success","id":1}),
            "BiDi success response has invalid result/error fields",
        ),
        (
            json!({"type":"success","id":1,"result":{},"error":"unknown error","message":"contradiction"}),
            "BiDi success response has invalid result/error fields",
        ),
        (
            json!({"type":"error","id":1,"result":{},"error":"unknown error","message":"contradiction"}),
            "BiDi error response has invalid result/error fields",
        ),
    ] {
        for serial in [false, true] {
            let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
            let call = {
                let pipe = pipe.clone();
                tokio::spawn(async move {
                    if serial {
                        pipe.call_with_cleanup(
                            "test.malformed",
                            json!({}),
                            "test.cleanup",
                            json!({}),
                        )
                        .await
                    } else {
                        pipe.call("test.malformed", json!({})).await
                    }
                })
            };
            let mut pending = Vec::new();
            let command = next_test_packet(&mut command_browser, &mut pending).await;
            let mut packet = packet.clone();
            packet["id"] = command["id"].clone();
            send_test_packet(&mut event_browser, packet).await;
            assert_eq!(call.await.unwrap().unwrap_err(), expected);
            assert_eq!(pipe.failure().as_deref(), Some(expected));
            assert_eq!(pipe.permits.available_permits(), 64);
        }
    }
}

#[tokio::test]
async fn dropping_event_wait_restores_permit_immediately() {
    let (pipe, _event_browser, _command_browser) = test_bidi_pipe();
    let wait = {
        let pipe = pipe.clone();
        tokio::spawn(async move {
            pipe.next_event_method(Duration::from_secs(5), "test.never")
                .await
        })
    };
    tokio::task::yield_now().await;
    assert_eq!(pipe.permits.available_permits(), 63);
    wait.abort();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(1);
    while pipe.permits.available_permits() != 64 && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(pipe.permits.available_permits(), 64);
    assert!(pipe.failure().is_none());
}

#[tokio::test]
async fn accepts_valid_out_of_order_responses_only_for_pending_ids() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let first = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.first", json!({})).await })
    };
    let second = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.second", json!({})).await })
    };
    let mut pending = Vec::new();
    let one = next_test_packet(&mut command_browser, &mut pending).await;
    let two = next_test_packet(&mut command_browser, &mut pending).await;
    let (first_id, second_id) = if one["method"] == "test.first" {
        (one["id"].as_u64().unwrap(), two["id"].as_u64().unwrap())
    } else {
        (two["id"].as_u64().unwrap(), one["id"].as_u64().unwrap())
    };
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":second_id,"result":{"order":2}}),
    )
    .await;
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":first_id,"result":{"order":1}}),
    )
    .await;
    assert_eq!(first.await.unwrap().unwrap()["order"], 1);
    assert_eq!(second.await.unwrap().unwrap()["order"], 2);
}

#[tokio::test]
async fn rejects_malformed_response_ids_instead_of_queueing_them_as_events() {
    for malformed in [
        r#"{"type":"success","id":"1","result":{}}"#,
        r#"{"type":"success","id":-1,"result":{}}"#,
        r#"{"type":"success","id":1.5,"result":{}}"#,
        r#"{"type":"success","id":18446744073709551616,"result":{}}"#,
        r#"{"type":"success","id":null,"result":{}}"#,
    ] {
        let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
        let call = {
            let pipe = pipe.clone();
            tokio::spawn(async move { pipe.call("test.malformed", json!({})).await })
        };
        let mut pending = Vec::new();
        next_test_packet(&mut command_browser, &mut pending).await;
        let mut bytes = malformed.as_bytes().to_vec();
        bytes.push(0);
        event_browser.write_all(&bytes).await.unwrap();
        let error = call.await.unwrap().unwrap_err();
        assert!(
            error.contains("unsigned 64-bit integer"),
            "unexpected error for {malformed:?}: {error}"
        );
        assert!(pipe.failure().is_some());
    }
}

#[tokio::test]
async fn rejects_idless_response_packets_in_multiplexed_calls() {
    for packet in [
        json!({"type":"success","result":{}}),
        json!({"type":"error","error":"invalid argument","message":"bad"}),
        json!({"result":{"forged":true}}),
    ] {
        let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
        let call = {
            let pipe = pipe.clone();
            tokio::spawn(async move { pipe.call("test.idless", json!({})).await })
        };
        let mut pending = Vec::new();
        next_test_packet(&mut command_browser, &mut pending).await;
        send_test_packet(&mut event_browser, packet).await;
        let error = call.await.unwrap().unwrap_err();
        assert_eq!(error, "BiDi response has no id");
        assert_eq!(pipe.failure().as_deref(), Some("BiDi response has no id"));
        assert!(pipe
            .next_event_method(Duration::ZERO, "test.never")
            .await
            .unwrap_err()
            .contains("BiDi response has no id"));
    }
}

#[tokio::test]
async fn rejects_idless_response_packets_in_serial_and_event_wait_paths() {
    for packet in [
        json!({"type":"success","result":{}}),
        json!({"type":"error","error":"invalid argument","message":"bad"}),
        json!({"result":{"forged":true}}),
    ] {
        let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
        let serial = {
            let pipe = pipe.clone();
            tokio::spawn(async move {
                pipe.call_with_cleanup("test.serial", json!({}), "test.cleanup", json!({}))
                    .await
            })
        };
        let mut pending = Vec::new();
        next_test_packet(&mut command_browser, &mut pending).await;
        send_test_packet(&mut event_browser, packet).await;
        assert_eq!(
            serial.await.unwrap().unwrap_err(),
            "BiDi response has no id"
        );
        assert_eq!(pipe.failure().as_deref(), Some("BiDi response has no id"));
    }

    for packet in [
        json!({"type":"success","result":{}}),
        json!({"type":"error","error":"invalid argument","message":"bad"}),
        json!({"result":{"forged":true}}),
    ] {
        let (pipe, mut event_browser, _command_browser) = test_bidi_pipe();
        let wait = {
            let pipe = pipe.clone();
            tokio::spawn(async move {
                pipe.next_event_method(Duration::from_secs(2), "test.event")
                    .await
            })
        };
        tokio::task::yield_now().await;
        send_test_packet(&mut event_browser, packet).await;
        assert_eq!(wait.await.unwrap().unwrap_err(), "BiDi response has no id");
        assert_eq!(pipe.failure().as_deref(), Some("BiDi response has no id"));
    }
}

#[tokio::test]
async fn genuine_events_still_reach_wait_and_journal_paths() {
    let (pipe, mut event_browser, _command_browser) = test_bidi_pipe();
    let wait = {
        let pipe = pipe.clone();
        tokio::spawn(async move {
            pipe.next_event_method(Duration::from_secs(2), "test.event")
                .await
        })
    };
    tokio::task::yield_now().await;
    send_test_packet(
        &mut event_browser,
        json!({"method":"test.unrelated","params":{"value":1}}),
    )
    .await;
    send_test_packet(
        &mut event_browser,
        json!({"method":"test.event","params":{"value":2}}),
    )
    .await;
    assert_eq!(wait.await.unwrap().unwrap().unwrap()["params"]["value"], 2);
    assert_eq!(
        pipe.next_event_method(Duration::ZERO, "test.unrelated")
            .await
            .unwrap()
            .unwrap()["params"]["value"],
        1
    );
    assert!(pipe.failure().is_none());
}

#[tokio::test]
async fn unknown_future_response_id_can_never_satisfy_a_later_command() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let call = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.current", json!({})).await })
    };
    let mut pending = Vec::new();
    let current = next_test_packet(&mut command_browser, &mut pending).await;
    let future = current["id"].as_u64().unwrap() + 1;
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":future,"result":{"forged":true}}),
    )
    .await;
    let error = call.await.unwrap().unwrap_err();
    assert!(error.contains(&format!("unexpected BiDi response id {future}")));
    let later = pipe.call("test.later", json!({})).await.unwrap_err();
    assert_eq!(later, error);
    let mut byte = [0u8; 1];
    let read =
        tokio::time::timeout(Duration::from_millis(100), command_browser.read(&mut byte)).await;
    assert!(
        matches!(read, Ok(Ok(0)) | Err(_)),
        "a command reached the failed wire: {read:?}"
    );
}

#[tokio::test]
async fn duplicate_response_fails_the_pipe_without_misrouting() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let call = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.once", json!({})).await })
    };
    let mut pending = Vec::new();
    let packet = next_test_packet(&mut command_browser, &mut pending).await;
    let id = packet["id"].as_u64().unwrap();
    let response = json!({"type":"success","id":id,"result":{"once":true}});
    send_test_packet(&mut event_browser, response.clone()).await;
    assert_eq!(call.await.unwrap().unwrap()["once"], true);
    send_test_packet(&mut event_browser, response).await;
    let next = pipe.call("test.after-duplicate", json!({}));
    let error = tokio::time::timeout(Duration::from_secs(2), next)
        .await
        .expect("duplicate response did not fail the actor")
        .unwrap_err();
    assert!(error.contains(&format!("unexpected BiDi response id {id}")));
}

#[tokio::test]
async fn permits_one_late_response_for_an_event_retired_command() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let interrupted = {
        let pipe = pipe.clone();
        tokio::spawn(async move {
            pipe.call_until_event("test.prompt", json!({}), &["test.interrupt"])
                .await
        })
    };
    let mut pending = Vec::new();
    let packet = next_test_packet(&mut command_browser, &mut pending).await;
    let id = packet["id"].as_u64().unwrap();
    send_test_packet(
        &mut event_browser,
        json!({"method":"test.interrupt","params":{}}),
    )
    .await;
    assert_eq!(interrupted.await.unwrap().unwrap(), (json!({}), true));
    let next = {
        let pipe = pipe.clone();
        tokio::spawn(async move {
            pipe.call_with_cleanup("test.next", json!({}), "test.cleanup", json!({}))
                .await
        })
    };
    let packet = next_test_packet(&mut command_browser, &mut pending).await;
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":id,"result":{"late":true}}),
    )
    .await;
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":packet["id"],"result":{"ok":true}}),
    )
    .await;
    let cleanup = next_test_packet(&mut command_browser, &mut pending).await;
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":cleanup["id"],"result":{}}),
    )
    .await;
    assert_eq!(next.await.unwrap().unwrap()["ok"], true);
}

#[tokio::test]
async fn serial_compound_is_a_fifo_barrier_for_following_simple_calls() {
    let (pipe, mut event_browser, mut command_browser) = test_bidi_pipe();
    let before = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.before", json!({})).await })
    };
    let mut pending = Vec::new();
    let before_packet = next_test_packet(&mut command_browser, &mut pending).await;

    let compound = {
        let pipe = pipe.clone();
        tokio::spawn(async move {
            pipe.call_with_cleanup("test.compound", json!({}), "test.cleanup", json!({}))
                .await
        })
    };
    tokio::task::yield_now().await;
    let after = {
        let pipe = pipe.clone();
        tokio::spawn(async move { pipe.call("test.after", json!({})).await })
    };
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":before_packet["id"],"result":{}}),
    )
    .await;
    before.await.unwrap().unwrap();

    let main = next_test_packet(&mut command_browser, &mut pending).await;
    assert_eq!(main["method"], "test.compound");
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":main["id"],"result":{"compound":true}}),
    )
    .await;
    let cleanup = next_test_packet(&mut command_browser, &mut pending).await;
    assert_eq!(cleanup["method"], "test.cleanup");
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":cleanup["id"],"result":{}}),
    )
    .await;
    assert_eq!(compound.await.unwrap().unwrap()["compound"], true);

    let trailing = next_test_packet(&mut command_browser, &mut pending).await;
    assert_eq!(trailing["method"], "test.after");
    send_test_packet(
        &mut event_browser,
        json!({"type":"success","id":trailing["id"],"result":{"after":true}}),
    )
    .await;
    assert_eq!(after.await.unwrap().unwrap()["after"], true);
}

#[test]
fn extracts_remote_object_fields() {
    let value = json!({
        "result": {
            "type": "object",
            "value": [
                ["answer", {"type": "number", "value": 42}],
                ["ok", {"type": "boolean", "value": true}]
            ]
        }
    });
    assert_eq!(object_fields(&value), json!({"answer": 42, "ok": true}));
}

#[test]
fn parses_render_modes_and_gpu_probe_fields() {
    assert_eq!(
        RenderMode::parse("native-headless").unwrap(),
        RenderMode::NativeHeadless
    );
    assert_eq!(RenderMode::parse("headed").unwrap(), RenderMode::Headed);
    assert_eq!(RenderMode::parse("capsule").unwrap(), RenderMode::Capsule);
    assert!(RenderMode::parse("software").is_err());
    for (headless, expected) in [
        (json!(true), RenderMode::NativeHeadless),
        (json!(false), RenderMode::Headed),
        (json!("virtual"), RenderMode::Capsule),
    ] {
        let payload = json!({"launch_options":{"headless":headless}});
        assert_eq!(
            RenderMode::from_launch_options_or(&payload, || panic!("explicit mode used fallback"))
                .unwrap(),
            expected
        );
    }
    let fallback =
        RenderMode::from_launch_options_or(&json!({}), || Ok(RenderMode::Capsule)).unwrap();
    assert_eq!(fallback, RenderMode::Capsule);
    for invalid in [json!(null), json!("headed"), json!(0)] {
        assert!(RenderMode::from_launch_options_or(
            &json!({"launch_options":{"headless":invalid}}),
            || Ok(RenderMode::Capsule)
        )
        .is_err());
    }
    let output = "VENDOR\nAMD\nRENDERER\nradeonsi renoir\n";
    assert_eq!(glxtest_field(output, "VENDOR").as_deref(), Some("AMD"));
    assert_eq!(
        glxtest_field(output, "RENDERER").as_deref(),
        Some("radeonsi renoir")
    );
}

#[test]
fn parses_window_geometry_bounds() {
    assert_eq!(
        parse_window_geometry("1157x1244+0+0").unwrap(),
        (1157, 1244, 0, 0)
    );
    assert!(parse_window_geometry("bad").is_err());
    assert!(parse_window_geometry("100x100+0+0").is_err());
}

#[test]
fn substitutes_only_complete_context_placeholders() {
    let mut value = json!({"target": {"context": "$context"}, "values": ["plain"]});
    substitute_context(&mut value, "context-id").unwrap();
    assert_eq!(value["target"]["context"], "context-id");
    assert!(substitute_context(&mut json!({"value": "x$context"}), "id").is_err());
    assert!(substitute_context(&mut json!({"$context": true}), "id").is_err());
}

#[test]
fn redacts_sensitive_inspection_values() {
    let redacted = redact_url(
        "https://user:secret@example.com/path?token=value#secret",
        false,
    );
    assert!(redacted.contains("path"));
    assert!(redacted.contains("token"));
    assert!(!redacted.contains("secret"));
    assert!(!redacted.contains("value"));

    let mut dom = json!({
        "value": {
            "nodeValue": "DOM_SECRET",
            "attributes": {"data-token": "TOKEN_SECRET"},
        }
    });
    redact_dom(&mut dom);
    let serialized = dom.to_string();
    assert!(!serialized.contains("DOM_SECRET"));
    assert!(!serialized.contains("TOKEN_SECRET"));
    assert!(serialized.contains("data-token"));
}

#[test]
fn journals_route_bound_and_retain_events_outside_the_actor_queue() {
    let mut journals = EventJournals::default();
    journals.update_contexts(&HashMap::from([
        ("top-a".into(), "top-a".into()),
        ("frame-a".into(), "top-a".into()),
        ("top-b".into(), "top-b".into()),
    ]));
    journals.start(JournalKind::Network, "top-a", 2);
    journals.start(JournalKind::Network, "top-b", 2);
    assert!(!journals.capture(&json!({"method":"unrelated.event","params":{}})));
    for request in ["one", "two", "three"] {
        assert!(journals.capture(&json!({
            "method":"network.beforeRequestSent",
            "params":{"context":"frame-a","request":{"request":request}}
        })));
    }
    assert!(journals.capture(&json!({
        "method":"network.responseCompleted",
        "params":{"context":"top-b","request":{"request":"other"}}
    })));
    let (recording, dropped, _, a) = journals.snapshot(JournalKind::Network, "top-a");
    assert!(recording);
    assert_eq!(dropped, 1);
    assert_eq!(a.len(), 2);
    let (method_dropped, method_bytes) =
        journals.method_stats(JournalKind::Network, "top-a", "network.beforeRequestSent");
    assert_eq!(method_dropped, 1);
    assert!(method_bytes > 0);
    assert!(a
        .iter()
        .all(|event| event["agentfox"]["topContext"] == "top-a"));
    let (_, dropped, _, b) = journals.snapshot(JournalKind::Network, "top-b");
    assert_eq!(dropped, 0);
    assert_eq!(b.len(), 1);
    journals.stop(JournalKind::Network, "top-a");
    assert!(!journals.capture(&json!({
        "method":"network.fetchError",
        "params":{"context":"frame-a","request":{"request":"four"}}
    })));
    journals.clear(JournalKind::Network, "top-a");
    assert!(journals
        .snapshot(JournalKind::Network, "top-a")
        .3
        .is_empty());
    assert_eq!(
        journals.method_stats(JournalKind::Network, "top-a", "network.beforeRequestSent"),
        (0, 0)
    );
}

#[test]
fn persistent_profiles_are_private_locked_and_preserved() {
    let root = test_root("lock");
    let path = root.join("account");
    let first = browser_profile(Some(&path)).unwrap();
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o700
    );
    assert_eq!(
        fs::metadata(path.join(PROFILE_LOCK))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(fs::metadata(&path).unwrap().uid(), unsafe {
        libc::geteuid()
    });
    let browser_temp = BrowserTempDir::create(&path).unwrap();
    assert_eq!(
        fs::metadata(browser_temp.0.as_ref().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let browser_temp_path = browser_temp.0.clone().unwrap();
    drop(browser_temp);
    assert!(!browser_temp_path.exists());
    assert!(browser_profile(Some(&path))
        .unwrap_err()
        .message
        .contains("profile in use"));
    drop(first);
    // Concurrent tests spawn processes; a forked child briefly shares the
    // lock's open file description until it execs and closes CLOEXEC fds.
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    let reopened = loop {
        match browser_profile(Some(&path)) {
            Err(error)
                if error.message.contains("profile in use")
                    && std::time::Instant::now() < deadline =>
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            result => break result,
        }
    };
    drop(reopened.unwrap());
    assert!(path.is_dir());
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn rejects_unsafe_profiles_and_preserves_existing_preferences() {
    let root = test_root("validation");
    let permissive = root.join("permissive");
    fs::create_dir(&permissive).unwrap();
    fs::set_permissions(&permissive, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(browser_profile(Some(&permissive))
        .unwrap_err()
        .message
        .contains("expected 700"));

    let target = root.join("target");
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&target)
        .unwrap();
    let linked = root.join("linked");
    std::os::unix::fs::symlink(&target, &linked).unwrap();
    assert!(browser_profile(Some(&linked))
        .unwrap_err()
        .message
        .contains("must not be a symlink"));

    let preferences = target.join("user.js");
    drop(browser_profile(Some(&target)).unwrap());
    assert_eq!(
        fs::read_to_string(&preferences).unwrap(),
        "user_pref(\"browser.shell.checkDefaultBrowser\", false);\n\
user_pref(\"browser.startup.page\", 0);\n"
    );
    fs::write(&preferences, "// existing preferences\n").unwrap();
    drop(browser_profile(Some(&target)).unwrap());
    assert_eq!(
        fs::read_to_string(preferences).unwrap(),
        "// existing preferences\n"
    );
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn web_push_launch_option_is_explicit_and_boolean() {
    assert!(web_push_enabled(&json!({"launch_options":{"web_push":true}})).unwrap());
    assert!(!web_push_enabled(&json!({"launch_options":{"web_push":false}})).unwrap());
    assert!(web_push_enabled(&json!({"launch_options":{"web_push":"true"}})).is_err());
}

#[test]
fn engine_transport_defaults_to_pipe_and_validates_websocket_ports() {
    assert_eq!(
        EngineTransport::from_launch_options(
            &json!({"launch_options":{"engine_transport":"pipe"}})
        )
        .unwrap(),
        EngineTransport::Pipe
    );
    assert_eq!(
        EngineTransport::from_launch_options(
            &json!({"launch_options":{"engine_transport":"websocket","bidi_port":0}})
        )
        .unwrap(),
        EngineTransport::WebSocket { port: 0 }
    );
    assert_eq!(
        EngineTransport::from_launch_options(
            &json!({"launch_options":{"engine_transport":"websocket","bidi_port":9222}})
        )
        .unwrap(),
        EngineTransport::WebSocket { port: 9222 }
    );
    assert!(EngineTransport::from_launch_options(
        &json!({"launch_options":{"engine_transport":"pipe","bidi_port":9222}})
    )
    .is_err());
    assert!(EngineTransport::from_launch_options(
        &json!({"launch_options":{"engine_transport":"websocket","bidi_port":65536_u64}})
    )
    .is_err());
}
