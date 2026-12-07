//! Real grammar/query coverage. These tests operate only on in-memory buffers.
use super::*;

fn version(revision: u64) -> DocumentVersion {
    DocumentVersion {
        scope: LanguageScope {
            runtime_id: "runtime".into(),
            project_directory_id: "project".into(),
            client_epoch: "epoch".into(),
            chat_id: Some(42),
        },
        document_id: "unsaved-buffer".into(),
        revision,
    }
}

fn whole(doc: &SyntaxDocument) -> SyntaxView {
    doc.query(
        version(doc.revision),
        ByteRange {
            start: 0,
            end: doc.text.len() as u32,
        },
    )
    .unwrap()
}

fn assert_full_parse_matches(doc: &SyntaxDocument) {
    let full = SyntaxDocument::new(doc.text.clone(), doc.revision, doc.grammar.clone()).unwrap();
    assert_eq!(
        doc.tree.as_ref().unwrap().root_node().to_sexp(),
        full.tree.as_ref().unwrap().root_node().to_sexp(),
    );
    assert_eq!(whole(doc), whole(&full));
}

fn grammar_behavior(language: &str, source: &str) {
    // Preserve bytes, not normalized line endings or UTF-16 offsets.
    let text = source.replace('\n', "\r\n");
    let mut doc = SyntaxDocument::new(text.clone(), 7, Grammar::load(language).unwrap()).unwrap();
    assert_eq!(doc.support(), SyntaxSupport::TreeSitter);
    assert!(
        !doc.tree.as_ref().unwrap().root_node().has_error(),
        "{language}"
    );
    let before = whole(&doc);
    assert_eq!(before.document, version(7));
    assert!(!before.highlights.is_empty(), "{language}");
    assert!(!before.folds.is_empty(), "{language}");
    for span in &before.highlights {
        validate_range(&text, span.range).unwrap();
    }
    for fold in &before.folds {
        validate_range(&text, *fold).unwrap();
        assert!(text[fold.start as usize..fold.end as usize].contains("\r\n"));
    }

    let number = text.find("123").unwrap() as u32;
    // Preserve upstream capture vocabulary; Rust calls numbers constants.
    let numeric_capture = if language == "rust" {
        "constant.builtin"
    } else {
        "number"
    };
    assert!(
        before.highlights.iter().any(|span| {
            span.range
                == ByteRange {
                    start: number,
                    end: number + 3,
                }
                && span.capture == numeric_capture
        }),
        "{language}: numeric capture"
    );

    // A bad second edit must not publish the already valid first edit/tree.
    let unicode = text.find("é🙂").unwrap() as u32;
    let replacement = TextEdit {
        range: ByteRange {
            start: number,
            end: number + 3,
        },
        text: "\"界✨\"".into(),
    };
    let invalid = TextEdit {
        range: ByteRange {
            start: unicode + 1,
            end: unicode + 2,
        },
        text: "x".into(),
    };
    assert!(doc.change(7, 8, &[replacement.clone(), invalid]).is_err());
    assert_eq!(doc.text, text);
    assert_eq!(doc.revision, 7);
    assert_eq!(whole(&doc), before);
    assert_full_parse_matches(&doc);

    doc.change(7, 8, &[replacement]).unwrap();
    assert_eq!(doc.text, text.replacen("123", "\"界✨\"", 1));
    assert_eq!(doc.revision, 8);
    assert!(
        !doc.tree.as_ref().unwrap().root_node().has_error(),
        "{language}"
    );
    let after = whole(&doc);
    assert_eq!(after.document, version(8));
    assert_ne!(before.highlights, after.highlights);
    assert!(
        after.highlights.iter().any(|span| {
            span.capture.starts_with("string")
                && span.range.start <= number
                && span.range.end >= number + "\"界✨\"".len() as u32
        }),
        "{language}: replacement string capture"
    );
    assert!(!after
        .highlights
        .iter()
        .any(|span| { span.range.start == number && span.capture == numeric_capture }));
    assert_full_parse_matches(&doc);
    assert!(doc.query(version(7), after.queried_range).is_err());
    assert!(doc
        .change(
            7,
            9,
            &[TextEdit {
                range: ByteRange { start: 0, end: 0 },
                text: "\r\n".into(),
            }]
        )
        .is_err());
    assert_eq!(whole(&doc), after);

    // Ordered edits use the intermediate text's byte coordinates.
    doc.change(
        8,
        9,
        &[
            TextEdit {
                range: ByteRange { start: 0, end: 0 },
                text: "\r\n".into(),
            },
            TextEdit {
                range: ByteRange {
                    start: unicode + 2,
                    end: unicode + 2 + "é🙂".len() as u32,
                },
                text: "λ🦀".into(),
            },
        ],
    )
    .unwrap();
    assert_eq!(
        doc.text,
        format!(
            "\r\n{}",
            text.replacen("123", "\"界✨\"", 1)
                .replacen("é🙂", "λ🦀", 1)
        )
    );
    assert_eq!(
        doc.tree.as_ref().unwrap().root_node().end_byte(),
        doc.text.len()
    );
    assert_full_parse_matches(&doc);

    let start = doc.text.find("λ🦀").unwrap() as u32;
    let range = ByteRange {
        start,
        end: start + "λ🦀".len() as u32,
    };
    let window = doc.query(version(9), range).unwrap();
    assert_eq!(window.document, version(9));
    assert_eq!(window.queried_range, range);
    assert!(!window.highlights.is_empty());
    for span in window.highlights {
        validate_range(&doc.text, span.range).unwrap();
        assert!(span.range.start < range.end && span.range.end > range.start);
    }
    assert!(doc
        .query(
            version(9),
            ByteRange {
                start: start + 1,
                end: range.end
            }
        )
        .is_err());
    assert_eq!(
        doc.text.as_bytes().iter().filter(|&&b| b == b'\r').count(),
        doc.text.as_bytes().iter().filter(|&&b| b == b'\n').count()
    );
}

