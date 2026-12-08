use super::*;
use kanto_contracts::runs::questions::{PendingQuestion, QuestionStatus};

fn ask(app: &mut TuiApp) -> (RequestOwner, PendingQuestion) {
    let id = app.selected_id();
    let owner = app
        .sessions
        .begin_submission(id, "Review the research pipeline".into())
        .unwrap();
    started(app, &owner, 7);
    app.selected_mut()
        .set_title("Review the research pipeline".into());
    app.selected_mut().context.agent = Some("Sisyphus".into());
    paste(app, "keep this draft");
    let run_id = app.selected().run().unwrap().ticket.run_id.clone();
    let question: PendingQuestion = serde_json::from_value(serde_json::json!({
        "id": "question-1", "run_id": run_id, "chat_id": 7, "tool_call_id": "call-question",
        "created_at": 1, "status": "pending",
        "questions": [{
            "question": "Two windows are just under the minimum. What should happen to them?",
            "options": [{"label":"Mark them provisional"},{"label":"Drop them"},{"label":"Keep them as final"}]
        }]
    })).unwrap();
    observed(
        app,
        &owner,
        1,
        AgentEvent::QuestionUpdated {
            question: question.clone(),
        },
    );
    (owner, question)
}

#[test]
fn question_keys_answer_or_dismiss_without_touching_the_draft_or_stopping_the_run() {
    for (code, route, status) in [
        (
            KeyCode::Char('2'),
            "/api/agent/run/question/answer",
            QuestionStatus::Answered,
        ),
        (
            KeyCode::Esc,
            "/api/agent/run/question/dismiss",
            QuestionStatus::Dismissed,
        ),
    ] {
        let request = std::sync::Arc::new(std::sync::Mutex::new(None::<PendingQuestion>));
        let response = request.clone();
        let daemon = Loopback::new(move |path, body| {
            if path != route {
                return json(serde_json::Value::Null);
            }
            let mut question = response.lock().unwrap().clone().unwrap();
            assert_eq!(body["question_id"], question.id);
            question.status = status;
            if status == QuestionStatus::Dismissed {
                assert_eq!(body["run_id"], question.run_id);
            } else {
                assert_eq!(body["answers"], serde_json::json!([["Drop them"]]));
                question.answers = Some(vec![vec!["Drop them".into()]]);
                question.answered_at = Some(2);
            }
            json(serde_json::to_value(question).unwrap())
        });
        let runtime = runtime();
        let mut app = daemon.app(&runtime);
        let (_, question) = ask(&mut app);
        *request.lock().unwrap() = Some(question);
        key(&mut app, code, KeyModifiers::NONE);
        pump(&mut app, |app| {
            app.selected()
                .transcript
                .transcript
                .pending_question()
                .is_none()
        });
        assert_eq!(daemon.count(route), 1);
        assert_eq!(daemon.count("/api/agent/run/cancel"), 0);
        assert_eq!(app.selected().editor.text(), "keep this draft");
        let transcript = &app.selected().transcript.transcript;
        if status == QuestionStatus::Answered {
            let deadline = transcript.question_hold_until().expect("answer hold");
            assert!(transcript
                .question_band(deadline - std::time::Duration::from_millis(1))
                .is_some_and(|band| band.held));
            assert!(transcript.question_band(deadline).is_none());
        } else {
            assert!(transcript.question_hold_until().is_none());
            assert!(transcript
                .question_band(std::time::Instant::now())
                .is_none());
        }
    }
}

#[test]
fn a_question_that_cannot_be_dismissed_stays_open_with_a_retry_message() {
    let mut app = app();
    ask(&mut app);
    key(&mut app, KeyCode::Esc, KeyModifiers::NONE);
    let transcript = &app.selected().transcript.transcript;
    assert!(transcript.pending_question().is_some());
    assert!(screen(&mut app, 80, 24).contains("Couldn't dismiss the question."));
}

#[test]
fn dump_scenes_questions() {
    use crate::tui::test_support::dump_frame;
    let Some(dir) = std::env::var_os("KANTO_TUI_DUMP_DIR") else {
        return;
    };
    let dir = std::path::Path::new(&dir);
    let mut app = app();
    let (owner, mut question) = ask(&mut app);
    let dump = |app: &mut TuiApp, name| {
        for (cols, rows) in [(120, 40), (80, 24)] {
            dump_frame(dir, name, app, cols, rows);
        }
    };
    dump(&mut app, "question-choices");
    key(&mut app, KeyCode::Char('4'), KeyModifiers::NONE);
    dump(&mut app, "question-other");
    question.status = QuestionStatus::Answered;
    question.answers = Some(vec![vec!["Mark them provisional".into()]]);
    observed(
        &mut app,
        &owner,
        2,
        AgentEvent::QuestionUpdated { question },
    );
    dump(&mut app, "question-answered");
}
