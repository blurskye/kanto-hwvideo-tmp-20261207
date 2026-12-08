//! Human run projection, terminal results and bounded progress output.

use super::*;
use crate::app::{
    parse_thinking,
    tests::{local_target, stream_frame},
};
use kanto_contracts::{providers::ThinkingVariant, runs::AgentEvent};

fn pending_question() -> kanto_contracts::runs::questions::PendingQuestion {
    use kanto_contracts::runs::questions::{
        PendingQuestion, Question, QuestionKind, QuestionOption, QuestionStatus,
    };
    PendingQuestion {
        id: "question".into(),
        chat_id: 7,
        run_id: "run".into(),
        tool_call_id: "ask".into(),
        handoff: None,
        questions: vec![Question {
            question: "Which release?".into(),
            header: None,
            options: vec![
                QuestionOption {
                    label: "Stable".into(),
                    description: None,
                },
                QuestionOption {
                    label: "Preview".into(),
                    description: None,
                },
            ],
            multi_select: false,
            kind: QuestionKind::Choice,
            allow_other: false,
        }],
        created_at: 1,
        answers: None,
        answered_at: None,
        status: QuestionStatus::Pending,
    }
}

/// The run's state while `question` is pending.
fn waiting_run(
    question: &kanto_contracts::runs::questions::PendingQuestion,
) -> kanto_contracts::runs::ActiveAgentRun {
    use kanto_contracts::runs::{ActiveAgentRun, AgentRunMode, RunLifecycleState};
    ActiveAgentRun {
        run_id: "run".into(),
        chat_id: 7,
        status: RunLifecycleState::Running,
        mode: AgentRunMode::Build,
        snapshot_sequence: 1,
        transcript_message_id: 0,
        replay_after: 0,
        pending_questions: vec![question.clone()],
    }
}

/// Stream bytes as the daemon writes them: one server binary frame per event.
fn stream_of(events: &[kanto_contracts::runs::AgentEvent]) -> Vec<u8> {
    use kanto_contracts::runs::SequencedAgentEvent;
    events
        .iter()
        .enumerate()
        .flat_map(|(index, event)| {
            stream_frame(SequencedAgentEvent {
                sequence: index as i64 + 1,
                event: event.clone(),
            })
        })
        .collect()
}

#[test]
fn a_pending_question_is_visible_and_returns_a_recoverable_handoff() {
    use crate::app::tests::{fixture_session, runtime, ScriptReply, ScriptedDaemon};
    use kanto_contracts::runs::AgentEvent;
    let question = pending_question();
    let stream = stream_of(&[AgentEvent::QuestionUpdated {
        question: question.clone(),
    }]);
    let active = waiting_run(&question);
    let daemon = ScriptedDaemon::start(move |path, _| match path {
        kanto_contracts::daemon::observation::RUN_EVENTS => ScriptReply::Stream(stream.clone()),
        kanto_contracts::daemon::observation::RUN_SNAPSHOT => {
            ScriptReply::Json(200, serde_json::to_value(&active).unwrap())
        }
        _ => ScriptReply::Json(404, serde_json::json!(null)),
    });
    let session = fixture_session(&daemon.origin);
    for (json, target, command) in [
        (false, local_target(), "kanto"),
        (
            true,
            Target::Paired {
                machine: "srv_test".into(),
            },
            "kanto --machine srv_test",
        ),
    ] {
        let mut output = Vec::new();
        let mut error = Vec::new();
        let failure = runtime()
            .block_on(consume_run(
                &session,
                &target,
                "run",
                7,
                json,
                None,
                &mut output,
                &mut error,
            ))
            .unwrap_err()
            .to_string();
        assert!(
            failure.contains("waiting for your answer, not stopped"),
            "{failure}"
        );
        assert!(failure.contains(&format!("{command} tui")), "{failure}");
        assert!(
            failure.contains(&format!("{command} resume --chat 7")),
            "{failure}"
        );
        let visible = String::from_utf8(error).unwrap();
        assert!(visible.contains("Which release?"));
        assert!(visible.contains("1) Stable"));
        assert!(visible.contains("2) Preview"));
    }
}