macro_rules! grammar_case {
    ($name:ident, $language:literal, $source:literal) => {
        #[test]
        fn $name() {
            grammar_behavior($language, $source);
        }
    };
}

grammar_case!(
    rust,
    "rust",
    "fn main() {\n    let label = \"é🙂\";\n    let value = 123;\n}\n"
);
grammar_case!(
    javascript,
    "javascript",
    "function main() {\n    const label = \"é🙂\";\n    const value = 123;\n}\n"
);
grammar_case!(jsx, "jsx", "function main() {\n    const label = \"é🙂\";\n    const value = 123;\n    return <section>{label}</section>;\n}\n");
grammar_case!(
    typescript,
    "typescript",
    "function main(): void {\n    const label: string = \"é🙂\";\n    const value = 123;\n}\n"
);
grammar_case!(tsx, "tsx", "function main() {\n    const label: string = \"é🙂\";\n    const value = 123;\n    return <section>{label}</section>;\n}\n");
grammar_case!(
    json,
    "json",
    "{\n    \"label\": \"é🙂\",\n    \"value\": 123\n}\n"
);
grammar_case!(python, "python", "class Box:\n    def value(self):\n        label = \"é🙂\"\n        value = 123\n        return value\n");
grammar_case!(
    go,
    "go",
    "package main\nfunc main() {\n    label := \"é🙂\"\n    value := 123\n}\n"
);
grammar_case!(c, "c", "int main(void) {\n    const char *label = \"é🙂\";\n    int value = 123;\n    return value;\n}\n");
grammar_case!(cpp, "cpp", "class Box {\npublic:\n    const char *label = \"é🙂\";\n    int value = 123;\n    int read() { return value; }\n};\n");

#[test]
fn cpp_inherits_c_highlights_and_adds_cpp_specific_captures() {
    let text = "namespace sample {\nclass Box {\npublic:\n    int read() { return 123; }\n};\n}\n";
    let doc = SyntaxDocument::new(text.into(), 1, Grammar::load("cpp").unwrap()).unwrap();
    assert!(!doc.tree.as_ref().unwrap().root_node().has_error());
    let view = whole(&doc);
    for keyword in ["namespace", "class", "public", "return"] {
        assert!(
            view.highlights.iter().any(|span| {
                span.capture == "keyword"
                    && &text[span.range.start as usize..span.range.end as usize] == keyword
            }),
            "missing inherited/C++ keyword {keyword}"
        );
    }
    assert!(view.highlights.iter().any(|span| span.capture == "number"));
    assert!(view.folds.iter().any(|range| {
        &text[range.start as usize..range.end as usize]
            == "{\nclass Box {\npublic:\n    int read() { return 123; }\n};\n}"
    }));
}

#[test]
fn unknown_language_is_revision_bound_plaintext_not_a_guessed_grammar() {
    for language in ["unknown", "plaintext", "Python", "C++", ""] {
        let grammar = Grammar::load(language).unwrap();
        assert!(grammar.is_none());
        let text = "def value():\r\n    return \"é🙂\"\r\n";
        let mut doc = SyntaxDocument::new(text.into(), 1, grammar).unwrap();
        let view = whole(&doc);
        assert_eq!(view.support, SyntaxSupport::PlainText);
        assert!(view.highlights.is_empty() && view.folds.is_empty());
        assert_eq!(view.document, version(1));
        doc.change(
            1,
            2,
            &[TextEdit {
                range: ByteRange { start: 0, end: 0 },
                text: "\r\n".into(),
            }],
        )
        .unwrap();
        assert_eq!(doc.text, format!("\r\n{text}"));
        assert!(doc.parser.is_none() && doc.tree.is_none());
        let view = whole(&doc);
        assert_eq!(view.document, version(2));
        assert!(view.highlights.is_empty() && view.folds.is_empty());
        assert!(doc.query(version(1), view.queried_range).is_err());
    }
}

