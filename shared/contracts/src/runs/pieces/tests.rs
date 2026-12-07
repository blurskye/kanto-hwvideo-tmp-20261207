use super::*;
use crate::runs::questions::MAX_OPTIONS;
use serde_json::{json, Value};

fn piece(value: Value) -> Result<Piece, String> {
    let piece: Piece = serde_json::from_value(value).map_err(|e| e.to_string())?;
    piece.validate()?;
    Ok(piece)
}

fn err(value: Value) -> String {
    piece(value).unwrap_err()
}

#[test]
fn every_kind_parses_and_validates() {
    let all = [
        json!({"kind":"table","columns":["Name","Qty"],"rows":[["Apple",3],["Pear",null],["Fig",true]]}),
        json!({"kind":"choices","question":"Pick","options":[{"label":"A"},{"label":"B","description":"b"}]}),
        json!({"kind":"form","title":"Sign up","fields":[
            {"label":"Name","type":"text"},{"label":"Age","type":"number"},
            {"label":"Plan","type":"select","options":["Free","Pro"]},{"label":"News","type":"checkbox"}]}),
        json!({"kind":"card","title":"Docs","body":"Read **this**","link":{"url":"https://example.com","label":"Open"}}),
        json!({"kind":"progress","label":"Upload","value":40.5}),
        json!({"kind":"chart","type":"line","labels":["a","b"],"series":[{"name":"s","values":[1,2.5]}]}),
    ];
    let kinds: Vec<_> = all.into_iter().map(|v| piece(v).unwrap()).collect();
    assert_eq!(
        kinds.iter().map(Piece::is_interactive).collect::<Vec<_>>(),
        [false, true, true, false, false, false]
    );
    // Numbers, booleans and null are shown as text.
    let Piece::Table { rows, .. } = &kinds[0] else {
        panic!()
    };
    assert_eq!(rows[1], ["Pear", ""]);
    assert_eq!(rows[0], ["Apple", "3"]);
    assert_eq!(rows[2], ["Fig", "true"]);
    // A progress bar defaults to a maximum of 100.
    assert!(matches!(&kinds[4], Piece::Progress { max, .. } if *max == 100.0));
    // The piece survives the stored presentation round trip.
    for piece in &kinds {
        let back: Piece = serde_json::from_str(&serde_json::to_string(piece).unwrap()).unwrap();
        assert_eq!(&back, piece);
    }
}

#[test]
fn interactive_pieces_become_questions() {
    let choices = piece(
        json!({"kind":"choices","question":"Pick","multi_select":true,
        "allow_typed_answer":true,"options":[{"label":"A"},{"label":"B"}]}),
    )
    .unwrap();
    let ask = choices.questions().unwrap();
    assert!(ask.validate().is_ok());
    assert!(ask.questions[0].multi_select && ask.questions[0].allow_other);
    // Typed answers are off unless the piece asks for them.
    let strict =
        piece(json!({"kind":"choices","question":"Pick","options":[{"label":"A"},{"label":"B"}]}))
            .unwrap();
    let ask = strict.questions().unwrap();
    assert!(ask.validate_answers(&[vec!["A".into()]]).is_ok());
    assert!(ask.validate_answers(&[vec!["C".into()]]).is_err());

    let form = piece(json!({"kind":"form","fields":[
        {"label":"Age","type":"number"},{"label":"Plan","type":"select","options":["Free","Pro"]},
        {"label":"News","type":"checkbox"}]}))
    .unwrap();
    let ask = form.questions().unwrap();
    assert!(ask.validate().is_ok());
    assert!(ask
        .validate_answers(&[vec!["7".into()], vec!["Pro".into()], vec!["yes".into()]])
        .is_ok());
    assert!(ask
        .validate_answers(&[vec!["x".into()], vec!["Pro".into()], vec!["yes".into()]])
        .is_err());
    assert!(piece(json!({"kind":"card","title":"t"}))
        .unwrap()
        .questions()
        .is_none());
}

