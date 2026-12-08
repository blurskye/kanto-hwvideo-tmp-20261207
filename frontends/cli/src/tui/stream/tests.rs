use super::*;
use kanto_contracts::conversations::transcript::{TranscriptRequest, PAGE_SIZE};
use std::collections::VecDeque;
use std::sync::mpsc;

struct FixtureStream(VecDeque<anyhow::Result<SequencedAgentEvent>>);
impl RunStream for FixtureStream {
    async fn next_event(&mut self) -> anyhow::Result<Option<SequencedAgentEvent>> {
        self.0.pop_front().transpose()
    }
}
fn seq(sequence: i64, event: AgentEvent) -> SequencedAgentEvent {
    SequencedAgentEvent { sequence, event }
}
fn ticket(floor: i64) -> RunTicket {
    RunTicket {
        run_id: "original-run".into(),
        chat_id: 8,
        accepted_sequence: floor,
    }
}
fn trace(frames: Vec<SequencedAgentEvent>) -> FixtureStream {
    FixtureStream(frames.into_iter().map(Ok).collect())
}
fn received(receiver: &mpsc::Receiver<RuntimeEvent>) -> Vec<SequencedAgentEvent> {
    receiver
        .try_iter()
        .map(|event| match event {
            RuntimeEvent::SequencedAgent(9, run, frame) => {
                assert_eq!(run.run_id, "original-run");
                assert_eq!(run.chat_id, 8);
                frame
            }
            other => panic!("unsequenced fact: {other:?}"),
        })
        .collect()
}

#[tokio::test]
async fn retained_replay_keeps_original_sequence_and_live_tail() {
    let (sender, receiver) = mpsc::sync_channel(256);
    let frames = vec![
        seq(1, AgentEvent::AssistantMessageCompleted),
        seq(
            2,
            AgentEvent::ToolStarted {
                call_id: "call".into(),
                name: "file_read".into(),
                target: None,
                presentation_json: None,
            },
        ),
        seq(
            3,
            AgentEvent::ToolArgumentsDelta {
                call_id: "call".into(),
                delta: "{\"path".into(),
            },
        ),
        seq(
            4,
            AgentEvent::ToolResult {
                call_id: "call".into(),
                name: "file_read".into(),
                target: None,
                presentation_json: None,
                output: "contents".into(),
                ok: true,
                outcome: Some(kanto_contracts::runs::ToolOutcome::Success),
                duration_ms: Some(12),
            },
        ),
        seq(
            5,
            AgentEvent::AssistantDelta {
                text: "日本語".into(),
            },
        ),
        seq(6, AgentEvent::RunCompleted),
    ];
    let ending = forward_events(trace(frames.clone()), &sender, 9, ticket(4), 0)
        .await
        .unwrap();
    assert_eq!(ending, Some(RunEnding::Completed));
    assert_eq!(received(&receiver), frames[3..]);
}

#[tokio::test]
async fn durable_terminals_do_not_read_later_transport_errors() {
    for event in [
        AgentEvent::RunCompleted,
        AgentEvent::RunCancelled {
            message: "stopped".into(),
        },
        AgentEvent::RunFailed {
            message: "failed".into(),
            stop: None,
            user_started: false,
        },
        AgentEvent::RunInterrupted {
            message: "restart".into(),
        },
    ] {
        let expected = ending_from_event(&event);
        let frame = seq(1, event);
        let stream = FixtureStream(VecDeque::from([
            Ok(frame.clone()),
            Err(anyhow::anyhow!("late read error")),
        ]));
        let (sender, receiver) = mpsc::sync_channel(256);
        assert_eq!(
            forward_events(stream, &sender, 9, ticket(0), 0)
                .await
                .unwrap(),
            expected
        );
        assert_eq!(received(&receiver), [frame]);
    }
}