#[test]
fn a_question_answered_at_the_terminal_is_sent_and_the_run_continues() {
    use crate::app::tests::{fixture_session, runtime, ScriptReply, ScriptedDaemon};
    use kanto_contracts::runs::{questions::QuestionStatus, AgentEvent};
    let mut question = pending_question();
    question.questions[0].multi_select = true;
    question.questions[0].allow_other = true;
    let mut second = question.questions[0].clone();
    second.question = "Which build?".into();
    question.questions.push(second);
    let mut answered = question.clone();
    answered.status = QuestionStatus::Answered;
    answered.answers = Some(vec![
        vec!["Preview".into(), "Canary, nightly".into()],
        vec!["999".into()],
    ]);
    answered.answered_at = Some(2);
    let stream = stream_of(&[
        AgentEvent::QuestionUpdated {
            question: question.clone(),
        },
        AgentEvent::QuestionUpdated {
            question: answered.clone(),
        },
        AgentEvent::RunCompleted,
    ]);
    let active = waiting_run(&question);
    let daemon = ScriptedDaemon::start(move |path, _| match path {
        kanto_contracts::daemon::observation::RUN_EVENTS => ScriptReply::Stream(stream.clone()),
        kanto_contracts::daemon::observation::RUN_SNAPSHOT => {
            ScriptReply::Json(200, serde_json::to_value(&active).unwrap())
        }
        "/api/agent/run/question/answer" => {
            ScriptReply::Json(200, serde_json::to_value(&answered).unwrap())
        }
        _ => ScriptReply::Json(404, serde_json::json!(null)),
    });
    let session = fixture_session(&daemon.origin);
    let mut input = std::io::Cursor::new(b"\xff\n2\nCanary, nightly\n\n999\n".to_vec());
    let mut output = Vec::new();
    let mut error = Vec::new();
    runtime()
        .block_on(consume_run(
            &session,
            &local_target(),
            "run",
            7,
            false,
            Some(Answers::Reader(&mut input)),
            &mut output,
            &mut error,
        ))
        .unwrap();
    let requests = daemon.requests();
    let sent = requests
        .iter()
        .find(|(path, _)| path == "/api/agent/run/question/answer")
        .expect("the answer is sent")
        .1
        .clone();
    assert_eq!(sent["question_id"], "question");
    assert_eq!(
        sent["answers"],
        serde_json::json!([["Preview", "Canary, nightly"], ["999"]])
    );
    let visible = String::from_utf8(error).unwrap();
    assert!(visible.contains("isn't valid UTF-8"), "{visible}");
    assert!(visible.contains("kanto: answer sent"), "{visible}");
}

#[test]
fn a_question_with_a_lost_answer_reply_can_finish_after_observed_resolution() {
    use crate::app::tests::{fixture_session, runtime, ScriptReply, ScriptedDaemon};
    use kanto_contracts::runs::{questions::QuestionStatus, AgentEvent};
    let mut question = pending_question();
    question.tool_call_id = "exec-1".into();
    let mut answered = question.clone();
    answered.status = QuestionStatus::Answered;
    answered.answers = Some(vec![vec!["Stable".into()]]);
    answered.answered_at = Some(2);
    let stream = stream_of(&[
        AgentEvent::ToolStarted {
            call_id: "exec-1".into(),
            name: "exec".into(),
            target: None,
            presentation_json: None,
        },
        AgentEvent::QuestionUpdated {
            question: question.clone(),
        },
        AgentEvent::QuestionUpdated {
            question: answered.clone(),
        },
        AgentEvent::RunCompleted,
    ]);
    let mut active = waiting_run(&question);
    active.snapshot_sequence = 2;
    let mut resolved = active.clone();
    resolved.pending_questions.clear();
    resolved.snapshot_sequence = 3;
    let submitted = std::sync::atomic::AtomicBool::new(false);
    let daemon = ScriptedDaemon::start(move |path, _| match path {
        kanto_contracts::daemon::observation::RUN_EVENTS => ScriptReply::Stream(stream.clone()),
        kanto_contracts::daemon::observation::RUN_SNAPSHOT => {
            let snapshot = if submitted.load(std::sync::atomic::Ordering::SeqCst) {
                &resolved
            } else {
                &active
            };
            ScriptReply::Json(200, serde_json::to_value(snapshot).unwrap())
        }
        "/api/agent/run/question/answer" => {
            submitted.store(true, std::sync::atomic::Ordering::SeqCst);
            ScriptReply::Lost
        }
        _ => ScriptReply::Json(404, serde_json::json!(null)),
    });
    let session = fixture_session(&daemon.origin);
    let mut input = std::io::Cursor::new(b"1\n".to_vec());
    let mut output = Vec::new();
    let mut error = Vec::new();
    runtime()
        .block_on(consume_run(
            &session,
            &local_target(),
            "run",
            7,
            false,
            Some(Answers::Reader(&mut input)),
            &mut output,
            &mut error,
        ))
        .unwrap();
    let requests = daemon.requests();
    let sent = requests
        .iter()
        .find(|(path, _)| path == "/api/agent/run/question/answer")
        .expect("the answer is sent")
        .1
        .clone();
    assert_eq!(sent["answers"], serde_json::json!([["Stable"]]));
    assert_eq!(
        requests
            .iter()
            .filter(|(path, _)| path == kanto_contracts::daemon::observation::RUN_SNAPSHOT)
            .count(),
        2
    );
}

