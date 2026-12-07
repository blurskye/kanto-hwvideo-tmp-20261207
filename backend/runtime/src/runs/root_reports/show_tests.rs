//! The `show` tool through the native loop and the scripted provider: every kind of
//! piece, the answer to a choice and a form returning to the model, and a reload.
use super::questions_tests::{pending_question, start_run_and_wait_for_question};
use super::*;
use kanto_contracts::conversations::transcript::TranscriptRequest;
use kanto_contracts::runs::pieces::{ChartKind, Link, Piece, Series};
use kanto_contracts::runs::questions::{AnswerQuestion, QuestionStatus};
use kanto_contracts::runs::AgentEvent;
use kanto_contracts::tools::ToolPresentation;

pub(super) const PROMPT: &str = "SHOW-PIECES-TEST";

fn pieces_call(items: &[(&str, Value)]) -> String {
    let calls: Vec<Value> = items
        .iter()
        .enumerate()
        .map(|(index, (id, arguments))| {
            json!({"index":index,"id":id,"type":"function",
                "function":{"name":"show","arguments":arguments.to_string()}})
        })
        .collect();
    let delta = json!({"choices":[{"index":0,"delta":{"tool_calls":calls},"finish_reason":null}]});
    let finish = json!({"choices":[{"index":0,"delta":{},"finish_reason":"tool_calls"}]});
    format!("data: {delta}\n\ndata: {finish}\n\ndata: [DONE]\n\n")
}

/// Turn one shows the four display pieces and a bad one together, turn two a choice,
/// turn three a form, then the model finishes.
pub(super) fn answer(results: &[&str]) -> String {
    if !results.contains(&"piece-table") {
        return pieces_call(&[
            (
                "piece-table",
                json!({"kind":"table","title":"Fruit","columns":["Name","Qty"],"rows":[["Apple",3],["Pear",12]]}),
            ),
            (
                "piece-chart",
                json!({"kind":"chart","type":"bar","labels":["Q1","Q2"],"series":[{"name":"Sales","values":[5,9]}]}),
            ),
            (
                "piece-card",
                json!({"kind":"card","title":"Docs","body":"Read the guide","link":{"url":"https://example.com","label":"Guide"}}),
            ),
            (
                "piece-progress",
                json!({"kind":"progress","label":"Upload","value":40}),
            ),
            ("piece-bad", json!({"kind":"gauge"})),
            (
                "piece-bad-link",
                json!({"kind":"card","title":"No destination","link":{"url":"https://"}}),
            ),
        ]);
    }
    if !results.contains(&"piece-choices") {
        return call(
            "piece-choices",
            "show",
            json!({"kind":"choices","question":"Pick one","options":[{"label":"Red"},{"label":"Blue"}]}),
        );
    }
    if !results.contains(&"piece-form") {
        return call(
            "piece-form",
            "show",
            json!({"kind":"form","title":"Sign up","fields":[
                {"label":"Name","type":"text"},{"label":"Age","type":"number"},
                {"label":"Plan","type":"select","options":["Free","Pro"]},{"label":"News","type":"checkbox"}]}),
        );
    }
    text("PIECES-DONE")
}

fn tool_result<'a>(
    events: &'a [(i64, AgentEvent)],
    id: &str,
) -> Option<(&'a str, bool, Option<ToolPresentation>)> {
    events.iter().find_map(|(_, event)| match event {
        AgentEvent::ToolResult {
            call_id,
            output,
            ok,
            presentation_json,
            ..
        } if call_id == id => Some((
            output.as_str(),
            *ok,
            presentation_json
                .as_deref()
                .map(|json| serde_json::from_str(json).unwrap()),
        )),
        _ => None,
    })
}