#[tokio::test]
async fn cancellation_request_done_eof_and_read_loss_are_not_settlement() {
    let (sender, receiver) = mpsc::sync_channel(256);
    let frames = vec![
        seq(1, AgentEvent::CancellationRequested),
        seq(2, AgentEvent::Done),
    ];
    assert_eq!(
        forward_events(trace(frames.clone()), &sender, 9, ticket(0), 0)
            .await
            .unwrap(),
        None
    );
    assert_eq!(received(&receiver), frames);
    let stream = FixtureStream(VecDeque::from([Err(anyhow::anyhow!("read loss"))]));
    assert!(forward_events(stream, &sender, 9, ticket(0), 0)
        .await
        .is_err());
}

#[tokio::test]
async fn actual_loopback_exact_snapshot_canonical_before_events_including_terminal_run() {
    use kanto_client::{connection::ResourceContext, http::HttpConnection};
    use std::{
        io::{Read, Write},
        net::TcpListener,
        time::{Duration, Instant},
    };
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let origin = format!("http://{}", listener.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        for route in [
            kanto_contracts::daemon::observation::RUN_SNAPSHOT,
            "/api/conversations/transcript",
            kanto_contracts::daemon::observation::RUN_EVENTS,
        ] {
            let deadline = Instant::now() + Duration::from_secs(5);
            let mut socket = loop {
                match listener.accept() {
                    Ok((socket, _)) => break socket,
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        assert!(Instant::now() < deadline, "fixture request timed out");
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("fixture accept: {error}"),
                }
            };
            socket
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut bytes = [0; 4096];
            let header_end = loop {
                let size = socket.read(&mut bytes).unwrap();
                assert!(size > 0);
                request.extend_from_slice(&bytes[..size]);
                if let Some(index) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                    break index + 4;
                }
            };
            let header = String::from_utf8_lossy(&request[..header_end]).into_owned();
            assert!(header.starts_with(&format!("POST {route} ")));
            let length = header
                .lines()
                .find_map(|line| {
                    line.split_once(':')
                        .filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                        .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                })
                .unwrap();
            while request.len() < header_end + length {
                let size = socket.read(&mut bytes).unwrap();
                assert!(size > 0);
                request.extend_from_slice(&bytes[..size]);
            }
            let body: serde_json::Value =
                serde_json::from_slice(&request[header_end..header_end + length]).unwrap();
            let (content_type, body) = if route
                == kanto_contracts::daemon::observation::RUN_SNAPSHOT
            {
                assert_eq!(body["run_id"], "original-run");
                (
                        "application/json",
                        serde_json::to_vec(&serde_json::json!({
                            "run_id":"original-run", "chat_id":8, "status":"completed",
                            "mode":"build", "snapshot_sequence":1, "transcript_message_id":0, "replay_after":0
                        }))
                        .unwrap(),
                    )
            } else if route == "/api/conversations/transcript" {
                let request: TranscriptRequest =
                    serde_json::from_value(body["request"].clone()).unwrap();
                assert_eq!(
                    request,
                    TranscriptRequest {
                        chat_id: 8,
                        before: None,
                        through: 0,
                        limit: PAGE_SIZE
                    }
                );
                (
                    "application/json",
                    serde_json::to_vec(
                        &serde_json::json!({"project":null,"entries":[],"next_before":null}),
                    )
                    .unwrap(),
                )
            } else {
                assert_eq!(body["run_id"], "original-run");
                assert_eq!(body["after_sequence"], 0);
                let mut frame = crate::app::tests::stream_frame(seq(1, AgentEvent::RunCompleted));
                frame.extend([0, 0]); // invalid next binary frame, if read
                ("application/stream+json", frame)
            };
            write!(socket, "HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).unwrap();
            socket.write_all(&body).unwrap();
        }
    });
    let session = Session::new(
        HttpConnection::new(&origin, "fixture-token")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "fixture-runtime".into(),
            principal_id: "fixture-principal".into(),
            project_directory_id: None,
        },
    );
    let (sender, receiver) = mpsc::sync_channel(256);
    let install = async {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            if let Ok(event) = receiver.try_recv() {
                let RuntimeEvent::RunSnapshot {
                    generation,
                    snapshot,
                    installed,
                } = event
                else {
                    panic!("events before canonical installation");
                };
                assert_eq!(generation, 9);
                assert_eq!(snapshot.ticket, ticket(0));
                assert_eq!(snapshot.applied_cursor(), 0);
                assert!(snapshot.history.entries.is_empty());
                assert!(snapshot.validate().is_ok());
                assert_eq!(
                    snapshot.run.status,
                    kanto_contracts::runs::RunLifecycleState::Completed
                );
                installed
                    .send(Ok(super::super::observation::RunResume {
                        ticket: ticket(1),
                        after_sequence: 0,
                        replay_through: 1,
                    }))
                    .unwrap();
                break;
            }
            assert!(tokio::time::Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
    };
    let (result, ()) = tokio::join!(forward_stream(&session, &sender, 9, ticket(0), 0), install);
    result.unwrap();
    assert_eq!(received(&receiver), [seq(1, AgentEvent::RunCompleted)]);
    server.join().unwrap();
}