#[test]
fn typed_answers_are_choices_or_allowed_text_and_nothing_else() {
    let mut question = pending_question().questions.remove(0);
    assert_eq!(
        parse_answer(&question, "2"),
        Some(vec!["Preview".to_owned()])
    );
    assert_eq!(parse_answer(&question, "3"), None);
    assert_eq!(parse_answer(&question, "Preview"), None);
    assert_eq!(parse_answer(&question, ""), None);
    question.allow_other = true;
    assert_eq!(
        parse_answer(&question, "Canary"),
        Some(vec!["Canary".to_owned()])
    );
}

#[test]
fn human_projection_requires_durable_success_and_keeps_latest_answer() {
    let mut p = RunProjection::new(7);
    p.apply(&AgentEvent::AssistantDelta {
        text: "tool preface".into(),
    });
    p.apply(&AgentEvent::AssistantMessageCompleted);
    p.apply(&AgentEvent::ToolStarted {
        call_id: "call".into(),
        name: "file_read".into(),
        target: None,
        presentation_json: None,
    });
    p.apply(&AgentEvent::AssistantDelta {
        text: "final answer".into(),
    });
    p.apply(&AgentEvent::AssistantMessageCompleted);
    assert_eq!(p.latest_answer(), "final answer");
    // A closing note saved after the answer is printed with it.
    p.apply(&AgentEvent::AssistantDelta {
        text: "Goal complete: ship it".into(),
    });
    p.apply(&AgentEvent::AssistantMessageCompleted);
    assert_eq!(p.latest_answer(), "final answer\n\nGoal complete: ship it");
    p.apply(&AgentEvent::Done);
    assert!(finish_run(&p).is_err());
    p.apply(&AgentEvent::RunCompleted);
    finish_run(&p).unwrap();
    // The real reader stops at completion; a later frame cannot re-settle it.
    p.apply(&AgentEvent::RunInterrupted {
        message: "late".into(),
    });
    finish_run(&p).unwrap();
    let mut interrupted = RunProjection::new(7);
    interrupted.apply(&AgentEvent::RunInterrupted {
        message: "uncertain".into(),
    });
    assert_eq!(
        finish_run(&interrupted).unwrap_err().to_string(),
        "uncertain"
    );
    interrupted.apply(&AgentEvent::Error {
        message: "trailing error must not replace the terminal explanation".into(),
    });
    assert_eq!(
        finish_run(&interrupted).unwrap_err().to_string(),
        "uncertain"
    );
}
#[test]
fn human_progress_uses_shared_unknown_outcomes_and_reasoning_promotion() {
    let mut run = RunProjection::new(7);
    let mut progress = Vec::new();
    for event in [
        AgentEvent::ThinkingDelta {
            text: "received café 中文🙂".into(),
        },
        AgentEvent::ThinkingPromotedToAnswer,
        AgentEvent::AssistantDelta {
            text: " answer".into(),
        },
        AgentEvent::AssistantMessageCompleted,
        AgentEvent::ToolStarted {
            call_id: "read".into(),
            name: "file_read".into(),
            target: Some("source.rs".into()),
            presentation_json: None,
        },
        AgentEvent::ToolResult {
            call_id: "read".into(),
            name: "file_read".into(),
            target: None,
            presentation_json: None,
            output: "unobserved".into(),
            ok: true,
            outcome: Some(kanto_contracts::runs::ToolOutcome::Unknown),
            duration_ms: Some(20),
        },
        AgentEvent::RunCompleted,
    ] {
        let update = run.apply(&event);
        print_progress(&mut progress, &run, update.progress.as_ref()).unwrap();
    }
    assert_eq!(run.latest_answer(), "received café 中文🙂 answer");
    finish_run(&run).unwrap();
    let progress = String::from_utf8(progress).unwrap();
    assert!(progress.contains("↗ file read source.rs · running"));
    assert!(progress.contains("? file read source.rs · unknown"));
    assert!(!progress.contains("· done"));
}

