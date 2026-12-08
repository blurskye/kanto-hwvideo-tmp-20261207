use super::*;
use crossterm::event::KeyEvent;

fn question(multi: bool) -> PendingQuestion {
    serde_json::from_value(serde_json::json!({
        "id":"q", "run_id":"run", "chat_id":8, "tool_call_id":"call", "created_at":1,
        "status":"pending", "questions":[{"question":"Which color?", "header":"Color", "multi_select":multi,
        "options":[{"label":"Red","description":"Warm"},{"label":"Blue"}]}]
    })).unwrap()
}
fn key(code: KeyCode) -> Event {
    Event::Key(KeyEvent::new(code, KeyModifiers::NONE))
}

#[test]
fn question_keys_single_multi_and_unicode_other() {
    let q = question(false);
    let mut form = QuestionInput::new(&q);
    form.event(&q, &key(KeyCode::Down));
    assert_eq!(
        form.event(&q, &key(KeyCode::Enter)).1.unwrap().answers,
        vec![vec!["Blue"]]
    );
    assert_eq!(
        form.event(&q, &key(KeyCode::Char('1'))).1.unwrap().answers,
        vec![vec!["Red"]]
    );
    form.event(&q, &key(KeyCode::Char('3')));
    form.event(&q, &Event::Paste("Green 雪🙂".into()));
    form.event(&q, &key(KeyCode::Backspace));
    assert_eq!(
        form.event(&q, &key(KeyCode::Enter)).1.unwrap().answers,
        vec![vec!["Green 雪"]]
    );
    let q = question(true);
    let mut form = QuestionInput::new(&q);
    form.event(&q, &key(KeyCode::Char(' ')));
    form.event(&q, &key(KeyCode::Down));
    form.event(&q, &key(KeyCode::Char(' ')));
    assert_eq!(
        form.event(&q, &key(KeyCode::Enter)).1.unwrap().answers,
        vec![vec!["Red", "Blue"]]
    );
    form.submitting = true;
    assert!(form.event(&q, &key(KeyCode::Enter)).1.is_none());
    assert!(form.event(&q, &key(KeyCode::Esc)).1.is_none());
}

#[test]
fn questions_enter_moves_through_batch_then_submits_every_answer() {
    let mut q = question(false);
    q.questions.push(q.questions[0].clone());
    let mut form = QuestionInput::new(&q);
    assert!(form.event(&q, &key(KeyCode::Enter)).1.is_none());
    assert_eq!(
        form.event(&q, &key(KeyCode::Char('2'))).1.unwrap().answers,
        vec![vec!["Red"], vec!["Blue"]]
    );
}

#[test]
fn question_transcript_replay_and_answer_stay_in_one_read_only_row() {
    use kanto_client::{connection::ResourceContext, http::HttpConnection};
    let session = Session::new(
        HttpConnection::new("http://127.0.0.1:8192", "fixture-token")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "runtime".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        },
    );
    let mut t = Transcript::new(true);
    t.bind_origin(&session).unwrap();
    let ticket = RunTicket {
        run_id: "run".into(),
        chat_id: 8,
        accepted_sequence: 1,
    };
    t.bind_run(ticket.clone()).unwrap();
    let mut q = question(false);
    assert_eq!(
        t.apply(
            &ticket,
            &SequencedAgentEvent {
                sequence: 1,
                event: AgentEvent::QuestionUpdated {
                    question: q.clone()
                }
            }
        ),
        ApplyResult::Applied
    );
    assert_eq!(t.lines().len(), 1);
    assert_eq!(transcript_text(&t).trim(), "◌ Waiting for your answer");
    let (_, Some(QuestionAction::Answer(answer))) = t.question_event(&key(KeyCode::Char('2')))
    else {
        panic!("2 should answer the second choice");
    };
    q.status = QuestionStatus::Answered;
    q.answers = Some(answer.answers);
    assert_eq!(
        t.apply(
            &ticket,
            &SequencedAgentEvent {
                sequence: 2,
                event: AgentEvent::QuestionUpdated { question: q }
            }
        ),
        ApplyResult::Applied
    );
    assert!(t.pending_question().is_none());
    assert!(t.question_event(&key(KeyCode::Enter)).1.is_none());
    let text = t
        .lines()
        .iter()
        .map(SourceLine::searchable_text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(text.contains("Blue") && text.contains("Answered"));
    assert!(!text.contains("Other:"));
    assert_eq!(t.blocks.len(), 1);
}

fn form() -> PendingQuestion {
    serde_json::from_value(serde_json::json!({
        "id":"f", "run_id":"run", "chat_id":8, "tool_call_id":"call", "created_at":1,
        "status":"pending", "questions":[
            {"question":"Name","kind":"text"},
            {"question":"Age","kind":"number"},
            {"question":"News","kind":"checkbox"},
            {"question":"Plan","options":[{"label":"Free"},{"label":"Pro"}],"allow_other":false}
        ]
    }))
    .unwrap()
}
fn type_text(form: &mut QuestionInput, q: &PendingQuestion, text: &str) {
    for c in text.chars() {
        form.event(q, &key(KeyCode::Char(c)));
    }
}

