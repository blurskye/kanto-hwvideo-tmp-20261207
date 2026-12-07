use super::*;
use serde_json::json;

fn text(piece: serde_json::Value) -> Vec<String> {
    lines(&serde_json::from_value(piece).unwrap())
}

#[test]
fn table_columns_align_with_numbers_on_the_right() {
    let out = text(
        json!({"kind":"table","title":"Fruit","columns":["Name","Qty"],
        "rows":[["Apple",3],["Watermelon",120],["雪",""]]}),
    );
    assert_eq!(
        out,
        [
            "Fruit",
            "Name        Qty",
            "──────────  ───",
            "Apple         3",
            "Watermelon  120",
            "雪",
        ]
    );
}

#[test]
fn long_cells_keep_their_tail_for_transcript_wrapping() {
    let long = format!("{}尾", "x".repeat(60));
    let out = text(json!({"kind":"table","columns":["A"],"rows":[[long]]}));
    assert_eq!(out[2], long);
}

#[test]
fn bars_scale_to_the_largest_value_and_mark_the_second_series() {
    let out = text(json!({"kind":"chart","type":"bar","labels":["Q1","Q2"],
        "series":[{"name":"2025","values":[50,100]},{"name":"2026","values":[25,0]}]}));
    assert_eq!(out[0], "█ 2025   ▒ 2026");
    assert_eq!(
        out[1],
        format!("Q1  {}{} 50", "█".repeat(12), " ".repeat(12))
    );
    assert_eq!(
        out[2],
        format!("    {}{} 25", "▒".repeat(6), " ".repeat(18))
    );
    assert_eq!(out[3], format!("Q2  {} 100", "█".repeat(24)));
    assert_eq!(out[4], format!("    {} 0", " ".repeat(24)));
}

#[test]
fn negative_bars_grow_left_from_the_zero_mark() {
    let out = text(json!({"kind":"chart","type":"bar","labels":["a","b","c"],
        "series":[{"name":"s","values":[-10,0,10]}]}));
    assert_eq!(
        out[1],
        format!("a  {}{} -10", "█".repeat(12), " ".repeat(12))
    );
    assert_eq!(out[2], format!("b  {} 0", " ".repeat(24)));
    assert_eq!(
        out[3],
        format!("c  {}{} 10", " ".repeat(12), "█".repeat(12))
    );
}

#[test]
fn line_chart_is_a_sparkline_per_series_on_one_scale() {
    let out = text(
        json!({"kind":"chart","type":"line","title":"Load","labels":["Mon","Tue","Wed"],
        "series":[{"name":"cpu","values":[0,4,8]},{"name":"io","values":[8,8,8]}]}),
    );
    assert_eq!(out[0], "Load");
    assert_eq!(out[1], "cpu  ▁▅█  min 0 · max 8");
    assert_eq!(out[2], "io   ███  min 8 · max 8");
    assert_eq!(out[3], "     Mon → Wed  (3 points, scale 0 to 8)");
}

#[test]
fn progress_and_card_read_as_plain_lines() {
    let out = text(json!({"kind":"progress","label":"Upload","value":30,"max":120}));
    assert_eq!(
        out[0],
        format!("Upload  [{}{}] 25%", "█".repeat(5), "░".repeat(15))
    );
    assert_eq!(out[1], "30 of 120");
    let out = text(
        json!({"kind":"card","title":"Docs","body":"Line one\nLine two",
        "link":{"url":"https://example.com","label":"Guide"}}),
    );
    assert_eq!(
        out,
        ["Docs", "Line one", "Line two", "Guide: https://example.com"]
    );
    for url in [
        "file:///etc/passwd",
        "https://",
        "https://:443",
        "https://user@/docs",
        "https://[]/",
        "https://example.com:abc",
    ] {
        let out = text(json!({
            "kind":"card","title":"Docs","body":"Read the guide",
            "link":{"url":url,"label":"Guide"}
        }));
        assert_eq!(out, ["Docs", "Read the guide"], "{url}");
    }
}