#[tokio::test]
async fn show_displays_pieces_and_returns_choice_and_form_answers_to_the_model() {
    let h = Harness::start(false, 1, false).await;
    let choices = start_run_and_wait_for_question(&h, AgentRunMode::Build, PROMPT).await;
    assert_eq!(choices.tool_call_id, "piece-choices");
    assert!(
        !choices.questions[0].allow_other,
        "typed answers are off unless asked for"
    );

    // The display pieces finished at once and the bad one failed with a clear reason.
    let events = crate::runs::events::events_after(h.database(), ROOT, 0)
        .await
        .unwrap();
    let display = [
        (
            "piece-table",
            Piece::Table {
                title: Some("Fruit".into()),
                columns: vec!["Name".into(), "Qty".into()],
                rows: vec![
                    vec!["Apple".into(), "3".into()],
                    vec!["Pear".into(), "12".into()],
                ],
            },
        ),
        (
            "piece-chart",
            Piece::Chart {
                title: None,
                chart: ChartKind::Bar,
                labels: vec!["Q1".into(), "Q2".into()],
                series: vec![Series {
                    name: "Sales".into(),
                    values: vec![5.0, 9.0],
                }],
            },
        ),
        (
            "piece-card",
            Piece::Card {
                title: "Docs".into(),
                body: "Read the guide".into(),
                link: Some(Link {
                    url: "https://example.com".into(),
                    label: Some("Guide".into()),
                }),
            },
        ),
        (
            "piece-progress",
            Piece::Progress {
                label: "Upload".into(),
                value: 40.0,
                max: 100.0,
            },
        ),
    ];
    for (id, expected) in &display {
        let (output, ok, presentation) = tool_result(&events, id).unwrap();
        assert_eq!((output, ok), ("Shown to the user.", true), "{id}");
        assert_eq!(presentation.unwrap().piece.as_ref(), Some(expected), "{id}");
    }
    let (bad, ok, _) = tool_result(&events, "piece-bad").unwrap();
    assert!(!ok && bad.contains("unknown variant"), "{bad}");
    let (bad, ok, _) = tool_result(&events, "piece-bad-link").unwrap();
    assert!(!ok && bad.contains("with a host"), "{bad}");
    assert_eq!(h.status(ROOT).await, Some(RunLifecycleState::Running));

    // Answering the choice returns it to the model, which then asks the form.
    let owner_answer = |question: &kanto_contracts::runs::questions::PendingQuestion,
                        answers: Vec<Vec<&str>>| {
        let answer = AnswerQuestion {
            question_id: question.id.clone(),
            answers: answers
                .into_iter()
                .map(|a| a.into_iter().map(String::from).collect())
                .collect(),
        };
        crate::runs::questions::answer(&h.resources, &h.caller, answer)
    };
    // A typed answer is refused for choices that did not allow one.
    assert!(owner_answer(&choices, vec![vec!["Green"]]).await.is_err());
    assert_eq!(
        owner_answer(&choices, vec![vec!["Blue"]])
            .await
            .unwrap()
            .status,
        QuestionStatus::Answered
    );
    let mut waiting;
    until!(h, "the form", {
        waiting = pending_question(&h)
            .await
            .filter(|q| q.tool_call_id == "piece-form");
        waiting.is_some()
    });
    let form = waiting.unwrap();
    assert!(
        owner_answer(
            &form,
            vec![vec!["Ada"], vec!["old"], vec!["Pro"], vec!["yes"]]
        )
        .await
        .is_err(),
        "a number field takes numbers"
    );
    owner_answer(
        &form,
        vec![vec!["Ada"], vec!["36"], vec!["Pro"], vec!["yes"]],
    )
    .await
    .unwrap();
    original_fixture::terminal(h.database(), ROOT).await;
    assert_eq!(
        h.status(ROOT).await,
        Some(RunLifecycleState::Completed),
        "{}",
        h.explain().await
    );

    let requests = h.script.requests.lock().unwrap().clone();
    let last = requests.last().unwrap()["messages"]
        .as_array()
        .unwrap()
        .clone();
    let output = |id: &str| {
        last.iter()
            .find(|m| m["tool_call_id"] == id)
            .map(|m| m["content"].as_str().unwrap().to_owned())
    };
    assert_eq!(
        output("piece-choices").unwrap(),
        "\"Pick one\" = [\"Blue\"]"
    );
    assert_eq!(
        output("piece-form").unwrap(),
        "\"Name\" = [\"Ada\"]\n\"Age\" = [\"36\"]\n\"Plan\" = [\"Pro\"]\n\"News\" = [\"yes\"]"
    );
    assert_eq!(requests.len(), 4);

    // After a reload the API transcript still carries every piece, and the answered
    // choice and form carry their answers.
    let page = crate::conversations::transcript::page(
        h.database(),
        h.caller.principal(),
        &TranscriptRequest {
            chat_id: 1,
            before: None,
            through: i64::MAX,
            limit: 20,
        },
        None,
    )
    .await
    .unwrap();
    let stored = |id: &str| -> ToolPresentation {
        let entry = page
            .entries
            .iter()
            .find(|e| e.tool_call_id.as_deref() == Some(id))
            .unwrap_or_else(|| panic!("{id} missing"));
        assert!(
            !entry.presentation_deferred,
            "{id} must redraw without a second fetch"
        );
        serde_json::from_str(entry.message.tool_presentation_json.as_ref().unwrap()).unwrap()
    };
    let kind = |id: &str| serde_json::to_value(stored(id).piece.unwrap()).unwrap()["kind"].clone();
    for (id, expected) in display {
        assert_eq!(stored(id).piece, Some(expected), "{id}");
    }
    assert_eq!(kind("piece-choices"), "choices");
    assert_eq!(kind("piece-form"), "form");
    assert!(stored("piece-bad").piece.is_none());
    assert!(stored("piece-bad-link").piece.is_none());
    let table = stored("piece-table");
    assert_eq!(table.title, "Table");
    assert!(table.question.is_none());
    let question = stored("piece-form").question.unwrap();
    assert_eq!(question.status, QuestionStatus::Answered);
    assert_eq!(question.answers.unwrap()[1], vec!["36"]);
    h.close().await;
}