#[tokio::test]
async fn duplicates_gaps_and_incomplete_snapshot_never_advance_a_guessed_cursor() {
    for frames in [
        vec![seq(1, AgentEvent::Done), seq(1, AgentEvent::RunCompleted)],
        vec![seq(2, AgentEvent::RunCompleted)],
        vec![seq(1, AgentEvent::Done)],
    ] {
        let (sender, receiver) = mpsc::sync_channel(256);
        assert!(forward_events(trace(frames), &sender, 9, ticket(3), 0)
            .await
            .is_err());
        assert!(received(&receiver).is_empty());
    }
}

#[tokio::test]
async fn replay_starts_at_exact_nonzero_cursor_and_terminal_before_cosmetic_high_water_wins() {
    let (sender, receiver) = mpsc::sync_channel(256);
    let terminal = seq(
        12,
        AgentEvent::RunCancelled {
            message: "stopped".into(),
        },
    );
    let stream = FixtureStream(VecDeque::from([
        Ok(seq(
            11,
            AgentEvent::ThinkingDelta {
                text: "思考▎\r\n\r尾\n".into(),
            },
        )),
        Ok(terminal.clone()),
        Err(anyhow::anyhow!(
            "must not read later cosmetic Done or transport error"
        )),
    ]));
    assert_eq!(
        forward_events(stream, &sender, 9, ticket(13), 10)
            .await
            .unwrap(),
        Some(RunEnding::Cancelled)
    );
    let actual = received(&receiver);
    assert_eq!(actual.len(), 2);
    assert_eq!(actual[1], terminal);
    assert_eq!(actual[0].sequence, 11);
}

#[tokio::test]
async fn gap_eof_and_i64_cursor_overflow_are_observation_errors_not_terminal_events() {
    for (floor, after, frames) in [
        (12, 10, vec![seq(12, AgentEvent::RunCompleted)]),
        (
            12,
            10,
            vec![seq(
                11,
                AgentEvent::ThinkingDelta {
                    text: "retained in runtime, not falsely complete".into(),
                },
            )],
        ),
        (
            i64::MAX,
            i64::MAX,
            vec![seq(i64::MAX, AgentEvent::RunCompleted)],
        ),
    ] {
        let (sender, receiver) = mpsc::sync_channel(256);
        assert!(
            forward_events(trace(frames), &sender, 9, ticket(floor), after)
                .await
                .is_err()
        );
        assert!(received(&receiver).is_empty());
    }
}