#[test]
fn malformed_ranges_edit_counts_and_revision_rejections_are_atomic() {
    let mut doc = SyntaxDocument::new("é🙂\r\n".into(), 4, None).unwrap();
    let before = whole(&doc);
    let end = doc.text.len() as u32;
    for range in [
        ByteRange { start: 3, end: 2 },
        ByteRange {
            start: 0,
            end: end + 1,
        },
        ByteRange { start: 1, end: 2 },
        ByteRange { start: 2, end: 3 },
        ByteRange {
            start: u32::MAX,
            end: u32::MAX,
        },
    ] {
        assert!(doc.query(version(4), range).is_err());
        assert!(doc
            .change(
                4,
                5,
                &[TextEdit {
                    range,
                    text: "x".into()
                }]
            )
            .is_err());
        assert_eq!(whole(&doc), before);
        assert_eq!(doc.text, "é🙂\r\n");
    }
    let edit = TextEdit {
        range: ByteRange { start: 0, end: 0 },
        text: "x".into(),
    };
    assert!(doc.change(4, 4, &[edit.clone()]).is_err());
    assert!(doc.change(4, 3, &[edit.clone()]).is_err());
    assert!(doc.change(4, 5, &[]).is_err());
    assert!(doc.change(4, 5, &vec![edit.clone(); 129]).is_err());
    assert_eq!(whole(&doc), before);
    let empty = doc
        .query(version(4), ByteRange { start: end, end })
        .unwrap();
    assert!(empty.highlights.is_empty() && empty.folds.is_empty());
    doc.change(4, 5, &vec![edit; 128]).unwrap();
    assert_eq!(doc.text, format!("{}é🙂\r\n", "x".repeat(128)));
}

#[test]
fn content_window_and_result_limits_remain_fail_closed() {
    assert_eq!(MAX_CONTENT, 256 * 1024);
    assert_eq!(MAX_WINDOW, 64 * 1024);
    assert_eq!(MAX_RESULTS, 4096);
    assert!(SyntaxDocument::new(" ".repeat(MAX_CONTENT + 1), 1, None).is_err());
    let mut doc = SyntaxDocument::new(" ".repeat(MAX_CONTENT), 1, None).unwrap();
    let accepted = ByteRange {
        start: 0,
        end: MAX_WINDOW,
    };
    assert!(doc.query(version(1), accepted).is_ok());
    assert!(doc
        .query(
            version(1),
            ByteRange {
                start: 0,
                end: MAX_WINDOW + 1
            }
        )
        .is_err());
    assert!(doc
        .change(
            1,
            2,
            &[TextEdit {
                range: ByteRange { start: 0, end: 0 },
                text: "x".into(),
            }]
        )
        .is_err());
    assert_eq!(doc.revision, 1);
    assert_eq!(doc.text, " ".repeat(MAX_CONTENT));

    // Dense, small valid JSON exceeds the capture cap, not the byte window.
    let text = format!("[{}0]", "0,".repeat(MAX_RESULTS));
    let doc = SyntaxDocument::new(text.clone(), 1, Grammar::load("json").unwrap()).unwrap();
    assert!(!doc.tree.as_ref().unwrap().root_node().has_error());
    let error = doc
        .query(
            version(1),
            ByteRange {
                start: 0,
                end: text.len() as u32,
            },
        )
        .unwrap_err();
    assert!(error.to_string().contains("limit") || error.to_string().contains("budget"));
    // Query failure must not poison the retained tree or alter the buffer.
    assert_eq!(doc.revision, 1);
    assert_eq!(doc.text, text);
    let small = doc
        .query(version(1), ByteRange { start: 1, end: 2 })
        .unwrap();
    assert!(small.highlights.iter().any(|span| span.capture == "number"));
}

#[test]
fn point_coordinates_count_utf8_bytes_and_only_lf_as_a_newline() {
    assert_eq!(
        point("é🙂\r\n界", "é🙂\r".len()),
        Point { row: 0, column: 7 }
    );
    assert_eq!(
        point("é🙂\r\n界", "é🙂\r\n界".len()),
        Point { row: 1, column: 3 }
    );
    assert_eq!(
        inserted_end(Point { row: 3, column: 5 }, "é🙂"),
        Point { row: 3, column: 11 }
    );
    assert_eq!(
        inserted_end(Point { row: 3, column: 5 }, "é\r\n🙂"),
        Point { row: 4, column: 4 }
    );
}
