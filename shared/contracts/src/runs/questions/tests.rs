use super::*;

fn input() -> AskUser {
    serde_json::from_value(
        serde_json::json!({"questions":[{"question":"Pick \"one\"?\nWhy?",
        "header":"雪雪雪雪雪雪雪雪雪雪雪雪", "options":[{"label":"A"},{"label":"B"}]}]}),
    )
    .unwrap()
}
#[test]
fn questions_validate_batch_header_and_choice_limits() {
    let mut input = input();
    assert!(input.validate().is_ok());
    input.questions[0].header.as_mut().unwrap().push('雪');
    assert!(input.validate().is_err());
    input.questions[0].header = None;
    input.questions[0].options.pop();
    assert!(input.validate().is_err());
    input.questions.clear();
    assert!(input.validate().is_err());
    let mut input = self::input();
    input.questions = vec![input.questions[0].clone(); 9];
    assert!(input.validate().is_err());
}
#[test]
fn ask_user_keeps_its_limit_of_four_choice_questions_with_four_options() {
    let mut ask = input();
    assert!(ask.validate_for_ask_user().is_ok());
    ask.questions = vec![ask.questions[0].clone(); 5];
    assert!(ask.validate_for_ask_user().is_err());
    let mut ask = input();
    ask.questions[0].options = vec![ask.questions[0].options[0].clone(); 5];
    assert!(ask.validate_for_ask_user().is_err());
    let mut ask = input();
    ask.questions[0].kind = QuestionKind::Text;
    ask.questions[0].options.clear();
    assert!(ask.validate_for_ask_user().is_err());
}

#[test]
fn questions_accept_custom_text_and_format_exactly_one_line_per_question() {
    let mut input = input();
    let answers = vec![vec!["Custom \"雪\"\nanswer".into()]];
    assert!(input.validate_answers(&answers).is_ok());
    assert_eq!(
        input.format_answers(&answers),
        "\"Pick \\\"one\\\"?\\nWhy?\" = [\"Custom \\\"雪\\\"\\nanswer\"]"
    );
    assert!(input.validate_answers(&[]).is_err());
    assert!(input.validate_answers(&[vec![" ".into()]]).is_err());
    assert!(input
        .validate_answers(&[vec!["A".into(), "B".into()]])
        .is_err());
    input.questions[0].multi_select = true;
    for pair in [["A", "B"], ["A", "Custom"]] {
        assert!(input
            .validate_answers(&[pair.map(String::from).to_vec()])
            .is_ok());
    }
    for pair in [["A", "A"], ["Custom", "Another"]] {
        assert!(input
            .validate_answers(&[pair.map(String::from).to_vec()])
            .is_err());
    }
}
#[test]
fn comma_labels_preserve_answer_boundaries() {
    let ask: AskUser = serde_json::from_value(serde_json::json!({"questions":[{
        "question":"Question", "multi_select":true, "allow_other":false,
        "options":[{"label":"A"},{"label":"B"},{"label":"A, B"}]
    }]}))
    .unwrap();
    let separate = vec![vec!["A".into(), "B".into()]];
    let combined = vec![vec!["A, B".into()]];
    ask.validate_answers(&separate).unwrap();
    ask.validate_answers(&combined).unwrap();
    assert_eq!(
        ask.format_answers(&separate),
        "\"Question\" = [\"A\",\"B\"]"
    );
    assert_eq!(ask.format_answers(&combined), "\"Question\" = [\"A, B\"]");
}

#[test]
fn labels_are_bounded_and_unambiguous_before_publication() {
    for character in ['x', '雪'] {
        let mut ask = input();
        ask.questions[0].options[0].label = character.to_string().repeat(160);
        assert!(ask.validate_for_ask_user().is_ok());
        ask.questions[0].options[0].label.push(character);
        assert!(ask.validate_for_ask_user().is_err());
    }
    let mut ask = input();
    ask.questions[0].options[1].label = "A".into();
    ask.questions[0].options[1].description = Some("A different action".into());
    assert!(ask.validate_for_ask_user().is_err());
    assert!(super::super::pieces::Piece::Choices {
        question: "Pick one".into(),
        options: ask.questions[0].options.clone(),
        multi_select: false,
        allow_typed_answer: false,
    }
    .validate()
    .is_err());
    assert!(validate_options(["Continue", "Continue"].into_iter()).is_err());
}

#[test]
fn typed_answers_follow_the_question_kind() {
    let ask: AskUser = serde_json::from_value(serde_json::json!({"questions":[
        {"question":"Name?","kind":"text"},
        {"question":"Age?","kind":"number"},
        {"question":"Subscribe?","kind":"checkbox"},
        {"question":"Plan?","options":[{"label":"Free"},{"label":"Pro"}],"allow_other":false}
    ]}))
    .unwrap();
    assert!(ask.validate().is_ok());
    let answers = |a: [&str; 4]| a.map(|s| vec![s.to_string()]).to_vec();
    assert!(ask
        .validate_answers(&answers(["Ada", "36.5", "yes", "Pro"]))
        .is_ok());
    assert!(ask
        .validate_answers(&answers(["Ada", "old", "yes", "Pro"]))
        .is_err());
    assert!(ask
        .validate_answers(&answers(["Ada", "36", "maybe", "Pro"]))
        .is_err());
    assert!(ask
        .validate_answers(&answers(["Ada", "36", "no", "Enterprise"]))
        .is_err());
    assert_eq!(
        ask.format_answers(&answers(["Ada", "36", "no", "Free"])),
        "\"Name?\" = [\"Ada\"]\n\"Age?\" = [\"36\"]\n\"Subscribe?\" = [\"no\"]\n\"Plan?\" = [\"Free\"]"
    );
    // Only choice questions take options.
    let mut bad = ask.clone();
    bad.questions[0].options = ask.questions[3].options.clone();
    assert!(bad.validate().is_err());
}