#[tokio::test]
async fn oversized_replay_of_wire_legal_frames_still_forwards_the_exact_terminal() {
    let suffix = seq(
        12,
        AgentEvent::ThinkingDelta {
            text: "suffix".into(),
        },
    );
    let completed = seq(13, AgentEvent::ThinkingCompleted);
    let next_thought = seq(
        14,
        AgentEvent::ThinkingDelta {
            text: "next thought".into(),
        },
    );
    let terminal = seq(15, AgentEvent::RunCompleted);
    let frames = (1..12)
        .map(|sequence| {
            seq(
                sequence,
                AgentEvent::ThinkingDelta {
                    text: "x".repeat(3 * 1024 * 1024),
                },
            )
        })
        .chain([
            suffix,
            completed.clone(),
            next_thought.clone(),
            terminal.clone(),
        ])
        .collect();
    let (sender, receiver) = mpsc::sync_channel(256);
    assert_eq!(
        forward_events(trace(frames), &sender, 9, ticket(11), 0)
            .await
            .unwrap(),
        Some(RunEnding::Completed)
    );
    assert_eq!(
        received(&receiver),
        [
            seq(
                12,
                AgentEvent::ThinkingDelta {
                    text: String::new(),
                },
            ),
            completed,
            next_thought,
            terminal,
        ]
    );
}

#[tokio::test]
async fn replay_overflow_keeps_the_unanswered_question_and_exact_ending() {
    use kanto_contracts::runs::questions::{PendingQuestion, Question, QuestionKind};

    let mut frames = (1..=16_385)
        .map(|sequence| seq(sequence, AgentEvent::AssistantDelta { text: "x".into() }))
        .collect::<Vec<_>>();
    let mut question = PendingQuestion {
        id: "answered".into(),
        chat_id: 8,
        run_id: "original-run".into(),
        tool_call_id: "call-1".into(),
        handoff: None,
        questions: vec![Question {
            question: "What should I call this?".into(),
            header: None,
            kind: QuestionKind::Text,
            options: Vec::new(),
            multi_select: false,
            allow_other: true,
        }],
        created_at: 0,
        answers: None,
        answered_at: None,
        status: QuestionStatus::Pending,
    };
    frames.push(seq(
        16_386,
        AgentEvent::QuestionUpdated {
            question: question.clone(),
        },
    ));
    let mut answered = question.clone();
    answered.status = QuestionStatus::Answered;
    answered.answers = Some(vec![vec!["Example".into()]]);
    answered.answered_at = Some(1);
    frames.push(seq(
        16_387,
        AgentEvent::QuestionUpdated { question: answered },
    ));
    question.id = "unanswered".into();
    question.tool_call_id = "call-2".into();
    let pending = seq(16_388, AgentEvent::QuestionUpdated { question });
    let terminal = seq(16_389, AgentEvent::RunCompleted);
    frames.extend([pending.clone(), terminal.clone()]);

    let (sender, receiver) = mpsc::sync_channel(8);
    assert_eq!(
        forward_events(trace(frames), &sender, 9, ticket(16_388), 0)
            .await
            .unwrap(),
        Some(RunEnding::Completed),
    );
    assert_eq!(received(&receiver), [pending, terminal]);
}

#[tokio::test]
async fn bounded_backpressure_keeps_every_exact_frame_and_closed_reader_is_not_success() {
    let frames = (1..=40)
        .map(|sequence| {
            seq(
                sequence,
                AgentEvent::AssistantDelta {
                    text: format!("{sequence}文▎\r\n"),
                },
            )
        })
        .chain([seq(41, AgentEvent::RunCompleted)])
        .collect::<Vec<_>>();
    let (sender, receiver) = mpsc::sync_channel(1);
    let read = async {
        let mut seen = Vec::new();
        while seen.len() < 41 {
            seen.extend(received(&receiver));
            tokio::time::sleep(std::time::Duration::from_millis(2)).await;
        }
        seen
    };
    let (ending, seen) = tokio::join!(
        forward_events(trace(frames.clone()), &sender, 9, ticket(0), 0),
        read
    );
    assert_eq!(ending.unwrap(), Some(RunEnding::Completed));
    assert_eq!(seen, frames);
    drop(receiver);
    assert!(forward_events(
        trace(vec![seq(1, AgentEvent::RunCompleted)]),
        &sender,
        9,
        ticket(0),
        0
    )
    .await
    .is_err());
}
