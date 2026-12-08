use super::*;
use crate::features::tool_message::{DiffCell, DiffKind, DiffSideCell, DiffUnifiedCell};

fn state() -> AppState {
    let mut state = AppState::default();
    state.auth.binding = Some(SessionBinding {
        runtime_id: "a".repeat(32),
        principal_id: "owner".into(),
        session_id: "b".repeat(64),
    });
    state.chat.selected_chat = 7;
    state.chat.history.chat = 7;
    state.chat.history.epoch = 3;
    state.chat.history.entries.insert(42, (0, false));
    state
}
fn evidence(text: &str) -> CapturedEvidence {
    CapturedEvidence {
        chat_id: 7,
        message_id: 42,
        file: EvidenceFile::Presentation,
        side: EvidenceSide::After,
        presentation_revision: "c".repeat(64),
        source_digest: kanto_client::captured_syntax::source_digest(text),
        source_bytes: text.len() as u32,
    }
}
fn identity(state: &AppState, text: &str) -> Identity {
    Identity::capture(
        state,
        &EvidenceContext {
            message_id: 42,
            history_epoch: 3,
        },
        evidence(text),
    )
    .unwrap()
}
fn reply(ticket: &Ticket) -> CapturedSyntaxView {
    CapturedSyntaxView {
        request: ticket.request.clone(),
        language: "rust".into(),
        support: SyntaxSupport::TreeSitter,
        queried_text: ticket.text
            [ticket.request.range.start as usize..ticket.request.range.end as usize]
            .into(),
        highlights: vec![],
    }
}
#[test]
fn canonical_identity_is_required_no_legacy_or_live_numeric_guessing() {
    let mut state = state();
    let context = EvidenceContext {
        message_id: 42,
        history_epoch: 3,
    };
    assert!(Identity::capture(&state, &context, evidence("text")).is_some());
    state.chat.history.entries.clear();
    assert!(Identity::capture(&state, &context, evidence("text")).is_none());
    state.chat.history.entries.insert(42, (0, false));
    state.chat.history.epoch += 1;
    assert!(Identity::capture(&state, &context, evidence("text")).is_none());
    state.chat.history.epoch = 3;
    let mut wrong = evidence("text");
    wrong.message_id = 41;
    assert!(Identity::capture(&state, &context, wrong).is_none());
    state.auth.binding = None;
    assert!(Identity::capture(&state, &context, evidence("text")).is_none());
}
#[test]
fn disclosure_source_digest_range_and_a_b_a_reject_old_replies() {
    let state = state();
    let text = "fn main() { let s = \"é🙂\"; }\n";
    let a = identity(&state, text);
    let mut reader = Reader::default();
    reader.select(Some(a.clone()), text.into(), true);
    let old = reader.plan().unwrap();
    assert!(
        reader.plan().is_none(),
        "one bounded read, not retry on every render"
    );
    let mut b = a.clone();
    b.binding.runtime_id = "e".repeat(32);
    reader.select(Some(b), text.into(), true);
    reader.select(Some(a.clone()), text.into(), true);
    assert!(
        !reader.accept(&old, reply(&old)),
        "A→B→A does not restore old generation"
    );
    let current = reader.plan().unwrap();
    reader.select(Some(a.clone()), text.into(), false);
    assert!(reader.plan().is_none(), "hidden reader is gated");
    reader.select(Some(a.clone()), text.into(), true);
    assert!(
        !reader.accept(&current, reply(&current)),
        "close/reopen invalidates pending read"
    );
    let current = reader.plan().unwrap();
    let mut changed = a.clone();
    changed.evidence.source_digest = "f".repeat(64);
    reader.select(Some(changed), text.into(), true);
    assert!(!reader.accept(&current, reply(&current)));
    reader.select(Some(a), text.into(), true);
    let current = reader.plan().unwrap();
    let mut wrong = reply(&current);
    wrong.request.range.end -= 1;
    assert!(!reader.accept(&current, wrong));
    let mut wrong = reply(&current);
    wrong.queried_text = wrong.queried_text.replace("main", "fake");
    assert!(
        !reader.accept(&current, wrong),
        "server text must match actual displayed bytes"
    );
    assert!(reader.accept(&current, reply(&current)));
    reader.select(
        Some(current.identity.clone()),
        text.replace("main", "user"),
        true,
    );
    assert!(
        reader.paint.is_none(),
        "new source never paints old evidence"
    );
}
#[test]
fn utf8_window_and_response_limits_leave_source_intact() {
    let text = format!("{}🙂\r\n", "é".repeat(32767));
    let state = state();
    let mut reader = Reader::default();
    reader.select(Some(identity(&state, &text)), text.clone(), true);
    let ticket = reader.plan().unwrap();
    assert_eq!(ticket.request.range.end, 65534);
    assert!(text.is_char_boundary(ticket.request.range.end as usize));
    let mut bad = reply(&ticket);
    bad.highlights.push(SyntaxSpan {
        range: ByteRange { start: 1, end: 2 },
        capture: "string".into(),
    });
    assert!(!reader.accept(&ticket, bad));
    let mut bad = reply(&ticket);
    bad.highlights = vec![
        SyntaxSpan {
            range: ByteRange { start: 0, end: 2 },
            capture: "keyword".into()
        };
        MAX_SPANS + 1
    ];
    assert!(!reader.accept(&ticket, bad));
    assert_eq!(reader.text, text);
    assert!(reader.accept(&ticket, reply(&ticket)));
    let mut changed_tail = text.clone();
    changed_tail.replace_range(65534..65538, "🙃");
    let id = identity(&state, &text);
    reader.select(Some(id), changed_tail, true);
    assert!(
        reader.plan().is_none(),
        "a changed tail beyond the queried window fails the full-source SHA-256 check"
    );
    assert!(reader.error && reader.paint.is_none());
}
#[test]
fn overlay_keeps_unicode_whitespace_and_diff_marks_independent() {
    let text = "\tconst s = 'é🙂中文';\r\n";
    let start = text.find("'é").unwrap();
    let end = text.find("';").unwrap() + 1;
    let spans = [
        SyntaxSpan {
            range: ByteRange {
                start: (100 + start) as u32,
                end: (100 + end) as u32,
            },
            capture: "string".into(),
        },
        SyntaxSpan {
            range: ByteRange {
                start: 101,
                end: 106,
            },
            capture: "keyword".into(),
        },
    ];
    let changed_start = text.find("🙂").unwrap();
    let changed = changed_start..changed_start + "🙂中".len();
    let styled = parts(text, 100, &spans, Some(changed.clone()));
    assert_eq!(
        styled.iter().map(|p| p.text.as_str()).collect::<String>(),
        text
    );
    assert_eq!(
        styled
            .iter()
            .filter(|p| p.changed)
            .map(|p| p.text.as_str())
            .collect::<String>(),
        "🙂中"
    );
    assert!(styled
        .iter()
        .any(|p| p.changed && p.class == "text-kanto-success"));
    let mut unsafe_spans = spans.to_vec();
    unsafe_spans.push(SyntaxSpan {
        range: ByteRange { start: 200, end: 1 },
        capture: "bad".into(),
    });
    assert_eq!(
        parts(text, 100, &unsafe_spans, None)
            .iter()
            .map(|p| p.text.as_str())
            .collect::<String>(),
        text
    );
    let overlapping = vec![spans[0].clone(); 257];
    let dense = parts(text, 100, &overlapping, Some(changed));
    assert_eq!(
        dense.iter().map(|p| p.text.as_str()).collect::<String>(),
        text
    );
    assert_eq!(
        dense
            .iter()
            .filter(|p| p.changed)
            .map(|p| p.text.as_str())
            .collect::<String>(),
        "🙂中"
    );
    assert!(dense
        .iter()
        .any(|p| p.changed && p.class == "text-kanto-success"));
}
fn paint(text: &str) -> Rc<SyntaxPaint> {
    let mut reader = Reader::default();
    reader.select(Some(identity(&state(), text)), text.into(), true);
    let ticket = reader.plan().unwrap();
    let mut view = reply(&ticket);
    view.highlights.push(SyntaxSpan {
        range: ByteRange { start: 0, end: 2 },
        capture: "keyword".into(),
    });
    assert!(reader.accept(&ticket, view));
    reader.paint.unwrap()
}
#[test]
fn ssr_span_fixture_preserves_diff_coordinates_word_marks_and_escaped_source() {
    let text = "fn é🙂 <tag>";
    let syntax = paint(text);
    let cell = DiffCell {
        line: 1,
        text: text.into(),
        kind: DiffKind::Add,
    };
    let html = dioxus::ssr::render_element(rsx! {
        DiffUnifiedCell { cell: cell.clone(), counterpart: Some("fn old <tag>".into()), syntax: Some(syntax.clone()) }
        DiffSideCell { cell: Some(cell), counterpart: Some("fn old <tag>".into()), syntax: Some(syntax.clone()) }
        SyntaxNote { before: None, after: Some(syntax), failed: false }
    });
    assert!(html.contains("data-new-line=\"1\"") && html.contains("data-diff-kind=\"add\""));
    assert!(html.contains("bg-kanto-diff-add") && html.contains("text-kanto-accent"));
    assert!(html.contains("<mark") && html.contains("é🙂"));
    // Dioxus SSR emits numeric entities; named entities are equivalent. Both
    // diff cells must retain escaped source, never a raw HTML element.
    let escaped_tags = html.matches("&#60;tag&#62;").count() + html.matches("&lt;tag&gt;").count();
    assert_eq!(escaped_tags, 2, "{html}");
    assert!(!html.contains("<tag>"), "{html}");
    assert!(
        !html.contains("plain text"),
        "highlighted source needs no note"
    );
    let plain =
        dioxus::ssr::render_element(rsx! { PaintedLine { text: text.to_owned(), line: 1 } });
    assert!(
        !plain.contains("text-kanto-accent"),
        "live/unknown snapshots remain plain"
    );
}