#[test]
fn form_keys_type_text_and_numbers_toggle_the_checkbox_and_pick_a_select() {
    let q = form();
    let mut input = QuestionInput::new(&q);
    // The first field takes typing at once; Enter moves on.
    type_text(&mut input, &q, "Ada 雪");
    input.event(&q, &key(KeyCode::Enter));
    type_text(&mut input, &q, "3x");
    input.event(&q, &key(KeyCode::Enter));
    input.event(&q, &key(KeyCode::Enter));
    // Enter on the last field with a bad number reports it and stays.
    let (_, answer) = input.event(&q, &key(KeyCode::Enter));
    assert!(answer.is_none());
    assert!(input.error.is_some());
    // Fix the number: BackTab goes back two fields, Backspace removes the x.
    input.event(&q, &key(KeyCode::BackTab));
    input.event(&q, &key(KeyCode::BackTab));
    assert_eq!(input.current, 1);
    input.event(&q, &key(KeyCode::Backspace));
    input.event(&q, &key(KeyCode::Enter));
    input.event(&q, &key(KeyCode::Char(' ')));
    input.event(&q, &key(KeyCode::Enter));
    let (_, answer) = input.event(&q, &key(KeyCode::Char('2')));
    assert_eq!(
        answer.unwrap().answers,
        vec![vec!["Ada 雪"], vec!["3"], vec!["yes"], vec!["Pro"]]
    );
    // A select has no typed answer: Tab skips to the next field instead of an Other box.
    let mut input = QuestionInput::new(&q);
    input.event(&q, &key(KeyCode::Tab));
    input.event(&q, &key(KeyCode::Tab));
    input.event(&q, &key(KeyCode::Tab));
    assert_eq!((input.current, input.editing_other), (3, false));
    input.event(&q, &key(KeyCode::Tab));
    assert_eq!((input.current, input.editing_other), (0, true));
}

fn applied(t: &mut Transcript, ticket: &RunTicket, sequence: i64, event: AgentEvent) {
    assert_eq!(
        t.apply(ticket, &SequencedAgentEvent { sequence, event }),
        ApplyResult::Applied
    );
}

fn transcript_text(t: &Transcript) -> String {
    t.lines()
        .iter()
        .map(SourceLine::searchable_text)
        .collect::<Vec<_>>()
        .join("\n")
}

#[test]
fn show_pieces_redraw_in_the_transcript_and_a_form_keeps_its_title() {
    use kanto_client::{connection::ResourceContext, http::HttpConnection};
    let session = Session::new(
        HttpConnection::new("http://127.0.0.1:8192", "fixture-token")
            .unwrap()
            .into(),
        ResourceContext {
            runtime_id: "runtime".into(),
            principal_id: "owner".into(),
            project_directory_id: None,
        },
    );
    let mut t = Transcript::new(true);
    t.bind_origin(&session).unwrap();
    let ticket = RunTicket {
        run_id: "run".into(),
        chat_id: 8,
        accepted_sequence: 1,
    };
    t.bind_run(ticket.clone()).unwrap();
    let presentation = |title: &str, piece: serde_json::Value| {
        serde_json::json!({"version":1,"kind":"other","title":title,"arguments":{},"piece":piece})
            .to_string()
    };
    applied(
        &mut t,
        &ticket,
        1,
        AgentEvent::ToolStarted {
            call_id: "table".into(),
            name: "show".into(),
            target: None,
            presentation_json: Some(presentation(
                "Table",
                serde_json::json!(
            {"kind":"table","title":"Fruit","columns":["Name","Qty"],"rows":[["Apple","3"]]}),
            )),
        },
    );
    applied(
        &mut t,
        &ticket,
        2,
        AgentEvent::ToolStarted {
            call_id: "form".into(),
            name: "show".into(),
            target: None,
            presentation_json: Some(presentation(
                "Form",
                serde_json::json!(
            {"kind":"form","title":"Sign up","fields":[{"label":"Name","type":"text"}]}),
            )),
        },
    );
    let mut q = form();
    q.tool_call_id = "form".into();
    q.questions.truncate(1);
    applied(
        &mut t,
        &ticket,
        3,
        AgentEvent::QuestionUpdated { question: q },
    );
    let text = transcript_text(&t);
    for expected in [
        "Fruit",
        "Name   Qty",
        "Apple    3",
        "Waiting for your answer",
    ] {
        assert!(text.contains(expected), "{expected}\n{text}");
    }
    // The form keeps its title in the question band, not the waiting row.
    assert!(!text.contains("Sign up"));
    assert_eq!(
        t.question_band(Instant::now()).unwrap().title,
        Some("Sign up")
    );
    // Only the form waits; the table is already complete.
    assert_eq!(t.pending_question().unwrap().1.tool_call_id, "form");
}