#[test]
fn validates_thinking_and_progress_is_bounded() {
    assert_eq!(parse_thinking("HIGH").unwrap(), ThinkingVariant::High);
    assert!(parse_thinking("turbo").is_err());
    assert!(one_line(&"x".repeat(500), 20).chars().count() <= 21);
}

#[test]
fn human_output_drops_terminal_controls_but_keeps_line_breaks() {
    let raw = "ok\u{1b}]52;c;cGF3bmVk\u{7}\u{1b}[2J line\r\nnext\tcol";
    assert_eq!(terminal_safe(raw), "ok]52;c;cGF3bmVk[2J line\nnext\tcol");
    assert_eq!(one_line("reason\n\u{1b}[31mred", 80), "reason [31mred");
}

#[test]
fn a_question_replayed_after_its_run_finished_does_not_stop_the_command() {
    use crate::app::tests::{fixture_session, runtime, ScriptReply, ScriptedDaemon};
    use kanto_contracts::runs::{questions::QuestionStatus, AgentEvent, RunLifecycleState};
    let question = pending_question();
    let mut answered = question.clone();
    answered.status = QuestionStatus::Answered;
    answered.answers = Some(vec![vec!["Stable".into()]]);
    answered.answered_at = Some(2);
    // The replay reaches the pending event before the answer and the completion.
    let stream = stream_of(&[
        AgentEvent::QuestionUpdated {
            question: question.clone(),
        },
        AgentEvent::QuestionUpdated { question: answered },
        AgentEvent::RunCompleted,
    ]);
    let mut finished = waiting_run(&question);
    finished.status = RunLifecycleState::Completed;
    finished.pending_questions = Vec::new();
    for snapshot_available in [true, false] {
        let stream = stream.clone();
        let finished = finished.clone();
        let daemon = ScriptedDaemon::start(move |path, _| match path {
            kanto_contracts::daemon::observation::RUN_EVENTS => ScriptReply::Stream(stream.clone()),
            kanto_contracts::daemon::observation::RUN_SNAPSHOT if snapshot_available => {
                ScriptReply::Json(200, serde_json::to_value(&finished).unwrap())
            }
            _ => ScriptReply::Json(404, serde_json::json!(null)),
        });
        let session = fixture_session(&daemon.origin);
        let mut output = Vec::new();
        let mut error = Vec::new();
        runtime()
            .block_on(consume_run(
                &session,
                &local_target(),
                "run",
                7,
                false,
                None,
                &mut output,
                &mut error,
            ))
            .unwrap();
        let visible = String::from_utf8(error).unwrap();
        assert!(!visible.contains("waiting for your answer"), "{visible}");
    }
}

#[test]
fn an_overlong_answer_is_refused_and_never_cut_to_a_prefix() {
    let mut input = std::io::Cursor::new(format!("1{},2\n2\n", " ".repeat(5000)).into_bytes());
    assert!(matches!(
        read_line(&mut input).unwrap(),
        Some(TypedLine::Overlong)
    ));
    assert!(matches!(
        read_line(&mut input).unwrap(),
        Some(TypedLine::Text(line)) if line == "2"
    ));
    assert!(read_line(&mut input).unwrap().is_none());
}