#[test]
fn bad_descriptions_get_clear_errors() {
    assert!(err(json!({"kind":"gauge"})).contains("unknown variant"));
    assert!(err(json!({"kind":"card","title":"t","colour":"red"})).contains("unknown field"));
    assert!(
        err(json!({"kind":"table","columns":["a","b"],"rows":[["1"]]}))
            .contains("Row 1 has 1 cells")
    );
    assert!(err(json!({"kind":"table","columns":[],"rows":[]})).contains("columns"));
    let rows: Vec<Vec<i32>> = vec![vec![1]; MAX_ROWS + 1];
    assert!(err(json!({"kind":"table","columns":["a"],"rows":rows})).contains("at most 100 rows"));
    let columns: Vec<String> = (0..=MAX_COLUMNS).map(|i| i.to_string()).collect();
    assert!(err(json!({"kind":"table","columns":columns,"rows":[]})).contains("columns"));
    let wide: Vec<Vec<String>> = vec![vec!["y".repeat(100); 6]; 50];
    assert!(
        err(json!({"kind":"table","columns":["a","b","c","d","e","f"],"rows":wide}))
            .contains("too large")
    );
    let long = "x".repeat(MAX_CELL + 1);
    assert!(err(json!({"kind":"table","columns":["a"],"rows":[[long]]})).contains("cell"));

    assert!(
        err(json!({"kind":"choices","question":"q","options":[{"label":"A"}]}))
            .contains("2 to 8 options")
    );
    let options: Vec<Value> = (0..=MAX_OPTIONS)
        .map(|i| json!({"label": i.to_string()}))
        .collect();
    assert!(
        err(json!({"kind":"choices","question":"q","options":options})).contains("2 to 8 options")
    );
    assert!(err(json!({"kind":"form","fields":[]})).contains("one and eight questions"));
    assert!(err(json!({"kind":"choices","question":"q","options":[
        {"label":"A","description":"x".repeat(2001)},{"label":"B"}
    ]}))
    .contains("option descriptions"));
    assert!(err(
        json!({"kind":"form","fields":[{"label":"p","type":"select","options":["only"]}]})
    )
    .contains("options"));
    assert!(
        err(json!({"kind":"form","fields":[{"label":"p","type":"text","options":["a","b"]}]}))
            .contains("Only a select")
    );
    assert!(
        err(json!({"kind":"form","fields":[{"label":"p","type":"slider"}]}))
            .contains("unknown variant")
    );

    assert!(err(json!({"kind":"card","title":" "})).contains("title"));
    assert!(
        err(json!({"kind":"card","title":"t","link":{"url":"javascript:alert(1)"}}))
            .contains("http")
    );
    assert!(
        err(json!({"kind":"progress","label":"p","value":5,"max":4})).contains("between 0 and max")
    );
    assert!(
        err(json!({"kind":"progress","label":"p","value":1,"max":0})).contains("max above zero")
    );

    let chart = |labels: Value, series: Value| json!({"kind":"chart","type":"bar","labels":labels,"series":series});
    assert!(
        err(chart(json!(["a", "b"]), json!([{"name":"s","values":[1]}])))
            .contains("1 values but the chart has 2 labels")
    );
    assert!(err(chart(json!(["a"]), json!([]))).contains("1 to 2 series"));
    let three: Vec<Value> = (0..3)
        .map(|i| json!({"name":i.to_string(),"values":[1]}))
        .collect();
    assert!(err(chart(json!(["a"]), json!(three))).contains("1 to 2 series"));
    assert!(err(chart(
        json!(["a", "b"]),
        json!([{"name":"s","values":[-1e308, 1e308]}])
    ))
    .contains("too large to draw"));
    // Choices and forms are stored twice and then answered, so they get a smaller budget.
    let long = "x".repeat(200);
    let options: Vec<Value> = (0..8)
        .map(|i| json!({"label": i.to_string(), "description": long.repeat(4)}))
        .collect();
    assert!(err(json!({"kind":"choices","question":"q","options":options})).contains("too large"));
    let labels: Vec<String> = (0..=MAX_POINTS).map(|i| i.to_string()).collect();
    let values = vec![1; labels.len()];
    assert!(
        err(chart(json!(labels), json!([{"name":"s","values":values}]))).contains("1 to 50 labels")
    );
    assert!(err(
        json!({"kind":"chart","type":"pie","labels":["a"],"series":[{"name":"s","values":[1]}]})
    )
    .contains("unknown variant"));
}
